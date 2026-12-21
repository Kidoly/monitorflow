//! `package_repositories`: the store functions, the login sealed at rest
//! and opened only on request, short names a server could get twice, and
//! the audit of each change (ADR-0238). Ignored without `DATABASE_URL`.

use monitorflow_common::openpgp::{self, testing};
use monitorflow_server::repositories::model::Family;
use monitorflow_server::repositories::store::{self, Changes, New};
use monitorflow_server::repositories::{Credentials, Delivery, Source, StoreError};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

#[macro_use]
mod shared;

async fn customer(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO customers (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

fn docker(customer: Uuid, seed: u8) -> New {
    let (armored, _) = testing::key(seed);
    New {
        customer_id: Some(customer),
        name: "Docker CE".into(),
        slug: "docker-ce".into(),
        source: Source {
            family: Family::Apt,
            url: "https://download.docker.com/linux/debian".into(),
            suite: "bookworm".into(),
            components: vec!["stable".into()],
            architectures: vec![],
        },
        delivery: Delivery::Direct,
        key: openpgp::parse(armored.as_bytes()).unwrap(),
        credentials: None,
        template: None,
        mirror_id: None,
    }
}

async fn create(pool: &PgPool, new: &New) -> Result<store::Repository, StoreError> {
    let mut tx = pool.begin().await.unwrap();
    let created = store::create(&mut tx, new, Uuid::nil()).await?;
    tx.commit().await.unwrap();
    Ok(created)
}

async fn audit(pool: &PgPool, action: &str) -> Vec<Value> {
    sqlx::query_scalar("SELECT details FROM audit_log WHERE action = $1 ORDER BY id")
        .bind(action)
        .fetch_all(pool)
        .await
        .unwrap()
}

db_tests! {
    #[sqlx::test]
    async fn the_login_is_sealed_and_never_audited(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let acme = customer(&pool, "acme").await;
        let mut new = docker(acme, 1);
        new.credentials = Some(Credentials { username: "pve1c-0123".into(), password: "s3cr3t".into() });
        let created = create(&pool, &new).await.unwrap();
        assert!(created.credentials);
        assert_eq!(created.key_fingerprint, testing::key(1).1);

        let stored: String = sqlx::query_scalar("SELECT secret FROM package_repositories WHERE id = $1")
            .bind(created.id).fetch_one(&pool).await.unwrap();
        assert!(stored.starts_with("mfs1:") && !stored.contains("s3cr3t"), "{stored}");
        let opened = store::credentials(&pool, created.id).await.unwrap().unwrap();
        assert_eq!((opened.username.as_str(), opened.password.as_str()), ("pve1c-0123", "s3cr3t"));
        let audited = audit(&pool, "repository.create").await;
        assert_eq!(audited.len(), 1);
        assert_eq!(audited[0]["credentials"], true);
        assert!(!audited[0].to_string().contains("s3cr3t") && !audited[0].to_string().contains("pve1c"));

        // A change names what changed; `Some(None)` removes the login.
        let mut tx = pool.begin().await.unwrap();
        let mut source = created.source();
        source.suite = "trixie".into();
        let changes = Changes { source: Some(source), credentials: Some(None), ..Changes::default() };
        let updated = store::update(&mut tx, &created, &changes, Uuid::nil()).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(updated.suite, "trixie");
        assert!(!updated.credentials);
        assert!(store::credentials(&pool, created.id).await.unwrap().is_none());
        assert_eq!(audit(&pool, "repository.update").await[0]["changed"], serde_json::json!(["suite", "credentials"]));

        // Its family stays.
        let mut tx = pool.begin().await.unwrap();
        let mut dnf = updated.source();
        dnf.family = Family::Dnf;
        let refused = store::update(&mut tx, &updated, &Changes { source: Some(dnf), ..Changes::default() }, Uuid::nil()).await;
        assert!(matches!(refused, Err(StoreError::Invalid(_))));
        drop(tx);

        let mut tx = pool.begin().await.unwrap();
        store::delete(&mut tx, &updated, Uuid::nil()).await.unwrap();
        tx.commit().await.unwrap();
        assert!(store::get(&pool, created.id).await.unwrap().is_none());
        assert_eq!(audit(&pool, "repository.delete").await[0]["slug"], "docker-ce");
    }

    #[sqlx::test]
    async fn a_server_never_gets_two_sources_of_one_name(pool: PgPool) {
        let acme = customer(&pool, "acme").await;
        let globex = customer(&pool, "globex").await;
        create(&pool, &docker(acme, 1)).await.unwrap();
        assert!(matches!(create(&pool, &docker(acme, 2)).await, Err(StoreError::Taken(_))));
        create(&pool, &docker(globex, 2)).await.unwrap();

        sqlx::query("INSERT INTO mirrors (name, family, upstream_url, distribution, components)
                     VALUES ('debian-12', 'apt', 'https://deb.debian.org/debian', 'bookworm', '{main}')")
            .execute(&pool).await.unwrap();
        let mut clash = docker(acme, 3);
        clash.slug = "debian-12".into();
        match create(&pool, &clash).await {
            Err(StoreError::Taken(message)) => assert!(message.contains("a mirror is named"), "{message}"),
            other => panic!("{other:?}"),
        }

        let mut shared = docker(acme, 3);
        shared.customer_id = None;
        assert!(matches!(create(&pool, &shared).await, Err(StoreError::Invalid(_))));
    }

    #[sqlx::test]
    async fn each_customer_lists_the_shared_repositories_and_its_own(pool: PgPool) {
        let acme = customer(&pool, "acme").await;
        let globex = customer(&pool, "globex").await;
        let mine = create(&pool, &docker(acme, 1)).await.unwrap();
        let theirs = create(&pool, &docker(globex, 2)).await.unwrap();
        // A shared one, as a mirror's repository will be.
        sqlx::query(
            "INSERT INTO package_repositories (name, slug, family, delivery, url, suite, components,
                                               key_fingerprint, key_armored)
             SELECT 'Grafana', 'grafana', 'apt', 'mirror', 'https://apt.grafana.com', 'stable',
                    '{main}', key_fingerprint, key_armored FROM package_repositories WHERE id = $1",
        )
        .bind(mine.id).execute(&pool).await.unwrap();

        let names = |list: Vec<store::Repository>| list.into_iter().map(|r| (r.slug, r.customer_id)).collect::<Vec<_>>();
        assert_eq!(names(store::list(&pool, false, &[acme], None).await.unwrap()),
                   [("docker-ce".to_string(), Some(acme)), ("grafana".to_string(), None)]);
        assert_eq!(store::list(&pool, true, &[], None).await.unwrap().len(), 3);
        assert_eq!(names(store::list(&pool, true, &[], Some(globex)).await.unwrap()),
                   [("docker-ce".to_string(), Some(globex)), ("grafana".to_string(), None)]);
        assert_eq!(store::get(&pool, theirs.id).await.unwrap().map(|r| r.id), Some(theirs.id));
    }
}
