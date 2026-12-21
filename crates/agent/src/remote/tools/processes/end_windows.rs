//! Ending a process and what it started, as LocalSystem (ADR-0241): the
//! update service's side of `process_change` on Windows.
//!
//! As on Linux: the process must still be the one the list showed, its
//! tree is [`tree`], and nothing ends if one of them is protected: the
//! idle process and `System`, the processes Windows marks critical, and
//! those running the agent, its update service, Defender or the firewall
//! ([`monitorflow_common::remote_tools::protected`]). Each is opened and
//! its start checked again before `TerminateProcess`, so an ID used again
//! is never ended.

use std::collections::HashMap;

use monitorflow_common::proto::v1::{ProcessEnd, ToolAnswer};
use monitorflow_common::remote_tools::{code, error, protected};
use windows_service::service::ServiceAccess;
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, IsProcessCritical, OpenProcess, TerminateProcess, WaitForSingleObject,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};

use super::windows::{snapshot, unix_ms};
use super::{ended, tree, Raw};

/// How long each process has to end once terminated, in milliseconds.
const ENDING_MS: u32 = 5_000;

/// A process handle closed when dropped.
struct Opened(HANDLE);

impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: the handle was opened here and is closed once.
        unsafe { CloseHandle(self.0) };
    }
}

impl Opened {
    /// When the process started, in Unix milliseconds.
    fn started_at_ms(&self) -> Option<i64> {
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        // SAFETY: the handle is open; each FILETIME is writable.
        let ok = unsafe { GetProcessTimes(self.0, created, exited, kernel, user) };
        (ok != 0).then(|| {
            unix_ms((i64::from(created.dwHighDateTime) << 32) | i64::from(created.dwLowDateTime))
        })
    }

    fn critical(&self) -> bool {
        let mut critical = 0;
        // SAFETY: the handle is open; `critical` is writable.
        let ok = unsafe { IsProcessCritical(self.0, &mut critical) };
        ok != 0 && critical != 0
    }
}

/// The process IDs of the protected services that run, each with its
/// service's name. Fails rather than miss one.
fn protected_services() -> Result<HashMap<u32, &'static str>, ToolAnswer> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|e| {
            error(
                code::FAILED,
                format!("cannot ask the Service Control Manager: {e}"),
            )
        })?;
    let mut running = HashMap::new();
    for name in protected::WINDOWS_SERVICES {
        // Not installed here: Sense and MDCoreSvc come with Defender for
        // Endpoint only.
        let Ok(service) = manager.open_service(name, ServiceAccess::QUERY_STATUS) else {
            continue;
        };
        let status = service.query_status().map_err(|e| {
            error(
                code::FAILED,
                format!("cannot ask the state of the {name} service: {e}"),
            )
        })?;
        if let Some(pid) = status.process_id {
            running.insert(pid, *name);
        }
    }
    Ok(running)
}

/// Opens `process` to end it, after checking it may be ended.
fn opened(
    process: &Raw,
    services: &HashMap<u32, &'static str>,
) -> Result<Option<Opened>, ToolAnswer> {
    let refused = |why: String| {
        Err(error(
            code::PROTECTED,
            format!(
                "{} ({}) {why}; nothing was ended",
                process.name, process.pid
            ),
        ))
    };
    if protected::windows_critical(&process.name) {
        return refused("is critical to Windows".into());
    }
    if let Some(service) = services.get(&process.pid) {
        return refused(format!(
            "runs the {service} service, which must keep running"
        ));
    }
    let access = PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
    // SAFETY: no pointer; a null handle is checked.
    let handle = unsafe { OpenProcess(access, 0, process.pid) };
    if handle.is_null() {
        let why = std::io::Error::last_os_error();
        // It ended meanwhile: nothing to do.
        if why.raw_os_error() == Some(87) {
            return Ok(None);
        }
        return Err(error(
            code::PERMISSION_DENIED,
            format!(
                "cannot open {} ({}): {why}; nothing was ended",
                process.name, process.pid
            ),
        ));
    }
    let handle = Opened(handle);
    if handle.critical() {
        return refused("is critical to Windows".into());
    }
    // Another process now has its ID: it ended meanwhile.
    Ok((handle.started_at_ms() == Some(process.started_at_ms)).then_some(handle))
}

/// Ends the process `request` names and what it started, as LocalSystem.
pub fn end(request: &ProcessEnd) -> ToolAnswer {
    let pid = request.pid;
    if protected::process_id(pid, true) {
        return error(
            code::PROTECTED,
            format!("process {pid} cannot be ended: the system needs it"),
        );
    }
    let snapshot = match snapshot() {
        Ok(snapshot) => snapshot,
        Err(e) => return error(code::FAILED, format!("cannot read the processes: {e}")),
    };
    let tree = match tree(&snapshot.processes, pid, request.started_at_ms) {
        Ok(tree) => tree,
        Err(refused) => return refused,
    };
    let services = match protected_services() {
        Ok(services) => services,
        Err(failed) => return failed,
    };
    let mut held = Vec::with_capacity(tree.len());
    for process in &tree {
        match opened(process, &services) {
            Ok(Some(handle)) => held.push((*process, handle)),
            Ok(None) => {}
            Err(refused) => return refused,
        }
    }
    let mut failed = Vec::new();
    for (process, handle) in &held {
        // SAFETY: the handle is open with PROCESS_TERMINATE.
        if unsafe { TerminateProcess(handle.0, 1) } == 0 {
            failed.push(format!(
                "{} ({}): {}",
                process.name,
                process.pid,
                std::io::Error::last_os_error()
            ));
        }
    }
    for (_, handle) in &held {
        // SAFETY: the handle is open with PROCESS_SYNCHRONIZE.
        unsafe { WaitForSingleObject(handle.0, ENDING_MS) };
    }
    if !failed.is_empty() {
        return error(code::FAILED, format!("could not end {}", failed.join(", ")));
    }
    ended(&tree)
}
