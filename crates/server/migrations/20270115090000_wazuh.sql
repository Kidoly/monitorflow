-- The connection to Wazuh (ADR-0247): at most one per installation,
-- managed by global administrators. Its passwords are sealed (ADR-0125)
-- and never returned by the API.
CREATE TABLE wazuh_connections (
    id                    uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
    -- Always true: the unique index makes the table hold one row.
    single                boolean     NOT NULL DEFAULT true UNIQUE CHECK (single),
    enabled               boolean     NOT NULL DEFAULT true,
    -- The server API, like https://wazuh.example.com:55000.
    api_url               text        NOT NULL CHECK (api_url ~ '^https://' AND char_length(api_url) <= 2048),
    api_user              text        NOT NULL CHECK (char_length(api_user) BETWEEN 1 AND 200 AND api_user !~ '[[:cntrl:]]'),
    api_password          text        NOT NULL CHECK (api_password <> ''),
    -- SHA-256 of a certificate the machine's authorities do not trust.
    api_fingerprint       text,
    -- The indexer; without it, neither alerts nor vulnerabilities.
    indexer_url           text        CHECK (indexer_url ~ '^https://' AND char_length(indexer_url) <= 2048),
    indexer_user          text        CHECK (char_length(indexer_user) BETWEEN 1 AND 200 AND indexer_user !~ '[[:cntrl:]]'),
    indexer_password      text        CHECK (indexer_password <> ''),
    indexer_fingerprint   text,
    -- Where pages link to, never called.
    dashboard_url         text        CHECK (dashboard_url ~ '^https?://' AND char_length(dashboard_url) <= 2048),
    -- As the server API says it, like 4.14.12.
    version               text,
    api_success_at        timestamptz,
    -- The last failure and since when; NULL once it works again.
    api_error             text,
    api_error_reason      text,
    api_failing_since     timestamptz,
    -- Whether the channels were told of this failure.
    api_told              boolean     NOT NULL DEFAULT false,
    indexer_success_at    timestamptz,
    indexer_error         text,
    indexer_error_reason  text,
    indexer_failing_since timestamptz,
    indexer_told          boolean     NOT NULL DEFAULT false,
    -- When most agents were lost at once, and how many.
    outage_since          timestamptz,
    outage_agents         integer,
    -- When vulnerabilities were last counted; NULL when Wazuh has none
    -- for any agent, which says nothing about one.
    vulnerabilities_at    timestamptz,
    created_at            timestamptz NOT NULL DEFAULT now(),
    updated_at            timestamptz NOT NULL DEFAULT now(),
    CHECK ((indexer_url IS NULL) = (indexer_user IS NULL)
       AND (indexer_url IS NULL) = (indexer_password IS NULL)),
    CHECK ((outage_since IS NULL) = (outage_agents IS NULL))
);
COMMENT ON TABLE wazuh_connections IS
    'The Wazuh connection; passwords sealed (ADR-0125, ADR-0247).';

-- Wazuh's agents at the last pass, with their counts.
CREATE TABLE wazuh_agents (
    agent_id                 text        PRIMARY KEY,
    name                     text        NOT NULL,
    addresses                text[]      NOT NULL DEFAULT '{}',
    status                   text        NOT NULL,
    version                  text,
    platform                 text,
    groups                   text[]      NOT NULL DEFAULT '{}',
    last_keep_alive          timestamptz,
    -- Whether MonitorFlow ever saw it connected: only then can it be lost.
    seen_active              boolean     NOT NULL DEFAULT false,
    -- Since when it is not connected, as MonitorFlow saw it.
    lost_since               timestamptz,
    vulnerabilities_critical bigint      NOT NULL DEFAULT 0,
    vulnerabilities_high     bigint      NOT NULL DEFAULT 0,
    vulnerabilities_medium   bigint      NOT NULL DEFAULT 0,
    vulnerabilities_low      bigint      NOT NULL DEFAULT 0,
    -- Over the last hour.
    alerts_critical          bigint      NOT NULL DEFAULT 0,
    alerts_high              bigint      NOT NULL DEFAULT 0
);
COMMENT ON TABLE wazuh_agents IS 'Agents of the Wazuh connection at the last pass (ADR-0247).';

-- Which agent is on which server, and what a person decided.
CREATE TABLE wazuh_links (
    server_id  uuid        PRIMARY KEY REFERENCES servers (id) ON DELETE CASCADE,
    -- By MonitorFlow: 'auto', 'proposed' (waits for a person) and
    -- 'ambiguous' (several fit). By a person: 'manual', 'none' (no agent
    -- of the list is this server's) and 'excluded' (none is expected).
    state      text        NOT NULL CHECK (state IN ('auto', 'proposed', 'ambiguous', 'manual', 'none', 'excluded')),
    -- NULL on 'manual' when the chosen agent is gone.
    agent_id   text,
    agent_name text,
    -- What the match rests on.
    matched_by text        CHECK (matched_by IN ('name', 'address', 'person')),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK (state NOT IN ('auto', 'proposed') OR agent_id IS NOT NULL),
    CHECK (state IN ('auto', 'proposed', 'manual') OR agent_id IS NULL)
);
CREATE UNIQUE INDEX wazuh_links_agent ON wazuh_links (agent_id) WHERE agent_id IS NOT NULL;
COMMENT ON TABLE wazuh_links IS 'Servers matched to Wazuh agents (ADR-0247).';
