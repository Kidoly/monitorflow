-- The keys a mirror checks its upstream with (ADR-0238). A mirror with
-- none uses the shared upstream-keyring.gpg, as before; one with keys
-- trusts those and no other, so the key of one vendor never vouches for
-- another vendor's repository.
CREATE TABLE mirror_upstream_keys (
    mirror_id   uuid        NOT NULL REFERENCES mirrors (id) ON DELETE CASCADE,
    -- Uppercase hex of the primary key: 40 digits (v4) or 64 (v5, v6).
    fingerprint text        NOT NULL CHECK (fingerprint ~ '^([0-9A-F]{40}|[0-9A-F]{64})$'),
    -- The checked packets, re-armored canonically.
    armored     text        NOT NULL CHECK (armored LIKE '-----BEGIN PGP PUBLIC KEY BLOCK-----%'),
    created_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (mirror_id, fingerprint)
);
COMMENT ON TABLE mirror_upstream_keys IS 'OpenPGP public keys of a mirror''s own upstream keyring. See ADR-0238.';
