-- Imports bring tags (ADR-0240): the tags an import made, and the tags it
-- put on servers by hand, which its undo takes off again.
ALTER TABLE import_created DROP CONSTRAINT import_created_object_check;
ALTER TABLE import_created ADD CONSTRAINT import_created_object_check
    CHECK (object IN ('server', 'check', 'threshold', 'silence', 'window', 'network_scan',
                      'channel', 'dependency', 'service', 'tag'));

-- A tag an import put on a server by hand, where it was not by hand
-- before. No reference to the placement: the undo takes off only what is
-- still there.
CREATE TABLE import_tag_placements (
    run_id    uuid NOT NULL REFERENCES import_runs (id) ON DELETE CASCADE,
    server_id uuid NOT NULL,
    tag_id    uuid NOT NULL,
    PRIMARY KEY (run_id, server_id, tag_id)
);
COMMENT ON TABLE import_tag_placements IS
    'Tags an import put on servers by hand, taken off again by its undo; see ADR-0240.';
