//! The OpenAPI description of check suggestions by the AI (ADR-0239).
//! Merged into the document by [`super::openapi::build`]; the router in
//! `mod.rs` serves the routes.

#![allow(dead_code)] // The functions exist for their `#[utoipa::path]`.

use serde_json::json;
use utoipa::OpenApi;

use super::ai_suggestions;
use super::openapi::{Common, ErrorBody};

#[derive(OpenApi)]
#[openapi(
    paths(list_ai_suggestions, ask_ai_suggestions, refuse_ai_suggestion),
    components(schemas(ai_suggestions::SuggestionView)),
    modifiers(&Common),
)]
pub struct Doc;

fn suggestion() -> serde_json::Value {
    json!({
        "id": "0b6f1c6e-8d1a-4c35-9a52-3f1d2e7c4b10",
        "kind": "systemd",
        "name": "service_nginx",
        "params": {"units": "nginx.service"},
        "interval_ms": 60000,
        "metric": "monitorflow_service_nginx_active",
        "comparison": "<",
        "warning": null,
        "critical": 1,
        "duration_s": 120,
        "justification": "nginx serves the web site and no check watches it.",
        "source": "anthropic/claude-opus-5-5",
        "asked_by": "alice",
        "asked_at": "2027-01-13T09:30:00Z"
    })
}

#[utoipa::path(get, path = "/api/v1/servers/{id}/ai-suggestions", tag = "sensors",
    summary = "List the checks the AI suggested for a server",
    description = "The checks the AI suggested for the server that wait for a person, from the latest \
ask: each a check, as `POST /api/v1/servers/{id}/sensor_configs` takes it, and the alert on one of its \
metrics, as `POST /api/v1/servers/{id}/thresholds` takes it. `justification` is the AI's words: untrusted \
text, to show as text only. `available` says whether people may ask now: AI is set up and a global \
administrator switched check suggestions on (`PUT /api/v1/settings/ai/check-suggestions`). `asking` says \
whether an ask for this server runs.\n\n\
**Who**: any role on the server's site. **Area**: `alerts`.",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    responses(
        (status = 200, description = "The suggestions", body = ai_suggestions::SuggestionList,
            example = json!({"available": true, "asking": false, "suggestions": [suggestion()]})),
        (status = 403, description = "Outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`",
            body = ErrorBody),
    ))]
fn list_ai_suggestions() {}

#[utoipa::path(post, path = "/api/v1/servers/{id}/ai-suggestions", tag = "sensors",
    summary = "Ask the AI for the checks a server lacks",
    description = "Sends the AI what the server's agent found running, its checks and alerts, its \
incidents of the last 30 days, the checks recommended without AI and what the AI suggested before, \
redacted, and keeps the checks it suggests that are valid as if added by hand and that the server does \
not have. They replace the suggestions still waiting; nothing is added to the server. Each ask is one \
paid request to the AI provider, made only when asked: never on a schedule. One ask per server at a \
time; it can take a minute. Audited as `ai_check_suggestion.ask`, with the AI, the names kept and how \
many were left out. Not safe to repeat: each call asks again.\n\n\
**Who**: operator or above (\"Read and change\") on the server's site. **Area**: `alerts`.",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    responses(
        (status = 201, description = "What the AI suggested", body = ai_suggestions::Asked,
            example = json!({"suggestions": [suggestion()], "left_out": 1})),
        (status = 400, description = "The AI failed or did not answer; the message says why in plain \
words: `invalid`", body = ErrorBody),
        (status = 403, description = "The key may only read the server's site: `forbidden`; or outside \
the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`",
            body = ErrorBody),
        (status = 409, description = "Check suggestions are switched off, AI is off, or an ask for this \
server runs: `conflict`", body = ErrorBody),
    ))]
fn ask_ai_suggestions() {}

#[utoipa::path(post, path = "/api/v1/servers/{id}/ai-suggestions/{suggestion}/refuse", tag = "sensors",
    summary = "Refuse a check the AI suggested",
    description = "Refuses a suggestion waiting for a person: it leaves the list, and the AI sees it as \
refused at the next ask, so it does not suggest it again. Nothing is added to the server. Audited as \
`ai_check_suggestion.refuse`. Repeating it is 404: it no longer waits.\n\n\
**Who**: operator or above (\"Read and change\") on the server's site. **Area**: `alerts`.",
    params(
        ("id" = uuid::Uuid, Path, description = "The server"),
        ("suggestion" = uuid::Uuid, Path, description = "The suggestion"),
    ),
    responses(
        (status = 204, description = "Refused"),
        (status = 403, description = "The key may only read the server's site: `forbidden`; or outside \
the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server, outside the key's reach, or no suggestion waiting \
with this ID: `not_found`", body = ErrorBody),
    ))]
fn refuse_ai_suggestion() {}
