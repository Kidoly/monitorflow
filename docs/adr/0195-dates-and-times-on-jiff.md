# ADR-0195: Dates and times on jiff

Date: 2026-12-02
Status: accepted; implemented. Amends ADR-0081 (the time zone database).

## Context

RustSec lists `chrono` (RUSTSEC-2026-0543, every version) and `chrono-tz` (RUSTSEC-2026-0555) as unmaintained. The workspace used them everywhere: `DateTime<Utc>` about 800 times, `chrono-tz` for on-call hand-offs, maintenance windows, availability reports and their schedules, and imports. What clients see must not change: the JSON of the API and webhooks, CSV and PDF files, messages, logs and the OpenAPI document.

## Decision

**jiff 1.0.** Maintained, with time zones and the IANA database built in (no second crate), RFC 3339 parsing, and an official sqlx integration, `jiff-sqlx` 1.0, made for our sqlx 0.9. Not `time`: it has no zone database, and its default serde format is not RFC 3339 (`rcgen` keeps it in the tree for certificates).

**One adapter: `monitorflow_common::time`** (`crates/common/src/time.rs`). It is the only place that says how dates and times reach PostgreSQL, JSON and the OpenAPI document, so the next library change starts there:

- `Timestamp`, a newtype over `jiff::Timestamp`, replaces `DateTime<Utc>`; `Date` and `Time` carry `date` and `time` columns. They give jiff's methods through `Deref`; arithmetic uses jiff's `SignedDuration` (chrono's `TimeDelta`), local dates and times jiff's `civil` types.
- **Storage** is unchanged: `timestamptz`, `date`, `time`, to the microsecond. The `sqlx` feature of the crate implements sqlx's traits on the three types by delegating to `jiff-sqlx`'s, binary and text formats, arrays included. No query converts anything.
- **Text** is chrono's, byte for byte. JSON (serde) and `Debug`: RFC 3339 in UTC with `Z` and a fraction of 0, 3, 6 or 9 digits, the fewest that keep the value. `Display`: `2026-11-02 09:00:00 UTC`. Named methods give the other forms chrono wrote (whole seconds, milliseconds, `+00:00`, and the zone's own offset for CSV files). Reading accepts what chrono read, `2026-11-02 09:00:00 UTC` and a space before the offset included.
- **OpenAPI**: utoipa 6 knows jiff 0.2 only, but its `jiff_0_2` feature works by name in the derive macros, without jiff 0.2 itself, as its `chrono` feature did: a type named `Timestamp` is a `date-time` string, one named `Date` a `date`. The committed document does not change, and its test guards that.
- **Time zones**: `time::time_zone` reads every name, spelt exactly as the database spells it, as `chrono-tz` did (jiff ignores case). Only the database compiled into the binary is used, never the host's: jiff's features that read `/usr/share/zoneinfo` are off. The server image (`debian:trixie-slim`) ships `tzdata` without the legacy names Debian moved to `tzdata-legacy` (`US/Pacific`, `Zulu`: 113 of the 597 names `chrono-tz` accepted), and ADR-0081 wanted answers that do not depend on the host. The bundled database (2026f) has all 597 names, `UTC` included.

**Same answers.** On-call hand-offs and maintenance windows read a local time that happens twice as the first, and one clocks skip with the offset before the change: jiff's `compatible`, the RFC 5545 rule of ADR-0081. Report schedules keep their own rule for a skipped time (an hour later, the earliest). A month starts on its first day in the schedule's zone, a week on Monday, as before.

**Range.** jiff counts years -9999 to 9999, chrono about 262 000 either way. A date beyond is refused when it is read, with a 400 like before but the parser's message instead of the period's; computations near the ends saturate instead of panicking.

## Consequences

`chrono` and `chrono-tz` leave every manifest and `Cargo.lock`, and the advisory ignores for them can go. A new date or time field uses `Timestamp`, `Date` or `Time`; a zone name goes through `time::time_zone`. Updating the zone database is updating `jiff-tzdb` in `Cargo.lock`.
