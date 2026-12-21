-- A silence of a tag (ADR-0240): within a customer, or within everything,
-- it covers only the servers with the tag. It follows the tag, judged at
-- each event, so the API keeps the tag while a silence not ended names
-- it. Ended silences stay as history and may outlive the tag, so there is
-- no key: once the tag is gone they cover no server, as reports read
-- today's tags.
ALTER TABLE silences
    ADD COLUMN tag_id uuid,
    ADD CONSTRAINT silences_tag_within_a_customer_or_everything
        CHECK (tag_id IS NULL OR num_nonnulls(server_id, relay_id, site_id) = 0);
CREATE INDEX silences_tag_id_idx ON silences (tag_id) WHERE tag_id IS NOT NULL;

-- As before, and a silence of a tag covers a server only while it has the
-- tag; never a relay, a site or a customer as a whole.
CREATE OR REPLACE FUNCTION covering_silences(server uuid, relay uuid, site uuid, customer uuid,
                                             metric text, instance text)
RETURNS SETOF silences
LANGUAGE sql STABLE AS $$
    SELECT x.* FROM silences x
    WHERE x.starts_at <= now() AND coalesce(x.ended_at, x.ends_at) > now()
      AND (num_nonnulls(x.server_id, x.relay_id, x.site_id, x.customer_id) = 0
           OR x.server_id = server OR x.relay_id = relay
           OR x.site_id = site OR x.customer_id = customer)
      AND (x.tag_id IS NULL OR EXISTS (
           SELECT 1 FROM server_tags g WHERE g.tag_id = x.tag_id AND g.server_id = server))
      AND (x.checks IS NULL
           OR (metric IS NOT NULL AND server IS NOT NULL AND metric <> 'offline' AND EXISTS (
               SELECT 1 FROM jsonb_array_elements(x.checks) c
               WHERE check_covers(c ->> 'name', coalesce(c ->> 'instance', ''),
                                  metric, instance))))
$$;
