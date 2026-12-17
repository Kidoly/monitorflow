-- Files sessions (ADR-0198): the server's Files tab browses and moves
-- files through the agent's connection, as the account terminals run as.
-- Each is a remote session of the kind `files`, never recorded: the audit
-- log names every file read or changed instead.
ALTER TABLE remote_sessions DROP CONSTRAINT remote_sessions_kind_check;
ALTER TABLE remote_sessions
    ADD CONSTRAINT remote_sessions_kind_check CHECK (kind IN ('terminal', 'desktop', 'files'));
ALTER TABLE remote_sessions
    ADD CONSTRAINT remote_sessions_files_unrecorded CHECK (kind <> 'files' OR NOT recorded);

-- The largest file one transfer moves, from 1 MiB to 16 GiB. Agents get it
-- in the signed command and enforce it too.
ALTER TABLE remote_access_settings
    ADD COLUMN files_max_bytes bigint NOT NULL DEFAULT 1073741824
        CHECK (files_max_bytes BETWEEN 1048576 AND 17179869184);
