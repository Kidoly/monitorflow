//! Changing a Windows service as LocalSystem (ADR-0241): the update
//! service's side of `service_change` on Windows.
//!
//! The agent, its update service, Defender and the firewall are never
//! stopped, restarted or set not to start at boot ([`protected`]).
//! `restart` stops the service, waits for it to stop, then starts it;
//! `enable` sets it to start automatically and `disable` to start by hand,
//! so it can still be started (setting it disabled is for the host's
//! administrator). Each waits for the service at most 90 seconds, then
//! answers what it was before and is after, for the audit log.

use std::time::{Duration, Instant};

use monitorflow_common::proto::v1::{tool_answer, ServiceChange, ToolAnswer, ToolChanged};
use monitorflow_common::remote_tools::service::action;
use monitorflow_common::remote_tools::{code, error, protected};
use windows_service::service::{Service, ServiceAccess, ServiceStartType, ServiceState};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_sys::Win32::System::Services::{
    ChangeServiceConfigW, SERVICE_AUTO_START, SERVICE_DEMAND_START, SERVICE_NO_CHANGE,
};

/// Longest a change waits for the service.
const CHANGE_TIMEOUT: Duration = Duration::from_secs(90);
/// The longest name the Service Control Manager takes.
const MAX_NAME: usize = 256;
/// Windows errors a change answers in its own words.
const ERROR_SERVICE_DOES_NOT_EXIST: i32 = 1060;
const ERROR_SERVICE_ALREADY_RUNNING: i32 = 1056;
const ERROR_SERVICE_NOT_ACTIVE: i32 = 1062;
const ERROR_ACCESS_DENIED: i32 = 5;

/// Why a request is refused before anything runs, or `None`.
pub fn refusal(request: &ServiceChange) -> Option<ToolAnswer> {
    let (name, act) = (request.name.as_str(), request.action.as_str());
    if !action::ALL.contains(&act) {
        return Some(error(
            code::INVALID,
            format!(
                "`{}` is not an action of the Services tab",
                act.escape_debug()
            ),
        ));
    }
    if name.is_empty() || name.len() > MAX_NAME || name.contains(['/', '\\']) {
        return Some(error(
            code::INVALID,
            format!(
                "`{}` is not the name of a Windows service",
                name.escape_debug()
            ),
        ));
    }
    if protected::service_action(name, act, true) {
        return Some(error(
            code::PROTECTED,
            format!(
                "{name} cannot be {} from the Services tab",
                action::done(act)
            ),
        ));
    }
    None
}

/// The Windows error behind `e`, if any.
fn os_code(e: &windows_service::Error) -> Option<i32> {
    match e {
        windows_service::Error::Winapi(io) => io.raw_os_error(),
        _ => None,
    }
}

/// `running, automatic`, for the audit log.
fn words(service: &Service) -> String {
    let state = match service.query_status().map(|s| s.current_state) {
        Ok(ServiceState::Running) => "running",
        Ok(ServiceState::Stopped) => "stopped",
        Ok(ServiceState::StartPending) => "starting",
        Ok(ServiceState::StopPending) => "stopping",
        Ok(_) => "paused",
        Err(_) => "unknown",
    };
    let start = match service.query_config().map(|c| c.start_type) {
        Ok(ServiceStartType::AutoStart) => "automatic",
        Ok(ServiceStartType::OnDemand) => "manual",
        Ok(ServiceStartType::Disabled) => "disabled",
        Ok(_) => "by the system",
        Err(_) => "unknown",
    };
    format!("{state}, {start}")
}

/// Waits until the service is `wanted`, at most until `deadline`.
fn wait(service: &Service, wanted: ServiceState, deadline: Instant) -> Result<(), String> {
    loop {
        let now = service
            .query_status()
            .map_err(|e| format!("cannot read the service's state: {e}"))?
            .current_state;
        if now == wanted {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "the service did not reach {wanted:?} in {} seconds",
                CHANGE_TIMEOUT.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn start(service: &Service, deadline: Instant) -> Result<(), String> {
    match service.start::<&str>(&[]) {
        Ok(()) => {}
        Err(e) if os_code(&e) == Some(ERROR_SERVICE_ALREADY_RUNNING) => return Ok(()),
        Err(e) => return Err(format!("cannot start it: {e}")),
    }
    wait(service, ServiceState::Running, deadline)
}

fn stop(service: &Service, deadline: Instant) -> Result<(), String> {
    match service.stop() {
        Ok(_) => {}
        Err(e) if os_code(&e) == Some(ERROR_SERVICE_NOT_ACTIVE) => return Ok(()),
        Err(e) => return Err(format!("cannot stop it: {e}")),
    }
    wait(service, ServiceState::Stopped, deadline)
}

/// Sets only the start type, everything else unchanged.
fn set_start(service: &Service, start_type: u32) -> Result<(), String> {
    // SAFETY: the handle is open with SERVICE_CHANGE_CONFIG; every other
    // field says SERVICE_NO_CHANGE or is null, which leaves it as it is.
    let ok = unsafe {
        ChangeServiceConfigW(
            service.raw_handle().cast(),
            SERVICE_NO_CHANGE,
            start_type,
            SERVICE_NO_CHANGE,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    if ok == 0 {
        return Err(format!(
            "cannot change when it starts: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

/// Runs the change `request` asks for, once [`refusal`] found nothing.
pub fn change(request: &ServiceChange) -> ToolAnswer {
    if let Some(refused) = refusal(request) {
        return refused;
    }
    let (name, act) = (request.name.as_str(), request.action.as_str());
    let manager = match ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
    {
        Ok(manager) => manager,
        Err(e) => {
            return error(
                code::FAILED,
                format!("cannot reach the Service Control Manager: {e}"),
            )
        }
    };
    let access = ServiceAccess::QUERY_STATUS
        | ServiceAccess::QUERY_CONFIG
        | ServiceAccess::START
        | ServiceAccess::STOP
        | ServiceAccess::CHANGE_CONFIG;
    let service = match manager.open_service(name, access) {
        Ok(service) => service,
        Err(e) if os_code(&e) == Some(ERROR_SERVICE_DOES_NOT_EXIST) => {
            return error(
                code::NOT_FOUND,
                format!("{name} does not exist on this server"),
            );
        }
        Err(e) if os_code(&e) == Some(ERROR_ACCESS_DENIED) => {
            return error(
                code::PERMISSION_DENIED,
                format!("{name} cannot be changed: {e}"),
            );
        }
        Err(e) => return error(code::FAILED, format!("cannot open {name}: {e}")),
    };
    let before = words(&service);
    let deadline = Instant::now() + CHANGE_TIMEOUT;
    let done = match act {
        action::START => start(&service, deadline),
        action::STOP => stop(&service, deadline),
        action::RESTART => stop(&service, deadline).and_then(|()| start(&service, deadline)),
        action::ENABLE => set_start(&service, SERVICE_AUTO_START),
        action::DISABLE => set_start(&service, SERVICE_DEMAND_START),
        _ => Err(format!("`{act}` is not an action of the Services tab")),
    };
    let after = words(&service);
    match done {
        Ok(()) => ToolAnswer {
            body: Some(tool_answer::Body::Changed(Box::new(ToolChanged {
                message: format!("{name} {}", action::done(act)),
                name: name.to_owned(),
                before,
                after,
                ..ToolChanged::default()
            }))),
        },
        Err(why) => error(code::FAILED, format!("{name}: {why}")),
    }
}
