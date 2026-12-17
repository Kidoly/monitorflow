//! When a campaign's windows next open (ADR-0199), for the web interface
//! and API clients to show. A recurring window is the rule of a
//! maintenance window (ADR-0151), as ADR-0167 chose, so its next openings
//! come from [`Schedule`]; the runner keeps deciding in PostgreSQL
//! (`campaign_window_end`, ADR-0033).

use jiff::{civil, tz::TimeZone};
use monitorflow_common::time::Timestamp;
use serde::Serialize;

use super::model::{LocalTime, Window};
use crate::notify::maintenance::{Repeat, Schedule, EVERY_MONTH};

/// The window open now or the next to open, from its start, included, to
/// its end, excluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[schema(as = CampaignNextWindow)]
pub struct NextWindow {
    pub starts_at: Timestamp,
    pub ends_at: Timestamp,
}

/// Windows of each rule looked at: enough to join those that touch.
const PER_RULE: usize = 4;

/// The window of `windows` open at `now`, or the next to open; windows
/// that overlap or touch are one, as the runner counts their union. `None`
/// without windows, or when none comes within the four years
/// [`Schedule::next`] looks at. An unknown time zone is an error, with why.
pub fn next_window(windows: &[Window], now: Timestamp) -> Result<Option<NextWindow>, String> {
    let mut all: Vec<(Timestamp, Timestamp)> = Vec::new();
    for window in windows {
        match window {
            Window::Once { starts_at, ends_at } => {
                if *ends_at > now {
                    all.push((*starts_at, *ends_at));
                }
            }
            recurring => all.extend(schedule(recurring)?.next(now, PER_RULE)),
        }
    }
    all.sort_unstable();
    let mut windows = all.into_iter();
    let Some((starts_at, mut ends_at)) = windows.next() else {
        return Ok(None);
    };
    for (start, end) in windows {
        if start > ends_at {
            break;
        }
        ends_at = ends_at.max(end);
    }
    Ok(Some(NextWindow { starts_at, ends_at }))
}

/// The maintenance window rule of a weekly or monthly campaign window.
fn schedule(window: &Window) -> Result<Schedule, String> {
    let (repeat, weekdays, month_day, month_week, months, start, end, timezone) = match window {
        Window::Weekly {
            weekdays,
            start,
            end,
            timezone,
        } => (
            Repeat::Weekly,
            weekday_bits(weekdays),
            None,
            None,
            EVERY_MONTH,
            *start,
            *end,
            timezone,
        ),
        Window::Monthly {
            month_day,
            month_week,
            weekday,
            months,
            start,
            end,
            timezone,
        } => (
            Repeat::Monthly,
            weekday_bits(weekday.as_slice()),
            *month_day,
            *month_week,
            month_bits(months),
            *start,
            *end,
            timezone,
        ),
        Window::Once { .. } => unreachable!("a one-off window is its own range"),
    };
    let time_zone = TimeZone::get(timezone)
        .map_err(|_| format!("unknown time zone `{}`", timezone.escape_debug()))?;
    Ok(Schedule {
        repeat,
        every: 1,
        weekdays,
        month_day,
        month_week,
        months,
        start_time: local_time(start)?,
        duration_minutes: length(start, end),
        time_zone,
        starts_on: civil::date(2000, 1, 1),
        ends_on: None,
    })
}

/// A bit per ISO weekday, Monday first, as [`Schedule::weekdays`].
fn weekday_bits(days: &[u8]) -> u8 {
    days.iter()
        .filter(|d| (1..=7).contains(*d))
        .fold(0, |bits, d| bits | 1 << (d - 1))
}

/// A bit per month, January first; none is every month.
fn month_bits(months: &[u8]) -> u16 {
    let bits = months
        .iter()
        .filter(|m| (1..=12).contains(*m))
        .fold(0, |bits, m| bits | 1 << (m - 1));
    if bits == 0 {
        EVERY_MONTH
    } else {
        bits
    }
}

/// Minutes from `start` to `end`; an end before the start closes the next
/// day, and midnight as an end is the end of the day.
fn length(start: LocalTime, end: LocalTime) -> u32 {
    let end = if end.0 == 0 {
        LocalTime::END_OF_DAY.0
    } else {
        end.0
    };
    let minutes = if end > start.0 {
        end - start.0
    } else {
        end + LocalTime::END_OF_DAY.0 - start.0
    };
    u32::from(minutes)
}

fn local_time(time: LocalTime) -> Result<civil::Time, String> {
    let hour = i8::try_from(time.0 / 60).map_err(|_| format!("invalid time {time}"))?;
    let minute = i8::try_from(time.0 % 60).map_err(|_| format!("invalid time {time}"))?;
    civil::Time::new(hour, minute, 0, 0)
        .map_err(|_| format!("a window starts before 24:00, not {time}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn weekly(weekdays: &[u8], start: u16, end: u16, timezone: &str) -> Window {
        Window::Weekly {
            weekdays: weekdays.to_vec(),
            start: LocalTime(start),
            end: LocalTime(end),
            timezone: timezone.into(),
        }
    }

    fn window(starts_at: &str, ends_at: &str) -> Option<NextWindow> {
        Some(NextWindow {
            starts_at: utc(starts_at),
            ends_at: utc(ends_at),
        })
    }

    #[test]
    fn no_window_runs_at_any_time() {
        assert_eq!(next_window(&[], utc("2026-12-17T10:00:00Z")), Ok(None));
    }

    #[test]
    fn a_daily_window_opens_tomorrow_once_today_s_closed() {
        // 04:00 to 05:00 in Paris is 03:00 to 04:00 UTC in winter.
        let every_day = weekly(&[1, 2, 3, 4, 5, 6, 7], 4 * 60, 5 * 60, "Europe/Paris");
        assert_eq!(
            next_window(
                std::slice::from_ref(&every_day),
                utc("2026-12-17T10:00:00Z")
            ),
            Ok(window("2026-12-18T03:00:00Z", "2026-12-18T04:00:00Z"))
        );
        // Open now: that one.
        assert_eq!(
            next_window(&[every_day], utc("2026-12-17T03:30:00Z")),
            Ok(window("2026-12-17T03:00:00Z", "2026-12-17T04:00:00Z"))
        );
    }

    #[test]
    fn a_night_window_closes_the_next_day_and_follows_summer_time() {
        // Saturday 22:00 to Sunday 04:00, Paris; 2027-03-27 is the Saturday
        // before clocks go forward, so it ends at 04:00 summer time.
        let night = weekly(&[6], 22 * 60, 4 * 60, "Europe/Paris");
        assert_eq!(
            next_window(&[night], utc("2027-03-25T12:00:00Z")),
            Ok(window("2027-03-27T21:00:00Z", "2027-03-28T02:00:00Z"))
        );
    }

    #[test]
    fn monthly_windows_follow_their_rule() {
        // The second Tuesday of each month: 2027-01-12.
        let patch_tuesday = Window::Monthly {
            month_day: None,
            month_week: Some(2),
            weekday: Some(2),
            months: vec![],
            start: LocalTime(22 * 60),
            end: LocalTime(0),
            timezone: "UTC".into(),
        };
        assert_eq!(
            next_window(&[patch_tuesday], utc("2026-12-17T10:00:00Z")),
            Ok(window("2027-01-12T22:00:00Z", "2027-01-13T00:00:00Z"))
        );
        // The 31st of February never comes.
        let never = Window::Monthly {
            month_day: Some(31),
            month_week: None,
            weekday: None,
            months: vec![2],
            start: LocalTime(60),
            end: LocalTime(120),
            timezone: "UTC".into(),
        };
        assert_eq!(next_window(&[never], utc("2026-12-17T10:00:00Z")), Ok(None));
    }

    #[test]
    fn one_off_windows_and_their_union() {
        let once = |a: &str, b: &str| Window::Once {
            starts_at: utc(a),
            ends_at: utc(b),
        };
        let now = utc("2026-12-17T10:00:00Z");
        // Past: none.
        assert_eq!(
            next_window(&[once("2026-12-01T00:00:00Z", "2026-12-01T02:00:00Z")], now),
            Ok(None)
        );
        // Two that touch are one, from the first start to the last end.
        assert_eq!(
            next_window(
                &[
                    once("2026-12-20T02:00:00Z", "2026-12-20T05:00:00Z"),
                    once("2026-12-20T00:00:00Z", "2026-12-20T02:00:00Z"),
                    once("2026-12-24T00:00:00Z", "2026-12-24T02:00:00Z"),
                ],
                now
            ),
            Ok(window("2026-12-20T00:00:00Z", "2026-12-20T05:00:00Z"))
        );
    }

    #[test]
    fn an_unknown_time_zone_says_so() {
        let mars = weekly(&[1], 60, 120, "Mars/Base");
        assert_eq!(
            next_window(&[mars], utc("2026-12-17T10:00:00Z")),
            Err("unknown time zone `Mars/Base`".into())
        );
    }
}
