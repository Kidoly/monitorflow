//! Where an incident stands, read from its events alone.
//!
//! The loop keeps no state of its own: every step reads the incident's
//! events, takes the next action they call for and appends what it did.
//! A loop resumed after a restart, or after an approver decided, therefore
//! runs the same code as one that never stopped, and the AI gets back
//! exactly what the audit trail shows it was sent.
//!
//! A person's message (ADR-0223) resumes an AI that stopped, and an
//! incident that closed: what was in progress ends in the history, and
//! the command limit counts again from it.

use monitorflow_ai::{
    CommandOutcome, EarlierStep, Exchange, PersonMessage, ProposedCommand, StopDecision,
    StopOutcome,
};
use monitorflow_common::time::Timestamp;
use serde_json::Value;
use uuid::Uuid;

use super::reach::DiagnosisOnly;
use crate::remediation::audit::{EventKind, StoredEvent};
use crate::remediation::risk::Tier;

/// The end of each output stream sent back to the AI, in bytes. The audit
/// trail keeps up to the 64 KiB the server stores.
pub const AI_OUTPUT_BYTES: usize = 8 * 1024;

/// What the events call for next.
#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    /// Gather the context and record it.
    Context,
    /// Ask the AI for the next step.
    Ask,
    /// Classify the AI's proposal, recorded as event `seq`.
    Classify {
        seq: i64,
        diagnosis: String,
        proposal: ProposedCommand,
    },
    /// Run `command`, approved by the system (a tier that needs no
    /// approval) or by a user.
    Run {
        command: String,
        by_system: bool,
        /// The highest tier a user's approval covers; `None` for the
        /// system's, and for approvals recorded before it was.
        approved: Option<Tier>,
        /// Whether the snapshot hook already ran for it.
        snapshot_done: bool,
    },
    /// Wait for the result of the command queued as `command_id`.
    Wait { command_id: Uuid, command: String },
    /// The AI decided to stop at `at`.
    Stopped {
        outcome: StopOutcome,
        diagnosis: String,
        reason: String,
        at: Timestamp,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    /// The rendered context as sent, once recorded.
    pub context: Option<String>,
    /// Proposals and what became of them, and decisions to stop that a
    /// person's message followed, oldest first.
    pub history: Vec<EarlierStep>,
    /// What people wrote, oldest first, placed among `history`.
    pub messages: Vec<PersonMessage>,
    /// Commands queued so far.
    pub commands_queued: u32,
    /// Commands queued since the last message, all of them without one:
    /// the count the command limit applies to (ADR-0223).
    pub commands_since_message: u32,
    /// Why no command can run, as the context recorded it: the AI only
    /// diagnoses (ADR-0175).
    pub diagnosis_only: Option<DiagnosisOnly>,
    pub next: Next,
}

fn text(payload: &Value, key: &str) -> String {
    payload[key].as_str().unwrap_or_default().to_owned()
}

/// Reads `events`, in sequence order. Events the loop does not act on
/// (state changes, notes, escalations) are skipped, but for the one that
/// closed the incident, if a message follows it.
pub fn of(events: &[StoredEvent]) -> Progress {
    let mut progress = Progress {
        context: None,
        history: Vec::new(),
        messages: Vec::new(),
        commands_queued: 0,
        commands_since_message: 0,
        diagnosis_only: None,
        next: Next::Context,
    };
    // The proposal being worked on.
    let mut current: Option<(String, ProposedCommand)> = None;
    // Why the incident closed, until a message reopens it.
    let mut closed: Option<String> = None;
    for event in events {
        let p = &event.payload;
        match event.kind {
            EventKind::ContextSent => {
                progress.context = Some(text(&p["context"], "rendered"));
                progress.diagnosis_only = DiagnosisOnly::of_payload(p);
                progress.next = Next::Ask;
            }
            EventKind::AiProposal => match p["command"].as_str() {
                Some(command) => {
                    let proposal = ProposedCommand {
                        command: command.to_owned(),
                        reasoning: text(p, "reasoning"),
                    };
                    current = Some((text(p, "diagnosis"), proposal.clone()));
                    progress.next = Next::Classify {
                        seq: event.seq,
                        diagnosis: text(p, "diagnosis"),
                        proposal,
                    };
                }
                None => {
                    let outcome = match p["stop"].as_str() {
                        Some("resolved") => StopOutcome::Resolved,
                        _ => StopOutcome::Escalate,
                    };
                    progress.next = Next::Stopped {
                        outcome,
                        diagnosis: text(p, "diagnosis"),
                        reason: text(p, "reason"),
                        at: event.created_at,
                    };
                }
            },
            EventKind::Approval => {
                progress.next = Next::Run {
                    command: text(p, "command"),
                    by_system: event.actor_kind == "system",
                    approved: p["tier"].as_str().and_then(Tier::parse),
                    snapshot_done: false,
                };
            }
            EventKind::Snapshot => {
                if let Next::Run { snapshot_done, .. } = &mut progress.next {
                    *snapshot_done = true;
                }
            }
            EventKind::Rejection => {
                if let Some((diagnosis, proposal)) = current.take() {
                    let reason = match p["reason"].as_str() {
                        Some(reason) => format!("rejected by an approver: {reason}"),
                        None => "rejected by an approver".to_owned(),
                    };
                    progress.history.push(EarlierStep::from(Exchange {
                        diagnosis,
                        proposal,
                        outcome: CommandOutcome::NotRun { reason },
                    }));
                }
                progress.next = Next::Ask;
            }
            EventKind::CommandQueued => {
                progress.commands_queued += 1;
                progress.commands_since_message += 1;
                progress.next = Next::Wait {
                    command_id: p["command_id"]
                        .as_str()
                        .and_then(|id| id.parse().ok())
                        .unwrap_or_default(),
                    command: text(p, "command"),
                };
            }
            EventKind::CommandResult => {
                let command = match &progress.next {
                    Next::Wait { command, .. } => command.clone(),
                    _ => String::new(),
                };
                if let Some((diagnosis, proposal)) = current.take() {
                    let exit_code = p["exit_code"].as_i64().and_then(|c| i32::try_from(c).ok());
                    progress.history.push(EarlierStep::from(Exchange {
                        diagnosis,
                        proposal,
                        outcome: CommandOutcome::Executed {
                            command,
                            exit_code,
                            output: output(p),
                        },
                    }));
                }
                progress.next = Next::Ask;
            }
            EventKind::Message => {
                progress.resume(&mut current, closed.take());
                // After a command still in progress, which becomes the
                // next step of the history.
                let after_step = progress.history.len() + usize::from(current.is_some());
                progress.messages.push(PersonMessage {
                    author: text(p, "username"),
                    text: text(p, "text"),
                    after_step,
                });
                progress.commands_since_message = 0;
            }
            // The event that closes an incident holds its state change.
            EventKind::Escalation | EventKind::Note if p.get("to").is_some() => {
                closed = Some(match p["reason"].as_str() {
                    Some(reason) => reason.to_owned(),
                    None => text(p, "text"),
                });
            }
            EventKind::Classification
            | EventKind::Edit
            | EventKind::Escalation
            | EventKind::StateChange
            | EventKind::Note => {}
        }
    }
    progress
}

impl Progress {
    /// A message came: an AI that stopped is asked again, and so is an
    /// incident that closed, `closed` saying why; what it was doing then
    /// ends in the history. A command of a running incident goes on, and
    /// the AI reads the message at its next step.
    fn resume(&mut self, current: &mut Option<(String, ProposedCommand)>, closed: Option<String>) {
        match &self.next {
            Next::Stopped {
                outcome,
                diagnosis,
                reason,
                ..
            } => self.history.push(EarlierStep::Stop {
                diagnosis: diagnosis.clone(),
                decision: StopDecision {
                    outcome: *outcome,
                    reason: reason.clone(),
                },
            }),
            Next::Classify { .. } | Next::Run { .. } | Next::Wait { .. } => {
                let Some(why) = closed else { return };
                if let Some((diagnosis, proposal)) = current.take() {
                    let reason = match self.next {
                        Next::Wait { .. } => format!("no result, the incident stopped: {why}"),
                        _ => format!("not run, the incident stopped: {why}"),
                    };
                    self.history.push(EarlierStep::from(Exchange {
                        diagnosis,
                        proposal,
                        outcome: CommandOutcome::NotRun { reason },
                    }));
                }
            }
            Next::Context | Next::Ask => {}
        }
        self.next = match self.context {
            Some(_) => Next::Ask,
            None => Next::Context,
        };
    }
}

/// The redacted output of a `command_result` payload as the AI sees it:
/// the end of each stream, and the error if any.
fn output(payload: &Value) -> String {
    let mut out = String::new();
    for stream in ["stdout", "stderr"] {
        let text = payload[stream].as_str().unwrap_or_default();
        out.push_str(&format!(
            "--- {stream} ---\n{}\n",
            tail(text, AI_OUTPUT_BYTES)
        ));
    }
    if let Some(error) = payload["error"].as_str() {
        out.push_str(&format!("--- error ---\n{error}\n"));
    }
    out
}

pub use crate::remediation::redact::{head, tail};

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::remediation::audit::{Actor, IncidentState, NewEvent};
    use crate::remediation::risk::{classify, RuleSet};

    fn stored(events: Vec<NewEvent>) -> Vec<StoredEvent> {
        events
            .into_iter()
            .zip(1..)
            .map(|(e, seq)| {
                let (actor_kind, actor_id) = match e.actor {
                    Actor::User(id) => ("user", id.to_string()),
                    Actor::System => ("system", "server".into()),
                    Actor::Ai(m) => ("ai", m),
                    Actor::Peer(p) => ("peer", p),
                };
                StoredEvent {
                    seq,
                    kind: e.kind,
                    actor_kind: actor_kind.into(),
                    actor_id,
                    payload: e.payload,
                    created_at: Timestamp::now(),
                    prev_hash: Vec::new(),
                    hash: Vec::new(),
                }
            })
            .collect()
    }

    fn exchange(step: &EarlierStep) -> &Exchange {
        match step {
            EarlierStep::Command(exchange) => exchange,
            other => panic!("not a command: {other:?}"),
        }
    }

    fn context() -> NewEvent {
        NewEvent::context_sent("mock/m", json!({ "rendered": "BLOCKS", "redactions": {} }))
    }

    #[test]
    fn a_new_incident_needs_its_context_then_a_step() {
        assert_eq!(of(&[]).next, Next::Context);
        let progress = of(&stored(vec![context()]));
        assert_eq!(progress.next, Next::Ask);
        assert_eq!(progress.context.as_deref(), Some("BLOCKS"));
    }

    #[test]
    fn the_context_says_when_the_ai_only_diagnoses() {
        assert_eq!(of(&stored(vec![context()])).diagnosis_only, None);
        let mut event = context();
        event.payload["diagnosis_only"] = DiagnosisOnly::Device.payload();
        let progress = of(&stored(vec![event]));
        assert_eq!(progress.diagnosis_only, Some(DiagnosisOnly::Device));
        assert_eq!(progress.next, Next::Ask);
    }

    #[test]
    fn a_run_goes_from_proposal_to_history() {
        let id = Uuid::from_u128(7);
        let mut events = vec![
            context(),
            NewEvent::ai_proposal("mock/m", "disk full", "see usage", Some("df -h")),
        ];
        let progress = of(&stored(events.clone()));
        assert!(matches!(progress.next, Next::Classify { seq: 2, .. }));
        events.push(NewEvent::classification(
            "df -h",
            &classify("df -h", &RuleSet::default()),
        ));
        events.push(NewEvent::approval(Actor::System, "df -h"));
        let progress = of(&stored(events.clone()));
        assert_eq!(
            progress.next,
            Next::Run {
                command: "df -h".into(),
                by_system: true,
                approved: None,
                snapshot_done: false
            }
        );
        events.push(NewEvent::snapshot("none", None, "no snapshots"));
        assert!(matches!(
            of(&stored(events.clone())).next,
            Next::Run {
                snapshot_done: true,
                ..
            }
        ));
        events.push(NewEvent::command_queued(id, "df -h"));
        let progress = of(&stored(events.clone()));
        assert_eq!(progress.commands_queued, 1);
        assert_eq!(
            progress.next,
            Next::Wait {
                command_id: id,
                command: "df -h".into()
            }
        );
        events.push(NewEvent::command_result(
            "agent",
            id,
            Some(0),
            "100%",
            "",
            None,
            Duration::from_millis(5),
        ));
        let progress = of(&stored(events));
        assert_eq!(progress.next, Next::Ask);
        assert_eq!(progress.history.len(), 1);
        let CommandOutcome::Executed {
            command,
            exit_code,
            output,
        } = &exchange(&progress.history[0]).outcome
        else {
            panic!("not executed");
        };
        assert_eq!((command.as_str(), *exit_code), ("df -h", Some(0)));
        assert_eq!(output, "--- stdout ---\n100%\n--- stderr ---\n\n");
        assert_eq!(exchange(&progress.history[0]).diagnosis, "disk full");
    }

    #[test]
    fn approvals_by_users_rejections_and_stops() {
        let user = Uuid::from_u128(1);
        let mut events = vec![
            context(),
            NewEvent::ai_proposal("mock/m", "d", "r", Some("systemctl restart nginx")),
            NewEvent::edit(user, "systemctl restart nginx", "systemctl reload nginx"),
            NewEvent::approval(Actor::User(user), "systemctl reload nginx"),
        ];
        events[3].payload["tier"] = json!("low_impact");
        assert_eq!(
            of(&stored(events.clone())).next,
            Next::Run {
                command: "systemctl reload nginx".into(),
                by_system: false,
                approved: Some(Tier::LowImpact),
                snapshot_done: false
            }
        );
        events.truncate(2);
        events.push(NewEvent::rejection(
            user,
            "systemctl restart nginx",
            Some("no"),
        ));
        let progress = of(&stored(events.clone()));
        assert_eq!(progress.next, Next::Ask);
        assert_eq!(
            exchange(&progress.history[0]).outcome,
            CommandOutcome::NotRun {
                reason: "rejected by an approver: no".into()
            }
        );
        events.push(NewEvent::ai_stop(
            "mock/m",
            "fixed",
            "resolved",
            "space freed",
        ));
        let Next::Stopped {
            outcome, reason, ..
        } = of(&stored(events)).next
        else {
            panic!("not stopped");
        };
        assert_eq!(
            (outcome, reason.as_str()),
            (StopOutcome::Resolved, "space freed")
        );
    }

    fn message(text: &str) -> NewEvent {
        NewEvent::message(Uuid::from_u128(1), "alice", text)
    }

    fn closing(from: IncidentState, reason: &str) -> NewEvent {
        NewEvent::closing(from, IncidentState::Escalated, reason, "x", None, None)
    }

    #[test]
    fn messages_are_placed_among_the_steps_and_restart_the_command_count() {
        let id = Uuid::from_u128(7);
        let events = vec![
            message("the backups moved to /srv"),
            context(),
            NewEvent::ai_proposal("mock/m", "disk full", "see usage", Some("df -h")),
            NewEvent::approval(Actor::System, "df -h"),
            NewEvent::command_queued(id, "df -h"),
            NewEvent::command_result("agent", id, Some(0), "97%", "", None, Duration::ZERO),
        ];
        let progress = of(&stored(events.clone()));
        assert_eq!(progress.next, Next::Ask);
        assert_eq!(
            (progress.commands_queued, progress.commands_since_message),
            (1, 1)
        );
        assert_eq!(
            progress.messages,
            [PersonMessage {
                author: "alice".into(),
                text: "the backups moved to /srv".into(),
                after_step: 0,
            }]
        );
        let mut events = events;
        events.push(message("clean the apt cache"));
        let progress = of(&stored(events));
        assert_eq!(progress.messages[1].after_step, 1);
        assert_eq!(
            (progress.commands_queued, progress.commands_since_message),
            (1, 0)
        );
        assert_eq!(progress.next, Next::Ask);
    }

    #[test]
    fn a_message_before_the_context_waits_for_it() {
        let progress = of(&stored(vec![message("hello")]));
        assert_eq!(progress.next, Next::Context);
        assert_eq!(progress.messages.len(), 1);
    }

    #[test]
    fn a_message_after_a_stop_asks_again_with_the_stop_as_a_step() {
        let mut events = vec![
            context(),
            NewEvent::ai_stop("mock/m", "the apt cache holds 2 GB", "escalate", "allow it"),
        ];
        assert!(matches!(
            of(&stored(events.clone())).next,
            Next::Stopped { .. }
        ));
        events.push(closing(
            IncidentState::Running,
            "the AI escalated: allow it",
        ));
        events.push(message("go ahead"));
        events.push(NewEvent::state_change(
            Actor::User(Uuid::from_u128(1)),
            IncidentState::Escalated,
            IncidentState::Open,
        ));
        let progress = of(&stored(events));
        assert_eq!(progress.next, Next::Ask);
        assert_eq!(
            progress.history,
            [EarlierStep::Stop {
                diagnosis: "the apt cache holds 2 GB".into(),
                decision: StopDecision {
                    outcome: StopOutcome::Escalate,
                    reason: "allow it".into(),
                },
            }]
        );
        assert_eq!(progress.messages[0].after_step, 1);
    }

    #[test]
    fn a_message_on_a_closed_incident_ends_the_command_it_left() {
        let events = vec![
            context(),
            NewEvent::ai_proposal("mock/m", "d", "r", Some("systemctl restart nginx")),
            NewEvent::approval(Actor::User(Uuid::from_u128(1)), "systemctl restart nginx"),
            closing(IncidentState::Running, "the snapshot failed"),
            message("try again"),
        ];
        let progress = of(&stored(events));
        assert_eq!(progress.next, Next::Ask);
        assert_eq!(
            exchange(&progress.history[0]).outcome,
            CommandOutcome::NotRun {
                reason: "not run, the incident stopped: the snapshot failed".into()
            }
        );
        assert_eq!(progress.messages[0].after_step, 1);
    }

    #[test]
    fn a_running_command_goes_on_and_the_ai_reads_the_message_next() {
        let id = Uuid::from_u128(7);
        let events = vec![
            context(),
            NewEvent::ai_proposal("mock/m", "d", "r", Some("df -h")),
            message("also check /srv"),
        ];
        let progress = of(&stored(events.clone()));
        assert!(matches!(progress.next, Next::Classify { seq: 2, .. }));
        assert!(progress.history.is_empty());
        // Written after the AI proposed it: after that step.
        assert_eq!(progress.messages[0].after_step, 1);
        let mut events = events;
        events.push(NewEvent::approval(Actor::System, "df -h"));
        events.push(NewEvent::command_queued(id, "df -h"));
        events.push(NewEvent::command_result(
            "agent",
            id,
            Some(0),
            "",
            "",
            None,
            Duration::ZERO,
        ));
        let progress = of(&stored(events));
        assert_eq!(progress.next, Next::Ask);
        assert_eq!(progress.messages[0].after_step, 1);
        assert_eq!(progress.history.len(), 1);
        // Queued after the message: it counts against the new budget.
        assert_eq!(progress.commands_since_message, 1);
    }

    #[test]
    fn outputs_are_cut_at_their_end_on_char_boundaries() {
        let long = format!("{}é{}", "a".repeat(10), "b".repeat(AI_OUTPUT_BYTES));
        let cut = tail(&long, AI_OUTPUT_BYTES);
        assert!(cut.starts_with("[TRUNCATED: 12 bytes] b"), "{}", &cut[..30]);
        assert_eq!(tail("short", 10), "short");
        assert_eq!(head("ééé", 3), "é [TRUNCATED: 4 bytes]");
    }
}
