use jiff::{civil::date, SignedDuration};

use super::*;

fn at(nanosecond: i32) -> Timestamp {
    Timestamp::new(1_793_610_000, nanosecond).unwrap()
}

#[test]
fn json_has_the_fewest_of_0_3_6_or_9_fraction_digits() {
    let cases = [
        (0, "\"2026-11-02T09:00:00Z\""),
        (120_000_000, "\"2026-11-02T09:00:00.120Z\""),
        (123_400_000, "\"2026-11-02T09:00:00.123400Z\""),
        (123_456_000, "\"2026-11-02T09:00:00.123456Z\""),
        (1, "\"2026-11-02T09:00:00.000000001Z\""),
        (100_000_010, "\"2026-11-02T09:00:00.100000010Z\""),
    ];
    for (nanosecond, json) in cases {
        let time = at(nanosecond);
        assert_eq!(serde_json::to_string(&time).unwrap(), json);
        assert_eq!(format!("\"{time:?}\""), json);
        assert_eq!(serde_json::from_str::<Timestamp>(json).unwrap(), time);
    }
}

#[test]
fn display_is_the_date_and_time_then_utc() {
    assert_eq!(at(0).to_string(), "2026-11-02 09:00:00 UTC");
    assert_eq!(at(120_000_000).to_string(), "2026-11-02 09:00:00.120 UTC");
    assert_eq!(at(5_000).to_string(), "2026-11-02 09:00:00.000005 UTC");
}

#[test]
fn fixed_digits_are_cut_not_rounded() {
    let time = at(999_999_999);
    assert_eq!(time.rfc3339_seconds(), "2026-11-02T09:00:00Z");
    assert_eq!(time.rfc3339_millis(), "2026-11-02T09:00:00.999Z");
    assert_eq!(at(0).rfc3339_millis(), "2026-11-02T09:00:00.000Z");
    assert_eq!(at(0).rfc3339(), "2026-11-02T09:00:00Z");
    assert_eq!(
        at(120_000_000).rfc3339_offset(),
        "2026-11-02T09:00:00.120+00:00"
    );
    let paris = time_zone("Europe/Paris").unwrap();
    assert_eq!(time.rfc3339_seconds_in(&paris), "2026-11-02T10:00:00+01:00");
    let summer: Timestamp = "2026-07-01T09:00:00.5Z".parse().unwrap();
    assert_eq!(
        summer.rfc3339_seconds_in(&paris),
        "2026-07-01T11:00:00+02:00"
    );
    let new_york = time_zone("America/New_York").unwrap();
    assert_eq!(
        time.rfc3339_seconds_in(&new_york),
        "2026-11-02T04:00:00-05:00"
    );
    let london = time_zone("Europe/London").unwrap();
    assert_eq!(time.rfc3339_seconds_in(&london), "2026-11-02T09:00:00Z");
}

#[test]
fn text_is_read_as_chrono_read_it() {
    let nine = at(0);
    for text in [
        "2026-11-02T09:00:00Z",
        "2026-11-02t09:00:00z",
        "2026-11-02 09:00:00Z",
        "2026-11-02T10:00:00+01:00",
        "2026-11-02T04:00:00-05:00",
        "2026-11-02T10:00:00+0100",
        "2026-11-02 09:00:00 UTC",
        "2026-11-02 09:00:00utc",
        "2026-11-02T10:00:00 +01:00",
    ] {
        assert_eq!(text.parse::<Timestamp>().unwrap(), nine, "{text}");
    }
    for text in [
        "",
        "2026-11-02",
        "2026-11-02T09:00:00",
        "2026-11-02 09:00:00 CET",
        "UTC",
    ] {
        assert!(text.parse::<Timestamp>().is_err(), "{text}");
    }
    assert!(serde_json::from_str::<Timestamp>("\"2026-11-02T09:00:00\"").is_err());
}

#[test]
fn arithmetic_is_in_signed_durations() {
    let start = at(0);
    let later = start + SignedDuration::from_mins(90);
    assert_eq!(later - start, SignedDuration::from_mins(90));
    assert_eq!(start - later, SignedDuration::from_mins(-90));
    assert_eq!(later - SignedDuration::from_mins(90), start);
    assert_eq!(
        start + std::time::Duration::from_secs(60),
        start + SignedDuration::from_secs(60)
    );
    assert!(Timestamp::MAX
        .checked_add(SignedDuration::from_secs(1))
        .is_err());
    assert_eq!(
        Timestamp::MAX.saturating_add(SignedDuration::from_secs(1)),
        Timestamp::MAX
    );
}

#[test]
fn system_times_convert_both_ways() {
    // Windows keeps 100 nanoseconds.
    let time = at(123_456_700);
    assert_eq!(Timestamp::from(std::time::SystemTime::from(time)), time);
    let before: Timestamp = "1969-07-20T20:17:40Z".parse().unwrap();
    assert_eq!(Timestamp::from(std::time::SystemTime::from(before)), before);
}

#[test]
fn floor_cuts_to_a_multiple_of_the_step() {
    let time: Timestamp = "2026-11-02T09:07:31.5Z".parse().unwrap();
    let five = SignedDuration::from_mins(5);
    assert_eq!(time.floor(five), "2026-11-02T09:05:00Z".parse().unwrap());
    let before: Timestamp = "1969-12-31T23:58:00Z".parse().unwrap();
    assert_eq!(before.floor(five), "1969-12-31T23:55:00Z".parse().unwrap());
    assert_eq!(time.floor(SignedDuration::ZERO), time);
}

#[test]
fn utc_clocks_and_zones() {
    let time = at(0);
    assert_eq!(time.utc_date(), date(2026, 11, 2));
    assert_eq!(time.utc(), date(2026, 11, 2).at(9, 0, 0, 0));
    let paris = time_zone("Europe/Paris").unwrap();
    assert_eq!(
        time.in_zone(&paris).datetime(),
        date(2026, 11, 2).at(10, 0, 0, 0)
    );
    let zoned = date(2026, 3, 29)
        .at(3, 30, 0, 0)
        .to_zoned_datetime(paris)
        .unwrap();
    assert_eq!(
        Timestamp::from(zoned),
        "2026-03-29T01:30:00Z".parse().unwrap()
    );
}

#[test]
fn zone_names_are_spelt_exactly() {
    // Some of these are links Debian keeps in `tzdata-legacy` only.
    for name in [
        "UTC",
        "Etc/UTC",
        "GMT",
        "Europe/Paris",
        "America/New_York",
        "US/Pacific",
        "Zulu",
        "WET",
        "Asia/Calcutta",
        "Asia/Kolkata",
    ] {
        let zone = time_zone(name).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(zone_name(&zone), name);
    }
    assert_eq!(time_zone("UTC"), Some(TimeZone::UTC));
    for name in [
        "",
        "europe/paris",
        "EUROPE/PARIS",
        "utc",
        "Mars/Olympus",
        "Europe/Paris ",
    ] {
        assert!(time_zone(name).is_none(), "{name}");
    }
}

#[test]
fn a_date_is_its_iso_text() {
    let day = Date::from(date(2026, 11, 2));
    assert_eq!(serde_json::to_string(&day).unwrap(), "\"2026-11-02\"");
    assert_eq!(serde_json::from_str::<Date>("\"2026-11-02\"").unwrap(), day);
    assert_eq!(format!("{day} {day:?}"), "2026-11-02 2026-11-02");
    assert_eq!("2026-11-02".parse::<Date>().unwrap(), day);
    assert_eq!(day.weekday(), jiff::civil::Weekday::Monday);
}
