//! Repositories assigned to sites and servers (ADR-0238): who may, what
//! each server is sent, what it is told when it cannot take one, and that
//! mirrors, campaigns and logins keep their rules.
//! Ignored without `DATABASE_URL`.

mod api_support;
#[macro_use]
mod shared;

use std::sync::Arc;

use axum::http::StatusCode;
use monitorflow_common::command::CONFIGURE_SOURCES;
use monitorflow_common::openpgp::testing;
use monitorflow_common::proto::v1::configure_sources::Mode;
use monitorflow_common::proto::v1::ConfigureSources;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::{ApiSettings, ApiState, Role};
use monitorflow_server::grpc::Registry;
use monitorflow_server::live_settings::Live;
use monitorflow_server::mirror::{Invocation, Layout, Mirrors, Output, RunError, Runner};
use monitorflow_server::repositories::apply::{self, Context};
use prost::Message;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// gpg with the mirrors' signing key.
struct FakeGpg;

#[async_trait::async_trait]
impl Runner for FakeGpg {
    async fn run(&self, _: &Invocation) -> Result<Output, RunError> {
        Ok(Output {
            success: true,
            status: "exit status: 0".into(),
            stdout: "sec:u:4096:1:X:1::::::scESC:\nfpr:::::::::FPR1:\n".into(),
            stderr: String::new(),
        })
    }
}

struct Harness {
    pool: PgPool,
    context: Context,
    customer: Uuid,
    site: Uuid,
    web: Uuid,
    old: Uuid,
    rocky: Uuid,
    admin: String,
    _dir: tempfile::TempDir,
}

impl Harness {
    async fn new(pool: &PgPool) -> Self {
        monitorflow_server::secrets::install_for_tests();
        let one = |sql: &'static str| sqlx::query_scalar::<_, Uuid>(sql);
        let customer = one("INSERT INTO customers (name) VALUES ('acme') RETURNING id")
            .fetch_one(pool)
            .await
            .unwrap();
        let site = one("INSERT INTO sites (name, customer_id) VALUES ('paris', $1) RETURNING id")
            .bind(customer)
            .fetch_one(pool)
            .await
            .unwrap();
        let server = |name: &'static str, os: &'static str, direct: bool| {
            let family = if os.starts_with("debian") {
                "debian"
            } else {
                "rhel"
            };
            one(
                "INSERT INTO servers (peer_id, site_id, hostname, os_family, os_version,
                     direct_repositories)
                 VALUES ($1, $2, $1, $3, $4, $5) RETURNING id",
            )
            .bind(name)
            .bind(site)
            .bind(family)
            .bind(os)
            .bind(direct)
            .fetch_one(pool)
        };
        let web = server("web-01", "debian 12", true).await.unwrap();
        let old = server("old-01", "debian 12", false).await.unwrap();
        let rocky = server("rocky-01", "rocky 9.4", true).await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::new(dir.path());
        std::fs::create_dir_all(layout.keys()).unwrap();
        std::fs::write(layout.public_key(), testing::key(9).0).unwrap();
        let context = Context {
            pool: pool.clone(),
            live: Live::default().with_mirror_url(Some("http://mf.example:7480")),
            mirrors: Some(Mirrors::new(pool.clone(), Arc::new(FakeGpg), layout)),
        };
        let scope = GrantScope::Customer(customer);
        let admin = api_support::login(pool, "admin", Role::Administrator, scope).await;
        Self {
            pool: pool.clone(),
            context,
            customer,
            site,
            web,
            old,
            rocky,
            admin,
            _dir: dir,
        }
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        self.send_as(&self.admin, method, uri, body).await
    }

    async fn send_as(
        &self,
        cookie: &str,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let settings = ApiSettings {
            live: self.context.live.clone(),
            ..ApiSettings::default()
        };
        let state = ApiState::new(self.pool.clone(), Registry::default(), settings)
            .with_mirrors(self.context.mirrors.clone().unwrap());
        api_support::send_to(state, method, uri, cookie, body).await
    }

    /// An apt repository of the customer, with a login when given.
    async fn repository(&self, name: &str, login: Option<Value>) -> String {
        let (armored, fingerprint) = testing::key(1);
        let body = json!({
            "customer_id": self.customer,
            "name": name,
            "family": "apt",
            "url": "https://download.example.com/linux/debian",
            "suite": "bookworm",
            "components": ["stable"],
            "key": {"armored": armored, "fingerprint": fingerprint},
            "credentials": login,
        });
        let (status, made) = self.send("POST", "/api/repositories", Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{made}");
        made["id"].as_str().unwrap().to_owned()
    }

    fn uri(&self, server: Uuid) -> String {
        format!("/api/servers/{server}/repositories")
    }

    async fn assign(&self, server: Uuid, repository: &str) -> Value {
        let body = json!({"repository_id": repository});
        let (status, view) = self.send("POST", &self.uri(server), Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{view}");
        view
    }

    /// The last command of `server`: its ID, kind, state and spec.
    async fn last(&self, server: Uuid) -> (Uuid, String, String, ConfigureSources) {
        let (id, kind, state, payload): (Uuid, String, String, Vec<u8>) = sqlx::query_as(
            "SELECT id, kind, state, payload FROM commands WHERE server_id = $1
             ORDER BY issued_at DESC LIMIT 1",
        )
        .bind(server)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let spec = if kind == CONFIGURE_SOURCES {
            ConfigureSources::decode(&*payload).unwrap()
        } else {
            ConfigureSources::default()
        };
        (id, kind, state, spec)
    }

    async fn count(&self, server: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM commands WHERE server_id = $1")
            .bind(server)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// Ends the last command of `server`.
    async fn finish(&self, server: Uuid, state: &str, error: Option<&str>) {
        let (id, ..) = self.last(server).await;
        sqlx::query(
            "UPDATE commands SET state = $2, error = $3, sent_at = now(), finished_at = now()
             WHERE id = $1",
        )
        .bind(id)
        .bind(state)
        .bind(error)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// One turn of the loop.
    async fn turn(&self) -> usize {
        apply::apply(&self.context, None, None, false)
            .await
            .unwrap()
    }

    /// `(state, code)` of each repository of `server`, by name.
    async fn states(&self, server: Uuid) -> Vec<(String, Value)> {
        let (status, view) = self.send("GET", &self.uri(server), None).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        view["repositories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["state"].as_str().unwrap().to_owned(), r["code"].clone()))
            .collect()
    }

    /// The mirrors of Debian 12, published.
    async fn debian_mirrors(&self) {
        sqlx::query(
            "INSERT INTO mirrors (name, family, upstream_url, distribution, components)
             VALUES ('debian-12', 'apt', 'https://deb.debian.org/debian', 'bookworm', '{main}'),
                    ('debian-12-updates', 'apt', 'https://deb.debian.org/debian',
                     'bookworm-updates', '{main}'),
                    ('debian-12-security', 'apt', 'https://deb.debian.org/debian-security',
                     'bookworm-security', '{main}')",
        )
        .execute(&self.pool)
        .await
        .unwrap();
        self.publish().await;
    }

    async fn publish(&self) {
        sqlx::query(
            "INSERT INTO mirror_snapshots (mirror_id, name, state, published_at)
             SELECT id, 's1', 'published', now() FROM mirrors m WHERE NOT EXISTS
                 (SELECT 1 FROM mirror_snapshots s WHERE s.mirror_id = m.id)",
        )
        .execute(&self.pool)
        .await
        .unwrap();
    }
}

db_tests! {
    #[sqlx::test]
    async fn a_server_gets_a_repository_and_loses_it(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let docker = h.repository("Docker", None).await;
        let view = h.assign(h.web, &docker).await;
        assert_eq!(view["repositories"][0]["state"], "pending");
        assert_eq!(view["repositories"][0]["code"], "sending");
        assert_eq!(view["repositories"][0]["assigned_to"], "server");

        let (_, kind, _, spec) = h.last(h.web).await;
        assert_eq!(kind, "configure_sources");
        assert_eq!(spec.mode(), Mode::Add);
        assert!(spec.apt.is_empty() && spec.keys.is_empty() && spec.mirror_base_url.is_empty());
        assert_eq!(spec.direct[0].slug, "docker");
        assert_eq!(spec.direct[0].key.as_ref().unwrap().fingerprint, testing::key(1).1);
        // The loop has nothing to add while it is on its way, nor after.
        assert_eq!(h.turn().await, 0);
        h.finish(h.web, "succeeded", None).await;
        assert_eq!(h.turn().await, 0);
        assert_eq!(h.states(h.web).await, [("applied".to_owned(), Value::Null)]);
        // It does not count as using a mirror.
        let (_, sources) = h.send("GET", &format!("/api/servers/{}/sources", h.web), None).await;
        assert_eq!(sources["using"], "own");

        // Twice, and while in use.
        let body = json!({"repository_id": docker});
        let (status, _) = h.send("POST", &h.uri(h.web), Some(body)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (status, error) = h.send("DELETE", &format!("/api/repositories/{docker}"), None).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(error.to_string().contains("1 server"), "{error}");

        // A changed repository is sent again.
        let uri = format!("/api/repositories/{docker}");
        let (status, _) = h.send("PATCH", &uri, Some(json!({"components": ["test"]}))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(h.last(h.web).await.3.direct[0].components, ["test"]);
        h.finish(h.web, "succeeded", None).await;

        let one = format!("{}/{docker}", h.uri(h.web));
        assert_eq!(h.send("DELETE", &one, None).await.0, StatusCode::NO_CONTENT);
        assert_eq!(h.last(h.web).await.1, "revert_sources");
        let (_, view) = h.send("GET", &h.uri(h.web), None).await;
        assert_eq!(view["repositories"], json!([]));
        assert_eq!(view["leaving"][0]["name"], "Docker");
        h.finish(h.web, "succeeded", None).await;
        assert_eq!(h.turn().await, 0);
        let (_, view) = h.send("GET", &h.uri(h.web), None).await;
        assert_eq!(view["leaving"], json!([]));
        assert_eq!(h.send("DELETE", &one, None).await.0, StatusCode::NOT_FOUND);
        assert_eq!(h.send("DELETE", &uri, None).await.0, StatusCode::NO_CONTENT);

        let audited: Vec<(String, Value)> = sqlx::query_as(
            "SELECT action, details FROM audit_log WHERE action LIKE 'repository.%assign' ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(audited[0].0, "repository.assign");
        assert_eq!(audited[0].1["key_fingerprint"], testing::key(1).1);
        assert_eq!(audited[1].0, "repository.unassign");
    }

    #[sqlx::test]
    async fn a_login_is_only_in_the_command_that_leaves(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let login = json!({"username": "sub-0123", "password": "s3cr3t"});
        let vendor = h.repository("Vendor", Some(login)).await;
        let view = h.assign(h.web, &vendor).await;
        assert_eq!(view["repositories"][0]["credentials"], true);

        let (id, kind, _, spec) = h.last(h.web).await;
        assert!(spec.direct[0].login);
        let payload = spec.encode_to_vec();
        let (_, command) = h.send("GET", &format!("/api/commands/{id}"), None).await;
        assert_eq!(command["parameters"]["direct"][0]["credentials"], true);
        let audit: Vec<String> = sqlx::query_scalar("SELECT details::text FROM audit_log")
            .fetch_all(&pool)
            .await
            .unwrap();
        let everywhere = [view.to_string(), command.to_string(), audit.join("\n"),
            String::from_utf8_lossy(&payload).into_owned()];
        for text in everywhere {
            assert!(!text.contains("s3cr3t") && !text.contains("sub-0123"), "{text}");
        }

        let sent = apply::with_logins(&pool, &kind, &payload).await.unwrap();
        let sent = ConfigureSources::decode(&*sent).unwrap();
        assert_eq!(sent.direct[0].username, "sub-0123");
        assert_eq!(sent.direct[0].password, "s3cr3t");
        // Its repository gone, the login stays empty: the agent refuses it.
        sqlx::query("DELETE FROM package_repository_assignments").execute(&pool).await.unwrap();
        sqlx::query("DELETE FROM package_repositories").execute(&pool).await.unwrap();
        let sent = apply::with_logins(&pool, &kind, &payload).await.unwrap();
        assert_eq!(sent, payload);
    }

    #[sqlx::test]
    async fn a_site_gives_its_repositories_to_the_servers_that_can_take_them(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let docker = h.repository("Docker", None).await;
        // A server alone is refused with the reason.
        for (server, why) in [(h.old, "too old"), (h.rocky, "doesn't use apt")] {
            let body = json!({"repository_id": docker});
            let (status, error) = h.send("POST", &h.uri(server), Some(body)).await;
            assert_eq!(status, StatusCode::CONFLICT);
            assert!(error.to_string().contains(why), "{error}");
        }

        let site = format!("/api/sites/{}/repositories", h.site);
        let (status, view) = h.send("POST", &site, Some(json!({"repository_id": docker}))).await;
        assert_eq!(status, StatusCode::CREATED, "{view}");
        let servers: Vec<_> = view["repositories"][0]["servers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| [&s["hostname"], &s["state"], &s["code"]])
            .collect();
        assert_eq!(
            json!(servers),
            json!([
                ["old-01", "impossible", "agent_too_old"],
                ["rocky-01", "impossible", "other_family"],
                ["web-01", "pending", "sending"],
            ])
        );
        assert_eq!((h.count(h.old).await, h.count(h.rocky).await), (0, 0));
        h.finish(h.web, "succeeded", None).await;

        // The agent is updated: the loop brings what it can now take.
        sqlx::query("UPDATE servers SET direct_repositories = true WHERE id = $1")
            .bind(h.old)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(h.turn().await, 1);
        assert_eq!(h.last(h.old).await.3.direct.len(), 1);

        // The server's own assignment outlives the site's.
        h.assign(h.web, &docker).await;
        assert_eq!(h.count(h.web).await, 1, "it has it already");
        assert_eq!(h.send("DELETE", &format!("{site}/{docker}"), None).await.0, StatusCode::NO_CONTENT);
        assert_eq!(h.states(h.web).await, [("applied".to_owned(), Value::Null)]);
        assert_eq!(h.count(h.web).await, 1);

        // Moved to another customer, it loses this one's repositories.
        let other: Uuid = sqlx::query_scalar(
            "WITH c AS (INSERT INTO customers (name) VALUES ('globex') RETURNING id)
             INSERT INTO sites (name, customer_id) SELECT 'lyon', id FROM c RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE servers SET site_id = $2 WHERE id = $1")
            .bind(h.web)
            .bind(other)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(h.turn().await, 1);
        assert_eq!(h.last(h.web).await.1, "revert_sources");
    }

    #[sqlx::test]
    async fn only_administrators_of_the_customer_change_them(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let docker = h.repository("Docker", None).await;
        let scope = GrantScope::Customer(h.customer);
        let operator = api_support::login(&pool, "op", Role::Operator, scope).await;
        let body = json!({"repository_id": docker});
        for uri in [h.uri(h.web), format!("/api/sites/{}/repositories", h.site)] {
            assert_eq!(h.send_as(&operator, "GET", &uri, None).await.0, StatusCode::OK);
            for (method, uri, body) in [
                ("POST", uri.clone(), Some(body.clone())),
                ("POST", format!("{uri}/apply"), None),
                ("DELETE", format!("{uri}/{docker}"), None),
            ] {
                let (status, _) = h.send_as(&operator, method, &uri, body).await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            }
        }

        // A global administrator sees every customer's repositories, but
        // one stays with its customer.
        let root = api_support::login(&pool, "root", Role::Administrator, GrantScope::Global).await;
        let theirs: Uuid = sqlx::query_scalar(
            "WITH c AS (INSERT INTO customers (name) VALUES ('globex') RETURNING id)
             INSERT INTO sites (name, customer_id) SELECT 'lyon', id FROM c RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let uri = format!("/api/sites/{theirs}/repositories");
        assert_eq!(h.send_as(&root, "POST", &uri, Some(body)).await.0, StatusCode::BAD_REQUEST);
    }

    #[sqlx::test]
    async fn a_failure_is_told_and_waits_for_a_person(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let docker = h.repository("Docker", None).await;
        h.assign(h.web, &docker).await;
        h.finish(h.web, "failed", Some("NO_PUBKEY 8D81803C0EBFCD88")).await;
        assert_eq!(h.turn().await, 0);
        let (_, view) = h.send("GET", &h.uri(h.web), None).await;
        assert_eq!(view["repositories"][0]["state"], "failed");
        assert_eq!(view["repositories"][0]["message"], "NO_PUBKEY 8D81803C0EBFCD88");
        // The mirrors' section does not show it as its own.
        let (_, sources) = h.send("GET", &format!("/api/servers/{}/sources", h.web), None).await;
        assert_eq!(sources["failed"], Value::Null);

        let (status, view) = h.send("POST", &format!("{}/apply", h.uri(h.web)), None).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!(view["repositories"][0]["state"], "pending");
        assert_eq!(h.count(h.web).await, 2);

        // Offline until it expired: sent again once the server is back.
        h.finish(h.web, "expired", Some("not delivered before expiry")).await;
        assert_eq!(h.turn().await, 0);
        assert_eq!(h.states(h.web).await, [("pending".to_owned(), json!("offline"))]);
        sqlx::query("UPDATE servers SET last_seen_at = now() + interval '1 second'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(h.turn().await, 1);
    }

    #[sqlx::test]
    async fn repositories_and_mirrors_come_and_go_apart(pool: PgPool) {
        let h = Harness::new(&pool).await;
        h.debian_mirrors().await;
        let docker = h.repository("Docker", None).await;
        h.assign(h.web, &docker).await;
        let sources = format!("/api/servers/{}/sources", h.web);
        // One change at a time.
        let use_mirror = format!("{sources}/use-mirror");
        let (status, _) = h.send("POST", &use_mirror, None).await;
        assert_eq!(status, StatusCode::CONFLICT);
        h.finish(h.web, "succeeded", None).await;

        // Moving to the mirrors keeps the repository.
        let (status, command) = h.send("POST", &use_mirror, None).await;
        assert_eq!(status, StatusCode::CREATED, "{command}");
        let (.., spec) = h.last(h.web).await;
        assert_eq!((spec.mode(), spec.apt.len(), spec.direct.len()), (Mode::Replace, 3, 1));
        h.finish(h.web, "succeeded", None).await;
        assert_eq!(h.turn().await, 0);
        assert_eq!(h.states(h.web).await[0].0, "applied");

        // One copied by a mirror waits for its first sync, then comes.
        let root = api_support::login(&pool, "root", Role::Administrator, GrantScope::Global).await;
        let pgdg: Uuid = sqlx::query_scalar(
            "WITH m AS (INSERT INTO mirrors (name, family, upstream_url, distribution, components)
                 VALUES ('pgdg', 'apt', 'https://apt.example.com/pgdg', 'bookworm-pgdg', '{main}')
                 RETURNING id)
             INSERT INTO package_repositories (name, slug, family, delivery, url, suite, components,
                 key_fingerprint, key_armored, mirror_id)
             SELECT 'PostgreSQL', 'pgdg', 'apt', 'mirror', 'https://apt.example.com/pgdg',
                 'bookworm-pgdg', '{main}', $1, $2, id FROM m RETURNING id",
        )
        .bind(testing::key(2).1)
        .bind(testing::key(2).0)
        .fetch_one(&pool)
        .await
        .unwrap();
        let site = format!("/api/sites/{}/repositories", h.site);
        let body = json!({"repository_id": pgdg});
        assert_eq!(h.send_as(&root, "POST", &site, Some(body)).await.0, StatusCode::CREATED);
        assert_eq!(h.states(h.web).await[1], ("pending".to_owned(), json!("copying")));
        h.publish().await;
        // The agent too old for direct ones takes it as well.
        assert_eq!(h.turn().await, 2);
        let (.., spec) = h.last(h.web).await;
        assert_eq!((spec.apt.len(), spec.direct.len()), (4, 1));
        assert_eq!(spec.repository_mirrors, ["pgdg"]);
        assert_eq!(h.last(h.old).await.3.apt.len(), 1);
        h.finish(h.web, "succeeded", None).await;
        let (_, status) = h.send("GET", &sources, None).await;
        assert_eq!(status["mirrors"].as_array().unwrap().len(), 3, "{status}");

        // Leaving the mirrors keeps both.
        let (status, command) = h.send("DELETE", &sources, None).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{command}");
        assert_eq!(command["kind"], "configure_sources");
        let (.., spec) = h.last(h.web).await;
        assert_eq!((spec.mode(), spec.apt.len(), spec.direct.len()), (Mode::Add, 1, 1));
        h.finish(h.web, "succeeded", None).await;
        let (_, status) = h.send("GET", &sources, None).await;
        assert_eq!(status["using"], "own");
    }

    #[sqlx::test]
    async fn a_campaign_keeps_the_sources_until_it_ends(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let docker = h.repository("Docker", None).await;
        let campaign: Uuid = sqlx::query_scalar(
            "INSERT INTO campaigns (name, customer_id, state, started_at)
             VALUES ('october', $1, 'running', now())
             RETURNING id",
        )
        .bind(h.customer)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO campaign_waves (campaign_id, position) VALUES ($1, 0)")
            .bind(campaign)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "WITH pin AS (INSERT INTO commands (server_id, kind, payload, state, expires_at,
                     finished_at, campaign_id)
                 VALUES ($1, 'configure_sources', $3, 'succeeded', now() + interval '1 hour', now(), $2)
                 RETURNING id)
             INSERT INTO campaign_targets (campaign_id, server_id, wave, sources_command_id)
             SELECT $2, $1, 0, id FROM pin",
        )
        .bind(h.web)
        .bind(campaign)
        .bind(ConfigureSources::default().encode_to_vec())
        .execute(&pool)
        .await
        .unwrap();
        let view = h.assign(h.web, &docker).await;
        assert_eq!(view["repositories"][0]["code"], "campaign");
        assert_eq!((h.turn().await, h.count(h.web).await), (0, 1));

        // Given back: what the campaign pinned is not taken for its mirrors.
        sqlx::query(
            "WITH back AS (INSERT INTO commands (server_id, kind, payload, state, expires_at,
                     finished_at, campaign_id)
                 VALUES ($1, 'revert_sources', '', 'succeeded', now() + interval '1 hour', now(), $2)
                 RETURNING id)
             UPDATE campaign_targets SET restore_command_id = back.id FROM back",
        )
        .bind(h.web)
        .bind(campaign)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(h.turn().await, 1);
        let (.., spec) = h.last(h.web).await;
        assert!(spec.apt.is_empty());
        assert_eq!(spec.direct.len(), 1);
    }
}
