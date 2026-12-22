//! apt with exclusions against a fake `apt-get` that answers as Ubuntu
//! 22.04's does: what is named and kept, and the unmet dependencies.

use monitorflow_common::proto::v1::PackageExclusion;
use monitorflow_sensors::testing::write_executable;
use tempfile::TempDir;

use super::*;
use crate::os::OsFamily;
use crate::packages::update;

fn rule(manager: PackageManager, pattern: &str) -> PackageExclusion {
    PackageExclusion {
        manager: manager.into(),
        pattern: pattern.into(),
    }
}

fn spec(kind: UpdateKind, packages: &[&str], exclude: Vec<PackageExclusion>) -> UpdateSpec {
    UpdateSpec {
        kind,
        packages: packages.iter().map(|p| p.to_string()).collect(),
        skip_os: false,
        third_party: Vec::new(),
        approvals: false,
        exclude,
    }
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|n| n.to_string()).collect()
}

const SIMULATION: &str = "\
Inst libtinfo6 [6.3-2ubuntu0.3] (6.3-2ubuntu0.4 Ubuntu:22.04/jammy-updates [amd64])
Inst libncurses6 [6.3-2ubuntu0.3] (6.3-2ubuntu0.4 Ubuntu:22.04/jammy-updates [amd64])
Inst linux-image-generic [5.15.0.100.97] (5.15.0.101.98 Ubuntu:22.04/jammy-security [amd64])
Inst linux-image-5.15.0-101-generic (5.15.0-101.111 Ubuntu:22.04/jammy-security [amd64])
Inst openssl [3.0.2-0ubuntu1.14] (3.0.2-0ubuntu1.15 Ubuntu:22.04/jammy-security [amd64])
";

/// What apt-get prints when `libncurses6` is asked with `libtinfo6` kept.
const UNMET: &str = "\
Reading package lists...
Some packages could not be installed. This may mean that you have
requested an impossible situation.

The following packages have unmet dependencies:
 libncurses6 : Depends: libtinfo6 (= 6.3-2ubuntu0.4) but 6.3-2ubuntu0.3 is to be installed
               Recommends: libgpm2 but it is not going to be installed
E: Unable to correct problems, you have held broken packages.
";

#[test]
fn unmet_dependencies_are_read_with_why() {
    assert_eq!(
        parse_unmet(UNMET),
        [(
            "libncurses6".to_owned(),
            "needs libtinfo6 (= 6.3-2ubuntu0.4)".to_owned()
        )]
    );
    let more = "The following packages have unmet dependencies:\n \
        libfoo:i386 : Recommends: libbar but it is not going to be installed\n              \
        PreDepends: libc6 (>= 2.36)\n \
        tool : Breaks: oldtool (< 2) but 1 is to be installed\n\
        E: Unable to correct problems, you have held broken packages.\n";
    assert_eq!(
        parse_unmet(more),
        [
            ("libfoo:i386".to_owned(), "needs libc6 (>= 2.36)".to_owned()),
            ("tool".to_owned(), "breaks oldtool (< 2)".to_owned()),
        ]
    );
    assert!(parse_unmet("E: Could not get lock /var/lib/dpkg/lock-frontend\n").is_empty());
}

#[test]
fn plans_name_what_is_asked_and_keep_what_is_excluded() {
    let candidates = crate::packages::apt::parse_simulation(SIMULATION);
    let exclude = vec![rule(PackageManager::Apt, "libtinfo*")];
    let all = apt_plan(&spec(UpdateKind::All, &[], exclude.clone()), &candidates).unwrap();
    assert_eq!(
        all,
        AptPlan {
            names: names(&["libncurses6", "linux-image-generic", "openssl"]),
            pins: names(&["libtinfo6=6.3-2ubuntu0.3"]),
            excluded: names(&["libtinfo6"]),
        }
    );
    let security = spec(UpdateKind::Security, &[], exclude.clone());
    assert_eq!(
        apt_plan(&security, &candidates).unwrap().names,
        ["linux-image-generic", "openssl"]
    );
    let named = spec(UpdateKind::Named, &["openssl"], exclude);
    assert_eq!(apt_plan(&named, &candidates).unwrap().names, ["openssl"]);
    assert_eq!(
        apt_line(&names(&["openssl"]), &names(&["libtinfo6=1"])).join(" "),
        "-q -y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold \
         install --only-upgrade openssl libtinfo6=1"
    );
    // An installed version apt could not take after `=` is refused.
    let odd = crate::packages::apt::parse_simulation(
        "Inst libtinfo6 [-x] (2 Ubuntu:22.04/jammy-updates [amd64])\n",
    );
    let exclude = vec![rule(PackageManager::Apt, "libtinfo6")];
    assert!(apt_plan(&spec(UpdateKind::All, &[], exclude), &odd).is_err());
}

/// A fake `apt-get`: the simulation above, [`UNMET`] for a simulated line
/// that asks `libncurses6` and keeps `libtinfo6`, success otherwise.
/// Every call is logged.
fn fake_apt() -> (TempDir, Tools) {
    let dir = TempDir::new().unwrap();
    let calls = dir.path().join("calls");
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> '{calls}'\n\
         case \"$*\" in\n\
         '-s -q dist-upgrade') printf '{simulation}' ;;\n\
         -s*libncurses6*libtinfo6=*) [ \"$LC_ALL\" = C ] || exit 9; printf '{unmet}'; exit 100 ;;\n\
         -s*) exit 0 ;;\n\
         *) exit 0 ;;\n\
         esac\n",
        calls = calls.display(),
        simulation = SIMULATION.replace('\n', "\\n"),
        unmet = UNMET.replace('\n', "\\n"),
    );
    write_executable(&dir.path().join("apt-get"), &script, 0o755);
    let tools = Tools {
        apt_get: dir.path().join("apt-get"),
        dnf: dir.path().join("dnf"),
        ..Tools::default()
    };
    (dir, tools)
}

fn calls(dir: &TempDir) -> Vec<String> {
    std::fs::read_to_string(dir.path().join("calls"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

const OPTIONS: &str = "-q -y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold";

#[tokio::test]
async fn apt_leaves_out_upgrades_that_need_an_excluded_package() {
    let (dir, tools) = fake_apt();
    let exclude = vec![rule(PackageManager::Apt, "libtinfo*")];
    let outcome = update::run(
        &spec(UpdateKind::All, &[], exclude),
        OsFamily::Debian,
        &tools,
    )
    .await;
    assert!(outcome.upgraded && outcome.error.is_none(), "{outcome:?}");
    let first = format!(
        "-s {OPTIONS} install --only-upgrade libncurses6 linux-image-generic openssl \
         libtinfo6=6.3-2ubuntu0.3"
    );
    let line = format!(
        "{OPTIONS} install --only-upgrade linux-image-generic openssl libtinfo6=6.3-2ubuntu0.3"
    );
    assert_eq!(
        calls(&dir),
        [
            "-q update".to_owned(),
            "-s -q dist-upgrade".to_owned(),
            first,
            format!("-s {line}"),
            line,
        ]
    );
    // The simulations are not part of the output, the notes say why.
    assert_eq!(outcome.runs.len(), 2);
    assert_eq!(
        outcome.notes,
        [
            (0, "exclusions: libtinfo* (apt)".to_owned()),
            (
                1,
                "kept at the installed version, excluded: libtinfo6".to_owned()
            ),
            (
                1,
                "libncurses6 not upgraded: needs libtinfo6 (= 6.3-2ubuntu0.4)".to_owned()
            ),
        ]
    );
}

#[tokio::test]
async fn apt_names_what_is_left_or_nothing() {
    // A named update keeps its names but the excluded ones.
    let (dir, tools) = fake_apt();
    let exclude = vec![rule(PackageManager::Apt, "linux-image-*")];
    let named = spec(
        UpdateKind::Named,
        &["openssl", "linux-image-generic"],
        exclude.clone(),
    );
    let outcome = update::run(&named, OsFamily::Debian, &tools).await;
    assert!(outcome.upgraded && outcome.error.is_none(), "{outcome:?}");
    assert_eq!(
        calls(&dir).last().unwrap(),
        &format!("{OPTIONS} install --only-upgrade openssl linux-image-generic=5.15.0.100.97")
    );
    assert_eq!(
        outcome.notes[1..],
        [
            (0, "not upgraded, excluded: linux-image-generic".to_owned()),
            (
                1,
                "kept at the installed version, excluded: linux-image-generic".to_owned()
            ),
        ]
    );

    // Every name excluded: apt does not even refresh.
    let (dir, tools) = fake_apt();
    let kernel = spec(UpdateKind::Named, &["linux-image-generic"], exclude);
    let outcome = update::run(&kernel, OsFamily::Debian, &tools).await;
    assert!(!outcome.upgraded && outcome.error.is_none(), "{outcome:?}");
    assert!(calls(&dir).is_empty());
}

#[tokio::test]
async fn apt_fails_on_what_it_cannot_leave_out() {
    // The only upgrade needs the excluded package: nothing runs.
    let (dir, tools) = fake_apt();
    let exclude = vec![rule(PackageManager::Apt, "libtinfo6")];
    let outcome = update::run(
        &spec(UpdateKind::Named, &["libncurses6"], exclude.clone()),
        OsFamily::Debian,
        &tools,
    )
    .await;
    assert!(!outcome.upgraded && outcome.error.is_none(), "{outcome:?}");
    let installs = |dir: &TempDir| {
        calls(dir)
            .into_iter()
            .filter(|c| c.contains("install") && !c.starts_with("-s"))
            .count()
    };
    assert_eq!(installs(&dir), 0);

    // apt names the package without the architecture the update gave:
    // the helper cannot tell what to leave out and fails with apt's output.
    let (dir, tools) = fake_apt();
    let outcome = update::run(
        &spec(UpdateKind::Named, &["libncurses6:amd64"], exclude),
        OsFamily::Debian,
        &tools,
    )
    .await;
    assert_eq!(outcome.exit_code(), 100);
    assert!(!outcome.upgraded);
    assert_eq!(outcome.runs.len(), 2);
    assert!(String::from_utf8_lossy(&outcome.runs[1].stdout).contains("unmet dependencies"));
    assert_eq!(installs(&dir), 0);
}
