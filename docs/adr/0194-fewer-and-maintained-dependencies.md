# ADR-0194: Fewer and maintained dependencies

Date: 2026-12-02
Status: accepted

## Context

A survey of the Rust dependencies on 2026-12-02 (crates.io and the RustSec database) found one crate marked unmaintained (`rustls-pemfile`, RUSTSEC-2025-0134, its repository archived), two without a release for two years or more (`serde_norway`, `mime_guess`), three crates doing what a few functions of ours do (`png`, `crc`, `rpassword`), and features compiled where nothing uses them: tonic's server and router in the agent and the updater, sqlx's macros and migrations in the agent. Nothing stopped a new unmaintained crate from coming in.

## Decision

- tonic is a client in the workspace; the server and relays add `server` and `router`, and monitorflow-common's `grpc-server` feature gates what needs them. sqlx keeps its runtime and TLS in the workspace; each crate adds its databases, types, macros and migrations.
- PEM is read with the `PemObject` trait of rustls-pki-types, where rustls-pemfile's code went. The `pem` crate stays: rcgen, which writes our certificates, depends on it.
- YAML is read with serde-saphyr. Its limits on what aliases replay and on events and nodes, set from the text's size, replace our counting pass (the bound, one value per byte of the text plus a margin, is unchanged), and its errors do not quote the text.
- The mirror listener names the content types of what it serves (packages, repository metadata, compressions, signatures) and answers `application/octet-stream` otherwise.
- Desktop recordings (ADR-0192) keep 8-bit RGB PNG pictures, written by the server: signature, IHDR, one IDAT through flate2's zlib, IEND, crc32fast for the chunks.
- The relay buffer's CRC-32C (ADR-0027) is a short function of ours with the same values, so buffers written before stay readable; test fixtures use crc32fast.
- Passwords at the terminal are read through rustix's termios, echo restored on every path.

**New dependencies must be maintained**: recent releases or repository activity and no RustSec advisory; and a crate whose job is a few functions of ours is not added. The `Dependencies` workflow runs `cargo deny check advisories` (`deny.toml`) on pull requests that change a `Cargo.toml` or `Cargo.lock` and weekly on main: security advisories, unmaintained and unsound crates in what we ship fail it. Dev-dependencies are left out: IronRDP's client, used only by the tests against a real RDP service, brings `rsa`, `heapless` and others with advisories. chrono and chrono-tz (RUSTSEC-2026-0543, RUSTSEC-2026-0555) are ignored until they are replaced by jiff in their own pull request.

Weighed and kept: surge-ping (maintained; replacing it is an ICMP stack), if-addrs, snap, pdf-writer, msi, x509-parser, clap, reqwest over bare hyper, ldap3 and async-snmp. reqwest 0.13 is not taken yet: its `rustls` feature builds aws-lc-rs, a C library, and without it the platform's verifier replaces the roots we bundle, for no fewer crates (it still uses tower-http 0.6).

## Consequences

- Crates compiled per Linux binary: agent 259 to 250, relay 275 to 271, server 361 to 359, updater 182 to 176. serde-saphyr brings six crates for the two it replaces; the server loses png's fdeflate and a second miniz_oxide.
- `mime_guess` and `crc` remain in the tree through tower-http's `fs` feature and sqlx's migrations; we no longer use them ourselves.
- To watch: ldap3 (last release about 14 months ago), async-snmp (few users), arraydeque (through serde-saphyr, no release since 2023).
- A new advisory against a shipped crate fails the weekly run on main, not unrelated pull requests; the fix is its own pull request.
