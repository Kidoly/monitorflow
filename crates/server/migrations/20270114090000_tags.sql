-- Tags on servers and devices (ADR-0240): a customer's or global, and
-- the servers carrying each.

CREATE TABLE tags (
    id          uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
    -- NULL: a global tag, which only global administrators manage.
    customer_id uuid        REFERENCES customers (id) ON DELETE CASCADE,
    name        text        NOT NULL CHECK (
        name = btrim(name) AND char_length(name) BETWEEN 1 AND 64 AND name !~ '[[:cntrl:]]'),
    color       text        NOT NULL DEFAULT 'gray' CHECK (
        color IN ('gray', 'blue', 'teal', 'green', 'yellow', 'orange', 'red', 'purple')),
    description text        NOT NULL DEFAULT '' CHECK (char_length(description) <= 500),
    -- When two tags of a server set the same check or threshold, the
    -- higher priority wins, then the first name.
    priority    smallint    NOT NULL DEFAULT 50 CHECK (priority BETWEEN 0 AND 100),
    created_by  uuid        REFERENCES users (id) ON DELETE SET NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now()
);

-- One name per customer and among global tags; the API also keeps a
-- customer's names apart from the global ones.
CREATE UNIQUE INDEX tags_name_key
    ON tags (COALESCE(customer_id, '00000000-0000-0000-0000-000000000000'::uuid), lower(name));
CREATE INDEX tags_customer_idx ON tags (customer_id);

-- The tags of each server, and how each came.
CREATE TABLE server_tags (
    server_id uuid    NOT NULL REFERENCES servers (id) ON DELETE CASCADE,
    tag_id    uuid    NOT NULL REFERENCES tags (id) ON DELETE CASCADE,
    by_hand   boolean NOT NULL DEFAULT false,
    by_rule   boolean NOT NULL DEFAULT false,
    PRIMARY KEY (server_id, tag_id),
    CHECK (by_hand OR by_rule)
);
CREATE INDEX server_tags_tag_idx ON server_tags (tag_id);

-- A customer's tag goes on that customer's servers only.
CREATE FUNCTION server_tags_one_customer() RETURNS trigger
    LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM tags t, servers s JOIN sites si ON si.id = s.site_id
        WHERE t.id = NEW.tag_id AND s.id = NEW.server_id
          AND t.customer_id IS NOT NULL AND t.customer_id <> si.customer_id
    ) THEN
        RAISE EXCEPTION 'a tag of one customer cannot go on a server of another'
            USING ERRCODE = 'check_violation', CONSTRAINT = 'server_tags_one_customer';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER server_tags_one_customer
    BEFORE INSERT OR UPDATE OF server_id, tag_id ON server_tags
    FOR EACH ROW EXECUTE FUNCTION server_tags_one_customer();
