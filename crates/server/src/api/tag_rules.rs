//! The rules of tags (ADR-0240): conditions on the system, its version,
//! the site, the host name, and the software and services a server has,
//! that put a tag on every server one of them matches. The matching itself
//! is in [`crate::tags`]; this checks and stores the rules a tag holds,
//! and previews what rules would match.

use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use uuid::Uuid;

use super::auth::CurrentUser;
use super::sensors::body;
use super::tags::owner_of;
use super::{ApiError, ApiState};
use crate::tags::{self as matching, MAX_PATTERN, MAX_RULES, SYSTEMS};

/// Most servers [`preview`] names; it counts them all.
const PREVIEW_SERVERS: i64 = 100;

/// One rule: it puts the tag on a server when every condition it sets
/// holds. Patterns take `*` and `?`, match the whole value and ignore case.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[schema(as = TagRule)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// `linux` (any Linux family), `debian`, `rhel`, `windows` or `device`.
    #[serde(default)]
    pub system: Option<String>,
    /// A pattern on the system and version the agent reports, like
    /// `Ubuntu 24.04*`.
    #[serde(default)]
    pub version: Option<String>,
    /// Only servers of this site.
    #[serde(default)]
    pub site_id: Option<Uuid>,
    /// A pattern on the server's name, like `web-*`.
    #[serde(default)]
    pub hostname: Option<String>,
    /// A pattern on a Linux package, a third-party app or a Windows
    /// program of the server, like `postgresql*`.
    #[serde(default)]
    pub software: Option<String>,
    /// A pattern on a service of its inventory or a running service
    /// discovery saw, with or without `.service`, like `nginx`.
    #[serde(default)]
    pub service: Option<String>,
}

/// Body of `POST /api/tags/preview`.
#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
#[schema(as = TagPreviewRequest)]
#[serde(deny_unknown_fields)]
pub struct PreviewRequest {
    /// The customer of the tag; absent or `null` for a global one.
    #[serde(default)]
    pub customer_id: Option<Uuid>,
    /// 1 to 20 rules, as a tag holds them.
    pub rules: Vec<Rule>,
}

/// A server the rules match.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = TagPreviewServer)]
pub struct PreviewServer {
    pub id: Uuid,
    pub hostname: String,
    pub site_id: Uuid,
    pub site_name: String,
}

/// Body of the answer of `POST /api/tags/preview`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = TagPreview)]
pub struct Preview {
    /// How many servers and devices the rules match, among those the user
    /// reads.
    pub total: i64,
    /// The first 100 of them, by site and name.
    pub servers: Vec<PreviewServer>,
}

/// A pattern of a rule, trimmed, or why not.
fn pattern(field: &str, value: &Option<String>) -> Result<Option<String>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    let value = value.trim();
    if value.is_empty()
        || value.chars().count() > MAX_PATTERN
        || value.chars().any(char::is_control)
    {
        return Err(format!(
            "The {field} of a rule is a pattern of 1 to {MAX_PATTERN} characters."
        ));
    }
    Ok(Some(value.to_owned()))
}

/// `rules` trimmed, or why they say nothing sensible.
pub(super) fn checked(rules: &[Rule]) -> Result<Vec<Rule>, String> {
    if rules.len() > MAX_RULES {
        return Err(format!("A tag has at most {MAX_RULES} rules."));
    }
    let mut checked: Vec<Rule> = Vec::with_capacity(rules.len());
    for rule in rules {
        let system = match rule.system.as_deref().map(str::trim) {
            None => None,
            Some(s) if SYSTEMS.contains(&s) => Some(s.to_owned()),
            Some(_) => {
                return Err(format!(
                    "The system of a rule is one of {}.",
                    SYSTEMS.join(", ")
                ))
            }
        };
        let rule = Rule {
            system,
            version: pattern("version", &rule.version)?,
            site_id: rule.site_id,
            hostname: pattern("host name", &rule.hostname)?,
            software: pattern("software", &rule.software)?,
            service: pattern("service", &rule.service)?,
        };
        if rule == Rule::default() {
            return Err("Each rule needs at least one condition.".into());
        }
        if checked.contains(&rule) {
            return Err("A rule is listed twice.".into());
        }
        checked.push(rule);
    }
    Ok(checked)
}

/// 400 unless every site the rules name is one of `customer`'s, or any
/// site for a global tag, and one the user reads.
pub(super) async fn check_sites(
    db: &mut PgConnection,
    user: &CurrentUser,
    customer: Option<Uuid>,
    rules: &[Rule],
) -> Result<(), ApiError> {
    for site in rules.iter().filter_map(|r| r.site_id) {
        let owner: Option<Uuid> = sqlx::query_scalar("SELECT customer_id FROM sites WHERE id = $1")
            .bind(site)
            .fetch_optional(&mut *db)
            .await?;
        let fits = owner.is_some_and(|owner| customer.is_none_or(|c| c == owner));
        if !fits || !user.readable_sites().contains(site) {
            return Err(ApiError::Invalid(format!(
                "{site} is not a site of this tag's customer."
            )));
        }
    }
    Ok(())
}

/// The rules of the tags `ids`, by tag and position.
pub(super) async fn of_tags(
    db: &mut PgConnection,
    ids: &[Uuid],
) -> Result<Vec<(Uuid, Rule)>, sqlx::Error> {
    type Line = (
        Uuid,
        Option<String>,
        Option<String>,
        Option<Uuid>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let lines: Vec<Line> = sqlx::query_as(
        "SELECT tag_id, system, version, site_id, hostname, software, service
         FROM tag_rules WHERE tag_id = ANY($1) ORDER BY tag_id, position",
    )
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    Ok(lines
        .into_iter()
        .map(|l| {
            let rule = Rule {
                system: l.1,
                version: l.2,
                site_id: l.3,
                hostname: l.4,
                software: l.5,
                service: l.6,
            };
            (l.0, rule)
        })
        .collect())
}

/// Replaces the rules of the tag `id`, then puts it on the servers they
/// match now and takes it off those they no longer match.
pub(super) async fn store(
    db: &mut PgConnection,
    id: Uuid,
    rules: &[Rule],
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM tag_rules WHERE tag_id = $1")
        .bind(id)
        .execute(&mut *db)
        .await?;
    for (position, rule) in rules.iter().enumerate() {
        sqlx::query(
            "INSERT INTO tag_rules (tag_id, position, system, version, site_id, hostname,
                                    software, service)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(id)
        .bind(i16::try_from(position).unwrap_or(0))
        .bind(&rule.system)
        .bind(&rule.version)
        .bind(rule.site_id)
        .bind(&rule.hostname)
        .bind(&rule.software)
        .bind(&rule.service)
        .execute(&mut *db)
        .await?;
    }
    matching::evaluate(db, matching::Scope::Tags(&[id])).await?;
    Ok(())
}

/// `POST /api/tags/preview`: the servers the user reads that `rules`
/// would put the tag on now. Nothing is saved.
pub async fn preview(
    State(state): State<ApiState>,
    user: CurrentUser,
    request: Result<Json<PreviewRequest>, JsonRejection>,
) -> Result<Json<Preview>, ApiError> {
    let request = body(request)?;
    let mut conn = state.pool.acquire().await?;
    let customer = owner_of(&mut conn, &user, request.customer_id).await?;
    if request.rules.is_empty() {
        return Err(ApiError::Invalid("Give at least one rule.".into()));
    }
    let rules = checked(&request.rules).map_err(ApiError::Invalid)?;
    check_sites(&mut conn, &user, customer, &rules).await?;
    let (all_sites, sites) = user.readable_sites().bind();
    type Line = (Uuid, String, Uuid, String, i64);
    // SQL-safe: interpolates only the constant RULE_MATCHES.
    let lines: Vec<Line> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT c.id, c.hostname, c.site_id, si.name, count(*) OVER ()
         FROM servers c JOIN sites si ON si.id = c.site_id
         WHERE ($1 OR c.site_id = ANY($2)) AND ($3::uuid IS NULL OR si.customer_id = $3)
           AND EXISTS (SELECT 1 FROM jsonb_to_recordset($4) AS r(
                   system text, version text, site_id uuid, hostname text, software text,
                   service text)
               WHERE {})
         ORDER BY si.name, c.hostname, c.id
         LIMIT $5",
        matching::RULE_MATCHES
    )))
    .bind(all_sites)
    .bind(&sites)
    .bind(customer)
    .bind(serde_json::to_value(&rules).unwrap_or_default())
    .bind(PREVIEW_SERVERS)
    .fetch_all(&mut *conn)
    .await?;
    Ok(Json(Preview {
        total: lines.first().map_or(0, |l| l.4),
        servers: lines
            .into_iter()
            .map(|l| PreviewServer {
                id: l.0,
                hostname: l.1,
                site_id: l.2,
                site_name: l.3,
            })
            .collect(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn software(pattern: &str) -> Rule {
        Rule {
            software: Some(pattern.into()),
            ..Rule::default()
        }
    }

    #[test]
    fn sensible_rules_are_trimmed() {
        let rules = checked(&[software(" postgresql* ")]).unwrap();
        assert_eq!(rules[0].software.as_deref(), Some("postgresql*"));
    }

    #[test]
    fn rules_that_say_nothing_sensible() {
        for bad in [
            vec![Rule::default()],
            vec![Rule {
                system: Some("macos".into()),
                ..Rule::default()
            }],
            vec![Rule {
                hostname: Some(" ".into()),
                ..Rule::default()
            }],
            vec![Rule {
                service: Some("x".repeat(257)),
                ..Rule::default()
            }],
            vec![software("nginx"), software("nginx")],
            (0..21).map(|n| software(&format!("web-{n}"))).collect(),
        ] {
            assert!(checked(&bad).is_err(), "{bad:?}");
        }
    }
}
