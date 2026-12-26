-- Large imports (ADR-0146): an import can bring tens of thousands of
-- checks and thresholds in one transaction, and hold as many items.

-- One row of a server, site or tag bumps its own revision through the
-- primary key. `id = … OR id IN (…)` read every server, with every version
-- the transaction had made of them, for each row.
CREATE OR REPLACE FUNCTION sensor_configs_bump_revision() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP <> 'INSERT' THEN
        UPDATE sites SET sensor_revision = sensor_revision + 1 WHERE id = OLD.site_id;
        UPDATE servers SET sensor_revision = sensor_revision + 1 WHERE id = OLD.server_id;
        IF OLD.tag_id IS NOT NULL THEN
            UPDATE servers SET sensor_revision = sensor_revision + 1
            WHERE id IN (SELECT server_id FROM server_tags WHERE tag_id = OLD.tag_id);
        END IF;
    END IF;
    IF TG_OP <> 'DELETE' THEN
        UPDATE sites SET sensor_revision = sensor_revision + 1 WHERE id = NEW.site_id;
        UPDATE servers SET sensor_revision = sensor_revision + 1 WHERE id = NEW.server_id;
        IF NEW.tag_id IS NOT NULL THEN
            UPDATE servers SET sensor_revision = sensor_revision + 1
            WHERE id IN (SELECT server_id FROM server_tags WHERE tag_id = NEW.tag_id);
        END IF;
    END IF;
    RETURN NULL;
END;
$$;

CREATE OR REPLACE FUNCTION thresholds_bump_revision() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP <> 'INSERT' THEN
        UPDATE sites SET threshold_revision = threshold_revision + 1 WHERE id = OLD.site_id;
        UPDATE servers SET threshold_revision = threshold_revision + 1 WHERE id = OLD.server_id;
        IF OLD.tag_id IS NOT NULL THEN
            UPDATE servers SET threshold_revision = threshold_revision + 1
            WHERE id IN (SELECT server_id FROM server_tags WHERE tag_id = OLD.tag_id);
        END IF;
    END IF;
    IF TG_OP <> 'DELETE' THEN
        UPDATE sites SET threshold_revision = threshold_revision + 1 WHERE id = NEW.site_id;
        UPDATE servers SET threshold_revision = threshold_revision + 1 WHERE id = NEW.server_id;
        IF NEW.tag_id IS NOT NULL THEN
            UPDATE servers SET threshold_revision = threshold_revision + 1
            WHERE id IN (SELECT server_id FROM server_tags WHERE tag_id = NEW.tag_id);
        END IF;
    END IF;
    RETURN NULL;
END;
$$;

-- How many items of a preview fall in each list, so that the list of
-- imports does not read every item of each.
CREATE FUNCTION import_counts(items jsonb) RETURNS jsonb
LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT jsonb_build_object(
        'exact', count(*) FILTER (WHERE i->>'list' = 'exact'),
        'approximated', count(*) FILTER (WHERE i->>'list' = 'approximated'),
        'not_movable', count(*) FILTER (WHERE i->>'list' = 'not_movable'),
        'present', count(*) FILTER (WHERE (i->>'present')::boolean),
        'to_create', count(*) FILTER (
            WHERE jsonb_typeof(i->'create') = 'object' AND NOT coalesce((i->>'present')::boolean, false)
              AND i->>'list' <> 'not_movable'))
    FROM jsonb_array_elements(items) i
$$;
ALTER TABLE import_runs
    ADD COLUMN counts jsonb NOT NULL GENERATED ALWAYS AS (import_counts(items)) STORED;
