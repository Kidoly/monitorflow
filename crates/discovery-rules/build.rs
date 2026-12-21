//! Compiles every `rules/*.toml` into the crate (ADR-0229): `FILES` lists
//! them with their text, and each gets a test of its own. A rule is added
//! by adding its file; nothing is read from the disk at run time.

use std::fmt::Write as _;
use std::path::Path;
use std::{env, fs};

fn main() {
    let manifest = env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let dir = Path::new(&manifest).join("rules");
    println!("cargo:rerun-if-changed=rules");
    let mut stems = Vec::new();
    for entry in fs::read_dir(&dir).expect("crates/discovery-rules/rules is readable") {
        let path = entry.expect("a readable directory entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("toml") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_owned();
        let valid = !stem.is_empty()
            && stem
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        assert!(
            valid,
            "rules/{}: a rule file is named after its key, in lowercase letters, digits and \
             hyphens, like `postgresql.toml`",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        stems.push(stem);
    }
    stems.sort();
    let mut out = String::from("/// Every rule file, by name, with its text.\npub(crate) const FILES: &[(&str, &str)] = &[\n");
    for stem in &stems {
        writeln!(
            out,
            "    (\"{stem}.toml\", include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/rules/{stem}.toml\"))),"
        )
        .unwrap();
    }
    out.push_str("];\n\n/// One test per rule file: it is valid and its examples hold.\n#[cfg(test)]\nmod each_rule {\n");
    for stem in &stems {
        let name = stem.replace('-', "_");
        writeln!(
            out,
            "    #[test]\n    fn rule_{name}() {{\n        crate::tests::check_file(\"{stem}.toml\");\n    }}"
        )
        .unwrap();
    }
    out.push_str("}\n");
    let target = Path::new(&env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("rules.rs");
    fs::write(target, out).expect("OUT_DIR is writable");
}
