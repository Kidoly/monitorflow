# ADR-0231: Windows agents report what runs

Date: 2026-12-21
Status: accepted; extends ADR-0134 (check recommendations) to Windows agents

## Context

Linux agents report what runs on their machine every 5 minutes (systemd services, listening TCP ports, data file systems), and the server turns it into recommended checks (ADR-0134). A Windows agent reported nothing: its server's page said that Windows agents do not report, and no Windows server got a recommendation. The inventory (ADR-0187) lists Windows services already, but every 4 hours, with every installed service whether it runs or not, and recommendations do not read it.

The Windows agent runs as the virtual account `NT SERVICE\MonitorFlowAgent`. It already runs PowerShell scripts built into it (the Hyper-V check, ADR-0156; the inventory, ADR-0187), never text from the server.

## Decision

**What a Windows agent reports.** Every 5 minutes, or as its site sets and when "Scan now" asks, as on Linux (ADR-0232), the agent runs one script built into it with Windows PowerShell 5.1, the way the inventory runs its own: the system's `powershell.exe`, an encoded command, the system's variables only, in a job object killed after 60 s. The script reads, read-only, what the virtual account may read:

- running services from the Service Control Manager (`Get-Service`), with their key name and display name. The copies Windows starts for each signed-in user (`SERVICE_USERSERVICE_INSTANCE`, like `CDPUserSvc_4d6c8`) are left out: they come and go with sessions, and no check watches them;
- listening TCP sockets from the system's TCP tables (`GetActiveTcpListeners` of .NET), merged per port as on Linux into "loopback only" and "a check on 127.0.0.1 reaches it";
- fixed and network drives (`Win32_LogicalDisk`), as mounts at their root (`C:\`) with the file system in lower case (`ntfs`, `refs`), as the disk check names them (ADR-0048). A network drive names its file server and is `smb`, or `nfs` when Windows says so. Volumes mounted only in a folder are left out, as the disk check leaves them out.

The script prints one JSON document. The agent reads it with code that runs and is tested on every platform: names the `windows_service` check would refuse are left out, display names are cut to 256 bytes without control characters, and the caps of ADR-0134 hold. A run that fails, times out or lists no running service, which a working Windows host always has, publishes nothing: a passing failure does not read as every service stopped, and the last report stands until the next good look. A "Scan now" that such a run was for counts as answered, so a script that keeps failing runs again at the interval, not 10 seconds later.

**Protocol.** Windows services go in a new field of `DiscoveryReport`, `windows_services = 6`, a message with `name` and `display_name`. `services` stays for systemd units, so a rule never takes one kind of name for the other. Ports and drives use the existing `ports` and `mounts`. A server older than this change stores the ports and drives and ignores the services; a relay older than ADR-0134 drops the report, as before.

**What the server keeps.** The server bounds Windows services like the rest of the report: at most 256, names in the charset of the `windows_service` check, once each without case as Windows compares them, display names of at most 256 bytes without control characters. A mount path may now be a Windows drive (`D:\`) besides an absolute Unix path. The services go into the same `server_discovery.report` document, as `windows_services`, written only when there are some: rows of Linux agents are unchanged and no migration is needed. A display name is text from the agent and is shown as text.

**Recommendations.** Rules apply to the systems they name (ADR-0229): those for Linux, the ones that recommend by a port alone included, say nothing on a Windows server. The server gives the rules a report's Windows services for a Windows server only. A rule names Windows services regardless of case, and a name ending in `$` matches every instance, as a unit name matches a systemd template: `MSSQL$` finds `MSSQL$SQLEXPRESS`, never `MSSQLSERVER`. The Windows rules, each a file in `crates/discovery-rules/rules`:

- `iis` (`W3SVC`): the service, ports 80 and 443 when they listen, and a website check of `http://127.0.0.1/` that passes on any answer below 500 without following redirects, so a site bound to a host name does not alert, while the 503 of a stopped application pool does.
- `mssql-windows` (`MSSQLSERVER`, the default instance): the service, port 1433, and the SQL Server check signed in as the agent's own account (`auth = "windows"`, no user, no password). A person creates its login; the rule's note says how.
- `mssql-instances` (`MSSQL$…`): the service of each named instance. A rule's checks are fixed, so it cannot put an instance's name in a SQL Server check; its note says how to add one.
- `hyperv` (`vmms`): the service and the Hyper-V check every 5 minutes (ADR-0156), whose group membership the note gives.
- `active-directory` (`NTDS`): the service, port 389 and the Windows Time service. Netlogon runs on every member of a domain, so it does not show a domain controller.
- `dns`, now for both systems: the `DNS` service on Windows (not `Dnscache`, the client every Windows runs) and port 53.

A network drive (`smb`) recommends a check of port 445 on its file server, as a CIFS share does on Linux.

## Consequences

- A Windows server's page says when its agent last looked, as a Linux server's does, and recommends checks for IIS, SQL Server, Hyper-V, Active Directory and DNS. An older Windows agent still reports nothing; the page says so, and the agent updates by itself.
- A Windows agent starts Windows PowerShell at each look, every 5 minutes by default, which costs more than the Linux agent's one `systemctl`. Native calls (`EnumServicesStatusExW`, `GetExtendedTcpTable`) would cost less and can replace the script later without changing the report.
- The agent's account sees only the drives mapped in its own session, so most hosts report no network drive.
- More Windows software is one rule file away, proposing checks of existing kinds only: `windows_service`, `port`, `mssql`, `hyperv`, `http`.
