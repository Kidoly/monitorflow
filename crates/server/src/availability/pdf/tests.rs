use std::collections::HashMap;

use jiff::{tz::TimeZone, SignedDuration};
use monitorflow_common::time::Timestamp;
use uuid::Uuid;

use super::*;
use crate::availability::data::{Data, Incident, Machine, Member, Service};
use crate::availability::report::build;
use crate::availability::{Rule, Spans};

fn at(text: &str) -> Timestamp {
    text.parse::<Timestamp>().unwrap()
}

/// October 2026 with `outages` offline incidents of 10 minutes on web-1.
fn report(outages: usize) -> Report {
    let period = (at("2026-10-01T00:00:00Z"), at("2026-11-01T00:00:00Z"));
    build(&data(outages), period, at("2026-11-01T06:00:00Z"))
}

/// What [`report`] is made of.
fn data(outages: usize) -> Data {
    let web = Uuid::from_u128(1);
    let start = at("2026-10-01T00:00:00Z");
    Data {
        machines: vec![Machine {
            id: web,
            name: "web-1".into(),
            device: false,
            site_id: Uuid::from_u128(2),
            site_name: "paris".into(),
            customer_id: Uuid::from_u128(3),
            relays: vec![],
            created_at: at("2026-01-01T00:00:00Z"),
            revoked_at: None,
        }],
        relays: HashMap::new(),
        incidents: (0..outages)
            .map(|i| {
                let from = start + SignedDuration::from_hours(i64::try_from(i).unwrap() + 1);
                Incident {
                    id: Uuid::new_v4(),
                    server_id: Some(web),
                    relay_id: None,
                    metric: "offline".into(),
                    instance: String::new(),
                    critical: Spans::one(from, from + SignedDuration::from_mins(10)),
                    hidden: false,
                }
            })
            .collect(),
        silences: vec![],
        services: vec![Service {
            id: Uuid::from_u128(4),
            customer_id: Uuid::from_u128(3),
            name: "Équipe web".into(),
            rule: Rule::All,
            target: Some(99.9),
            members: vec![Member {
                server_id: web,
                check: None,
            }],
        }],
        dependencies: vec![],
        parents: vec![],
        pings: HashMap::new(),
        names: vec![],
        gaps: Spans::new(),
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Whether `pdf` shows `text` as one string, as a content stream writes it.
fn shows(pdf: &[u8], text: &str) -> bool {
    let mut content = Content::new();
    content.show(Str(&encode(text)));
    let written = content.finish().into_vec();
    let string = written.strip_suffix(b" Tj").unwrap_or(&written);
    contains(pdf, string)
}

#[test]
fn text_is_encoded_for_the_base_fonts() {
    assert_eq!(
        encode("Rapport de disponibilité"),
        b"Rapport de disponibilit\xe9"
    );
    assert_eq!(encode("l’avance"), b"l\x92avance");
    assert_eq!(encode("\u{a0}%"), b"\xa0%");
    assert_eq!(encode("日本"), b"??");
    // "Hello" in Helvetica at 10 points: H 722, e 556, l 222, l 222, o 556.
    assert!((width("Hello", 10.0, false) - 22.78).abs() < 1e-3);
    assert!(width("Hello", 10.0, true) > width("Hello", 10.0, false));
}

#[test]
fn long_text_is_wrapped_and_cut() {
    let lines = wrap("one two three four five six", 10.0, false, 60.0);
    assert!(lines.len() > 1);
    assert!(lines.iter().all(|l| width(l, 10.0, false) <= 60.0));
    let cut = fit("a-very-long-server-name.example", 10.0, false, 50.0);
    assert!(
        cut.ends_with("...") && width(&cut, 10.0, false) <= 50.0,
        "{cut}"
    );
}

#[test]
fn a_cut_is_the_longest_start_that_fits_however_long_the_text() {
    // What popping one character at a time found, for every room.
    let slow = |text: &str, room: f32| {
        let mut cut = text.to_owned();
        while !cut.is_empty() && width(&format!("{cut}..."), 10.0, false) > room {
            cut.pop();
        }
        format!("{}...", cut.trim_end())
    };
    let text = "web-1, web-2, café-é, srv 3";
    for room in (0..120).map(|r| r as f32 * 0.7) {
        if width(text, 10.0, false) > room {
            assert_eq!(fit(text, 10.0, false, room), slow(text, room), "{room}");
        }
    }
    // The servers a site-wide maintenance covered, in one cell.
    let names: Vec<String> = (0..20_000).map(|n| format!("server-{n:05}")).collect();
    let covered = names.join(", ");
    let started = std::time::Instant::now();
    let cut = fit(&covered, BODY, false, 120.0);
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    assert!(
        cut.starts_with("server-00000") && cut.ends_with("..."),
        "{cut}"
    );
    assert!(width(&cut, BODY, false) <= 120.0);
}

#[test]
fn periods_in_words() {
    let paris = monitorflow_common::time::time_zone("Europe/Paris").unwrap();
    let october = (at("2026-09-30T22:00:00Z"), at("2026-10-31T23:00:00Z"));
    assert_eq!(
        period_words(october.0, october.1, &paris, Language::En),
        "October 2026"
    );
    assert_eq!(
        period_words(october.0, october.1, &paris, Language::Fr),
        "octobre 2026"
    );
    let week = (at("2026-11-09T00:00:00Z"), at("2026-11-16T00:00:00Z"));
    assert_eq!(
        period_words(week.0, week.1, &TimeZone::UTC, Language::En),
        "9 November 2026 to 15 November 2026"
    );
    let hours = (at("2026-11-09T08:00:00Z"), at("2026-11-09T12:30:00Z"));
    assert_eq!(
        period_words(hours.0, hours.1, &TimeZone::UTC, Language::Fr),
        "9 novembre 2026 08:00 au 9 novembre 2026 12:30"
    );
    let first = (at("2026-12-01T00:00:00Z"), at("2026-12-08T00:00:00Z"));
    assert_eq!(
        period_words(first.0, first.1, &TimeZone::UTC, Language::Fr),
        "1er décembre 2026 au 7 décembre 2026"
    );
    assert_eq!(
        period_words(first.0, first.1, &TimeZone::UTC, Language::En),
        "1 December 2026 to 7 December 2026"
    );
}

#[test]
fn the_summary_agrees_with_its_numbers() {
    let mut r = report(0);
    r.summary.machines = 0;
    r.summary.services_met = 2;
    r.summary.services_missed = 1;
    let text = summary_text(&r, Language::Fr);
    assert!(
        text.starts_with("0 serveur ou équipement surveillé sur cette période."),
        "{text}"
    );
    assert!(
        text.ends_with("2 services sur 3 ont atteint leur objectif."),
        "{text}"
    );
    r.summary.services_met = 0;
    r.summary.services_missed = 3;
    let text = summary_text(&r, Language::Fr);
    assert!(
        text.ends_with("0 service sur 3 a atteint son objectif."),
        "{text}"
    );
    let text = summary_text(&r, Language::En);
    assert!(
        text.ends_with("0 of 3 services met their target."),
        "{text}"
    );
}

#[test]
fn a_report_reads_summary_first() {
    let pdf = render(&report(3), None, &TimeZone::UTC, Language::En);
    assert!(pdf.starts_with(b"%PDF-"));
    for text in [
        "Availability report",
        "October 2026",
        "Summary",
        "Met",
        "How availability is measured",
        "web-1: offline",
        "Page 1 / 1",
    ] {
        assert!(shows(&pdf, text), "{text}");
    }
    assert!(contains(
        &pdf,
        b"There were 3 outages, 30 min in all; the longest lasted 10 min."
    ));
    let summary = pdf.windows(9).position(|w| w == b"(Summary)").unwrap();
    let outages = pdf.windows(9).position(|w| w == b"(Outages)").unwrap();
    assert!(summary < outages);
    // Nothing internal: no IDs.
    assert!(!contains(&pdf, Uuid::from_u128(1).to_string().as_bytes()));
}

#[test]
fn a_french_report_in_many_pages() {
    let pdf = render(
        &report(120),
        None,
        &monitorflow_common::time::time_zone("Europe/Paris").unwrap(),
        Language::Fr,
    );
    for text in ["Rapport de disponibilité", "Résumé", "Équipe web", "Manqué"] {
        assert!(shows(&pdf, text), "{text}");
    }
    // Every page has its number, of the same total.
    let pages = (1..10)
        .take_while(|n| contains(&pdf, format!("(Page {n} / ").as_bytes()))
        .count();
    assert!(pages >= 3, "{pages} pages");
    assert!(contains(
        &pdf,
        format!("(Page {pages} / {pages})").as_bytes()
    ));
}

#[test]
fn every_page_has_the_logo_and_the_uptime_follows_the_summary() {
    let end = at("2026-11-01T00:00:00Z");
    let uptime = crate::availability::uptime::build(
        &data(3),
        end,
        &TimeZone::UTC,
        at("2026-11-01T06:00:00Z"),
    );
    let pdf = render(&report(3), Some(&uptime), &TimeZone::UTC, Language::En);
    for text in [
        "MonitorFlow",
        "Availability report, October 2026",
        "Uptime",
        "Service, server or check",
        "90 days",
        "web-1 (paris)",
        "Under 99 %",
    ] {
        assert!(shows(&pdf, text), "{text}");
    }
    let summary = pdf.windows(9).position(|w| w == b"(Summary)").unwrap();
    let uptime_at = pdf.windows(8).position(|w| w == b"(Uptime)").unwrap();
    let outages = pdf.windows(9).position(|w| w == b"(Outages)").unwrap();
    assert!(summary < uptime_at && uptime_at < outages);
    // One bar per day of October for each row: the service and web-1.
    let bars = pdf.windows(4).filter(|w| *w == b" re\n").count();
    assert!(bars >= 2 * 31, "{bars} rectangles");

    // The logo is drawn once per page, in French too.
    let many = render(
        &report(120),
        Some(&uptime),
        &monitorflow_common::time::time_zone("Europe/Paris").unwrap(),
        Language::Fr,
    );
    let pages = (1..20)
        .take_while(|n| contains(&many, format!("(Page {n} / ").as_bytes()))
        .count();
    assert_eq!(
        many.windows(16)
            .filter(|w| *w == b"(MonitorFlow) Tj")
            .count(),
        pages
    );
    assert!(shows(&many, "Disponibilité"));
}

#[test]
fn a_day_is_colored_by_how_much_of_it_was_up() {
    use crate::availability::uptime::Bar;
    let bar = |availability: Option<f64>, down: f64| Bar {
        date: "2026-10-01".parse().unwrap(),
        availability,
        down_seconds: down,
        maintenance_seconds: 0.0,
    };
    assert_eq!(uptime_section::color(&bar(Some(100.0), 0.0)), GOOD);
    assert_eq!(
        uptime_section::color(&bar(Some(99.5), 432.0)),
        (0.85, 0.55, 0.05)
    );
    assert_eq!(uptime_section::color(&bar(Some(90.0), 8640.0)), BAD);
    assert_eq!(uptime_section::color(&bar(None, 0.0)), (0.86, 0.87, 0.89));
}

/// [`data`] with web-1 down once and `quiet` servers without an outage.
fn fleet(quiet: usize) -> Data {
    let mut data = data(1);
    for i in 0..quiet {
        let machine = Machine {
            id: Uuid::from_u128(100 + i as u128),
            name: format!("calm-{i:03}"),
            ..data.machines[0].clone()
        };
        data.machines.push(machine);
    }
    data
}

#[test]
fn servers_without_an_outage_are_summed_up() {
    let period = (at("2026-10-01T00:00:00Z"), at("2026-11-01T00:00:00Z"));
    let now = at("2026-11-01T06:00:00Z");
    let made = |quiet: usize, language: Language| {
        let data = fleet(quiet);
        let uptime = crate::availability::uptime::build(&data, period.1, &TimeZone::UTC, now);
        let report = build(&data, period, now);
        render(&report, Some(&uptime), &TimeZone::UTC, language)
    };
    let pdf = made(3, Language::En);
    // The one with an outage in both tables, the others in one sentence.
    assert!(shows(&pdf, "web-1") && shows(&pdf, "web-1 (paris)"));
    for text in [
        "3 servers and devices had no outage in 90 days.",
        "3 servers and devices had no outage: calm-000, calm-001, calm-002.",
        "1 Oct 2026 01:00",
    ] {
        assert!(shows(&pdf, text), "{text}");
    }
    assert!(!shows(&pdf, "calm-000") && !shows(&pdf, "calm-000 (paris)"));
    let french = made(1, Language::Fr);
    assert!(shows(
        &french,
        "1 serveur ou équipement sans panne\u{a0}: calm-000."
    ));
    // A large fleet: the names stop, the count does not.
    let large = made(MAX_NAMES + 20, Language::En);
    assert!(contains(&large, b"and 20 more, in the CSV file."));
    assert!(!contains(&large, format!("calm-{MAX_NAMES:03}").as_bytes()));
}

#[test]
fn the_longest_time_is_not_cut() {
    let mut report = report(1);
    let outage = &mut report.machines[0].outage_list[0];
    outage.start = at("2026-09-28T22:44:00Z");
    outage.end = at("2026-09-29T22:48:00Z");
    let pdf = render(&report, None, &TimeZone::UTC, Language::Fr);
    assert!(shows(&pdf, "28 sept. 2026 22:44") && shows(&pdf, "29 sept. 2026 22:48"));
}
