//! What every adapter accepts as check suggestions (ADR-0239): one call to
//! `suggest_checks` with a list, checked strictly whatever the provider.
//! The model's way of making the call differs; the checks do not.
//!
//! Each suggestion is checked alone: one that fails is left out and
//! counted, with the reason logged, never its text, and the others stand.
//! These checks are about shape only. Whether the kind exists, its
//! parameters are valid and the alert's metric is one the kind produces
//! is the server's to say, as for a check added by hand.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::answer::Tool;
use crate::{AiError, CheckSuggestion, Suggestions, COMPARISONS, MAX_SUGGESTIONS};

pub const SUGGEST_TOOL: &str = "suggest_checks";

/// Most parameters of one suggestion, as the API takes on a check.
pub(crate) const MAX_PARAMS: usize = 32;
/// Longest parameter name, in bytes.
pub(crate) const MAX_PARAM_NAME: usize = 64;
/// Longest parameter value, in bytes.
pub(crate) const MAX_PARAM_VALUE: usize = 1024;
/// Longest kind or metric suffix, in bytes.
pub(crate) const MAX_NAME: usize = 64;
/// Shortest and longest interval, in seconds: 10 s to a day.
pub(crate) const MIN_INTERVAL: u32 = 10;
pub(crate) const MAX_INTERVAL: u32 = 86_400;
/// Longest time an alert's condition may have to hold, in minutes.
pub(crate) const MAX_DURATION: u32 = 1440;
/// Longest justification, in characters.
pub(crate) const MAX_JUSTIFICATION: usize = 300;

/// Rule every adapter that calls tools adds to the server's prompt.
pub(crate) const RULES_TOOL: &str = "\
Answer only by calling the tool `suggest_checks` exactly once, with the checks to \
add, or with an empty list when nothing is missing. Never answer with text alone.";

/// The tool, for adapters that call tools. Every field is required and
/// nothing else may join, as strict modes need: `warning` and `critical`
/// take null instead of being left out. Strict modes take no length or
/// number limits, so the descriptions state them and [`parse`] checks
/// them.
pub(crate) fn tool() -> Tool {
    let text = |description: &str| json!({"type": "string", "description": description});
    let level = |description: &str| json!({"type": ["number", "null"], "description": description});
    Tool {
        name: SUGGEST_TOOL,
        description: "Suggest the checks this server lacks, each with its alert. A person reads \
            every suggestion and adds it, changes it or refuses it; nothing is added alone.",
        schema: json!({
            "type": "object",
            "properties": {
                "suggestions": {
                    "type": "array",
                    "description": format!(
                        "At most {MAX_SUGGESTIONS} checks, the most useful first; an empty \
                         list when nothing is missing."
                    ),
                    "items": {
                        "type": "object",
                        "properties": {
                            "kind": text("A kind of the catalogue, like `systemd`."),
                            "params": {
                                "type": "array",
                                "description": format!(
                                    "Its parameters, at most {MAX_PARAMS}, as the catalogue \
                                     names them. Never a password, token or other secret."
                                ),
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "name": text("Like `units`."),
                                        "value": text("Like `nginx.service`, on one line."),
                                    },
                                    "required": ["name", "value"],
                                    "additionalProperties": false,
                                },
                            },
                            "interval_seconds": {
                                "type": "integer",
                                "description": format!(
                                    "How often it runs, {MIN_INTERVAL} to {MAX_INTERVAL} seconds."
                                ),
                            },
                            "metric": text(
                                "The suffix of a metric the kind produces, which the alert \
                                 watches, like `active`."
                            ),
                            "comparison": {
                                "type": "string",
                                "enum": COMPARISONS,
                                "description": "The side of the values that alarms.",
                            },
                            "warning": level("The value that opens a warning, or null."),
                            "critical": level(
                                "The value that opens a critical incident, or null. At least \
                                 one of warning and critical is a number."
                            ),
                            "duration_minutes": {
                                "type": "integer",
                                "description": format!(
                                    "How long the value must stay past it before an incident \
                                     opens, 0 to {MAX_DURATION} minutes."
                                ),
                            },
                            "justification": text(&format!(
                                "Why this server needs it, from what the data shows: one \
                                 sentence of at most {MAX_JUSTIFICATION} characters, in the \
                                 language the instructions ask for."
                            )),
                        },
                        "required": [
                            "kind", "params", "interval_seconds", "metric", "comparison",
                            "warning", "critical", "duration_minutes", "justification",
                        ],
                        "additionalProperties": false,
                    },
                },
            },
            "required": ["suggestions"],
            "additionalProperties": false,
        }),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    suggestions: Vec<Value>,
}

/// The suggestions of a call to `suggest_checks` with `input`: the
/// answer must be `{"suggestions": [...]}`, and each suggestion is then
/// checked alone. Beyond [`MAX_SUGGESTIONS`], the rest is left out.
pub(crate) fn parse(input: Value) -> Result<Suggestions, AiError> {
    let input: Input = serde_json::from_value(input)
        .map_err(|e| AiError::Malformed(format!("`{SUGGEST_TOOL}` input: {e}")))?;
    let mut out = Suggestions::default();
    for item in input.suggestions {
        match suggestion(item) {
            Ok(_) if out.checks.len() == MAX_SUGGESTIONS => left_out(&mut out, "one too many"),
            Ok(check) => out.checks.push(check),
            Err(reason) => left_out(&mut out, reason),
        }
    }
    Ok(out)
}

fn left_out(out: &mut Suggestions, reason: &str) {
    out.left_out += 1;
    tracing::info!(reason, "left a suggestion of the AI out");
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    kind: Value,
    params: Value,
    interval_seconds: Value,
    metric: Value,
    comparison: Value,
    warning: Value,
    critical: Value,
    duration_minutes: Value,
    justification: Value,
}

/// One suggestion: exactly its fields, each within its limits.
fn suggestion(value: Value) -> Result<CheckSuggestion, &'static str> {
    let item: Item = serde_json::from_value(value).map_err(|_| "not a suggestion's fields")?;
    let warning = level(item.warning)?;
    let critical = level(item.critical)?;
    if warning.is_none() && critical.is_none() {
        return Err("neither a warning nor a critical value");
    }
    let comparison = match item.comparison {
        Value::String(c) => COMPARISONS
            .iter()
            .find(|known| **known == c)
            .copied()
            .ok_or("an unknown comparison")?,
        _ => return Err("an unknown comparison"),
    };
    let justification = match item.justification {
        Value::String(text) => crate::answer::line(Value::String(text), MAX_JUSTIFICATION)?
            .ok_or("an empty justification")?,
        _ => return Err("a justification that is not text"),
    };
    Ok(CheckSuggestion {
        kind: name(item.kind).ok_or("a kind that is not a name")?,
        params: params(item.params)?,
        interval_seconds: number(item.interval_seconds, MIN_INTERVAL, MAX_INTERVAL)
            .ok_or("an interval out of 10 s to a day")?,
        metric: name(item.metric).ok_or("a metric that is not a suffix")?,
        comparison,
        warning,
        critical,
        duration_minutes: number(item.duration_minutes, 0, MAX_DURATION)
            .ok_or("a duration out of 0 to a day")?,
        justification,
    })
}

/// A kind or a metric suffix: lowercase letters, digits and `_`,
/// starting with a letter.
fn name(value: Value) -> Option<String> {
    let Value::String(text) = value else {
        return None;
    };
    let valid = text.len() <= MAX_NAME
        && text.starts_with(|c: char| c.is_ascii_lowercase())
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    valid.then_some(text)
}

/// The parameters, each name once, on one line, without control
/// characters.
fn params(value: Value) -> Result<BTreeMap<String, String>, &'static str> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Param {
        name: String,
        value: String,
    }
    let list: Vec<Param> = serde_json::from_value(value).map_err(|_| "parameters not a list")?;
    if list.len() > MAX_PARAMS {
        return Err("too many parameters");
    }
    let mut out = BTreeMap::new();
    for Param { name, value } in list {
        let name = name.trim().to_owned();
        if name.is_empty() || name.len() > MAX_PARAM_NAME || name.chars().any(char::is_control) {
            return Err("a parameter name out of bounds");
        }
        if value.len() > MAX_PARAM_VALUE || value.chars().any(char::is_control) {
            return Err("a parameter value out of bounds");
        }
        if out.insert(name, value.trim().to_owned()).is_some() {
            return Err("a parameter named twice");
        }
    }
    Ok(out)
}

/// A whole number within `min..=max`; a JSON float with no fraction is
/// one, as some models write `60.0`.
fn number(value: Value, min: u32, max: u32) -> Option<u32> {
    let n = value.as_f64()?;
    (n.fract() == 0.0 && n >= f64::from(min) && n <= f64::from(max)).then_some(n as u32)
}

/// A finite number, or null.
fn level(value: Value) -> Result<Option<f64>, &'static str> {
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => n
            .as_f64()
            .filter(|n| n.is_finite())
            .map(Some)
            .ok_or("a level that is not a number"),
        _ => Err("a level that is not a number"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nginx() -> Value {
        json!({
            "kind": "systemd",
            "params": [{"name": "units", "value": "nginx.service"}],
            "interval_seconds": 60,
            "metric": "active",
            "comparison": "<",
            "warning": null,
            "critical": 1,
            "duration_minutes": 2,
            "justification": "  nginx serves the site\nand nothing checks it. ",
        })
    }

    #[test]
    fn a_suggestion_is_read_whole() {
        let got = parse(json!({"suggestions": [nginx()]})).unwrap();
        assert_eq!(got.left_out, 0);
        assert_eq!(
            got.checks,
            [CheckSuggestion {
                kind: "systemd".into(),
                params: BTreeMap::from([("units".into(), "nginx.service".into())]),
                interval_seconds: 60,
                metric: "active".into(),
                comparison: "<",
                warning: None,
                critical: Some(1.0),
                duration_minutes: 2,
                justification: "nginx serves the site and nothing checks it.".into(),
            }]
        );
        // Nothing missing is an answer too.
        assert_eq!(
            parse(json!({"suggestions": []})).unwrap(),
            Suggestions::default()
        );
        // `60.0` is a whole number.
        let mut float = nginx();
        float["interval_seconds"] = json!(60.0);
        assert_eq!(
            parse(json!({"suggestions": [float]})).unwrap().checks[0].interval_seconds,
            60
        );
    }

    #[test]
    fn each_suggestion_is_checked_alone() {
        let with = |field: &str, value: Value| {
            let mut item = nginx();
            item[field] = value;
            item
        };
        let mut extra = nginx();
        extra["risk"] = json!("low");
        let mut missing = nginx();
        missing.as_object_mut().unwrap().remove("metric");
        let bad = [
            extra,
            missing,
            with("kind", json!("Systemd")),
            with("kind", json!("../x")),
            with("metric", json!("")),
            with("interval_seconds", json!(5)),
            with("interval_seconds", json!(60.5)),
            with("interval_seconds", json!("60")),
            with("comparison", json!("==")),
            with("critical", json!(null)),
            with("warning", json!("1")),
            with("duration_minutes", json!(-1)),
            with("duration_minutes", json!(1441)),
            with("justification", json!("")),
            with("justification", json!("x".repeat(MAX_JUSTIFICATION + 1))),
            with("justification", json!("ok\u{1b}[2J")),
            with("params", json!({"units": "nginx"})),
            with("params", json!([{"name": "units", "value": "a\nb"}])),
            with("params", json!([{"name": "", "value": "a"}])),
            with(
                "params",
                json!([{"name": "units", "value": "a"}, {"name": "units", "value": "b"}]),
            ),
            json!("systemd"),
        ];
        let count = bad.len();
        let mut items = bad.to_vec();
        items.push(nginx());
        let got = parse(json!({"suggestions": items})).unwrap();
        assert_eq!(got.left_out, count);
        assert_eq!(got.checks.len(), 1);
        assert_eq!(got.checks[0].kind, "systemd");
    }

    #[test]
    fn the_answer_itself_must_be_a_list_and_is_cut_at_the_limit() {
        for input in [
            json!([nginx()]),
            json!({"suggestions": nginx()}),
            json!({"suggestions": [], "note": "x"}),
            json!({}),
        ] {
            assert!(matches!(parse(input), Err(AiError::Malformed(_))));
        }
        let many: Vec<Value> = (0..MAX_SUGGESTIONS + 2).map(|_| nginx()).collect();
        let got = parse(json!({ "suggestions": many })).unwrap();
        assert_eq!((got.checks.len(), got.left_out), (MAX_SUGGESTIONS, 2));
    }

    #[test]
    fn the_strict_schema_requires_every_field_and_states_the_limits() {
        let schema = tool().schema;
        let item = &schema["properties"]["suggestions"]["items"];
        let properties: Vec<&String> = item["properties"].as_object().unwrap().keys().collect();
        let required: Vec<&str> = item["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(properties.len(), required.len());
        for name in properties {
            assert!(required.contains(&name.as_str()), "{name}");
        }
        assert_eq!(item["additionalProperties"], false);
        assert_eq!(
            item["properties"]["params"]["items"]["additionalProperties"],
            false
        );
        assert_eq!(
            item["properties"]["warning"]["type"],
            json!(["number", "null"])
        );
        let text = schema.to_string();
        for limit in [MAX_SUGGESTIONS, MAX_PARAMS, MAX_JUSTIFICATION] {
            assert!(text.contains(&format!("{limit}")), "{limit}");
        }
    }
}
