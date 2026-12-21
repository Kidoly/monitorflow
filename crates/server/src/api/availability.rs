//! Availability reports (ADR-0155): the availability of the services,
//! servers, devices and checks a user reads, over a period, as JSON, CSV
//! or PDF.
//!
//! A report reads only the user's sites, and with `customer_id` only that
//! customer's; business services only of customers granted as a whole.

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::{header, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::Json;
use jiff::{civil, tz::TimeZone, SignedDuration};
use monitorflow_common::time::{time_zone, Timestamp};
use serde::Deserialize;
use uuid::Uuid;

use super::auth::CurrentUser;
use super::{ApiError, ApiState};
use crate::availability::data::{load, Reach};
use crate::availability::report::{build, Report};
use crate::availability::sender::file_name;
use crate::availability::uptime::{self, Uptime};
use crate::availability::words::Language;
use crate::availability::{csv, pdf, uptime_at_end, Span};

/// The shortest period a report covers.
pub const SHORTEST: SignedDuration = SignedDuration::from_hours(1);
/// The longest: 13 months and a little.
pub const LONGEST: SignedDuration = SignedDuration::from_hours(400 * 24);
/// The earliest instant a report or uptime may look at: far enough back
/// for any history, and far from the calendar's ends, where date arithmetic
/// would overflow.
pub const EARLIEST: Timestamp = Timestamp::constant(946_684_800, 0);

/// Query string of `GET /api/availability`.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct Params {
    /// Start of the period, RFC 3339; the start of this month (UTC) when
    /// absent.
    pub from: Option<Timestamp>,
    /// End of the period, excluded; now when absent. A period still going
    /// on counts until now.
    pub to: Option<Timestamp>,
    /// Only this customer's sites and services.
    pub customer_id: Option<Uuid>,
    /// Only the servers with this tag now, without business services
    /// (ADR-0240): a global tag, or one of `customer_id`.
    pub tag_id: Option<Uuid>,
}

/// Query string of `GET /api/availability/report`.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct FileParams {
    pub from: Option<Timestamp>,
    pub to: Option<Timestamp>,
    pub customer_id: Option<Uuid>,
    /// Only the servers with this tag now, without business services
    /// (ADR-0240): a global tag, or one of `customer_id`.
    pub tag_id: Option<Uuid>,
    /// `csv` or `pdf`.
    pub format: String,
    /// `en` (the default) or `fr`.
    pub language: Option<String>,
    /// IANA time zone the times are written in, like `Europe/Paris`; UTC
    /// when absent.
    pub time_zone: Option<String>,
}

/// Query string of `GET /api/availability/uptime`.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct UptimeParams {
    /// Only this customer's sites and services.
    pub customer_id: Option<Uuid>,
    /// Only the servers with this tag now, without business services
    /// (ADR-0240): a global tag, or one of `customer_id`.
    pub tag_id: Option<Uuid>,
    /// The instant the windows end at, RFC 3339; now when absent or in
    /// the future.
    pub at: Option<Timestamp>,
    /// IANA time zone days are cut in, like `Europe/Paris`; UTC when
    /// absent.
    pub time_zone: Option<String>,
}

/// The period of `from` and `to` at `now`, or why not.
pub fn period(
    from: Option<Timestamp>,
    to: Option<Timestamp>,
    now: Timestamp,
) -> Result<Span, String> {
    let from = from.unwrap_or_else(|| {
        let first = now.utc_date().first_of_month();
        Timestamp::from_utc(first.to_datetime(civil::Time::midnight())).unwrap_or(now)
    });
    let to = to.unwrap_or(now);
    if from < EARLIEST {
        return Err("The period starts in 2000 or later.".into());
    }
    if to - from < SHORTEST {
        return Err("The period ends at least an hour after it starts.".into());
    }
    if to - from > LONGEST {
        return Err("A report covers at most 13 months.".into());
    }
    if from >= now {
        return Err("The period starts in the past.".into());
    }
    Ok((from, to))
}

/// What `user` may read for `customer` or everything, narrowed to the
/// servers with `tag`, and the customer's and tag's names: 404 for a
/// customer or tag outside their reach, 400 for another customer's tag.
async fn reach(
    conn: &mut sqlx::PgConnection,
    user: &CurrentUser,
    customer: Option<Uuid>,
    tag: Option<Uuid>,
) -> Result<(Reach, Option<String>, Option<String>), ApiError> {
    if !user.can_read() {
        return Err(ApiError::Forbidden);
    }
    let readable = user.readable_sites();
    let whole = user.visible_customers();
    let (reach, name) = match customer {
        None => {
            let sites = match &readable {
                super::access::Scope::All => None,
                super::access::Scope::Only(ids) => Some(ids.clone()),
            };
            let services_of = match &whole {
                super::access::Scope::All => None,
                super::access::Scope::Only(ids) => Some(ids.clone()),
            };
            (
                Reach {
                    sites,
                    services_of,
                    tag,
                },
                None,
            )
        }
        Some(customer) => {
            let row: Option<String> =
                sqlx::query_scalar("SELECT name FROM customers WHERE id = $1")
                    .bind(customer)
                    .fetch_optional(&mut *conn)
                    .await?;
            let sites: Vec<Uuid> =
                sqlx::query_scalar("SELECT id FROM sites WHERE customer_id = $1")
                    .bind(customer)
                    .fetch_all(&mut *conn)
                    .await?;
            let sites: Vec<Uuid> = sites
                .into_iter()
                .filter(|s| readable.contains(*s))
                .collect();
            let name = match row {
                Some(name) if whole.contains(customer) || !sites.is_empty() => name,
                _ => return Err(ApiError::NotFound),
            };
            let services_of = if whole.contains(customer) {
                vec![customer]
            } else {
                vec![]
            };
            (
                Reach {
                    sites: Some(sites),
                    services_of: Some(services_of),
                    tag,
                },
                Some(name),
            )
        }
    };
    let tag_name = match tag {
        None => None,
        Some(tag) => {
            let owner = super::tags::reach(&mut *conn, user, tag, false).await?;
            if owner.is_some() && customer.is_some() && owner != customer {
                return Err(ApiError::Invalid(
                    "A report's tag is a global tag or one of its customer.".into(),
                ));
            }
            sqlx::query_scalar("SELECT name FROM tags WHERE id = $1")
                .bind(tag)
                .fetch_optional(&mut *conn)
                .await?
        }
    };
    Ok((reach, name, tag_name))
}

/// The report `user` may read over `period`, for `customer` or everything,
/// and with `zone` the uptime at its end, for the PDF (ADR-0180).
async fn report(
    state: &ApiState,
    user: &CurrentUser,
    period: Span,
    (customer, tag): (Option<Uuid>, Option<Uuid>),
    zone: Option<TimeZone>,
) -> Result<(Report, Option<Uptime>), ApiError> {
    let mut conn = state.pool.acquire().await?;
    let (reach, name, tag_name) = reach(&mut conn, user, customer, tag).await?;
    let now = Timestamp::now();
    let data = load(&mut conn, &reach, period, now).await?;
    let mut report = build(&data, period, now);
    report.customer_id = customer;
    report.customer_name = name;
    report.tag_id = tag;
    report.tag_name = tag_name;
    let uptime = match zone {
        Some(zone) => Some(uptime_at_end(&mut conn, &reach, period, &zone, now).await?),
        None => None,
    };
    Ok((report, uptime))
}

/// `GET /api/availability`.
pub async fn get(
    State(state): State<ApiState>,
    user: CurrentUser,
    params: Result<Query<Params>, QueryRejection>,
) -> Result<Json<Report>, ApiError> {
    let Query(params) = params.map_err(|r| ApiError::Invalid(r.body_text()))?;
    let period = period(params.from, params.to, Timestamp::now()).map_err(ApiError::Invalid)?;
    Ok(Json(
        report(
            &state,
            &user,
            period,
            (params.customer_id, params.tag_id),
            None,
        )
        .await?
        .0,
    ))
}

/// `GET /api/availability/uptime`: the last 24 hours, 7, 30 and 90 days
/// and 90 daily bars of what `user` reads (ADR-0180).
pub async fn uptime(
    State(state): State<ApiState>,
    user: CurrentUser,
    params: Result<Query<UptimeParams>, QueryRejection>,
) -> Result<Json<Uptime>, ApiError> {
    let Query(params) = params.map_err(|r| ApiError::Invalid(r.body_text()))?;
    let (_, zone) = language_and_zone(None, params.time_zone.as_deref())?;
    let now = Timestamp::now();
    let at = params.at.map_or(now, |at| at.min(now));
    if at < EARLIEST {
        return Err(ApiError::Invalid("`at` is in 2000 or later.".into()));
    }
    let mut conn = state.pool.acquire().await?;
    let (reach, ..) = reach(&mut conn, &user, params.customer_id, params.tag_id).await?;
    let data = load(&mut conn, &reach, uptime::period(at), now).await?;
    Ok(Json(uptime::build(&data, at, &zone, now)))
}

/// `report` as a `csv` or `pdf` file; the PDF is made off the runtime.
pub async fn render(
    report: &Report,
    uptime: Option<Uptime>,
    extension: &str,
    zone: TimeZone,
    language: Language,
) -> Result<Vec<u8>, ApiError> {
    if extension == "csv" {
        return Ok(csv::render(report, &zone, language).into_bytes());
    }
    let report = report.clone();
    tokio::task::spawn_blocking(move || pdf::render(&report, uptime.as_ref(), &zone, language))
        .await
        .map_err(|e| ApiError::Internal(format!("making the PDF: {e}")))
}

/// The language and zone of a file request, or why not.
pub fn language_and_zone(
    language: Option<&str>,
    zone: Option<&str>,
) -> Result<(Language, TimeZone), ApiError> {
    let language = Language::parse(language.unwrap_or("en"))
        .ok_or_else(|| ApiError::Invalid("The language is `en` or `fr`.".into()))?;
    let zone = match zone {
        None => TimeZone::UTC,
        Some(name) => time_zone(name).ok_or_else(|| {
            ApiError::Invalid(format!("{name} is not a time zone, like Europe/Paris."))
        })?,
    };
    Ok((language, zone))
}

/// `GET /api/availability/report`: the report as a file to download.
pub async fn file(
    State(state): State<ApiState>,
    user: CurrentUser,
    params: Result<Query<FileParams>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(params) = params.map_err(|r| ApiError::Invalid(r.body_text()))?;
    let (language, zone) =
        language_and_zone(params.language.as_deref(), params.time_zone.as_deref())?;
    let period = period(params.from, params.to, Timestamp::now()).map_err(ApiError::Invalid)?;
    let (content_type, extension) = match params.format.as_str() {
        "csv" => ("text/csv; charset=utf-8", "csv"),
        "pdf" => ("application/pdf", "pdf"),
        _ => return Err(ApiError::Invalid("The format is `csv` or `pdf`.".into())),
    };
    let wants_uptime = (extension == "pdf").then(|| zone.clone());
    let place = (params.customer_id, params.tag_id);
    let (report, uptime) = report(&state, &user, period, place, wants_uptime).await?;
    let name = file_name(&report, &zone, extension);
    let body = render(&report, uptime, extension, zone, language).await?;
    let mut response = body.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!("attachment; filename=\"{name}\""))
            .map_err(|e| ApiError::Internal(format!("file name: {e}")))?,
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Timestamp {
        text.parse::<Timestamp>().unwrap()
    }

    #[test]
    fn periods() {
        let now = at("2026-11-18T10:00:00Z");
        assert_eq!(
            period(None, None, now),
            Ok((at("2026-11-01T00:00:00Z"), now))
        );
        let october = (
            Some(at("2026-10-01T00:00:00Z")),
            Some(at("2026-11-01T00:00:00Z")),
        );
        assert!(period(october.0, october.1, now).is_ok());
        assert!(period(Some(now), Some(now + SignedDuration::from_mins(30)), now).is_err());
        assert!(period(
            Some(now - SignedDuration::from_hours(500 * 24)),
            Some(now),
            now
        )
        .is_err());
        assert!(period(
            Some(now + SignedDuration::from_hours(1)),
            Some(now + SignedDuration::from_hours(3)),
            now
        )
        .is_err());
        // The far past that a signed year in RFC 3339 can name; earlier
        // ones are not read at all.
        let ancient = Timestamp::MIN;
        assert!("-262143-01-01T00:00:00Z".parse::<Timestamp>().is_err());
        assert!(period(
            Some(ancient),
            Some(ancient + SignedDuration::from_hours(24)),
            now
        )
        .is_err());
        assert!(period(Some(EARLIEST - SignedDuration::from_secs(1)), None, now).is_err());
        assert!(period(
            Some(EARLIEST),
            Some(EARLIEST + SignedDuration::from_hours(31 * 24)),
            now
        )
        .is_ok());
        assert_eq!(
            EARLIEST,
            "2000-01-01T00:00:00Z".parse::<Timestamp>().unwrap()
        );
    }

    #[test]
    fn languages_and_zones() {
        assert!(language_and_zone(None, None).is_ok());
        assert!(language_and_zone(Some("de"), None).is_err());
        assert!(language_and_zone(Some("fr"), Some("Paris")).is_err());
        let (language, zone) = language_and_zone(Some("fr"), Some("Europe/Paris")).unwrap();
        assert_eq!(
            (language, zone),
            (
                Language::Fr,
                monitorflow_common::time::time_zone("Europe/Paris").unwrap()
            )
        );
    }
}
