//! The campaign runner (ADR-0033) against PostgreSQL, with an injected
//! clock: waves advance on results, windows gate queuing and cap TTLs,
//! failures stop the campaign, and steps are idempotent across runner
//! instances. Results go through `CommandStore` as an agent's would.
//! Ignored without `DATABASE_URL`.

use std::time::Duration;

use jiff::SignedDuration;
use monitorflow_common::proto::v1::{
    software_change, ApplyUpdates, CommandResult, CommandStatus, PackageManager, SelfUpdate,
    SoftwareChange,
};
use monitorflow_common::time::Timestamp;
use monitorflow_server::campaign::query;
use monitorflow_server::campaign::{
    Action, CampaignState, CampaignStore, FailureThreshold, FailureUnit, NewCampaign, PinnedMirror,
    Runner, SoftwareItem, SoftwareSpec, SourcesMode, SourcesPin, Step, ThirdPartySpec, UpdateSpec,
    WaveSpec, Window, NO_APPROVALS, NO_THIRD_PARTY,
};
use monitorflow_server::commands::{CommandStore, NewCommand, State};
use prost::Message;
use sqlx::PgPool;
use uuid::Uuid;

/// Marks every test in the block as ignored when `DATABASE_URL` is unset.
macro_rules! db_tests {
    ($($item:item)*) => {
        $(
            #[cfg_attr(
                not(db_tests),
                ignore = "DATABASE_URL is not set; run `docker compose -f deploy/docker-compose.dev.yml up -d postgres` and export DATABASE_URL from .env.example"
            )]
            $item
        )*
    };
}

const USER: (&str, &str) = ("user", "tester");

struct Fleet {
    pool: PgPool,
    store: CampaignStore,
    commands: CommandStore,
    customer: Uuid,
    site: Uuid,
    /// `(id, peer_id)` of web-1 to web-n, by hostname.
    servers: Vec<(Uuid, String)>,
}

impl Fleet {
    async fn new(pool: &PgPool, n: usize) -> Self {
        let customer: Uuid =
            sqlx::query_scalar("INSERT INTO customers (name) VALUES ('acme') RETURNING id")
                .fetch_one(pool)
                .await
                .unwrap();
        let site: Uuid = sqlx::query_scalar(
            "INSERT INTO sites (name, customer_id) VALUES ('paris', $1) RETURNING id",
        )
        .bind(customer)
        .fetch_one(pool)
        .await
        .unwrap();
        let mut servers = Vec::new();
        for i in 1..=n {
            let peer = format!("agent-{i}");
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO servers (peer_id, site_id, hostname, os_family)
                 VALUES ($1, $2, $3, 'debian') RETURNING id",
            )
            .bind(&peer)
            .bind(site)
            .bind(format!("web-{i}"))
            .fetch_one(pool)
            .await
            .unwrap();
            servers.push((id, peer));
        }
        Self {
            pool: pool.clone(),
            store: CampaignStore::new(pool.clone()),
            commands: CommandStore::new(pool.clone()),
            customer,
            site,
            servers,
        }
    }

    fn campaign(&self, waves: Vec<WaveSpec>) -> NewCampaign {
        NewCampaign {
            customer_id: self.customer,
            tag_id: None,
            name: "october".into(),
            site_id: Some(self.site),
            server_ids: Vec::new(),
            waves,
            spec: UpdateSpec {
                packages: vec!["openssl".into()],
                ..UpdateSpec::default()
            },
            command_ttl: Duration::from_secs(3600),
            failure_threshold: FailureThreshold::default(),
            windows: Vec::new(),
            sources: None,
            agent_version: None,
            major_upgrade: None,
            software: None,
            recurring: false,
            retry_offline: false,
            created_by: None,
        }
    }

    /// Creates and starts `new`.
    async fn start(&self, new: &NewCampaign) -> Uuid {
        let id = self.store.create(new, USER).await.unwrap().id;
        self.store.act(id, Action::Start, USER).await.unwrap();
        id
    }

    async fn state(&self, id: Uuid) -> (CampaignState, Option<i32>) {
        let row = self.store.get(id).await.unwrap().unwrap();
        (row.state, row.current_wave)
    }

    /// `(server index, command state)` of the campaign's commands, by
    /// server then issue time.
    async fn commands(&self, campaign: Uuid) -> Vec<(usize, State)> {
        let rows: Vec<(Uuid, State)> = sqlx::query_as(
            "SELECT c.server_id, c.state FROM commands c JOIN servers s ON s.id = c.server_id
             WHERE c.campaign_id = $1 ORDER BY s.hostname, c.issued_at",
        )
        .bind(campaign)
        .fetch_all(&self.pool)
        .await
        .unwrap();
        rows.into_iter()
            .map(|(server, state)| (self.index(server), state))
            .collect()
    }

    fn index(&self, server: Uuid) -> usize {
        self.servers
            .iter()
            .position(|(id, _)| *id == server)
            .unwrap()
    }

    /// The campaign command of server `i` in flight or queued.
    async fn command_of(&self, campaign: Uuid, i: usize) -> Uuid {
        sqlx::query_scalar(
            "SELECT command_id FROM campaign_targets WHERE campaign_id = $1 AND server_id = $2",
        )
        .bind(campaign)
        .bind(self.servers[i].0)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// Server `i` receives its command and reports `status`.
    async fn report(&self, campaign: Uuid, i: usize, status: CommandStatus) {
        let id = self.command_of(campaign, i).await;
        assert!(self.commands.mark_sent(id).await.unwrap());
        let result = CommandResult {
            command_id: id.to_string(),
            exit_code: i32::from(status != CommandStatus::Succeeded),
            status: status as i32,
            ..CommandResult::default()
        };
        let state = self.commands.record(&self.servers[i].1, &result).await;
        assert!(state.unwrap().unwrap().is_final());
    }

    async fn audit(&self, campaign: Uuid) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT action FROM audit_log WHERE target_kind = 'campaign' AND target_id = $1
             ORDER BY id",
        )
        .bind(campaign.to_string())
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }
}

/// A target's hostname, command kind and payload, and error.
type Outcome = (String, Option<String>, Option<Vec<u8>>, Option<String>);

fn at(s: &str) -> Timestamp {
    s.parse().unwrap()
}

fn queued(step: Step) -> Vec<String> {
    match step {
        Step::Queued(peers) => peers,
        other => panic!("expected queued commands, got {other:?}"),
    }
}

db_tests! {
    #[sqlx::test]
    async fn software_and_approvals_reach_only_agents_that_take_them(pool: PgPool) {
        let f = Fleet::new(&pool, 4).await;
        // web-1 is Linux. Of the Windows servers, web-2 allowed software,
        // web-3 did not, and web-4's agent predates ADR-0188.
        for (i, kinds) in [
            (1, Some(r#"{"software": "accepted"}"#)),
            (2, Some(r#"{"software": "off"}"#)),
            (3, None),
        ] {
            sqlx::query(
                "UPDATE servers SET os_family = 'windows', command_kinds = $2::jsonb WHERE id = $1",
            )
            .bind(f.servers[i].0)
            .bind(kinds)
            .execute(&pool)
            .await
            .unwrap();
        }
        let runner = Runner::new(pool.clone());
        let outcome = |campaign: Uuid| {
            let pool = pool.clone();
            async move {
                let rows: Vec<Outcome> =
                    sqlx::query_as(
                        "SELECT s.hostname, c.kind, c.payload, t.error FROM campaign_targets t
                         JOIN servers s ON s.id = t.server_id
                         LEFT JOIN commands c ON c.id = t.command_id
                         WHERE t.campaign_id = $1 ORDER BY s.hostname",
                    )
                    .bind(campaign)
                    .fetch_all(&pool)
                    .await
                    .unwrap();
                rows
            }
        };

        // Software: Windows servers only, and only where it was allowed.
        let mut install = f.campaign(Vec::new());
        install.spec = UpdateSpec { allow_reboot: true, ..UpdateSpec::default() };
        install.software = Some(SoftwareSpec {
            action: "install".into(),
            packages: vec![SoftwareItem {
                catalog_id: Uuid::nil(),
                name: "7-Zip".into(),
                manager: "winget".into(),
                id: "7zip.7zip".into(),
                source: "winget".into(),
                mirror: None,
            msi: None,
            }],
        });
        let id = f.start(&install).await;
        runner.advance(id, Timestamp::now()).await.unwrap();
        let rows = outcome(id).await;
        assert_eq!(
            rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(),
            ["web-2", "web-3", "web-4"]
        );
        assert_eq!(rows[0].1.as_deref(), Some("software"));
        let change = SoftwareChange::decode(rows[0].2.as_deref().unwrap()).unwrap();
        assert_eq!(change.action(), software_change::Action::Install);
        assert_eq!(change.packages[0].id, "7zip.7zip");
        assert!(change.allow_reboot);
        assert!(rows[1].3.as_deref().unwrap().contains("software on"), "{rows:?}");
        assert!(rows[2].3.as_deref().unwrap().contains("too old"), "{rows:?}");
        let row = f.store.get(id).await.unwrap().unwrap();
        assert_eq!(row.software(), install.software.as_ref());

        // A software campaign takes no update options.
        let mut mixed = install.clone();
        mixed.spec.hold = vec!["KB1".into()];
        assert!(f.store.create(&mixed, USER).await.is_err());

        // Approvals: Linux servers get the update without them, an agent
        // that predates them none at all.
        let mut approved = f.campaign(Vec::new());
        approved.spec = UpdateSpec {
            classifications: vec!["Security Updates".into()],
            hold: vec!["KB5034441".into()],
            ..UpdateSpec::default()
        };
        let id = f.start(&approved).await;
        runner.advance(id, Timestamp::now()).await.unwrap();
        let rows = outcome(id).await;
        let apply = |i: usize| ApplyUpdates::decode(rows[i].2.as_deref().unwrap()).unwrap();
        assert!(apply(0).hold.is_empty() && apply(0).classifications.is_empty());
        assert_eq!(apply(1).hold, ["KB5034441"]);
        assert_eq!(apply(2).classifications, ["Security Updates"]);
        assert_eq!(rows[3].3.as_deref(), Some(NO_APPROVALS));
    }

    #[sqlx::test]
    async fn each_server_gets_the_software_of_its_manager(pool: PgPool) {
        let f = Fleet::new(&pool, 4).await;
        // web-1 is Debian, web-2 RHEL, web-3 Windows, all allowing
        // software; web-4 is Debian with sudo rules older than the helper.
        for (i, os, state) in [
            (0, "debian", "accepted"),
            (1, "rhel", "accepted"),
            (2, "windows", "accepted"),
            (3, "debian", "unsupported"),
        ] {
            sqlx::query(
                "UPDATE servers SET os_family = $2,
                     command_kinds = jsonb_build_object('software', $3::text) WHERE id = $1",
            )
            .bind(f.servers[i].0)
            .bind(os)
            .bind(state)
            .execute(&pool)
            .await
            .unwrap();
        }
        let item = |manager: &str, id: &str, source: &str| SoftwareItem {
            catalog_id: Uuid::new_v4(),
            name: id.into(),
            manager: manager.into(),
            id: id.into(),
            source: source.into(),
            mirror: None,
            msi: None,
        };
        let mut install = f.campaign(Vec::new());
        install.spec = UpdateSpec::default();
        install.software = Some(SoftwareSpec {
            action: "install".into(),
            packages: vec![
                item("apt", "nginx", ""),
                item("dnf", "httpd", ""),
                item("winget", "Git.Git", "winget"),
            ],
        });
        let id = f.start(&install).await;
        let runner = Runner::new(pool.clone());
        runner.advance(id, Timestamp::now()).await.unwrap();
        let rows: Vec<(String, Option<Vec<u8>>, Option<String>)> = sqlx::query_as(
            "SELECT s.hostname, c.payload, t.error FROM campaign_targets t
             JOIN servers s ON s.id = t.server_id LEFT JOIN commands c ON c.id = t.command_id
             WHERE t.campaign_id = $1 ORDER BY s.hostname",
        )
        .bind(id)
        .fetch_all(&pool)
        .await
        .unwrap();
        let change = |i: usize| SoftwareChange::decode(rows[i].1.as_deref().unwrap()).unwrap();
        assert_eq!(change(0).manager(), PackageManager::Apt);
        assert_eq!(change(0).packages[0].id, "nginx");
        assert_eq!(change(1).manager(), PackageManager::Dnf);
        assert_eq!(change(1).packages[0].id, "httpd");
        assert_eq!(change(2).manager(), PackageManager::Winget);
        assert!(rows[3].2.as_deref().unwrap().contains("sudo rules"), "{rows:?}");

        // Only apt software: the RHEL and Windows servers are not targets.
        let mut apt = install.clone();
        apt.software = Some(SoftwareSpec {
            action: "remove".into(),
            packages: vec![item("apt", "nginx", "")],
        });
        let id = f.store.create(&apt, USER).await.unwrap().id;
        let hosts: Vec<String> = sqlx::query_scalar(
            "SELECT s.hostname FROM campaign_targets t JOIN servers s ON s.id = t.server_id
             WHERE t.campaign_id = $1 ORDER BY s.hostname",
        )
        .bind(id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(hosts, ["web-1", "web-4"]);

        // Mirrors are added, never put in place of the servers' sources.
        let mut replace = apt.clone();
        replace.sources = Some(SourcesPin {
            mode: SourcesMode::Replace,
            mirrors: vec![PinnedMirror {
                name: "nginx".into(),
                snapshot: "s1".into(),
            }],
        });
        let error = f.store.create(&replace, USER).await.unwrap_err();
        assert!(error.to_string().contains("only adds mirrors"), "{error}");
    }

    #[sqlx::test]
    async fn a_recurring_campaign_runs_again_at_the_next_window(pool: PgPool) {
        let f = Fleet::new(&pool, 1).await;
        let every_day = Window::Weekly {
            weekdays: (1..=7).collect(),
            start: "00:00".parse().unwrap(),
            end: "24:00".parse().unwrap(),
            timezone: "UTC".into(),
        };
        let mut new = f.campaign(Vec::new());
        new.recurring = true;
        // A one-off window alone does not recur.
        new.windows = vec![Window::Once {
            starts_at: at("2026-11-02T22:00:00Z"),
            ends_at: at("2026-11-02T23:00:00Z"),
        }];
        let error = f.store.create(&new, USER).await.unwrap_err();
        assert!(error.to_string().contains("weekly, monthly or yearly"), "{error}");
        new.windows = vec![every_day];
        let id = f.start(&new).await;
        let runner = Runner::new(pool.clone());
        let now = Timestamp::now();
        runner.advance(id, now).await.unwrap();
        f.report(id, 0, CommandStatus::Succeeded).await;
        runner.advance(id, now).await.unwrap();
        assert_eq!(f.state(id).await.0, CampaignState::Completed);
        // Not again in the window it completed in.
        runner.recur(Timestamp::now()).await;
        assert_eq!(f.state(id).await.0, CampaignState::Completed);
        // The next day's window: run again, by the runner.
        let tomorrow = Timestamp::now() + SignedDuration::from_hours(24);
        runner.recur(tomorrow).await;
        assert_eq!(f.state(id).await.0, CampaignState::Scheduled);
        assert_eq!(f.audit(id).await.last().map(String::as_str), Some("campaign.relaunch"));
        let actor: String = sqlx::query_scalar(
            "SELECT actor_id FROM audit_log WHERE target_id = $1 ORDER BY id DESC LIMIT 1",
        )
        .bind(id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(actor, "campaign-runner");
        let runs: i64 =
            sqlx::query_scalar("SELECT count(*) FROM campaign_runs WHERE campaign_id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(runs, 1);
        assert_eq!(queued(runner.advance(id, tomorrow).await.unwrap()), ["agent-1"]);

        // A failed run ends the recurrence.
        f.report(id, 0, CommandStatus::Failed).await;
        runner.advance(id, tomorrow).await.unwrap();
        assert_eq!(f.state(id).await.0, CampaignState::Failed);
        runner.recur(tomorrow + SignedDuration::from_hours(24)).await;
        assert_eq!(f.state(id).await.0, CampaignState::Failed);
    }

    #[sqlx::test]
    async fn third_party_selections_fit_each_server(pool: PgPool) {
        let f = Fleet::new(&pool, 4).await;
        // web-4 is a Windows server; web-2's agent reports no third-party
        // managers, as before ADR-0138.
        sqlx::query("UPDATE servers SET os_family = 'windows' WHERE id = $1")
            .bind(f.servers[3].0)
            .execute(&pool)
            .await
            .unwrap();
        for (i, manager) in [(0, "flatpak"), (2, "snap"), (3, "winget")] {
            sqlx::query(
                "INSERT INTO server_package_managers (server_id, manager, state)
                 VALUES ($1, $2, 'available')",
            )
            .bind(f.servers[i].0)
            .bind(manager)
            .execute(&pool)
            .await
            .unwrap();
        }
        let runner = Runner::new(pool.clone());
        let select = |manager: &str| ThirdPartySpec {
            manager: manager.into(),
            packages: Vec::new(),
            hold: Vec::new(),
        };
        let payloads = |campaign: Uuid| {
            let pool = pool.clone();
            async move {
                let rows: Vec<(String, Option<Vec<u8>>, Option<String>)> = sqlx::query_as(
                    "SELECT s.hostname, c.payload, t.error FROM campaign_targets t
                     JOIN servers s ON s.id = t.server_id LEFT JOIN commands c ON c.id = t.command_id
                     WHERE t.campaign_id = $1 ORDER BY s.hostname",
                )
                .bind(campaign)
                .fetch_all(&pool)
                .await
                .unwrap();
                rows.into_iter()
                    .map(|(host, payload, error)| {
                        let apply = payload.map(|p| ApplyUpdates::decode(p.as_slice()).unwrap());
                        let managers = apply.as_ref().map(|a| {
                            (a.skip_os, a.third_party.iter().map(|s| s.manager()).collect::<Vec<_>>())
                        });
                        (host, managers, error)
                    })
                    .collect::<Vec<_>>()
            }
        };

        // Flatpak alone: the Windows server is no target, and web-2's
        // agent would read the command as an OS update.
        let mut flatpak = f.campaign(Vec::new());
        flatpak.spec = UpdateSpec { include_os: false, third_party: vec![select("flatpak")], ..UpdateSpec::default() };
        let id = f.start(&flatpak).await;
        runner.advance(id, Timestamp::now()).await.unwrap();
        assert_eq!(
            payloads(id).await,
            vec![
                ("web-1".into(), Some((true, vec![PackageManager::Flatpak])), None),
                ("web-2".into(), None, Some(NO_THIRD_PARTY.into())),
                ("web-3".into(), Some((true, vec![PackageManager::Flatpak])), None),
            ]
        );
        let row = f.store.get(id).await.unwrap().unwrap();
        assert_eq!(row.spec(), flatpak.spec);

        // OS and every manager: each server gets its platform's, and web-2
        // the OS part alone.
        let mut all = f.campaign(Vec::new());
        all.spec.packages.clear();
        all.spec.third_party = vec![select("winget"), select("snap")];
        let id = f.start(&all).await;
        runner.advance(id, Timestamp::now()).await.unwrap();
        assert_eq!(
            payloads(id).await,
            vec![
                ("web-1".into(), Some((false, vec![PackageManager::Snap])), None),
                ("web-2".into(), Some((false, vec![])), None),
                ("web-3".into(), Some((false, vec![PackageManager::Snap])), None),
                ("web-4".into(), Some((false, vec![PackageManager::Winget])), None),
            ]
        );

        // Nobody can take an OS-less winget update on a Linux-only site.
        sqlx::query("UPDATE servers SET revoked_at = now() WHERE id = $1")
            .bind(f.servers[3].0)
            .execute(&pool)
            .await
            .unwrap();
        let mut winget = f.campaign(Vec::new());
        winget.spec = UpdateSpec { include_os: false, third_party: vec![select("winget")], ..UpdateSpec::default() };
        assert!(f.store.create(&winget, USER).await.is_err());
        // Pinned sources are for the OS.
        let mut pinned = flatpak.clone();
        pinned.sources = Some(SourcesPin {
            mode: SourcesMode::Replace,
            mirrors: vec![PinnedMirror { name: "debian-12".into(), snapshot: "20261101".into() }],
        });
        assert!(f.store.create(&pinned, USER).await.is_err());
    }
    #[sqlx::test]
    async fn waves_advance_on_results_and_complete(pool: PgPool) {
        let f = Fleet::new(&pool, 3).await;
        let runner = Runner::new(pool.clone());
        let now = Timestamp::now();
        let id = f.start(&f.campaign(vec![WaveSpec::Size(1)])).await;
        assert_eq!(f.state(id).await, (CampaignState::Scheduled, None));

        assert_eq!(queued(runner.advance(id, now).await.unwrap()), ["agent-1"]);
        assert_eq!(f.state(id).await, (CampaignState::Running, Some(0)));
        let command = f.commands.get(f.command_of(id, 0).await).await.unwrap().unwrap();
        assert_eq!(command.campaign_id, Some(id));
        assert_eq!(command.requested_by, None);
        let payload = ApplyUpdates::decode(command.payload.as_slice()).unwrap();
        assert_eq!(payload.packages, ["openssl"]);
        // Waiting for the result queues nothing more.
        assert_eq!(runner.advance(id, now).await.unwrap(), Step::Idle);
        assert_eq!(f.commands(id).await, [(0, State::Queued)]);

        f.report(id, 0, CommandStatus::Succeeded).await;
        let mut peers = queued(runner.advance(id, now).await.unwrap());
        peers.sort();
        assert_eq!(peers, ["agent-2", "agent-3"]);
        assert_eq!(f.state(id).await, (CampaignState::Running, Some(1)));
        f.report(id, 1, CommandStatus::Succeeded).await;
        assert_eq!(runner.advance(id, now).await.unwrap(), Step::Idle);
        f.report(id, 2, CommandStatus::Succeeded).await;
        assert_eq!(runner.advance(id, now).await.unwrap(), Step::Completed);
        let row = f.store.get(id).await.unwrap().unwrap();
        assert_eq!(row.state, CampaignState::Completed);
        assert!(row.finished_at.is_some());
        // Final campaigns are left alone.
        assert_eq!(runner.advance(id, now).await.unwrap(), Step::Idle);
        assert_eq!(
            f.audit(id).await,
            [
                "campaign.create", "campaign.start", "campaign.queue", "campaign.wave_finish",
                "campaign.queue", "campaign.wave_finish", "campaign.complete"
            ]
        );
    }

    #[sqlx::test]
    async fn commands_are_queued_only_inside_a_window(pool: PgPool) {
        let f = Fleet::new(&pool, 2).await;
        let runner = Runner::new(pool.clone());
        let mut new = f.campaign(vec![WaveSpec::Size(1)]);
        new.windows = vec![
            Window::Once {
                starts_at: at("2026-11-02T22:00:00Z"),
                ends_at: at("2026-11-02T23:00:00Z"),
            },
            // Saturdays 22:00 to 02:00 UTC.
            Window::Weekly {
                weekdays: vec![6],
                start: "22:00".parse().unwrap(),
                end: "02:00".parse().unwrap(),
                timezone: "UTC".into(),
            },
        ];
        let id = f.start(&new).await;
        // Friday, outside both windows.
        runner.tick(at("2026-10-30T23:00:00Z")).await;
        assert_eq!(f.state(id).await, (CampaignState::Scheduled, None));
        assert!(f.commands(id).await.is_empty());
        // Sunday 01:59:30: under a minute left.
        assert_eq!(runner.advance(id, at("2026-11-01T01:59:30Z")).await.unwrap(), Step::Idle);
        // Sunday 01:30, in Saturday's window: the TTL ends with it.
        queued(runner.advance(id, at("2026-11-01T01:30:00Z")).await.unwrap());
        let first = f.commands.get(f.command_of(id, 0).await).await.unwrap().unwrap();
        let ttl = first.expires_at - first.issued_at;
        assert!((ttl - SignedDuration::from_mins(30)).abs() < SignedDuration::from_secs(2), "{ttl}");

        // The next wave waits for the next window, here the one-off one,
        // which caps the TTL below `command_ttl`.
        f.report(id, 0, CommandStatus::Succeeded).await;
        assert_eq!(runner.advance(id, at("2026-11-02T12:00:00Z")).await.unwrap(), Step::Idle);
        assert_eq!(f.state(id).await, (CampaignState::Running, Some(0)));
        queued(runner.advance(id, at("2026-11-02T22:15:00Z")).await.unwrap());
        assert_eq!(f.state(id).await, (CampaignState::Running, Some(1)));
        let second = f.commands.get(f.command_of(id, 1).await).await.unwrap().unwrap();
        let ttl = second.expires_at - second.issued_at;
        assert!((ttl - SignedDuration::from_mins(45)).abs() < SignedDuration::from_secs(2), "{ttl}");
    }

    #[sqlx::test]
    async fn a_failure_stops_the_campaign_and_in_flight_commands_finish(pool: PgPool) {
        let f = Fleet::new(&pool, 4).await;
        let runner = Runner::new(pool.clone());
        let now = Timestamp::now();
        let id = f.start(&f.campaign(vec![WaveSpec::Size(3)])).await;
        queued(runner.advance(id, now).await.unwrap());
        // web-1 fails, web-2 is still running, web-3 not sent yet.
        f.report(id, 0, CommandStatus::Failed).await;
        let in_flight = f.command_of(id, 1).await;
        assert!(f.commands.mark_sent(in_flight).await.unwrap());

        assert_eq!(runner.advance(id, now).await.unwrap(), Step::Failed);
        let row = f.store.get(id).await.unwrap().unwrap();
        assert_eq!(row.state, CampaignState::Failed);
        assert_eq!(row.error.as_deref(), Some("wave 0: 1 of 3 servers failed"));
        assert_eq!(
            f.commands(id).await,
            [(0, State::Failed), (1, State::Sent), (2, State::Cancelled)]
        );
        // Nothing more is queued, and the late result is still recorded.
        runner.tick(now).await;
        f.commands
            .record(
                "agent-2",
                &CommandResult {
                    command_id: in_flight.to_string(),
                    status: CommandStatus::Succeeded as i32,
                    ..CommandResult::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(f.commands(id).await.len(), 3);
        assert_eq!(f.commands(id).await[1], (1, State::Succeeded));
        assert_eq!(f.audit(id).await.last().unwrap(), "campaign.fail");
    }

    #[sqlx::test]
    async fn a_percentage_threshold_tolerates_some_failures(pool: PgPool) {
        let f = Fleet::new(&pool, 3).await;
        let runner = Runner::new(pool.clone());
        let now = Timestamp::now();
        let mut new = f.campaign(vec![WaveSpec::Size(2)]);
        new.failure_threshold = FailureThreshold { value: 50, unit: FailureUnit::Percent };
        let id = f.start(&new).await;
        queued(runner.advance(id, now).await.unwrap());
        f.report(id, 0, CommandStatus::Failed).await;
        f.report(id, 1, CommandStatus::Succeeded).await;
        // 1 of 2 is not more than 50 %: the next wave goes.
        assert_eq!(queued(runner.advance(id, now).await.unwrap()), ["agent-3"]);
        // 1 of 1 is.
        f.report(id, 2, CommandStatus::Rejected).await;
        assert_eq!(runner.advance(id, now).await.unwrap(), Step::Failed);
    }

    #[sqlx::test]
    async fn steps_are_idempotent_across_restarts_and_pauses(pool: PgPool) {
        let f = Fleet::new(&pool, 2).await;
        let now = Timestamp::now();
        let id = f.start(&f.campaign(Vec::new())).await;
        // Two runners, as after a restart or with two server processes.
        let (first, second) = (Runner::new(pool.clone()), Runner::new(pool.clone()));
        tokio::join!(first.tick(now), second.tick(now));
        first.tick(now).await;
        second.tick(now).await;
        assert_eq!(f.commands(id).await, [(0, State::Queued), (1, State::Queued)]);

        // web-1 starts, then the campaign is paused: web-2's unsent
        // command is cancelled and nothing is queued while paused.
        let running = f.command_of(id, 0).await;
        assert!(f.commands.mark_sent(running).await.unwrap());
        f.store.act(id, Action::Pause, USER).await.unwrap();
        first.tick(now).await;
        assert_eq!(f.commands(id).await, [(0, State::Sent), (1, State::Cancelled)]);
        // On resume web-2 gets a new command, once.
        f.store.act(id, Action::Resume, USER).await.unwrap();
        assert_eq!(queued(second.advance(id, now).await.unwrap()), ["agent-2"]);
        first.tick(now).await;
        assert_eq!(
            f.commands(id).await,
            [(0, State::Sent), (1, State::Cancelled), (1, State::Queued)]
        );
    }

    #[sqlx::test]
    async fn campaign_commands_respect_one_in_flight_per_server(pool: PgPool) {
        let f = Fleet::new(&pool, 1).await;
        let runner = Runner::new(pool.clone());
        // A manual update is in flight on web-1.
        let manual = f
            .commands
            .enqueue(&NewCommand {
                server_id: f.servers[0].0,
                kind: "apply_updates".into(),
                payload: Vec::new(),
                ttl: Duration::from_secs(600),
                requested_by: None,
                campaign_id: None,
            })
            .await
            .unwrap();
        assert!(f.commands.mark_sent(manual.id).await.unwrap());
        let id = f.start(&f.campaign(Vec::new())).await;
        queued(runner.advance(id, Timestamp::now()).await.unwrap());
        // Queued behind it: the dispatcher cannot send it yet.
        let command = f.command_of(id, 0).await;
        assert!(!f.commands.mark_sent(command).await.unwrap());
        assert_eq!(f.commands.next("agent-1").await.unwrap().unwrap().id, manual.id);
    }

    #[sqlx::test]
    async fn servers_revoked_since_creation_count_as_failed(pool: PgPool) {
        let f = Fleet::new(&pool, 2).await;
        let runner = Runner::new(pool.clone());
        let now = Timestamp::now();
        let mut new = f.campaign(Vec::new());
        new.failure_threshold = FailureThreshold { value: 1, unit: FailureUnit::Count };
        let id = f.start(&new).await;
        sqlx::query("UPDATE servers SET revoked_at = now() WHERE id = $1")
            .bind(f.servers[0].0)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(queued(runner.advance(id, now).await.unwrap()), ["agent-2"]);
        let error: Option<String> = sqlx::query_scalar(
            "SELECT error FROM campaign_targets WHERE campaign_id = $1 AND server_id = $2",
        )
        .bind(id)
        .bind(f.servers[0].0)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(error.as_deref(), Some("server revoked"));
        f.report(id, 1, CommandStatus::Succeeded).await;
        assert_eq!(runner.advance(id, now).await.unwrap(), Step::Completed);
    }

    #[sqlx::test]
    async fn a_host_that_lost_its_package_manager_leaves_without_failing(pool: PgPool) {
        let f = Fleet::new(&pool, 3).await;
        let runner = Runner::new(pool.clone());
        let now = Timestamp::now();
        let mut new = f.campaign(vec![WaveSpec::Size(2), WaveSpec::Size(1)]);
        new.failure_threshold = FailureThreshold { value: 0, unit: FailureUnit::Count };
        let id = f.start(&new).await;
        sqlx::query("UPDATE servers SET package_updates = false WHERE hostname <> 'web-1'")
            .execute(&pool)
            .await
            .unwrap();

        assert_eq!(queued(runner.advance(id, now).await.unwrap()), ["agent-1"]);
        f.report(id, 0, CommandStatus::Succeeded).await;
        // The second wave has nobody left and passes through.
        runner.advance(id, now).await.unwrap();
        runner.advance(id, now).await.unwrap();
        assert_eq!(f.state(id).await.0, CampaignState::Completed);
        assert_eq!(f.commands(id).await, [(0, State::Succeeded)]);
    }

    #[sqlx::test]
    async fn agent_campaigns_send_self_updates_to_linux_and_windows(pool: PgPool) {
        let f = Fleet::new(&pool, 2).await;
        let runner = Runner::new(pool.clone());
        let now = Timestamp::now();
        let mut new = f.campaign(vec![WaveSpec::Size(2)]);
        new.spec = UpdateSpec::default();
        new.agent_version = Some("0.3.0".parse().unwrap());
        let id = f.start(&new).await;
        // Windows agents update through their update service.
        sqlx::query("UPDATE servers SET os_family = 'windows' WHERE hostname = 'web-2'")
            .execute(&pool)
            .await
            .unwrap();
        let mut peers = queued(runner.advance(id, now).await.unwrap());
        peers.sort();
        assert_eq!(peers, ["agent-1", "agent-2"]);
        let command = f.commands.get(f.command_of(id, 0).await).await.unwrap().unwrap();
        assert_eq!(command.kind, "self_update");
        let payload = SelfUpdate::decode(command.payload.as_slice()).unwrap();
        assert_eq!(payload.version, "0.3.0");
        assert_eq!(
            payload.base_urls,
            ["https://github.com/Kidoly/monitorflow/releases/download/v0.3.0/"]
        );
        let windows = f.commands.get(f.command_of(id, 1).await).await.unwrap().unwrap();
        assert_eq!(windows.kind, "self_update");

        // Package options do not mix with an agent version.
        let mut mixed = f.campaign(vec![]);
        mixed.agent_version = Some("0.3.0".parse().unwrap());
        assert!(f.store.create(&mixed, USER).await.is_err());
    }

    #[sqlx::test]
    async fn servers_never_reached_are_set_aside_then_given_up_without_failing(pool: PgPool) {
        let f = Fleet::new(&pool, 3).await;
        let runner = Runner::new(pool.clone());
        // Commands that expire before their agent took them.
        let expire = |command: Uuid| {
            let pool = pool.clone();
            async move {
                sqlx::query(
                    "UPDATE commands SET state = 'expired', finished_at = now(),
                         error = 'not delivered before expiry'
                     WHERE id = $1 AND sent_at IS NULL",
                )
                .bind(command)
                .execute(&pool)
                .await
                .unwrap();
            }
        };
        let statuses = |id: Uuid| {
            let pool = pool.clone();
            async move {
                query::targets(&pool, id)
                    .await
                    .unwrap()
                    .iter()
                    .map(|t| (t.hostname.clone(), t.status()))
                    .collect::<Vec<_>>()
            }
        };

        // Without it, the first server not reached fails the campaign.
        let plain = f.start(&f.campaign(Vec::new())).await;
        runner.advance(plain, Timestamp::now()).await.unwrap();
        expire(f.command_of(plain, 2).await).await;
        assert_eq!(
            runner.advance(plain, Timestamp::now()).await.unwrap(),
            Step::Failed
        );

        let mut new = f.campaign(Vec::new());
        new.name = "offline".into();
        new.retry_offline = true;
        let id = f.start(&new).await;
        assert_eq!(
            queued(runner.advance(id, Timestamp::now()).await.unwrap()).len(),
            3
        );
        // web-1 updates; web-2 and web-3 are offline for the whole window.
        f.report(id, 0, CommandStatus::Succeeded).await;
        expire(f.command_of(id, 1).await).await;
        expire(f.command_of(id, 2).await).await;
        // Set aside rather than failed, and queued again; the run waits.
        let again = queued(runner.advance(id, Timestamp::now()).await.unwrap());
        assert_eq!(again, ["agent-2", "agent-3"]);
        assert_eq!(f.state(id).await.0, CampaignState::Running);
        assert_eq!(
            statuses(id).await,
            [
                ("web-1".to_owned(), "succeeded"),
                ("web-2".to_owned(), "set_aside"),
                ("web-3".to_owned(), "set_aside")
            ]
        );
        let counts = query::counts(&pool, &[id]).await.unwrap();
        assert_eq!((counts[0].failed, counts[0].set_aside), (0, 2));

        // web-2 is reached at last; web-3 is not, at one more try (without
        // windows, the one more window): given up, and the campaign ends
        // without failing, its threshold of 0 notwithstanding.
        f.report(id, 1, CommandStatus::Succeeded).await;
        expire(f.command_of(id, 2).await).await;
        assert_eq!(
            runner.advance(id, Timestamp::now()).await.unwrap(),
            Step::Completed
        );
        assert_eq!(f.state(id).await.0, CampaignState::Completed);
        assert_eq!(
            statuses(id).await,
            [
                ("web-1".to_owned(), "succeeded"),
                ("web-2".to_owned(), "succeeded"),
                ("web-3".to_owned(), "expired")
            ]
        );
        let counts = query::counts(&pool, &[id]).await.unwrap();
        assert_eq!(
            (
                counts[0].succeeded,
                counts[0].failed,
                counts[0].expired,
                counts[0].set_aside
            ),
            (2, 1, 1, 0)
        );
        assert_eq!(
            f.commands(id).await,
            [
                (0, State::Succeeded),
                (1, State::Expired),
                (1, State::Succeeded),
                (2, State::Expired),
                (2, State::Expired)
            ]
        );
        // Run again on the servers left: web-3 alone.
        f.store.relaunch(id, true, USER).await.unwrap();
        let targets: Vec<Uuid> =
            sqlx::query_scalar("SELECT server_id FROM campaign_targets WHERE campaign_id = $1")
                .bind(id)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(targets, [f.servers[2].0]);
    }

    #[sqlx::test]
    async fn a_server_set_aside_is_tried_in_its_window_then_the_next(pool: PgPool) {
        let f = Fleet::new(&pool, 1).await;
        let runner = Runner::new(pool.clone());
        // Every day, from an hour ago to an hour from now in UTC; its
        // commands may wait 15 minutes.
        let now = Timestamp::now();
        let local = |at: Timestamp| at.utc().strftime("%H:%M").to_string();
        let mut new = f.campaign(Vec::new());
        new.retry_offline = true;
        new.command_ttl = Duration::from_secs(900);
        new.windows = vec![serde_json::from_value(serde_json::json!({
            "kind": "weekly", "weekdays": [1, 2, 3, 4, 5, 6, 7],
            "start": local(now.saturating_sub(SignedDuration::from_hours(1))),
            "end": local(now.saturating_add(SignedDuration::from_hours(1))),
            "timezone": "UTC"
        }))
        .unwrap()];
        let id = f.start(&new).await;
        runner.advance(id, now).await.unwrap();
        let first = f.command_of(id, 0).await;
        sqlx::query("UPDATE commands SET state = 'expired', finished_at = now() WHERE id = $1")
            .bind(first)
            .execute(&pool)
            .await
            .unwrap();
        // Still in the window it was set aside in: tried again there.
        assert_eq!(queued(runner.advance(id, now).await.unwrap()), ["agent-1"]);
        let second = f.command_of(id, 0).await;
        assert_ne!(second, first);
        let state: Option<String> =
            sqlx::query_scalar("SELECT aside_state FROM campaign_targets WHERE campaign_id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(state.as_deref(), Some("waiting"));
        // A command of tomorrow's window, not reached either: given up.
        sqlx::query(
            "UPDATE commands SET state = 'expired', finished_at = now(),
                 issued_at = issued_at + interval '1 day', expires_at = expires_at + interval '1 day'
             WHERE id = $1",
        )
        .bind(second)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(runner.advance(id, now).await.unwrap(), Step::Completed);
    }
}

/// Local snapshots before updates (ADR-0094).
mod snapshots {
    use monitorflow_common::proto::v1::{StorageReport, TakeSnapshot, Volume, VolumeKind};
    use monitorflow_server::remediation::snapshot::local;

    use super::*;

    const GIB: u64 = 1 << 30;

    fn storage(kind: VolumeKind) -> StorageReport {
        StorageReport {
            volumes: vec![Volume {
                mount_point: "/".into(),
                fs_type: "ext4".into(),
                kind: kind.into(),
                source: "vg0/root".into(),
                size_bytes: 20 * GIB,
                free_bytes: 40 * GIB,
                pool_bytes: 100 * GIB,
                metadata_percent: 10.0,
            }],
            ..StorageReport::default()
        }
    }

    /// `(kind, state)` of server `i`'s campaign commands, oldest first.
    async fn kinds(f: &Fleet, campaign: Uuid, i: usize) -> Vec<(String, State)> {
        sqlx::query_as(
            "SELECT kind, state FROM commands WHERE campaign_id = $1 AND server_id = $2
             ORDER BY issued_at, id",
        )
        .bind(campaign)
        .bind(f.servers[i].0)
        .fetch_all(&f.pool)
        .await
        .unwrap()
    }

    /// Server `i` reports `status` for its snapshot command.
    async fn snapshot_ends(f: &Fleet, campaign: Uuid, i: usize, status: CommandStatus) -> Uuid {
        let id: Uuid = sqlx::query_scalar(
            "SELECT snapshot_command_id FROM campaign_targets
             WHERE campaign_id = $1 AND server_id = $2",
        )
        .bind(campaign)
        .bind(f.servers[i].0)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert!(f.commands.mark_sent(id).await.unwrap());
        let result = CommandResult {
            command_id: id.to_string(),
            exit_code: i32::from(status != CommandStatus::Succeeded),
            status: status as i32,
            error: if status == CommandStatus::Succeeded {
                String::new()
            } else {
                "no snapshot: volume group vg0 has 0 B free".into()
            },
            ..CommandResult::default()
        };
        f.commands.record(&f.servers[i].1, &result).await.unwrap();
        id
    }

    db_tests! {
        #[sqlx::test]
        async fn the_campaign_takes_a_local_snapshot_when_there_is_no_proxmox_vm(pool: PgPool) {
            let f = Fleet::new(&pool, 3).await;
            // web-1 on thin LVM, web-2 too but mapped to a Proxmox VM,
            // web-3 on a plain partition.
            local::store(&pool, f.servers[0].0, Some(&storage(VolumeKind::LvmThin))).await.unwrap();
            local::store(&pool, f.servers[1].0, Some(&storage(VolumeKind::LvmThin))).await.unwrap();
            local::store(&pool, f.servers[2].0, Some(&storage(VolumeKind::Plain))).await.unwrap();
            sqlx::query("INSERT INTO server_proxmox_vms (server_id, cluster, node, vmid) VALUES ($1, 'pve', 'pve1', 101)")
                .bind(f.servers[1].0)
                .execute(&pool)
                .await
                .unwrap();
            let runner = Runner::new(pool.clone()).with_proxmox(true);
            let now = Timestamp::now();
            let id = f.start(&f.campaign(vec![WaveSpec::Size(3)])).await;

            assert_eq!(queued(runner.advance(id, now).await.unwrap()).len(), 3);
            let snapshot = ("take_snapshot".to_owned(), State::Queued);
            let update = ("apply_updates".to_owned(), State::Queued);
            assert_eq!(kinds(&f, id, 0).await, std::slice::from_ref(&snapshot));
            assert_eq!(kinds(&f, id, 1).await, std::slice::from_ref(&update));
            assert_eq!(kinds(&f, id, 2).await, std::slice::from_ref(&update));
            let row = f.commands.get(
                sqlx::query_scalar("SELECT snapshot_command_id FROM campaign_targets WHERE server_id = $1")
                    .bind(f.servers[0].0)
                    .fetch_one(&pool)
                    .await
                    .unwrap(),
            ).await.unwrap().unwrap();
            let name = TakeSnapshot::decode(row.payload.as_slice()).unwrap().name;
            assert_eq!(name, local::campaign_name(id));
            // The snapshot's TTL is capped.
            assert!(row.expires_at - row.issued_at <= SignedDuration::from_mins(10));

            // Nothing more while the snapshot runs; the update once it is taken.
            assert_eq!(runner.advance(id, now).await.unwrap(), Step::Idle);
            snapshot_ends(&f, id, 0, CommandStatus::Succeeded).await;
            assert_eq!(queued(runner.advance(id, now).await.unwrap()), ["agent-1"]);
            assert_eq!(
                kinds(&f, id, 0).await,
                [("take_snapshot".to_owned(), State::Succeeded), update]
            );
        }

        #[sqlx::test]
        async fn with_proxmox_off_a_mapping_does_not_stop_the_local_snapshot(pool: PgPool) {
            let f = Fleet::new(&pool, 1).await;
            local::store(&pool, f.servers[0].0, Some(&storage(VolumeKind::LvmThin))).await.unwrap();
            sqlx::query("INSERT INTO server_proxmox_vms (server_id, cluster, node, vmid) VALUES ($1, 'pve', 'pve1', 101)")
                .bind(f.servers[0].0)
                .execute(&pool)
                .await
                .unwrap();
            let runner = Runner::new(pool.clone()).with_proxmox(false);
            let id = f.start(&f.campaign(vec![WaveSpec::Size(1)])).await;
            assert_eq!(queued(runner.advance(id, Timestamp::now()).await.unwrap()), ["agent-1"]);
            assert_eq!(kinds(&f, id, 0).await, [("take_snapshot".to_owned(), State::Queued)]);
        }

        #[sqlx::test]
        async fn a_failed_snapshot_fails_the_server_without_updating_it(pool: PgPool) {
            let f = Fleet::new(&pool, 1).await;
            local::store(&pool, f.servers[0].0, Some(&storage(VolumeKind::Lvm))).await.unwrap();
            let runner = Runner::new(pool.clone());
            let now = Timestamp::now();
            let id = f.start(&f.campaign(vec![WaveSpec::Size(1)])).await;

            assert_eq!(queued(runner.advance(id, now).await.unwrap()), ["agent-1"]);
            snapshot_ends(&f, id, 0, CommandStatus::Failed).await;
            // One step records the failure, the next counts it.
            assert_eq!(runner.advance(id, now).await.unwrap(), Step::Queued(Vec::new()));
            assert_eq!(runner.advance(id, now).await.unwrap(), Step::Failed);
            let error: Option<String> = sqlx::query_scalar("SELECT error FROM campaign_targets WHERE campaign_id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(
                error.as_deref(),
                Some("the snapshot before the update failed: no snapshot: volume group vg0 has 0 B free")
            );
            assert_eq!(kinds(&f, id, 0).await, [("take_snapshot".to_owned(), State::Failed)]);
        }
    }
}
