//! Reading Wazuh over HTTPS (ADR-0247), against a stand-in: tokens,
//! certificates, pages, and every way it can fail.

mod fake_wazuh;

use std::time::Duration;

use fake_wazuh::{agent, FakeWazuh, PASSWORD};
use monitorflow_common::redact::Secret;
use monitorflow_server::wazuh::client::MAX_ANSWER;
use monitorflow_server::wazuh::security::{self, Alerts, Vulnerabilities};
use monitorflow_server::wazuh::{Generation, Indexer, Reason, ServerApi};
use serde_json::json;

async fn wazuh() -> FakeWazuh {
    FakeWazuh::start(
        "4.14.12",
        vec![agent("001", "web-01", "192.0.2.4", "active")],
    )
    .await
}

fn api(wazuh: &FakeWazuh) -> ServerApi {
    ServerApi::new(wazuh.endpoint()).unwrap()
}

#[tokio::test]
async fn one_token_serves_until_wazuh_refuses_it() {
    let wazuh = wazuh().await;
    let api = api(&wazuh);
    assert_eq!(api.version().await.unwrap(), "4.14.12");
    assert_eq!(api.agents().await.unwrap()[0].name, "web-01");
    wazuh.set(|w| {
        assert_eq!(w.tokens, 1);
        w.revoked = 1;
    });
    assert_eq!(api.agents().await.unwrap().len(), 1);
    wazuh.set(|w| assert_eq!(w.tokens, 2));
}

#[tokio::test]
async fn a_fresh_token_refused_is_not_asked_again() {
    let wazuh = wazuh().await;
    wazuh.set(|w| w.revoked = usize::MAX);
    let error = api(&wazuh).version().await.unwrap_err();
    assert_eq!(error.reason, Reason::Login);
    wazuh.set(|w| assert_eq!(w.tokens, 1));
}

#[tokio::test]
async fn every_page_of_agents_is_read() {
    let agents = (0..2500)
        .map(|n| {
            agent(
                &format!("{n:03}"),
                &format!("srv-{n}"),
                "192.0.2.4",
                "active",
            )
        })
        .collect();
    let wazuh = FakeWazuh::start("5.0.0", agents).await;
    assert_eq!(api(&wazuh).agents().await.unwrap().len(), 2500);
}

#[tokio::test]
async fn an_account_that_sees_no_agent_is_an_error() {
    let wazuh = FakeWazuh::start("4.14.12", vec![]).await;
    let error = api(&wazuh).agents().await.unwrap_err();
    assert_eq!(error.reason, Reason::NoAgents);
    assert!(error.message.contains("agents_read_agents"), "{error}");
}

#[tokio::test]
async fn bad_credentials_say_so_without_the_password() {
    let wazuh = wazuh().await;
    let mut endpoint = wazuh.endpoint();
    endpoint.password = Secret::new("not-the-password");
    let error = ServerApi::new(endpoint.clone())
        .unwrap()
        .version()
        .await
        .unwrap_err();
    assert_eq!(error.reason, Reason::Login);
    assert!(error.message.contains("Invalid credentials"), "{error}");
    assert!(!error.message.contains("not-the-password"));
    let error = Indexer::new(endpoint)
        .unwrap()
        .search("wazuh-alerts-*", &json!({}))
        .await
        .unwrap_err();
    assert_eq!(error.reason, Reason::Login);
}

#[tokio::test]
async fn an_untrusted_certificate_gets_no_password() {
    let wazuh = wazuh().await;
    for fingerprint in [None, Some(["AB"; 32].join(":"))] {
        let mut endpoint = wazuh.endpoint();
        endpoint.fingerprint = fingerprint;
        let api = ServerApi::new(endpoint).unwrap();
        let error = api.version().await.unwrap_err();
        assert_eq!(error.reason, Reason::Certificate, "{error}");
        // Shown, so that a person can compare and trust it.
        let seen = api.certificate().unwrap();
        assert_eq!(seen.fingerprint, wazuh.fingerprint);
        assert!(!seen.trusted);
    }
    wazuh.set(|w| assert!(w.seen.is_empty(), "no request may reach it"));
}

#[tokio::test]
async fn a_stopped_a_slow_and_a_huge_wazuh_all_end() {
    let wazuh = wazuh().await;
    let mut endpoint = wazuh.endpoint();
    endpoint.url = "https://127.0.0.1:1".into();
    let error = ServerApi::new(endpoint)
        .unwrap()
        .version()
        .await
        .unwrap_err();
    assert_eq!(error.reason, Reason::Connect, "{error}");

    wazuh.set(|w| w.delay = Duration::from_secs(20));
    let slow = ServerApi::with_timeout(wazuh.endpoint(), Duration::from_millis(300)).unwrap();
    assert_eq!(slow.version().await.unwrap_err().reason, Reason::Timeout);

    wazuh.set(|w| {
        w.delay = Duration::ZERO;
        w.instead = Some((200, vec![b' '; MAX_ANSWER + 1]));
    });
    let error = Indexer::new(wazuh.endpoint())
        .unwrap()
        .search("wazuh-alerts-*", &json!({}))
        .await
        .unwrap_err();
    assert_eq!(error.reason, Reason::Answer);
    assert!(error.message.contains("larger than 16 MiB"), "{error}");
}

#[tokio::test]
async fn something_that_is_not_wazuh_is_named() {
    let wazuh = wazuh().await;
    wazuh.set(|w| w.instead = Some((200, b"<html>welcome</html>".to_vec())));
    let error = api(&wazuh).version().await.unwrap_err();
    assert_eq!(error.reason, Reason::Answer);
    assert!(error.message.contains("is it a Wazuh"), "{error}");

    // An echo of the password is taken off.
    let echo = json!({ "detail": format!("bad {PASSWORD}") }).to_string();
    wazuh.set(|w| w.instead = Some((500, echo.into_bytes())));
    let error = api(&wazuh).version().await.unwrap_err();
    assert!(!error.message.contains(PASSWORD), "{error}");
}

#[tokio::test]
async fn counts_add_up_across_pages_of_both_generations() {
    let wazuh = wazuh().await;
    wazuh.set(|w| {
        for n in 0..1200 {
            let agent = format!("{n:03}");
            w.vulnerabilities
                .push((agent.clone(), "Critical".into(), 2));
            w.vulnerabilities.push((agent.clone(), "Low".into(), 5));
            w.vulnerabilities.push((agent.clone(), "-".into(), 9));
            w.alerts.push((agent, 3, 1));
        }
    });
    let indexer = Indexer::new(wazuh.endpoint()).unwrap();
    for (generation, index) in [
        (Generation::V4, "/wazuh-alerts-*/"),
        (Generation::V5, "/wazuh-findings-v5-*/"),
    ] {
        let found = security::count_vulnerabilities(&indexer, generation)
            .await
            .unwrap();
        assert_eq!(found.len(), 1200);
        assert_eq!(
            found["1199"],
            Vulnerabilities {
                critical: 2,
                low: 5,
                ..Default::default()
            }
        );
        let found = security::count_alerts(&indexer, generation).await.unwrap();
        assert_eq!(
            found["007"],
            Alerts {
                critical: 1,
                high: 3
            }
        );
        let searches = wazuh.searches();
        assert!(searches.last().unwrap().0.starts_with(index));
    }
}

#[tokio::test]
async fn a_partial_or_refused_search_is_no_count() {
    let wazuh = wazuh().await;
    let indexer = Indexer::new(wazuh.endpoint()).unwrap();
    let partial = json!({"timed_out": false, "_shards": {"failed": 1}, "hits": {"hits": []}});
    wazuh.set(|w| w.instead = Some((200, partial.to_string().into_bytes())));
    let error = security::count_alerts(&indexer, Generation::V4)
        .await
        .unwrap_err();
    assert_eq!(error.reason, Reason::Answer);
    wazuh.set(|w| {
        w.instead = None;
        w.indexer_status = Some(403);
    });
    let error = security::count_alerts(&indexer, Generation::V4)
        .await
        .unwrap_err();
    assert_eq!(error.reason, Reason::Permission);
}

#[tokio::test]
async fn an_agents_page_reads_alerts_and_vulnerabilities() {
    let wazuh = wazuh().await;
    let indexer = Indexer::new(wazuh.endpoint()).unwrap();
    wazuh.set(|w| {
        w.documents = vec![json!({
            "package": {"name": "gzip", "version": "1.10-4"},
            "vulnerability": {
                "id": "CVE-2022-1271", "severity": "High", "score": {"base": 8.8},
                "detected_at": "2026-12-24T05:06:13.548Z",
                "reference": "http://example.com/a, https://example.com/b",
                "scanner": {"condition": "Package less than 1.10-4+deb11u1"},
            },
        })]
    });
    let page = security::vulnerabilities(&indexer, Generation::V4, "001")
        .await
        .unwrap();
    assert_eq!((page.total, page.items.len()), (1, 1));
    assert_eq!(page.items[0].severity, "high");
    assert_eq!(
        page.items[0].reference.as_deref(),
        Some("https://example.com/b")
    );

    wazuh.set(|w| {
        w.documents = vec![json!({
            "@timestamp": "2026-12-24T05:06:02.094Z",
            "rule": {"level": 15, "id": "100", "description": "Many failures",
                "mitre": {"id": ["T1110"]}},
        })]
    });
    let page = security::alerts(&indexer, Generation::V4, "001")
        .await
        .unwrap();
    assert_eq!(page.items[0].severity, "critical");
    assert_eq!(page.items[0].techniques, ["T1110"]);

    // Always one agent, and never the original log line.
    for (_, body) in wazuh.searches() {
        let body = body.to_string();
        assert!(body.contains(r#"{"agent.id":"001"}"#), "{body}");
        assert!(!body.contains("full_log"), "{body}");
    }
}
