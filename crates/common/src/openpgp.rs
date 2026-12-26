//! Just enough OpenPGP (RFC 9580) to check a repository signing key
//! before anyone trusts it (ADR-0032, ADR-0238): read one public key,
//! ASCII-armored or binary as vendors publish them, walk its packets, and
//! compute the primary key's fingerprint. Signatures are not checked here;
//! gpg, apt and rpm do that with the key once it is installed.

use base64::Engine;
use ring::digest;

const BEGIN: &str = "-----BEGIN PGP PUBLIC KEY BLOCK-----";
const END: &str = "-----END PGP PUBLIC KEY BLOCK-----";

/// Packet tags a public key may hold: signature, public key, user ID,
/// public subkey, user attribute. Anything else, a secret key in
/// particular, is refused.
const ALLOWED_TAGS: [u8; 5] = [2, 6, 13, 14, 17];
const TAG_PUBLIC_KEY: u8 = 6;
const TAG_USER_ID: u8 = 13;

/// Largest key accepted, armored or not: real repository keys are a few
/// KiB, signatures included.
pub const MAX_KEY_BYTES: usize = 256 * 1024;

/// Why a key was refused; one line, safe to show.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct KeyError(pub String);

fn error(message: impl Into<String>) -> KeyError {
    KeyError(message.into())
}

/// A checked public key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    /// Uppercase hex: 40 digits for a version 4 key, 64 for 5 and 6.
    pub fingerprint: String,
    /// The packets, re-armored canonically: nothing outside the block, so
    /// what is installed or stored is exactly what was checked.
    pub armored: String,
    /// The same packets, as a binary keyring file holds them.
    pub binary: Vec<u8>,
    /// Its user IDs, such as `Docker Release (CE deb) <docker@docker.com>`,
    /// for a person to recognise it.
    pub user_ids: Vec<String>,
}

/// Reads one public key from `data`: an armored block, with any text
/// around it, or the binary packets a `.gpg` file holds.
pub fn parse(data: &[u8]) -> Result<PublicKey, KeyError> {
    from_packets(packets(data)?)
}

/// The key with `expected` as primary fingerprint in `data`, which may
/// hold several keys, in one armored block or in several one after the
/// other as nginx publishes its own.
pub fn select(data: &[u8], expected: &str) -> Result<PublicKey, KeyError> {
    let expected = normalize_fingerprint(expected)?;
    let packets = all_packets(data)?;
    let mut starts = Vec::new();
    let mut rest = packets.as_slice();
    while !rest.is_empty() {
        let (tag, _, after) = packet(rest)?;
        if tag == TAG_PUBLIC_KEY || starts.is_empty() {
            starts.push(packets.len() - rest.len());
        }
        rest = after;
    }
    let mut found = Vec::new();
    for (i, start) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(packets.len());
        let key = from_packets(packets[*start..end].to_vec())?;
        if key.fingerprint == expected {
            return Ok(key);
        }
        found.push(key.fingerprint);
    }
    Err(error(format!(
        "fingerprint is {}, expected {expected}",
        found.join(", ")
    )))
}

/// The binary packets in `data`, armored or not.
fn packets(data: &[u8]) -> Result<Vec<u8>, KeyError> {
    if data.len() > MAX_KEY_BYTES {
        return Err(error("the key is larger than 256 KiB"));
    }
    match std::str::from_utf8(data) {
        Ok(text) if text.contains(BEGIN) => dearmor(text),
        _ if data.first().is_some_and(|b| b & 0x80 != 0) => Ok(data.to_vec()),
        _ => Err(error("this is not an OpenPGP public key")),
    }
}

/// [`packets`] of every armored block in `data`, one after the other.
fn all_packets(data: &[u8]) -> Result<Vec<u8>, KeyError> {
    let blocks = match std::str::from_utf8(data) {
        Ok(text) if data.len() <= MAX_KEY_BYTES => text.split_inclusive(END),
        _ => return packets(data),
    };
    let mut all = Vec::new();
    for block in blocks.filter(|block| block.contains(BEGIN)) {
        all.extend(dearmor(block)?);
    }
    if all.is_empty() {
        return packets(data);
    }
    Ok(all)
}

fn from_packets(packets: Vec<u8>) -> Result<PublicKey, KeyError> {
    let (fingerprint, user_ids) = primary(&packets)?;
    Ok(PublicKey {
        fingerprint,
        armored: armor(&packets),
        user_ids,
        binary: packets,
    })
}

/// [`parse`], then checks the primary key has `expected` as fingerprint
/// (hex, any case, spaces ignored).
pub fn verify(data: &[u8], expected: &str) -> Result<PublicKey, KeyError> {
    let expected = normalize_fingerprint(expected)?;
    let key = parse(data)?;
    if key.fingerprint != expected {
        return Err(error(format!(
            "fingerprint is {}, expected {expected}",
            key.fingerprint
        )));
    }
    Ok(key)
}

/// `value` as uppercase hex without spaces, when it is 40 or 64 hex
/// digits.
pub fn normalize_fingerprint(value: &str) -> Result<String, KeyError> {
    let hex: String = value.chars().filter(|c| !c.is_whitespace()).collect();
    if !matches!(hex.len(), 40 | 64) || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(error("expected fingerprint is not 40 or 64 hex digits"));
    }
    Ok(hex.to_ascii_uppercase())
}

/// The binary packets of the single armored block in `text`.
fn dearmor(text: &str) -> Result<Vec<u8>, KeyError> {
    if text.matches(BEGIN).count() != 1 {
        return Err(error("expected exactly one public key block"));
    }
    let mut lines = text.lines().map(str::trim_end);
    lines
        .find(|line| *line == BEGIN)
        .ok_or_else(|| error("no public key block"))?;
    // Armor headers, like `Comment:`, end at the first blank line.
    for line in lines.by_ref() {
        if line.is_empty() {
            break;
        }
        if !line.contains(": ") {
            return Err(error("malformed armor header"));
        }
    }
    let mut body = String::new();
    let mut checksum = None;
    let mut ended = false;
    for line in lines.by_ref() {
        if line == END {
            ended = true;
            break;
        }
        match line.strip_prefix('=') {
            Some(crc) if checksum.is_none() => checksum = Some(crc.to_owned()),
            Some(_) => return Err(error("more than one armor checksum")),
            None if checksum.is_some() => return Err(error("data after the armor checksum")),
            None => body.push_str(line.trim()),
        }
    }
    if !ended {
        return Err(error("public key block is not terminated"));
    }
    let engine = base64::engine::general_purpose::STANDARD;
    let packets = engine
        .decode(&body)
        .map_err(|_| error("invalid base64 in key"))?;
    if let Some(crc) = checksum {
        let crc = engine
            .decode(crc)
            .map_err(|_| error("invalid armor checksum"))?;
        if crc != crc24(&packets).to_be_bytes()[1..] {
            return Err(error("armor checksum mismatch"));
        }
    }
    Ok(packets)
}

/// Fingerprint of the only primary key in `packets`, which must all be of
/// an allowed tag, and the user IDs.
fn primary(mut packets: &[u8]) -> Result<(String, Vec<String>), KeyError> {
    let mut fingerprint = None;
    let mut user_ids = Vec::new();
    while !packets.is_empty() {
        let (tag, body, rest) = packet(packets)?;
        if !ALLOWED_TAGS.contains(&tag) {
            return Err(error(format!(
                "packet type {tag} is not allowed in a public key"
            )));
        }
        match tag {
            TAG_PUBLIC_KEY if fingerprint.is_some() => {
                return Err(error("more than one primary key"));
            }
            TAG_PUBLIC_KEY => fingerprint = Some(key_fingerprint(body)?),
            TAG_USER_ID if user_ids.len() < 16 => {
                user_ids.push(String::from_utf8_lossy(body).chars().take(256).collect());
            }
            _ => {}
        }
        packets = rest;
    }
    let fingerprint = fingerprint.ok_or_else(|| error("no primary key"))?;
    Ok((fingerprint, user_ids))
}

/// One packet: tag, body and the bytes after it.
fn packet(data: &[u8]) -> Result<(u8, &[u8], &[u8]), KeyError> {
    let truncated = || error("truncated packet");
    let header = *data.first().ok_or_else(truncated)?;
    if header & 0x80 == 0 {
        return Err(error("invalid packet header"));
    }
    let be = |bytes: &[u8]| bytes.iter().fold(0usize, |n, b| (n << 8) | *b as usize);
    let (tag, offset, len) = if header & 0x40 != 0 {
        let first = *data.get(1).ok_or_else(truncated)? as usize;
        let tag = header & 0x3f;
        match first {
            0..=191 => (tag, 2, first),
            192..=223 => {
                let second = *data.get(2).ok_or_else(truncated)? as usize;
                (tag, 3, ((first - 192) << 8) + second + 192)
            }
            255 => (tag, 6, be(data.get(2..6).ok_or_else(truncated)?)),
            _ => return Err(error("partial packet lengths are not allowed in keys")),
        }
    } else {
        let tag = (header >> 2) & 0x0f;
        let size = match header & 0x03 {
            0 => 1,
            1 => 2,
            2 => 4,
            _ => return Err(error("indeterminate packet length")),
        };
        let len = be(data.get(1..1 + size).ok_or_else(truncated)?);
        (tag, 1 + size, len)
    };
    let end = offset.checked_add(len).ok_or_else(truncated)?;
    let body = data.get(offset..end).ok_or_else(truncated)?;
    Ok((tag, body, &data[end..]))
}

/// RFC 9580 §5.5.4: SHA-1 for version 4 keys, SHA-256 for 5 and 6.
fn key_fingerprint(body: &[u8]) -> Result<String, KeyError> {
    let mut input = Vec::with_capacity(body.len() + 5);
    let algorithm = match body.first() {
        Some(4) => {
            let len = u16::try_from(body.len()).map_err(|_| error("key packet too long"))?;
            input.push(0x99);
            input.extend_from_slice(&len.to_be_bytes());
            &digest::SHA1_FOR_LEGACY_USE_ONLY
        }
        Some(version @ (5 | 6)) => {
            let len = u32::try_from(body.len()).map_err(|_| error("key packet too long"))?;
            input.push(if *version == 5 { 0x9a } else { 0x9b });
            input.extend_from_slice(&len.to_be_bytes());
            &digest::SHA256
        }
        _ => return Err(error("unsupported key version")),
    };
    input.extend_from_slice(body);
    Ok(hex_upper(digest::digest(algorithm, &input).as_ref()))
}

fn hex_upper(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

/// Canonical armor: 64-column base64 and the CRC-24 checksum, which old
/// gpg versions still expect.
pub fn armor(packets: &[u8]) -> String {
    let engine = base64::engine::general_purpose::STANDARD;
    let body = engine.encode(packets);
    let mut out = format!("{BEGIN}\n\n");
    for chunk in body.as_bytes().chunks(64) {
        // Base64 output is ASCII.
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push('\n');
    }
    let crc = engine.encode(&crc24(packets).to_be_bytes()[1..]);
    out.push_str(&format!("={crc}\n{END}\n"));
    out
}

/// RFC 4880 §6.1.
fn crc24(data: &[u8]) -> u32 {
    let mut crc: u32 = 0x00B7_04CE;
    for byte in data {
        crc ^= (*byte as u32) << 16;
        for _ in 0..8 {
            crc <<= 1;
            if crc & 0x0100_0000 != 0 {
                crc ^= 0x0186_4CFB;
            }
        }
    }
    crc & 0x00FF_FFFF
}

/// Keys for tests in this crate and the others.
pub mod testing {
    use super::*;

    /// A version 4 key packet (Ed25519 public key, fixed bytes) and a user
    /// ID, armored, with its fingerprint computed independently.
    pub fn key(seed: u8) -> (String, String) {
        let mut body = vec![4, 0x65, 0x00, 0x00, 0x00, 22, 9];
        body.extend_from_slice(&[0x2b, 0x06, 0x01, 0x04, 0x01, 0xda, 0x47, 0x0f, 0x01]);
        body.extend_from_slice(&[0x01, 0x07, 0x40]);
        body.extend((0..32).map(|i| seed.wrapping_add(i)));
        let mut packets = vec![0xc6, body.len() as u8];
        packets.extend_from_slice(&body);
        let uid = b"MonitorFlow test <test@example.net>";
        packets.extend_from_slice(&[0xcd, uid.len() as u8]);
        packets.extend_from_slice(uid);
        let mut hashed = vec![0x99, 0, body.len() as u8];
        hashed.extend_from_slice(&body);
        let fingerprint =
            hex_upper(digest::digest(&digest::SHA1_FOR_LEGACY_USE_ONLY, &hashed).as_ref());
        (armor(&packets), fingerprint)
    }
}

#[cfg(test)]
mod tests {
    use super::testing::key;
    use super::*;

    #[test]
    fn accepts_the_expected_fingerprint_in_any_format() {
        let (armored, fingerprint) = key(1);
        let spaced: String = fingerprint
            .to_lowercase()
            .as_bytes()
            .chunks(4)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect::<Vec<_>>()
            .join(" ");
        let text = format!("junk before\n{armored}junk after\n");
        let key = verify(text.as_bytes(), &spaced).unwrap();
        assert_eq!(key.fingerprint, fingerprint);
        assert_eq!(key.armored, armored);
        assert_eq!(key.user_ids, ["MonitorFlow test <test@example.net>"]);
    }

    #[test]
    fn reads_a_key_exported_by_gpg_armored_or_binary() {
        // `gpg --quick-gen-key ... ed25519 sign never; gpg --armor --export`,
        // and `gpg --dearmor` of it.
        let armored = include_str!("openpgp/gpg-ed25519.asc");
        let binary = include_bytes!("openpgp/gpg-ed25519.gpg");
        let fingerprint = "B83E4A90D7E15769D955A46A7414A7809EA73D78";
        let key = verify(armored.as_bytes(), fingerprint).unwrap();
        // gpg's armor is already canonical, but Windows checks the file
        // out with CRLF line ends.
        assert_eq!(key.armored, armored.replace("\r\n", "\n"));
        assert_eq!(key.binary, binary);
        assert_eq!(parse(binary).unwrap(), key);
    }

    #[test]
    fn refuses_another_fingerprint() {
        let (armored, _) = key(1);
        let (_, other) = key(2);
        let error = verify(armored.as_bytes(), &other).unwrap_err();
        assert!(error.0.contains("expected"), "{error}");
    }

    #[test]
    fn refuses_what_is_not_a_key() {
        for data in [&b""[..], b"hello", b"<html>not found</html>"] {
            assert_eq!(
                parse(data).unwrap_err().0,
                "this is not an OpenPGP public key"
            );
        }
        let large = vec![0x99; MAX_KEY_BYTES + 1];
        assert!(parse(&large).unwrap_err().0.contains("256 KiB"));
        assert!(parse(&[0x99, 0, 9]).unwrap_err().0.contains("truncated"));
    }

    #[test]
    fn refuses_bad_blocks() {
        let (armored, fingerprint) = key(1);
        let check = |text: &str| verify(text.as_bytes(), &fingerprint).unwrap_err().0;
        assert!(check(&format!("{armored}{armored}")).contains("exactly one"));
        assert!(check(&armored.replace(&format!("{END}\n"), "")).contains("not terminated"));
        // A flipped data character breaks the checksum.
        let mut lines: Vec<String> = armored.lines().map(str::to_owned).collect();
        let flipped = if lines[2].starts_with('x') { "y" } else { "x" };
        lines[2].replace_range(0..1, flipped);
        assert!(check(&lines.join("\n")).contains("checksum"));
        assert!(verify(armored.as_bytes(), "1234")
            .unwrap_err()
            .0
            .contains("hex digits"));
    }

    #[test]
    fn refuses_secret_keys_and_two_primaries() {
        let secret = armor(&[0xc5, 1, 4]);
        assert!(parse(secret.as_bytes())
            .unwrap_err()
            .0
            .contains("not allowed"));
        let one = dearmor(&key(1).0).unwrap();
        let two = [one.clone(), one].concat();
        assert!(parse(&two).unwrap_err().0.contains("more than one"));
    }

    #[test]
    fn selects_one_key_of_several() {
        let ((first, _), (second, wanted), (_, missing)) = (key(1), key(2), key(3));
        let both = armor(&[dearmor(&first).unwrap(), dearmor(&second).unwrap()].concat());
        let selected = select(both.as_bytes(), &wanted).unwrap();
        assert_eq!(selected, parse(second.as_bytes()).unwrap());
        assert!(select(both.as_bytes(), &missing)
            .unwrap_err()
            .0
            .contains(&wanted));
        assert!(select(b"hello", &wanted).is_err());

        let blocks = format!("nginx signing keys\n{first}\n{second}");
        assert_eq!(select(blocks.as_bytes(), &wanted).unwrap(), selected);
        assert!(parse(blocks.as_bytes()).is_err());
    }

    #[test]
    fn reads_old_format_headers() {
        // Old format, tag 6, one-byte length: the same key body.
        let packets = dearmor(&key(3).0).unwrap();
        let mut old = vec![0x98, packets[1]];
        old.extend_from_slice(&packets[2..]);
        let (_, fingerprint) = key(3);
        assert_eq!(primary(&old).unwrap().0, fingerprint);
    }

    #[test]
    fn fingerprints_are_normalized() {
        let (_, fingerprint) = key(1);
        let lower = fingerprint.to_lowercase();
        assert_eq!(normalize_fingerprint(&lower).unwrap(), fingerprint);
        assert!(normalize_fingerprint("zz").is_err());
    }

    #[test]
    fn crc24_matches_the_rfc_initial_value_for_empty_input() {
        assert_eq!(crc24(b""), 0x00B7_04CE);
    }
}
