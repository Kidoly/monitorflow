//! A mirror's own upstream keyring (ADR-0238). A mirror with keys in
//! `mirror_upstream_keys` checks its upstream's signed `Release` with
//! those keys only, written to `keyrings/<mirror>.gpg` before each sync so
//! the file always says what the database says. A mirror without keys
//! uses the shared `upstream-keyring.gpg` (ADR-0030, ADR-0067), as the
//! distributions of the catalog do.

use std::path::PathBuf;

use monitorflow_common::openpgp::{self, PublicKey};
use serde::Serialize;
use sqlx::{PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use super::layout::{write_atomically, Layout};
use super::model::Mirror;

/// Most upstream keys one mirror trusts.
pub const MAX_KEYS: usize = 8;

/// One key of a mirror's keyring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[schema(as = MirrorUpstreamKey)]
pub struct UpstreamKey {
    /// Uppercase hex of the primary key.
    pub fingerprint: String,
    /// The key, armored.
    pub armored: String,
}

#[derive(Debug, thiserror::Error)]
pub enum KeyringError {
    #[error("database query failed: {0}")]
    Database(#[from] sqlx::Error),
    #[error("a stored upstream key of mirror `{0}` does not read: {1}")]
    Key(String, openpgp::KeyError),
    #[error("cannot write the keyring of mirror `{0}`: {1}")]
    Io(String, std::io::Error),
}

/// The keyring a sync checks its upstream with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keyring {
    pub path: PathBuf,
    /// The mirror's own keys, rather than the shared keyring.
    pub own: bool,
}

impl Keyring {
    /// What it is, for a run's error.
    pub fn describe(&self) -> &'static str {
        if self.own {
            "the mirror's own upstream keys"
        } else {
            "upstream-keyring.gpg"
        }
    }
}

/// The keys of the mirror `mirror_id`, by fingerprint.
pub async fn keys(
    db: impl PgExecutor<'_>,
    mirror_id: Uuid,
) -> Result<Vec<UpstreamKey>, sqlx::Error> {
    sqlx::query_as(
        "SELECT fingerprint, armored FROM mirror_upstream_keys
         WHERE mirror_id = $1 ORDER BY fingerprint",
    )
    .bind(mirror_id)
    .fetch_all(db)
    .await
}

/// Stores `keys` for the mirror `mirror_id`, in the caller's transaction.
/// A key it has already is left as it is.
pub async fn insert(
    db: &mut PgConnection,
    mirror_id: Uuid,
    keys: &[PublicKey],
) -> Result<(), sqlx::Error> {
    for key in keys {
        sqlx::query(
            "INSERT INTO mirror_upstream_keys (mirror_id, fingerprint, armored)
             VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
        )
        .bind(mirror_id)
        .bind(&key.fingerprint)
        .bind(&key.armored)
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

/// A binary keyring of `keys`: their packets one after the other, as gpg
/// and gpgv read a `.gpg` keyring file.
pub fn keyring_bytes(mirror: &str, keys: &[UpstreamKey]) -> Result<Vec<u8>, KeyringError> {
    let mut bytes = Vec::new();
    for key in keys {
        let parsed = openpgp::verify(key.armored.as_bytes(), &key.fingerprint)
            .map_err(|e| KeyringError::Key(mirror.to_owned(), e))?;
        bytes.extend_from_slice(&parsed.binary);
    }
    Ok(bytes)
}

/// The keyring `mirror`'s next sync checks its upstream with: its own
/// keys, written to its file now, or the shared keyring when it has none.
pub async fn prepare(
    pool: &PgPool,
    layout: &Layout,
    mirror: &Mirror,
) -> Result<Keyring, KeyringError> {
    let keys = keys(pool, mirror.id).await?;
    if keys.is_empty() {
        return Ok(Keyring {
            path: layout.upstream_keyring(),
            own: false,
        });
    }
    let bytes = keyring_bytes(&mirror.name, &keys)?;
    let path = layout.mirror_keyring(mirror);
    let (file, dir) = (path.clone(), layout.keyrings());
    let written = tokio::task::spawn_blocking(move || {
        std::fs::create_dir_all(dir)?;
        write_atomically(&file, &bytes)
    })
    .await
    .map_err(std::io::Error::other)
    .and_then(|r| r);
    written.map_err(|e| KeyringError::Io(mirror.name.clone(), e))?;
    Ok(Keyring { path, own: true })
}

/// Removes the keyring file of a mirror that is gone. Blocking.
pub fn remove(layout: &Layout, mirror: &Mirror) -> std::io::Result<()> {
    match std::fs::remove_file(layout.mirror_keyring(mirror)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use monitorflow_common::openpgp::testing;

    use super::*;

    fn key(seed: u8) -> UpstreamKey {
        let (armored, fingerprint) = testing::key(seed);
        UpstreamKey {
            fingerprint,
            armored,
        }
    }

    #[test]
    fn a_keyring_is_the_keys_packets_in_a_row() {
        let (one, two) = (key(1), key(2));
        let bytes = keyring_bytes("m", &[one.clone(), two.clone()]).unwrap();
        let first = openpgp::parse(one.armored.as_bytes()).unwrap().binary;
        let second = openpgp::parse(two.armored.as_bytes()).unwrap().binary;
        assert_eq!(bytes, [first, second].concat());
        assert!(keyring_bytes("m", &[]).unwrap().is_empty());
    }

    #[test]
    fn a_stored_key_that_does_not_match_its_fingerprint_stops_the_sync() {
        let mut wrong = key(1);
        wrong.fingerprint = key(2).fingerprint;
        let error = keyring_bytes("docker-ce", &[wrong]).unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with("a stored upstream key of mirror `docker-ce`"),
            "{error}"
        );
    }

    #[test]
    fn the_shared_keyring_is_described_by_its_file() {
        let own = Keyring {
            path: PathBuf::from("/m/keyrings/x.gpg"),
            own: true,
        };
        assert_eq!(own.describe(), "the mirror's own upstream keys");
        let shared = Keyring { own: false, ..own };
        assert_eq!(shared.describe(), "upstream-keyring.gpg");
    }
}
