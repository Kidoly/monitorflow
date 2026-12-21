//! Windows services from the Service Control Manager, as
//! `NT SERVICE\MonitorFlowAgent` sees them: every Win32 service, not
//! drivers, with its state and process ID (`EnumServicesStatusExW`), then
//! each one's start type and account (`QueryServiceConfigW`) and whether
//! its automatic start is delayed (`QueryServiceConfig2W`). A service the
//! agent's account may not query keeps an empty start and account.

use std::io;
use std::ptr::{null, null_mut};

use monitorflow_common::proto::v1::ServiceInfo;
use monitorflow_common::remote_tools::service::{start, state};
use windows_sys::core::PWSTR;
use windows_sys::Win32::Foundation::ERROR_MORE_DATA;
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, EnumServicesStatusExW, OpenSCManagerW, OpenServiceW, QueryServiceConfig2W,
    QueryServiceConfigW, ENUM_SERVICE_STATUS_PROCESSW, QUERY_SERVICE_CONFIGW, SC_ENUM_PROCESS_INFO,
    SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_ENUMERATE_SERVICE, SERVICE_AUTO_START,
    SERVICE_CONFIG_DELAYED_AUTO_START_INFO, SERVICE_CONTINUE_PENDING,
    SERVICE_DELAYED_AUTO_START_INFO, SERVICE_DEMAND_START, SERVICE_DISABLED, SERVICE_PAUSED,
    SERVICE_PAUSE_PENDING, SERVICE_QUERY_CONFIG, SERVICE_RUNNING, SERVICE_START_PENDING,
    SERVICE_STATE_ALL, SERVICE_STOPPED, SERVICE_STOP_PENDING, SERVICE_WIN32,
};

/// The first buffer of the list; it grows when a single entry needs more.
const FIRST_BUFFER: usize = 64 * 1024;

/// A Service Control Manager handle, closed when dropped.
struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle was opened here, is not null, and is closed once.
        unsafe { CloseServiceHandle(self.0) };
    }
}

/// The NUL-terminated wide string at `p`, or empty when null.
///
/// # Safety
///
/// `p` is null or points to a NUL-terminated UTF-16 string that stays
/// valid for the call.
unsafe fn wide(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: the caller promises a NUL-terminated string, so each read
    // up to and including the NUL is inside it.
    let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
    // SAFETY: `len` units were just read from `p`.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
}

/// The tab's state for a service's current state.
pub fn state_of(current: u32) -> &'static str {
    match current {
        SERVICE_RUNNING => state::RUNNING,
        SERVICE_STOPPED => state::STOPPED,
        SERVICE_START_PENDING => state::STARTING,
        SERVICE_STOP_PENDING => state::STOPPING,
        SERVICE_PAUSED | SERVICE_PAUSE_PENDING | SERVICE_CONTINUE_PENDING => state::PAUSED,
        _ => state::OTHER,
    }
}

/// The tab's start at boot for a start type.
pub fn start_of(start_type: u32, delayed: bool) -> &'static str {
    match start_type {
        SERVICE_AUTO_START if delayed => start::DELAYED,
        SERVICE_AUTO_START => start::AUTOMATIC,
        SERVICE_DEMAND_START => start::MANUAL,
        SERVICE_DISABLED => start::DISABLED,
        // Boot and system starts are for drivers, not listed.
        _ => start::STATIC,
    }
}

/// Every Win32 service, with its state and process ID, then its start
/// and account where the agent's account may query them.
pub fn list() -> io::Result<Vec<ServiceInfo>> {
    // SAFETY: null machine and database name the local, active database.
    let manager = unsafe {
        OpenSCManagerW(
            null(),
            null(),
            SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE,
        )
    };
    if manager.is_null() {
        return Err(io::Error::last_os_error());
    }
    let manager = Handle(manager);
    let mut services = Vec::new();
    // u64 so that the entries, which hold pointers, are aligned.
    let mut buffer = vec![0u64; FIRST_BUFFER / 8];
    let mut resume = 0u32;
    loop {
        let (mut needed, mut returned) = (0u32, 0u32);
        let bytes = u32::try_from(buffer.len() * 8).unwrap_or(u32::MAX);
        // SAFETY: the buffer is writable for `bytes`; the counters and the
        // resume handle are writable; a null group lists every service.
        let ok = unsafe {
            EnumServicesStatusExW(
                manager.0,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_STATE_ALL,
                buffer.as_mut_ptr().cast(),
                bytes,
                &mut needed,
                &mut returned,
                &mut resume,
                null(),
            )
        };
        let more = if ok != 0 {
            false
        } else {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_MORE_DATA as i32) {
                return Err(error);
            }
            true
        };
        // SAFETY: the call wrote `returned` entries at the start of the
        // buffer; their strings point into the same buffer, read before
        // the next call.
        let entries = unsafe {
            std::slice::from_raw_parts(
                buffer.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(),
                returned as usize,
            )
        };
        for entry in entries {
            let status = entry.ServiceStatusProcess;
            services.push(ServiceInfo {
                // SAFETY: the SCM's strings, NUL-terminated, in the buffer.
                name: unsafe { wide(entry.lpServiceName) },
                // SAFETY: as above.
                description: unsafe { wide(entry.lpDisplayName) },
                state: state_of(status.dwCurrentState).to_owned(),
                pid: status.dwProcessId,
                ..ServiceInfo::default()
            });
        }
        if !more {
            break;
        }
        if returned == 0 {
            // Not even one entry fits: as large as the SCM asked.
            buffer.resize((needed as usize).div_ceil(8).max(buffer.len() * 2), 0);
        }
    }
    for service in &mut services {
        if let Some((start_type, account, delayed)) = config(&manager, &service.name) {
            service.start = start_of(start_type, delayed).to_owned();
            service.account = account;
        }
    }
    Ok(services)
}

/// A service's start type, account and delayed automatic start, or
/// `None` where the agent's account may not query them.
fn config(manager: &Handle, name: &str) -> Option<(u32, String, bool)> {
    let wide_name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: the manager is open and the name NUL-terminated.
    let service = unsafe { OpenServiceW(manager.0, wide_name.as_ptr(), SERVICE_QUERY_CONFIG) };
    if service.is_null() {
        return None;
    }
    let service = Handle(service);
    let mut needed = 0u32;
    // SAFETY: a null buffer of size 0 asks how large it must be.
    unsafe { QueryServiceConfigW(service.0, null_mut(), 0, &mut needed) };
    if needed == 0 {
        return None;
    }
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    let config = buffer.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
    let bytes = u32::try_from(buffer.len() * 8).ok()?;
    // SAFETY: the buffer is aligned and as large as the SCM asked.
    if unsafe { QueryServiceConfigW(service.0, config, bytes, &mut needed) } == 0 {
        return None;
    }
    // SAFETY: the call filled the structure; its strings are in `buffer`,
    // which lives until the end of this function.
    let (start_type, account) =
        unsafe { ((*config).dwStartType, wide((*config).lpServiceStartName)) };
    let mut delayed = SERVICE_DELAYED_AUTO_START_INFO::default();
    let size = std::mem::size_of::<SERVICE_DELAYED_AUTO_START_INFO>() as u32;
    // SAFETY: `delayed` is writable for `size` bytes.
    let ok = unsafe {
        QueryServiceConfig2W(
            service.0,
            SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
            (&mut delayed as *mut SERVICE_DELAYED_AUTO_START_INFO).cast(),
            size,
            &mut needed,
        )
    };
    Some((
        start_type,
        account,
        ok != 0 && delayed.fDelayedAutostart != 0,
    ))
}
