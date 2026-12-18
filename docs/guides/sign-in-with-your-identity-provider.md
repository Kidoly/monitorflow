---
title: "How to sign in to MonitorFlow with your own identity provider"
description: "Let your colleagues sign in to MonitorFlow with the accounts and second factor they already have: OpenID Connect (Entra ID, Google, Keycloak, authentik) or an LDAP directory over TLS."
slug: sign-in-with-your-identity-provider
lang: en
translation: connexion-avec-votre-fournisseur
---

# How to sign in to MonitorFlow with your own identity provider

Your colleagues already have an account, a password and a second factor in your company's identity provider. MonitorFlow can use them: people sign in with that account, their role in MonitorFlow comes from their groups, and someone who leaves the group, or the company, loses access without anyone touching MonitorFlow.

## What you need

- A global administrator of MonitorFlow (an administrator of everything).
- One of:
  - an **OpenID Connect** provider: Microsoft Entra ID, Google, Okta, Keycloak, authentik, Zitadel or any other that follows the standard;
  - an **LDAP directory** reachable over **LDAPS** (port 636) or **StartTLS** (port 389): Active Directory, OpenLDAP, FreeIPA. Plain LDAP is refused.
- The groups that should get a role in MonitorFlow, such as `monitorflow-admins` and `helpdesk`.

Your own MonitorFlow account keeps its password: it is the **local administrator**, the way in when the provider is down. MonitorFlow always keeps at least one.

## Add an OpenID Connect provider

1. In MonitorFlow, open **Settings › Sign-in**, choose **+ Add**, then **OpenID Connect**. Copy the **Redirect URI** it shows, `https://<your MonitorFlow>/api/auth/oidc/callback`: the address of the web interface (the server's `web_url`, else `https://` and its first server name) followed by `/api/auth/oidc/callback`.
2. In your provider, create a client (an application) for MonitorFlow:
   - **Keycloak**: Clients › Create client, type OpenID Connect, client authentication on, standard flow only. Paste the redirect URI. Under Client scopes › dedicated scope, add a "Group Membership" mapper named `groups` with "Full group path" off.
   - **authentik**: Applications › Create with provider, OAuth2/OpenID, confidential, redirect URI in strict mode, a signing key (RS256). The `profile` scope already sends the groups. Step by step: [How to sign in to MonitorFlow with authentik](sign-in-with-authentik.md).
   - **Entra ID**: App registrations › New registration, web redirect URI, then Token configuration › Add groups claim (security groups) and a client secret.
3. Back in MonitorFlow, fill in the **Name** (the button will say "Sign in with" it), the **Issuer address**, the **Client ID** and the **Client secret**. The issuer is the address of the provider's discovery document without `/.well-known/openid-configuration`, for example `https://id.example.com/realms/acme` for Keycloak or `https://auth.example.com/application/o/monitorflow/` for authentik.
4. If your provider's certificate comes from a private certificate authority, paste that authority under **Advanced**, in **Certificate authority**.
5. Choose **Test then turn on**. MonitorFlow reads the discovery document and the signing keys, checks the client ID and secret, and saves the provider turned on only if the test passes. **Test connection** runs the test alone, and **Save without turning on** keeps the provider off.

## Add an LDAP directory

1. Open **Settings › Sign-in**, choose **+ Add**, then **LDAP directory**. Under **Directory**, pick **Active Directory** or **OpenLDAP and others**: the filters follow.
2. Fill in the **Directory address** (`ldaps://dc1.example.com`, or `ldap://dc1.example.com` with StartTLS), a **Service account** that may search people and groups, its password and the **People base**. Under **Advanced**, fill in the **Groups base** (left empty, groups are searched under the people base), and keep **Count groups inside groups** on if your groups contain other groups.
3. Choose **Test connection**. To see what a person would get, type their directory username and password under **Advanced**, in **Try a person (optional)**: the test shows their groups and the roles they would have. Nothing is saved.
4. Choose **Test then turn on**.

People of a directory sign in with the usual form, with their directory username and password.

## Give roles to groups

Once the provider is saved, **Groups and roles** shows under its form (open it again later with **Edit** in the provider's **⋯** menu). Choose **Add a group** for each group, then **Save groups**. Each line has a **Group**, its name as the provider sends it, and a **Role** (viewer, operator, approver or administrator). With more than one site or customer, **Where** limits the role to a place: everything or one site, and for an MSP also a customer with all its sites. With a single site there is nothing to pick until a second site exists: the role applies to everything.

- Someone in none of these groups cannot sign in.
- If someone's groups give roles on one site and nowhere else, they see that site alone.
- Roles follow the groups at each sign-in. When you change this list, everyone who signs in through the provider gets their new roles at once, and those left without any are signed out.
- Their accounts are created at their first sign-in. Under **Settings › Users and roles** they show "Signs in with" the provider; their roles cannot be changed by hand, and they have no password in MonitorFlow.

## When something goes wrong

- **"The sign-in provider could not be reached"**: the provider is down or its certificate changed. Sign in with the local administrator, then run **Test connection** again.
- **"Your account is in none of the groups that give access"**: add the person to a group under **Groups and roles**, or check the group's name in the provider.
- **"Another account already has your name"**: MonitorFlow never joins a provider's account to an existing account by its name, as that would let the provider take it over. Rename or remove the other account.
- Every change of these settings, and every sign-in through a provider, is in the audit log.
