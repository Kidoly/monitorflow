//! Package exclusions in campaigns (ADR-0237): what each server's command
//! carries from its site's, its own and the campaign's rules, and the
//! servers whose agent cannot apply them. Ignored without `DATABASE_URL`.

use std::time::Duration;

use monitorflow_common::proto::v1::{ApplyUpdates, PackageManager};
use monitorflow_common::time::Timestamp;
use monitorflow_server::campaign::{
    Action, CampaignError, CampaignStore, FailureThreshold, NewCampaign, Runner, UpdateSpec,
};
use monitorflow_server::exclusions::{self, Owner, Rule, TOO_OLD};
use prost::Message;
use sqlx::PgPool;
use uuid::Uuid;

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

/// A site of acme with web-01 to web-04, of these families, and whether
/// each agent applies exclusions and holds.
async fn fleet(pool: &PgPool, servers: &[(&str, bool, bool)]) -> (Uuid, Uuid, Vec<Uuid>) {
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
    let mut ids = Vec::new();
    for (i, (family, excludes, holds)) in servers.iter().enumerate() {
        let kinds = holds.then(|| serde_json::json!({"software": "accepted"}));
        let id = sqlx::query_scalar(
            "INSERT INTO servers (peer_id, site_id, hostname, os_family, applies_exclusions, command_kinds)
             VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
        )
        .bind(format!("agent-{}", i + 1))
        .bind(site)
        .bind(format!("web-0{}", i + 1))
        .bind(family)
        .bind(excludes)
        .bind(kinds)
        .fetch_one(pool)
        .await
        .unwrap();
        ids.push(id);
    }
    (customer, site, ids)
}

fn campaign(customer: Uuid, site: Uuid, spec: UpdateSpec) -> NewCampaign {
    NewCampaign {
        customer_id: customer,
        name: "december".into(),
        site_id: Some(site),
        tag_id: None,
        server_ids: Vec::new(),
        waves: Vec::new(),
        spec,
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

async fn set(pool: &PgPool, owner: Owner, rules: &[(&str, &str)]) {
    let rules: Vec<Rule> = rules.iter().map(|(m, p)| Rule::new(m, p)).collect();
    let mut conn = pool.acquire().await.unwrap();
    exclusions::replace(&mut conn, owner, &rules).await.unwrap();
}

/// Each target's command, decoded, or error, by hostname.
async fn outcome(pool: &PgPool, campaign: Uuid) -> Vec<(Option<ApplyUpdates>, Option<String>)> {
    let rows: Vec<(Option<Vec<u8>>, Option<String>)> = sqlx::query_as(
        "SELECT c.payload, t.error FROM campaign_targets t
         JOIN servers s ON s.id = t.server_id
         LEFT JOIN commands c ON c.id = t.command_id
         WHERE t.campaign_id = $1 ORDER BY s.hostname",
    )
    .bind(campaign)
    .fetch_all(pool)
    .await
    .unwrap();
    rows.into_iter()
        .map(|(payload, error)| {
            (
                payload.map(|p| ApplyUpdates::decode(p.as_slice()).unwrap()),
                error,
            )
        })
        .collect()
}

fn sent(apply: &ApplyUpdates) -> Vec<(PackageManager, &str)> {
    apply
        .exclude
        .iter()
        .map(|e| (e.manager(), e.pattern.as_str()))
        .collect()
}

db_tests! {
    #[sqlx::test]
    async fn each_server_gets_the_rules_of_its_site_its_own_and_the_campaigns(pool: PgPool) {
        // web-04's agent predates exclusions.
        let (customer, site, servers) = fleet(&pool, &[
            ("debian", true, true),
            ("rhel", true, true),
            ("windows", true, true),
            ("debian", false, true),
        ])
        .await;
        set(&pool, Owner::Site(site), &[("os", "linux-image-*"), ("os", "KB5034441")]).await;
        set(&pool, Owner::Server(servers[1]), &[("os", "kernel*")]).await;
        let spec = UpdateSpec {
            exclude: vec![Rule::new("os", "postgresql-16"), Rule::new("winget", "Mozilla.Firefox")],
            ..UpdateSpec::default()
        };
        let store = CampaignStore::new(pool.clone());
        let row = store.create(&campaign(customer, site, spec.clone()), USER).await.unwrap();
        assert_eq!(row.spec(), spec);
        store.act(row.id, Action::Start, USER).await.unwrap();
        Runner::new(pool.clone()).advance(row.id, Timestamp::now()).await.unwrap();

        let rows = outcome(&pool, row.id).await;
        let apply = |i: usize| rows[i].0.as_ref().unwrap();
        assert_eq!(
            sent(apply(0)),
            [(PackageManager::Apt, "linux-image-*"), (PackageManager::Apt, "postgresql-16")]
        );
        assert_eq!(
            sent(apply(1)),
            [
                (PackageManager::Dnf, "kernel*"),
                (PackageManager::Dnf, "linux-image-*"),
                (PackageManager::Dnf, "postgresql-16"),
            ]
        );
        // Windows holds them; winget is not selected, so its rule stays out.
        assert!(apply(2).exclude.is_empty());
        assert_eq!(apply(2).hold, ["KB5034441"]);
        assert!(apply(2).third_party.is_empty());
        assert_eq!(rows[3], (None, Some(TOO_OLD.to_owned())));
    }

    #[sqlx::test]
    async fn a_campaign_excludes_only_for_updates_and_nothing_it_names(pool: PgPool) {
        let (customer, site, _) = fleet(&pool, &[("debian", true, true)]).await;
        let store = CampaignStore::new(pool.clone());
        let invalid = |result: Result<_, CampaignError>| match result {
            Err(CampaignError::Invalid(why)) => why,
            other => panic!("expected invalid, got {other:?}"),
        };
        let both = UpdateSpec {
            packages: vec!["postgresql-16".into()],
            exclude: vec![Rule::new("os", "postgresql-*")],
            ..UpdateSpec::default()
        };
        assert_eq!(
            invalid(store.create(&campaign(customer, site, both), USER).await),
            "`postgresql-16` is both named and excluded"
        );
        let mut agents = campaign(customer, site, UpdateSpec {
            exclude: vec![Rule::new("os", "kernel*")],
            ..UpdateSpec::default()
        });
        agents.agent_version = Some("0.9.0".parse().unwrap());
        assert!(invalid(store.create(&agents, USER).await).contains("exclude"));
    }
}
