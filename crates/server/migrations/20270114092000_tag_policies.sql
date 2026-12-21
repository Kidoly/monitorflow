-- A tag's checks and thresholds (ADR-0240): a layer between the site and
-- the server. A row belongs to exactly one of a site, a server or a tag.
-- A tag's checks run on agents: probe checks stay a server's own.

ALTER TABLE sensor_configs ADD COLUMN tag_id uuid REFERENCES tags (id) ON DELETE CASCADE;
ALTER TABLE sensor_configs DROP CONSTRAINT sensor_configs_check1;
ALTER TABLE sensor_configs ADD CONSTRAINT sensor_configs_owner
    CHECK (num_nonnulls(site_id, server_id, tag_id) = 1);
-- Same name: inserts name it in ON CONFLICT.
ALTER TABLE sensor_configs DROP CONSTRAINT sensor_configs_key;
ALTER TABLE sensor_configs ADD CONSTRAINT sensor_configs_key
    UNIQUE NULLS NOT DISTINCT (site_id, server_id, tag_id, name, instance);
CREATE INDEX sensor_configs_tag_id_idx ON sensor_configs (tag_id) WHERE tag_id IS NOT NULL;

ALTER TABLE thresholds ADD COLUMN tag_id uuid REFERENCES tags (id) ON DELETE CASCADE;
ALTER TABLE thresholds DROP CONSTRAINT thresholds_check;
ALTER TABLE thresholds ADD CONSTRAINT thresholds_owner
    CHECK (num_nonnulls(site_id, server_id, tag_id) = 1);
ALTER TABLE thresholds DROP CONSTRAINT thresholds_key;
ALTER TABLE thresholds ADD CONSTRAINT thresholds_key
    UNIQUE NULLS NOT DISTINCT (site_id, server_id, tag_id, metric, instance, kind);
CREATE INDEX thresholds_tag_id_idx ON thresholds (tag_id) WHERE tag_id IS NOT NULL;

-- A change of a tag's row reaches the servers carrying the tag.
CREATE OR REPLACE FUNCTION sensor_configs_bump_revision() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP <> 'INSERT' THEN
        UPDATE sites SET sensor_revision = sensor_revision + 1 WHERE id = OLD.site_id;
        UPDATE servers SET sensor_revision = sensor_revision + 1
        WHERE id = OLD.server_id
           OR id IN (SELECT server_id FROM server_tags WHERE tag_id = OLD.tag_id);
    END IF;
    IF TG_OP <> 'DELETE' THEN
        UPDATE sites SET sensor_revision = sensor_revision + 1 WHERE id = NEW.site_id;
        UPDATE servers SET sensor_revision = sensor_revision + 1
        WHERE id = NEW.server_id
           OR id IN (SELECT server_id FROM server_tags WHERE tag_id = NEW.tag_id);
    END IF;
    RETURN NULL;
END;
$$;

CREATE OR REPLACE FUNCTION thresholds_bump_revision() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP <> 'INSERT' THEN
        UPDATE sites SET threshold_revision = threshold_revision + 1 WHERE id = OLD.site_id;
        UPDATE servers SET threshold_revision = threshold_revision + 1
        WHERE id = OLD.server_id
           OR id IN (SELECT server_id FROM server_tags WHERE tag_id = OLD.tag_id);
    END IF;
    IF TG_OP <> 'DELETE' THEN
        UPDATE sites SET threshold_revision = threshold_revision + 1 WHERE id = NEW.site_id;
        UPDATE servers SET threshold_revision = threshold_revision + 1
        WHERE id = NEW.server_id
           OR id IN (SELECT server_id FROM server_tags WHERE tag_id = NEW.tag_id);
    END IF;
    RETURN NULL;
END;
$$;

-- A tag put on or taken off a server changes what it runs and how it is
-- judged, when the tag has checks or thresholds. Once per statement: the
-- rules of tags put and take many at a time.
CREATE FUNCTION server_tags_bump_revisions() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    UPDATE servers s
    SET sensor_revision = s.sensor_revision + c.checks::int,
        threshold_revision = s.threshold_revision + c.alerts::int
    FROM (SELECT ch.server_id,
                 bool_or(EXISTS (SELECT 1 FROM sensor_configs sc WHERE sc.tag_id = ch.tag_id))
                     AS checks,
                 bool_or(EXISTS (SELECT 1 FROM thresholds t WHERE t.tag_id = ch.tag_id))
                     AS alerts
          FROM changed ch
          GROUP BY ch.server_id) c
    WHERE s.id = c.server_id AND (c.checks OR c.alerts);
    RETURN NULL;
END;
$$;

CREATE TRIGGER server_tags_added
    AFTER INSERT ON server_tags REFERENCING NEW TABLE AS changed
    FOR EACH STATEMENT EXECUTE FUNCTION server_tags_bump_revisions();
CREATE TRIGGER server_tags_removed
    AFTER DELETE ON server_tags REFERENCING OLD TABLE AS changed
    FOR EACH STATEMENT EXECUTE FUNCTION server_tags_bump_revisions();

-- A new priority or name may change which of two tags wins.
CREATE FUNCTION tags_bump_revisions() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    checks boolean := EXISTS (SELECT 1 FROM sensor_configs WHERE tag_id = NEW.id);
    alerts boolean := EXISTS (SELECT 1 FROM thresholds WHERE tag_id = NEW.id);
BEGIN
    IF checks OR alerts THEN
        UPDATE servers s
        SET sensor_revision = s.sensor_revision + checks::int,
            threshold_revision = s.threshold_revision + alerts::int
        FROM server_tags st
        WHERE st.tag_id = NEW.id AND s.id = st.server_id;
    END IF;
    RETURN NULL;
END;
$$;

CREATE TRIGGER tags_bump_revisions
    AFTER UPDATE OF priority, name ON tags
    FOR EACH ROW
    WHEN (OLD.priority IS DISTINCT FROM NEW.priority OR lower(OLD.name) IS DISTINCT FROM lower(NEW.name))
    EXECUTE FUNCTION tags_bump_revisions();
