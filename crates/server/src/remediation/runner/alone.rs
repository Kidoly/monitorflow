//! What AI remediation runs on a server without a person's approval, for
//! the run status of an alert (ADR-0181): the incident page says it under
//! the box where a person writes to the AI.
//!
//! Read-only commands always run at once. Beyond them, it is asked of the
//! functions the runner decides with, [`super::drive::automatic`] and the
//! agent's report, so what the page says cannot drift from what happens.

use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use super::{drive, reach};
use crate::commands::acceptance;
use crate::remediation::risk::{self, Shell};
use crate::scripts;

/// What runs without a person, besides read-only commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[schema(as = RemediationRunsAlone)]
#[serde(rename_all = "snake_case")]
pub enum RunsAlone {
    /// Every low-impact change: the site's policy, else its customer's,
    /// turns "run low-impact changes automatically" on.
    LowImpact,
    /// The two cleanups of ADR-0181 only, whatever the policy: the
    /// server's agent accepts root actions. Said while an administrator's
    /// deny rule leaves one of them.
    Cleanups,
    /// Nothing that changes the server: it waits for a person. Also where
    /// no command runs at all, which `diagnosis_only` says (ADR-0175).
    Nothing,
}

/// The root actions that run without a person, as the AI writes them,
/// with a size the parser accepts for the journal.
const CLEANUPS: [&str; 2] = [
    "monitorflow-root clean-package-cache",
    "monitorflow-root vacuum-journal 500M",
];

/// What an attempt on `metric` of `server_id` runs without a person.
pub async fn of(pool: &PgPool, server_id: Uuid, metric: &str) -> Result<RunsAlone, sqlx::Error> {
    if reach::of(pool, server_id, metric).await?.is_some() {
        return Ok(RunsAlone::Nothing);
    }
    let server: Option<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT si.customer_id, s.site_id, s.os_family
         FROM servers s JOIN sites si ON si.id = s.site_id WHERE s.id = $1",
    )
    .bind(server_id)
    .fetch_optional(pool)
    .await?;
    let Some((customer, site, os_family)) = server else {
        return Ok(RunsAlone::Nothing);
    };
    if risk::store::low_impact_auto(pool, customer, Some(site)).await? {
        return Ok(RunsAlone::LowImpact);
    }
    if !acceptance::root_actions_accepted(pool, server_id).await? {
        return Ok(RunsAlone::Nothing);
    }
    // As the runner decides each of them: an administrator's deny rule
    // still forbids one.
    let rules = risk::store::rule_set(pool, customer, Some(site)).await?;
    let shell = Shell::of(&os_family);
    for command in CLEANUPS {
        let (decision, _) =
            scripts::ai::classify_command(pool, customer, shell, command, &rules).await?;
        if drive::automatic(pool, customer, site, &decision).await? {
            return Ok(RunsAlone::Cleanups);
        }
    }
    Ok(RunsAlone::Nothing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remediation::risk::{Rule, RuleSet, AUTOMATIC_ROOT_ACTIONS};

    #[test]
    fn the_cleanups_are_the_root_actions_that_run_alone() {
        let rules = RuleSet::default();
        let decisions: Vec<_> = CLEANUPS
            .iter()
            .map(|command| risk::classify(command, &rules))
            .collect();
        assert!(decisions.iter().all(risk::Decision::automatic_root_action));
        let ids: Vec<_> = decisions
            .iter()
            .map(|d| match d.rule {
                Rule::Builtin { id } => id,
                Rule::Configured { .. } => "configured",
            })
            .collect();
        assert_eq!(ids, AUTOMATIC_ROOT_ACTIONS);
    }

    #[test]
    fn the_codes_are_the_ones_the_web_reads() {
        let codes = [
            RunsAlone::LowImpact,
            RunsAlone::Cleanups,
            RunsAlone::Nothing,
        ]
        .map(|alone| serde_json::to_value(alone).unwrap());
        assert_eq!(codes, ["low_impact", "cleanups", "nothing"]);
    }
}
