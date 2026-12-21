-- The Processes, Services and Registry tabs (ADR-0241): each opens a
-- remote session of its own kind, never recorded, as files sessions are.
-- The audit log names every change instead.
ALTER TABLE remote_sessions DROP CONSTRAINT remote_sessions_kind_check;
ALTER TABLE remote_sessions
    ADD CONSTRAINT remote_sessions_kind_check
        CHECK (kind IN ('terminal', 'desktop', 'files', 'processes', 'services', 'registry'));
ALTER TABLE remote_sessions
    ADD CONSTRAINT remote_sessions_tools_unrecorded
        CHECK (kind NOT IN ('processes', 'services', 'registry') OR NOT recorded);
