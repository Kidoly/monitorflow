//! What the AI reads to suggest checks (ADR-0239): what the agent found
//! running, the checks and alerts the server has, its incidents of the
//! last 30 days, what was suggested without AI and by the AI before.
//! Each part is bounded and goes through the redactor; the catalogue and
//! the rules go in the instructions, the only trusted text.

use monitorflow_ai::{DataBlock, SuggestRequest, MAX_SUGGESTIONS};
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::catalogue::{self, Os};
use crate::discovery;
use crate::recommend::{self, Covered, System};
use crate::remediation::language::Language;
use crate::remediation::redact::Redactor;

/// Longest part, in bytes, once redacted.
pub const MAX_PART: usize = 16 * 1024;
/// Most rows of checks or alerts read.
const MAX_ROWS: i64 = 200;
/// Most incidents read, the latest first.
const MAX_INCIDENTS: i64 = 50;
/// Most earlier suggestions read, the latest first.
const MAX_EARLIER: i64 = 50;

/// The server suggestions are asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub id: Uuid,
    pub site: Uuid,
    pub hostname: String,
    pub os_family: String,
}

impl Server {
    pub fn os(&self) -> Os {
        Os::of(Some(&self.os_family))
    }
}

/// Server `id`, unless it is removed.
pub async fn server(pool: &PgPool, id: Uuid) -> Result<Option<Server>, sqlx::Error> {
    let row: Option<(Uuid, String, String)> = sqlx::query_as(
        "SELECT site_id, hostname, os_family FROM servers WHERE id = $1 AND revoked_at IS NULL",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(site, hostname, os_family)| Server {
        id,
        site,
        hostname,
        os_family,
    }))
}

/// The instructions: the AI's task, the catalogue for the server's
/// system, and the language of the justifications.
pub fn instructions(os: Os, language: Language) -> String {
    let language = match language {
        Language::En => "English",
        Language::Fr => "French",
    };
    format!(
        "You suggest monitoring checks for one server watched by MonitorFlow. A person reads \
         each suggestion and adds it, changes it or refuses it.\n\n\
         Suggest only what this server lacks, from what the data shows it runs: never a check \
         it has, one of the checks suggested without AI, or one suggested before. Suggest \
         nothing rather than a guess. At most {MAX_SUGGESTIONS}, the most useful first. \
         CPU, memory, disks, disk I/O and network are always checked: never suggest them.\n\n\
         Each suggestion is one check and the alert on one of its metrics. Use only these \
         kinds, parameters and metrics:\n{}\n\
         Write each justification in {language}, from what the data shows.",
        catalogue::describe(os)
    )
}

/// The request for `server`, its parts redacted and bounded.
pub async fn request(
    pool: &PgPool,
    server: &Server,
    language: Language,
) -> Result<SuggestRequest, sqlx::Error> {
    let found = discovery::load(pool, server.id)
        .await?
        .map(|(found, _)| found);
    let mut redactor = Redactor::new();
    let mut part = |title: &str, value: Value| DataBlock {
        title: title.to_owned(),
        content: redactor
            .redact(&serde_json::to_string_pretty(&value).expect("JSON serializes"))
            .head(MAX_PART)
            .as_str()
            .to_owned(),
    };
    let system = match server.os() {
        Os::Linux => System::Linux,
        Os::Windows => System::Windows,
    };
    let without_ai = found
        .as_ref()
        .map(|found| recommend::recommend(found, system, &Covered::default()))
        .unwrap_or_default();
    let context = vec![
        part(
            "The server",
            json!({ "hostname": server.hostname, "system": server.os_family }),
        ),
        part(
            "What its agent found running",
            found.map_or(json!(null), |found| json!(found)),
        ),
        part("Its checks", checks(pool, server).await?),
        part("Its alerts", alerts(pool, server).await?),
        part(
            "Its incidents of the last 30 days",
            incidents(pool, server).await?,
        ),
        part("Checks suggested without AI", json!(without_ai)),
        part(
            "Checks suggested by the AI before",
            earlier(pool, server).await?,
        ),
    ];
    Ok(SuggestRequest {
        system_prompt: instructions(server.os(), language),
        context,
    })
}

/// Rows as JSON objects.
fn rows<T: Serialize>(rows: Vec<T>) -> Value {
    json!(rows)
}

async fn checks(pool: &PgPool, server: &Server) -> Result<Value, sqlx::Error> {
    #[derive(Serialize, sqlx::FromRow)]
    struct Row {
        kind: String,
        name: String,
        instance: String,
        interval_ms: i64,
        enabled: bool,
        params: Value,
        layer: String,
    }
    let found: Vec<Row> = sqlx::query_as(
        "SELECT kind, name, instance, interval_ms, enabled, params,
                CASE WHEN server_id IS NULL THEN 'site' ELSE 'server' END AS layer
         FROM sensor_configs WHERE server_id = $1 OR site_id = $2
         ORDER BY name, instance LIMIT $3",
    )
    .bind(server.id)
    .bind(server.site)
    .bind(MAX_ROWS)
    .fetch_all(pool)
    .await?;
    Ok(rows(found))
}

async fn alerts(pool: &PgPool, server: &Server) -> Result<Value, sqlx::Error> {
    #[derive(Serialize, sqlx::FromRow)]
    struct Row {
        metric: String,
        instance: Option<String>,
        kind: String,
        comparison: Option<String>,
        warning: Option<f64>,
        critical: Option<f64>,
        duration_s: i32,
        enabled: bool,
        layer: String,
    }
    let found: Vec<Row> = sqlx::query_as(
        "SELECT metric, instance, kind, comparison, warning, critical, duration_s, enabled,
                CASE WHEN server_id IS NOT NULL THEN 'server'
                     WHEN site_id IS NOT NULL THEN 'site' ELSE 'everywhere' END AS layer
         FROM thresholds
         WHERE server_id = $1 OR site_id = $2 OR (server_id IS NULL AND site_id IS NULL)
         ORDER BY metric LIMIT $3",
    )
    .bind(server.id)
    .bind(server.site)
    .bind(MAX_ROWS)
    .fetch_all(pool)
    .await?;
    Ok(rows(found))
}

async fn incidents(pool: &PgPool, server: &Server) -> Result<Value, sqlx::Error> {
    #[derive(Serialize, sqlx::FromRow)]
    struct Row {
        metric: String,
        instance: String,
        severity: String,
        opened_at: String,
        resolved_at: Option<String>,
    }
    let found: Vec<Row> = sqlx::query_as(
        "SELECT metric, instance, severity,
                to_char(opened_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI\"Z\"') AS opened_at,
                to_char(resolved_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI\"Z\"') AS resolved_at
         FROM incidents
         WHERE server_id = $1 AND opened_at > now() - interval '30 days'
         ORDER BY opened_at DESC LIMIT $2",
    )
    .bind(server.id)
    .bind(MAX_INCIDENTS)
    .fetch_all(pool)
    .await?;
    Ok(rows(found))
}

async fn earlier(pool: &PgPool, server: &Server) -> Result<Value, sqlx::Error> {
    #[derive(Serialize, sqlx::FromRow)]
    struct Row {
        kind: String,
        name: String,
        metric: String,
        state: String,
    }
    let found: Vec<Row> = sqlx::query_as(
        "SELECT kind, name, metric, state FROM ai_check_suggestions
         WHERE server_id = $1 ORDER BY asked_at DESC LIMIT $2",
    )
    .bind(server.id)
    .bind(MAX_EARLIER)
    .fetch_all(pool)
    .await?;
    Ok(rows(found))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_instructions_carry_the_catalogue_and_the_language() {
        let text = instructions(Os::Linux, Language::Fr);
        assert!(text.contains("`systemd`") && !text.contains("`windows_service`"));
        assert!(text.contains("in French"));
        assert!(text.contains(&format!("At most {MAX_SUGGESTIONS}")));
        let text = instructions(Os::Windows, Language::En);
        assert!(text.contains("`windows_service`") && text.contains("in English"));
    }
}
