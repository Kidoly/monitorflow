//! What the indexer says of agents (ADR-0247): counts of vulnerabilities
//! and serious alerts for every agent, and the worst ones of one agent
//! for its server's page. The only place that knows how the names differ
//! between Wazuh 4.x and 5.x.

use std::collections::BTreeMap;

use monitorflow_common::time::Timestamp;
use serde::Serialize;
use serde_json::{json, Value};

use super::client::{one_line, Generation, Indexer, Reason, WazuhError};

/// Buckets asked for at once.
const BUCKETS: usize = 1000;
/// Pages of buckets read at most: 200,000 pairs of agent and severity.
const MAX_PAGES: usize = 200;
/// Vulnerabilities and alerts a page shows at most.
pub const SHOWN: usize = 50;
/// How far back a server's page lists alerts.
pub const ALERT_DAYS: u32 = 7;
/// 4.x levels: the bands of Wazuh's own dashboard.
const HIGH_LEVEL: u64 = 12;
const CRITICAL_LEVEL: u64 = 15;

/// Known vulnerabilities by severity.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, sqlx::FromRow, utoipa::ToSchema,
)]
#[schema(as = WazuhVulnerabilityCounts)]
pub struct Vulnerabilities {
    #[sqlx(rename = "vulnerabilities_critical")]
    pub critical: i64,
    #[sqlx(rename = "vulnerabilities_high")]
    pub high: i64,
    #[sqlx(rename = "vulnerabilities_medium")]
    pub medium: i64,
    #[sqlx(rename = "vulnerabilities_low")]
    pub low: i64,
}

/// Serious alerts of the last hour.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, sqlx::FromRow, utoipa::ToSchema,
)]
#[schema(as = WazuhAlertCounts)]
pub struct Alerts {
    #[sqlx(rename = "alerts_critical")]
    pub critical: i64,
    #[sqlx(rename = "alerts_high")]
    pub high: i64,
}

/// One vulnerability of an agent.
#[derive(Debug, Clone, PartialEq, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhVulnerability)]
pub struct Vulnerability {
    /// Like `CVE-2022-1271`.
    pub id: String,
    /// `critical`, `high`, `medium`, `low`, or empty when not rated.
    pub severity: String,
    /// The CVSS base score.
    pub score: Option<f64>,
    pub package: String,
    /// The version installed.
    pub version: String,
    /// In the scanner's words, like `Package less than 1.10-4+deb11u1`.
    pub condition: String,
    pub detected_at: Option<Timestamp>,
    pub published_at: Option<Timestamp>,
    /// A page about it; https only.
    pub reference: Option<String>,
}

/// One serious alert of an agent.
#[derive(Debug, Clone, PartialEq, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhAlert)]
pub struct Alert {
    pub at: Option<Timestamp>,
    /// `critical` or `high`.
    pub severity: String,
    /// The level of the rule on Wazuh 4.x; `null` on 5.x.
    pub level: Option<i64>,
    /// What the rule says.
    pub title: String,
    pub rule_id: String,
    /// MITRE ATT&CK technique identifiers, like `T1110.001`.
    pub techniques: Vec<String>,
}

/// The first [`SHOWN`] of `total`.
#[derive(Debug, Clone, PartialEq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: i64,
}

/// The names of one generation.
struct Names {
    alerts: &'static str,
    vulnerabilities: &'static str,
    agent: &'static str,
}

impl Generation {
    fn names(self) -> Names {
        match self {
            Self::V4 => Names {
                alerts: "wazuh-alerts-*",
                vulnerabilities: "wazuh-states-vulnerabilities-*",
                agent: "agent.id",
            },
            Self::V5 => Names {
                alerts: "wazuh-findings-v5-*",
                vulnerabilities: "wazuh-states-vulnerabilities*",
                agent: "wazuh.agent.id",
            },
        }
    }

    /// High and critical alerts since `since`, without what the
    /// vulnerability counts already say.
    fn serious(self, since: &str) -> Value {
        let since = json!({"range": {"@timestamp": {"gte": since}}});
        match self {
            Self::V4 => json!({"bool": {
                "filter": [since, {"range": {"rule.level": {"gte": HIGH_LEVEL}}}],
                "must_not": [{"term": {"rule.groups": "vulnerability-detector"}}],
            }}),
            Self::V5 => json!({"bool": {
                "filter": [since, {"terms": {"wazuh.rule.level": ["high", "critical"]}}],
                "must_not": [{"term": {"event.dataset": "wazuh.vd"}}],
            }}),
        }
    }

    fn critical(self) -> Value {
        match self {
            Self::V4 => json!({"range": {"rule.level": {"gte": CRITICAL_LEVEL}}}),
            Self::V5 => json!({"term": {"wazuh.rule.level": "critical"}}),
        }
    }
}

/// Whether the account may search what MonitorFlow reads. Without the
/// `generation`, only that it signs in: which indices to ask for is not
/// known.
pub async fn check(indexer: &Indexer, generation: Option<Generation>) -> Result<(), WazuhError> {
    let nothing = json!({"size": 0, "track_total_hits": false});
    let names = generation.unwrap_or(Generation::V4).names();
    for index in [names.alerts, names.vulnerabilities] {
        match indexer.search(index, &nothing).await {
            Err(error) if generation.is_none() && error.reason == Reason::Permission => {
                return Ok(())
            }
            Err(error) => return Err(error),
            Ok(_) => {}
        }
    }
    Ok(())
}

/// Vulnerabilities of every agent that has some.
pub async fn count_vulnerabilities(
    indexer: &Indexer,
    generation: Generation,
) -> Result<BTreeMap<String, Vulnerabilities>, WazuhError> {
    let names = generation.names();
    let sources = json!([
        {"agent": {"terms": {"field": names.agent}}},
        {"severity": {"terms": {"field": "vulnerability.severity"}}},
    ]);
    let mut counts: BTreeMap<String, Vulnerabilities> = BTreeMap::new();
    buckets(
        indexer,
        names.vulnerabilities,
        json!({"match_all": {}}),
        sources,
        json!({}),
        |agent, bucket| {
            let count = bucket["doc_count"].as_i64().unwrap_or(0);
            let entry = counts.entry(agent).or_default();
            let severity = bucket["key"]["severity"].as_str().unwrap_or_default();
            match severity.to_ascii_lowercase().as_str() {
                "critical" => entry.critical += count,
                "high" => entry.high += count,
                "medium" => entry.medium += count,
                "low" => entry.low += count,
                // Not rated yet.
                _ => {}
            }
        },
    )
    .await?;
    Ok(counts)
}

/// Serious alerts of the last hour, of every agent that has some.
pub async fn count_alerts(
    indexer: &Indexer,
    generation: Generation,
) -> Result<BTreeMap<String, Alerts>, WazuhError> {
    let names = generation.names();
    let mut counts = BTreeMap::new();
    buckets(
        indexer,
        names.alerts,
        generation.serious("now-1h"),
        json!([{"agent": {"terms": {"field": names.agent}}}]),
        json!({"critical": {"filter": generation.critical()}}),
        |agent, bucket| {
            let all = bucket["doc_count"].as_i64().unwrap_or(0);
            let critical = bucket["critical"]["doc_count"].as_i64().unwrap_or(0);
            counts.insert(
                agent,
                Alerts {
                    critical,
                    high: (all - critical).max(0),
                },
            );
        },
    )
    .await?;
    Ok(counts)
}

/// Calls `each` with the agent and every bucket of a composite
/// aggregation, page after page.
async fn buckets(
    indexer: &Indexer,
    index: &str,
    query: Value,
    sources: Value,
    inner: Value,
    mut each: impl FnMut(String, &Value),
) -> Result<(), WazuhError> {
    let mut after: Option<Value> = None;
    for _ in 0..MAX_PAGES {
        let mut composite = json!({"size": BUCKETS, "sources": sources});
        if let Some(after) = &after {
            composite["after"] = after.clone();
        }
        let mut pairs = json!({"composite": composite});
        if inner.as_object().is_some_and(|o| !o.is_empty()) {
            pairs["aggs"] = inner.clone();
        }
        let answer = indexer
            .search(
                index,
                &json!({"size": 0, "track_total_hits": false, "query": query, "aggs": {"pairs": pairs}}),
            )
            .await?;
        // Without any index there is no aggregation at all.
        let Some(found) = answer["aggregations"]["pairs"]["buckets"].as_array() else {
            return Ok(());
        };
        for bucket in found {
            if let Some(agent) = bucket["key"]["agent"].as_str() {
                each(agent.to_owned(), bucket);
            }
        }
        match answer["aggregations"]["pairs"].get("after_key") {
            Some(key) if found.len() == BUCKETS => after = Some(key.clone()),
            _ => return Ok(()),
        }
    }
    // Half a count reads as an improvement.
    Err(WazuhError::new(
        Reason::Answer,
        "the indexer holds more agents than MonitorFlow reads",
    ))
}

/// The worst vulnerabilities of `agent`, by severity then score.
pub async fn vulnerabilities(
    indexer: &Indexer,
    generation: Generation,
    agent: &str,
) -> Result<Page<Vulnerability>, WazuhError> {
    let names = generation.names();
    let rank = |severity: &str, boost: u32| {
        json!({"constant_score": {"boost": boost, "filter": {"terms":
            {"vulnerability.severity": [severity, severity.to_ascii_lowercase()]}}}})
    };
    let query = json!({
        "size": SHOWN,
        "track_total_hits": true,
        "query": {"bool": {
            "filter": [{"term": {names.agent: agent}}],
            "should": [rank("Critical", 4), rank("High", 3), rank("Medium", 2), rank("Low", 1)],
        }},
        "sort": [
            "_score",
            {"vulnerability.score.base": {"order": "desc", "missing": "_last", "unmapped_type": "float"}},
        ],
        "_source": [
            "vulnerability.id", "vulnerability.severity", "vulnerability.score.base",
            "vulnerability.detected_at", "vulnerability.published_at",
            "vulnerability.scanner.condition", "vulnerability.scanner.reference",
            "vulnerability.reference", "package.name", "package.version",
        ],
    });
    let answer = indexer.search(names.vulnerabilities, &query).await?;
    Ok(page(&answer, |source| {
        let text = |path: &str| text(source, path);
        Vulnerability {
            id: text("/vulnerability/id"),
            severity: text("/vulnerability/severity").to_ascii_lowercase(),
            score: source
                .pointer("/vulnerability/score/base")
                .and_then(Value::as_f64),
            package: text("/package/name"),
            version: text("/package/version"),
            condition: text("/vulnerability/scanner/condition"),
            detected_at: time(source, "/vulnerability/detected_at"),
            published_at: time(source, "/vulnerability/published_at"),
            reference: [
                "/vulnerability/scanner/reference",
                "/vulnerability/reference",
            ]
            .iter()
            // Several addresses can share the field.
            .flat_map(|p| {
                text(p)
                    .split([',', ' '])
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .find(|url| url.starts_with("https://")),
        }
    }))
}

/// The latest serious alerts of `agent`, of the last [`ALERT_DAYS`] days.
/// The original log line is not asked for: it can hold a password.
pub async fn alerts(
    indexer: &Indexer,
    generation: Generation,
    agent: &str,
) -> Result<Page<Alert>, WazuhError> {
    let names = generation.names();
    let mut serious = generation.serious(&format!("now-{ALERT_DAYS}d"));
    if let Some(filter) = serious["bool"]["filter"].as_array_mut() {
        filter.push(json!({"term": {names.agent: agent}}));
    }
    let fields = match generation {
        Generation::V4 => json!([
            "@timestamp",
            "rule.level",
            "rule.description",
            "rule.id",
            "rule.mitre.id"
        ]),
        Generation::V5 => json!([
            "@timestamp",
            "wazuh.rule.level",
            "wazuh.rule.title",
            "wazuh.rule.id",
            "wazuh.rule.mitre"
        ]),
    };
    let query = json!({
        "size": SHOWN,
        "track_total_hits": true,
        "query": serious,
        "sort": [{"@timestamp": {"order": "desc", "unmapped_type": "date"}}],
        "_source": fields,
    });
    let answer = indexer.search(names.alerts, &query).await?;
    Ok(page(&answer, |source| match generation {
        Generation::V4 => {
            let level = source.pointer("/rule/level").and_then(Value::as_u64);
            let critical = level.is_some_and(|l| l >= CRITICAL_LEVEL);
            Alert {
                at: time(source, "/@timestamp"),
                severity: if critical { "critical" } else { "high" }.into(),
                level: level.and_then(|l| i64::try_from(l).ok()),
                title: text(source, "/rule/description"),
                rule_id: text(source, "/rule/id"),
                techniques: techniques(source.pointer("/rule/mitre/id")),
            }
        }
        Generation::V5 => Alert {
            at: time(source, "/@timestamp"),
            severity: text(source, "/wazuh/rule/level"),
            level: None,
            title: text(source, "/wazuh/rule/title"),
            rule_id: text(source, "/wazuh/rule/id"),
            techniques: techniques(source.pointer("/wazuh/rule/mitre")),
        },
    }))
}

fn page<T>(answer: &Value, read: impl Fn(&Value) -> T) -> Page<T> {
    let items: Vec<T> = answer["hits"]["hits"]
        .as_array()
        .into_iter()
        .flatten()
        .take(SHOWN)
        .map(|hit| read(&hit["_source"]))
        .collect();
    let total = answer["hits"]["total"]["value"]
        .as_i64()
        .unwrap_or(items.len() as i64);
    Page { items, total }
}

/// Every technique identifier under `value`, whatever its shape: 4.x
/// lists identifiers, 5.x groups them by technique and subtechnique.
fn techniques(value: Option<&Value>) -> Vec<String> {
    fn collect(value: &Value, found: &mut Vec<String>) {
        match value {
            Value::String(s) => {
                let technique = s.strip_prefix('T').is_some_and(|rest| {
                    rest.len() <= 8
                        && rest.starts_with(|c: char| c.is_ascii_digit())
                        && rest.chars().all(|c| c.is_ascii_digit() || c == '.')
                });
                if technique && !found.contains(s) && found.len() < 10 {
                    found.push(s.clone());
                }
            }
            Value::Array(items) => items.iter().for_each(|v| collect(v, found)),
            Value::Object(fields) => fields.values().for_each(|v| collect(v, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    if let Some(value) = value {
        collect(value, &mut found);
    }
    found
}

fn text(source: &Value, path: &str) -> String {
    match source.pointer(path) {
        Some(Value::String(s)) => one_line(s, 500),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn time(source: &Value, path: &str) -> Option<Timestamp> {
    parse_time(source.pointer(path)?.as_str()?)
}

/// A time as Wazuh writes it. The far future stands for "always" on the
/// manager's own agent, and is no time.
pub fn parse_time(text: &str) -> Option<Timestamp> {
    text.parse::<Timestamp>()
        .ok()
        .filter(|t| t.utc().year() < 9999)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn techniques_are_found_in_both_shapes() {
        assert_eq!(
            techniques(Some(&json!(["T1110", "T1110.001", "T1110"]))),
            ["T1110", "T1110.001"]
        );
        assert_eq!(
            techniques(Some(&json!({
                "tactic": {"id": ["TA0006"], "name": ["Credential Access"]},
                "technique": {"id": ["T1110"], "name": ["Tampering"]},
                "subtechnique": {"id": "T1110.001"},
            }))),
            ["T1110.001", "T1110"]
        );
        assert!(techniques(None).is_empty());
    }

    #[test]
    fn times_of_wazuh_are_read_and_always_is_not_one() {
        assert!(parse_time("2026-12-24T05:06:40+00:00").is_some());
        assert!(parse_time("2026-12-24T05:06:13.548Z").is_some());
        assert_eq!(parse_time("9999-12-31T23:59:59+00:00"), None);
        assert_eq!(parse_time("n/a"), None);
    }

    #[test]
    fn a_page_reads_missing_fields_as_empty() {
        let read = page(
            &json!({"hits": {"total": {"value": 120}, "hits": [{"_source": {}}]}}),
            |s| text(s, "/vulnerability/id"),
        );
        assert_eq!(read.total, 120);
        assert_eq!(read.items, [""]);
    }
}
