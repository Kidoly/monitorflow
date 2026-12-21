# ADR-0245: Sign-in providers are left out of the public API

Date: 2026-12-21
Status: accepted; amends ADR-0101, ADR-0143 and ADR-0145

## Context

ADR-0145 put Settings › Sign-in in `/api/v1`, for a key with the "Administer" access, the reach "Everything" and the "administration" area. A sign-in provider maps its groups to roles. A key that could add one, or change its groups, could give a way in to MonitorFlow, as an administrator if it maps a group to that role, that outlives the key: revoking the key would not remove it. Display links and password links were left out of v1 for the same reason (ADR-0099, ADR-0101).

An audit of the sign-in code found this reach.

## Decision

- `identity-providers` is added to `v1::LEFT_OUT`, with this reason. Under `/api/v1` every method on `/identity-providers` answers 404, and the routes are removed from the OpenAPI document.
- The writes (`POST`, `PUT`, `DELETE`, the groups' `PUT`) and the connection test refuse a request made with a key (403) with `CurrentUser::in_person`, so the rule holds if a route is ever reached another way. The reads stay as they are for a person in the web interface.
- `POST /api/users/{id}/roles` stays in `/api/v1`. Granting a role to an account that has a password is within the reach of a key of a global administrator, and it is audited and revoked with the key's person. An account of a sign-in provider already refuses it (`refuse_external`).

## Consequences

An integration that set up providers through the API does it in the web interface instead. This is the only part of Settings left out of v1 besides what ADR-0101 and ADR-0143 already left out for a person in a browser.
