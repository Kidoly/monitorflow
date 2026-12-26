//! REST API consumed by the web interface (architecture §9).
//!
//! The listener speaks plain HTTP and sits behind a TLS reverse proxy
//! (ADR-0006). Every route lives under `/api`, except the agent release
//! files under `/agent` (ADR-0054).
//!
//! # JSON conventions
//!
//! - Bodies are JSON objects; field names are `snake_case`.
//! - Timestamps are RFC 3339 strings in UTC, IDs are UUID strings.
//! - Errors use the HTTP status and a body `{"error": "<message>", "code":
//!   "<code>"}`. Messages are generic and never carry internal details;
//!   codes are stable (ADR-0101, [`ERROR_CODES`]).
//!
//! # Routes
//!
//! | Method | Path | Auth | Response |
//! | --- | --- | --- | --- |
//! | GET | `/api/health` | none | `{"status": "ok"}`: the process is up |
//! | GET | `/api/health/ready` | none | `{"status": "ready"}`, or 503 `{"status": "unavailable"}` when PostgreSQL is unreachable |
//! | POST | `/api/auth/login` | none | body `{"username", "password"}`; 200 [`Me`] and the session cookie, or 401; 429 `rate_limited` after 10 wrong attempts from one address or 20 on one account in 10 minutes, whether or not the account exists (ADR-0106) |
//! | POST | `/api/auth/logout` | session | 204, clears the cookie |
//! | GET | `/api/setup` | none | [`setup::Status`]: `{"pending"}`, true while no user exists (ADR-0071) |
//! | POST | `/api/setup` | setup link | body `{"token", "username", "password"}`; 200 [`Me`] and the session cookie; 400 for a bad username or password, 410 for a used, replaced or expired link, 409 once a user exists |
//! | GET | `/api/auth/me` | session | [`Me`]: `{"id", "username", "roles": [{"role", "customer_id", "site_id"}], "multi_customer", "multi_site"}`; `multi_customer` is whether the user sees more than one customer (ADR-0104), `multi_site` more than one site |
//! | GET | `/api/auth/providers` | none | [`sso_login::LoginProviders`]: the sign-in providers turned on, `{"providers": [{"id", "name", "kind"}]}`, for the login page (ADR-0145) |
//! | GET | `/api/auth/oidc/{id}/start` | none | 303 to the OpenID Connect provider, with state, nonce and the PKCE verifier sealed in a `SameSite=Lax` cookie for ten minutes; 303 to `/login/?sso=unavailable` or `provider_error` |
//! | GET | `/api/auth/oidc/callback` | the cookie of `start` | `code` and `state` from the provider; 303 to `/` with the session cookie, or to `/login/?sso=<reason>`: `expired`, `cancelled`, `unavailable`, `provider_error`, `no_group`, `username_taken`, `disabled`; audited |
//! | GET | `/api/identity-providers` | global administrator | [`identity_providers::ProviderList`]: the sign-in providers without secrets, the `redirect_uri` and how many `local_administrators` keep a password |
//! | POST | `/api/identity-providers` | global administrator | body [`identity_providers::ProviderRequest`]; 201 [`identity_providers::ProviderView`]; `enabled` tests it first, 400 with the reason; 409 for a name taken; audited |
//! | GET | `/api/identity-providers/{id}` | global administrator | [`identity_providers::ProviderView`] |
//! | PUT | `/api/identity-providers/{id}` | global administrator | body [`identity_providers::ProviderRequest`], an empty secret keeps the stored one for the same address; tested when on; turning it off ends its accounts' sessions; audited |
//! | DELETE | `/api/identity-providers/{id}` | global administrator | 204; its accounts stay without roles or a way to sign in; audited |
//! | POST | `/api/identity-providers/test` | global administrator | body [`identity_providers::TestRequest`]; 200 [`identity_providers::TestResult`] `{"ok", "error", "oidc", "ldap", "roles"}`; saves nothing |
//! | GET | `/api/identity-providers/{id}/groups` | global administrator | [`identity_providers::Mappings`]: which role each group gives, where |
//! | PUT | `/api/identity-providers/{id}/groups` | global administrator | body [`identity_providers::Mappings`], replacing them; the provider's accounts get their new roles at once, and those left without any lose their sessions; audited |
//! | GET | `/api/me/preferences` | session | [`preferences::Preferences`]: the signed-in person's own `{"theme", "language", "sidebar": {"collapsed", "hidden", "order"}}`, every key optional, `{}` when never saved (ADR-0137); never through an API key |
//! | PUT | `/api/me/preferences` | session | body [`preferences::Preferences`], replacing the stored one; 400 for an unknown key or value, a list over 64 items, an item identifier out of form or a body over 16 KiB. Not audited |
//! | POST | `/api/me/password` | session | body [`own_password::ChangeRequest`] `{"current_password", "new_password"}`; 204, the person's other sessions ended and this one kept; 400 for a short or unchanged new password or a wrong current one, 429 `rate_limited` within the sign-in limits; audited; never through an API key (ADR-0141) |
//! | GET | `/api/me/phones` | session | [`phones::Phones`]: the person's phones, `push_key` to subscribe with, and how long a phone's session lasts (ADR-0186); never through an API key |
//! | POST | `/api/me/phones` | session | body [`phones::AddPhone`] `{"name"}`; 201 [`phones::PhoneView`]: this browser is now a phone of the person, its session lasts 90 days (30 unused) and ends with the phone; 409 over 10 phones; audited `user.phone_add` |
//! | PUT | `/api/me/phones/{id}` | session | body [`phones::Rename`] `{"name"}`; audited `user.phone_rename` |
//! | DELETE | `/api/me/phones/{id}` | session | 204; the phone is signed out and gets no more notifications; audited `user.phone_remove` |
//! | PUT | `/api/me/phones/{id}/push` | session | body [`phones::PushRequest`], the browser's `PushSubscription.toJSON()`; only from that phone's own session; 400 for an endpoint that is not https on the internet; audited `user.phone_push_on` |
//! | DELETE | `/api/me/phones/{id}/push` | session | notifications off; audited `user.phone_push_off` |
//! | POST | `/api/me/phones/{id}/test` | session | [`phones::TestResult`] `{"ok", "error"}`; 429 beyond 6 tests a minute with the contact's |
//! | GET | `/api/servers` | any role | [`ServerList`], see below |
//! | GET | `/api/servers/summary` | any role | [`servers::ServerSummary`]: how many servers are critical, warning, acknowledged, silenced, offline and ok, out of `total`; `?site_id` or `?customer_id` narrows it (ADR-0130) |
//! | GET | `/api/servers/{id}` | read | [`ServerDetail`]: one listing row plus `certificate`, see below |
//! | GET | `/api/servers/{id}/sensors` | read | [`sensors::Effective`]: effective sensors, origins and drift |
//! | GET | `/api/servers/{id}/sensor_configs` | read | [`sensors::EntryList`] of the server's own rows |
//! | POST | `/api/servers/{id}/sensor_configs` | modify | body [`sensors::EntryRequest`]; 201 [`sensors::Entry`] |
//! | POST | `/api/servers/{id}/jmx/test` | modify | body [`jmx_test::JmxTestRequest`]; 200 [`jmx_test::JmxTested`]: a Jolokia's HTTPS certificate from the probe, and its reads when it is trusted (ADR-0183) |
//! | POST | `/api/devices` | modify | body [`devices::DeviceRequest`]; 201 [`servers::ServerView`]: a device, pinged from the site's default probe unless told otherwise; audited (ADR-0148) |
//! | PUT | `/api/devices/{id}` | modify | body [`devices::DeviceUpdate`]; 200 [`servers::ServerView`]; audited |
//! | GET | `/api/devices/templates` | read | [`devices::TemplateList`]: the kinds of SNMP devices, their checks and thresholds (ADR-0149) |
//! | POST | `/api/devices/detect` | modify | body [`devices::DetectRequest`]; 200 [`devices::Detected`]: what an address answers over SNMP, from its probe |
//! | GET, PUT, DELETE | `/api/devices/{id}/snmp` | read, modify | [`crate::snmp::View`] without secrets; body [`crate::snmp::CredentialsRequest`]; audited |
//! | GET | `/api/servers/{id}/virtualization` | read | [`virtualization::Virtualization`]: a vCenter, ESXi or Hyper-V source's hosts, clusters, virtual machines and datastores, and the virtual machine a server is (ADR-0156) |
//! | POST | `/api/servers/{id}/hyperv` | modify | 200 [`virtualization::HypervWatch`]: the `hyperv` check of a Windows server, with its alerts; audited |
//! | PUT | `/api/virtual-objects/{id}/server` | modify | body [`virtualization::LinkRequest`]; 200 [`virtualization::ObjectView`]: a virtual machine tied to a server by hand, to none, or back to matching; audited |
//! | POST | `/api/virtual-objects/{id}/install-agent` | admin | 201 [`servers::ServerView`]: a server waiting for its agent, named after the virtual machine and tied to it; audited |
//! | POST | `/api/devices/vmware/test` | modify | body [`devices::VmwareTestRequest`]; 200 [`devices::VmwareTested`]: what a vCenter or ESXi host answers, its certificate, and the login when it is trusted |
//! | GET, PUT, DELETE | `/api/devices/{id}/vmware` | read, modify | [`crate::vmware::View`] without the password; body [`crate::vmware::CredentialsRequest`]; audited |
//! | POST | `/api/devices/cloud/test` | modify | body [`devices::CloudTestRequest`]; 200 [`devices::CloudTested`]: whether an AWS account, Azure subscription or Google Cloud project signs in, its machines and metrics (ADR-0183) |
//! | GET, PUT, DELETE | `/api/devices/{id}/cloud` | read, modify | [`crate::cloud::View`] without the secret; body [`crate::cloud::CredentialsRequest`]; audited |
//! | GET, POST | `/api/devices/{id}/snmp-checks` | read, modify | [`snmp_checks::CheckList`]; body [`snmp_checks::CheckRequest`], 201 [`snmp_checks::CheckView`]: a custom SNMP check with its channels' limits (ADR-0157); audited |
//! | PUT, DELETE | `/api/devices/{id}/snmp-checks/{name}` | modify | the same body; [`snmp_checks::CheckView`]; 204; audited |
//! | GET, PUT, DELETE | `/api/devices/{id}/flow-exporter` | read, modify | [`flows::ExporterView`]; body [`flows::ExporterRequest`]: who receives its traffic flows (ADR-0184); audited |
//! | GET | `/api/devices/{id}/flows` | read | [`flows::FlowParams`]; [`crate::flows::query::FlowView`]: tops and chart of a period |
//! | POST | `/api/devices/{id}/snmp/read` | modify | body [`snmp_checks::ReadRequest`]; [`snmp_checks::ReadResult`]: Test and Browse from the device's probe |
//! | POST | `/api/devices/{id}/snmp/test` | modify | body [`snmp_checks::CheckRequest`]; [`snmp_checks::Tested`]: what each channel would write |
//! | GET | `/api/sites/{id}/probes` | read | [`devices::ProbeList`]: the central server and the site's relays, and the default |
//! | GET | `/api/sites/{id}/networks` | read | [`network_scans::NetworkList`]: the private IPv4 networks of the site's agents and devices, for a scan (ADR-0154) |
//! | GET, POST | `/api/network-scans` | read, modify | [`network_scans::ScanList`] (`?site_id=`); body [`network_scans::ScanRequest`], 201 [`network_scans::ScanView`], queued at once; audited (ADR-0154) |
//! | POST | `/api/network-scans/preview` | read | body [`network_scans::PreviewRequest`]; [`network_scans::Preview`]: addresses, tries and about how long a run takes, nothing saved |
//! | GET, PUT, DELETE | `/api/network-scans/{id}` | read, modify | [`network_scans::ScanView`]; body [`network_scans::ScanUpdate`]; 204; audited |
//! | POST | `/api/network-scans/{id}/run` | modify | 202 [`network_scans::RunView`]; 409 when one waits or runs; audited |
//! | GET | `/api/network-scans/{id}/runs` | read | [`network_scans::RunList`]: the latest 10 |
//! | GET | `/api/network-scans/{id}/results` | read | [`network_scans::Results`]: the latest finished run's addresses with their proposals |
//! | POST | `/api/network-scans/{id}/add` | modify | body [`network_scans::AddRequest`]; [`network_scans::AddResult`]: devices added from the proposals; audited |
//! | POST | `/api/network-scans/{id}/dismiss`, `/restore` | modify | body [`network_scans::AddressRequest`]; 204; audited |
//! | GET | `/api/servers/{id}/recommendations` | read | [`recommendations::RecommendationList`]: checks recommended from what the agent saw (ADR-0134) |
//! | POST | `/api/servers/{id}/recommendations/dismiss` | modify | body [`recommendations::KeyRequest`], a current recommendation; 204 |
//! | POST | `/api/servers/{id}/recommendations/restore` | modify | body [`recommendations::KeyRequest`], a dismissed one; 204 |
//! | POST | `/api/servers/{id}/recommendations/accept` | modify | body [`recommendation_accept::AcceptRequest`], current recommendations with changes to their checks; 201 [`recommendation_accept::AcceptResult`]: the checks and alerts added in one transaction; audited (ADR-0230) |
//! | GET | `/api/servers/{id}/ai-suggestions` | read | [`ai_suggestions::SuggestionList`]: whether people may ask the AI for check suggestions, whether an ask runs, and the suggestions waiting for a person (ADR-0239) |
//! | POST | `/api/servers/{id}/ai-suggestions` | modify | asks the AI for the checks the server lacks; 201 [`ai_suggestions::Asked`], replacing the suggestions still waiting; 409 while switched off, AI is off or an ask for the server runs; 400 in plain words when the AI fails; audited as `ai_check_suggestion.ask` |
//! | POST | `/api/servers/{id}/ai-suggestions/{suggestion}/accept` | modify | body [`ai_suggestions::accept::AcceptRequest`], a person's changes or `{}`; adds the suggestion's check and alert, checked again as if added by hand; 201 [`ai_suggestions::accept::Accepted`]; 404 when none waits with this ID; 409 when its name is taken; audited as `ai_check_suggestion.accept` |
//! | POST | `/api/servers/{id}/ai-suggestions/{suggestion}/refuse` | modify | refuses a suggestion waiting for a person, which the AI then sees as refused; 204; 404 when none waits with this ID; audited as `ai_check_suggestion.refuse` |
//! | GET | `/api/servers/{id}/website-checks` | read | [`website_checks::WebsiteChecks`]: each website check with its last status, time, final URL and certificate (ADR-0150) |
//! | GET | `/api/check-templates` | read | [`check_templates::CheckTemplates`]: what each ready-made application check measures and its default alerts (ADR-0183) |
//! | GET | `/api/checks/usage` | read | [`checks::UsageList`]: servers running each check, over the sites read, for the catalogue's "Most used" |
//! | GET | `/api/sites/{id}/sensors` | read | [`sensors::SiteEffective`]: built-in defaults overlaid with the site's rows |
//! | GET, PUT | `/api/sites/{id}/discovery-interval` | read, modify | body and answer [`discovery_settings::DiscoveryInterval`] `{"interval_s"}`, 60 to 86400: how often the site's agents look at what runs; audited (ADR-0232) |
//! | GET | `/api/servers/{id}/discovery` | read | [`discovery_settings::DiscoveryState`]: the interval, whether the agent takes it, the last "Scan now" |
//! | POST | `/api/servers/{id}/discovery/scan` | modify | 202 [`discovery_settings::DiscoveryState`]: the agent looks now; 409 when it cannot or is not connected; audited |
//! | PUT | `/api/sites/{id}/check-interval` | modify | body and answer [`check_interval::CheckInterval`] `{"interval_ms"}`, 10 s to 24 h or `null` for the built-in one: how often the site's built-in checks run; audited (ADR-0097) |
//! | GET | `/api/sites/{id}/sensor_configs` | read | [`sensors::EntryList`] of the site's rows |
//! | POST | `/api/sites/{id}/sensor_configs` | modify | body [`sensors::EntryRequest`]; 201 [`sensors::Entry`] |
//! | PUT | `/api/sensor_configs/{id}` | modify, or manage the tag of a tag's row | body [`sensors::EntryRequest`], replaces the row; 200 [`sensors::Entry`] |
//! | DELETE | `/api/sensor_configs/{id}` | modify, or manage the tag of a tag's row | 204 |
//! | GET | `/api/sites` | any role | [`sites::SiteList`]: `{"sites": [{"id", "name", "server_count", "online_count", "relay_count", "customer_id", "customer_name"}]}`, readable sites by name |
//! | GET | `/api/relays` | any role | [`relays::RelayList`], paginated like servers, see below |
//! | GET | `/api/relays/{id}` | read | [`relays::RelayDetail`]: a listing row plus `certificate` and attached `servers` |
//! | POST | `/api/servers/{id}/revoke`, `/api/relays/{id}/revoke` | customer administrator | body `{"reason"?}`; 200 [`revoke::Revoked`], 409 if already revoked |
//! | GET | `/api/tokens` | customer administrator | [`tokens::TokenList`]: enrollment tokens without secrets, see below |
//! | POST | `/api/tokens` | customer administrator | body [`tokens::CreateRequest`]; 201 [`tokens::CreatedToken`], the only time the token is returned |
//! | DELETE | `/api/tokens/{id}` | customer administrator | 204; 409 once used |
//! | GET | `/api/install-keys` | customer administrator | [`install_keys::KeyList`]: install keys without secrets and the hosts waiting for approval (ADR-0073) |
//! | POST | `/api/install-keys` | customer administrator | body [`install_keys::CreateRequest`]; 201 [`install_keys::CreatedKey`], the only time the key is returned; audited |
//! | DELETE | `/api/install-keys/{id}` | customer administrator | 204, the key enrolls no more hosts; 409 if already revoked; audited |
//! | POST | `/api/pending-hosts/{peer_id}/approve`, `/api/pending-hosts/{peer_id}/reject` | customer administrator | 204; reject revokes the host's certificates; 409 once decided; audited |
//! | GET | `/api/customers` | any role | [`customers::CustomerList`]: `{"customers": [{"id", "name", "site_count"}]}`, see below |
//! | POST | `/api/customers` | global administrator | body `{"name"}`; 201 [`customers::CustomerView`] |
//! | PUT | `/api/customers/{id}` | global administrator | body `{"name"}`; renames; [`customers::CustomerView`]; audited |
//! | POST | `/api/customers/{id}/sites` | customer administrator | body `{"name"}`; 201 [`sites::SiteView`] |
//! | GET | `/api/users` | global administrator | [`user_admin::UserList`]: `{"users": [{"id", "username", "state", "created_at", "roles", "link_expires_at"}]}`, see below |
//! | POST | `/api/users` | global administrator | body `{"username", "role", "customer_id"?, "site_id"?}`; 201 [`user_admin::Invited`] with the password link's `token` |
//! | DELETE | `/api/users/{id}` | global administrator | 204; 409 for oneself or the last administrator |
//! | POST | `/api/users/{id}/link` | global administrator | 201 [`user_admin::LinkView`], a new password link replacing the previous one; 409 while disabled |
//! | PUT | `/api/users/{id}/disabled` | global administrator | body `{"disabled"}`; [`user_admin::UserView`]; 409 for oneself or the last administrator |
//! | POST | `/api/users/{id}/roles` | global administrator | body `{"role", "customer_id"?, "site_id"?}`; grants; [`user_admin::UserView`] |
//! | DELETE | `/api/users/{id}/roles` | global administrator | the same body; revokes; [`user_admin::UserView`]; 409 for the last administrator |
//! | POST | `/api/password-link` | password link | body `{"token"}`; [`user_admin::LinkOwner`] `{"username", "invited"}`; 410 for a dead link |
//! | POST | `/api/password-link/use` | password link | body `{"token", "password"}`; 200 [`Me`] and the session cookie; 400 for a short password, 410 for a dead link |
//! | PUT | `/api/sites/{id}/agent-auto-update` | customer administrator | body `{"enabled": true, false or null}`; [`sites::SiteView`]; audited (ADR-0055) |
//! | PUT | `/api/sites/{id}/offline-alerts`, `/api/servers/{id}/offline-alerts`, `/api/relays/{id}/offline-alerts` | modify | body and answer `{"enabled": bool}`: offline incidents on or muted; audited (ADR-0072) |
//! | GET | `/api/silences` | any role | [`silences::SilenceList`]: active and upcoming silences of the user's scope, or with `server_id`, `relay_id` or `site_id` those covering it (ADR-0079) |
//! | POST | `/api/silences` | modify the scope | body [`silences::CreateRequest`], a customer or everything narrowed to a tag's servers or not (ADR-0240); 201 [`silences::SilenceView`]; audited |
//! | POST | `/api/silences/{id}/end` | modify the scope | 204: ended now, or called off before it started; 409 once over; audited |
//! | GET | `/api/maintenance-windows` | any role | `site_id` or `server_id`; [`maintenance_windows::WindowList`]: silences that come back, with their next windows (ADR-0151) |
//! | POST | `/api/maintenance-windows` | modify the site | body [`maintenance_windows::WindowRequest`]; 201 [`maintenance_windows::WindowView`]; audited |
//! | PUT | `/api/maintenance-windows/{id}` | modify the sites | the same body; [`maintenance_windows::WindowView`]; audited |
//! | DELETE | `/api/maintenance-windows/{id}` | modify the site | 204; the running window ends; audited |
//! | GET | `/api/snmp-lookups` | read a site of the customer | `customer_id`; [`snmp_library::LookupList`]: built-in lookups and the customers' own (ADR-0157) |
//! | POST | `/api/snmp-lookups` | modify the whole customer | body [`snmp_library::LookupRequest`]; 201 [`snmp_library::LookupView`]; 409 for a name in use; audited |
//! | GET, PUT, DELETE | `/api/snmp-lookups/{id}` | read; modify the whole customer | [`snmp_library::LookupView`]; built-in ones never change; 409 on DELETE while a check names it; audited |
//! | GET, POST | `/api/snmp-mibs` | read; modify the whole customer | [`snmp_library::MibList`]; body [`snmp_library::MibUpload`], 201 [`snmp_library::Uploaded`]; audited |
//! | DELETE | `/api/snmp-mibs/{id}` | modify the whole customer | 204; audited |
//! | GET | `/api/snmp-objects` | read a site of the customer | `q` or `oids`; [`snmp_library::ObjectList`]: names from the library and the MIBs |
//! | GET | `/api/business-services` | customer-wide grant | `customer_id`; [`business_services::ServiceList`] (ADR-0155) |
//! | POST | `/api/business-services` | modify the whole customer | body [`business_services::ServiceRequest`]; 201 [`business_services::ServiceView`]; 409 for a name in use; audited |
//! | PUT | `/api/business-services/{id}` | modify the whole customer | the same body; [`business_services::ServiceView`]; audited |
//! | DELETE | `/api/business-services/{id}` | modify the whole customer | 204; audited |
//! | GET | `/api/tags` | any role | `customer_id`; [`tags::TagList`]: global tags and those of the customers of readable sites (ADR-0240) |
//! | POST | `/api/tags` | global administrator for a global tag, administrator of the whole customer for its own | body [`tags::TagRequest`]; 201 [`tags::TagView`], put on the servers its rules match; 409 for a name in use; audited |
//! | GET | `/api/tags/{id}` | read | [`tags::TagView`]; its rules only for those who manage it |
//! | PUT | `/api/tags/{id}` | manage the tag | the same body, its customer kept; [`tags::TagView`]; audited |
//! | DELETE | `/api/tags/{id}` | manage the tag | 204; it comes off every server with its rules, checks and thresholds; 409 naming what follows it; audited |
//! | POST | `/api/tags/preview` | as for making the tag | body [`tag_rules::PreviewRequest`]; [`tag_rules::Preview`]: the readable servers the rules match now; nothing saved |
//! | GET | `/api/tags/{id}/sensor_configs` | read the tag | [`sensors::EntryList`] of the tag's rows, which its servers get over their site's |
//! | POST | `/api/tags/{id}/sensor_configs` | manage the tag | body [`sensors::EntryRequest`]; 201 [`sensors::Entry`]; checks of agents only |
//! | GET | `/api/tags/{id}/thresholds` | read the tag | [`thresholds::EntryList`] of the tag's rows |
//! | POST | `/api/tags/{id}/thresholds` | manage the tag | body [`thresholds::EntryRequest`]; 201 [`thresholds::Entry`] |
//! | GET | `/api/tags/{id}/sensors` | read the tag | [`sensors::TagEffective`]: built-in checks overlaid with the tag's rows |
//! | GET | `/api/tags/{id}/thresholds/effective` | read the tag | [`thresholds::TagEffective`]: built-in thresholds overlaid with the tag's rows |
//! | PUT | `/api/servers/{id}/tags` | modify | body [`server_tags::ServerTagsRequest`]; [`server_tags::ServerTagList`]: the tags put on it by hand, those of rules kept; audited as `server.tags` |
//! | GET | `/api/availability` | any role | `from`, `to`, `customer_id`, `tag_id` (ADR-0240); [`crate::availability::report::Report`] of what the user reads (ADR-0155) |
//! | GET, POST | `/api/report-schedules` | administrator of the whole customer, global for everything | body [`report_schedules::ScheduleRequest`]; [`report_schedules::ScheduleList`], 201 [`report_schedules::ScheduleView`]; audited (ADR-0155) |
//! | PUT, DELETE | `/api/report-schedules/{id}` | the same | the same body; [`report_schedules::ScheduleView`], 204; audited |
//! | POST | `/api/report-schedules/{id}/send` | the same | [`report_schedules::SentView`]: the latest period sent now; audited as `report.sent` |
//! | GET | `/api/availability/report` | any role | the same and `format` (`csv` or `pdf`), `language`, `time_zone`; the report as a file |
//! | GET | `/api/availability/uptime` | any role | `customer_id`, `tag_id`, `at`, `time_zone`; [`crate::availability::uptime::Uptime`]: 24 h, 7, 30 and 90 days and 90 daily bars (ADR-0180) |
//! | GET | `/api/dependencies` | any role | `server_id` or `relay_id`; [`dependencies::DependencyList`]: what is behind what (ADR-0152) |
//! | POST | `/api/dependencies` | modify every end's site | body [`dependencies::DependencyRequest`]: children behind one parent, all or none; 201 [`dependencies::DependencyList`]; 409 on a loop or a duplicate; audited |
//! | DELETE | `/api/dependencies/{id}` | modify both ends' sites | 204; audited |
//! | GET | `/api/servers/{id}/dependencies`, `/api/relays/{id}/dependencies` | any role | [`dependencies::PageView`]: parents with automatic ones, children, what is behind, suggestions, and why it is unreachable |
//! | POST | `/api/relays/{id}/update` | customer administrator | body [`relays::UpdateRequest`]; 202 with the relay command; 409 while one is in flight; audited (ADR-0055) |
//! | POST | `/api/relays/{id}/names` | customer administrator | body [`relays::ConfirmNames`]; 204; 409 if it is not waiting, or a name is the server's or another site's relay's; audited (ADR-0066) |
//! | GET | `/api/auto-update` | global administrator | [`auto_update::StatusView`]: settings and rollout progress (ADR-0055) |
//! | GET | `/api/auto-update/{kind}/peers` | global administrator | `state` (`up_to_date`, `waiting`, `pending` or `failed`), `site_id`, `limit`, `offset`; [`auto_update::PeerList`]: the agents or relays behind one total |
//! | GET | `/api/auto-update/{kind}/versions/peers` | global administrator | `version` (absent: not reported yet), `site_id`, `limit`, `offset`; [`auto_update_versions::VersionPeerList`]: the agents or relays on one version |
//! | GET | `/api/settings/auto-update` | global administrator | [`policy::Settings`](crate::auto_update::policy::Settings) as they apply (ADR-0055) |
//! | PUT | `/api/settings/auto-update` | global administrator | body [`auto_update::SettingsRequest`]; the settings; 409 against the configuration; audited |
//! | GET | `/api/settings/ai` | any session | [`ai::AiView`]: whether AI is on, its provider, whether a key is stored, the address, the model and Anthropic's models; never the key |
//! | PUT | `/api/settings/ai` | global administrator | body [`ai::SetRequest`]; 200 [`ai::AiView`]; 400 with the reason in plain words when the key or model fails its test; 409 while `[ai] enabled = true` in the configuration; audited, without the key |
//! | DELETE | `/api/settings/ai` | global administrator | forgets the key and turns AI off; 200 [`ai::AiView`]; 409 as above; audited |
//! | PUT | `/api/settings/ai/language` | global administrator | body [`ai::LanguageRequest`], `{"language": "fr"}` or `null` to follow the users' languages; 200 [`ai::AiView`]; allowed while the configuration sets AI; audited as `settings.ai_language` (ADR-0181) |
//! | PUT | `/api/settings/ai/check-suggestions` | global administrator | body [`ai::CheckSuggestionsRequest`], `{"enabled": true}`; 200 [`ai::AiView`]; whether people may ask the AI for the checks a server lacks, off by default; allowed while the configuration sets AI; audited as `settings.ai_check_suggestions` (ADR-0239) |
//! | POST | `/api/settings/ai/test` | global administrator | body [`ai::TestRequest`]; 200 [`notifications::TestResult`]; saves nothing |
//! | POST | `/api/settings/ai/models` | global administrator | body [`ai::TestRequest`] without `model`; 200 [`ai::ModelList`], the models the provider's server offers, or why it could not say |
//! | GET | `/api/settings/ai/subscription` | global administrator | 200 [`ai::SubscriptionView`]: whether Claude Code is installed and signed in on this central server, for a Claude plan (ADR-0222), and the command that does it |
//! | GET | `/api/settings/public-address` | customer administrator | [`public_address::PublicAddress`]: the address in install commands, the default, the certificate's names and whether it covers the address |
//! | PUT | `/api/settings/public-address` | global administrator | body [`public_address::SetRequest`]; 200 [`public_address::PublicAddress`]; audited |
//! | POST | `/api/auto-update/rollouts/{kind}/{version}/resume` | global administrator | resumes a halted rollout; audited |
//! | GET | `/api/mirrors` | global administrator | [`mirrors::MirrorList`], see below |
//! | POST | `/api/mirrors` | global administrator | body `{"distribution", "mode"?}`, an `id` of the catalog and `on_demand` (default) or `full`; 201 [`mirrors::MirrorList`] of the mirrors created; 409 when the mirror tools are not running, the disk is too small or it is already added |
//! | GET | `/api/mirrors/cache` | global administrator | [`mirrors::Cache`]: the storage cap of on-demand mirrors and what they use (ADR-0142) |
//! | PUT | `/api/mirrors/cache` | global administrator | body [`mirrors::SetCacheRequest`], `{"cap_bytes"}` or `null` for the default; 200 [`mirrors::Cache`]; audited `mirror.cache_cap` |
//! | GET | `/api/mirrors/catalog` | global administrator | [`mirrors::Catalog`]: the distributions with their size estimate, the free disk space and whether the mirror tools answer |
//! | GET | `/api/mirrors/{id}` | global administrator | [`mirrors::MirrorDetail`]: a listing item plus `snapshots`, each with why it stays, the last `runs`, and `used_by`, what keeps it from being deleted |
//! | PATCH | `/api/mirrors/{id}` | global administrator | body [`mirrors::UpdateRequest`], `{"mode"}`; 200 the listing item; 409 while it is being removed; audited `mirror.mode` (ADR-0142) |
//! | DELETE | `/api/mirrors/{id}` | global administrator | 202 with the listing item once the mirror is being deleted, in the background, until its detail answers 404; 409 saying what still uses it (ADR-0075) |
//! | POST | `/api/mirrors/{id}/sync` | global administrator | 202 [`mirrors::RunSummary`] of the started sync; 409 while busy |
//! | POST | `/api/mirrors/{id}/snapshots` | global administrator | body `{"name"?}`; 202 [`mirrors::RunSummary`]; 409 while busy or never synced |
//! | GET | `/api/repositories` | any role | [`repositories::List`]: the shared repositories and those of the customers the user sees (ADR-0238); `?customer_id=` narrows to one |
//! | POST | `/api/repositories` | administrator of the customer; global for `delivery` `mirror` | body [`repositories::CreateRequest`], a direct repository with its key and the fingerprint confirmed, or one a new mirror copies, shared by every customer; 201 [`repositories::View`]; 409 when its short name is taken; audited `repository.create` |
//! | POST | `/api/repositories/key` | an administrator | body [`repositories::KeyLookup`], a key pasted, a URL the central server downloads it from (public addresses only, except for global administrators) or a template, whose vendor's key it downloads; 200 [`repositories::KeyView`], its fingerprint and user IDs; changes nothing |
//! | GET | `/api/repositories/templates` | any role | [`repositories::TemplateList`]: vendors' repositories ready to fill, with the URL and suite for each distribution, components, key URL and fingerprint (ADR-0238) |
//! | GET | `/api/repositories/{id}` | sees its customer | [`repositories::View`]; never the login |
//! | PATCH | `/api/repositories/{id}` | administrator of its customer, global for a shared one | body [`repositories::UpdateRequest`]; 200 [`repositories::View`]; audited `repository.update` |
//! | DELETE | `/api/repositories/{id}` | administrator of its customer, global for a shared one | 204, its mirror removed in the background; 409 while the mirror is used; audited `repository.delete` |
//! | GET | `/api/servers/{id}/sources` | a role on the site | [`package_sources::SourcesStatus`]: where the server's packages come from, and why it cannot use a mirror; for Windows, where Windows Update takes its updates from (ADR-0086) |
//! | POST | `/api/servers/{id}/sources/use-mirror` | administrator of the customer | 201 with the command pointing the server at the mirrors of its distribution; 409 saying why not |
//! | GET | `/api/sites/{id}/sources` | a role on the site | [`package_sources::SiteSources`] |
//! | POST | `/api/sites/{id}/sources/use-mirror` | administrator of the customer | [`package_sources::SiteChange`]: the servers sent the change, those skipped and why |
//! | DELETE | `/api/sites/{id}/sources` | administrator of the customer | [`package_sources::SiteChange`], for `revert_sources` on the servers using a mirror |
//! | GET | `/api/incidents` | any role | [`incidents::IncidentList`], see below |
//! | GET | `/api/incidents/{id}` | read | [`incidents::IncidentDetail`]: the incident, its `events` and `threshold_now` |
//! | POST | `/api/incidents/acknowledge` | modify each incident's site | body [`incidents::AcknowledgeRequest`] `{"incident_ids"}`; 200 [`incidents::Acknowledged`]: those this request acknowledged; 404 when one is not readable, 403 when one is read-only; audited (ADR-0082) |
//! | POST | `/api/incidents/{id}/resolve` | modify the incident's site | body `{}`; 200 [`incidents::IncidentDetail`] as `GET` answers it, resolved by hand with a `resolved` event `{"reason": "manual", "by"}`; 409 `already_resolved`; audited as `incident.resolve` (ADR-0225) |
//! | GET | `/api/follow-up/policies` | any administrator | [`follow_up::PolicyList`]: the follow-ups of what the user administers, the default, and the schedules and channels a step may name |
//! | PUT | `/api/follow-up/policies` | administrator of the place | body [`follow_up::PolicyRequest`]: the steps of one place, creating or replacing its follow-up; 200 [`follow_up::PolicyView`]; 403 for a place the user does not manage; audited |
//! | DELETE | `/api/follow-up/policies/{id}` | administrator of the place | 204, the default applies again; 404 for one the user does not manage; audited |
//! | POST | `/api/acknowledge-link` | acknowledge link | body `{"token"}`; [`follow_up::LinkView`]: whose link and what it acknowledges; changes nothing; 410 for a dead link |
//! | POST | `/api/acknowledge-link/use` | acknowledge link | body `{"token"}`; 200 [`follow_up::LinkView`] after acknowledging as the link's person; 403 when they may acknowledge none of its incidents, 410 for a dead link; audited |
//! | GET | `/api/remediation/incidents` | any role | [`remediation_incidents::IncidentList`], see below |
//! | GET | `/api/remediation/incidents/{id}` | read | [`remediation_incidents::IncidentDetail`]: the incident, its `events` and `chain` |
//! | POST | `/api/remediation/incidents/{id}/messages` | approver | body `{"text"}`, 1 to 2000 characters; 201 the `message` event ([`crate::remediation::audit::StoredEvent`]): the AI reads it next, an escalated or failed incident reopens (ADR-0223); 409 when the incident or its alert is resolved, a later attempt exists, or AI is off |
//! | GET | `/api/remediation/approvals` | any role | [`approvals::PendingList`], see below |
//! | POST | `/api/remediation/approvals/{id}/approve` | approver, see below | body `{"command"?}`; 200 [`approvals::DecisionView`]; 409 once decided, past the deadline, or when the server refuses these commands (ADR-0076) |
//! | POST | `/api/remediation/approvals/{id}/reject` | approver | body `{"reason"}`; 200 [`approvals::DecisionView`]; 409 as for approve |
//! | GET | `/api/remediation/scripts` | any role | [`scripts::ScriptList`]: the script library (ADR-0189) |
//! | POST | `/api/remediation/scripts` | administrator of the customer, or of everything | body [`scripts::ScriptRequest`]; 201 [`scripts::ScriptDetail`] |
//! | GET, PUT, DELETE | `/api/remediation/scripts/{id}` | read; administrator to change | [`scripts::ScriptDetail`]; a new text makes a new version; 409 on delete while rules run it |
//! | POST | `/api/remediation/scripts/{id}/runs` | the script's `run_role` on every server's site | body [`scripts::RunRequest`]; 201 [`scripts::RunDetail`], waiting for approval unless the caller may approve its tier |
//! | GET | `/api/remediation/script-runs`, `/{id}` | reads every server of the run | [`scripts::RunList`], [`scripts::RunDetail`] with each server's output |
//! | POST | `/api/remediation/script-runs/{id}/approve`, `/reject`, `/cancel` | approver role of its tier; any approver; requester or approver | 200 [`scripts::RunDetail`]; 409 once decided |
//! | GET, POST | `/api/remediation/automation-rules` | read; administrator of the place | [`automation_rules::RuleList`]; body [`automation_rules::RuleRequest`], 201 |
//! | GET, PUT, DELETE | `/api/remediation/automation-rules/{id}` | read; administrator of the place | [`automation_rules::RuleDetail`] with its last firings |
//! | GET | `/api/remediation/events` | any role | [`remediation_events::EventList`], see below |
//! | GET | `/api/remediation/alerts/{id}` | read | [`remediation_runs::RunStatus`]: the alert's attempts and whether the user may start one now (ADR-0165) |
//! | POST | `/api/remediation/alerts/{id}/run` | approver | 201 [`remediation_runs::RunStarted`]: a new remediation of the open alert; 409 when the alert is resolved or has no agent, one is in progress, AI is off, or the server refuses AI commands |
//! | GET | `/api/servers/{id}/thresholds/effective` | read | [`thresholds::Effective`]: thresholds in force, muted ones and origins |
//! | GET | `/api/servers/{id}/thresholds` | read | [`thresholds::EntryList`] of the server's own rows |
//! | POST | `/api/servers/{id}/thresholds` | modify | body [`thresholds::EntryRequest`]; 201 [`thresholds::Entry`] |
//! | GET | `/api/sites/{id}/thresholds/effective` | read | [`thresholds::SiteEffective`]: built-in defaults overlaid with the site's rows |
//! | GET | `/api/sites/{id}/thresholds` | read | [`thresholds::EntryList`] of the site's rows |
//! | POST | `/api/sites/{id}/thresholds` | modify | body [`thresholds::EntryRequest`]; 201 [`thresholds::Entry`] |
//! | PUT | `/api/thresholds/{id}` | modify, or manage the tag of a tag's row | body [`thresholds::EntryRequest`], replaces the row; 200 [`thresholds::Entry`] |
//! | DELETE | `/api/thresholds/{id}` | modify, or manage the tag of a tag's row | 204 |
//! | POST | `/api/servers/{id}/thresholds/preview` | read | body [`threshold_preview::PreviewRequest`]; [`threshold_preview::ServerPreview`]: the rule replayed on the last days, nothing written (ADR-0153) |
//! | POST | `/api/sites/{id}/thresholds/preview` | read | body [`threshold_preview::PreviewRequest`]; [`threshold_preview::SitePreview`] over up to 20 servers |
//! | GET | `/api/servers/{id}/metrics` | read | [`metrics::MetricList`]: metric names and instances of the last day |
//! | GET | `/api/metrics/query` | read | [`metrics::QueryResult`], see below |
//! | GET | `/api/metrics/query_range` | read | [`metrics::QueryResult`], see below |
//! | GET | `/api/dashboards` | any role | [`dashboards::DashboardList`]: the user's own, its sites' and its customers' as a whole (ADR-0095) |
//! | POST | `/api/dashboards` | the owner, or modify the site or customer | body [`dashboards::DashboardRequest`]; 201 [`dashboards::DashboardView`]; panels may name only what the editor reads, within the sharing; thresholds within 0 to 1 for ratios and in the order values get worse, on save only (ADR-0221); audited |
//! | GET | `/api/dashboards/{id}` | see it | [`dashboards::DashboardView`] with its `spec` and `revision` |
//! | PUT | `/api/dashboards/{id}` | edit it, and the new sharing | body [`dashboards::DashboardRequest`] with `revision`; 409 when someone saved since; audited |
//! | DELETE | `/api/dashboards/{id}` | edit it | 204; audited |
//! | POST | `/api/dashboard-data` | any role | body [`dashboard_data::DataRequest`]; [`dashboard_data::DataResponse`]: every panel at once, for the servers the user reads within `within`; a failed panel has an `error` sentence |
//! | GET | `/api/dashboard-metrics` | any role | optional `site_id`, `customer_id`, `metric`; [`dashboard_data::Catalog`]: metrics reported in the last day, and the instances of `metric` |
//! | GET | `/api/dashboards/{id}/display-links` | link it | [`display::LinkList`]: the display links showing it, without secrets (ADR-0099) |
//! | POST | `/api/display-links` | link every dashboard named | body [`display::CreateRequest`]; 201 [`display::Created`] with the `url`, the only time its secret is shown; audited |
//! | DELETE | `/api/display-links/{id}` | its maker, or link one of its dashboards | 204, its screens stop at their next request; audited |
//! | GET | `/api/api-keys` | administrator | [`api_keys::KeyList`]: the keys the user could have made, without secrets (ADR-0101) |
//! | POST | `/api/api-keys` | administrator of the reach | body [`api_keys::CreateRequest`]; 201 [`api_keys::Created`] with the `secret`, shown this once; audited |
//! | DELETE | `/api/api-keys/{id}` | administrator of the reach | 204, the key stops at its next request; audited |
//! | POST | `/api/display/start` | display link | body `{"token"}`; [`display::ScreenView`] and a one-hour screen session cookie; 410 for a link turned off, expired or whose maker is disabled, 403 when its maker may show none of its dashboards, 429 over the limits |
//! | GET | `/api/display` | screen session | [`display::ScreenView`]; 401 once the session or link ends |
//! | POST | `/api/display/data` | screen session | body `{"dashboard_id"}`; [`dashboard_data::DataResponse`] of one of the link's dashboards, read as its maker with their roles of now |
//! | POST | `/api/display/map-background` | screen session | body `{"dashboard_id", "map_id"}`; the background image of a map that a panel of one of the link's dashboards shows (ADR-0185) |
//! | GET, POST | `/api/maps` | read, modify the place | [`maps::MapList`] (`?site_id=`, `?customer_id=`); body [`maps::MapRequest`], 201 [`maps::MapView`]; audited (ADR-0185) |
//! | GET, PUT, DELETE | `/api/maps/{id}` | read, modify the place | [`maps::MapView`]; body [`maps::MapRequest`] with `revision`, 409 when someone saved since; 204; audited |
//! | GET | `/api/maps/{id}/live` | read | [`maps::MapLive`]: its nodes and links with their states and traffic now, as the user may read them |
//! | GET, PUT, DELETE | `/api/maps/{id}/background` | read, modify the place | the image; body [`maps::BackgroundRequest`], 204; 204; audited |
//! | POST | `/api/maps/{id}/neighbors` | modify the place | [`maps::NeighborRead`]: reads the LLDP and CDP neighbours of its SNMP devices the user may change |
//! | GET | `/api/servers/{id}/logs` | read | [`logs::LogList`]: the server's system logs, newest first, see below |
//! | GET | `/api/servers/{id}/packages` | read | [`packages::PackageList`], see below |
//! | GET | `/api/servers/{id}/inventory` | read | [`inventory::ServerInventory`]: hardware and software inventory, warranty and asset facts (ADR-0187) |
//! | GET | `/api/servers/{id}/inventory/changes` | read | [`inventory::ChangeList`]: what changed in the inventory and packages, newest first, paginated |
//! | PUT | `/api/servers/{id}/warranty` | operator | body [`inventory::Warranty`]; both `null` removes it; audited |
//! | GET | `/api/inventory` | any role | [`inventory::SearchResult`]: the fleet search by kind, text and version, or `format=csv` |
//! | GET | `/api/servers/{id}/third-party` | read | [`third_party::List`]: third-party package managers and their apps (ADR-0138); `manager`, `pending`, paginated |
//! | GET | `/api/servers/{id}/update-exclusions` | read | [`update_exclusions::ServerView`]: the server's package exclusions and its site's (ADR-0237) |
//! | PUT | `/api/servers/{id}/update-exclusions` | administrator of the customer | body [`update_exclusions::Request`], the whole list; [`update_exclusions::ServerView`]; audited `server.update_exclusions` with what it added and removed |
//! | GET | `/api/sites/{id}/update-exclusions` | read | [`update_exclusions::SiteView`]: the site's package exclusions (ADR-0237) |
//! | PUT | `/api/sites/{id}/update-exclusions` | administrator of the customer | body [`update_exclusions::Request`], the whole list; [`update_exclusions::SiteView`]; audited `site.update_exclusions` with what it added and removed |
//! | GET | `/api/servers/{id}/repositories` | read | [`repository_assignments::ServerView`]: the server's package repositories and where each stands (ADR-0238) |
//! | POST | `/api/servers/{id}/repositories` | administrator of the customer | body [`repository_assignments::Request`]; 201 [`repository_assignments::ServerView`]; 409 saying why not; audited `repository.assign` |
//! | DELETE | `/api/servers/{id}/repositories/{repository_id}` | administrator of the customer | 204; audited `repository.unassign` |
//! | POST | `/api/servers/{id}/repositories/apply` | administrator of the customer | [`repository_assignments::ServerView`], what failed sent again |
//! | GET | `/api/sites/{id}/repositories` | read | [`repository_assignments::SiteView`]: the site's package repositories and where each stands (ADR-0238) |
//! | POST | `/api/sites/{id}/repositories` | administrator of the customer | body [`repository_assignments::Request`]; 201 [`repository_assignments::SiteView`]; 409 saying why not; audited `repository.assign` |
//! | DELETE | `/api/sites/{id}/repositories/{repository_id}` | administrator of the customer | 204; audited `repository.unassign` |
//! | POST | `/api/sites/{id}/repositories/apply` | administrator of the customer | [`repository_assignments::SiteView`], what failed sent again |
//! | GET | `/api/servers/{id}/commands` | read | [`commands::CommandList`], newest first, paginated |
//! | POST | `/api/servers/{id}/commands` | customer administrator | body [`commands::CreateRequest`]; 201 [`commands::CommandDetail`] |
//! | POST | `/api/servers/{id}/ai-commands` | site administrator | body `{"on": bool}`; 201 [`commands::CommandDetail`] of the `ai_commands` command; 409 saying why the agent would refuse; audited and notified (ADR-0098) |
//! | POST | `/api/sites/{id}/ai-commands` | site administrator | body `{"on": bool}`; [`package_sources::SiteChange`]: the servers switched, those skipped and why (ADR-0098) |
//! | POST | `/api/remediation/ai-commands` | administrator of a site | body `{"on": bool}`; [`package_sources::SiteChange`] for every server of every site the user administers (ADR-0173) |
//! | GET | `/api/commands/{id}` | read | [`commands::CommandDetail`]: the command and its output |
//! | GET | `/agent/{version}/{file}`, `/agent/latest/{file}` | none | A file of a cached agent release, for installs (ADR-0054); 404 with a plain-text reason |
//! | GET | `/api/settings/agent-install` | customer administrator | [`settings::AgentInstall`]: default install source, custom URL, what the configuration sets, the release `central` installs (ADR-0054) |
//! | PUT | `/api/settings/agent-install` | global administrator | body [`settings::AgentInstallRequest`]; 200 [`settings::AgentInstall`]; 409 against the configuration; audited |
//! | GET | `/api/settings/server` | global administrator | [`server_settings::ServerSettings`]: session lifetimes, the mirror address and retention, each with its default and whether the configuration locks it (ADR-0069) |
//! | PUT | `/api/settings/server` | global administrator | body [`server_settings::SetRequest`]; 200 [`server_settings::ServerSettings`]; 400 out of range; 409 against the configuration; audited |
//! | PUT | `/api/settings/retention` | global administrator | body [`server_settings::RetentionBody`]; 202 [`server_settings::ServerSettings`], the updater applies it; 409 without a running updater, during a change or against `.env`; audited |
//! | GET | `/api/agent-releases` | any role | [`commands::AgentReleases`]: cached agent versions and the latest (ADR-0053) |
//! | POST | `/api/agent-releases/import` | global administrator | multipart release files; 200 [`release_import::ImportResult`]; 400 when they do not verify; 409 during another import; audited (ADR-0061) |
//! | GET | `/api/plugins` | global administrator | [`plugins::PluginList`]: installed plugins, their signer, capabilities in words, places and uses (ADR-0103) |
//! | POST | `/api/plugins/inspect` | global administrator | the plugin file as the body; 200 [`plugins::Inspection`], what it is and asks for, stores nothing; 400 saying why it cannot be installed |
//! | POST | `/api/plugins?sha256=` | global administrator | the same file; 201 (200 for an update) [`plugins::PluginView`]; 400 when it is not the file inspected, is not newer or has another signer; audited (`plugin.install`, `plugin.update`) |
//! | PUT | `/api/plugins/{id}/places` | global administrator | body `{"places": [{"customer_id"?, "site_id"?}]}`, `{}` for everything; 200 [`plugins::PluginView`]; audited (`plugin.places`) |
//! | PUT | `/api/plugins/{id}/enabled` | global administrator | body `{"enabled"}`; 200 [`plugins::PluginView`]; audited (`plugin.enable`, `plugin.disable`) |
//! | DELETE | `/api/plugins/{id}` | global administrator | 204; 409 while a channel or check uses it; audited (`plugin.remove`) |
//! | GET | `/api/plugins/usable` | any role | [`plugins::UsableList`]: plugins turned on, with the places the user can see |
//! | GET | `/api/imports/sources` | any administrator | [`imports::SourceList`]: the tools an import reads (ADR-0146) |
//! | GET | `/api/imports` | any administrator | [`imports::RunList`]: the latest imports of the sites the user administers |
//! | POST | `/api/imports` | site administrator | body [`imports::PreviewRequest`], files or a connection whose token is never stored; 201 [`imports::RunView`], the preview; creates nothing else; audited |
//! | GET | `/api/imports/{id}` | site administrator | [`imports::RunView`] with its items |
//! | POST | `/api/imports/{id}/confirm` | site administrator | body [`imports::ConfirmRequest`]; 200 [`imports::RunView`]; 409 once confirmed or a day old; audited |
//! | POST | `/api/imports/{id}/undo` | site administrator | 200 [`imports::RunView`]; removes what it created, servers an agent took over kept; 409 unless confirmed; audited |
//! | GET | `/api/plugins/publishers` | global administrator | [`plugins::PublisherList`] |
//! | POST | `/api/plugins/publishers` | global administrator | body `{"name", "public_key"}`; 201 [`plugins::PublisherView`]; 409 for a key trusted already; audited (`plugin_publisher.add`) |
//! | DELETE | `/api/plugins/publishers/{id}` | global administrator | 204; 409 while a plugin it signed is installed; audited (`plugin_publisher.remove`) |
//! | POST | `/api/agent-releases/import-url` | global administrator | body [`release_import::UrlRequest`]; as above, from a directory of release files |
//! | GET | `/api/server-update` | global administrator | [`server_update::UpdateView`]: running version, updater, last update and any newer release the daily check saw (ADR-0056, ADR-0061) |
//! | POST | `/api/server-update/check` | global administrator | [`server_update::CheckResult`]: the latest release, verified, and what it changes |
//! | GET | `/api/server-update/history` | global administrator | `limit`; [`server_update::History`]: the server's updates, newest first (ADR-0172) |
//! | POST | `/api/server-update` | global administrator | body `{"version"}`; 202 `{"id"}`; 400 unless newer, 409 without a running updater or while busy; audited |
//! | PUT | `/api/server-update/automatic` | global administrator | body `{"enabled","time","time_zone"}`; [`server_update::AutomaticView`]: when the server installs new releases by itself (ADR-0246); 409 when turned on without an updater; audited `server.automatic_update` |
//! | GET | `/api/backups` | global administrator | [`backups::BackupsView`]: last backup, next one and the files kept (ADR-0058) |
//! | GET | `/api/audit-log/chain` | global administrator | [`crate::audit_chain::ChainReport`]: whether the audit log's hash chain is intact, or its first break; checked at most once a minute per central server (ADR-0236) |
//! | POST | `/api/backups` | global administrator | "Back up now"; 202 `{"id"}`; 409 without a running updater or while one runs; audited |
//! | GET | `/api/backups/{name}` | global administrator | the backup file as an attachment; audited |
//! | GET | `/api/license` | global administrator | [`license::LicenseView`]: the Enterprise license key and where it stands (ADR-0100) |
//! | PUT | `/api/license` | global administrator | `{"text"}`; installs a license key in place of any other; 400 with the reason when it does not verify or has expired; audited |
//! | DELETE | `/api/license` | global administrator | removes it; 204, 404 without one; central servers already added keep running; audited |
//! | DELETE | `/api/license/servers/{name}` | global administrator | frees the place of an added central server; 204, 404; audited |
//! | GET | `/api/campaigns` | customer role | [`campaigns::CampaignList`], newest first, paginated |
//! | POST | `/api/campaigns` | customer administrator | body [`campaigns::CreateRequest`]; 201 [`campaigns::CampaignDetail`] |
//! | GET | `/api/campaigns/{id}` | customer role | [`campaigns::CampaignDetail`]: the campaign, its waves and servers |
//! | PUT | `/api/campaigns/{id}` | customer administrator | body [`campaigns::CreateRequest`]; 200 [`campaigns::CampaignDetail`]; while a run is under way only the name, windows and threshold change, else 409; a finished campaign becomes a draft for its next run (ADR-0173) |
//! | DELETE | `/api/campaigns/{id}` | customer administrator | 204 for a draft or finished campaign; 409 otherwise or while commands are in flight |
//! | POST | `/api/campaigns/{id}/start`, `/pause`, `/resume`, `/stop` | customer administrator | 200 [`campaigns::CampaignDetail`]; 409 when the state does not allow it |
//! | POST | `/api/campaigns/{id}/relaunch` | customer administrator | body [`campaigns::RelaunchRequest`]; 200 [`campaigns::CampaignDetail`]: a finished campaign runs again, all its servers or the failed ones; 409 otherwise (ADR-0173) |
//! | GET | `/api/campaigns/{id}/runs` | customer role | [`campaigns::RunList`]: the campaign's past runs, newest first (ADR-0173) |
//! | GET | `/api/software` | any role | [`software::Catalog`]: the software catalogue, shared entries and those of visible customers; `?customer_id=` narrows (ADR-0188) |
//! | POST | `/api/software` | customer administrator, global for a shared entry | body [`software::EntryRequest`]; 201 [`software::Entry`]; 409 when the package is listed already |
//! | PUT, DELETE | `/api/software/{id}` | as POST | body [`software::EntryRequest`]; 200 [`software::Entry`], or 204 |
//! | POST | `/api/software/files` | customer administrator | body an MSI file; `?file_name=`; 201 [`software::SoftwareFile`]; 409 past 20 GiB in all (ADR-0188) |
//! | GET | `/api/remediation/rules` | customer role | [`remediation::RuleList`], see below |
//! | POST | `/api/remediation/rules` | customer administrator | body [`remediation::RuleRequest`]; 201 the stored rule |
//! | DELETE | `/api/remediation/rules/{id}` | customer administrator | 204 |
//! | GET | `/api/remediation/policies` | customer role | [`remediation::PolicyList`] |
//! | PUT | `/api/remediation/policies` | customer administrator | body [`remediation::PolicyRequest`]; 200 the stored policy |
//! | POST | `/api/remediation/classify` | customer role | body `{"customer_id", "site_id"?, "command"}`; 200 the decision |
//! | GET | `/api/servers/{id}/proxmox` | customer administrator | [`proxmox::ProxmoxView`], see below |
//! | PUT | `/api/servers/{id}/proxmox` | customer administrator | body [`proxmox::MappingRequest`]; 200 [`proxmox::ProxmoxView`] |
//! | DELETE | `/api/servers/{id}/proxmox` | customer administrator | 204; 404 without a mapping |
//! | GET | `/api/servers/{id}/proxmox/guests` | customer administrator | [`proxmox::GuestList`], see below |
//! | POST | `/api/servers/{id}/major-upgrade/preupgrade` | administrator of the customer | 201 with the `leapp_preupgrade` command: `leapp preupgrade` alone on a server of the RHEL family, its report in the server's progress (ADR-0182); 409 saying why not |
//! | GET | `/api/major-upgrades` | read | [`major_upgrades::MajorUpgradeList`]: per server, the next release, the checks before upgrading to it, the rollback and the last upgrade (ADR-0182); `customer_id`, `site_id`, `server_id` |
//! | GET | `/api/servers/{id}/rollback` | read | [`rollback::RollbackView`]: what a change gets first, a Proxmox, LVM or ZFS snapshot or why none, and the local snapshots with when they are deleted (ADR-0094) |
//! | GET | `/api/notifications/channels` | any administrator | [`notifications::ChannelList`]: the channels of what the user administers, without secrets, with `has_secret` and the last error (ADR-0060, ADR-0078) |
//! | POST | `/api/notifications/channels` | administrator of what it covers | body [`notifications::ChannelRequest`], narrowed to a tag's servers or not (ADR-0240); 201 [`notifications::ChannelView`]; 403 for anything else; audited |
//! | PUT | `/api/notifications/channels/{id}` | administrator of what it covers | body [`notifications::ChannelRequest`], an empty secret keeps the stored one unless the destination changes, an empty webhook URL keeps the stored one, whose path views never show (ADR-0123); 200 [`notifications::ChannelView`]; 404 for a channel the user does not manage, 403 for a coverage they do not; audited |
//! | DELETE | `/api/notifications/channels/{id}` | administrator of what it covers | 204; 404 for a channel the user does not manage; audited |
//! | POST | `/api/notifications/channels/{id}/test` | administrator of what it covers | sends a test now; 200 [`notifications::TestResult`] `{"ok", "error"}`; 404 for a channel the user does not manage |
//! | GET | `/api/integrations` | any administrator | [`integrations::EndpointList`]: the integration endpoints of what the user administers, without secrets, and every event one can ask for (ADR-0102) |
//! | POST | `/api/integrations` | administrator of what it covers | body [`integrations::EndpointRequest`]; 201 [`integrations::WithSecret`], the only time the secret is returned; `allow_private` needs a global administrator (403); audited |
//! | PUT | `/api/integrations/{id}` | administrator of what it covers | body [`integrations::EndpointRequest`], an empty URL keeps the stored one, whose path views never show (ADR-0123); 200 [`integrations::Updated`], with a new secret, this once, when the URL changed (the old one stops working); 404 for an endpoint the user does not manage, 403 for a coverage they do not; audited |
//! | DELETE | `/api/integrations/{id}` | administrator of what it covers | 204; audited |
//! | POST | `/api/integrations/{id}/state` | administrator of what it covers | body [`integrations::StateRequest`] `{"state": "on" or "paused"}`; 200 [`integrations::EndpointView`]; audited |
//! | POST | `/api/integrations/{id}/secret` | administrator of what it covers | a new secret; 200 [`integrations::WithSecret`]; audited |
//! | POST | `/api/integrations/{id}/test` | administrator of what it covers | sends a `test` event now; 200 [`integrations::TestResult`] `{"ok", "status", "error"}` |
//! | GET | `/api/integrations/{id}/deliveries` | administrator of what it covers | `?before=`; [`integrations::DeliveryList`], newest first |
//! | POST | `/api/integrations/{id}/replay` | administrator of what it covers | body [`integrations::ReplayRequest`], `event_id` or `from` and `to`; 200 [`integrations::ReplayResult`]; 404 for an event it does not want or cover; audited |
//! | GET | `/api/psa/connection` | global administrator | [`psa::ConnectionState`]: the PSA connection without its secret, or `null` (ADR-0164, ADR-0166) |
//! | PUT | `/api/psa/connection` | global administrator | body [`psa::ConnectionRequest`]; sets it up or changes it, an empty secret keeps the stored one for the same address; 200 [`psa::ConnectionView`]; audited |
//! | DELETE | `/api/psa/connection` | global administrator | 204, 404 when none; audited |
//! | POST | `/api/psa/connection/test` | global administrator | body [`psa::ConnectionRequest`], absent values from the stored connection; signs in and reads the agent, read-only; 200 [`psa::TestResult`] |
//! | GET | `/api/psa/clients` | global administrator | `?search=`; [`psa::RecordList`]: the PSA's active clients, read through the connection; 409 without a connection, 502 `psa_unavailable` with the PSA's words |
//! | GET | `/api/psa/clients/{id}/sites` | global administrator | [`psa::RecordList`]: that client's sites |
//! | GET | `/api/psa/site-links` | global administrator | [`psa::SiteLinkList`]: every site with the PSA client and site it is matched to |
//! | PUT | `/api/psa/site-links/{site_id}` | global administrator | body [`psa::SiteLinkRequest`]; checked with the PSA; 200 [`psa::SiteLink`]; audited |
//! | DELETE | `/api/psa/site-links/{site_id}` | global administrator | 204, 404 when not matched; audited |
//! | GET | `/api/psa/ticket-types` | global administrator | [`psa::RecordList`]: the PSA's ticket types for tickets |
//! | GET | `/api/psa/categories` | global administrator | [`psa::CategoryList`]: the PSA's first-level categories |
//! | GET | `/api/psa/statuses` | global administrator | [`psa::RecordList`]: the PSA's ticket statuses |
//! | PUT | `/api/psa/ticket-settings` | global administrator | body [`psa::TicketSettingsRequest`], checked against the PSA's lists; 200 [`psa::ConnectionView`]; audited |
//! | GET | `/api/psa/tickets` | global administrator | [`psa::TicketList`]: the latest tickets opened for incidents, closed, skipped, refused, held by a silence or ended in the PSA |
//! | GET | `/api/psa/priorities` | global administrator | `?ticket_type_id=`; [`psa::RecordList`]: the priorities of the ticket type's SLA (ADR-0191) |
//! | GET | `/api/psa/customer-links` | global administrator | [`psa_links::CustomerLinkList`]: every customer with the PSA client it is matched to |
//! | GET | `/api/psa/customer-links/suggestions` | global administrator | [`psa_links::SuggestionList`]: PSA clients whose name reads the same as an unmatched customer's |
//! | PUT | `/api/psa/customer-links/{customer_id}` | global administrator | body [`psa_links::CustomerLinkRequest`]; checked with the PSA; 200 [`psa_links::CustomerLink`]; audited |
//! | DELETE | `/api/psa/customer-links/{customer_id}` | global administrator | 204, 404 when not matched; audited |
//! | PUT | `/api/psa/default-client` | global administrator | body [`psa_links::DefaultClientRequest`]; the client of sites matched to nothing; 200 [`psa::ConnectionView`]; audited |
//! | GET | `/api/psa/asset-types` | global administrator | [`psa::RecordList`]: the PSA's asset types |
//! | GET | `/api/psa/asset-types/{id}/fields` | global administrator | [`psa::RecordList`]: that type's fields |
//! | GET | `/api/psa/asset-settings` | global administrator | [`psa_assets::AssetSettingsView`]: whether servers are synced as assets, and each family's type and fields |
//! | PUT | `/api/psa/asset-settings` | global administrator | body [`psa_assets::AssetSettingsRequest`], checked against the PSA's lists; 200 [`psa_assets::AssetSettingsView`]; audited |
//! | GET | `/api/psa/asset-links` | global administrator | [`psa_assets::AssetLinkList`]: servers and their PSA assets, proposed matches first |
//! | PUT | `/api/psa/asset-links/{server_id}` | global administrator | body [`psa_assets::AssetLinkRequest`]: confirms or chooses the asset, or asks for a new one; audited |
//! | DELETE | `/api/psa/asset-links/{server_id}` | global administrator | 204, 404 when none; forgets the asset in MonitorFlow only; audited |
//! | POST | `/api/psa/asset-links/sync` | global administrator | 200 [`psa_assets::SyncQueued`]: linked servers pushed again at the next passes |
//! | GET | `/api/wazuh/connection` | global administrator | [`wazuh::ConnectionState`]: the Wazuh connection without its passwords, or `null` (ADR-0247) |
//! | PUT | `/api/wazuh/connection` | global administrator | body [`wazuh::ConnectionRequest`]; sets it up or changes it, an empty password keeps the stored one for the same address; 200 [`wazuh::ConnectionView`]; audited |
//! | DELETE | `/api/wazuh/connection` | global administrator | 204, 404 when none; audited |
//! | POST | `/api/wazuh/connection/test` | global administrator | body [`wazuh::ConnectionRequest`], without `api` the stored connection; [`wazuh::TestResult`]: how each service answered and its certificate |
//! | GET | `/api/wazuh/servers` | read | [`wazuh_servers::ServerList`]: every readable server with an agent and what Wazuh says of it |
//! | GET | `/api/wazuh/agents` | global administrator | [`wazuh_servers::AgentList`]: Wazuh's agents and the servers they are on |
//! | PUT | `/api/wazuh/links/{server_id}` | global administrator | body [`wazuh_servers::LinkRequest`]: which agent is this server's, or none; 200 [`wazuh_servers::ServerView`]; audited |
//! | DELETE | `/api/wazuh/links/{server_id}` | global administrator | 204, 404 when no person had chosen; matches by name and address again; audited |
//! | POST | `/api/wazuh/links/confirm` | global administrator | body [`wazuh_servers::ConfirmRequest`]; [`wazuh_servers::Confirmed`]; audited |
//! | GET | `/api/servers/{id}/wazuh` | read | [`wazuh_servers::ServerState`]: the server's agent and counts |
//! | GET | `/api/servers/{id}/wazuh/vulnerabilities` | read | [`wazuh_servers::VulnerabilityList`], read from Wazuh; 409 without an agent, 502 when Wazuh fails |
//! | GET | `/api/servers/{id}/wazuh/alerts` | read | [`wazuh_servers::AlertList`], read from Wazuh; 409 without an agent, 502 when Wazuh fails |
//!
//! # Authentication
//!
//! Login sets a session cookie (`__Host-mf_session`, or `mf_session` when
//! `api_cookie_secure` is off) that is `HttpOnly` and `SameSite=Strict`.
//! Sessions live server-side (see [`session`]) and end on logout, after
//! `api_session_lifetime`, or after `api_session_idle_timeout` without a
//! request. A missing or dead session gives 401 `authentication required`.
//!
//! Every request other than GET, HEAD, OPTIONS and TRACE, login included,
//! must carry the header `X-MonitorFlow-CSRF: 1` and must not be marked
//! cross-site by `Sec-Fetch-Site`; otherwise 403.
//!
//! # Sign-in providers
//!
//! People may sign in through an OpenID Connect provider (authorization
//! code with PKCE) or an LDAP directory over LDAPS or StartTLS only
//! (ADR-0145, [`crate::sso`]). The login form tries a directory for its
//! accounts and for names no account has; a directory that took the
//! password while no mapped group gives access answers 403 `no_access`.
//! Accounts of a provider have no password, follow its groups, and are
//! never joined to an existing account by name. One global administrator
//! with a password always remains.
//!
//! # Public API
//!
//! `/api/v1/<path>` serves `/api/<path>` with the same handlers (see
//! [`v1`], ADR-0101), except sign-in, setup, password and acknowledge
//! links, screens and API keys, which are 404 there. It also takes
//! `Authorization: Bearer mfk_…`: an API key acting as its maker narrowed
//! to its reach, role and areas, without the CSRF header, limited to 600
//! requests a minute with `RateLimit-*` headers. `/api/<path>` never takes
//! keys. A key's write with `Idempotency-Key` runs once; the same request
//! again within 24 hours gets the first answer with `Idempotent-Replayed:
//! true` ([`idempotency`]).
//!
//! # Authorization
//!
//! Every role (viewer, operator, approver, administrator) can read the sites
//! it is granted on. A grant is global (`customer_id` and `site_id` null),
//! on one customer and every site it has, or on one site (ADR-0026). A user
//! without any role gets 403 on data routes. Grants are resolved to sites in
//! [`access`] only; handlers never inspect them.
//!
//! "read" routes need a role covering the site of the resource, "modify"
//! routes an operator role or above on it. A site or server outside the
//! user's sites is 404, as if it did not exist; one the user reads but may
//! not change is 403.
//!
//! # Customers
//!
//! Every site belongs to one customer; single-tenant installs only have
//! `default` (ADR-0026). `GET /api/customers` lists the customers of a
//! global grant, of customer grants and of readable sites; `site_count`
//! counts only the sites the user reads. Creating a customer needs a global
//! administrator role, creating a site under one an administrator role on
//! it (global or customer grant): a customer the user does not see is 404,
//! one it sees without that right 403. Names are 1 to 64 characters
//! without control characters or surrounding spaces; site names are unique
//! across customers. Duplicates are 409. Both are audited
//! (`customer.create`, `site.create`). Sites never move between customers
//! through the API.
//!
//! # Users
//!
//! Global administrators manage every account (ADR-0059). `state` is
//! `active`, `invited` (no password yet) or `disabled`. A password link,
//! `/welcome/#<token>`, is the invitation and the password reset: single
//! use, valid 7 days, one per user, and only returned when issued. Using
//! it sets the password, ends the user's sessions and signs it in. No
//! change may leave the server without an enabled global administrator who
//! has a password. All changes are audited (`user.create`,
//! `user.link_issued`, `user.grant`, `user.revoke`, `user.disable`,
//! `user.enable`, `user.remove`, `user.password_set`). People change their
//! own password with `POST /api/me/password` (ADR-0141), audited as
//! `user.password_set` with `via: self`, or `user.password_change_failed`.
//!
//! # Relays and enrollment tokens
//!
//! `GET /api/relays` lists the relays of readable sites by site name and
//! peer ID, with `limit` and `cursor` as for servers. Each item has `id`,
//! `peer_id`, `name`, site and customer, `created_at`, `revoked_at`, the
//! live `status`, `connected_at` and `last_heartbeat` of the relay's own
//! stream, `cert_not_after`, the `server_names` of its certificate,
//! `pending_names` and `pending_source` while it waits for an administrator
//! to confirm its names (ADR-0066),
//! `server_count` (servers whose latest connection came through it) and
//! `connected_agents` (streams it forwards now). The detail adds
//! `certificate` as for servers and `servers`: `[{"id", "peer_id",
//! "hostname", "status"}]`.
//!
//! Enrollment tokens (ADR-0007) need an administrator role on the site's
//! customer, global or by customer grant; a site grant is not enough
//! (ADR-0029). `POST /api/tokens` takes `{"role": "agent" | "relay",
//! "peer_id", "site_id", "ttl_s"?, "server_names"?}` (TTL 60 s to 7 days,
//! default one hour; names for relays only) and answers the stored token
//! plus `token`, `upstream_url` and `enroll_url` (at the public address),
//! `install` and `address`. The token string is never returned again. `GET /api/tokens` takes optional `state` (`pending`,
//! `used`, `expired`), `limit` (1 to 500, default 100) and `cursor`, and
//! lists newest first with `{"id", "role", "peer_id", "site_id",
//! "site_name", "customer_id", "customer_name", "server_names",
//! "created_by", "created_by_username", "created_at", "expires_at",
//! "used_at", "state"}`. `DELETE` removes an unused token, so enrollment
//! refuses it; the audit log keeps `enrollment_token.create` and
//! `enrollment_token.revoke`.
//!
//! Revoking a server or relay (ADR-0029) sets its `revoked_at`, revokes
//! every unexpired certificate of the peer with `reason` (`unspecified`,
//! `key_compromise`, `affiliation_changed`, `superseded` or
//! `cessation_of_operation`; default `unspecified`), publishes a new CRL
//! and closes its live streams, and a relay's forwarded ones, with
//! `PERMISSION_DENIED`. The answer is `{"revoked_at", "reason", "serials",
//! "closed_streams"}`. It is audited as `server.revoke` or `relay.revoke`.
//!
//! The interface calls this "Remove" (ADR-0062). The same call resolves
//! the peer's open incidents with the reason `revoked` and deletes its
//! unused tokens. The peer then leaves the lists and counts; `GET
//! /api/servers/{id}` and `GET /api/relays/{id}` still answer, and metrics
//! and incidents follow their retention. Enrolling the peer again in the
//! same site brings the row back with its history: a single-use token for
//! its ID, or an install key used by the same host name, audited as
//! `server.restore` or `relay.restore`. A token for an ID removed from
//! another site is 409.
//!
//! # Mirrors
//!
//! Package mirrors are global (ADR-0030), so every mirror route needs a
//! global administrator role; anyone else gets 403. A listing item is the
//! mirror (`id`, `name`, `family`, `upstream_url`, `distribution`,
//! `components`, `architectures`, `sync_interval_s`, `auto_snapshot`,
//! `created_at`, `deleting_at`, `delete_error`) plus `current_snapshot` (the newest published one's name,
//! served at `/<family>/<name>/current/` on the mirror listener) and
//! `last_run`. Snapshots have `id`, `name`, `state` (`creating`,
//! `published`, `failed`), `size_bytes`, `error`, `created_at` and
//! `published_at`; runs `id`, `kind` (`sync`, `snapshot`), `trigger`
//! (`schedule`, `manual`), `requested_by`, `state` (`running`,
//! `succeeded`, `failed`), `snapshot_id`, `error`, `started_at`,
//! `finished_at`, and in the detail `output`, the last 64 KiB of the
//! commands and what they printed. Starting a job answers at once with
//! the running run; poll the detail for its end. Requests are audited
//! (`mirror.sync`, `mirror.snapshot`, `mirror.delete`). The catalog's distributions are
//! added from the interface (ADR-0067), any other mirror with the CLI.
//!
//! # Sensor configuration
//!
//! Site, tag (ADR-0240) and server rows of `sensor_configs` (ADR-0016). A
//! body is `{"kind", "name"?, "instance"?, "interval_ms", "timeout_ms"?,
//! "params"?, "enabled"?}`: `name` defaults to the kind, `params` is a
//! flat object of strings, numbers and booleans. Rows are checked with the agent's rules
//! and sensor registry; an invalid one is 400 with `{"error"}` saying why,
//! a second row with the same name and instance for one owner 409. Every
//! change is audited (`sensor_config.create`, `.update`, `.delete`,
//! parameter names only) and bumps the revision, so agents get it at the
//! next poll. `interval_ms` is 10 s to 24 h (ADR-0097); the effective
//! views carry the interval of the built-in checks, `check_interval_ms`,
//! and whether the site sets it, `check_interval_origin`. A server's rows
//! win over its tags', the tags' over its site's; between two tags, the
//! higher priority wins, then the name first in alphabetical order. The
//! effective views name the tag a value comes from, `tag`, and the other
//! tags that set it, `also_set_by`.
//!
//! # Thresholds
//!
//! Site, tag (ADR-0240) and server rows of `thresholds` (ADR-0017), in
//! the layers of checks. A body is `{"metric", "instance"?, "comparison",
//! "warning"?, "critical"?, "duration_s"?, "hysteresis"?, "enabled"?}`: `metric` is `monitorflow_` and a sensor
//! metric name, a null or absent `instance` covers every instance,
//! `comparison` is `>`, `>=`, `<` or `<=`. An enabled row needs a warning
//! or a critical value, critical on the alarm side of warning; `duration_s`
//! is 0 to 86400 and `hysteresis` 0 or more. A disabled row mutes the same
//! metric and instance of the layers below, built-in defaults included.
//! Invalid rows are 400 saying why, a second row with the same metric and
//! instance for one owner 409. Changes are audited (`threshold.create`,
//! `.update`, `.delete`) and bump the revision, so the engine reloads them
//! at its next poll. The API never writes incidents or alert states.
//!
//! # Incidents
//!
//! The threshold engine owns incidents and their events
//! (ADR-0019), and the offline rule those with `metric` `offline`, where a
//! relay's has `relay_id` set, `server_id` null and the relay's name as
//! `hostname` (ADR-0072). `GET /api/incidents` takes optional `state` (`open`,
//! `resolved`), `severity` (`warning`, `critical`), `server_id`,
//! `site_id`, `from` and `to` (RFC 3339; incidents active at some point of
//! the range), `group` (the incidents one notification told together, from
//! its link; ADR-0080), `limit` (1 to 500, default 100) and `cursor`. The
//! detail adds `notification_groups`, `{"id", "incidents", "created_at"}`
//! of each such notification that told this one, and `threshold_now`: the
//! rule the engine judges the series with now, in the shape of `threshold`
//! (the copy taken when it opened), `null` when none does (ADR-0226). An
//! open incident's `reason` there names its limits. Open incidents
//! come first, then newest `opened_at` first; `next_cursor` works as for
//! servers. Unknown parameters and bad values are 400. A server or site
//! outside the user's scope gives an empty list, an incident outside it 404.
//!
//! The API changes incidents in two ways: operators and above acknowledge
//! them, saying they are on it (ADR-0082), and resolve an open one by
//! hand, which the engine treats as resolved by itself (ADR-0225). Each incident carries
//! `acknowledged_by`, `acknowledged_at` and `can_acknowledge`; the detail
//! adds `acknowledged_via` (`page` or `link`) and `follow_up`: who is told
//! next if nobody acknowledges (`state` `waiting`, `silenced` or
//! `stopped`, `step`, `steps`, `next_at`, `next`, `stop_reason`, `policy`).
//! The timeline adds `acknowledged` and `followed_up`.
//!
//! # Remediation incidents
//!
//! Read-only: the AI remediation loop owns them (ADR-0042), except that
//! an approver may open a new attempt on an open alert with
//! `POST /api/remediation/alerts/{id}/run` (ADR-0165), and write to the AI
//! on an incident with `POST /api/remediation/incidents/{id}/messages`
//! (ADR-0223). An alert can have several, one per attempt, the latest
//! first.
//! `GET /api/remediation/incidents` takes optional `state` (`open`,
//! `running`, `awaiting_approval`, `resolved`, `escalated`, `failed`),
//! `customer_id`, `site_id`, `server_id`, `alert_incident_id`, `limit` (1
//! to 500, default 100) and `cursor`, newest `opened_at` first. An item is
//! `{"id", "customer_id", "customer_name", "site_id", "site_name",
//! "server_id", "hostname", "alert_incident_id", "metric", "instance",
//! "state", "opened_at", "closed_at", "max_commands", "max_duration_s",
//! "event_count"}`. The detail adds `events`: `[{"seq", "kind",
//! "actor_kind", "actor_id", "payload", "created_at", "prev_hash",
//! "hash"}]` by `seq`, hashes in hex, and `chain`: `{"valid", "events",
//! "broken_at", "reason", "head_hash"}`, recomputed on every request.
//! Scoping is as for incidents.
//!
//! `POST /api/remediation/incidents/{id}/messages` takes `{"text"}`,
//! trimmed, 1 to 2000 characters, and appends a `message` event by the
//! user, `{"text", "username"}` with the text redacted, which 201 answers
//! with (ADR-0223). The AI reads it at its next step; an `escalated` or
//! `failed` incident goes back to `open` with a `state_change` by the
//! user, and the command and duration limits count again from the
//! message. It needs an approver or administrator role on the server's
//! site, 403 for another role and 404 outside the user's sites, and is
//! 409 when the incident or its alert is resolved, a later attempt of the
//! alert exists, or AI is off. Audited as `remediation.message`.
//!
//! # Approval queue
//!
//! Commands the risk rules parked for a human (ADR-0043, ADR-0045).
//! `GET /api/remediation/approvals` takes optional `customer_id`,
//! `site_id` and `server_id` and lists up to 500 pending commands of
//! readable sites, nearest `deadline` first. An item is `{"id",
//! "incident_id", "customer_id", "customer_name", "site_id", "site_name",
//! "server_id", "hostname", "alert_incident_id", "metric", "instance",
//! "command", "diagnosis", "reasoning", "tier", "rule", "reason",
//! "commands_run", "max_commands", "opened_at", "proposed_at",
//! "deadline", "can_approve", "can_reject", "snapshots": {"available",
//! "reason"}}`; `diagnosis` and `reasoning` are the AI's untrusted text.
//! Approving a `low_impact` command needs an approver or administrator
//! role covering the server's site, a `high_impact` one an administrator
//! role; rejecting needs an approver role or above whatever the tier.
//! `approve` takes `{}` or `{"command"}` to run an edited command, which
//! the rules classify again: forbidden is 400, and the role needed is
//! that of the higher tier of the two. `reject` takes `{"reason"}`, 1 to
//! 1000 characters, which the AI gets back. A decision appends `edit`
//! and `approval`, or `rejection`, and a `state_change` to the incident's
//! chain, and the loop resumes on its own. It is 409 when the command was
//! already decided, the incident no longer waits for approval, or its
//! deadline passed. Decisions are audited (`remediation.approve`,
//! `remediation.reject`). A pending command outside the user's sites is
//! 404, one it reads without the role 403.
//!
//! `GET /api/remediation/events` is the remediation audit log: the events
//! of the incidents of readable sites, newest first, filtered by optional
//! `customer_id`, `site_id`, `server_id`, `incident_id`, `kind`,
//! `actor_kind` (`user`, `system`, `ai`, `peer`), `actor_id`, `from` and
//! `to` (RFC 3339, `from` included), with `limit` (1 to 500, default 100)
//! and `cursor`. An item is an incident event (`incident_id`, `seq`,
//! `kind`, `actor_kind`, `actor_id`, `actor_name`, `payload`,
//! `created_at`, `hash`) with its incident's customer, site, server,
//! `metric` and `instance`. `payload` leaves out `context.rendered` and
//! command `stdout`/`stderr`; the incident detail has them and verifies
//! the chain. The `escalation` or `note` that closes an incident holds
//! `from` and `to` in place of a `state_change`, and a stable `code` with
//! `detail` and `limit` next to its English `reason` or `text`
//! (ADR-0144).
//!
//! # Commands and packages
//!
//! Commands for agents (ADR-0031). `POST /api/servers/{id}/commands` takes
//! `{"kind": "apply_updates", "packages"?, "security_only"?,
//! "allow_reboot"?, "ttl_s"?}`: `packages` empty or absent upgrades
//! everything, names are letters, digits and `.+_:-` not starting with
//! `-`, and for a Windows server KB numbers (`KB5034441`) or update IDs
//! (ADR-0049); `ttl_s` (60 s to 7 days, default one hour) is how long the agent
//! may still start it. It needs an administrator role on the server's
//! customer, as revocation does (ADR-0029); a revoked server is 409, and
//! so is one with `package_updates` false (ADR-0063). The command is queued, sent as soon as the agent is connected and has no
//! other command in flight, and audited as `command.create`. A command is
//! `{"id", "server_id", "kind", "parameters", "state", "issued_at",
//! "expires_at", "sent_at", "started_at", "finished_at", "exit_code",
//! "error", "requested_by", "campaign_id"}`; `state` is `queued`, `sent`,
//! `running`, `succeeded`, `failed`, `expired` or `cancelled`. The detail
//! adds `stdout` and `stderr`, the last 64 KiB of each. Listings take
//! `limit` (1 to 500, default 100) and `cursor`.
//!
//! `GET /api/servers/{id}/packages` returns `{"reboot_required",
//! "reported_at", "packages": [{"name", "arch", "version",
//! "upgradable_version", "title", "classification", "severity",
//! "size_bytes", "reboot_required", "held", "excluded"}], "next_cursor"}` from the latest
//! report, by name and architecture; the four fields after
//! `upgradable_version` are `null` and `reboot_required` false except for
//! Windows updates (ADR-0049); `upgradable=true` keeps packages with an upgrade,
//! `limit` is 1 to 5000 (default 500). `reboot_required` and
//! `reported_at` are `null` until the agent reported. `held`: the host
//! holds the package; `excluded`: an exclusion of the server or its site
//! leaves it alone (ADR-0237).
//!
//! # Campaigns
//!
//! Update campaigns (ADR-0033, which documents the JSON). A campaign
//! belongs to one customer; reading it needs a role on that customer as a
//! whole (global or customer grant), creating and acting an administrator
//! role on it. Another customer's campaign is 404, one the user reads
//! without administering it 403. Targets are `server_ids` and/or the
//! unrevoked servers of `site_id`, all of the customer (others are 400
//! `unknown server`), frozen into `waves` at creation. Listings take
//! `customer_id`, `state`, `limit` (1 to 500, default 100) and `cursor`.
//! Actions answer 409 `cannot <action> a campaign that is <state>` when
//! the state does not allow them. A campaign is edited (`PUT`, the whole
//! request again) until its first batch is queued, and deleted as a draft
//! or once finished (ADR-0179). Everything is audited (`campaign.*`).
//!
//! # Remediation rules
//!
//! Administrator rules of the risk classifier (ADR-0041), per customer
//! and optionally per site, with the same access rules as campaigns. A
//! rule is `{"id", "customer_id", "site_id", "kind", "pattern", "tier",
//! "description", "created_by", "created_at"}`: `kind` `allow` (commands
//! no built-in rule knows that match `pattern` as a whole get `tier`,
//! `read_only` or `low_impact`), `deny` (commands containing a match
//! anywhere are forbidden) or `cache_dir` (`pattern` is a directory that
//! `find <dir> -mindepth 1 -delete` may clear as a low-impact change).
//! Patterns are words where `*` and `?` glob within a word and `**`
//! spans words. Invalid rules are 400 saying why, a site of another
//! customer 400 `unknown site`, duplicates 409. Listings take
//! `customer_id` and `site_id`. A policy is `{"customer_id", "site_id",
//! "low_impact_auto", "updated_by", "updated_at"}`; a site row overrides
//! the customer row, and without either low-impact commands need
//! approval. `POST /api/remediation/classify` answers `{"tier", "rule":
//! {"source": "builtin", "id"} | {"source": "configured", "id"},
//! "reason"}` without storing the command. Changes are audited
//! (`remediation_rule.create`, `.delete`, `remediation_policy.update`).
//!
//! # Proxmox VM mappings
//!
//! The Proxmox VE VM or container of a server, snapshotted before
//! change-tier commands (ADR-0044, ADR-0093), with the same access rules
//! as revocation. The view is `{"server_id", "mapping": null |
//! {"cluster", "node", "vmid", "kind", "updated_by", "updated_at",
//! "checked_at", "cannot_snapshot", "left_out"}, "snapshots":
//! {"available", "reason", "kind", "detail", "left_out"}, "clusters"}`;
//! `available` needs `[proxmox]` enabled, a mapping, its cluster
//! configured and Proxmox not refusing snapshots of the guest, else
//! `reason` is `disabled`, `not_mapped`, `unknown_cluster` or
//! `cannot_snapshot` (with `detail` saying why) and rollback is limited.
//! `PUT` takes `{"cluster", "node", "vmid", "kind"}`: a configured
//! cluster name, the node's host name, a VM ID from 100 to 999999999 and
//! `qemu` (the default) or `lxc`, else 400; a guest already mapped to
//! another server is 409. Changes are audited (`server.proxmox.set` with
//! the `previous` mapping, `server.proxmox.clear`).
//!
//! Discovery (ADR-0093) maps most servers by itself: the mapping's
//! `matched_by` is then `uuid`, `mac` or `hostname`, and null for one made
//! with `PUT`, which discovery never changes. `candidates` lists the guests
//! that match equally when discovery could not choose. `DELETE` also tells
//! discovery never to map the server to that guest again; a `PUT` of the
//! same guest lifts it. Only clusters that serve the server's customer and
//! site count: `clusters` lists them, and `PUT` refuses others as unknown.
//! `GET …/guests` lists their guests for a picker, with `taken` when mapped
//! to another server; a cluster serving every customer is listed to global
//! administrators only.
//!
//! # Metric queries
//!
//! The query endpoints take `server_id`, `metric` (`monitorflow_` and a
//! sensor metric name), optional `instance` and `agg` (`avg`, `min`,
//! `max`, `sum`, `count`), then `time` for an instant query or `start`,
//! `end` (RFC 3339, default the last hour), `step` (seconds) and optional
//! `rollup` (`avg`, `max`, `min`, `last`) for a range. With `rollup`, each
//! point summarizes the samples of its series over the step before it
//! (`max_over_time(…[<step>s])`), before `agg`, so long ranges keep
//! spikes; without it, a point is the last sample before it. The API
//! builds the PromQL itself, scoped to that server's `peer`
//! and `site` (ADR-0018); arbitrary PromQL is not accepted. Ranges are at
//! most 31 days and 11,000 points per series, answers at most 500 series;
//! beyond that, 400. A server outside the user's sites is 404. Backend
//! failures are 502 `metrics backend unavailable`, timeouts 504, queries
//! the backend refuses 400.
//!
//! ```json
//! {"query": "monitorflow_cpu_usage_ratio{peer=\"agent-1\",site=\"paris\"}",
//!  "series": [{"labels": {"__name__": "...", "instance": "total"},
//!              "points": [[1760000000, 0.25]]}]}
//! ```
//!
//! # `GET /api/servers/{id}/logs`
//!
//! The journal lines the server's agent forwarded (ADR-0091). Optional
//! `start` and `end` (RFC 3339, default the last hour, at most 31 days),
//! `level` (`warning`, the default and all that is forwarded, or `error`),
//! `unit` (exact), `q` (text anywhere in the message, without regard to
//! case; both at most 256 bytes) and `limit` (1 to 1000, default 200). The
//! API builds the LogsQL itself on the server's `{peer,site}` stream and
//! passes the same stream as `extra_stream_filters`; arbitrary LogsQL is
//! not accepted. `units` lists the range's units whatever the filters. A
//! server outside the user's sites is 404. Backend failures are 502 `logs
//! backend unavailable`, timeouts 504.
//!
//! ```json
//! {"lines": [{"time": "2026-10-22T13:59:00.500Z", "message": "disk full",
//!             "priority": 3, "unit": "nginx.service", "identifier": "nginx",
//!             "pid": 42}],
//!  "more": false, "units": ["nginx.service"]}
//! ```
//!
//! # `GET /api/servers`
//!
//! ```json
//! {"servers": [{
//!   "id": "uuid", "peer_id": "agent-1", "hostname": "web-1",
//!   "site_id": "uuid", "site_name": "paris",
//!   "customer_id": "uuid", "customer_name": "default", "relay_id": null,
//!   "os_family": "debian", "os_version": "12", "package_updates": true,
//!   "command_kinds": {"apply_updates": "accepted", "shell": "off"},
//!   "agent_version": "0.1.0",
//!   "created_at": "2026-10-18T12:00:00Z", "revoked_at": null,
//!   "status": "online",
//!   "connected_at": "2026-10-18T12:00:00Z",
//!   "last_heartbeat": "2026-10-18T12:05:00Z",
//!   "via_relay": null,
//!   "open_incidents": 0,
//!   "cert_not_after": "2027-01-16T12:00:00Z"
//! }], "next_cursor": null}
//! ```
//!
//! Pages hold `limit` servers (1 to 1000, default 500); `next_cursor` is
//! `null` on the last page, else the `cursor` to pass for the next one. A
//! bad `limit` or `cursor` is 400.
//!
//! `status` is `online` while the agent has an open stream, else `offline`.
//! Servers come from the database only; a connected agent without a row is
//! not listed. See [`ServerView`] for each field. `cert_not_after` is the
//! latest expiry among the agent's unrevoked certificates, `null` if none.
//! `command_kinds` says what the agent does with each kind of command,
//! `accepted`, `off` or `unsupported`; `null` or a missing kind is unknown,
//! neither accepted nor refused (ADR-0076).
//!
//! # `GET /api/servers/{id}`
//!
//! The same fields as a listing row, plus the certificate the CA issued
//! last to the agent (revoked or not), or `null` if it never issued one:
//!
//! ```json
//! {"id": "uuid", "peer_id": "agent-1", "...": "as in the listing",
//!  "certificate": {"serial": "3f2a…", "not_before": "2026-10-18T12:00:00Z",
//!                  "not_after": "2027-01-16T12:00:00Z",
//!                  "issued_at": "2026-10-18T12:00:00Z", "revoked": false,
//!                  "revoked_at": null, "revocation_reason": null},
//!  "ai_commands_change": {"command_id": "uuid", "on": true, "state": "succeeded",
//!                         "requested_by": "alice", "issued_at": "…",
//!                         "finished_at": "…", "error": null}}
//! ```
//!
//! A server outside the user's sites, or an ID that is not a UUID, is 404.

pub mod access;
pub mod agent_files;
pub mod ai;
pub mod ai_commands;
pub mod ai_suggestions;
pub mod api_keys;
pub mod approvals;
pub(crate) mod audit;
pub mod audit_log;
pub mod auth;
pub mod auto_update;
pub mod auto_update_versions;
pub mod automation_rules;
pub mod availability;
pub mod backups;
pub mod business_services;
pub mod campaigns;
pub mod certificate_authority;
pub mod check_interval;
pub mod check_templates;
pub mod checks;
pub mod client_addr;
pub mod commands;
pub mod customers;
pub mod dashboard_data;
pub mod dashboards;
pub mod dependencies;
pub mod devices;
pub mod discovery_settings;
pub mod display;
mod error;
pub mod flows;
pub mod follow_up;
mod health;
pub mod idempotency;
pub mod identity_providers;
pub mod imports;
pub mod incidents;
pub mod install_keys;
pub mod integrations;
pub mod inventory;
pub mod jmx_test;
pub mod license;
pub mod login_limit;
pub mod logs;
pub mod maintenance_windows;
pub mod major_upgrades;
pub mod maps;
pub mod metrics;
pub mod mirrors;
pub mod network_scans;
pub mod notifications;
pub mod offline_alerts;
pub mod on_call;
pub(crate) mod one_time;
pub mod openapi;
mod openapi_ai_suggestions;
pub mod openapi_auto_update;
pub mod openapi_campaigns;
mod openapi_checks;
mod openapi_cloud;
pub mod openapi_core;
mod openapi_dashboards;
mod openapi_dependencies;
mod openapi_devices;
mod openapi_discovery;
mod openapi_exclusions;
mod openapi_files;
mod openapi_flows;
mod openapi_imports;
mod openapi_inventory;
mod openapi_maintenance;
mod openapi_maps;
mod openapi_network_scans;
mod openapi_plugins;
mod openapi_processes;
mod openapi_psa;
mod openapi_registry;
pub mod openapi_remediation;
mod openapi_remote;
mod openapi_reports;
mod openapi_repositories;
mod openapi_repository_assignments;
mod openapi_scripts;
mod openapi_services;
mod openapi_settings;
mod openapi_snmp;
mod openapi_software;
mod openapi_system;
mod openapi_tags;
mod openapi_users;
mod openapi_virtualization;
mod openapi_wazuh;
pub mod own_password;
pub mod package_sources;
pub mod packages;
pub mod password;
pub mod phones;
pub mod plugins;
pub mod preferences;
pub mod proxmox;
pub mod psa;
pub mod psa_assets;
pub mod psa_links;
pub mod public_address;
pub mod recommendation_accept;
pub mod recommendations;
pub mod relays;
pub mod release_import;
pub mod remediation;
pub mod remediation_events;
pub mod remediation_incidents;
pub mod remediation_messages;
pub mod remediation_runs;
mod remote_files;
mod remote_processes;
mod remote_registry;
mod remote_services;
mod remote_sessions;
mod remote_tools;
pub mod report_schedules;
pub mod repositories;
pub mod repository_assignments;
pub mod revoke;
pub mod roles;
pub mod rollback;
pub mod scripts;
pub mod sensor_values;
pub mod sensors;
pub mod server_settings;
pub mod server_tags;
pub mod server_update;
pub mod servers;
pub mod session;
pub mod settings;
pub mod setup;
pub mod silences;
pub mod sites;
pub mod snmp_checks;
pub mod snmp_library;
pub mod software;
pub mod software_switch;
pub mod sources;
pub mod sso_login;
pub mod tag_layers;
pub mod tag_rules;
pub mod tags;
pub mod third_party;
pub mod threshold_preview;
pub mod thresholds;
pub mod tokens;
pub mod update_exclusions;
pub mod user_admin;
pub mod users;
pub mod v1;
pub mod virtualization;
pub mod wazuh;
pub mod wazuh_servers;
pub mod website_checks;

use std::future::Future;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Request};
use axum::http::header::{CACHE_CONTROL, X_CONTENT_TYPE_OPTIONS};
use axum::http::HeaderValue;
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{delete, get, post, put};
use axum::Router;
use monitorflow_common::config::ServerConfig;
use sqlx::PgPool;
use tokio::net::TcpListener;

use crate::agent_releases;
use crate::campaign::Runner;
use crate::commands::Commands;
use crate::crl::CrlPublisher;
use crate::grpc::Registry;
use crate::live_settings::Live;
use crate::mirror::Mirrors;
use crate::relay_commands::RelayCommands;
use crate::remediation::snapshot::discovery::Owner;
use crate::vm_query::VmQuery;

pub use auth::{CurrentUser, Me};
use error::is_missing_file;
pub use error::{ApiError, CODES as ERROR_CODES};
pub use roles::{Role, RoleGrant};
pub use servers::{CertificateView, ServerDetail, ServerList, ServerView};
pub use tokens::EnrollmentSettings;

/// Largest accepted request body.
const BODY_LIMIT: usize = 64 * 1024;

/// Session and cookie settings, from [`ServerConfig`].
#[derive(Debug, Clone)]
pub struct ApiSettings {
    pub cookie_secure: bool,
    /// Proxies whose `X-Forwarded-For` gives the client's address
    /// (ADR-0110).
    pub trusted_proxies: Arc<client_addr::TrustedProxies>,
    /// Session lifetimes and the mirror URL, which change at runtime
    /// (ADR-0069). Shared with `agent_releases`.
    pub live: Live,
    /// Whether `[proxmox]` is on, and its cluster names (ADR-0044).
    pub proxmox_enabled: bool,
    pub proxmox_clusters: Vec<String>,
    /// Whom each cluster serves; one missing serves everyone (ADR-0093).
    pub proxmox_owners: std::collections::HashMap<String, Owner>,
    /// Where agents download releases from, and the server's cache of
    /// them (ADR-0053).
    pub agent_releases: agent_releases::Sources,
    /// MSI files of the software catalogue (ADR-0188).
    pub software_files: crate::software_files::Store,
    /// Server updates through the updater container (ADR-0056).
    pub server_update: server_update::ServerUpdateSettings,
    /// What the configuration sets about install sources (ADR-0054).
    pub agent_install: settings::InstallConfig,
    /// `auto_update.enabled` from the configuration, which locks the
    /// setting in the web interface (ADR-0055).
    pub auto_update_enabled: Option<bool>,
    /// Base URL of the web interface, for links in notifications.
    pub web_url: String,
    /// `[ai]`, which wins over the settings of the web interface (ADR-0064).
    pub ai: ai::AiSettings,
    /// `[remediation]`: the limits of an attempt a person starts (ADR-0165).
    pub remediation: monitorflow_common::config::RemediationConfig,
    /// The public keys license keys are checked with (ADR-0100): the
    /// built-in ones, or a throwaway key in tests.
    #[cfg(feature = "enterprise")]
    pub license_keys: crate::edition::Verifier,
}

impl ApiSettings {
    pub fn from_config(config: &ServerConfig) -> Self {
        let agent_releases = agent_releases::Sources::from_config(config);
        Self {
            cookie_secure: config.api_cookie_secure,
            trusted_proxies: Arc::new(client_addr::TrustedProxies::new(
                &config.api_trusted_proxies,
            )),
            live: agent_releases.live.clone(),
            agent_releases,
            software_files: crate::software_files::Store::in_mirror_dir(&config.mirror_dir()),
            server_update: server_update::ServerUpdateSettings::from_config(config),
            agent_install: settings::InstallConfig::from_config(config),
            auto_update_enabled: config.auto_update.enabled,
            web_url: config.web_base_url(),
            ai: ai::AiSettings::from_config(config),
            remediation: config.remediation.clone(),
            #[cfg(feature = "enterprise")]
            license_keys: crate::edition::Verifier::built_in(),
            proxmox_enabled: config.proxmox.enabled,
            proxmox_clusters: config
                .proxmox
                .clusters
                .iter()
                .map(|c| c.name.clone())
                .collect(),
            proxmox_owners: config
                .proxmox
                .clusters
                .iter()
                .map(|c| (c.name.clone(), Owner::from_config(c)))
                .collect(),
        }
    }

    /// Whom the cluster `name` serves.
    pub fn proxmox_owner(&self, name: &str) -> Owner {
        self.proxmox_owners.get(name).copied().unwrap_or_default()
    }

    /// The configured clusters that serve servers of `customer` and
    /// `site`.
    pub fn proxmox_clusters_for(&self, customer: uuid::Uuid, site: uuid::Uuid) -> Vec<String> {
        self.proxmox_clusters
            .iter()
            .filter(|c| self.proxmox_owner(c).serves(customer, site))
            .cloned()
            .collect()
    }
}

impl Default for ApiSettings {
    fn default() -> Self {
        Self::from_config(&ServerConfig::default())
    }
}

/// Shared by every handler; clones are cheap.
#[derive(Clone)]
pub struct ApiState {
    pub pool: PgPool,
    /// Live view of connected agents, shared with the gRPC service.
    pub registry: Registry,
    pub settings: Arc<ApiSettings>,
    /// Read client for the metric query proxy; `None` answers 502.
    pub metrics: Option<VmQuery>,
    /// Read client for VictoriaLogs (ADR-0091); `None` answers 502.
    pub logs: Option<VmQuery>,
    /// CA pin and URLs for enrollment tokens; `None` refuses to create them.
    pub enrollment: Option<Arc<EnrollmentSettings>>,
    /// Revokes certificates and republishes the CRL; `None` refuses
    /// revocations.
    pub crl: Option<Arc<CrlPublisher>>,
    /// Sends newly queued commands at once; `None` leaves them to the
    /// dispatcher's next poll.
    pub commands: Option<Commands>,
    /// Sends relays their self-updates at once; `None` leaves them to the
    /// sender's next poll.
    pub relay_commands: Option<RelayCommands>,
    /// Runs mirror jobs; `None` refuses to start them.
    pub mirrors: Option<Mirrors>,
    /// Woken when a campaign starts or resumes; `None` leaves it to the
    /// runner's next poll.
    pub campaigns: Option<Runner>,
    /// Held by the release import running, if any.
    pub release_import: release_import::ImportLock,
    /// Changes the certificate authority (ADR-0088); `None` refuses to.
    pub ca_rotation: Option<crate::ca_rotation::Rotator>,
    /// Recent dashboard query answers (ADR-0095).
    pub dashboard_cache: Arc<dashboard_data::Cache>,
    /// The last check of the audit log's hash chain (ADR-0236).
    pub audit_chain: Arc<audit_log::ChainCache>,
    /// Rate limits of screens showing display links (ADR-0099).
    pub display_limits: Arc<display::Limits>,
    /// Rate limits of API keys (ADR-0101).
    pub api_key_limits: Arc<v1::Limits>,
    /// Limits of sign-in attempts (ADR-0106).
    pub login_limits: Arc<login_limit::LoginLimits>,
    /// Tests of a personal contact, per user.
    pub contact_tests: Arc<on_call::TestLimit>,
    /// Discovery and keys of OpenID Connect providers (ADR-0145).
    pub oidc: crate::sso::oidc::Cache,
    /// Runs one-off probe tests, for "Add a device" (ADR-0149); without
    /// it, tests run on this central server only.
    pub probes: Option<crate::probes::Probes>,
    /// Runs remote terminals (ADR-0190); `None` refuses to start them.
    pub remote: Option<crate::remote::RemoteHub>,
    /// Sends agents a new discovery interval or scan at once (ADR-0232);
    /// `None` leaves them to the task's next poll.
    pub discovery_settings: Option<crate::discovery_settings::Push>,
}

impl ApiState {
    pub fn new(pool: PgPool, registry: Registry, settings: ApiSettings) -> Self {
        Self {
            pool,
            registry,
            settings: Arc::new(settings),
            metrics: None,
            logs: None,
            enrollment: None,
            crl: None,
            commands: None,
            relay_commands: None,
            mirrors: None,
            campaigns: None,
            release_import: release_import::ImportLock::default(),
            ca_rotation: None,
            dashboard_cache: Arc::default(),
            audit_chain: Arc::default(),
            display_limits: Arc::default(),
            api_key_limits: Arc::default(),
            login_limits: Arc::default(),
            contact_tests: Arc::new(on_call::test_limit()),
            oidc: crate::sso::oidc::Cache::default(),
            probes: None,
            remote: None,
            discovery_settings: None,
        }
    }

    /// Sends one-off tests to relays through `probes` (ADR-0149).
    pub fn with_probes(mut self, probes: crate::probes::Probes) -> Self {
        self.probes = Some(probes);
        self
    }

    /// Shows and changes the certificate authority with `rotator`; tokens
    /// then pin the CA that issues now.
    pub fn with_ca_rotation(mut self, rotator: crate::ca_rotation::Rotator) -> Self {
        self.ca_rotation = Some(rotator);
        self
    }

    /// The CA new tokens pin: the one that issues now.
    pub fn ca_pin(&self, settings: &EnrollmentSettings) -> monitorflow_common::tls::Fingerprint {
        self.ca_rotation
            .as_ref()
            .map_or(settings.ca_fingerprint, |r| r.ca().fingerprint())
    }

    pub fn with_relay_commands(mut self, commands: RelayCommands) -> Self {
        self.relay_commands = Some(commands);
        self
    }

    /// Wakes `runner` when a campaign starts or resumes.
    pub fn with_campaigns(mut self, runner: Runner) -> Self {
        self.campaigns = Some(runner);
        self
    }

    /// Wakes `commands` when a command is queued.
    pub fn with_commands(mut self, commands: Commands) -> Self {
        self.commands = Some(commands);
        self
    }

    /// Wakes the task that sends discovery settings (ADR-0232).
    pub fn with_discovery_settings(mut self, push: crate::discovery_settings::Push) -> Self {
        self.discovery_settings = Some(push);
        self
    }

    /// Runs remote terminals (ADR-0190).
    pub fn with_remote(mut self, remote: crate::remote::RemoteHub) -> Self {
        self.remote = Some(remote);
        self
    }

    /// Starts mirror syncs and snapshots with `mirrors`.
    pub fn with_mirrors(mut self, mirrors: Mirrors) -> Self {
        self.mirrors = Some(mirrors);
        self
    }

    /// Revokes peers' certificates through `crl`.
    pub fn with_crl(mut self, crl: Arc<CrlPublisher>) -> Self {
        self.crl = Some(crl);
        self
    }

    /// Creates enrollment tokens pinned to `settings.ca_fingerprint`.
    pub fn with_enrollment(mut self, settings: EnrollmentSettings) -> Self {
        self.enrollment = Some(Arc::new(settings));
        self
    }

    /// Serves metric queries from `metrics`.
    pub fn with_metrics(mut self, metrics: VmQuery) -> Self {
        self.metrics = Some(metrics);
        self
    }

    /// Serves log queries from `logs`, a client of VictoriaLogs.
    pub fn with_logs(mut self, logs: VmQuery) -> Self {
        self.logs = Some(logs);
        self
    }
}

/// Every API route, ready to serve.
pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/api/health", get(health::live))
        .route("/api/health/ready", get(health::ready))
        .route("/agent/{version}/{file}", get(agent_files::file))
        .route("/api/auth/login", post(auth::login))
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/auth/me", get(auth::me))
        .route("/api/auth/providers", get(sso_login::providers))
        .route("/api/auth/oidc/{id}/start", get(sso_login::start))
        .route("/api/auth/oidc/callback", get(sso_login::callback))
        .route(
            "/api/identity-providers",
            get(identity_providers::list).post(identity_providers::create),
        )
        .route(
            "/api/identity-providers/test",
            post(identity_providers::test),
        )
        .route(
            "/api/identity-providers/{id}",
            get(identity_providers::detail)
                .put(identity_providers::update)
                .delete(identity_providers::delete),
        )
        .route(
            "/api/identity-providers/{id}/groups",
            get(identity_providers::groups).put(identity_providers::set_groups),
        )
        .route("/api/me/password", post(own_password::change))
        .route("/api/me/phones", get(phones::list).post(phones::add))
        .route(
            "/api/me/phones/{id}",
            put(phones::rename).delete(phones::remove),
        )
        .route(
            "/api/me/phones/{id}/push",
            put(phones::set_push).delete(phones::delete_push),
        )
        .route("/api/me/phones/{id}/test", post(phones::test))
        .route(
            "/api/me/preferences",
            get(preferences::get)
                .put(preferences::put)
                .layer(DefaultBodyLimit::max(preferences::MAX_BYTES)),
        )
        .route("/api/setup", get(setup::status).post(setup::complete))
        .route("/api/servers", get(servers::list))
        .route("/api/servers/summary", get(servers::summary))
        .route("/api/servers/{id}", get(servers::detail))
        .route("/api/sites", get(sites::list))
        .route(
            "/api/sites/{id}/agent-auto-update",
            put(sites::set_agent_auto_update),
        )
        .route("/api/silences", get(silences::list).post(silences::create))
        .route(
            "/api/on-call/schedules",
            get(on_call::list).post(on_call::create),
        )
        .route(
            "/api/on-call/schedules/{id}",
            put(on_call::update).delete(on_call::delete),
        )
        .route(
            "/api/on-call/schedules/{id}/overrides",
            post(on_call::add_override),
        )
        .route(
            "/api/on-call/overrides/{id}",
            delete(on_call::delete_override),
        )
        .route("/api/on-call/people", get(on_call::people))
        .route(
            "/api/on-call/contact",
            get(on_call::contact).put(on_call::set_contact),
        )
        .route("/api/on-call/contact/test", post(on_call::test_contact))
        .route("/api/silences/{id}/end", post(silences::end))
        .route(
            "/api/maintenance-windows",
            get(maintenance_windows::list).post(maintenance_windows::create),
        )
        .route(
            "/api/maintenance-windows/{id}",
            put(maintenance_windows::update).delete(maintenance_windows::remove),
        )
        .route("/api/availability", get(availability::get))
        .route("/api/availability/report", get(availability::file))
        .route("/api/availability/uptime", get(availability::uptime))
        .route(
            "/api/report-schedules",
            get(report_schedules::list).post(report_schedules::create),
        )
        .route(
            "/api/report-schedules/{id}",
            put(report_schedules::update).delete(report_schedules::remove),
        )
        .route(
            "/api/report-schedules/{id}/send",
            post(report_schedules::send_now),
        )
        .route(
            "/api/snmp-lookups",
            get(snmp_library::list_lookups).post(snmp_library::create_lookup),
        )
        .route(
            "/api/snmp-lookups/{id}",
            get(snmp_library::get_lookup)
                .put(snmp_library::update_lookup)
                .delete(snmp_library::delete_lookup),
        )
        .route(
            "/api/snmp-mibs",
            get(snmp_library::list_mibs)
                .post(snmp_library::upload_mibs)
                .layer(DefaultBodyLimit::max(snmp_library::MAX_UPLOAD)),
        )
        .route("/api/snmp-mibs/{id}", delete(snmp_library::delete_mib))
        .route("/api/snmp-objects", get(snmp_library::objects))
        .route(
            "/api/business-services",
            get(business_services::list).post(business_services::create),
        )
        .route(
            "/api/business-services/{id}",
            put(business_services::update).delete(business_services::remove),
        )
        .route("/api/tags", get(tags::list).post(tags::create))
        .route("/api/tags/preview", post(tag_rules::preview))
        .route(
            "/api/tags/{id}",
            get(tags::get).put(tags::update).delete(tags::remove),
        )
        .route("/api/servers/{id}/tags", put(server_tags::set))
        .route(
            "/api/tags/{id}/sensor_configs",
            get(sensors::list_tag).post(sensors::create_tag),
        )
        .route(
            "/api/tags/{id}/thresholds",
            get(thresholds::list_tag).post(thresholds::create_tag),
        )
        .route("/api/tags/{id}/sensors", get(sensors::effective_tag))
        .route(
            "/api/tags/{id}/thresholds/effective",
            get(thresholds::effective_tag),
        )
        .route(
            "/api/dependencies",
            get(dependencies::list).post(dependencies::create),
        )
        .route("/api/dependencies/{id}", delete(dependencies::remove))
        .route(
            "/api/servers/{id}/dependencies",
            get(dependencies::server_page),
        )
        .route(
            "/api/relays/{id}/dependencies",
            get(dependencies::relay_page),
        )
        .route("/api/sites/{id}/offline-alerts", put(offline_alerts::site))
        .route("/api/sites/{id}/check-interval", put(check_interval::site))
        .route(
            "/api/sites/{id}/discovery-interval",
            get(discovery_settings::site).put(discovery_settings::set_site),
        )
        .route(
            "/api/servers/{id}/discovery",
            get(discovery_settings::server),
        )
        .route(
            "/api/servers/{id}/discovery/scan",
            post(discovery_settings::scan),
        )
        .route(
            "/api/servers/{id}/offline-alerts",
            put(offline_alerts::server),
        )
        .route(
            "/api/relays/{id}/offline-alerts",
            put(offline_alerts::relay),
        )
        .route("/api/auto-update", get(auto_update::status))
        .route("/api/auto-update/{kind}/peers", get(auto_update::peers))
        .route(
            "/api/auto-update/{kind}/versions/peers",
            get(auto_update_versions::peers),
        )
        .route(
            "/api/settings/auto-update",
            get(auto_update::get_settings).put(auto_update::set_settings),
        )
        .route(
            "/api/auto-update/rollouts/{kind}/{version}/resume",
            post(auto_update::resume),
        )
        .route("/api/relays", get(relays::list))
        .route("/api/relays/{id}", get(relays::detail))
        .route("/api/relays/{id}/revoke", post(revoke::relay))
        .route("/api/relays/{id}/update", post(relays::update))
        .route("/api/relays/{id}/names", post(relays::confirm_names))
        .route("/api/servers/{id}/revoke", post(revoke::server))
        .route("/api/tokens", get(tokens::list).post(tokens::create))
        .route("/api/tokens/{id}", delete(tokens::delete))
        .route(
            "/api/install-keys",
            get(install_keys::list).post(install_keys::create),
        )
        .route("/api/install-keys/{id}", delete(install_keys::revoke))
        .route(
            "/api/pending-hosts/{peer_id}/approve",
            post(install_keys::approve),
        )
        .route(
            "/api/pending-hosts/{peer_id}/reject",
            post(install_keys::reject),
        )
        .route(
            "/api/customers",
            get(customers::list).post(customers::create),
        )
        .route("/api/customers/{id}", put(customers::rename))
        .route("/api/users", get(user_admin::list).post(user_admin::invite))
        .route("/api/users/{id}", delete(user_admin::remove))
        .route("/api/users/{id}/link", post(user_admin::link))
        .route("/api/users/{id}/disabled", put(user_admin::set_disabled))
        .route(
            "/api/users/{id}/roles",
            post(user_admin::grant).delete(user_admin::revoke),
        )
        .route("/api/password-link", post(user_admin::inspect_link))
        .route("/api/password-link/use", post(user_admin::use_link))
        .route(
            "/api/customers/{id}/sites",
            post(customers::create_customer_site),
        )
        .route("/api/mirrors", get(mirrors::list).post(mirrors::add))
        .route("/api/mirrors/catalog", get(mirrors::catalog))
        .route(
            "/api/mirrors/cache",
            get(mirrors::cache).put(mirrors::set_cache),
        )
        .route(
            "/api/mirrors/{id}",
            get(mirrors::detail)
                .patch(mirrors::update)
                .delete(mirrors::delete),
        )
        .route(
            "/api/repositories",
            get(repositories::list).post(repositories::create),
        )
        .route("/api/repositories/key", post(repositories::read_key))
        .route("/api/repositories/templates", get(repositories::templates))
        .route(
            "/api/repositories/{id}",
            get(repositories::detail)
                .patch(repositories::update)
                .delete(repositories::delete),
        )
        .route("/api/mirrors/{id}/sync", post(mirrors::sync))
        .route("/api/mirrors/{id}/snapshots", post(mirrors::snapshot))
        .route("/api/incidents", get(incidents::list))
        .route("/api/incidents/acknowledge", post(incidents::acknowledge))
        .route(
            "/api/follow-up/policies",
            get(follow_up::list).put(follow_up::save),
        )
        .route("/api/follow-up/policies/{id}", delete(follow_up::delete))
        .route("/api/acknowledge-link", post(follow_up::inspect_link))
        .route("/api/acknowledge-link/use", post(follow_up::use_link))
        .route("/api/incidents/{id}", get(incidents::detail))
        .route("/api/incidents/{id}/resolve", post(incidents::resolve))
        .route(
            "/api/remediation/incidents",
            get(remediation_incidents::list),
        )
        .route(
            "/api/remediation/incidents/{id}",
            get(remediation_incidents::detail),
        )
        .route(
            "/api/remediation/incidents/{id}/messages",
            post(remediation_messages::write),
        )
        .route("/api/remediation/approvals", get(approvals::list))
        .route(
            "/api/remediation/approvals/{id}/approve",
            post(approvals::approve),
        )
        .route(
            "/api/remediation/approvals/{id}/reject",
            post(approvals::reject),
        )
        .route(
            "/api/remediation/scripts",
            get(scripts::list).post(scripts::create),
        )
        .route(
            "/api/remediation/scripts/{id}",
            get(scripts::get)
                .put(scripts::update)
                .delete(scripts::delete),
        )
        .route("/api/remediation/scripts/{id}/runs", post(scripts::start))
        .route("/api/remediation/script-runs", get(scripts::runs))
        .route("/api/remediation/script-runs/{id}", get(scripts::run))
        .route(
            "/api/remediation/script-runs/{id}/approve",
            post(scripts::approve),
        )
        .route(
            "/api/remediation/script-runs/{id}/reject",
            post(scripts::reject),
        )
        .route(
            "/api/remediation/script-runs/{id}/cancel",
            post(scripts::cancel),
        )
        .route(
            "/api/remediation/automation-rules",
            get(automation_rules::list).post(automation_rules::create),
        )
        .route(
            "/api/remediation/automation-rules/{id}",
            get(automation_rules::get)
                .put(automation_rules::update)
                .delete(automation_rules::delete),
        )
        .route("/api/remediation/events", get(remediation_events::list))
        .route(
            "/api/remediation/alerts/{id}",
            get(remediation_runs::status),
        )
        .route(
            "/api/remediation/alerts/{id}/run",
            post(remediation_runs::run),
        )
        .route("/api/devices", post(devices::create))
        .route("/api/devices/templates", get(devices::templates))
        .route("/api/devices/detect", post(devices::detect))
        .route("/api/devices/{id}", put(devices::update))
        .route(
            "/api/devices/{id}/snmp",
            get(devices::snmp)
                .put(devices::set_snmp)
                .delete(devices::delete_snmp),
        )
        .route(
            "/api/devices/{id}/snmp-checks",
            get(snmp_checks::list).post(snmp_checks::create),
        )
        .route(
            "/api/devices/{id}/snmp-checks/{name}",
            put(snmp_checks::update).delete(snmp_checks::remove),
        )
        .route(
            "/api/devices/{id}/flow-exporter",
            get(flows::exporter)
                .put(flows::set_exporter)
                .delete(flows::delete_exporter),
        )
        .route("/api/devices/{id}/flows", get(flows::flows))
        .route("/api/devices/{id}/snmp/read", post(snmp_checks::read))
        .route("/api/devices/{id}/snmp/test", post(snmp_checks::test))
        .route("/api/sites/{id}/probes", get(devices::probes))
        .route(
            "/api/sites/{id}/networks",
            get(network_scans::site_networks),
        )
        .route(
            "/api/network-scans",
            get(network_scans::list).post(network_scans::create),
        )
        .route(
            "/api/network-scans/{id}",
            get(network_scans::get)
                .put(network_scans::update)
                .delete(network_scans::delete),
        )
        .route("/api/network-scans/preview", post(network_scans::preview))
        .route("/api/network-scans/{id}/run", post(network_scans::run))
        .route(
            "/api/network-scans/{id}/runs",
            get(network_scans::list_runs),
        )
        .route(
            "/api/network-scans/{id}/results",
            get(network_scans::results),
        )
        .route("/api/network-scans/{id}/add", post(network_scans::add))
        .route(
            "/api/network-scans/{id}/dismiss",
            post(network_scans::dismiss),
        )
        .route(
            "/api/network-scans/{id}/restore",
            post(network_scans::restore),
        )
        .route("/api/servers/{id}/virtualization", get(virtualization::get))
        .route(
            "/api/servers/{id}/hyperv",
            post(virtualization::watch_hyperv),
        )
        .route("/api/devices/vmware/test", post(devices::test_vmware))
        .route("/api/devices/cloud/test", post(devices::test_cloud))
        .route(
            "/api/devices/{id}/cloud",
            get(devices::cloud_view)
                .put(devices::set_cloud)
                .delete(devices::delete_cloud),
        )
        .route(
            "/api/virtual-objects/{id}/server",
            put(virtualization::link),
        )
        .route(
            "/api/virtual-objects/{id}/install-agent",
            post(virtualization::install_agent),
        )
        .route(
            "/api/devices/{id}/vmware",
            get(devices::vmware_view)
                .put(devices::set_vmware)
                .delete(devices::delete_vmware),
        )
        .route("/api/servers/{id}/sensors", get(sensors::effective))
        .route("/api/servers/{id}/jmx/test", post(jmx_test::test_jmx))
        .route(
            "/api/servers/{id}/recommendations",
            get(recommendations::list),
        )
        .route(
            "/api/servers/{id}/recommendations/dismiss",
            post(recommendations::dismiss),
        )
        .route(
            "/api/servers/{id}/recommendations/restore",
            post(recommendations::restore),
        )
        .route(
            "/api/servers/{id}/recommendations/accept",
            post(recommendation_accept::accept),
        )
        .route(
            "/api/servers/{id}/ai-suggestions",
            get(ai_suggestions::list).post(ai_suggestions::ask),
        )
        .route(
            "/api/servers/{id}/ai-suggestions/{suggestion}/accept",
            post(ai_suggestions::accept::accept),
        )
        .route(
            "/api/servers/{id}/ai-suggestions/{suggestion}/refuse",
            post(ai_suggestions::refuse),
        )
        .route("/api/checks/usage", get(checks::usage))
        .route("/api/check-templates", get(check_templates::list))
        .route("/api/sites/{id}/sensors", get(sensors::effective_site))
        .route("/api/servers/{id}/metrics", get(metrics::discover))
        .route(
            "/api/servers/{id}/sensor-values",
            get(sensor_values::sensor_values),
        )
        .route(
            "/api/servers/{id}/website-checks",
            get(website_checks::list),
        )
        .route("/api/servers/{id}/logs", get(logs::list))
        .route("/api/metrics/query", get(metrics::query))
        .route("/api/metrics/query_range", get(metrics::query_range))
        .route(
            "/api/dashboards",
            get(dashboards::list).post(dashboards::create),
        )
        .route(
            "/api/dashboards/{id}",
            get(dashboards::detail)
                .put(dashboards::update)
                .delete(dashboards::delete),
        )
        .route("/api/dashboard-data", post(dashboard_data::data))
        .route("/api/dashboards/{id}/display-links", get(display::list))
        .route("/api/display-links", post(display::create))
        .route("/api/display-links/{id}", delete(display::revoke))
        .route("/api/api-keys", get(api_keys::list).post(api_keys::create))
        .route("/api/api-keys/{id}", delete(api_keys::revoke))
        .route("/api/display", get(display::view))
        .route("/api/display/start", post(display::start))
        .route("/api/display/data", post(display::data))
        .route("/api/display/map-background", post(display::map_background))
        .route("/api/maps", get(maps::list).post(maps::create))
        .route(
            "/api/maps/{id}",
            get(maps::get).put(maps::update).delete(maps::delete),
        )
        .route("/api/maps/{id}/live", get(maps::live))
        .route(
            "/api/maps/{id}/background",
            get(maps::background)
                .put(maps::set_background)
                .delete(maps::remove_background),
        )
        .route("/api/maps/{id}/neighbors", post(maps::read_neighbors))
        .route("/api/dashboard-metrics", get(dashboard_data::catalog))
        .route(
            "/api/servers/{id}/sensor_configs",
            get(sensors::list_server).post(sensors::create_server),
        )
        .route(
            "/api/sites/{id}/sensor_configs",
            get(sensors::list_site).post(sensors::create_site),
        )
        .route(
            "/api/sensor_configs/{id}",
            put(sensors::update).delete(sensors::delete),
        )
        .route(
            "/api/servers/{id}/thresholds/effective",
            get(thresholds::effective),
        )
        .route(
            "/api/sites/{id}/thresholds/effective",
            get(thresholds::effective_site),
        )
        .route(
            "/api/servers/{id}/thresholds",
            get(thresholds::list_server).post(thresholds::create_server),
        )
        .route(
            "/api/sites/{id}/thresholds",
            get(thresholds::list_site).post(thresholds::create_site),
        )
        .route(
            "/api/thresholds/{id}",
            put(thresholds::update).delete(thresholds::delete),
        )
        .route(
            "/api/servers/{id}/thresholds/preview",
            post(threshold_preview::server),
        )
        .route(
            "/api/sites/{id}/thresholds/preview",
            post(threshold_preview::site),
        )
        .route("/api/servers/{id}/packages", get(packages::list))
        .route("/api/servers/{id}/inventory", get(inventory::server))
        .route(
            "/api/servers/{id}/inventory/changes",
            get(inventory::changes),
        )
        .route("/api/servers/{id}/warranty", put(inventory::set_warranty))
        .route("/api/inventory", get(inventory::search))
        .route("/api/servers/{id}/third-party", get(third_party::list))
        .route(
            "/api/servers/{id}/update-exclusions",
            get(update_exclusions::server).put(update_exclusions::set_server),
        )
        .route(
            "/api/sites/{id}/update-exclusions",
            get(update_exclusions::site).put(update_exclusions::set_site),
        )
        .route(
            "/api/servers/{id}/repositories",
            get(repository_assignments::server).post(repository_assignments::add_server),
        )
        .route(
            "/api/servers/{id}/repositories/{repository_id}",
            delete(repository_assignments::remove_server),
        )
        .route(
            "/api/servers/{id}/repositories/apply",
            post(repository_assignments::apply_server),
        )
        .route(
            "/api/sites/{id}/repositories",
            get(repository_assignments::site).post(repository_assignments::add_site),
        )
        .route(
            "/api/sites/{id}/repositories/{repository_id}",
            delete(repository_assignments::remove_site),
        )
        .route(
            "/api/sites/{id}/repositories/apply",
            post(repository_assignments::apply_site),
        )
        .route("/api/servers/{id}/rollback", get(rollback::get))
        .route("/api/major-upgrades", get(major_upgrades::list))
        .route(
            "/api/servers/{id}/major-upgrade/preupgrade",
            post(major_upgrades::preupgrade),
        )
        .route(
            "/api/servers/{id}/commands",
            get(commands::list).post(commands::create),
        )
        .route("/api/servers/{id}/ai-commands", post(ai_commands::server))
        .route("/api/servers/{id}/software", post(software_switch::server))
        .route(
            "/api/servers/{id}/remote-sessions",
            get(remote_sessions::list).post(remote_sessions::start),
        )
        // Files of a server (ADR-0198).
        .route(
            "/api/servers/{id}/files",
            get(remote_files::list).delete(remote_files::delete),
        )
        .route("/api/servers/{id}/files/roots", get(remote_files::roots))
        .route(
            "/api/servers/{id}/files/preview",
            get(remote_files::preview),
        )
        .route(
            "/api/servers/{id}/files/content",
            // The body streams to the agent a window at a time; the
            // largest transfer is the session's to enforce.
            get(remote_files::download)
                .put(remote_files::upload)
                .layer(DefaultBodyLimit::disable()),
        )
        .route("/api/servers/{id}/files/move", post(remote_files::rename))
        .route(
            "/api/servers/{id}/files/folders",
            post(remote_files::create_folder),
        )
        // The Processes tab of a server (ADR-0241).
        .route("/api/servers/{id}/processes", get(remote_processes::list))
        .route(
            "/api/servers/{id}/processes/end",
            post(remote_processes::end),
        )
        // The Services tab of a server (ADR-0241).
        .route("/api/servers/{id}/registry", get(remote_registry::read))
        .route(
            "/api/servers/{id}/registry/values",
            put(remote_registry::set_value).delete(remote_registry::delete_value),
        )
        .route(
            "/api/servers/{id}/registry/keys",
            post(remote_registry::create_key).delete(remote_registry::delete_key),
        )
        .route("/api/servers/{id}/services", get(remote_services::list))
        .route(
            "/api/servers/{id}/services/actions",
            post(remote_services::act),
        )
        .route("/api/remote-sessions/{id}", get(remote_sessions::detail))
        .route(
            "/api/remote-sessions/{id}/close",
            post(remote_sessions::close),
        )
        .route(
            "/api/remote-sessions/{id}/recording",
            get(remote_sessions::recording),
        )
        .route(
            "/api/remote-sessions/{id}/recording/frames/{seq}",
            get(remote_sessions::frame),
        )
        .route(
            "/api/remote-sessions/{id}/socket",
            get(remote_sessions::socket),
        )
        .route("/api/sites/{id}/ai-commands", post(ai_commands::site))
        .route("/api/remediation/ai-commands", post(ai_commands::fleet))
        .route("/api/commands/{id}", get(commands::detail))
        .route("/api/agent-releases", get(commands::agent_releases))
        .route(
            "/api/server-update",
            get(server_update::get).post(server_update::start),
        )
        .route("/api/server-update/check", post(server_update::check))
        .route("/api/server-update/history", get(server_update::history))
        .route(
            "/api/server-update/automatic",
            put(server_update::set_automatic),
        )
        .route(
            "/api/agent-releases/import",
            post(release_import::upload).layer(DefaultBodyLimit::max(release_import::MAX_RELEASE)),
        )
        .route(
            "/api/agent-releases/import-url",
            post(release_import::from_url),
        )
        .route("/api/backups", get(backups::get).post(backups::start))
        .route("/api/audit-log/chain", get(audit_log::chain))
        .route(
            "/api/certificate-authority",
            get(certificate_authority::get),
        )
        .route(
            "/api/certificate-authority/rotation",
            post(certificate_authority::start),
        )
        .route(
            "/api/certificate-authority/rotation/next",
            post(certificate_authority::next),
        )
        .route("/api/backups/{name}", get(backups::download))
        .route(
            "/api/license",
            get(license::get)
                .put(license::install)
                .delete(license::remove),
        )
        .route(
            "/api/license/servers/{name}",
            delete(license::remove_server),
        )
        .route(
            "/api/servers/{id}/sources",
            get(package_sources::server)
                .post(sources::configure)
                .delete(sources::revert),
        )
        .route(
            "/api/servers/{id}/sources/use-mirror",
            post(package_sources::use_mirror),
        )
        .route(
            "/api/sites/{id}/sources",
            get(package_sources::site).delete(package_sources::site_back),
        )
        .route(
            "/api/sites/{id}/sources/use-mirror",
            post(package_sources::site_use_mirror),
        )
        .route(
            "/api/campaigns",
            get(campaigns::list).post(campaigns::create),
        )
        .route(
            "/api/campaigns/next-window",
            post(campaigns::next_window_of),
        )
        .route(
            "/api/campaigns/{id}",
            get(campaigns::detail)
                .put(campaigns::update)
                .delete(campaigns::delete),
        )
        .route("/api/campaigns/{id}/start", post(campaigns::start))
        .route("/api/campaigns/{id}/pause", post(campaigns::pause))
        .route("/api/campaigns/{id}/resume", post(campaigns::resume))
        .route("/api/campaigns/{id}/stop", post(campaigns::stop))
        .route("/api/campaigns/{id}/relaunch", post(campaigns::relaunch))
        .route("/api/campaigns/{id}/runs", get(campaigns::runs))
        .route("/api/software", get(software::list).post(software::create))
        .route(
            "/api/software/files",
            // A little over the largest file, so the handler says why.
            post(software::upload).layer(DefaultBodyLimit::max(
                (crate::software_files::MAX_FILE_BYTES + 1) as usize,
            )),
        )
        .route(
            "/api/software/{id}",
            put(software::update).delete(software::delete),
        )
        .route(
            "/api/remediation/rules",
            get(remediation::list).post(remediation::create),
        )
        .route("/api/remediation/rules/{id}", delete(remediation::delete))
        .route(
            "/api/remediation/policies",
            get(remediation::list_policies).put(remediation::set_policy),
        )
        .route(
            "/api/settings/agent-install",
            get(settings::get_agent_install).put(settings::set_agent_install),
        )
        .route(
            "/api/settings/remote-access",
            get(remote_sessions::get_settings).put(remote_sessions::set_settings),
        )
        .route(
            "/api/settings/public-address",
            get(public_address::get).put(public_address::set),
        )
        .route(
            "/api/settings/ai",
            get(ai::get).put(ai::set).delete(ai::remove_key),
        )
        .route("/api/settings/ai/language", put(ai::set_language))
        .route(
            "/api/settings/ai/check-suggestions",
            put(ai::set_check_suggestions),
        )
        .route("/api/settings/ai/test", post(ai::test))
        .route("/api/settings/ai/models", post(ai::models))
        .route("/api/settings/ai/subscription", get(ai::subscription))
        .route(
            "/api/settings/server",
            get(server_settings::get).put(server_settings::set),
        )
        .route(
            "/api/settings/retention",
            put(server_settings::set_retention),
        )
        .route("/api/remediation/classify", post(remediation::classify))
        .route(
            "/api/notifications/channels",
            get(notifications::list).post(notifications::create),
        )
        .route(
            "/api/notifications/channels/{id}",
            put(notifications::update).delete(notifications::delete),
        )
        .route(
            "/api/notifications/channels/{id}/test",
            post(notifications::test),
        )
        .route(
            "/api/integrations",
            get(integrations::list).post(integrations::create),
        )
        .route(
            "/api/integrations/{id}",
            put(integrations::update).delete(integrations::delete),
        )
        .route(
            "/api/integrations/{id}/state",
            post(integrations::set_state),
        )
        .route(
            "/api/integrations/{id}/secret",
            post(integrations::renew_secret),
        )
        .route("/api/integrations/{id}/test", post(integrations::test))
        .route(
            "/api/integrations/{id}/deliveries",
            get(integrations::deliveries),
        )
        .route("/api/integrations/{id}/replay", post(integrations::replay))
        .route(
            "/api/wazuh/connection",
            get(wazuh::get_connection)
                .put(wazuh::put_connection)
                .delete(wazuh::delete_connection),
        )
        .route("/api/wazuh/connection/test", post(wazuh::test_connection))
        .route("/api/wazuh/servers", get(wazuh_servers::servers))
        .route("/api/wazuh/agents", get(wazuh_servers::agents))
        .route("/api/wazuh/links/confirm", post(wazuh_servers::confirm))
        .route(
            "/api/wazuh/links/{server_id}",
            put(wazuh_servers::put_link).delete(wazuh_servers::delete_link),
        )
        .route("/api/servers/{id}/wazuh", get(wazuh_servers::server))
        .route(
            "/api/servers/{id}/wazuh/vulnerabilities",
            get(wazuh_servers::vulnerabilities),
        )
        .route("/api/servers/{id}/wazuh/alerts", get(wazuh_servers::alerts))
        .route(
            "/api/psa/connection",
            get(psa::get_connection)
                .put(psa::put_connection)
                .delete(psa::delete_connection),
        )
        .route("/api/psa/connection/test", post(psa::test_connection))
        .route("/api/psa/clients", get(psa::clients))
        .route("/api/psa/clients/{id}/sites", get(psa::client_sites))
        .route("/api/psa/site-links", get(psa::site_links))
        .route("/api/psa/ticket-types", get(psa::ticket_types))
        .route("/api/psa/categories", get(psa::categories))
        .route("/api/psa/statuses", get(psa::statuses))
        .route("/api/psa/ticket-settings", put(psa::put_ticket_settings))
        .route("/api/psa/tickets", get(psa::tickets))
        .route("/api/psa/priorities", get(psa::priorities))
        .route("/api/psa/customer-links", get(psa_links::customer_links))
        .route(
            "/api/psa/customer-links/suggestions",
            get(psa_links::suggestions),
        )
        .route(
            "/api/psa/customer-links/{customer_id}",
            put(psa_links::put_customer_link).delete(psa_links::delete_customer_link),
        )
        .route(
            "/api/psa/default-client",
            put(psa_links::put_default_client),
        )
        .route("/api/psa/asset-types", get(psa_assets::asset_types))
        .route(
            "/api/psa/asset-types/{id}/fields",
            get(psa_assets::asset_fields),
        )
        .route(
            "/api/psa/asset-settings",
            get(psa_assets::get_settings).put(psa_assets::put_settings),
        )
        .route("/api/psa/asset-links", get(psa_assets::asset_links))
        .route("/api/psa/asset-links/sync", post(psa_assets::sync_now))
        .route(
            "/api/psa/asset-links/{server_id}",
            put(psa_assets::put_asset_link).delete(psa_assets::delete_asset_link),
        )
        .route(
            "/api/psa/site-links/{site_id}",
            put(psa::put_site_link).delete(psa::delete_site_link),
        )
        .route(
            "/api/servers/{id}/proxmox",
            get(proxmox::get).put(proxmox::set).delete(proxmox::clear),
        )
        .route("/api/servers/{id}/proxmox/guests", get(proxmox::guests))
        .route(
            "/api/plugins",
            get(plugins::list)
                .post(plugins::install)
                .layer(DefaultBodyLimit::max(
                    monitorflow_plugin::limits::PACKAGE_BYTES,
                )),
        )
        .route(
            "/api/plugins/inspect",
            post(plugins::inspect).layer(DefaultBodyLimit::max(
                monitorflow_plugin::limits::PACKAGE_BYTES,
            )),
        )
        .route("/api/plugins/usable", get(plugins::usable))
        .route("/api/imports/sources", get(imports::sources))
        .route(
            "/api/imports",
            get(imports::list)
                .post(imports::preview)
                .layer(DefaultBodyLimit::max(imports::MAX_BODY)),
        )
        .route("/api/imports/{id}", get(imports::detail))
        .route(
            "/api/imports/{id}/confirm",
            post(imports::confirm).layer(DefaultBodyLimit::max(imports::MAX_CONFIRM_BODY)),
        )
        .route("/api/imports/{id}/undo", post(imports::undo))
        .route(
            "/api/plugins/publishers",
            get(plugins::publishers).post(plugins::add_publisher),
        )
        .route(
            "/api/plugins/publishers/{id}",
            delete(plugins::remove_publisher),
        )
        .route("/api/plugins/{id}", delete(plugins::remove))
        .route("/api/plugins/{id}/places", put(plugins::set_places))
        .route("/api/plugins/{id}/enabled", put(plugins::set_enabled))
        .fallback(not_found)
        .layer(middleware::from_fn(auth::csrf_guard))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        // Outermost, so that the answers of the layers above carry them too.
        .layer(middleware::from_fn(response_headers))
        .with_state(state)
}

/// `X-Content-Type-Options: nosniff` on every answer, and `Cache-Control:
/// no-store` on those whose handler set no cache policy of its own: what
/// the API answers is for the person or the key that asked, and no cache
/// between keeps it for another.
async fn response_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if !headers.contains_key(CACHE_CONTROL) {
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

/// Serves [`router`] on `listener` until `shutdown` resolves, then lets
/// in-flight requests finish.
pub async fn serve(
    listener: TcpListener,
    state: ApiState,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    if let Ok(addr) = listener.local_addr() {
        if !addr.ip().is_loopback() {
            tracing::warn!(%addr, "API listens on plain HTTP beyond loopback; keep it behind a TLS reverse proxy (ADR-0006)");
        }
    }
    // The peer address tells a trusted proxy from a local user who reaches
    // the listener directly (ADR-0110).
    axum::serve(
        listener,
        v1::app(state).into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await
}

async fn not_found() -> ApiError {
    ApiError::NotFound
}

#[cfg(test)]
mod header_tests {
    use axum::body::Body;
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use tower::ServiceExt;

    use super::*;

    /// One fallback that answers by path: `routes()` of the OpenAPI tests
    /// reads this file for route registrations, so none is written here.
    async fn answer(path: &str) -> Response {
        let app = Router::new()
            .fallback(|request: Request| async move {
                if request.uri().path() == "/cached" {
                    ([(CACHE_CONTROL, "private, max-age=60")], "cached").into_response()
                } else {
                    "plain".into_response()
                }
            })
            .layer(middleware::from_fn(response_headers));
        let request = Request::builder().uri(path).body(Body::empty()).unwrap();
        app.oneshot(request).await.unwrap()
    }

    #[tokio::test]
    async fn answers_are_not_sniffed_or_cached_by_default() {
        let response = answer("/plain").await;
        assert_eq!(response.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
    }

    #[tokio::test]
    async fn a_handler_keeps_its_own_cache_policy() {
        let response = answer("/cached").await;
        assert_eq!(response.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(response.headers()[CACHE_CONTROL], "private, max-age=60");
    }

    #[tokio::test]
    async fn the_error_of_a_missing_route_has_them_too() {
        let app = Router::new()
            .fallback(|| async { StatusCode::NOT_FOUND })
            .layer(middleware::from_fn(response_headers));
        let request = Request::builder().uri("/x").body(Body::empty()).unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(response.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");
    }
}

#[cfg(test)]
mod tests;
