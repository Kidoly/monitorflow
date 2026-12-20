//! Drives one incident: each pass reads its events ([`progress::of`]),
//! takes the one action they call for and records it, until the incident
//! closes or waits for approval.
//!
//! A person may write while a pass works (ADR-0223). An answer of the AI
//! given without that message is not recorded, and a closing decided
//! without it does not happen: the next pass reads it and asks again.

use std::time::Duration;

use jiff::SignedDuration;
use monitorflow_ai::{Action, StepRequest, StopOutcome};
use monitorflow_common::command::{ROOT_ACTION, RUN_SCRIPT, SHELL};
use monitorflow_common::proto::v1::ShellCommand;
use monitorflow_common::time::Timestamp;
use prost::Message;
use serde_json::json;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::closing::CloseReason;
use super::earlier;
use super::hook::Change;
use super::progress::{self, head, Next, Progress};
use super::reach;
use super::store::{self, Incident};
use super::{prompt, DriveError, Shared};
use crate::commands::acceptance;
use crate::commands::{CommandRow, CommandStore, NewCommand, State};
use crate::remediation::audit::{self, Actor, IncidentState, NewEvent};
use crate::remediation::context::{self, Trigger};
use crate::remediation::language;
use crate::remediation::redact::Redactor;
use crate::remediation::risk::{self, Decision, RuleSet, Tier};
use crate::scripts;

/// Longest diagnosis, reasoning or reason of the AI stored, in bytes.
const AI_TEXT_BYTES: usize = 8 * 1024;

/// Whether a pass should run again.
enum Pass {
    Again,
    Done,
}

/// Runs passes until `incident` closes, waits for approval, or another
/// process drives it.
pub(super) async fn drive(shared: &Shared, id: Uuid) -> Result<(), DriveError> {
    loop {
        let Some(incident) = store::incident(&shared.pool, id).await? else {
            return Ok(());
        };
        match incident.state {
            IncidentState::Open => {
                let mut tx = shared.pool.begin().await?;
                if store::lock(&mut tx, id).await? == IncidentState::Open {
                    store::transition(&mut tx, id, IncidentState::Open, IncidentState::Running)
                        .await?;
                }
                tx.commit().await?;
                continue;
            }
            IncidentState::Running => {}
            _ => return Ok(()),
        }
        if let Pass::Done = pass(shared, &incident).await? {
            return Ok(());
        }
    }
}

async fn pass(shared: &Shared, incident: &Incident) -> Result<Pass, DriveError> {
    let events = audit::events(&shared.pool, incident.id).await?;
    let incident = &incident.as_of(&events);
    let progress = progress::of(&events);
    // A command in flight is waited for first, so its result is recorded.
    if !matches!(progress.next, Next::Wait { .. }) {
        if alert_resolved(shared, incident).await? {
            return finish(
                shared,
                incident,
                IncidentState::Resolved,
                CloseReason::SensorNormal,
            )
            .await;
        }
        if Timestamp::now() >= incident.deadline() {
            return duration_limit(shared, incident).await;
        }
    }
    // No command can run: the AI's answer is its diagnosis, and the
    // incident goes to a person with it (ADR-0175). A proposal is kept as
    // the AI wrote it, neither classified nor run.
    if let Some(why) = progress.diagnosis_only {
        if matches!(
            progress.next,
            Next::Classify { .. }
                | Next::Stopped {
                    outcome: StopOutcome::Escalate,
                    ..
                }
        ) {
            let reason = CloseReason::DiagnosisOnly(why);
            return finish(shared, incident, IncidentState::Escalated, reason).await;
        }
    }
    match progress.next.clone() {
        Next::Context => send_context(shared, incident).await,
        Next::Ask => ask(shared, incident, progress).await,
        Next::Classify {
            seq,
            diagnosis,
            proposal,
        } => {
            if progress.commands_since_message >= incident.max_commands() {
                let reason = CloseReason::CommandLimit(incident.max_commands.into());
                return finish(shared, incident, IncidentState::Escalated, reason).await;
            }
            route(
                shared,
                incident,
                seq,
                &diagnosis,
                &proposal.command,
                &proposal.reasoning,
            )
            .await
        }
        Next::Run {
            command,
            by_system,
            approved,
            snapshot_done,
        } => {
            let step = progress.commands_queued + 1;
            let approval = Approval {
                by_system,
                approved,
                snapshot_done,
            };
            run(shared, incident, &command, approval, step).await
        }
        Next::Wait {
            command_id,
            command,
        } => wait(shared, incident, command_id, &command).await,
        Next::Stopped {
            outcome: StopOutcome::Escalate,
            reason,
            ..
        } => {
            let reason = CloseReason::AiEscalated(reason);
            finish(shared, incident, IncidentState::Escalated, reason).await
        }
        Next::Stopped {
            outcome: StopOutcome::Resolved,
            at,
            ..
        } => confirm(shared, incident, at).await,
    }
}

async fn alert_resolved(shared: &Shared, incident: &Incident) -> Result<bool, DriveError> {
    match incident.alert_incident_id {
        Some(alert) => Ok(store::alert_resolved(&shared.pool, alert).await?),
        None => Ok(false),
    }
}

async fn duration_limit(shared: &Shared, incident: &Incident) -> Result<Pass, DriveError> {
    let reason = CloseReason::DurationLimit(incident.max_duration_s.into());
    finish_as(
        shared,
        incident,
        IncidentState::Escalated,
        reason,
        Pending::Expire,
    )
    .await
}

/// Gathers, redacts and records the context.
async fn send_context(shared: &Shared, incident: &Incident) -> Result<Pass, DriveError> {
    let trigger = match incident.alert_incident_id {
        Some(alert) => Trigger::of_incident(&shared.pool, alert).await?,
        None => None,
    };
    let Some(trigger) = trigger else {
        return finish(
            shared,
            incident,
            IncidentState::Failed,
            CloseReason::AlertGone,
        )
        .await;
    };
    let gathered = context::gather(
        &shared.backends,
        &trigger,
        &shared.settings.context_limits,
        Timestamp::now(),
    )
    .await
    .and_then(|context| Ok((context.render()?, context.redactions)));
    let (mut rendered, redactions) = match gathered {
        Ok(gathered) => gathered,
        Err(error) => {
            let reason = CloseReason::ContextFailed(error.to_string());
            return finish(shared, incident, IncidentState::Failed, reason).await;
        }
    };
    // A new attempt on an alert still open learns how the ones before it
    // went (ADR-0165).
    if let Some(alert) = incident.alert_incident_id {
        let attempts = earlier::of(&shared.pool, alert, incident.id).await?;
        if !attempts.is_empty() {
            rendered.push_str(&context::block(
                earlier::BLOCK,
                &earlier::render(&attempts),
                shared.settings.context_limits.section_bytes,
            ));
        }
    }
    let mut event = NewEvent::context_sent(
        &shared.model,
        json!({ "rendered": rendered, "redactions": redactions }),
    );
    // Decided once, with the context: the rest of the incident follows it
    // even if the server's report changes meanwhile.
    if let Some(why) = reach::of(&shared.pool, incident.server_id, &trigger.metric).await? {
        event.payload["diagnosis_only"] = why.payload();
    }
    append(shared, incident, event).await
}

/// Asks the AI for the next step and records its answer.
async fn ask(shared: &Shared, incident: &Incident, progress: Progress) -> Result<Pass, DriveError> {
    let language = language::effective(&shared.pool).await?;
    let system_prompt = match progress.diagnosis_only {
        Some(why) => prompt::diagnosis_only(why.for_prompt(), incident.shell(), language),
        None => {
            let offered =
                scripts::ai::offered(&shared.pool, incident.customer_id, incident.shell()).await?;
            let root_actions =
                acceptance::root_actions_accepted(&shared.pool, incident.server_id).await?;
            prompt::system(
                prompt::Limits {
                    max_commands: incident.max_commands(),
                    commands_left: incident
                        .max_commands()
                        .saturating_sub(progress.commands_since_message),
                    command_timeout: shared.settings.command_timeout,
                    shell: incident.shell(),
                    root_actions,
                    language,
                },
                &scripts::ai::describe(&offered),
            )
        }
    };
    let request = StepRequest {
        system_prompt,
        context: vec![prompt::context_block(
            progress.context.as_deref().unwrap_or_default(),
        )],
        history: progress.history,
        messages: progress.messages,
    };
    let deadline = instant(incident.deadline());
    let step = match tokio::time::timeout_at(deadline, shared.provider.next_step(&request)).await {
        // The next pass escalates.
        Err(_) => return Ok(Pass::Again),
        Ok(Err(error)) => {
            let reason = CloseReason::AiFailed(error.to_string());
            return finish(shared, incident, IncidentState::Failed, reason).await;
        }
        Ok(Ok(step)) => step,
    };
    let diagnosis = head(&step.diagnosis, AI_TEXT_BYTES);
    let event = match &step.action {
        Action::Run(proposal) => NewEvent::ai_proposal(
            &shared.model,
            &diagnosis,
            &head(&proposal.reasoning, AI_TEXT_BYTES),
            Some(&proposal.command),
        ),
        Action::Stop(stop) => {
            let outcome = match stop.outcome {
                StopOutcome::Resolved => "resolved",
                StopOutcome::Escalate => "escalate",
            };
            NewEvent::ai_stop(
                &shared.model,
                &diagnosis,
                outcome,
                &head(&stop.reason, AI_TEXT_BYTES),
            )
        }
    }
    .with_chat(&step.chat);
    let Some(mut tx) = leased(shared, incident.id).await? else {
        return Ok(Pass::Done);
    };
    // Given without a message written meanwhile: asked again with it. The
    // incident's row first, which a message's insert locks too: one
    // committed before is seen, and one after comes after this answer.
    store::lock(&mut tx, incident.id).await?;
    if store::message_after(&mut *tx, incident.id, incident.seen_seq).await? {
        return Ok(Pass::Again);
    }
    audit::append_in(&mut tx, incident.id, event).await?;
    tx.commit().await?;
    Ok(Pass::Again)
}

async fn rules(shared: &Shared, incident: &Incident) -> Result<RuleSet, DriveError> {
    Ok(risk::store::rule_set(&shared.pool, incident.customer_id, Some(incident.site_id)).await?)
}

/// The rules' decision on `command`, and the library script it calls, if
/// it is one (ADR-0189): the script's lines and values are classified,
/// and a script the AI may not use there is forbidden.
async fn decide(
    shared: &Shared,
    incident: &Incident,
    command: &str,
) -> Result<(Decision, Option<scripts::ai::Resolved>), DriveError> {
    let rules = rules(shared, incident).await?;
    Ok(scripts::ai::classify_command(
        &shared.pool,
        incident.customer_id,
        incident.shell(),
        command,
        &rules,
    )
    .await?)
}

/// Whether `decision` lets a command run without a human on servers of
/// `site`, of `customer`. The run status says what runs alone with it
/// ([`super::alone`]).
pub(super) async fn automatic(
    pool: &PgPool,
    customer: Uuid,
    site: Uuid,
    decision: &Decision,
) -> Result<bool, sqlx::Error> {
    Ok(match decision.tier {
        Tier::ReadOnly => true,
        // The root actions that lose nothing useful (ADR-0181).
        Tier::LowImpact if decision.automatic_root_action() => true,
        Tier::LowImpact => risk::store::low_impact_auto(pool, customer, Some(site)).await?,
        Tier::HighImpact | Tier::Forbidden => false,
    })
}

/// [`automatic`] for `incident`.
async fn automatic_for(
    shared: &Shared,
    incident: &Incident,
    decision: &Decision,
) -> Result<bool, DriveError> {
    let (customer, site) = (incident.customer_id, incident.site_id);
    Ok(automatic(&shared.pool, customer, site, decision).await?)
}

/// Classifies the proposal by the rules and approves it, parks it for a
/// human or refuses it, with its classification, in one transaction.
async fn route(
    shared: &Shared,
    incident: &Incident,
    seq: i64,
    diagnosis: &str,
    command: &str,
    reasoning: &str,
) -> Result<Pass, DriveError> {
    let (decision, _) = decide(shared, incident, command).await?;
    let automatic = automatic_for(shared, incident, &decision).await?;
    let Some(mut tx) = leased(shared, incident.id).await? else {
        return Ok(Pass::Done);
    };
    if store::lock(&mut tx, incident.id).await? != IncidentState::Running {
        return Ok(Pass::Again);
    }
    audit::append_in(
        &mut tx,
        incident.id,
        NewEvent::classification(command, &decision),
    )
    .await?;
    let pass = if automatic {
        audit::append_in(
            &mut tx,
            incident.id,
            NewEvent::approval(Actor::System, command),
        )
        .await?;
        Pass::Again
    } else if decision.tier == Tier::Forbidden {
        let reason = CloseReason::ForbiddenProposal(decision.reason.clone());
        let to = IncidentState::Escalated;
        if !close_in(&mut tx, incident, to, &reason, Pending::Cancel).await? {
            return Ok(Pass::Again);
        }
        Pass::Done
    } else {
        store::insert_pending(
            &mut tx,
            incident.id,
            seq,
            diagnosis,
            command,
            reasoning,
            &decision,
        )
        .await?;
        store::transition(
            &mut tx,
            incident.id,
            IncidentState::Running,
            IncidentState::AwaitingApproval,
        )
        .await?;
        Pass::Done
    };
    if let Pass::Done = pass {
        store::release(&mut *tx, Some(incident.id), shared.holder).await?;
    }
    tx.commit().await?;
    Ok(pass)
}

/// Who approved a command about to run, and how far its run went.
struct Approval {
    by_system: bool,
    /// The highest tier a user's approval covers, when it says.
    approved: Option<Tier>,
    snapshot_done: bool,
}

/// Runs the snapshot hook for a change, then queues the exact approved
/// command with its event.
async fn run(
    shared: &Shared,
    incident: &Incident,
    command: &str,
    approval: Approval,
    step: u32,
) -> Result<Pass, DriveError> {
    let Approval {
        by_system,
        approved,
        snapshot_done,
    } = approval;
    // The rules again, on exactly what is about to run: an edited command
    // is still refused when forbidden, and a system approval needs a tier
    // that runs without one.
    let rules = rules(shared, incident).await?;
    let (decision, script) = scripts::ai::classify_command(
        &shared.pool,
        incident.customer_id,
        incident.shell(),
        command,
        &rules,
    )
    .await?;
    // A root action goes to the agent's root helper, never to a shell.
    let root = match script {
        Some(_) => None,
        None => risk::root_action(incident.shell(), command, &rules),
    };
    if decision.tier == Tier::Forbidden {
        let reason = CloseReason::ApprovedForbidden(decision.reason);
        return finish(shared, incident, IncidentState::Escalated, reason).await;
    }
    // A person approved it at most at `approved`: rules changed since
    // may rate it above what their role lets them approve.
    let above = approved.is_some_and(|approved| decision.tier > approved);
    if above || (by_system && !automatic_for(shared, incident, &decision).await?) {
        let reason = CloseReason::NeedsApproval(decision.reason);
        return finish(shared, incident, IncidentState::Escalated, reason).await;
    }
    // Before any snapshot: the agent would refuse the command anyway.
    if script.is_some() {
        if let Some(why) = acceptance::script_refusal_of(&shared.pool, incident.server_id).await? {
            let reason = CloseReason::ScriptsOff(why.to_owned());
            return finish(shared, incident, IncidentState::Escalated, reason).await;
        }
    } else if let Some(refusal) =
        acceptance::shell_refusal(&shared.pool, incident.server_id).await?
    {
        return finish(
            shared,
            incident,
            IncidentState::Escalated,
            CloseReason::Refused(refusal),
        )
        .await;
    }
    if root.is_some() {
        if let Some(refusal) = acceptance::root_refusal(&shared.pool, incident.server_id).await? {
            let reason = CloseReason::RootRefused(refusal);
            return finish(shared, incident, IncidentState::Escalated, reason).await;
        }
    }
    // Clearing a cache or old journal files is not worth a snapshot.
    let needs_snapshot = decision.tier != Tier::ReadOnly && !decision.automatic_root_action();
    if needs_snapshot && !snapshot_done {
        let change = Change {
            incident_id: incident.id,
            server_id: incident.server_id,
            step,
            command,
            tier: decision.tier,
        };
        let deadline = instant(incident.deadline());
        return match tokio::time::timeout_at(deadline, shared.hook.before_change(&change)).await {
            // The next pass escalates at the duration limit.
            Err(_) => Ok(Pass::Again),
            Ok(Ok(snapshot)) => {
                let event = NewEvent::snapshot(
                    &snapshot.method,
                    snapshot.name.as_deref(),
                    &snapshot.detail,
                );
                append(shared, incident, event).await
            }
            Ok(Err(error)) => {
                let reason = CloseReason::SnapshotFailed(error.to_string());
                finish(shared, incident, IncidentState::Escalated, reason).await
            }
        };
    }
    let timeout = shared.settings.command_timeout;
    let (kind, payload) = match (&script, &root) {
        // The incident's own timeout bounds the script's, as the loop
        // waits no longer for its result.
        (Some(resolved), _) => (RUN_SCRIPT, scripts::ai::payload(resolved, timeout)),
        (None, Some(action)) => (ROOT_ACTION, action.to_proto().encode_to_vec()),
        (None, None) => (
            SHELL,
            ShellCommand {
                command: command.to_owned(),
                timeout_seconds: u32::try_from(timeout.as_secs()).unwrap_or(u32::MAX),
            }
            .encode_to_vec(),
        ),
    };
    let Some(mut tx) = leased(shared, incident.id).await? else {
        return Ok(Pass::Done);
    };
    if store::lock(&mut tx, incident.id).await? != IncidentState::Running {
        return Ok(Pass::Again);
    }
    let row = CommandStore::enqueue_in(
        &mut *tx,
        &NewCommand {
            server_id: incident.server_id,
            kind: kind.into(),
            payload,
            ttl: timeout,
            requested_by: None,
            campaign_id: None,
        },
    )
    .await?;
    audit::append_in(
        &mut tx,
        incident.id,
        NewEvent::command_queued(row.id, command),
    )
    .await?;
    tx.commit().await?;
    shared.commands.dispatch(&incident.peer_id);
    Ok(Pass::Again)
}

/// Waits for the result of `command_id` and records it, redacted. A
/// command that did not run to completion, or no result in time,
/// escalates.
async fn wait(
    shared: &Shared,
    incident: &Incident,
    command_id: Uuid,
    command: &str,
) -> Result<Pass, DriveError> {
    let store = shared.commands.store();
    let Some(row) = store.get(command_id).await? else {
        return finish(
            shared,
            incident,
            IncidentState::Failed,
            CloseReason::CommandGone,
        )
        .await;
    };
    let limit = (row.issued_at
        + SignedDuration::try_from(shared.settings.command_timeout + shared.settings.result_grace)
            .unwrap_or_default())
    .min(incident.deadline());
    let mut row = row;
    while !row.state.is_final() && Timestamp::now() < limit {
        tokio::time::sleep(shared.settings.result_poll).await;
        row = store.get(command_id).await?.unwrap_or(row);
    }
    if !row.state.is_final() {
        let waited = (limit - row.issued_at).as_secs();
        let reason = format!("no result within {waited} s");
        if store::cancel_queued(&shared.pool, command_id, &reason).await? {
            tracing::info!(incident = %incident.id, command_id = %command_id, "cancelled an undelivered remediation command");
        }
        let mut event = NewEvent::command_result(
            &incident.peer_id,
            command_id,
            None,
            "",
            "",
            Some(&reason),
            elapsed(&row),
        );
        // The server's own words, as a code for clients to translate.
        event.payload["error_code"] = json!("no_result");
        event.payload["limit"] = json!(waited);
        if let Pass::Done = append(shared, incident, event).await? {
            return Ok(Pass::Done);
        }
        if limit >= incident.deadline() {
            return duration_limit(shared, incident).await;
        }
        let reason = CloseReason::TimedOut(command.to_owned());
        return finish(shared, incident, IncidentState::Escalated, reason).await;
    }
    let mut redactor = Redactor::new();
    let stdout = redactor.redact(row.stdout.as_deref().unwrap_or_default());
    let stderr = redactor.redact(row.stderr.as_deref().unwrap_or_default());
    let error = row.error.as_deref().map(|e| redactor.redact(e));
    let completed = row.started_at.is_some()
        && matches!(row.state, State::Succeeded | State::Failed)
        && row.exit_code.is_some_and(|c| c >= 0);
    let exit_code = if completed { row.exit_code } else { None };
    let event = NewEvent::command_result(
        &incident.peer_id,
        command_id,
        exit_code,
        stdout.as_str(),
        stderr.as_str(),
        error.as_ref().map(|e| e.as_str()),
        elapsed(&row),
    );
    if let Pass::Done = append(shared, incident, event).await? {
        return Ok(Pass::Done);
    }
    if !completed {
        let why = error.map_or_else(|| row.state.as_str().to_owned(), |e| e.to_string());
        let reason = CloseReason::Incomplete(why);
        return finish(shared, incident, IncidentState::Escalated, reason).await;
    }
    Ok(Pass::Again)
}

fn elapsed(row: &CommandRow) -> Duration {
    let start = row.started_at.unwrap_or(row.issued_at);
    let end = row.finished_at.unwrap_or_else(Timestamp::now);
    Duration::try_from(end - start).unwrap_or_default()
}

/// The AI says the problem is fixed: waits for the sensor to agree.
async fn confirm(
    shared: &Shared,
    incident: &Incident,
    said_at: Timestamp,
) -> Result<Pass, DriveError> {
    let limit = (said_at
        + SignedDuration::try_from(shared.settings.resolve_wait).unwrap_or_default())
    .min(incident.deadline());
    loop {
        if alert_resolved(shared, incident).await? {
            return finish(
                shared,
                incident,
                IncidentState::Resolved,
                CloseReason::SensorNormal,
            )
            .await;
        }
        // A person wrote: the AI is asked again.
        if store::message_after(&shared.pool, incident.id, incident.seen_seq).await? {
            return Ok(Pass::Again);
        }
        if Timestamp::now() >= limit {
            return finish(
                shared,
                incident,
                IncidentState::Escalated,
                CloseReason::NotFixed,
            )
            .await;
        }
        tokio::time::sleep(shared.settings.result_poll).await;
    }
}

/// Begins a transaction that renews this process's lease on `incident`,
/// so what the pass records commits only while the lease is held: a
/// process taking the lease once it expires waits for that commit and
/// reads it. `None` when another process took the lease; the pass then
/// records nothing and the driver stops.
async fn leased(
    shared: &Shared,
    incident: Uuid,
) -> Result<Option<Transaction<'static, Postgres>>, DriveError> {
    let mut tx = shared.pool.begin().await?;
    if store::renew(&mut *tx, incident, shared.holder, shared.settings.lease_ttl).await? {
        Ok(Some(tx))
    } else {
        tracing::warn!(%incident, "lost the remediation lease; stopped driving");
        Ok(None)
    }
}

/// Appends `event` while this process holds the lease.
async fn append(shared: &Shared, incident: &Incident, event: NewEvent) -> Result<Pass, DriveError> {
    let Some(mut tx) = leased(shared, incident.id).await? else {
        return Ok(Pass::Done);
    };
    audit::append_in(&mut tx, incident.id, event).await?;
    tx.commit().await?;
    Ok(Pass::Again)
}

/// Closes `incident` as `to` and gives up its lease.
async fn finish(
    shared: &Shared,
    incident: &Incident,
    to: IncidentState,
    reason: CloseReason,
) -> Result<Pass, DriveError> {
    finish_as(shared, incident, to, reason, Pending::Cancel).await
}

async fn finish_as(
    shared: &Shared,
    incident: &Incident,
    to: IncidentState,
    reason: CloseReason,
    pending: Pending,
) -> Result<Pass, DriveError> {
    let Some(mut tx) = leased(shared, incident.id).await? else {
        return Ok(Pass::Done);
    };
    if !close_in(&mut tx, incident, to, &reason, pending).await? {
        return Ok(Pass::Again);
    }
    store::release(&mut *tx, Some(incident.id), shared.holder).await?;
    tx.commit().await?;
    // The reason may quote the AI, untrusted text: it stays in the audit
    // trail, out of the logs.
    tracing::info!(incident = %incident.id, state = to.as_str(), "remediation incident closed");
    Ok(Pass::Done)
}

/// What becomes of a command still waiting for approval when its incident
/// closes.
#[derive(Debug, Clone, Copy)]
pub(super) enum Pending {
    /// The incident closed for another reason.
    Cancel,
    /// The duration limit passed.
    Expire,
}

/// Closes `incident` as `to` unless already closed, or written to since
/// it was read.
pub(super) async fn close(
    pool: &sqlx::PgPool,
    incident: &Incident,
    to: IncidentState,
    reason: &CloseReason,
    pending: Pending,
) -> Result<(), DriveError> {
    let mut tx = pool.begin().await?;
    if close_in(&mut tx, incident, to, reason, pending).await? {
        tx.commit().await?;
    }
    Ok(())
}

/// [`close`] in `tx`: one event, an `escalation` for an incident handed
/// over (escalated or failed) or a `note` for one resolved, that also
/// records the state change; then its pending command ended and its state
/// set. A separate `state_change` would log the same moment twice.
/// `false`, with nothing written, when a person wrote after the last event
/// read with `incident`: the decision did not know it (ADR-0223).
async fn close_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    incident: &Incident,
    to: IncidentState,
    reason: &CloseReason,
    pending: Pending,
) -> Result<bool, DriveError> {
    let (seen, incident) = (incident.seen_seq, incident.id);
    let from = store::lock(tx, incident).await?;
    if from.is_closed() {
        return Ok(true);
    }
    if store::message_after(&mut **tx, incident, seen).await? {
        return Ok(false);
    }
    let mut event = NewEvent::closing(
        from,
        to,
        &reason.text(),
        reason.code(),
        reason.detail(),
        reason.limit(),
    );
    if let CloseReason::DiagnosisOnly(_) = reason {
        event.payload["diagnosis_only"] = json!(true);
    }
    audit::append_in(tx, incident, event).await?;
    let pending = match pending {
        Pending::Cancel => "cancelled",
        Pending::Expire => "expired",
    };
    store::close_pending(tx, incident, pending).await?;
    store::set_state(tx, incident, to).await?;
    Ok(true)
}

/// `at` as a Tokio instant, now when past.
fn instant(at: Timestamp) -> tokio::time::Instant {
    let left = Duration::try_from(at - Timestamp::now()).unwrap_or_default();
    tokio::time::Instant::now() + left
}
