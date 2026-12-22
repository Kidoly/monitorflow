-- Package exclusions (ADR-0237): what updates leave alone, per site, per
-- server and per campaign, and the holds a host has of its own.

-- The rules of sites and servers, one row each. A campaign keeps its own
-- in campaigns.exclude.
CREATE TABLE package_exclusions (
    id         uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
    site_id    uuid        REFERENCES sites (id) ON DELETE CASCADE,
    server_id  uuid        REFERENCES servers (id) ON DELETE CASCADE,
    -- os (apt, dnf or Windows Update), winget, flatpak or snap.
    manager    text        NOT NULL CHECK (manager IN ('os', 'winget', 'flatpak', 'snap')),
    -- A name, or a pattern with `*`; checked by common::exclusion.
    pattern    text        NOT NULL CHECK (pattern <> '' AND octet_length(pattern) <= 400),
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((site_id IS NULL) <> (server_id IS NULL))
);
COMMENT ON TABLE package_exclusions IS 'Packages updates leave alone, per site or per server; see ADR-0237.';
CREATE UNIQUE INDEX package_exclusions_site_idx ON package_exclusions (site_id, manager, pattern)
    WHERE site_id IS NOT NULL;
CREATE UNIQUE INDEX package_exclusions_server_idx ON package_exclusions (server_id, manager, pattern)
    WHERE server_id IS NOT NULL;

-- [{"manager", "pattern"}], as the API takes them.
ALTER TABLE campaigns ADD COLUMN exclude jsonb NOT NULL DEFAULT '[]';

-- The agent applies ApplyUpdates.exclude (Hello.applies_exclusions).
ALTER TABLE servers ADD COLUMN applies_exclusions boolean NOT NULL DEFAULT false;

-- The host holds the package (apt-mark hold, dnf versionlock).
ALTER TABLE server_packages ADD COLUMN held boolean NOT NULL DEFAULT false;
