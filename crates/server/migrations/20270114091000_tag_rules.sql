-- Rules that put tags on servers by themselves (ADR-0240).

-- A `*` and `?` pattern as a LIKE pattern, `%` and `_` taken literally.
CREATE FUNCTION tag_pattern(pattern text) RETURNS text
    LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
    RETURN replace(replace(replace(replace(replace(
        pattern, '\', '\\'), '%', '\%'), '_', '\_'), '*', '%'), '?', '_');

-- What puts a tag on a server by itself: every condition a rule sets
-- holds; any rule of the tag puts it.
CREATE TABLE tag_rules (
    id       uuid     PRIMARY KEY DEFAULT gen_random_uuid(),
    tag_id   uuid     NOT NULL REFERENCES tags (id) ON DELETE CASCADE,
    position smallint NOT NULL CHECK (position BETWEEN 0 AND 19),
    system   text     CHECK (system IN ('linux', 'debian', 'rhel', 'windows', 'device')),
    version  text     CHECK (char_length(version) BETWEEN 1 AND 256 AND version !~ '[[:cntrl:]]'),
    site_id  uuid     REFERENCES sites (id) ON DELETE CASCADE,
    hostname text     CHECK (char_length(hostname) BETWEEN 1 AND 256 AND hostname !~ '[[:cntrl:]]'),
    software text     CHECK (char_length(software) BETWEEN 1 AND 256 AND software !~ '[[:cntrl:]]'),
    service  text     CHECK (char_length(service) BETWEEN 1 AND 256 AND service !~ '[[:cntrl:]]'),
    CHECK (num_nonnulls(system, version, site_id, hostname, software, service) >= 1),
    UNIQUE (tag_id, position)
);
CREATE INDEX tag_rules_site_idx ON tag_rules (site_id) WHERE site_id IS NOT NULL;

-- When what rules read on the server's own row last changed, so they look
-- at it again within a minute. `last_seen_at` would not do: it moves every
-- minute for every connected agent.
ALTER TABLE servers ADD COLUMN facts_changed_at timestamptz NOT NULL DEFAULT now();

CREATE FUNCTION servers_facts_changed() RETURNS trigger
    LANGUAGE plpgsql AS $$
BEGIN
    IF (NEW.hostname, NEW.os_family, NEW.os_version, NEW.site_id, NEW.revoked_at)
       IS DISTINCT FROM (OLD.hostname, OLD.os_family, OLD.os_version, OLD.site_id, OLD.revoked_at)
    THEN
        NEW.facts_changed_at := now();
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER servers_facts_changed
    BEFORE UPDATE OF hostname, os_family, os_version, site_id, revoked_at ON servers
    FOR EACH ROW EXECUTE FUNCTION servers_facts_changed();
