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

use axum::Router;
use monitorflow_server::api::{self, v1, ApiSettings, ApiState};
use monitorflow_server::grpc::Registry;
use sqlx::PgPool;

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
