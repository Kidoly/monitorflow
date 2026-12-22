//! What runs on a Windows host (ADR-0231): [`SCRIPT`], built into the
//! agent and taking nothing from the server, lists the running services,
//! the listening TCP sockets and the fixed and network drives, read-only,
//! and prints one JSON document that [`parse`] reads on every platform.
//! Services come from the Service Control Manager (`Get-Service`), sockets
//! from the TCP tables .NET reads, drives from `Win32_LogicalDisk`: none
//! needs more than the agent's virtual account has.

use std::collections::BTreeMap;
use std::net::IpAddr;

use monitorflow_common::proto::v1::{
    DiscoveredMount, DiscoveredPort, DiscoveredWindowsService, DiscoveryReport,
};
use monitorflow_sensors::windows_service::service_name;
use serde_json::{Map, Value};

use super::{ports_of, MAX_MOUNTS, MAX_SERVICES};
use crate::inventory::windows::{list, text};

/// The script the agent runs with Windows PowerShell 5.1. A part that
/// cannot be read is left empty.
pub const SCRIPT: &str = r#"
$ErrorActionPreference = 'SilentlyContinue'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false
$services = @(Get-Service | Where-Object { $_.Status -eq 'Running' } | ForEach-Object {
  @{ name = "$($_.ServiceName)"; display_name = "$($_.DisplayName)"; type = [int]$_.ServiceType } })
$listeners = @()
try {
  $listeners = @([System.Net.NetworkInformation.IPGlobalProperties]::GetIPGlobalProperties().GetActiveTcpListeners() |
    ForEach-Object { @{ address = $_.Address.ToString(); port = $_.Port } })
} catch { }
$drives = @(Get-CimInstance Win32_LogicalDisk -Filter 'DriveType = 3 OR DriveType = 4' | ForEach-Object {
  @{ drive = "$($_.DeviceID)"; file_system = "$($_.FileSystem)"; network = ($_.DriveType -eq 4)
     provider = "$($_.ProviderName)" } })
$out = @{ services = $services; listeners = $listeners; drives = $drives }
[Console]::Out.Write((ConvertTo-Json -InputObject $out -Depth 4 -Compress))
"#;

/// Longest display name kept, in bytes; Windows allows 256 characters.
pub const MAX_DISPLAY_NAME: usize = 256;
/// `SERVICE_USERSERVICE_INSTANCE`: the copy of a per-user service started
/// for each signed-in user, like `CDPUserSvc_4d6c8`. It comes and goes
/// with sessions and no check watches it, so it is left out.
const USER_SERVICE_INSTANCE: u64 = 0x80;
/// Longest file system name kept, as the server takes it.
const MAX_FS_TYPE: usize = 32;
/// Longest host name of a network drive.
const MAX_HOST: usize = 253;

/// The script's JSON as a report; `None` when it is not the script's
/// document or lists no running service, which a working Windows host
/// always has, so a failed run does not read as everything stopped.
pub fn parse(json: &str) -> Option<DiscoveryReport> {
    let Ok(Value::Object(doc)) = serde_json::from_str::<Value>(json.trim_start_matches('\u{feff}'))
    else {
        return None;
    };
    let windows_services = services(&doc);
    if windows_services.is_empty() {
        return None;
    }
    Some(DiscoveryReport {
        collected_at_unix_ms: 0,
        scan_id: String::new(),
        services: Vec::new(),
        ports: listening(&doc),
        mounts: drives(&doc),
        windows_services,
        // The rules' files, sockets and commands are Linux's (ADR-0229).
        probes: None,
    })
}

/// Running services by key name, once each without case as Windows
/// compares them, at most [`MAX_SERVICES`]. A name the `windows_service`
/// check would refuse is left out.
fn services(doc: &Map<String, Value>) -> Vec<DiscoveredWindowsService> {
    let mut found: BTreeMap<String, DiscoveredWindowsService> = BTreeMap::new();
    for row in list(doc, "services") {
        let name = text(row, "name");
        if service_name(&name).is_err()
            || number(row, "type").is_some_and(|t| t & USER_SERVICE_INSTANCE != 0)
        {
            continue;
        }
        found
            .entry(name.to_ascii_lowercase())
            .or_insert_with(|| DiscoveredWindowsService {
                display_name: display_name(&text(row, "display_name")),
                name,
            });
    }
    found.into_values().take(MAX_SERVICES).collect()
}

/// `name` without control characters, cut to [`MAX_DISPLAY_NAME`] bytes
/// on a character boundary.
pub fn display_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > MAX_DISPLAY_NAME {
            break;
        }
        out.push(c);
    }
    out.trim_end().to_owned()
}

/// Listening ports, merged per port as on Linux.
fn listening(doc: &Map<String, Value>) -> Vec<DiscoveredPort> {
    let sockets = list(doc, "listeners").into_iter().filter_map(|row| {
        let port = u32::try_from(number(row, "port")?).ok()?;
        let address = text(row, "address");
        // A link-local IPv6 address carries its zone: `fe80::1%12`.
        let address = address.split('%').next()?.parse::<IpAddr>().ok()?;
        Some((address, port))
    });
    ports_of(sockets)
}

/// Fixed and network drives as mounts at `C:\`, sorted, at most
/// [`MAX_MOUNTS`]. A network drive names its file server, and is `smb`
/// unless Windows says NFS.
fn drives(doc: &Map<String, Value>) -> Vec<DiscoveredMount> {
    let mut found: BTreeMap<String, DiscoveredMount> = BTreeMap::new();
    for row in list(doc, "drives") {
        // `C:`, as Win32_LogicalDisk names it.
        let drive = text(row, "drive");
        let &[letter, b':'] = drive.as_bytes() else {
            continue;
        };
        if !letter.is_ascii_alphabetic() {
            continue;
        }
        let path = format!("{}:\\", letter.to_ascii_uppercase() as char);
        let file_system = text(row, "file_system").to_ascii_lowercase();
        let (fs_type, source_host) = if row.get("network") == Some(&Value::Bool(true)) {
            let Some(host) = unc_host(&text(row, "provider")) else {
                continue;
            };
            let fs_type = if file_system == "nfs" { "nfs" } else { "smb" };
            (fs_type.to_owned(), host)
        } else if valid_fs_type(&file_system) {
            (file_system, String::new())
        } else {
            // Not formatted, or a name the server would refuse.
            continue;
        };
        found.entry(path.clone()).or_insert(DiscoveredMount {
            path,
            fs_type,
            source_host,
        });
    }
    found.into_values().take(MAX_MOUNTS).collect()
}

fn valid_fs_type(fs_type: &str) -> bool {
    !fs_type.is_empty()
        && fs_type.len() <= MAX_FS_TYPE
        && fs_type
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._".contains(&b))
}

/// The file server of `\\nas\share`. `None` for anything else, like a
/// WebDAV folder (`\\host@SSL\DavWWWRoot`), whose host is not a name.
fn unc_host(provider: &str) -> Option<String> {
    let host = provider.strip_prefix(r"\\")?.split('\\').next()?;
    let ok = !host.is_empty()
        && host.len() <= MAX_HOST
        && !host.starts_with(['-', '.'])
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    ok.then(|| host.to_owned())
}

/// A number the script wrote, as a number or as text.
fn number(row: &Map<String, Value>, name: &str) -> Option<u64> {
    match row.get(name)? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Runs [`SCRIPT`]; `None` when it failed or listed nothing.
#[cfg(windows)]
pub async fn scan() -> Option<DiscoveryReport> {
    /// Longest the script may take: Windows PowerShell can take seconds
    /// to start on a busy host.
    const SCRIPT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

    let deadline = tokio::time::Instant::now() + SCRIPT_TIMEOUT;
    match monitorflow_sensors::powershell::run_script(SCRIPT, deadline, "the discovery script")
        .await
    {
        Ok(output) => {
            let report = parse(&output);
            if report.is_none() {
                tracing::debug!("the discovery script listed no running service; nothing reported");
            }
            report
        }
        Err(error) => {
            tracing::debug!(%error, "could not look at what runs here; nothing reported");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the script printed on a Windows Server with IIS and SQL
    /// Server Express, trimmed, with entries it must leave out.
    const FIXTURE: &str = r#"{"listeners":[{"port":135,"address":"0.0.0.0"},{"port":445,"address":"0.0.0.0"},{"port":1433,"address":"0.0.0.0"},{"port":1433,"address":"::"},{"port":139,"address":"192.0.2.10"},{"port":53,"address":"127.0.0.1"},{"port":53,"address":"192.0.2.10"},{"port":5432,"address":"::1"},{"port":8080,"address":"fe80::1%12"},{"port":0,"address":"0.0.0.0"},{"port":80,"address":"not an address"}],
"drives":[{"provider":"","network":false,"file_system":"NTFS","drive":"C:"},{"provider":"","network":false,"file_system":"ReFS","drive":"D:"},{"provider":"\\\\nas.example.com\\backup","network":true,"file_system":"NTFS","drive":"Z:"},{"provider":"","network":false,"file_system":"","drive":"E:"},{"provider":"\\\\files.example.com@SSL\\DavWWWRoot","network":true,"file_system":"","drive":"W:"},{"provider":"\\\\nfs.example.com\\export","network":true,"file_system":"NFS","drive":"Y:"},{"provider":"","network":false,"file_system":"NTFS","drive":"\\\\?\\Volume"}],
"services":[{"type":32,"display_name":"Windows Event Log","name":"EventLog"},{"type":16,"display_name":"World Wide Web Publishing Service","name":"W3SVC"},{"type":16,"display_name":"SQL Server (SQLEXPRESS)","name":"MSSQL$SQLEXPRESS"},{"type":224,"display_name":"Connected Devices Platform User Service_4d6c8","name":"CDPUserSvc_4d6c8"},{"type":16,"display_name":"Bad","name":"bad\\name"},{"type":32,"display_name":"Again","name":"eventlog"}]}"#;

    fn port(port: u32, loopback_only: bool, local: bool) -> DiscoveredPort {
        DiscoveredPort {
            port,
            loopback_only,
            local,
        }
    }

    fn mount(path: &str, fs_type: &str, host: &str) -> DiscoveredMount {
        DiscoveredMount {
            path: path.into(),
            fs_type: fs_type.into(),
            source_host: host.into(),
        }
    }

    #[test]
    fn the_script_output_is_read() {
        let report = parse(FIXTURE).expect("a report");
        let services: Vec<(&str, &str)> = report
            .windows_services
            .iter()
            .map(|s| (s.name.as_str(), s.display_name.as_str()))
            .collect();
        // Sorted and once each without case; the per-user copy and the
        // name with a backslash are left out.
        assert_eq!(
            services,
            [
                ("EventLog", "Windows Event Log"),
                ("MSSQL$SQLEXPRESS", "SQL Server (SQLEXPRESS)"),
                ("W3SVC", "World Wide Web Publishing Service"),
            ]
        );
        assert!(report.services.is_empty(), "systemd units are Linux's");
        assert_eq!(
            report.ports,
            [
                // On 127.0.0.1 and on an outside address.
                port(53, false, true),
                port(135, false, true),
                // On one outside address only.
                port(139, false, false),
                port(445, false, true),
                port(1433, false, true),
                port(5432, true, true),
                port(8080, false, false),
            ]
        );
        assert_eq!(
            report.mounts,
            [
                mount("C:\\", "ntfs", ""),
                mount("D:\\", "refs", ""),
                mount("Y:\\", "nfs", "nfs.example.com"),
                mount("Z:\\", "smb", "nas.example.com"),
            ]
        );
    }

    #[test]
    fn a_lone_object_is_read_as_a_list_of_one() {
        let report = parse(
            r#"{"services":{"name":"vmms","display_name":"Hyper-V Virtual Machine Management","type":"16"},
                "listeners":{"address":"::","port":"2179"},"drives":null}"#,
        )
        .expect("a report");
        assert_eq!(report.windows_services[0].name, "vmms");
        assert_eq!(report.ports, [port(2179, false, true)]);
        assert!(report.mounts.is_empty());
    }

    #[test]
    fn a_failed_run_gives_no_report() {
        assert_eq!(parse(""), None);
        assert_eq!(parse("Get-Service : Access denied"), None);
        assert_eq!(parse("[]"), None);
        // A Windows host always runs services.
        assert_eq!(
            parse(r#"{"services":[],"listeners":[{"address":"0.0.0.0","port":135}]}"#),
            None
        );
        // With the byte order mark Windows PowerShell may write.
        assert!(parse("\u{feff}{\"services\":[{\"name\":\"DNS\"}]}").is_some());
    }

    #[test]
    fn display_names_are_bounded_text() {
        assert_eq!(display_name("DNS\tServer\r\n"), "DNSServer");
        let long = "é".repeat(200);
        let cut = display_name(&long);
        assert_eq!(cut.len(), MAX_DISPLAY_NAME);
        assert!(cut.chars().all(|c| c == 'é'));
    }

    #[test]
    fn services_are_capped() {
        let rows: Vec<String> = (0..300)
            .map(|i| format!(r#"{{"name":"svc{i:03}","display_name":"","type":16}}"#))
            .collect();
        let report = parse(&format!(r#"{{"services":[{}]}}"#, rows.join(","))).expect("a report");
        assert_eq!(report.windows_services.len(), MAX_SERVICES);
        assert_eq!(report.windows_services[0].name, "svc000");
    }

    /// The script on the Windows runner of CI: it must start, read each
    /// part as the agent's account does and print what [`parse`] reads.
    #[cfg(windows)]
    #[tokio::test]
    async fn the_script_reports_this_host() {
        let report = scan().await.expect("a report");
        assert!(
            report
                .windows_services
                .iter()
                .any(|s| s.name.eq_ignore_ascii_case("EventLog")),
            "{report:?}"
        );
        // The RPC endpoint mapper listens on every Windows host.
        assert!(report.ports.iter().any(|p| p.port == 135), "{report:?}");
        assert!(report.mounts.iter().any(|m| m.path == "C:\\"), "{report:?}");
    }
}
