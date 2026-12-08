//! What the PostgreSQL tests of the server share. A test file takes it
//! with `#[macro_use] mod shared;`.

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

use std::sync::OnceLock;

use axum::Router;
use monitorflow_server::api::{self, v1, ApiSettings, ApiState};
use monitorflow_server::grpc::Registry;
use sqlx::PgPool;
use uuid::Uuid;

/// The password of the users a test binary makes: drawn at random once,
/// so that no password is written in the tests. 32 characters, above the
/// length rule.
#[allow(dead_code)]
pub fn password() -> &'static str {
    static PASSWORD: OnceLock<String> = OnceLock::new();
    PASSWORD.get_or_init(another_password)
}

/// A random password, different from [`password`] and from any other
/// call: a new password, or a wrong one.
#[allow(dead_code)]
pub fn another_password() -> String {
    Uuid::new_v4().simple().to_string()
}

/// The web interface's routes on `pool`, with default settings.
#[allow(dead_code)]
pub fn router(pool: &PgPool) -> Router {
    api::router(ApiState::new(
        pool.clone(),
        Registry::default(),
        ApiSettings::default(),
    ))
}

/// Every route, the public API included, with default settings and the
/// secrets key of tests.
#[allow(dead_code)]
pub fn app(pool: &PgPool) -> Router {
    monitorflow_server::secrets::install_for_tests();
    v1::app(ApiState::new(
        pool.clone(),
        Registry::default(),
        ApiSettings::default(),
    ))
}
