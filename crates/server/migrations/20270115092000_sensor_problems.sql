-- The checks an agent says do not work, with why: what its last
-- acknowledgement of its sensor configuration carried. Replaced whole by
-- the next one, so an empty list says every check works.
ALTER TABLE servers ADD COLUMN sensor_problems jsonb NOT NULL DEFAULT '[]';
COMMENT ON COLUMN servers.sensor_problems IS 'Checks the agent cannot run or read, as [{name, instance, message}], redacted.';
