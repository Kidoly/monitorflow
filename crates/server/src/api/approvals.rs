//! The approval queue (architecture §8 Approval, ADR-0045): commands the
//! risk rules parked for a human, and the approvers' decisions on them.
//!
//! Everyone who reads an incident's site sees its pending command. Low
//! impact commands need an approver or administrator role on the site,
//! high impact ones an administrator role; any approver may reject. A
//! decision is [`approval::decide`], which resumes the loop, and an
//! `audit_log` row, in one transaction.

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::Json;
use monitorflow_common::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::access::authorize;
use super::audit::{self, Event};
use super::auth::CurrentUser;
use super::proxmox::SnapshotSupport;
use super::roles::Role;
use super::sensors::{body, parse_id};
use super::{ApiError, ApiState};
use crate::commands::acceptance;
use crate::remediation::approval::{self, check_command, check_reason, DecideError, Verdict};
use crate::remediation::audit::AuditError;
use crate::remediation::risk::{self, Shell, Tier};
use crate::remediation::snapshot::{local, GuestKind, Mapped, VmRef};

/// Most items of one listing. Every awaiting incident has at most one.
pub const MAX_ITEMS: i64 = 500;

/// The least role that may approve a command of `tier` (ADR-0045).
pub fn approver_role(tier: Tier) -> Role {
    match tier {
        Tier::ReadOnly | Tier::LowImpact => Role::Approver,
        Tier::HighImpact | Tier::Forbidden => Role::Administrator,
    }
}

/// Query string of `GET /api/remediation/approvals`.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct ListParams {
    /// Commands for this customer's servers.
    pub customer_id: Option<Uuid>,
    /// Commands for this site's servers.
    pub site_id: Option<Uuid>,
    /// Commands for this server.
    pub server_id: Option<Uuid>,
}

#[derive(Debug, sqlx::FromRow)]
struct Row {
    id: Uuid,
    incident_id: Uuid,
    customer_id: Uuid,
    customer_name: String,
    site_id: Uuid,
    site_name: String,
    server_id: Uuid,
    hostname: String,
    alert_incident_id: Option<Uuid>,
    metric: String,
    instance: String,
    #[sqlx(skip)]
    check: Option<crate::check_names::CheckRef>,
    command: String,
    diagnosis: String,
    reasoning: String,
    tier: String,
    rule: serde_json::Value,
    reason: String,
    commands_run: i64,
    max_commands: i32,
    opened_at: Timestamp,
    proposed_at: Timestamp,
    deadline: Timestamp,
    cluster: Option<String>,
    node: Option<String>,
    vmid: Option<i32>,
    kind: Option<String>,
    cannot_snapshot: Option<String>,
    left_out: Option<String>,
    shell_acceptance: Option<String>,
    os_family: String,
    storage: Option<sqlx::types::Json<local::Storage>>,
}

/// One command waiting for approval. Field names and types are part of
/// the API contract: add fields, never rename or remove them.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PendingView {
    /// The pending command; decisions go to `/approvals/{id}/...`.
    pub id: Uuid,
    /// The AI remediation incident it belongs to.
    pub incident_id: Uuid,
    pub customer_id: Uuid,
    pub customer_name: String,
    pub site_id: Uuid,
    pub site_name: String,
    pub server_id: Uuid,
    pub hostname: String,
    /// The alert that started the remediation, if it still exists.
    pub alert_incident_id: Option<Uuid>,
    /// The alert's metric and instance (`""` for none).
    pub metric: String,
    pub instance: String,
    /// The check that writes the metric, as in `GET /api/incidents`.
    pub check: Option<crate::check_names::CheckRef>,
    /// The proposed command, exactly as it would run.
    pub command: String,
    /// The AI's text: untrusted, shown as data.
    pub diagnosis: String,
    /// Why the AI proposes this command; untrusted, shown as data.
    pub reasoning: String,
    /// `low_impact` or `high_impact`, from the rules, never from the AI.
    pub tier: Tier,
    /// The rule that gave the tier: `{"source": "builtin" | "configured",
    /// "id"}`.
    pub rule: serde_json::Value,
    /// Why the rule gave this tier, in plain words.
    pub reason: String,
    /// Commands the incident ran since a person last wrote to the AI on
    /// it, or since it opened (ADR-0223), and its limit.
    pub commands_run: i64,
    pub max_commands: i32,
    /// When the remediation incident opened.
    pub opened_at: Timestamp,
    /// When the AI proposed this command.
    pub proposed_at: Timestamp,
    /// `max_duration_s` after `opened_at`, or after a person last wrote to
    /// the AI on it (ADR-0223): the incident escalates then, and a
    /// decision after it is 409.
    pub deadline: Timestamp,
    /// Whether the user may approve this command as proposed, and reject
    /// it. UX hints: the decision routes check again.
    pub can_approve: bool,
    pub can_reject: bool,
    /// What the server's agent last said it does with these commands:
    /// `accepted`, `off`, `unsupported`, or `null` when unknown (ADR-0076).
    /// Approving is 409 once it refuses them.
    pub shell_acceptance: Option<String>,
    /// Whether a change on this server is snapshotted first, on Proxmox
    /// (ADR-0044) or locally (ADR-0094); when not, rollback is limited.
    pub snapshots: SnapshotSupport,
    /// What runs the command: `posix` (`/bin/sh`) or `powershell`
    /// (Windows PowerShell), from the server's system (ADR-0084).
    pub shell: Shell,
}

/// Body of `GET /api/remediation/approvals`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PendingList {
    /// Nearest deadline first.
    pub approvals: Vec<PendingView>,
}

/// Body of `POST .../approve`.
#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ApproveRequest {
    /// Runs this instead of the proposal, recorded as an `edit`: at most
    /// 4096 bytes. Absent, or the same as the proposal, runs the proposal.
    pub command: Option<String>,
}

/// Body of `POST .../reject`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RejectRequest {
    /// Sent back to the AI with the rejection, and recorded: 1 to 1000
    /// characters.
    pub reason: String,
}

/// Answer of both decision routes.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct DecisionView {
    /// The pending command decided.
    pub id: Uuid,
    /// Its AI remediation incident.
    pub incident_id: Uuid,
    /// `approved` or `rejected`.
    pub state: &'static str,
    /// What will run, or what was rejected.
    pub command: String,
    /// Whether an edited command runs instead of the proposal.
    pub edited: bool,
}

/// `GET /api/remediation/approvals`: the pending commands of the user's
/// sites.
pub async fn list(
    State(state): State<ApiState>,
    user: CurrentUser,
    params: Result<Query<ListParams>, QueryRejection>,
) -> Result<Json<PendingList>, ApiError> {
    let Query(params) = params.map_err(|r| ApiError::Invalid(r.body_text()))?;
    if !user.can_read() {
        return Err(ApiError::Forbidden);
    }
    let (all_sites, sites) = user.readable_sites().bind();
    let mut rows: Vec<Row> = sqlx::query_as(
        "SELECT p.id, p.incident_id, i.customer_id, c.name AS customer_name, s.site_id,
                si.name AS site_name, i.server_id, s.hostname, i.alert_incident_id, i.metric,
                i.instance, p.command, p.diagnosis, p.reasoning, p.tier, p.rule, p.reason,
                (SELECT count(*) FROM remediation_incident_events e
                 WHERE e.incident_id = i.id AND e.kind = 'command_queued'
                   AND e.seq > coalesce(m.seq, 0)) AS commands_run,
                i.max_commands, i.opened_at, p.created_at AS proposed_at,
                greatest(i.opened_at, m.at) + make_interval(secs => i.max_duration_s)
                    AS deadline,
                v.cluster, v.node, v.vmid, v.kind, v.cannot_snapshot, v.left_out,
                s.command_kinds->>'shell' AS shell_acceptance,
                s.os_family, st.report AS storage
         FROM remediation_pending_commands p
         JOIN remediation_incidents i ON i.id = p.incident_id
         JOIN servers s ON s.id = i.server_id
         JOIN sites si ON si.id = s.site_id
         JOIN customers c ON c.id = i.customer_id
         LEFT JOIN server_proxmox_vms v ON v.server_id = i.server_id
         LEFT JOIN server_storage st ON st.server_id = i.server_id
         -- Limits count from the incident's last message (ADR-0223).
         CROSS JOIN LATERAL (SELECT max(e.seq) AS seq, max(e.created_at) AS at
                             FROM remediation_incident_events e
                             WHERE e.incident_id = i.id AND e.kind = 'message') m
         WHERE p.state = 'pending' AND i.state = 'awaiting_approval'
           AND ($1 OR s.site_id = ANY($2))
           AND ($3::uuid IS NULL OR i.customer_id = $3)
           AND ($4::uuid IS NULL OR s.site_id = $4)
           AND ($5::uuid IS NULL OR i.server_id = $5)
         ORDER BY deadline, p.id
         LIMIT $6",
    )
    .bind(all_sites)
    .bind(&sites)
    .bind(params.customer_id)
    .bind(params.site_id)
    .bind(params.server_id)
    .bind(MAX_ITEMS)
    .fetch_all(&state.pool)
    .await?;
    crate::check_names::attach(
        &state.pool,
        &mut rows,
        |r| Some((r.server_id, r.metric.as_str(), r.instance.as_str())),
        |r, check| r.check = Some(check),
    )
    .await?;
    let settings = &state.settings;
    let rejecters = user.sites_with(Role::Approver);
    let approvals = rows
        .into_iter()
        .map(|row| {
            let tier = parse_tier(&row.tier)?;
            let mapping = match (row.cluster, row.node, row.vmid, row.kind) {
                (Some(cluster), Some(node), Some(vmid), Some(kind)) => Some(Mapped {
                    vm: VmRef {
                        cluster,
                        node,
                        vmid: u32::try_from(vmid).unwrap_or_default(),
                        kind: GuestKind::parse(&kind).unwrap_or_default(),
                    },
                    cannot_snapshot: row.cannot_snapshot,
                }),
                _ => None,
            };
            let clusters = settings.proxmox_clusters_for(row.customer_id, row.site_id);
            let snapshots = SnapshotSupport::of(settings, &clusters, mapping, row.left_out);
            Ok(PendingView {
                id: row.id,
                incident_id: row.incident_id,
                customer_id: row.customer_id,
                customer_name: row.customer_name,
                site_id: row.site_id,
                site_name: row.site_name,
                server_id: row.server_id,
                hostname: row.hostname,
                alert_incident_id: row.alert_incident_id,
                metric: row.metric,
                instance: row.instance,
                check: row.check,
                command: row.command,
                diagnosis: row.diagnosis,
                reasoning: row.reasoning,
                tier,
                rule: row.rule,
                reason: row.reason,
                commands_run: row.commands_run,
                max_commands: row.max_commands,
                opened_at: row.opened_at,
                proposed_at: row.proposed_at,
                deadline: row.deadline,
                can_approve: user.sites_with(approver_role(tier)).contains(row.site_id),
                can_reject: rejecters.contains(row.site_id),
                shell_acceptance: row.shell_acceptance,
                shell: Shell::of(&row.os_family),
                snapshots: snapshots.with_local(&row.os_family, row.storage.as_ref().map(|s| &s.0)),
            })
        })
        .collect::<Result<_, ApiError>>()?;
    Ok(Json(PendingList { approvals }))
}

/// `POST /api/remediation/approvals/{id}/approve`: runs the command, or
/// the edited `command`. The role needed is the higher of the tier the
/// command was parked with and the final command's tier under the rules
/// of now, so neither an edit nor a removed allow rule lowers it.
pub async fn approve(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<ApproveRequest>, JsonRejection>,
) -> Result<Json<DecisionView>, ApiError> {
    let target = target(&state, &user, &id).await?;
    let request = body(request)?;
    let edited = request.command.filter(|c| *c != target.command);
    if let Some(command) = &edited {
        check_command(command).map_err(|m| ApiError::Invalid(m.into()))?;
    }
    // Classified again even unedited: the rules may have changed since.
    let command = edited.as_deref().unwrap_or(&target.command);
    let rules =
        risk::store::rule_set(&state.pool, target.customer_id, Some(target.site_id)).await?;
    let (decision, script) = crate::scripts::ai::classify_command(
        &state.pool,
        target.customer_id,
        target.shell,
        command,
        &rules,
    )
    .await?;
    if decision.tier == Tier::Forbidden {
        let which = if edited.is_some() {
            "edited"
        } else {
            "proposed"
        };
        return Err(ApiError::Invalid(format!(
            "the {which} command is forbidden: {}",
            decision.reason
        )));
    }
    let tier = target.tier.max(decision.tier);
    if !user
        .sites_with(approver_role(tier))
        .contains(target.site_id)
    {
        return Err(ApiError::Forbidden);
    }
    // It would only come back refused, with the incident gone to a person.
    if script.is_some() {
        // A library script (ADR-0189): the agent's report for scripts.
        if let Some(why) = acceptance::script_refusal_of(&state.pool, target.server_id).await? {
            return Err(ApiError::Conflict(why.into()));
        }
    } else if let Some(refusal) = acceptance::shell_refusal(&state.pool, target.server_id).await? {
        return Err(ApiError::Conflict(refusal.message().into()));
    }
    decide(
        &state,
        &user,
        target,
        tier,
        Verdict::Approve { edited, tier },
        "remediation.approve",
    )
    .await
}

/// `POST /api/remediation/approvals/{id}/reject`: drops the command with
/// a reason, which the AI gets back.
pub async fn reject(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<RejectRequest>, JsonRejection>,
) -> Result<Json<DecisionView>, ApiError> {
    let target = target(&state, &user, &id).await?;
    let request = body(request)?;
    let reason = request.reason.trim().to_owned();
    check_reason(&reason).map_err(|m| ApiError::Invalid(m.into()))?;
    if !user.sites_with(Role::Approver).contains(target.site_id) {
        return Err(ApiError::Forbidden);
    }
    let tier = target.tier;
    decide(
        &state,
        &user,
        target,
        tier,
        Verdict::Reject { reason },
        "remediation.reject",
    )
    .await
}

/// What the decision routes need of a pending command before deciding.
struct Target {
    id: Uuid,
    customer_id: Uuid,
    site_id: Uuid,
    server_id: Uuid,
    command: String,
    tier: Tier,
    shell: Shell,
}

/// The pending command `id`, decided or not, if the user reads its site.
async fn target(state: &ApiState, user: &CurrentUser, id: &str) -> Result<Target, ApiError> {
    let id = parse_id(id)?;
    let row: Option<(Uuid, Uuid, Uuid, String, String, String)> = sqlx::query_as(
        "SELECT i.customer_id, s.site_id, s.id, p.command, p.tier, s.os_family
         FROM remediation_pending_commands p
         JOIN remediation_incidents i ON i.id = p.incident_id
         JOIN servers s ON s.id = i.server_id
         WHERE p.id = $1",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await?;
    authorize(user, row.as_ref().map(|r| r.1), false)?;
    let (customer_id, site_id, server_id, command, tier, os_family) =
        row.ok_or(ApiError::NotFound)?;
    Ok(Target {
        id,
        customer_id,
        site_id,
        server_id,
        command,
        tier: parse_tier(&tier)?,
        shell: Shell::of(&os_family),
    })
}

async fn decide(
    state: &ApiState,
    user: &CurrentUser,
    target: Target,
    tier: Tier,
    verdict: Verdict,
    action: &str,
) -> Result<Json<DecisionView>, ApiError> {
    let mut tx = state.pool.begin().await?;
    let decided = approval::decide(&mut tx, target.id, user.id, &verdict)
        .await
        .map_err(|e| match e {
            DecideError::NotFound => ApiError::NotFound,
            DecideError::Conflict(message) => ApiError::Conflict(message.into()),
            DecideError::Audit(AuditError::Database(e)) | DecideError::Database(e) => {
                ApiError::Database(e)
            }
            DecideError::Audit(other) => ApiError::Internal(other.to_string()),
        })?;
    let actor = user.id.to_string();
    let incident = decided.incident_id.to_string();
    // Commands and reasons are in the incident's chain; the summary row
    // only says who decided what.
    audit::record(
        &mut *tx,
        Event {
            actor_kind: "user",
            actor_id: &actor,
            action,
            target: Some(("remediation_incident", &incident)),
            details: json!({
                "pending_command_id": target.id,
                "tier": tier,
                "edited": decided.edited,
            }),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Json(DecisionView {
        id: target.id,
        incident_id: decided.incident_id,
        state: match verdict {
            Verdict::Approve { .. } => "approved",
            Verdict::Reject { .. } => "rejected",
        },
        command: decided.command,
        edited: decided.edited,
    }))
}

fn parse_tier(text: &str) -> Result<Tier, ApiError> {
    Tier::parse(text).ok_or_else(|| ApiError::Internal(format!("unknown tier {text}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_impact_needs_an_administrator() {
        assert_eq!(approver_role(Tier::ReadOnly), Role::Approver);
        assert_eq!(approver_role(Tier::LowImpact), Role::Approver);
        assert_eq!(approver_role(Tier::HighImpact), Role::Administrator);
        assert_eq!(approver_role(Tier::Forbidden), Role::Administrator);
        // Operators rank below approvers.
        assert!(Role::Operator < approver_role(Tier::LowImpact));
    }

    #[test]
    fn bodies_refuse_unknown_fields() {
        let approve: ApproveRequest = serde_json::from_str("{}").unwrap();
        assert_eq!(approve.command, None);
        assert!(serde_json::from_str::<ApproveRequest>(r#"{"tier": "read_only"}"#).is_err());
        assert!(serde_json::from_str::<RejectRequest>("{}").is_err());
    }
}
