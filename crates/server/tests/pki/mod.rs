//! What the enrollment and renewal tests share: the built-in CA in a
//! temporary directory, CSRs, identities written to disk and row counts.
#![allow(dead_code)]

use std::path::Path;
use std::sync::Arc;

use monitorflow_common::config::TlsPaths;
use monitorflow_common::tls::Identity;
use monitorflow_server::ca::{CaOptions, CertificateAuthority};
use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, SanType};
use sqlx::PgPool;
use tempfile::TempDir;

/// A new CA in a directory removed with the returned guard.
pub fn temp_ca() -> (TempDir, Arc<CertificateAuthority>) {
    let dir = TempDir::new().unwrap();
    let ca =
        CertificateAuthority::open_or_create(&dir.path().join("ca"), CaOptions::default()).unwrap();
    (dir, Arc::new(ca))
}

/// CSR for `key` asking for `cn` and `sans`, which the CA must ignore.
pub fn csr(key: &KeyPair, cn: &str, sans: Vec<SanType>) -> String {
    let mut params = CertificateParams::default();
    params.distinguished_name = DistinguishedName::new();
    params.distinguished_name.push(DnType::CommonName, cn);
    params.subject_alt_names = sans;
    params.serialize_request(key).unwrap().pem().unwrap()
}

/// Writes `<name>-ca.pem`, `<name>.pem` and `<name>-key.pem` to `dir` and
/// loads them.
pub fn write_identity(dir: &Path, name: &str, ca: &str, cert: &str, key: &str) -> Identity {
    let paths = TlsPaths {
        ca_cert: dir.join(format!("{name}-ca.pem")),
        cert: dir.join(format!("{name}.pem")),
        key: dir.join(format!("{name}-key.pem")),
    };
    std::fs::write(&paths.ca_cert, ca).unwrap();
    std::fs::write(&paths.cert, cert).unwrap();
    std::fs::write(&paths.key, key).unwrap();
    Identity::load(&paths).unwrap()
}

/// The single number `sql` selects.
pub async fn count(pool: &PgPool, sql: impl sqlx::SqlSafeStr) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}
