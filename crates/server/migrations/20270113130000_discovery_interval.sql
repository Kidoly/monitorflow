-- How often the agents of a site look at what runs on their machine, and
-- "Scan now" for one server (ADR-0232). Both go down to agents in a
-- DiscoverySettings envelope.
ALTER TABLE sites ADD COLUMN discovery_interval_s integer NOT NULL DEFAULT 300
    CHECK (discovery_interval_s BETWEEN 60 AND 86400);
COMMENT ON COLUMN sites.discovery_interval_s IS
    'Seconds between two looks of the site''s agents at what runs, 60 to 86400; see ADR-0232.';

-- Set from each Hello: older agents ignore DiscoverySettings.
ALTER TABLE servers ADD COLUMN discovery_settings boolean NOT NULL DEFAULT false;
COMMENT ON COLUMN servers.discovery_settings IS
    'The agent said in its last Hello that it applies DiscoverySettings; see ADR-0232.';

-- The latest "Scan now" of each server, replaced by the next one.
CREATE TABLE discovery_scans (
    server_id    uuid        PRIMARY KEY REFERENCES servers (id) ON DELETE CASCADE,
    scan_id      uuid        NOT NULL,
    requested_at timestamptz NOT NULL DEFAULT now(),
    -- When the agent's report for this scan came; NULL while it waits.
    answered_at  timestamptz
);
COMMENT ON TABLE discovery_scans IS 'Latest "Scan now" per server and whether the agent answered it; see ADR-0232.';
