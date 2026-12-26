//! Repositories assigned to a site or a server (ADR-0238), and what each
//! server should have: its site's and its own, but for those it cannot
//! take, with why.

use std::collections::HashMap;

use monitorflow_common::time::Timestamp;
use ring::digest::{Context as Digest, SHA256};
use serde::Serialize;
use serde_json::json;
use sqlx::{PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use super::store::{self, Repository};
use super::Delivery;
use crate::api::audit;
use crate::audit_chain::hex;
use crate::commands::sources::os_family;

/// Most repositories one site or one server is assigned: with both, a
/// spec stays within what agents take.
pub const MAX_ASSIGNED: i64 = 16;

/// Whom repositories are assigned to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Site(Uuid),
    Server(Uuid),
}

impl Owner {
    fn ids(self) -> (Option<Uuid>, Option<Uuid>) {
        match self {
            Self::Site(id) => (Some(id), None),
            Self::Server(id) => (None, Some(id)),
        }
    }
}

/// Where an assignment comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[schema(as = RepositoryAssignedTo)]
#[serde(rename_all = "lowercase")]
pub enum AssignedTo {
    /// The server itself.
    Server,
    /// Its site: removed there.
    Site,
}

/// What of a server decides which repositories it takes.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Host {
    pub id: Uuid,
    pub peer_id: String,
    pub hostname: String,
    pub os_family: String,
    pub os_version: Option<String>,
    pub package_updates: bool,
    pub direct_repositories: bool,
    pub last_seen_at: Option<Timestamp>,
}

/// Why a server does not take a repository: a code, which clients word in
/// their own language, and a sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reason {
    pub code: &'static str,
    pub message: String,
}

impl Reason {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl Host {
    /// Why this server cannot take `repository`; `None` when it can.
    pub fn refuses(&self, repository: &Repository) -> Option<Reason> {
        if self.os_family == "windows" {
            return Some(Reason::new(
                "windows",
                "Windows servers don't use apt or dnf repositories.",
            ));
        }
        if !self.package_updates {
            return Some(Reason::new(
                "no_package_updates",
                "This server has no apt or dnf that MonitorFlow can use.",
            ));
        }
        let family = repository.family.as_str();
        if os_family(repository.family) != self.os_family {
            return Some(Reason::new(
                "other_family",
                format!("This is a {family} repository and this server doesn't use {family}."),
            ));
        }
        if repository.delivery == Delivery::Direct && !self.direct_repositories {
            return Some(Reason::new(
                "agent_too_old",
                "The agent, or the relay it connects through, is too old to add repositories. Update it.",
            ));
        }
        None
    }

    /// The release the server runs, `debian 12` or `rocky 9`: a major
    /// upgrade switches third-party repositories off, so what is assigned
    /// is sent again after one.
    fn release(&self) -> String {
        let version = self.os_version.as_deref().unwrap_or_default();
        match version.split_once(' ') {
            Some(("ubuntu", _)) | None => version.to_owned(),
            Some((name, number)) => {
                format!("{name} {}", number.split('.').next().unwrap_or_default())
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Assigned {
    pub repository: Repository,
    pub to: AssignedTo,
}

/// What one server should have.
#[derive(Debug, Clone)]
pub struct Wanted {
    pub host: Host,
    /// Those it takes now, by name.
    pub fits: Vec<Assigned>,
    /// Those whose mirror has nothing to serve yet.
    pub copying: Vec<Assigned>,
    /// Those it cannot take.
    pub refused: Vec<(Assigned, Reason)>,
}

impl Wanted {
    /// A digest of [`Self::fits`] and what they hold: a command that
    /// carried the same one left nothing to change. Empty without any.
    pub fn revision(&self) -> String {
        if self.fits.is_empty() {
            return String::new();
        }
        let mut digest = Digest::new(&SHA256);
        digest.update(self.host.release().as_bytes());
        for Assigned { repository, .. } in &self.fits {
            digest.update(repository.id.as_bytes());
            digest.update(&repository.updated_at.as_microsecond().to_be_bytes());
        }
        hex(&digest.finish().as_ref()[..16])
    }
}

/// What each of the unrevoked `servers` should have. A server moved to
/// another customer does not keep the former one's repositories.
pub async fn wanted(pool: &PgPool, servers: &[Uuid]) -> Result<Vec<Wanted>, sqlx::Error> {
    let hosts: Vec<Host> = sqlx::query_as(
        "SELECT id, peer_id, hostname, os_family, os_version, package_updates,
             direct_repositories, last_seen_at
         FROM servers WHERE id = ANY($1) AND revoked_at IS NULL ORDER BY hostname, peer_id",
    )
    .bind(servers)
    .fetch_all(pool)
    .await?;
    let rows: Vec<(Uuid, Uuid, bool)> = sqlx::query_as(
        "SELECT s.id, r.id, bool_or(a.server_id IS NOT NULL)
         FROM servers s JOIN sites t ON t.id = s.site_id
         JOIN package_repository_assignments a ON a.server_id = s.id OR a.site_id = s.site_id
         JOIN package_repositories r ON r.id = a.repository_id
              AND (r.customer_id IS NULL OR r.customer_id = t.customer_id)
         WHERE s.id = ANY($1) GROUP BY s.id, r.id",
    )
    .bind(servers)
    .fetch_all(pool)
    .await?;
    let ids: Vec<Uuid> = rows.iter().map(|r| r.1).collect();
    let repositories = store::by_ids(pool, &ids).await?;
    let mirrors: Vec<Uuid> = repositories.iter().filter_map(|r| r.mirror_id).collect();
    let published: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT mirror_id FROM mirror_snapshots
         WHERE mirror_id = ANY($1) AND state = 'published'",
    )
    .bind(&mirrors)
    .fetch_all(pool)
    .await?;
    let mut by_server: HashMap<Uuid, HashMap<Uuid, bool>> = HashMap::new();
    for (server, repository, own) in rows {
        by_server.entry(server).or_default().insert(repository, own);
    }
    Ok(hosts
        .into_iter()
        .map(|host| {
            let assigned = by_server.remove(&host.id).unwrap_or_default();
            let mut wanted = Wanted {
                host,
                fits: Vec::new(),
                copying: Vec::new(),
                refused: Vec::new(),
            };
            // In the order of `repositories`, by name.
            for repository in &repositories {
                let Some(own) = assigned.get(&repository.id) else {
                    continue;
                };
                let one = Assigned {
                    repository: repository.clone(),
                    to: if *own {
                        AssignedTo::Server
                    } else {
                        AssignedTo::Site
                    },
                };
                match wanted.host.refuses(repository) {
                    Some(reason) => wanted.refused.push((one, reason)),
                    None if repository
                        .mirror_id
                        .is_some_and(|m| !published.contains(&m)) =>
                    {
                        wanted.copying.push(one)
                    }
                    None => wanted.fits.push(one),
                }
            }
            wanted
        })
        .collect())
}

/// The repositories assigned to `owner` itself, by name.
pub async fn of(pool: &PgPool, owner: Owner) -> Result<Vec<Repository>, sqlx::Error> {
    let (site, server) = owner.ids();
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT repository_id FROM package_repository_assignments
         WHERE site_id = $1 OR server_id = $2",
    )
    .bind(site)
    .bind(server)
    .fetch_all(pool)
    .await?;
    store::by_ids(pool, &ids).await
}

/// Assigns `repository` to `owner`, audited as `repository.assign`.
/// `Ok(Err(why))` when it is already or there are too many.
pub async fn assign(
    tx: &mut PgConnection,
    owner: Owner,
    repository: &Repository,
    actor: Uuid,
) -> Result<Result<(), String>, sqlx::Error> {
    let (site, server) = owner.ids();
    // Counted under a lock on the owner, so two at once stay within.
    let lock = match owner {
        Owner::Site(_) => "SELECT id FROM sites WHERE id = $1 FOR NO KEY UPDATE",
        Owner::Server(_) => "SELECT id FROM servers WHERE id = $1 FOR NO KEY UPDATE",
    };
    sqlx::query(lock)
        .bind(site.or(server))
        .execute(&mut *tx)
        .await?;
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM package_repository_assignments
         WHERE (site_id = $1 OR server_id = $2) AND repository_id <> $3",
    )
    .bind(site)
    .bind(server)
    .bind(repository.id)
    .fetch_one(&mut *tx)
    .await?;
    if count >= MAX_ASSIGNED {
        return Ok(Err(format!("at most {MAX_ASSIGNED} repositories")));
    }
    let added = sqlx::query(
        "INSERT INTO package_repository_assignments (repository_id, site_id, server_id)
         VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
    )
    .bind(repository.id)
    .bind(site)
    .bind(server)
    .execute(&mut *tx)
    .await?;
    if added.rows_affected() == 0 {
        return Ok(Err(format!("{} is already there", repository.name)));
    }
    record(tx, "repository.assign", owner, repository, actor).await?;
    Ok(Ok(()))
}

/// Takes `repository` from `owner`, audited as `repository.unassign`;
/// `false` when it was not assigned to it.
pub async fn unassign(
    tx: &mut PgConnection,
    owner: Owner,
    repository: &Repository,
    actor: Uuid,
) -> Result<bool, sqlx::Error> {
    let (site, server) = owner.ids();
    let removed = sqlx::query(
        "DELETE FROM package_repository_assignments
         WHERE repository_id = $1 AND (site_id = $2 OR server_id = $3)",
    )
    .bind(repository.id)
    .bind(site)
    .bind(server)
    .execute(&mut *tx)
    .await?;
    if removed.rows_affected() == 0 {
        return Ok(false);
    }
    record(tx, "repository.unassign", owner, repository, actor).await?;
    Ok(true)
}

async fn record(
    tx: &mut PgConnection,
    action: &str,
    owner: Owner,
    repository: &Repository,
    actor: Uuid,
) -> Result<(), sqlx::Error> {
    let (site, server) = owner.ids();
    let details = json!({
        "name": repository.name,
        "slug": repository.slug,
        "delivery": repository.delivery,
        "url": repository.url,
        "key_fingerprint": repository.key_fingerprint,
        "site_id": site,
        "server_id": server,
    });
    let id = repository.id.to_string();
    audit::by_user(tx, actor, action, Some(("repository", &id)), details).await
}

/// How many sites and servers `repository` is assigned to.
pub async fn count(db: impl PgExecutor<'_>, repository: Uuid) -> Result<(i64, i64), sqlx::Error> {
    sqlx::query_as(
        "SELECT count(site_id), count(server_id) FROM package_repository_assignments
         WHERE repository_id = $1",
    )
    .bind(repository)
    .fetch_one(db)
    .await
}

/// The unrevoked servers `repository` is assigned to, through their site
/// included.
pub async fn servers_of(
    db: impl PgExecutor<'_>,
    repository: Uuid,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT s.id FROM servers s JOIN package_repository_assignments a
             ON a.server_id = s.id OR a.site_id = s.site_id
         WHERE a.repository_id = $1 AND s.revoked_at IS NULL",
    )
    .bind(repository)
    .fetch_all(db)
    .await
}

/// Stores what `Hello` said of the agent `peer_id`.
pub async fn store_hello(
    db: impl PgExecutor<'_>,
    peer_id: &str,
    direct: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE servers SET direct_repositories = $2
         WHERE peer_id = $1 AND direct_repositories <> $2",
    )
    .bind(peer_id)
    .bind(direct)
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::mirror::Family;

    pub fn host() -> Host {
        Host {
            id: Uuid::from_u128(1),
            peer_id: "agent-1".into(),
            hostname: "web-01".into(),
            os_family: "debian".into(),
            os_version: Some("debian 12".into()),
            package_updates: true,
            direct_repositories: true,
            last_seen_at: None,
        }
    }

    pub fn docker() -> Repository {
        Repository {
            id: Uuid::from_u128(7),
            customer_id: Some(Uuid::from_u128(9)),
            name: "Docker".into(),
            slug: "docker".into(),
            family: Family::Apt,
            delivery: Delivery::Direct,
            url: "https://download.docker.com/linux/debian".into(),
            suite: "bookworm".into(),
            components: vec!["stable".into()],
            architectures: Vec::new(),
            key_fingerprint: "AAAA".into(),
            key_armored: "-----BEGIN PGP PUBLIC KEY BLOCK-----".into(),
            credentials: false,
            template: None,
            mirror_id: None,
            created_at: Timestamp::from_second(1).unwrap(),
            updated_at: Timestamp::from_second(1).unwrap(),
        }
    }

    pub fn wants(host: Host, repositories: Vec<Repository>) -> Wanted {
        Wanted {
            host,
            fits: repositories
                .into_iter()
                .map(|repository| Assigned {
                    repository,
                    to: AssignedTo::Server,
                })
                .collect(),
            copying: Vec::new(),
            refused: Vec::new(),
        }
    }

    #[test]
    fn a_server_says_why_it_cannot_take_a_repository() {
        let code = |host: &Host, r: &Repository| host.refuses(r).map(|r| r.code);
        assert_eq!(code(&host(), &docker()), None);

        let mut old = host();
        old.direct_repositories = false;
        assert_eq!(code(&old, &docker()), Some("agent_too_old"));
        // The mirrors of this install need nothing new of the agent.
        let mut mirrored = docker();
        mirrored.delivery = Delivery::Mirror;
        assert_eq!(code(&old, &mirrored), None);

        let mut rocky = host();
        rocky.os_family = "rhel".into();
        assert_eq!(code(&rocky, &docker()), Some("other_family"));
        rocky.package_updates = false;
        assert_eq!(code(&rocky, &docker()), Some("no_package_updates"));
        rocky.os_family = "windows".into();
        assert_eq!(code(&rocky, &docker()), Some("windows"));
    }

    #[test]
    fn a_revision_follows_the_repositories_and_the_release() {
        assert_eq!(wants(host(), Vec::new()).revision(), "");
        let first = wants(host(), vec![docker()]).revision();
        assert_eq!(first.len(), 32);
        assert_eq!(first, wants(host(), vec![docker()]).revision());

        let mut changed = docker();
        changed.updated_at = Timestamp::from_second(2).unwrap();
        assert_ne!(first, wants(host(), vec![changed]).revision());

        let release = |version: &str| {
            let mut host = host();
            host.os_version = Some(version.into());
            wants(host, vec![docker()]).revision()
        };
        assert_ne!(first, release("debian 13"));
        assert_eq!(release("rocky 9.4"), release("rocky 9.5"));
        assert_ne!(release("ubuntu 24.04"), release("ubuntu 24.10"));
    }
}
