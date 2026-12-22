//! What the server asks of discovery (ADR-0232): how often the agent looks
//! at what runs on its machine, and a look to take now ("Scan now").
//!
//! Settings come down unsigned, so a relay could forge them; they change
//! nothing on the machine, and the agent bounds them here: 1 minute to 24
//! hours between looks, a malformed scan ID ignored, and a look the server
//! asks for at most every [`ASKED_SPACING`]. The first look still happens
//! as the agent starts, without waiting for the server.

use std::time::Duration;

use monitorflow_common::proto::v1::DiscoverySettings;
use tokio::sync::watch;
use tokio::time::Instant;

/// How often the agent looks until the server says otherwise.
pub const DEFAULT_EVERY: Duration = Duration::from_secs(300);
/// Shortest time between two looks the server may set.
pub const MIN_EVERY: Duration = Duration::from_secs(60);
/// Longest time between two looks the server may set.
pub const MAX_EVERY: Duration = Duration::from_secs(86_400);
/// Shortest time between a look and the next one the server asks for.
pub const ASKED_SPACING: Duration = Duration::from_secs(10);
/// Longest scan ID taken; the server sends a UUID.
const MAX_SCAN_ID_LEN: usize = 64;

/// What discovery follows, from the latest [`DiscoverySettings`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// Time between two looks.
    pub every: Duration,
    /// The look the server asked for last, by its ID.
    pub scan: Option<String>,
}

impl Default for Asked {
    fn default() -> Self {
        Self {
            every: DEFAULT_EVERY,
            scan: None,
        }
    }
}

impl Asked {
    /// What `settings` asks, bounded: an interval out of range is brought
    /// within it, 0 is the default, and a malformed scan ID is ignored.
    pub fn from_settings(settings: &DiscoverySettings) -> Self {
        let every = match settings.interval_seconds {
            0 => DEFAULT_EVERY,
            seconds => Duration::from_secs(seconds.into()).clamp(MIN_EVERY, MAX_EVERY),
        };
        let scan = Some(settings.scan_id.as_str())
            .filter(|id| valid_scan_id(id))
            .map(str::to_owned);
        Self { every, scan }
    }
}

/// 1 to 64 ASCII letters, digits and dashes.
pub fn valid_scan_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_SCAN_ID_LEN
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Passes the server's settings from the stream to discovery. Clones
/// share the same settings.
#[derive(Debug, Clone)]
pub struct Schedule {
    asked: watch::Sender<Asked>,
}

impl Default for Schedule {
    fn default() -> Self {
        Self::new()
    }
}

impl Schedule {
    pub fn new() -> Self {
        Self {
            asked: watch::channel(Asked::default()).0,
        }
    }

    /// Takes `settings` from the server; discovery sees it only when it
    /// changes what it follows.
    pub fn apply(&self, settings: &DiscoverySettings) {
        let asked = Asked::from_settings(settings);
        self.asked.send_if_modified(|current| {
            let changed = *current != asked;
            *current = asked;
            changed
        });
    }

    /// What discovery follows, now and as it changes.
    pub fn subscribe(&self) -> watch::Receiver<Asked> {
        self.asked.subscribe()
    }
}

/// When to look next after a look at `looked`, and the scan it answers:
/// the server's look when one waits that was not answered yet, else the
/// interval's.
pub fn next(asked: &Asked, answered: Option<&str>, looked: Instant) -> (Instant, Option<String>) {
    match &asked.scan {
        Some(id) if answered != Some(id.as_str()) => (looked + ASKED_SPACING, Some(id.clone())),
        _ => (looked + asked.every, None),
    }
}

/// Looks with `look` at once, then as `asked` says, until `shutdown`, and
/// publishes through `discovery`: when it changed, or as the answer to
/// the server's scan. A look that finds nothing to say (`None`, a Windows
/// script that failed) publishes nothing, so it never reads as everything
/// stopped (ADR-0231).
pub async fn run<F, Fut>(
    discovery: &crate::discovery::Discovery,
    mut asked: watch::Receiver<Asked>,
    mut shutdown: crate::shutdown::Shutdown,
    mut look: F,
) where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<monitorflow_common::proto::v1::DiscoveryReport>>,
{
    let mut last = None;
    let mut answered: Option<String> = None;
    let mut scan_id: Option<String> = None;
    loop {
        let found = look().await;
        let looked = Instant::now();
        match (found, scan_id.take()) {
            (Some(found), Some(id)) => {
                discovery.answer(found, id.clone(), looked, &mut last);
                tracing::debug!("discovery report published as the server asked");
                answered = Some(id);
            }
            (Some(found), None) => {
                if discovery.offer(found, looked, &mut last) {
                    tracing::debug!("discovery report published");
                }
            }
            // The scan asked counts as answered, so a look that keeps
            // failing waits for the interval, not the spacing.
            (None, id) => {
                tracing::debug!("discovery look found nothing to publish");
                if id.is_some() {
                    answered = id;
                }
            }
        }
        loop {
            let (at, id) = next(&asked.borrow_and_update(), answered.as_deref(), looked);
            tokio::select! {
                () = tokio::time::sleep_until(at) => {
                    scan_id = id;
                    break;
                }
                // Never fails: the schedule in `discovery` keeps the sender.
                _ = asked.changed() => {}
                () = shutdown.wait() => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(interval_seconds: u32, scan_id: &str) -> DiscoverySettings {
        DiscoverySettings {
            interval_seconds,
            scan_id: scan_id.into(),
        }
    }

    #[test]
    fn settings_are_bounded() {
        let every = |seconds| Asked::from_settings(&settings(seconds, "")).every;
        assert_eq!(every(0), DEFAULT_EVERY);
        assert_eq!(every(1), MIN_EVERY);
        assert_eq!(every(600), Duration::from_secs(600));
        assert_eq!(every(u32::MAX), MAX_EVERY);
        let scan = |id| Asked::from_settings(&settings(300, id)).scan;
        assert_eq!(
            scan("4b1c2a8e-0d6f-4f4e-9a57-1f0f3c2b9d10").as_deref(),
            Some("4b1c2a8e-0d6f-4f4e-9a57-1f0f3c2b9d10")
        );
        assert_eq!(scan(""), None);
        assert_eq!(scan("a b"), None);
        assert_eq!(scan("../x"), None);
        assert_eq!(scan(&"a".repeat(65)), None);
    }

    #[test]
    fn a_scan_waits_for_the_spacing_and_runs_once() {
        let looked = Instant::now();
        let asked = Asked {
            every: Duration::from_secs(600),
            scan: Some("s1".into()),
        };
        assert_eq!(
            next(&asked, None, looked),
            (looked + ASKED_SPACING, Some("s1".into()))
        );
        assert_eq!(
            next(&asked, Some("s1"), looked),
            (looked + Duration::from_secs(600), None)
        );
        assert_eq!(
            next(&Asked::default(), None, looked),
            (looked + DEFAULT_EVERY, None)
        );
    }

    #[test]
    fn only_a_change_wakes_discovery() {
        let schedule = Schedule::new();
        let mut asked = schedule.subscribe();
        schedule.apply(&settings(0, ""));
        assert!(!asked.has_changed().unwrap(), "the default again");
        schedule.apply(&settings(120, ""));
        assert!(asked.has_changed().unwrap());
        assert_eq!(asked.borrow_and_update().every, Duration::from_secs(120));
        schedule.apply(&settings(120, "s1"));
        assert_eq!(asked.borrow_and_update().scan.as_deref(), Some("s1"));
        schedule.apply(&settings(120, "s1"));
        assert!(!asked.has_changed().unwrap());
    }

    /// Looks at once, at the server's interval, and once per scan asked,
    /// with a full report even when nothing changed.
    #[tokio::test(start_paused = true)]
    async fn looks_as_the_server_says() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        use monitorflow_common::proto::v1::DiscoveryReport;

        use crate::discovery::Discovery;

        let (discovery, mut reports) = Discovery::new();
        let schedule = discovery.schedule();
        let (stop, shutdown) = crate::shutdown::channel();
        let looks = Arc::new(AtomicUsize::new(0));
        let counted = looks.clone();
        let asked = schedule.subscribe();
        let task = tokio::spawn(async move {
            run(&discovery, asked, shutdown, move || {
                counted.fetch_add(1, Ordering::SeqCst);
                async {
                    Some(DiscoveryReport {
                        services: vec!["ssh.service".into()],
                        ..DiscoveryReport::default()
                    })
                }
            })
            .await;
        });
        let looked = || looks.load(Ordering::SeqCst);
        let settle = || tokio::time::sleep(Duration::from_millis(1));

        // At once, as the agent starts: the first report goes out.
        reports.changed().await.unwrap();
        assert_eq!(looked(), 1);
        assert_eq!(reports.borrow_and_update().as_ref().unwrap().scan_id, "");

        // Every 5 minutes by default; the same report is not sent again.
        tokio::time::sleep(DEFAULT_EVERY - Duration::from_secs(1)).await;
        assert_eq!(looked(), 1);
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(looked(), 2);
        assert!(!reports.has_changed().unwrap());

        // A new interval counts from the last look.
        schedule.apply(&settings(60, ""));
        settle().await;
        assert_eq!(looked(), 2);
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(looked(), 3);

        // A scan comes after the spacing, answered whole, once.
        schedule.apply(&settings(60, "s1"));
        tokio::time::sleep(ASKED_SPACING).await;
        assert_eq!(looked(), 4);
        reports.changed().await.unwrap();
        assert_eq!(reports.borrow_and_update().as_ref().unwrap().scan_id, "s1");
        schedule.apply(&settings(60, "s1"));
        tokio::time::sleep(Duration::from_secs(30)).await;
        assert_eq!(looked(), 4);

        drop(stop);
        task.await.unwrap();
    }

    /// A look that fails publishes nothing, and a scan it was for is not
    /// tried again before the interval.
    #[tokio::test(start_paused = true)]
    async fn a_failed_look_publishes_nothing() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        use crate::discovery::Discovery;

        let (discovery, reports) = Discovery::new();
        let schedule = discovery.schedule();
        let (stop, shutdown) = crate::shutdown::channel();
        let looks = Arc::new(AtomicUsize::new(0));
        let counted = looks.clone();
        let asked = schedule.subscribe();
        let task = tokio::spawn(async move {
            run(&discovery, asked, shutdown, move || {
                counted.fetch_add(1, Ordering::SeqCst);
                async { None }
            })
            .await;
        });
        let looked = || looks.load(Ordering::SeqCst);

        tokio::time::sleep(Duration::from_millis(1)).await;
        assert_eq!(looked(), 1);
        schedule.apply(&settings(600, "s1"));
        tokio::time::sleep(ASKED_SPACING).await;
        assert_eq!(looked(), 2);
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(looked(), 2);
        assert!(reports.borrow().is_none());

        drop(stop);
        task.await.unwrap();
    }
}
