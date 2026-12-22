-- Hash chain over the audit log (ADR-0236).
--
-- Every row written from now on gets `seq` (1, 2, ... without gaps),
-- `prev_hash` (the hash of the row before it) and `hash`, the SHA-256 of
-- `prev_hash` followed by the row's canonical text, all three set by the
-- trigger below whatever the INSERT says. Rows written before this
-- migration cannot get a hash: audit_log takes no UPDATE, not even here.
-- They keep NULL in the three columns and are covered together by the
-- anchor, a hash of all of them in `id` order, which the first chained row
-- takes as its `prev_hash`.
--
-- Nullable columns without a default rewrite no row. The ALTER TABLE holds
-- audit_log's ACCESS EXCLUSIVE lock until this migration commits, so no row
-- is written between the anchor and the trigger.

ALTER TABLE audit_log
    ADD COLUMN seq       bigint CHECK (seq >= 1),
    ADD COLUMN prev_hash bytea  CHECK (octet_length(prev_hash) = 32),
    ADD COLUMN hash      bytea  CHECK (octet_length(hash) = 32),
    ADD CONSTRAINT audit_log_chain_columns
        CHECK ((seq IS NULL) = (prev_hash IS NULL) AND (seq IS NULL) = (hash IS NULL));
COMMENT ON TABLE audit_log IS 'Append-only, hash-chained audit trail (ADR-0236). The app role has INSERT and SELECT only.';

-- The trigger reads the newest chained row from the first index, and the
-- verifier reads the chain from it in order; a second row with the same
-- `seq` is refused there, so the chain cannot fork even if a writer read
-- an old head. The second index holds the rows from before the chain; new
-- rows never enter it.
CREATE UNIQUE INDEX audit_log_seq_key ON audit_log (seq) WHERE seq IS NOT NULL;
CREATE INDEX audit_log_unchained_idx ON audit_log (id) WHERE seq IS NULL;

-- The text a row's hash covers after the previous hash (format 1): a jsonb
-- array, which PostgreSQL prints the same way for the same values, as for
-- the remediation history (ADR-0042). `seq` is null for rows from before
-- the chain. The server's verifier hashes this text itself.
CREATE FUNCTION audit_log_canonical(
    seq bigint, id bigint, occurred_at timestamptz, actor_kind text, actor_id text,
    action text, target_kind text, target_id text, details jsonb
) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT jsonb_build_array(
        1, seq, id,
        to_char(occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
        actor_kind, actor_id, action, target_kind, target_id, details
    )::text
$$;
COMMENT ON FUNCTION audit_log_canonical IS 'Canonical content of an audit_log row (format 1), hashed after the previous hash.';

CREATE FUNCTION audit_log_hash(prev bytea, e audit_log) RETURNS bytea
LANGUAGE sql STABLE AS $$
    SELECT sha256(prev || convert_to(audit_log_canonical(
        e.seq, e.id, e.occurred_at, e.actor_kind, e.actor_id, e.action,
        e.target_kind, e.target_id, e.details), 'UTF8'))
$$;

-- The anchor, in one row that never changes: how many rows came before
-- the chain, the largest of their IDs, and the hash of them all.
CREATE TABLE audit_log_chain (
    singleton      boolean     PRIMARY KEY DEFAULT true CHECK (singleton),
    anchor_rows    bigint      NOT NULL CHECK (anchor_rows >= 0),
    anchor_last_id bigint,
    anchor_hash    bytea       NOT NULL CHECK (octet_length(anchor_hash) = 32),
    anchored_at    timestamptz NOT NULL DEFAULT now(),
    CHECK ((anchor_rows = 0) = (anchor_last_id IS NULL))
);
COMMENT ON TABLE audit_log_chain IS 'Anchor of the audit_log hash chain: the rows from before it. See ADR-0236.';

-- The rows so far hashed one after the other in id order, from 32 zero
-- bytes, each as a row with no seq; 32 zero bytes for an empty log.
DO $$
DECLARE
    r    audit_log;
    n    bigint := 0;
    last bigint;
    h    bytea := decode(repeat('00', 32), 'hex');
BEGIN
    FOR r IN SELECT * FROM audit_log ORDER BY id LOOP
        h := audit_log_hash(h, r);
        n := n + 1;
        last := r.id;
    END LOOP;
    INSERT INTO audit_log_chain (anchor_rows, anchor_last_id, anchor_hash) VALUES (n, last, h);
END
$$;

-- Chains a new row after the newest one. The advisory lock lasts until the
-- writer's transaction ends, so writers queue on it, and the SELECT after
-- it, a statement of its own, sees the row the previous writer committed.
-- A write reads one index entry and one row, never the chain.
CREATE FUNCTION audit_log_chain_row() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    last_seq  bigint;
    last_hash bytea;
BEGIN
    PERFORM pg_advisory_xact_lock(hashtext('monitorflow.audit_log_chain'));
    SELECT seq, hash INTO last_seq, last_hash
    FROM audit_log WHERE seq IS NOT NULL ORDER BY seq DESC LIMIT 1;
    IF NOT FOUND THEN
        SELECT 0, anchor_hash INTO STRICT last_seq, last_hash FROM audit_log_chain;
    END IF;
    NEW.seq := last_seq + 1;
    NEW.prev_hash := last_hash;
    NEW.hash := audit_log_hash(last_hash, NEW);
    RETURN NEW;
END
$$;

CREATE TRIGGER audit_log_chain_row
    BEFORE INSERT ON audit_log
    FOR EACH ROW EXECUTE FUNCTION audit_log_chain_row();

CREATE FUNCTION audit_log_chain_frozen() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'audit_log_chain never changes: % is not allowed', TG_OP
        USING ERRCODE = 'insufficient_privilege';
END
$$;

CREATE TRIGGER audit_log_chain_frozen
    BEFORE UPDATE OR DELETE ON audit_log_chain
    FOR EACH ROW EXECUTE FUNCTION audit_log_chain_frozen();

CREATE TRIGGER audit_log_chain_no_truncate
    BEFORE TRUNCATE ON audit_log_chain
    FOR EACH STATEMENT EXECUTE FUNCTION audit_log_chain_frozen();
