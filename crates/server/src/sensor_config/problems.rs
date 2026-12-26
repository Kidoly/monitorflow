//! What an agent's acknowledgement says of its checks: the revision it
//! applied, and the checks that do not work with why. Kept on the server's
//! row, so the interface and the API show it whatever the agent's log says.

use monitorflow_common::proto::v1::SensorConfigAck;
use serde::{Deserialize, Serialize};

use crate::ingest::journal::cut_at;
use crate::remediation::redact::Redactor;

/// Most checks kept per agent, and bytes of each error: the agent is not
/// trusted to send little.
const MAX_PROBLEMS: usize = 200;
const MAX_MESSAGE: usize = 300;

/// A check that does not work, by the name and instance of its spec.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub name: String,
    pub instance: String,
    /// The agent's words, redacted.
    pub message: String,
}

/// What an agent acknowledged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub revision: u64,
    pub problems: Vec<Problem>,
}

impl Applied {
    /// `revision`, with every check working.
    pub fn new(revision: u64) -> Self {
        Self {
            revision,
            problems: Vec::new(),
        }
    }
}

impl From<SensorConfigAck> for Applied {
    fn from(ack: SensorConfigAck) -> Self {
        let mut redactor = Redactor::new();
        // PostgreSQL's jsonb refuses NUL, and a name or an error has no
        // use for any other control character.
        let line = |text: &str| -> String {
            let text = &text[..cut_at(text, 4 * MAX_MESSAGE)];
            text.chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect()
        };
        let problems = ack
            .errors
            .iter()
            .take(MAX_PROBLEMS)
            .map(|error| {
                let redacted = redactor.redact(&line(&error.message));
                let message = redacted.as_str().trim();
                Problem {
                    name: line(&error.name),
                    instance: line(&error.instance),
                    message: message[..cut_at(message, MAX_MESSAGE)].to_owned(),
                }
            })
            .collect();
        Self {
            revision: ack.revision,
            problems,
        }
    }
}

#[cfg(test)]
mod tests {
    use monitorflow_common::proto::v1::SensorSpecError;

    use super::*;

    #[test]
    fn errors_are_redacted_and_bounded() {
        let error = |message: &str| SensorSpecError {
            name: "systemd".into(),
            instance: "nginx".into(),
            message: message.into(),
        };
        let mut errors = vec![
            error("systemctl show: 1 units, 2 asked"),
            error("cannot open postgres://app:hunter2secret@192.0.2.1/db\0\n"),
            error(&"\u{e9}".repeat(5_000)),
        ];
        errors.extend(std::iter::repeat_n(error("x"), 1_000));
        let applied = Applied::from(SensorConfigAck {
            revision: 4,
            errors,
        });
        assert_eq!(
            (applied.revision, applied.problems.len()),
            (4, MAX_PROBLEMS)
        );
        assert_eq!(
            applied.problems[0].message,
            "systemctl show: 1 units, 2 asked"
        );
        let kept = &applied.problems[1].message;
        assert!(kept.starts_with("cannot open postgres://"));
        assert!(!kept.contains("hunter2secret"));
        assert!(!kept.contains(char::is_control));
        assert!(applied.problems[2].message.len() <= MAX_MESSAGE);
    }
}
