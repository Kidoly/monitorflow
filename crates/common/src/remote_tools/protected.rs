//! What the Processes and Services tabs never stop (ADR-0241): the agent
//! and its update service, and what ADR-0084's `forbidden.defender` rule
//! protects, Defender and the firewall. The central server refuses first;
//! the privileged side refuses again, whatever the command says.

/// Linux units: the agent, and the firewall.
pub const LINUX_SERVICES: &[&str] = &[
    "monitorflow-agent.service",
    "firewalld.service",
    "ufw.service",
    "nftables.service",
    "iptables.service",
    "ip6tables.service",
    "netfilter-persistent.service",
];

/// Windows services: the agent and its update service, Defender and the
/// firewall.
pub const WINDOWS_SERVICES: &[&str] = &[
    "MonitorFlowAgent",
    "MonitorFlowUpdate",
    "WinDefend",
    "WdNisSvc",
    "Sense",
    "SecurityHealthService",
    "wscsvc",
    "MDCoreSvc",
    "MpsSvc",
    "BFE",
];

/// Windows processes whose end stops the machine, also marked critical by
/// Windows itself.
pub const WINDOWS_CRITICAL: &[&str] = &[
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "services.exe",
    "lsass.exe",
    "winlogon.exe",
];

/// Whether `unit`, a systemd unit name, is protected.
pub fn linux_service(unit: &str) -> bool {
    LINUX_SERVICES.contains(&unit)
}

/// Whether the Windows service `name` is protected; Windows compares
/// service names without case.
pub fn windows_service(name: &str) -> bool {
    WINDOWS_SERVICES
        .iter()
        .any(|s| s.eq_ignore_ascii_case(name))
}

/// Whether the Windows image `name` (`lsass.exe`) is critical.
pub fn windows_critical(name: &str) -> bool {
    WINDOWS_CRITICAL
        .iter()
        .any(|s| s.eq_ignore_ascii_case(name))
}

/// Whether `action` on the service `name` is refused: stopping,
/// restarting or keeping from starting at boot a protected service.
/// Starting it and setting it to start at boot stay possible.
pub fn service_action(name: &str, action: &str, windows: bool) -> bool {
    super::service::action::stops(action)
        && if windows {
            windows_service(name)
        } else {
            linux_service(name)
        }
}

/// Process IDs never ended: on Linux the idle task, `init` and
/// `kthreadd`; on Windows the idle process and `System`.
pub fn process_id(pid: u32, windows: bool) -> bool {
    if windows {
        matches!(pid, 0 | 4)
    } else {
        matches!(pid, 0..=2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_defender_and_the_firewall_are_protected() {
        assert!(linux_service("monitorflow-agent.service"));
        assert!(linux_service("ufw.service"));
        assert!(!linux_service("nginx.service"));
        // A unit is named exactly: no prefix, no other suffix.
        assert!(!linux_service("monitorflow-agent"));
        assert!(windows_service("windefend"));
        assert!(windows_service("MonitorFlowUpdate"));
        assert!(!windows_service("Spooler"));
        assert!(windows_critical("LSASS.EXE"));
        assert!(!windows_critical("notepad.exe"));
        assert!(process_id(1, false) && process_id(2, false) && !process_id(4, false));
        assert!(process_id(4, true) && process_id(0, true) && !process_id(1, true));
    }

    #[test]
    fn protected_services_can_start_but_not_stop() {
        for action in ["stop", "restart", "disable"] {
            assert!(
                service_action("monitorflow-agent.service", action, false),
                "{action}"
            );
            assert!(service_action("MpsSvc", action, true), "{action}");
        }
        for action in ["start", "enable"] {
            assert!(
                !service_action("monitorflow-agent.service", action, false),
                "{action}"
            );
            assert!(!service_action("WinDefend", action, true), "{action}");
        }
        assert!(!service_action("nginx.service", "stop", false));
        // Each system's own list.
        assert!(!service_action("MpsSvc", "stop", false));
        assert!(!service_action("ufw.service", "stop", true));
    }
}
