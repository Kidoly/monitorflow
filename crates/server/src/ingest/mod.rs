//! Ingest of agent data into VictoriaMetrics and VictoriaLogs (ADR-0013):
//! validation and identity labels, then background writers with bounded
//! queues so storage never slows the gRPC streams down.

mod http;
pub mod journal;
pub mod logs;
pub mod metrics;
pub mod validate;
pub mod writer;

pub use logs::{JsonLines, LogRecord};
pub use metrics::RemoteWrite;
pub use validate::{check_batch, Checked, Identity, Invalid, SampleLimit, Series};
pub use writer::{Queue, RetrySettings, Sink, Stats, WriteError, Writer, WriterSettings};

/// Where agent streams send series and events. A missing queue discards
/// what would go to it; tests and tools run without storage that way.
#[derive(Clone, Default)]
pub struct Ingest {
    pub metrics: Option<Queue<Series>>,
    pub events: Option<Queue<LogRecord>>,
    /// Keeps the virtual machines, hosts and datastores the samples
    /// describe (ADR-0156).
    pub virt: Option<crate::virt::Sink>,
}

impl Ingest {
    /// Queues the valid series of a batch and counts the invalid ones.
    /// Returns how many series were dropped because the queue was full.
    pub fn samples(&self, checked: Checked) -> u64 {
        if let Some(virt) = &self.virt {
            virt.observe(&checked.series);
        }
        let Some(queue) = &self.metrics else {
            return 0;
        };
        if checked.invalid > 0 {
            queue.reject(checked.invalid);
        }
        checked
            .series
            .into_iter()
            .map(|series| queue.push(series))
            .filter(|&queued| !queued)
            .count() as u64
    }

    /// Queues agent log lines; returns how many were dropped because the
    /// queue was full.
    pub fn logs(&self, records: Vec<LogRecord>) -> u64 {
        let Some(queue) = &self.events else {
            return 0;
        };
        records
            .into_iter()
            .map(|record| queue.push(record))
            .filter(|&queued| !queued)
            .count() as u64
    }

    pub fn event(&self, record: LogRecord) {
        if let Some(queue) = &self.events {
            queue.push(record);
        }
    }
}
