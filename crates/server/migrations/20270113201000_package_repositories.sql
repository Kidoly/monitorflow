-- Package repositories of any kind (ADR-0238): an apt source or a dnf
-- repository, its signing key and optional credentials, downloaded by
-- servers directly or copied by a mirror of this install.
CREATE TABLE package_repositories (
    id              uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
    -- The customer of a direct repository; NULL for one copied by a
    -- mirror, shared by every customer like mirrors are.
    customer_id     uuid        REFERENCES customers (id) ON DELETE CASCADE,
    name            text        NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    -- Names its files on servers, `monitorflow-<slug>`, and its mirror.
    slug            text        NOT NULL CHECK (slug ~ '^[a-z0-9][a-z0-9._-]{0,63}$'),
    family          text        NOT NULL CHECK (family IN ('apt', 'dnf')),
    delivery        text        NOT NULL CHECK (delivery IN ('direct', 'mirror')),
    -- No userinfo, query or fragment: credentials go in `secret`.
    url             text        NOT NULL CHECK (url ~ '^https?://[^/@?#]+(/[^@?#]*)?$'),
    suite           text        NOT NULL DEFAULT '',
    components      text[]      NOT NULL DEFAULT '{}',
    architectures   text[]      NOT NULL DEFAULT '{}',
    key_fingerprint text        NOT NULL CHECK (key_fingerprint ~ '^([0-9A-F]{40}|[0-9A-F]{64})$'),
    key_armored     text        NOT NULL CHECK (key_armored LIKE '-----BEGIN PGP PUBLIC KEY BLOCK-----%'),
    -- Sealed `{"username", "password"}` (ADR-0125); NULL without.
    secret          text,
    -- The template it was filled from.
    template        text,
    -- The mirror copying it.
    mirror_id       uuid        UNIQUE REFERENCES mirrors (id) ON DELETE CASCADE,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    CHECK ((delivery = 'direct') = (customer_id IS NOT NULL)),
    CHECK (delivery = 'mirror' OR mirror_id IS NULL),
    CHECK (
        (family = 'apt' AND suite <> '')
        OR (family = 'dnf' AND suite = '' AND cardinality(components) = 0 AND cardinality(architectures) = 0)
    )
);
-- One short name per customer, and one among shared repositories.
CREATE UNIQUE INDEX package_repositories_slug
    ON package_repositories (COALESCE(customer_id, '00000000-0000-0000-0000-000000000000'::uuid), slug);
CREATE INDEX package_repositories_customer ON package_repositories (customer_id);
COMMENT ON TABLE package_repositories IS 'apt and dnf repositories servers install from, directly or through a mirror. See ADR-0238.';
