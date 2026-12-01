//! Server-side sessions. The cookie carries a random 256-bit token; the
//! `sessions` table stores only its SHA-256, with an absolute expiry and an
//! idle timeout checked on every request.

use std::fmt;
use std::time::Duration;

use axum::http::header::COOKIE;
use axum::http::{HeaderMap, HeaderValue};
use sqlx::{PgExecutor, PgPool};
use uuid::Uuid;

use super::{one_time, ApiSettings};

/// Cookie name with `Secure`. The `__Host-` prefix makes browsers refuse it
/// unless it is `Secure`, has `Path=/` and no `Domain`.
const COOKIE_SECURE: &str = "__Host-mf_session";
/// Cookie name without `Secure`, for development over plain HTTP.
const COOKIE_PLAIN: &str = "mf_session";

/// A session token as sent in the cookie. `Debug` never shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionToken(String);

impl fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SessionToken({})", monitorflow_common::redact::REDACTED)
    }
}

impl SessionToken {
    fn generate() -> Self {
        Self(one_time::random_hex())
    }

    #[cfg(test)]
    pub(crate) fn for_tests() -> Self {
        Self::generate()
    }

    /// Accepts only the exact format [`SessionToken::generate`] produces.
    fn parse(value: &str) -> Option<Self> {
        one_time::is_random_hex(value).then(|| Self(value.to_owned()))
    }

    fn hash(&self) -> Vec<u8> {
        one_time::hash_of(&self.0)
    }
}

/// A cookie of the API: `secure` is its `__Host-` name, `plain` its name
/// without `Secure`, for development over plain HTTP.
#[derive(Debug, Clone, Copy)]
pub(super) struct Cookie {
    pub secure: &'static str,
    pub plain: &'static str,
    /// `SameSite`.
    pub same_site: &'static str,
}

/// The session cookie.
const SESSION: Cookie = Cookie {
    secure: COOKIE_SECURE,
    plain: COOKIE_PLAIN,
    same_site: "Strict",
};

impl Cookie {
    fn name(self, settings: &ApiSettings) -> &'static str {
        if settings.cookie_secure {
            self.secure
        } else {
            self.plain
        }
    }

    /// `Set-Cookie` that stores `value` for `max_age` seconds, `HttpOnly`,
    /// and `Secure` unless the settings turn it off.
    pub(super) fn set(self, settings: &ApiSettings, value: &str, max_age: u64) -> HeaderValue {
        let secure = if settings.cookie_secure {
            "; Secure"
        } else {
            ""
        };
        let cookie = format!(
            "{}={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite={}{secure}",
            self.name(settings),
            self.same_site
        );
        HeaderValue::from_str(&cookie).expect("cookie is ASCII")
    }

    /// The cookie's value in the request's headers.
    pub(super) fn read<'h>(
        self,
        headers: &'h HeaderMap,
        settings: &ApiSettings,
    ) -> Option<&'h str> {
        let name = self.name(settings);
        headers
            .get_all(COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v)
    }
}

/// `Set-Cookie` value that stores `token` for the session lifetime.
pub fn set_cookie(settings: &ApiSettings, token: &SessionToken) -> HeaderValue {
    SESSION.set(
        settings,
        &token.0,
        settings.live.session_lifetime().as_secs(),
    )
}

/// `Set-Cookie` value that removes the session cookie.
pub fn clear_cookie(settings: &ApiSettings) -> HeaderValue {
    SESSION.set(settings, "", 0)
}

/// The session token in the request's cookies, if well formed.
pub fn from_headers(headers: &HeaderMap, settings: &ApiSettings) -> Option<SessionToken> {
    SESSION
        .read(headers, settings)
        .and_then(SessionToken::parse)
}

/// How long a session opened on a phone lasts at most (ADR-0186), unless
/// the server's own lifetime is longer.
pub const PHONE_LIFETIME: Duration = Duration::from_secs(90 * 86_400);
/// How long a phone's session survives without being used, unless the
/// server's own idle timeout is longer.
pub const PHONE_IDLE: Duration = Duration::from_secs(30 * 86_400);

/// The lifetime of a phone's session under `settings`.
pub fn phone_lifetime(settings: &ApiSettings) -> Duration {
    PHONE_LIFETIME.max(settings.live.session_lifetime())
}

/// The idle timeout of a phone's session under `settings`.
pub fn phone_idle(settings: &ApiSettings) -> Duration {
    PHONE_IDLE.max(settings.live.session_idle_timeout())
}

/// `Set-Cookie` value that keeps `token` for a phone's session.
pub fn set_phone_cookie(settings: &ApiSettings, token: &SessionToken) -> HeaderValue {
    SESSION.set(settings, &token.0, phone_lifetime(settings).as_secs())
}

/// Makes the session of `token` the session of `phone`: it lasts as long
/// as a phone's from now and ends when the phone is removed. Returns
/// whether the session exists.
pub async fn attach_phone(
    db: impl PgExecutor<'_>,
    token: &SessionToken,
    phone: Uuid,
    settings: &ApiSettings,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE sessions SET phone_id = $2, expires_at = now() + make_interval(secs => $3)
         WHERE token_hash = $1",
    )
    .bind(token.hash())
    .bind(phone)
    .bind(phone_lifetime(settings).as_secs_f64())
    .execute(db)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// The phone the session of `token` belongs to, if any.
pub async fn phone_of(
    db: impl PgExecutor<'_>,
    token: &SessionToken,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<Uuid>>("SELECT phone_id FROM sessions WHERE token_hash = $1")
        .bind(token.hash())
        .fetch_optional(db)
        .await
        .map(Option::flatten)
}

/// Starts a session for `user_id` and returns its token.
pub async fn create(
    db: impl PgExecutor<'_>,
    user_id: Uuid,
    settings: &ApiSettings,
) -> Result<SessionToken, sqlx::Error> {
    let token = SessionToken::generate();
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at)
         VALUES ($1, $2, now() + make_interval(secs => $3))",
    )
    .bind(token.hash())
    .bind(user_id)
    .bind(settings.live.session_lifetime().as_secs_f64())
    .execute(db)
    .await?;
    Ok(token)
}

/// The user of a live session, refreshing its idle timer. Expired or idle
/// sessions, and sessions of disabled users, resolve to `None`.
///
/// The timer is written at most once per [`touch_every`]: a page sends
/// several requests at once, and each writing the same row made them wait
/// on its lock, holding pool connections (docs/load-test.md).
pub async fn resolve(
    pool: &PgPool,
    token: &SessionToken,
    settings: &ApiSettings,
) -> Result<Option<Uuid>, sqlx::Error> {
    let idle = settings.live.session_idle_timeout();
    // A phone's session has its own idle timeout (ADR-0186), and using it
    // tells when the phone was last used.
    sqlx::query_scalar(
        "WITH live AS (
             SELECT s.token_hash, s.user_id, s.last_seen_at, s.phone_id
             FROM sessions s JOIN users u ON u.id = s.user_id
             WHERE s.token_hash = $1 AND u.disabled_at IS NULL
               AND s.expires_at > now()
               AND s.last_seen_at > now() - make_interval(
                   secs => CASE WHEN s.phone_id IS NULL THEN $2 ELSE $4 END)),
         touched AS (
             UPDATE sessions s SET last_seen_at = now()
             FROM live
             WHERE s.token_hash = live.token_hash
               AND live.last_seen_at <= now() - make_interval(secs => $3)),
         phone AS (
             UPDATE phones p SET last_seen_at = now()
             FROM live
             WHERE p.id = live.phone_id
               AND live.last_seen_at <= now() - make_interval(secs => $3))
         SELECT user_id FROM live",
    )
    .bind(token.hash())
    .bind(idle.as_secs_f64())
    .bind(touch_every(idle).as_secs_f64())
    .bind(phone_idle(settings).as_secs_f64())
    .fetch_optional(pool)
    .await
}

/// How stale `last_seen_at` may get before a request writes it: a minute,
/// or a tenth of a shorter idle timeout, so a session never expires early
/// by more than that.
pub fn touch_every(idle_timeout: Duration) -> Duration {
    (idle_timeout / 10).min(Duration::from_secs(60))
}

/// Ends the session of `token`. Returns whether it existed.
pub async fn revoke(db: impl PgExecutor<'_>, token: &SessionToken) -> Result<bool, sqlx::Error> {
    let done = sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
        .bind(token.hash())
        .execute(db)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// Ends every session of `user_id` but `keep`, for a password change made
/// from `keep`. Returns how many ended.
pub async fn revoke_others(
    db: impl PgExecutor<'_>,
    user_id: Uuid,
    keep: &SessionToken,
) -> Result<u64, sqlx::Error> {
    let done = sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND token_hash <> $2")
        .bind(user_id)
        .bind(keep.hash())
        .execute(db)
        .await?;
    Ok(done.rows_affected())
}

/// Deletes sessions that can no longer be used.
pub async fn prune(db: impl PgExecutor<'_>, settings: &ApiSettings) -> Result<u64, sqlx::Error> {
    let done = sqlx::query(
        "DELETE FROM sessions
         WHERE expires_at <= now()
            OR last_seen_at <= now() - make_interval(
                secs => CASE WHEN phone_id IS NULL THEN $1 ELSE $2 END)",
    )
    .bind(settings.live.session_idle_timeout().as_secs_f64())
    .bind(phone_idle(settings).as_secs_f64())
    .execute(db)
    .await?;
    Ok(done.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_timers_are_written_once_a_minute_at_most() {
        let minutes = |m: u64| Duration::from_secs(m * 60);
        assert_eq!(touch_every(minutes(30)), minutes(1));
        assert_eq!(touch_every(minutes(5)), Duration::from_secs(30));
        assert_eq!(
            touch_every(Duration::from_secs(1)),
            Duration::from_millis(100)
        );
    }

    #[test]
    fn tokens_are_random_hex_and_hash_to_sha256() {
        let a = SessionToken::generate();
        let b = SessionToken::generate();
        assert_ne!(a, b);
        assert_eq!(SessionToken::parse(&a.0), Some(a.clone()));
        assert_eq!(a.hash().len(), 32);
        assert!(!format!("{a:?}").contains(&a.0));
    }

    #[test]
    fn malformed_tokens_are_rejected() {
        let upper = "A".repeat(64);
        for bad in [
            "",
            "abc",
            &"a".repeat(63),
            &"a".repeat(65),
            &upper,
            &"g".repeat(64),
        ] {
            assert_eq!(SessionToken::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn cookie_attributes() {
        let token = SessionToken::generate();
        let settings = ApiSettings::default();
        let set = set_cookie(&settings, &token);
        let set = set.to_str().unwrap();
        assert!(
            set.starts_with(&format!("__Host-mf_session={}; Path=/;", token.0)),
            "{set}"
        );
        for attr in ["HttpOnly", "SameSite=Strict", "Secure", "Max-Age=43200"] {
            assert!(set.contains(attr), "{set}");
        }
        assert!(clear_cookie(&settings)
            .to_str()
            .unwrap()
            .contains("Max-Age=0"));

        let plain = ApiSettings {
            cookie_secure: false,
            ..ApiSettings::default()
        };
        let set = set_cookie(&plain, &token);
        assert!(set.to_str().unwrap().starts_with("mf_session="));
        assert!(!set.to_str().unwrap().contains("Secure"));
    }

    #[test]
    fn token_is_read_from_the_matching_cookie_only() {
        let token = SessionToken::generate();
        let settings = ApiSettings::default();
        let mut headers = HeaderMap::new();
        headers.append(COOKIE, HeaderValue::from_static("theme=dark"));
        headers.append(
            COOKIE,
            HeaderValue::from_str(&format!("mf_session=x; __Host-mf_session={}", token.0)).unwrap(),
        );
        assert_eq!(from_headers(&headers, &settings), Some(token));
        // The plain name is not accepted when cookies are Secure.
        let mut headers = HeaderMap::new();
        headers.append(COOKIE, HeaderValue::from_static("mf_session=x"));
        assert_eq!(from_headers(&headers, &settings), None);
    }
}
