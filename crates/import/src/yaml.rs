//! YAML read within bounds that grow with its text. One alias stands for
//! a whole anchored list: a few megabytes of YAML can stand for a
//! thousand billion values, which would fill the server's memory. The
//! parser counts the values it reads and those its aliases replay, and
//! stops at one per byte of the text plus a margin.

use serde::de::DeserializeOwned;
use serde_saphyr::budget::BudgetBreach;
use serde_saphyr::{Error, Options};

/// Values a document may hold beyond one per byte of its text: room for
/// anchors a small configuration reuses.
const EXTRA_VALUES: usize = 1_000_000;

/// `text` read as YAML into `T`, unless it or its aliases hold more values
/// than [`limit`] allows.
pub fn from_str<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    let limit = limit(text);
    serde_saphyr::from_str_with_options(text, options(limit)).map_err(|error| {
        match original(&error) {
            // Without aliases a document holds about a value per byte at
            // most: past the limit, its aliases repeat it.
            Error::AliasReplayLimitExceeded { .. }
            | Error::Budget {
                breach: BudgetBreach::Events { .. } | BudgetBreach::Nodes { .. },
                ..
            } => format!("its aliases repeat it to more than {limit} values"),
            _ => error.to_string(),
        }
    })
}

/// How many values `text` may hold.
fn limit(text: &str) -> usize {
    text.len().saturating_add(EXTRA_VALUES)
}

/// The parser's own limits, the rest left as it sets them (nesting
/// depth, anchors, documents).
fn options(limit: usize) -> Options {
    serde_saphyr::options! {
        budget: serde_saphyr::budget! {
            // A large export without aliases reads whole.
            max_events: limit,
            max_nodes: limit,
            // Many aliases of one anchor are fine: what they replay is
            // bounded below.
            enforce_alias_anchor_ratio: false,
        },
        alias_limits: serde_saphyr::alias_limits! {
            max_total_replayed_events: limit,
        },
        // Errors give the line and column, never the text around them:
        // a configuration holds passwords.
        with_snippet: false,
    }
}

/// The error behind the locations of an alias.
fn original(mut error: &Error) -> &Error {
    while let Error::AliasError { error: inner, .. } | Error::WithSnippet { error: inner, .. } =
        error
    {
        error = inner;
    }
    error
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;

    #[test]
    fn documents_read_with_their_anchors() {
        let text = "a: &x [1, 2]\nb: *x\nport: 9100\n";
        let value: Value = from_str(text).unwrap();
        assert_eq!(value, json!({"a": [1, 2], "b": [1, 2], "port": 9100}));
        #[derive(serde::Deserialize, Debug, PartialEq)]
        struct Typed {
            port: String,
        }
        // A number read into a string.
        assert_eq!(
            from_str::<Typed>("port: 9100").unwrap(),
            Typed {
                port: "9100".into()
            }
        );
        let error = from_str::<Value>("a: [").unwrap_err();
        assert!(!error.is_empty() && !error.contains("aliases"), "{error}");
        // A tagged value reads as the value.
        let tagged: Value = from_str("!tag {a: 1}").unwrap();
        assert_eq!(tagged, json!({"a": 1}));
    }

    /// One alias per item of a list of aliases to a long list: a few
    /// hundred kilobytes that stand for a hundred million values.
    #[test]
    fn aliases_cannot_expand_a_document_past_its_size() {
        let long = vec!["x"; 10_000].join(",");
        let aliases = vec!["*a"; 10_000].join(",");
        let text = format!("a: &a [{long}]\nb: [{aliases}]\n");
        let started = std::time::Instant::now();
        let error = from_str::<Value>(&text).unwrap_err();
        assert!(error.contains("aliases"), "{error}");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "{:?}",
            started.elapsed()
        );
    }

    /// Within the bound: an anchor reused many times, and a document of
    /// more values than the parser allows by default.
    #[test]
    fn large_documents_and_reused_anchors_read() {
        let aliases = vec!["*d"; 1_000].join(", ");
        let text = format!("d: &d {{scrape_interval: 15s}}\njobs: [{aliases}]\n");
        let value: Value = from_str(&text).unwrap();
        assert_eq!(value["jobs"].as_array().unwrap().len(), 1_000);
        assert_eq!(value["jobs"][999], json!({"scrape_interval": "15s"}));

        let many = vec!["1"; 300_000].join(",");
        let value: Vec<u8> = from_str(&format!("[{many}]")).unwrap();
        assert_eq!(value.len(), 300_000);
    }

    #[test]
    fn errors_do_not_quote_the_text() {
        let error = from_str::<Value>("smtp_auth_password: hunter2\nroute: [\n").unwrap_err();
        assert!(!error.contains("hunter2"), "{error}");
    }
}
