-- Links MonitorFlow adds itself between two checks of one server that fail
-- for the same cause (ADR-0249): a port behind the service that listens on
-- it, a website behind its port. Add-only.

-- Why MonitorFlow added the dependency; NULL for one set by a person or an
-- import.
ALTER TABLE dependencies
    ADD COLUMN reason text CHECK (reason IN ('same_service', 'same_address')),
    -- Only between two checks of one server.
    ADD CONSTRAINT dependencies_link CHECK (
        reason IS NULL
        OR (parent_server_id = server_id
            AND check_name IS NOT NULL AND parent_check_name IS NOT NULL));

-- A link someone removed: MonitorFlow never adds it again. Adding the same
-- dependency by hand forgets the refusal.
CREATE TABLE dependency_refusals (
    server_id             uuid        NOT NULL REFERENCES servers (id) ON DELETE CASCADE,
    check_name            text        NOT NULL,
    check_instance        text        NOT NULL DEFAULT '',
    parent_check_name     text        NOT NULL,
    parent_check_instance text        NOT NULL DEFAULT '',
    refused_by            uuid        REFERENCES users (id) ON DELETE SET NULL,
    refused_at            timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (server_id, check_name, check_instance, parent_check_name, parent_check_instance)
);
COMMENT ON TABLE dependency_refusals IS
    'Links between checks that someone removed and MonitorFlow must not add again; see ADR-0249.';
