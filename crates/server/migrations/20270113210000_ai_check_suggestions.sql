-- Check suggestions by the AI (ADR-0239): their own switch, off by
-- default even when AI is on, and what the AI suggested for each server
-- until a person adds or refuses it.
ALTER TABLE server_settings
    ADD COLUMN ai_check_suggestions boolean NOT NULL DEFAULT false;

CREATE TABLE ai_check_suggestions (
    id             uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
    server_id      uuid        NOT NULL REFERENCES servers (id) ON DELETE CASCADE,
    asked_by       uuid        NOT NULL,
    asked_at       timestamptz NOT NULL DEFAULT now(),
    -- `provider/model`, as the audit log names it.
    source         text        NOT NULL CHECK (length(source) BETWEEN 1 AND 600),
    kind           text        NOT NULL CHECK (kind ~ '^[a-z][a-z0-9_]{0,63}$'),
    -- The check's name, as adding it by hand would make it.
    name           text        NOT NULL CHECK (name ~ '^[a-z][a-z0-9_]{0,63}$'),
    params         jsonb       NOT NULL CHECK (jsonb_typeof(params) = 'object'),
    interval_ms    bigint      NOT NULL CHECK (interval_ms BETWEEN 10000 AND 86400000),
    -- The alert's full metric name, `monitorflow_<name>_<suffix>`.
    metric         text        NOT NULL CHECK (length(metric) BETWEEN 1 AND 200),
    comparison     text        NOT NULL CHECK (comparison IN ('>', '>=', '<', '<=')),
    warning        double precision,
    critical       double precision,
    duration_s     integer     NOT NULL CHECK (duration_s BETWEEN 0 AND 86400),
    -- The AI's words: untrusted text, shown as text only.
    justification  text        NOT NULL CHECK (length(justification) BETWEEN 1 AND 300),
    state          text        NOT NULL DEFAULT 'open'
                               CHECK (state IN ('open', 'accepted', 'refused')),
    decided_by     uuid,
    decided_at     timestamptz,
    CONSTRAINT ai_check_suggestions_a_level
        CHECK (warning IS NOT NULL OR critical IS NOT NULL),
    CONSTRAINT ai_check_suggestions_decided
        CHECK ((state = 'open') = (decided_at IS NULL)
               AND (decided_by IS NULL OR decided_at IS NOT NULL))
);

CREATE INDEX ai_check_suggestions_server ON ai_check_suggestions (server_id, asked_at DESC);
