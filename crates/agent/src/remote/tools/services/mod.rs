//! The Services tab's list (ADR-0241), read as the agent's account:
//! systemd's units on Linux ([`linux`]), the Service Control Manager on
//! Windows ([`windows`]).

#[cfg(target_os = "linux")]
pub mod change_linux;
#[cfg(windows)]
pub mod change_windows;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(test)]
mod tests;
#[cfg(windows)]
pub mod windows;

use monitorflow_common::proto::v1::{tool_answer, ServiceInfo, ServiceList, ToolAnswer};
use monitorflow_common::remote_tools::{code, error, MAX_SERVICES};

/// The list as the tab shows it: by name, without case, at most
/// [`MAX_SERVICES`].
pub fn finish(mut services: Vec<ServiceInfo>, account: String) -> ServiceList {
    services.sort_by_cached_key(|s| s.name.to_lowercase());
    let truncated = services.len() > MAX_SERVICES;
    services.truncate(MAX_SERVICES);
    ServiceList {
        services,
        truncated,
        account,
    }
}

/// Why a machine has no list.
#[derive(Debug, thiserror::Error)]
pub enum ListError {
    #[error("this server does not run systemd: the Services tab lists systemd's services")]
    NoSystemd,
    #[error("services are listed on Linux and Windows only")]
    Elsewhere,
    #[error("cannot list the services: {0}")]
    Io(#[from] std::io::Error),
}

/// This system's services now.
fn read(runtime: &tokio::runtime::Handle) -> Result<ServiceList, ListError> {
    #[cfg(target_os = "linux")]
    {
        if !std::path::Path::new("/run/systemd/system").exists() {
            return Err(ListError::NoSystemd);
        }
        let account = crate::remote::files::ops::account::current().name;
        Ok(finish(runtime.block_on(linux::list())?, account))
    }
    #[cfg(windows)]
    {
        let _ = runtime;
        Ok(finish(
            windows::list()?,
            r"NT SERVICE\MonitorFlowAgent".to_owned(),
        ))
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = runtime;
        Err(ListError::Elsewhere)
    }
}

/// The answer to the tab's list.
pub fn list(runtime: &tokio::runtime::Handle) -> ToolAnswer {
    match read(runtime) {
        Ok(list) => ToolAnswer {
            body: Some(tool_answer::Body::Services(list)),
        },
        Err(e @ (ListError::NoSystemd | ListError::Elsewhere)) => {
            error(code::UNSUPPORTED, e.to_string())
        }
        Err(e) => error(code::FAILED, e.to_string()),
    }
}
