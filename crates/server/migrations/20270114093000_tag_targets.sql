-- Tags as targets (ADR-0240). An automation rule may take only the events
-- of servers with a tag. It follows the tag, so the tag cannot go while a
-- rule names it: the API refuses and names the rules, and the key stops
-- the rest.
ALTER TABLE automation_rules ADD COLUMN tag_id uuid REFERENCES tags (id);
CREATE INDEX automation_rules_tag_id_idx ON automation_rules (tag_id) WHERE tag_id IS NOT NULL;
