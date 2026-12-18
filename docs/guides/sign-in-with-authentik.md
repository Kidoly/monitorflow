---
title: "How to sign in to MonitorFlow with authentik"
description: "Connect MonitorFlow to authentik over OpenID Connect: the provider and application in authentik, the provider in MonitorFlow, roles from groups and the usual errors."
slug: sign-in-with-authentik
lang: en
translation: connexion-avec-authentik
---

# How to sign in to MonitorFlow with authentik

This guide connects MonitorFlow to [authentik](https://goauthentik.io) over OpenID Connect.
Tested with authentik 2026.11 and MonitorFlow 0.13.1.

What holds for every provider, such as the local administrator or LDAP directories, is in [How to sign in to MonitorFlow with your own identity provider](sign-in-with-your-identity-provider.md).

## Before you start

- MonitorFlow must be reached at a stable address, preferably a DNS name rather than an IP address. The redirect URI depends on it: if the address changes, signing in through authentik breaks.
- You need an administrator of everything in MonitorFlow: only they open **Settings › Sign-in**.
- The central server must reach authentik over HTTPS, as browsers do. MonitorFlow refuses an issuer over `http://`.
- Keep both sides open: the redirect URI comes from MonitorFlow, the client ID and secret come from authentik.

## 1. In authentik

### Provider

*Applications › Providers › Create › OAuth2/OpenID Provider*

| Field | Value |
| --- | --- |
| Name | `Provider for MonitorFlow` |
| Authorization flow | `default-provider-authorization-implicit-consent` (or `default-provider-authorization-explicit-consent` to show a consent screen) |
| Client type | **Confidential** |
| Redirect URI | **strict** mode, `https://monitorflow.example.com/api/auth/oidc/callback`, copied from MonitorFlow (see step 2) |
| Signing key | an RSA certificate. Do not leave it empty: without a key, tokens are signed with HS256 and the client secret, and MonitorFlow refuses HS256. |
| Scopes | `openid`, `email`, `profile` (in authentik, `profile` carries the `groups` claim) |
| Grant types | **`authorization_code`** and **`refresh_token`** only |
| Subject mode | `Based on the User's hashed ID` (the default). Do not change it once accounts exist: MonitorFlow knows each person by this subject. |

**authentik 2026.8 and later.** A provider created through the API or a blueprint may have an empty list of *grant types*. authentik then answers `invalid_request` ("The request is otherwise malformed") as soon as the authorization request arrives. Tick `authorization_code` and `refresh_token`.

### Application

*Applications › Applications › Create*

- Name: `MonitorFlow`, slug: `monitorflow` (the slug is part of the issuer address)
- Provider: `Provider for MonitorFlow`
- Launch URL: `https://monitorflow.example.com/`

### Access

Bind a group (for example `monitorflow-admins`) to the application, in its *Policy / Group / User Bindings* tab. Without a binding, access depends on your instance's default: either everyone or nobody.

This binding decides whom authentik lets through. Each person's role in MonitorFlow then comes from their groups (step 3).

## 2. In MonitorFlow

**Settings › Sign-in › + Add › OpenID Connect**

| Field | Value |
| --- | --- |
| Name | `authentik` (the login page will show "Sign in with authentik") |
| Issuer address | `https://auth.example.com/application/o/monitorflow/`, where `monitorflow` is the application's slug. The final `/` is optional. |
| Client ID | the *Client ID* of the authentik provider |
| Client secret | the *Client Secret* of the authentik provider |
| Advanced › Scopes | `openid profile email`. The default, `openid profile email groups`, works too: MonitorFlow only asks for the scopes the provider announces. |
| Advanced › Groups claim | `groups`, the default |
| Advanced › Certificate authority | only if authentik shows a certificate a public authority did not sign (the authority, in PEM) |

1. Copy the **Redirect URI** it shows (**Copy** button) into the authentik provider.
2. Choose **Test then turn on**: MonitorFlow reads authentik's discovery document and signing keys, checks the client ID and secret, and saves the provider turned on only if the test passes. **Test connection** runs the test alone.
3. Keep the local administrator account: it still works when authentik is down.

The test does not go through authentik's login page. Once the groups are saved (step 3), try a real sign-in in a private browser window.

## 3. Give roles to groups

Once the provider is saved, the **Groups and roles** panel shows under its form; open it again later with **Edit** in the provider's **⋯** menu. While it is empty, nobody can sign in through authentik.

1. Choose **Add a group**.
2. Under **Group**, type the name of an authentik group as the `groups` claim sends it, for example `monitorflow-admins`. Upper and lower case do not matter.
3. Under **Role**, pick viewer, operator, approver or administrator.
4. If MonitorFlow has several sites or several customers, pick under **Where** what the role covers: **Everything**, a whole customer ("All of acme") or one site ("Site paris"). With a single site of a single company this choice does not show: the role covers everything.
5. Choose **Save groups**.

| Role | What it allows |
| --- | --- |
| Viewer | Sees servers, metrics and incidents. |
| Operator | Also changes alerts and checks, and runs updates. |
| Approver | Also approves low-impact AI commands. |
| Administrator | Also manages sites, install commands and, on everything, users. |

For example, at an MSP:

| Group | Role | Where |
| --- | --- | --- |
| `monitorflow-admins` | administrator | Everything |
| `monitorflow-ops` | operator | All of acme |
| `helpdesk-paris` | viewer | Site paris |

Then:

- At their first sign-in, MonitorFlow creates the account with the authentik username (`preferred_username`) and gives it the roles of all its groups in the list. Someone in both `monitorflow-ops` and `helpdesk-paris` gets operator on all of acme and viewer on site paris.
- Someone in none of these groups cannot sign in.
- Roles follow the groups at each sign-in. When you change the list, every account that came from authentik gets its new roles at once, and those left without any are signed out.
- Removing someone from a group in authentik counts at their next sign-in to MonitorFlow. To cut their access at once, choose **Disable** on their account under **Settings › Users and roles**: their sessions end.
- Under **Settings › Users and roles**, these accounts show "Signs in with authentik"; their roles cannot be changed by hand.

The "Give roles to groups" section of [How to sign in to MonitorFlow with your own identity provider](sign-in-with-your-identity-provider.md) gives the same rules for every provider.

## 4. Troubleshooting

| Symptom | Likely cause | Fix |
| --- | --- | --- |
| Back on MonitorFlow's login page with "The sign-in provider could not be reached or its answer was refused", and `error=invalid_request` ("The request is otherwise malformed") in the return address and the central server's log | No `authorization_code` grant type on the provider (authentik 2026.8 and later) | Tick `authorization_code` and `refresh_token` |
| authentik error page "Redirect URI Error" | The URI does not match exactly (IP address instead of the DNS name, port, slash) | Copy the URI from MonitorFlow again, in strict mode |
| authentik refuses access | The user is in no group bound to the application | Add the user to the group |
| The test fails: "Could not reach the provider: …" | The central server cannot resolve or reach the issuer, or does not trust its certificate | Internal DNS, NAT loopback, the **Certificate authority** field |
| The test fails: "The provider signs ID tokens only with HS256…" or "The provider publishes no signing key MonitorFlow can use…" | No signing key on the authentik provider | Pick a certificate under *Signing key* |
| The test fails: "The provider's token endpoint is not an https address" (or another endpoint) | authentik announces `http://` addresses, often behind a reverse proxy | Have the proxy send `X-Forwarded-Proto: https` to authentik |
| The test fails: "The provider refused the client ID or the client secret." | Wrong client ID or secret | Copy the client ID and secret again |
| Back on the login page with "The sign-in provider could not be reached or its answer was refused", though the test passed | Another refusal during the sign-in, such as a secret changed in authentik since | The central server's log gives the reason, on the "OpenID Connect sign-in failed" line |
| "Your account is in none of the groups that give access to MonitorFlow" | The `groups` claim is missing or empty, or none of the person's groups is under **Groups and roles** | Check the provider's `profile` scope, the group memberships and their names in MonitorFlow |
| "Another account already has your name" | A MonitorFlow account already has this username; MonitorFlow never joins an authentik account to an existing account by its name | Rename or remove the other account |
