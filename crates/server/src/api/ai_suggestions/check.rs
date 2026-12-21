//! A suggestion checked as a check added by hand (ADR-0239): its kind is
//! in the catalogue for the server's system, the agent accepts its
//! parameters and interval, and its alert watches a metric the kind
//! produces, with levels on the alarm side.

use std::collections::BTreeMap;

use monitorflow_ai::CheckSuggestion;
use serde_json::{Map, Value};

use super::catalogue::{self, Os, SECRETS};
use crate::api::sensors::{self, RunBy};
use crate::api::thresholds;
use crate::api::ApiError;

/// A suggestion, or what a person made of it, before its checks.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub kind: String,
    pub params: BTreeMap<String, String>,
    pub interval_ms: u64,
    /// The suffix of the metric the alert watches, like `active`.
    pub suffix: String,
    pub comparison: String,
    pub warning: Option<f64>,
    pub critical: Option<f64>,
    pub duration_s: u32,
}

impl From<&CheckSuggestion> for Draft {
    fn from(s: &CheckSuggestion) -> Self {
        Self {
            kind: s.kind.clone(),
            params: s.params.clone(),
            interval_ms: u64::from(s.interval_seconds) * 1000,
            suffix: s.metric.clone(),
            comparison: s.comparison.to_owned(),
            warning: s.warning,
            critical: s.critical,
            duration_s: s.duration_minutes * 60,
        }
    }
}

/// Who wrote the draft: the AI never gives a secret, a person may.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    Ai,
    Person,
}

/// A draft that passed: the check to add and its alert.
#[derive(Debug, Clone)]
pub struct Checked {
    pub sensor: sensors::EntryRequest,
    pub threshold: thresholds::EntryRequest,
}

impl Checked {
    pub fn name(&self) -> &str {
        self.sensor.name.as_deref().unwrap_or_default()
    }
}

/// Checks `draft` for a server running `os`; the error says why, in
/// words safe to show.
pub fn check(draft: Draft, os: Os, by: By) -> Result<Checked, String> {
    let kind = catalogue::find(&draft.kind, os).ok_or_else(|| {
        format!(
            "`{}` is not a kind of check suggested for this server",
            draft.kind
        )
    })?;
    if by == By::Ai {
        if let Some(name) = draft.params.keys().find(|n| SECRETS.contains(&n.as_str())) {
            return Err(format!("`{name}` is entered by a person, not suggested"));
        }
    }
    let params: Map<String, Value> = draft
        .params
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(name, value)| (name, Value::String(value)))
        .collect();
    let name = catalogue::check_name(kind, &params);
    let sensor = sensors::EntryRequest {
        kind: draft.kind,
        name: Some(name.clone()),
        instance: String::new(),
        interval_ms: draft.interval_ms,
        timeout_ms: None,
        params,
        enabled: true,
        probe: None,
        default_alerts: false,
    };
    let mut valid = sensors::validate_entry(sensor.clone())?;
    sensors::check_run_by(&mut valid, &RunBy::default()).map_err(|e| match e {
        ApiError::Invalid(reason) => reason,
        other => other.to_string(),
    })?;
    if !kind.measures(&draft.suffix) {
        return Err(format!(
            "a `{}` check has no `{}` metric",
            kind.name(),
            draft.suffix
        ));
    }
    let threshold = thresholds::EntryRequest {
        metric: format!("monitorflow_{name}_{}", draft.suffix),
        comparison: Some(draft.comparison),
        warning: draft.warning,
        critical: draft.critical,
        duration_s: draft.duration_s,
        ..thresholds::EntryRequest::default()
    };
    thresholds::validate_entry(threshold.clone())?;
    Ok(Checked { sensor, threshold })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nginx() -> Draft {
        Draft {
            kind: "systemd".into(),
            params: BTreeMap::from([("units".into(), "nginx.service".into())]),
            interval_ms: 60_000,
            suffix: "active".into(),
            comparison: "<".into(),
            warning: None,
            critical: Some(1.0),
            duration_s: 120,
        }
    }

    #[test]
    fn a_valid_suggestion_becomes_a_check_and_its_alert() {
        let checked = check(nginx(), Os::Linux, By::Ai).unwrap();
        assert_eq!(checked.name(), "service_nginx");
        assert_eq!(checked.sensor.params["units"], "nginx.service");
        assert_eq!(checked.threshold.metric, "monitorflow_service_nginx_active");
        assert_eq!(checked.threshold.duration_s, 120);

        let suggestion = CheckSuggestion {
            kind: "port".into(),
            params: BTreeMap::from([("port".into(), "5432".into())]),
            interval_seconds: 30,
            metric: "up".into(),
            comparison: "<",
            warning: None,
            critical: Some(1.0),
            duration_minutes: 2,
            justification: "PostgreSQL listens on 5432.".into(),
        };
        let checked = check(Draft::from(&suggestion), Os::Linux, By::Ai).unwrap();
        assert_eq!(checked.sensor.interval_ms, 30_000);
        assert_eq!(checked.threshold.metric, "monitorflow_port_5432_up");
    }

    #[test]
    fn what_a_manual_add_refuses_is_refused() {
        let with = |change: fn(&mut Draft)| {
            let mut draft = nginx();
            change(&mut draft);
            draft
        };
        let refused = [
            (with(|d| d.kind = "script".into()), "kind"),
            (with(|d| d.kind = "windows_service".into()), "kind"),
            (with(|d| d.suffix = "up".into()), "metric"),
            (with(|d| d.interval_ms = 1_000), "interval"),
            (with(|d| d.params.clear()), "units"),
            (
                with(|d| {
                    d.params.insert("colour".into(), "red".into());
                }),
                "colour",
            ),
            (with(|d| d.warning = Some(0.0)), "critical"),
            (with(|d| d.comparison = "==".into()), "comparison"),
            (with(|d| d.critical = None), "warning"),
        ];
        for (draft, reason) in refused {
            let error = check(draft.clone(), Os::Linux, By::Ai).unwrap_err();
            assert!(error.contains(reason), "{draft:?}: {error}");
        }
    }

    #[test]
    fn only_a_person_enters_a_secret() {
        let mut redis = Draft {
            kind: "redis".into(),
            params: BTreeMap::from([("port".into(), "6379".into())]),
            suffix: "up".into(),
            ..nginx()
        };
        assert_eq!(
            check(redis.clone(), Os::Linux, By::Ai).unwrap().name(),
            "redis"
        );
        redis.params.insert("password".into(), "x".into());
        assert!(check(redis.clone(), Os::Linux, By::Ai).is_err());
        assert!(check(redis, Os::Linux, By::Person).is_ok());
    }
}
