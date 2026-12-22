//! Ready-made application checks (ADR-0183): their templates, and the
//! alerts a check gets when it is added with them.
//!
//! The checks themselves are ordinary rows of `sensor_configs` of kinds
//! `postgresql`, `mysql`, `mssql`, `redis`, `jmx`, `docker`, `kubernetes`,
//! `proxmox`, and the backup kinds `restic`, `borg`, `pbs`,
//! `windows_backup`, `veeam` and `veeam_agent` (ADR-0242), made with the
//! routes of [`super::sensors`]; a template only says what such a check
//! measures and which thresholds come with it.

use axum::Json;
use monitorflow_apps::templates::{self, Template};
use serde::Serialize;
use sqlx::PgConnection;
use uuid::Uuid;

use super::auth::CurrentUser;
use super::ApiError;

/// Body of `GET /api/check-templates`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct CheckTemplates {
    pub templates: Vec<TemplateView>,
}

/// What one kind of application check measures, and its default alerts.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct TemplateView {
    /// The check's `kind`, and its name by default.
    pub kind: &'static str,
    pub title: &'static str,
    /// `agent_or_probe`: the server's agent, the central server or a
    /// relay; `agent`: the server's agent only; `probe`: the central
    /// server or a relay only.
    pub runs: &'static str,
    pub default_port: Option<u16>,
    pub params: Vec<ParamView>,
    pub metrics: Vec<MetricView>,
    pub alerts: Vec<AlertView>,
    /// The full name of the metric that stands for the check in a server's
    /// sensor list (ADR-0235), one of `metrics`; when it is `per` container
    /// or node, the list has a row for each.
    pub primary: String,
    /// How often the kind's checks should run, in milliseconds, when not
    /// as often as others: every 10 minutes for backups (ADR-0242).
    /// `null`: the site's interval.
    pub interval_ms: Option<u64>,
    /// How long one run may take, in milliseconds, with `interval_ms`.
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ParamView {
    pub name: &'static str,
    pub default: Option<&'static str>,
    pub description: &'static str,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct MetricView {
    /// The full name for a check of the default name, like
    /// `monitorflow_postgresql_connections_ratio`; another check name
    /// replaces `postgresql`.
    pub metric: String,
    pub suffix: &'static str,
    /// `""`, `seconds`, `bytes`, `ratio` (0 to 1), `per_second` or `count`.
    pub unit: &'static str,
    /// What each instance is, when there is one per database, replica or
    /// container.
    pub per: Option<&'static str>,
    pub description: &'static str,
}

/// A threshold added with `default_alerts`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct AlertView {
    pub metric: String,
    pub comparison: &'static str,
    pub warning: Option<f64>,
    pub critical: Option<f64>,
    /// Seconds the condition must hold; 0 alerts at once.
    pub duration_s: i32,
    /// `value`, on the metric's value, or `nodata`, when an instance has
    /// written nothing for `warning` seconds (ADR-0153).
    pub kind: &'static str,
}

fn view(t: &Template) -> TemplateView {
    TemplateView {
        kind: t.kind,
        title: t.title,
        runs: t.runs,
        default_port: t.default_port,
        params: t
            .params
            .iter()
            .map(|p| ParamView {
                name: p.name,
                default: p.default,
                description: p.description,
            })
            .collect(),
        metrics: t
            .metrics
            .iter()
            .map(|m| MetricView {
                metric: templates::metric_name(t.kind, m.suffix),
                suffix: m.suffix,
                unit: m.unit,
                per: m.per,
                description: m.description,
            })
            .collect(),
        alerts: t
            .alerts
            .iter()
            .map(|a| AlertView {
                metric: templates::metric_name(t.kind, a.suffix),
                comparison: a.comparison,
                warning: a.warning,
                critical: a.critical,
                duration_s: a.minutes * 60,
                kind: a.kind,
            })
            .collect(),
        primary: templates::metric_name(t.kind, t.primary),
        interval_ms: t.schedule.map(|(interval, _)| u64::from(interval) * 1000),
        timeout_ms: t.schedule.map(|(_, timeout)| u64::from(timeout) * 1000),
    }
}

/// `GET /api/check-templates`: every template. Any signed-in role.
pub async fn list(_user: CurrentUser) -> Result<Json<CheckTemplates>, ApiError> {
    Ok(Json(CheckTemplates {
        templates: templates::TEMPLATES.iter().map(view).collect(),
    }))
}

/// Adds the alerts of `kind`'s template for the check named `check` to a
/// site, a server or a tag (exactly one of `owner`), where it has no
/// threshold on that metric and kind for every instance yet. Returns the
/// metrics added, a no-data rule's followed by ` (nodata)`.
pub async fn add_alerts(
    db: &mut PgConnection,
    owner: (Option<Uuid>, Option<Uuid>, Option<Uuid>),
    kind: &str,
    check: &str,
) -> Result<Vec<String>, sqlx::Error> {
    let (site, server, tag) = owner;
    let Some(template) = templates::of(kind) else {
        return Ok(Vec::new());
    };
    let mut added = Vec::new();
    for alert in template.alerts {
        let metric = templates::metric_name(check, alert.suffix);
        let inserted = sqlx::query(
            "INSERT INTO thresholds
                 (site_id, server_id, tag_id, metric, comparison, warning, critical, duration_s, kind)
             SELECT $1, $2, $8, $3, $4, $5, $6, $7, $9
             WHERE NOT EXISTS (SELECT 1 FROM thresholds
                               WHERE site_id IS NOT DISTINCT FROM $1
                                 AND server_id IS NOT DISTINCT FROM $2
                                 AND tag_id IS NOT DISTINCT FROM $8
                                 AND metric = $3 AND instance IS NULL AND kind = $9)",
        )
        .bind(site)
        .bind(server)
        .bind(&metric)
        .bind(alert.comparison)
        .bind(alert.warning)
        .bind(alert.critical)
        .bind(alert.minutes * 60)
        .bind(tag)
        .bind(alert.kind)
        .execute(&mut *db)
        .await?
        .rows_affected();
        if inserted > 0 {
            // A metric's no-data rule comes with its value rule: the
            // audit says which was added.
            added.push(match alert.kind {
                "value" => metric,
                kind => format!("{metric} ({kind})"),
            });
        }
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_name_full_metrics() {
        let views: Vec<_> = templates::TEMPLATES.iter().map(view).collect();
        assert_eq!(views.len(), 14);
        assert_eq!(views[4].kind, "jmx");
        let k8s = views.iter().find(|v| v.kind == "kubernetes").unwrap();
        assert_eq!((k8s.runs, k8s.default_port), ("probe", Some(6443)));
        let pve = views.iter().find(|v| v.kind == "proxmox").unwrap();
        assert_eq!((pve.runs, pve.default_port), ("agent_or_probe", Some(8006)));
        assert!(pve
            .params
            .iter()
            .any(|p| p.name == "token" && p.default.is_none()));
        let pg = &views[0];
        assert_eq!(pg.kind, "postgresql");
        assert!(pg
            .metrics
            .iter()
            .any(|m| m.metric == "monitorflow_postgresql_up"));
        let up = pg
            .alerts
            .iter()
            .find(|a| a.metric == "monitorflow_postgresql_up")
            .unwrap();
        assert_eq!((up.critical, up.duration_s), (Some(1.0), 120));
        assert!(pg
            .params
            .iter()
            .any(|p| p.name == "password" && p.default.is_none()));
        for v in &views {
            for a in &v.alerts {
                // What the thresholds table accepts.
                assert!(a.metric.len() <= "monitorflow_".len() + 64, "{}", a.metric);
                assert!((0..=86_400).contains(&a.duration_s));
            }
        }
        assert_eq!(views[2].kind, "mssql");
        assert_eq!(views[5].kind, "docker");
        assert_eq!(views[5].runs, "agent");
        assert_eq!(views[5].primary, "monitorflow_docker_container_running");
        for v in &views {
            assert!(
                v.metrics.iter().any(|m| m.metric == v.primary),
                "{}",
                v.kind
            );
        }
        assert_eq!(views[4].runs, "agent_or_probe");
        assert_eq!((pg.interval_ms, pg.timeout_ms), (None, None));
        let restic = views.iter().find(|v| v.kind == "restic").unwrap();
        assert_eq!(restic.runs, "agent");
        assert_eq!(
            (restic.interval_ms, restic.timeout_ms),
            (Some(600_000), Some(120_000))
        );
        assert_eq!(restic.primary, "monitorflow_restic_job_success_age_seconds");
        let kinds: Vec<_> = restic
            .alerts
            .iter()
            .filter(|a| a.metric == "monitorflow_restic_job_status")
            .map(|a| a.kind)
            .collect();
        assert_eq!(kinds, ["value", "nodata"]);
        let borg = views.iter().find(|v| v.kind == "borg").unwrap();
        assert_eq!(borg.runs, "agent");
        assert_eq!(borg.primary, "monitorflow_borg_job_success_age_seconds");
        assert_eq!(borg.interval_ms, Some(600_000));
        let pbs = views.iter().find(|v| v.kind == "pbs").unwrap();
        assert_eq!((pbs.runs, pbs.default_port), ("probe", Some(8007)));
        assert_eq!(pbs.primary, "monitorflow_pbs_job_success_age_seconds");
        let windows = views.iter().find(|v| v.kind == "windows_backup").unwrap();
        assert_eq!((windows.runs, windows.params.len()), ("agent", 0));
        assert_eq!(
            windows.primary,
            "monitorflow_windows_backup_job_success_age_seconds"
        );
        let veeam = views.iter().find(|v| v.kind == "veeam").unwrap();
        assert_eq!(
            (veeam.runs, veeam.default_port),
            ("agent_or_probe", Some(9419))
        );
        let agent = views.iter().find(|v| v.kind == "veeam_agent").unwrap();
        assert_eq!((agent.runs, agent.params.len()), ("agent", 0));
        assert_eq!(
            agent.primary,
            "monitorflow_veeam_agent_job_success_age_seconds"
        );
    }
}
