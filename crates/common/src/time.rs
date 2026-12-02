//! Dates, times and time zones of the whole workspace, on jiff (ADR-0195).
//!
//! [`Timestamp`] is an instant: what `timestamptz` columns hold, the API
//! sends and the code compares. [`Date`] and [`Time`] are the values of
//! `date` and `time` columns. These three types are the only place that
//! says how dates and times go to PostgreSQL (through jiff-sqlx, feature
//! `sqlx`), to and from JSON (serde) and into the OpenAPI document; and
//! [`time_zone`] is the only way a zone name is read. Arithmetic and time
//! zones are jiff's own: `SignedDuration`, `civil`, `tz::TimeZone`.
//!
//! The text is the one chrono wrote before, so the API, exports, messages
//! and logs read the same:
//! - JSON and `Debug` of a [`Timestamp`]: RFC 3339 in UTC with `Z`, and a
//!   fraction of 0, 3, 6 or 9 digits, the fewest that keep the value
//!   (`2026-11-02T09:00:00Z`, `2026-11-02T09:00:00.120Z`);
//! - `Display`: `2026-11-02 09:00:00 UTC`;
//! - a [`Date`]: `2026-11-02`.
//!
//! The OpenAPI document needs no code here: utoipa's `jiff_0_2` feature
//! makes its derive macros describe any type named `Timestamp` as a
//! `date-time` string and any named `Date` as a `date` one, by name only,
//! as its `chrono` feature did for `DateTime` and `NaiveDate`.

use std::fmt;
use std::ops::{Add, AddAssign, Deref, Sub, SubAssign};
use std::str::FromStr;
use std::time::SystemTime;

use jiff::{
    civil,
    fmt::temporal::DateTimePrinter,
    fmt::StdFmtWrite,
    tz::{Offset, TimeZone},
    SignedDuration,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[cfg(test)]
mod tests;

/// An instant, in UTC.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(jiff::Timestamp);

impl Timestamp {
    pub const UNIX_EPOCH: Self = Self(jiff::Timestamp::UNIX_EPOCH);
    pub const MIN: Self = Self(jiff::Timestamp::MIN);
    pub const MAX: Self = Self(jiff::Timestamp::MAX);

    pub fn now() -> Self {
        Self(jiff::Timestamp::now())
    }

    /// For constants: fails to compile when out of range.
    pub const fn constant(second: i64, nanosecond: i32) -> Self {
        Self(jiff::Timestamp::constant(second, nanosecond))
    }

    /// `second` and `nanosecond` since the Unix epoch, both of the same sign.
    pub fn new(second: i64, nanosecond: i32) -> Result<Self, jiff::Error> {
        jiff::Timestamp::new(second, nanosecond).map(Self)
    }

    pub fn from_second(second: i64) -> Result<Self, jiff::Error> {
        jiff::Timestamp::from_second(second).map(Self)
    }

    pub fn from_millisecond(millisecond: i64) -> Result<Self, jiff::Error> {
        jiff::Timestamp::from_millisecond(millisecond).map(Self)
    }

    pub fn from_microsecond(microsecond: i64) -> Result<Self, jiff::Error> {
        jiff::Timestamp::from_microsecond(microsecond).map(Self)
    }

    /// The instant of `datetime` on UTC clocks.
    pub fn from_utc(datetime: civil::DateTime) -> Result<Self, jiff::Error> {
        Offset::UTC.to_timestamp(datetime).map(Self)
    }

    pub const fn to_jiff(self) -> jiff::Timestamp {
        self.0
    }

    pub fn checked_add(self, duration: SignedDuration) -> Result<Self, jiff::Error> {
        self.0.checked_add(duration).map(Self)
    }

    pub fn checked_sub(self, duration: SignedDuration) -> Result<Self, jiff::Error> {
        self.0.checked_sub(duration).map(Self)
    }

    /// `self + duration`, or the latest or earliest instant there is.
    pub fn saturating_add(self, duration: SignedDuration) -> Self {
        self.checked_add(duration)
            .unwrap_or(if duration.is_negative() {
                Self::MIN
            } else {
                Self::MAX
            })
    }

    /// `self - duration`, or the earliest or latest instant there is.
    pub fn saturating_sub(self, duration: SignedDuration) -> Self {
        self.checked_sub(duration)
            .unwrap_or(if duration.is_negative() {
                Self::MAX
            } else {
                Self::MIN
            })
    }

    /// The date and time on UTC clocks.
    pub fn utc(self) -> civil::DateTime {
        Offset::UTC.to_datetime(self.0)
    }

    /// The date on UTC clocks.
    pub fn utc_date(self) -> civil::Date {
        self.utc().date()
    }

    /// This instant in `zone`.
    pub fn in_zone(self, zone: &TimeZone) -> jiff::ZonedDateTime {
        self.0.to_zoned_datetime(zone.clone())
    }

    /// The latest multiple of `step` since the Unix epoch at or before this
    /// instant; this instant when `step` is not positive.
    pub fn floor(self, step: SignedDuration) -> Self {
        let step = step.as_nanos();
        if step <= 0 {
            return self;
        }
        let nanos = self.0.as_nanosecond();
        let floor = nanos - nanos.rem_euclid(step);
        jiff::Timestamp::from_nanosecond(floor).map_or(self, Self)
    }

    /// `2026-11-02T09:00:00.120Z`: as JSON has it, the fraction with 0, 3,
    /// 6 or 9 digits.
    pub fn rfc3339(self) -> String {
        self.text(None, true)
    }

    /// `2026-11-02T09:00:00Z`, any fraction dropped.
    pub fn rfc3339_seconds(self) -> String {
        self.text(Some(0), true)
    }

    /// `2026-11-02T10:00:00+01:00`: [`Self::rfc3339_seconds`] at the offset
    /// `zone` has at this instant, `Z` when it is zero.
    pub fn rfc3339_seconds_in(self, zone: &TimeZone) -> String {
        let offset = zone.to_offset(self.0);
        if offset == Offset::UTC {
            return self.rfc3339_seconds();
        }
        DateTimePrinter::new()
            .precision(Some(0))
            .timestamp_with_offset_to_string(&self.0, offset)
    }

    /// `2026-11-02T09:00:00.120Z`, always 3 digits, the rest dropped.
    pub fn rfc3339_millis(self) -> String {
        self.text(Some(3), true)
    }

    /// `2026-11-02T09:00:00.120+00:00`: [`Self::rfc3339`] with a numeric
    /// offset instead of `Z`.
    pub fn rfc3339_offset(self) -> String {
        self.text(None, false)
    }

    fn text(self, digits: Option<u8>, zulu: bool) -> String {
        let printer = DateTimePrinter::new().precision(Some(digits.unwrap_or(self.digits())));
        if zulu {
            printer.timestamp_to_string(&self.0)
        } else {
            printer.timestamp_with_offset_to_string(&self.0, Offset::UTC)
        }
    }

    /// The fewest digits among 0, 3, 6 and 9 that keep the fraction.
    fn digits(self) -> u8 {
        fraction_digits(self.0.subsec_nanosecond())
    }
}

/// The fewest digits among 0, 3, 6 and 9 that keep `nanosecond`, as chrono
/// chose them.
fn fraction_digits(nanosecond: i32) -> u8 {
    if nanosecond == 0 {
        0
    } else if nanosecond % 1_000_000 == 0 {
        3
    } else if nanosecond % 1_000 == 0 {
        6
    } else {
        9
    }
}

impl Deref for Timestamp {
    type Target = jiff::Timestamp;

    fn deref(&self) -> &jiff::Timestamp {
        &self.0
    }
}

impl From<jiff::Timestamp> for Timestamp {
    fn from(timestamp: jiff::Timestamp) -> Self {
        Self(timestamp)
    }
}

impl From<Timestamp> for jiff::Timestamp {
    fn from(timestamp: Timestamp) -> Self {
        timestamp.0
    }
}

impl From<jiff::ZonedDateTime> for Timestamp {
    fn from(zoned: jiff::ZonedDateTime) -> Self {
        Self(zoned.timestamp())
    }
}

impl From<&jiff::ZonedDateTime> for Timestamp {
    fn from(zoned: &jiff::ZonedDateTime) -> Self {
        Self(zoned.timestamp())
    }
}

/// The earliest or latest instant there is for a time beyond them.
impl From<SystemTime> for Timestamp {
    fn from(time: SystemTime) -> Self {
        jiff::Timestamp::try_from(time).map_or(
            if time < SystemTime::UNIX_EPOCH {
                Self::MIN
            } else {
                Self::MAX
            },
            Self,
        )
    }
}

impl From<Timestamp> for SystemTime {
    fn from(timestamp: Timestamp) -> Self {
        let since = timestamp.0.as_duration();
        if since.is_negative() {
            SystemTime::UNIX_EPOCH - since.unsigned_abs()
        } else {
            SystemTime::UNIX_EPOCH + since.unsigned_abs()
        }
    }
}

impl Add<SignedDuration> for Timestamp {
    type Output = Self;

    fn add(self, duration: SignedDuration) -> Self {
        Self(self.0 + duration)
    }
}

impl AddAssign<SignedDuration> for Timestamp {
    fn add_assign(&mut self, duration: SignedDuration) {
        self.0 += duration;
    }
}

impl Sub<SignedDuration> for Timestamp {
    type Output = Self;

    fn sub(self, duration: SignedDuration) -> Self {
        Self(self.0 - duration)
    }
}

impl SubAssign<SignedDuration> for Timestamp {
    fn sub_assign(&mut self, duration: SignedDuration) {
        self.0 -= duration;
    }
}

impl Add<std::time::Duration> for Timestamp {
    type Output = Self;

    fn add(self, duration: std::time::Duration) -> Self {
        Self(self.0 + duration)
    }
}

impl Sub<std::time::Duration> for Timestamp {
    type Output = Self;

    fn sub(self, duration: std::time::Duration) -> Self {
        Self(self.0 - duration)
    }
}

/// How long from `other` to `self`, negative when `other` is later.
impl Sub for Timestamp {
    type Output = SignedDuration;

    fn sub(self, other: Self) -> SignedDuration {
        self.0.duration_since(other.0)
    }
}

/// `2026-11-02 09:00:00 UTC`, as chrono displayed it.
impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        DateTimePrinter::new()
            .separator(b' ')
            .precision(Some(self.digits()))
            .print_datetime(&self.utc(), StdFmtWrite(&mut *f))
            .map_err(|_| fmt::Error)?;
        f.write_str(" UTC")
    }
}

/// `2026-11-02T09:00:00Z`, as chrono wrote it in logs and test failures.
impl fmt::Debug for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.rfc3339())
    }
}

/// RFC 3339 with any offset, which becomes UTC. As chrono did, a space
/// may come before the offset and `UTC` may stand for it
/// (`2026-11-02 09:00:00 UTC`).
impl FromStr for Timestamp {
    type Err = jiff::Error;

    fn from_str(text: &str) -> Result<Self, jiff::Error> {
        match text.parse() {
            Ok(timestamp) => Ok(Self(timestamp)),
            Err(error) => relaxed(text).map(Self).ok_or(error),
        }
    }
}

/// `text` with chrono's spellings of the offset that jiff does not read:
/// `UTC`, or a space before it.
fn relaxed(text: &str) -> Option<jiff::Timestamp> {
    let utc = text.len().checked_sub(3).filter(|at| {
        text.get(*at..)
            .is_some_and(|end| end.eq_ignore_ascii_case("utc"))
    });
    let (time, offset) = match utc {
        Some(at) => (&text[..at], "Z"),
        None => text.rsplit_once(' ')?,
    };
    let time = time.trim_end();
    if !time.ends_with(|c: char| c.is_ascii_digit()) || !offset.starts_with(['+', '-', 'Z', 'z']) {
        return None;
    }
    format!("{time}{offset}").parse().ok()
}

impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.rfc3339())
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl serde::de::Visitor<'_> for Visitor {
            type Value = Timestamp;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an RFC 3339 date and time")
            }

            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Timestamp, E> {
                text.parse().map_err(E::custom)
            }
        }

        deserializer.deserialize_str(Visitor)
    }
}

/// A calendar date: a `date` column, `2026-11-02` in JSON.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Date(civil::Date);

impl Date {
    pub const fn to_jiff(self) -> civil::Date {
        self.0
    }
}

impl Deref for Date {
    type Target = civil::Date;

    fn deref(&self) -> &civil::Date {
        &self.0
    }
}

impl From<civil::Date> for Date {
    fn from(date: civil::Date) -> Self {
        Self(date)
    }
}

impl From<Date> for civil::Date {
    fn from(date: Date) -> Self {
        date.0
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl fmt::Debug for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl FromStr for Date {
    type Err = jiff::Error;

    fn from_str(text: &str) -> Result<Self, jiff::Error> {
        text.parse().map(Self)
    }
}

/// A time of day: a `time` column.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time(civil::Time);

impl Time {
    pub const fn to_jiff(self) -> civil::Time {
        self.0
    }
}

impl Deref for Time {
    type Target = civil::Time;

    fn deref(&self) -> &civil::Time {
        &self.0
    }
}

impl From<civil::Time> for Time {
    fn from(time: civil::Time) -> Self {
        Self(time)
    }
}

impl From<Time> for civil::Time {
    fn from(time: Time) -> Self {
        time.0
    }
}

impl fmt::Debug for Time {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

/// The IANA time zone named `name`, spelt exactly as the database
/// compiled into the binary spells it (`Europe/Paris`, `US/Pacific`,
/// `UTC`), as chrono-tz read names. The host's database is never used
/// (ADR-0195).
pub fn time_zone(name: &str) -> Option<TimeZone> {
    let zone = jiff::tz::TimeZoneDatabase::bundled().get(name).ok()?;
    (zone.iana_name() == Some(name)).then_some(zone)
}

/// The name of `zone`, as [`time_zone`] reads it back.
pub fn zone_name(zone: &TimeZone) -> &str {
    zone.iana_name().unwrap_or("UTC")
}

#[cfg(feature = "sqlx")]
mod sql {
    //! PostgreSQL's `timestamptz`, `date` and `time`, through jiff-sqlx.

    use jiff_sqlx::ToSqlx;
    use sqlx::encode::IsNull;
    use sqlx::error::BoxDynError;
    use sqlx::postgres::{PgArgumentBuffer, PgHasArrayType, PgTypeInfo, PgValueRef, Postgres};
    use sqlx::{Decode, Encode, Type};

    use super::{Date, Time, Timestamp};

    macro_rules! through {
        ($ours:ident, $theirs:ty) => {
            impl Type<Postgres> for $ours {
                fn type_info() -> PgTypeInfo {
                    <$theirs as Type<Postgres>>::type_info()
                }

                fn compatible(ty: &PgTypeInfo) -> bool {
                    <$theirs as Type<Postgres>>::compatible(ty)
                }
            }

            impl PgHasArrayType for $ours {
                fn array_type_info() -> PgTypeInfo {
                    <$theirs as PgHasArrayType>::array_type_info()
                }
            }

            impl Encode<'_, Postgres> for $ours {
                fn encode_by_ref(&self, buf: &mut PgArgumentBuffer) -> Result<IsNull, BoxDynError> {
                    Encode::<Postgres>::encode_by_ref(&self.0.to_sqlx(), buf)
                }
            }

            impl<'r> Decode<'r, Postgres> for $ours {
                fn decode(value: PgValueRef<'r>) -> Result<Self, BoxDynError> {
                    <$theirs as Decode<Postgres>>::decode(value).map(|v| Self(v.to_jiff()))
                }
            }
        };
    }

    through!(Timestamp, jiff_sqlx::Timestamp);
    through!(Date, jiff_sqlx::Date);
    through!(Time, jiff_sqlx::Time);
}
