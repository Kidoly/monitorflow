-- A report schedule may send the report of the servers with a tag
-- (ADR-0240). It follows the tag: each report reads today's tags, so the
-- tag stays while a schedule names it.
ALTER TABLE report_schedules ADD COLUMN tag_id uuid REFERENCES tags (id);
CREATE INDEX report_schedules_tag_id_idx ON report_schedules (tag_id) WHERE tag_id IS NOT NULL;
