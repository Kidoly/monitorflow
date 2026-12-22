-- When the central server installs new releases by itself (ADR-0246): one
-- row, off until a global administrator turns it on.
CREATE TABLE server_auto_update (
    id          boolean     PRIMARY KEY DEFAULT true CHECK (id),
    enabled     boolean     NOT NULL DEFAULT false,
    -- Local time in `time_zone`, every day.
    start_time  time        NOT NULL DEFAULT '03:00',
    time_zone   text        NOT NULL DEFAULT 'UTC' CHECK (time_zone <> ''),
    -- The last change: a time that already started then waits for the next
    -- day.
    updated_at  timestamptz NOT NULL DEFAULT now(),
    -- The last day's look that is over, whether it found a release or not.
    last_run_at timestamptz
);
INSERT INTO server_auto_update DEFAULT VALUES;
