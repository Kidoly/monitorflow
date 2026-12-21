-- A campaign may target the servers of its customer with a tag (ADR-0240).
-- They are planned into batches when it is saved, and planned again from
-- the tag when it is edited or runs again, so the tag stays while a
-- campaign names it.
ALTER TABLE campaigns ADD COLUMN tag_id uuid REFERENCES tags (id);
CREATE INDEX campaigns_tag_id_idx ON campaigns (tag_id) WHERE tag_id IS NOT NULL;
