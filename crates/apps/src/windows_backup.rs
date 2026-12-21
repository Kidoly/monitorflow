//! `windows_backup`: the scheduled backup of Windows Server Backup
//! (ADR-0242), read by the agent of a Windows server.
//!
//! The agent runs [`SCRIPT`], built into it and taking nothing from the
//! server, with Windows PowerShell 5.1 as the Hyper-V check does
//! (ADR-0156): `Get-WBSummary`, `Get-WBPolicy` and `Get-WBJob -Previous 1`
//! of the `WindowsServerBackup` module. It prints one JSON document that
//! [`parse`] reads on every platform.
//!
//! The server's backup is one job, [`JOB`]: its last run and last success
//! come from the summary, the duration from the last backup operation
//! when it is that run. Backups started by `wbadmin start backup` from a
//! scheduled task are the same job, as Windows counts them in the same
//! summary. Windows Server Backup does not say what a backup wrote, so
//! `job_written_bytes` is left out, and has no "done with warnings": a
//! run succeeded or failed.
//!
//! Windows answers only Administrators and Backup Operators. The agent's
//! account is neither until a person adds it; until then `up` is 0 with
//! reason `permission` and the command that adds it.

#[cfg(test)]
mod tests;

use monitorflow_sensors::{BuildError, Sample, Sensor, SensorError};
use serde::Deserialize;

use crate::backup::{self, Job, Outcome, Run};
use crate::{down, Failure, Params, Place, Reason};

/// The script the agent runs. Errors of the module end in a JSON
/// `error`, never on stderr alone. Times are Unix milliseconds, `null`
/// for Windows' "never" (year 1).
pub const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false
function Out($value) { [Console]::Out.Write((ConvertTo-Json -InputObject $value -Depth 4 -Compress)) }
function Ms($t) { if ($t -is [DateTime] -and $t.Year -gt 1970) { ([DateTimeOffset]$t).ToUnixTimeMilliseconds() } else { $null } }
if (-not (Get-Module -ListAvailable -Name WindowsServerBackup)) { Out @{ error = 'not_installed' }; exit 0 }
try {
  Import-Module WindowsServerBackup
  $s = Get-WBSummary
} catch {
  Out @{ error = 'failed'; code = $_.Exception.HResult; type = $_.Exception.GetType().FullName; message = "$($_.Exception.Message)" }
  exit 0
}
$scheduled = $false
try { $scheduled = $null -ne (Get-WBPolicy) } catch {}
$operation = $null
try {
  $j = @(Get-WBJob -Previous 1) | Select-Object -First 1
  if ($j) { $operation = @{ type = "$($j.JobType)"; start = Ms $j.StartTime; end = Ms $j.EndTime; error = "$($j.ErrorDescription)" } }
} catch {}
Out @{
  scheduled = $scheduled
  last_backup = Ms $s.LastBackupTime
  last_success = Ms $s.LastSuccessfulBackupTime
  result = $s.LastBackupResultHR
  detailed_result = $s.LastBackupResultDetailedHR
  message = "$($s.DetailedMessage)"
  target = "$($s.LastBackupTarget)"
  operation = $operation
}
"#;

/// The name of the job, and so its instance.
pub const JOB: &str = "scheduled";

/// What a person reads when the agent's account cannot read Windows
/// Server Backup. The group by its SID, as its name is translated on
/// Windows in another language.
pub const DENIED: &str = "the agent cannot read Windows Server Backup: add it to Backup Operators with Add-LocalGroupMember -SID S-1-5-32-551 -Member \"NT SERVICE\\MonitorFlowAgent\", then restart it";

/// `E_ACCESSDENIED` (0x80070005), as .NET gives an HRESULT: a signed
/// 32-bit number.
const ACCESS_DENIED: i64 = -2_147_024_891;

/// How far apart the summary's time of the last backup and the last
/// operation's start or end may be for both to be the same run.
const SAME_RUN_MS: f64 = 300_000.0;

#[derive(Debug, Deserialize)]
struct Report {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    code: Option<i64>,
    #[serde(default, rename = "type")]
    exception: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    scheduled: bool,
    #[serde(default)]
    last_backup: Option<f64>,
    #[serde(default)]
    last_success: Option<f64>,
    /// HRESULTs: unsigned from `Get-WBSummary`, signed should a version
    /// give them as .NET does.
    #[serde(default)]
    result: Option<i64>,
    #[serde(default)]
    detailed_result: Option<i64>,
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    operation: Option<Operation>,
}

/// The last backup or recovery operation, from `Get-WBJob`.
#[derive(Debug, Deserialize)]
struct Operation {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    start: Option<f64>,
    #[serde(default)]
    end: Option<f64>,
    #[serde(default)]
    error: String,
}

/// Reads the script's output into the server's jobs: none when it has
/// no scheduled backup and never ran one.
pub fn parse(output: &str) -> Result<Vec<Job>, Failure> {
    let output = output.trim_start_matches('\u{feff}').trim();
    if output.is_empty() {
        return Err(Failure::new(
            Reason::Protocol,
            "the Windows Server Backup script printed nothing",
        ));
    }
    let report: Report = serde_json::from_str(output).map_err(|e| {
        Failure::new(
            Reason::Protocol,
            format!("the Windows Server Backup script printed what it should not: {e}"),
        )
    })?;
    match report.error.as_deref() {
        None => Ok(jobs(&report)),
        Some("not_installed") => Err(Failure::new(
            Reason::NotInstalled,
            "Windows Server Backup is not installed: its WindowsServerBackup PowerShell module is missing",
        )),
        Some(_) => Err(failure(&report)),
    }
}

/// Why `Get-WBSummary` failed: the account, or Windows Server Backup.
fn failure(report: &Report) -> Failure {
    let message = report.message.as_deref().unwrap_or_default().trim();
    let denied = report.code == Some(ACCESS_DENIED)
        || matches!(
            report.exception.as_deref(),
            Some("System.UnauthorizedAccessException" | "System.Security.SecurityException")
        );
    if denied {
        return Failure::new(Reason::Permission, DENIED);
    }
    Failure::new(
        Reason::Connect,
        format!("Windows Server Backup did not answer: {message}"),
    )
}

/// An HRESULT as Windows prints it, `error 0x80780049`.
fn hresult(code: i64) -> String {
    format!("error 0x{:08X}", code & 0xFFFF_FFFF)
}

fn jobs(report: &Report) -> Vec<Job> {
    let seconds = |ms: f64| ms / 1000.0;
    if !report.scheduled && report.last_backup.is_none() && report.last_success.is_none() {
        return Vec::new();
    }
    // The last operation, when it is the summary's last backup: it gives
    // the run's duration and, should the summary not say, its error.
    let operation = report.operation.as_ref().filter(|op| {
        let backup = op.kind.is_empty() || op.kind.eq_ignore_ascii_case("backup");
        let near = |time: Option<f64>| match (time, report.last_backup) {
            (Some(time), Some(last)) => (time - last).abs() <= SAME_RUN_MS,
            _ => false,
        };
        backup && (near(op.start) || near(op.end))
    });
    let duration = operation.and_then(|op| match (op.start, op.end) {
        (Some(start), Some(end)) if end >= start => Some(seconds(end - start)),
        _ => None,
    });
    let message = report
        .message
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .or_else(|| {
            operation
                .map(|op| op.error.trim())
                .filter(|e| !e.is_empty())
        })
        .map(str::to_owned);
    // Only the result says how the run ended: the detailed result only
    // names the cause of a failure.
    let last = match (report.last_backup, report.result) {
        (Some(ended), Some(result)) => {
            let (outcome, message) = if result == 0 {
                (Outcome::Succeeded, None)
            } else {
                let detailed = report.detailed_result.filter(|d| *d != 0).unwrap_or(result);
                (
                    Outcome::Failed,
                    Some(message.clone().unwrap_or_else(|| hresult(detailed))),
                )
            };
            Some(Run {
                outcome,
                ended: seconds(ended),
                duration_seconds: duration,
                written_bytes: None,
                message,
            })
        }
        _ => None,
    };
    let last_success = match (&last, report.last_success) {
        (Some(run), Some(success))
            if run.outcome.succeeded()
                && (seconds(success) - run.ended).abs() * 1000.0 <= SAME_RUN_MS =>
        {
            Some(run.clone())
        }
        (_, Some(success)) => Some(Run {
            outcome: Outcome::Succeeded,
            ended: seconds(success),
            duration_seconds: None,
            written_bytes: None,
            message: None,
        }),
        (_, None) => None,
    };
    let mut labels = Vec::new();
    if let Some(target) = report
        .target
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        labels.push(("repository", target.to_owned()));
    }
    vec![Job {
        name: JOB.to_owned(),
        labels,
        last,
        last_success,
    }]
}

/// The `windows_backup` check. It takes no parameter.
#[derive(Debug)]
pub struct WindowsBackup;

impl WindowsBackup {
    pub(crate) fn from_params(p: &mut Params<'_>, place: Place<'_>) -> Result<Self, BuildError> {
        match place {
            Place::Agent(_) | Place::Check => {}
            Place::Relay | Place::Central => {
                return Err(p.refused(
                    "Windows Server Backup is read by the server's own agent, not a probe",
                ))
            }
        }
        if !cfg!(windows) && !matches!(place, Place::Check) {
            return Err(BuildError::Unsupported {
                kind: crate::WINDOWS_BACKUP,
            });
        }
        Ok(Self)
    }
}

#[async_trait::async_trait]
impl Sensor for WindowsBackup {
    async fn collect(&self, deadline: tokio::time::Instant) -> Result<Vec<Sample>, SensorError> {
        let cutoff = deadline
            .checked_sub(crate::MARGIN)
            .unwrap_or_else(tokio::time::Instant::now);
        let started = std::time::Instant::now();
        match read(cutoff).await.and_then(|output| parse(&output)) {
            Ok(jobs) => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0.0, |d| d.as_secs_f64());
                let mut samples = vec![
                    Sample::metric("up", 1.0),
                    Sample::metric("response_seconds", started.elapsed().as_secs_f64()),
                ];
                samples.extend(backup::samples(&jobs, now));
                Ok(samples)
            }
            Err(failure) => Ok(vec![down(None, &failure)]),
        }
    }
}

/// What the script printed.
#[cfg(windows)]
async fn read(cutoff: tokio::time::Instant) -> Result<String, Failure> {
    const WHAT: &str = "the Windows Server Backup script";
    monitorflow_sensors::powershell::run_script(SCRIPT, cutoff, WHAT)
        .await
        .map_err(|error| {
            let reason = if error.ends_with("did not finish in time") {
                Reason::Timeout
            } else {
                Reason::Protocol
            };
            Failure::new(reason, error)
        })
}

#[cfg(not(windows))]
async fn read(_cutoff: tokio::time::Instant) -> Result<String, Failure> {
    Err(Failure::new(
        Reason::NotInstalled,
        "Windows Server Backup is read on Windows servers only",
    ))
}
