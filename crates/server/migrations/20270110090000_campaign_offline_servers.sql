-- Servers a campaign's commands never reached are set aside and tried again
-- at the following windows of the run, rather than counted as failed
-- (ADR-0200), when the campaign asks for it.
ALTER TABLE campaigns ADD COLUMN retry_offline boolean NOT NULL DEFAULT false;
COMMENT ON COLUMN campaigns.retry_offline IS
    'Set aside the servers its commands never reached and try them again at the following windows, rather than count them as failed. See ADR-0200.';

-- `aside_window`: the end of the window the server was first found offline
-- in (infinity for a campaign without windows). `aside_state`: `waiting`
-- for another window, or `given_up` once one more window did not reach it.
ALTER TABLE campaign_targets
    ADD COLUMN aside_window timestamptz,
    ADD COLUMN aside_state text,
    ADD CONSTRAINT campaign_targets_aside_state
        CHECK (aside_state IN ('waiting', 'given_up') AND aside_window IS NOT NULL
               OR aside_state IS NULL);
COMMENT ON COLUMN campaign_targets.aside_state IS
    'waiting: set aside, offline for a window, tried again at the next; given_up: one more window did not reach it either. See ADR-0200.';

ALTER TABLE campaign_run_targets
    ADD COLUMN aside_window timestamptz,
    ADD COLUMN aside_state text;
