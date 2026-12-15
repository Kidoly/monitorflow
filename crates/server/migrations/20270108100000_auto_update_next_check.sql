-- When the automatic updater looks next for agents and relays to update
-- (ADR-0055): written after each pass by the instance that runs it, read
-- by GET /api/auto-update on any instance.
ALTER TABLE server_settings ADD COLUMN auto_update_next_check_at timestamptz;
COMMENT ON COLUMN server_settings.auto_update_next_check_at IS
    'When the automatic updater runs its next pass; NULL before its first. See ADR-0055.';
