-- Package repositories assigned to a site or a server (ADR-0238). A
-- server gets its site's and its own.
CREATE TABLE package_repository_assignments (
    id            uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
    -- An assigned repository is not removed: NO ACTION, checked at the end
    -- of the statement, so removing its customer still removes both.
    repository_id uuid        NOT NULL REFERENCES package_repositories (id),
    site_id       uuid        REFERENCES sites (id) ON DELETE CASCADE,
    server_id     uuid        REFERENCES servers (id) ON DELETE CASCADE,
    created_at    timestamptz NOT NULL DEFAULT now(),
    CHECK ((site_id IS NULL) <> (server_id IS NULL))
);
COMMENT ON TABLE package_repository_assignments IS 'Repositories servers install from, per site or per server; see ADR-0238.';
CREATE UNIQUE INDEX package_repository_assignments_site_idx
    ON package_repository_assignments (site_id, repository_id) WHERE site_id IS NOT NULL;
CREATE UNIQUE INDEX package_repository_assignments_server_idx
    ON package_repository_assignments (server_id, repository_id) WHERE server_id IS NOT NULL;
CREATE INDEX package_repository_assignments_repository_idx
    ON package_repository_assignments (repository_id);

-- The agent writes direct repositories (Hello.direct_repositories).
ALTER TABLE servers ADD COLUMN direct_repositories boolean NOT NULL DEFAULT false;

-- A `configure_sources` that carries assigned repositories: the digest of
-- what was assigned, as in its payload (ConfigureSources.repositories_revision).
ALTER TABLE commands ADD COLUMN repositories_revision text;
CREATE INDEX commands_repositories_idx ON commands (server_id)
    WHERE repositories_revision IS NOT NULL;
