//! Direct repositories (ADR-0238): their files, their logins, and what a
//! failure leaves.

use super::*;

const PASSWORD: &str = "s3cret-pass";

type RepositoryChange = Box<dyn Fn(&mut DirectRepository)>;

fn docker() -> DirectRepository {
    DirectRepository {
        repository_id: "0c1d2e3f".into(),
        slug: "docker-ce".into(),
        name: "Docker CE".into(),
        url: "https://download.docker.com/linux/debian".into(),
        suite: "bookworm".into(),
        components: vec!["stable".into()],
        architectures: vec!["amd64".into()],
        key: Some(signing_key("ignored", 4)),
        ..DirectRepository::default()
    }
}

fn docker_rhel() -> DirectRepository {
    DirectRepository {
        url: "https://download.docker.com/linux/rhel/$releasever/$basearch/stable/".into(),
        suite: String::new(),
        components: vec![],
        architectures: vec![],
        ..docker()
    }
}

fn with_login(repo: DirectRepository) -> DirectRepository {
    DirectRepository {
        login: true,
        username: "acme".into(),
        password: PASSWORD.into(),
        ..repo
    }
}

fn alone(family: ProtoFamily, repo: DirectRepository) -> ConfigureSources {
    let mut spec = ConfigureSources {
        direct: vec![repo],
        ..ConfigureSources::default()
    };
    spec.set_family(family);
    spec.set_mode(ProtoMode::Add);
    spec
}

fn mode(root: &Path, path: &str) -> u32 {
    let disk = root.join(path.trim_start_matches('/'));
    fs::metadata(disk).unwrap().mode() & 0o7777
}

#[test]
fn an_apt_repository_alone_keeps_every_source_and_goes_away_whole() {
    let root = debian();
    let r = root.path();
    let before = snapshot(r);
    let spec = alone(ProtoFamily::Apt, docker());
    apply(&spec, r, &Check::ok()).unwrap();
    assert_eq!(
        read(r, apt::SOURCES),
        format!(
            "{HEADER}\n# MonitorFlow repository, direct: docker-ce\nTypes: deb\n\
             URIs: https://download.docker.com/linux/debian/\nSuites: bookworm\n\
             Components: stable\nArchitectures: amd64\n\
             Signed-By: /etc/apt/keyrings/monitorflow-docker-ce.asc\n"
        )
    );
    assert_eq!(
        read(r, "/etc/apt/keyrings/monitorflow-docker-ce.asc"),
        key::tests::test_key(4).0
    );
    assert!(!exists(r, "/etc/apt/auth.conf.d"));
    for (path, was) in &before {
        assert_eq!(snapshot(r).get(path), Some(was), "{}", path.display());
    }
    assert!(apply(&spec, r, &Check::ok()).unwrap().changed.is_empty());
    revert(r).unwrap();
    assert_eq!(snapshot(r), before);
}

#[test]
fn a_flat_repository_has_no_components() {
    let root = debian();
    let mut repo = docker();
    repo.suite = "./".into();
    repo.components.clear();
    repo.architectures.clear();
    apply(&alone(ProtoFamily::Apt, repo), root.path(), &Check::ok()).unwrap();
    let text = read(root.path(), apt::SOURCES);
    assert!(text.contains("Suites: ./\nSigned-By"), "{text}");
}

#[test]
fn each_repository_trusts_its_own_key_only() {
    let root = debian();
    let r = root.path();
    let mut spec = replacing(apt_spec(ProtoMode::Replace, "current"));
    spec.direct = vec![docker()];
    apply(&spec, r, &Check::ok()).unwrap();
    let text = read(r, apt::SOURCES);
    let signed: Vec<&str> = text
        .lines()
        .filter(|l| l.starts_with("Signed-By"))
        .collect();
    assert_eq!(
        signed,
        [
            "Signed-By: /etc/apt/keyrings/monitorflow-archive.asc",
            "Signed-By: /etc/apt/keyrings/monitorflow-docker-ce.asc",
        ]
    );
}

#[test]
fn an_apt_login_is_in_a_file_of_root_and_nowhere_else() {
    let root = debian();
    let r = root.path();
    let before = snapshot(r);
    apply(
        &alone(ProtoFamily::Apt, with_login(docker())),
        r,
        &Check::ok(),
    )
    .unwrap();
    let auth = "/etc/apt/auth.conf.d/monitorflow-docker-ce.conf";
    assert_eq!(
        read(r, auth),
        format!(
            "{HEADER}machine download.docker.com/linux/debian/\nlogin acme\npassword {PASSWORD}\n"
        )
    );
    assert_eq!(mode(r, auth), 0o600);
    assert!(!read(r, apt::SOURCES).contains(PASSWORD));

    // The repository no longer needs its login: the file goes.
    apply(&alone(ProtoFamily::Apt, docker()), r, &Check::ok()).unwrap();
    assert!(!exists(r, auth) && exists(r, apt::SOURCES));
    revert(r).unwrap();
    assert_eq!(snapshot(r), before);
}

#[test]
fn a_dnf_login_is_in_variables_only_root_reads() {
    let root = rhel();
    let r = root.path();
    let before = snapshot(r);
    apply(
        &alone(ProtoFamily::Dnf, with_login(docker_rhel())),
        r,
        &Check::ok(),
    )
    .unwrap();
    let repo = "/etc/yum.repos.d/monitorflow-docker-ce.repo";
    let text = read(r, repo);
    assert!(
        text.contains(
            "[monitorflow-docker-ce]\nname=Docker CE\n\
             baseurl=https://download.docker.com/linux/rhel/$releasever/$basearch/stable/\n\
             enabled=1\ngpgcheck=1\n\
             gpgkey=file:///etc/pki/rpm-gpg/RPM-GPG-KEY-monitorflow-docker-ce\n"
        ),
        "{text}"
    );
    // The agent is not root and reads this file to list the updates.
    assert_eq!(mode(r, repo), 0o644);
    assert!(!text.contains(PASSWORD) && !text.contains("acme"));
    for (field, value) in [("username", "acme"), ("password", PASSWORD)] {
        let line = text
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{field}=$")))
            .unwrap();
        let path = format!("/etc/dnf/vars/{line}");
        assert_eq!(read(r, &path), format!("{value}\n"));
        assert_eq!(mode(r, &path), 0o600);
    }
    revert(r).unwrap();
    assert_eq!(snapshot(r), before);
}

#[test]
fn a_repository_that_fails_leaves_the_mirrors_and_the_others() {
    let root = proxmox();
    let r = root.path();
    let original = snapshot(r);
    let mut spec = replacing(apt_spec(ProtoMode::Replace, "current"));
    spec.direct = vec![with_login(docker())];
    apply(&spec, r, &Check::ok()).unwrap();
    let working = snapshot(r);

    // One more repository, which does not answer.
    let mut more = spec.clone();
    more.direct.push(DirectRepository {
        slug: "broken".into(),
        ..with_login(docker())
    });
    let error = apply(&more, r, &Check::failing()).unwrap_err();
    assert!(matches!(error, Error::PostCheck(_)), "{error}");
    assert_eq!(snapshot(r), working);

    // The same from another mode, which starts from the originals.
    let error = apply(&alone(ProtoFamily::Apt, docker()), r, &Check::failing()).unwrap_err();
    assert!(matches!(error, Error::PostCheck(_)), "{error}");
    assert_eq!(snapshot(r), working);

    // What was in place is still the active backup's.
    assert!(apply(&spec, r, &Check::ok()).unwrap().changed.is_empty());
    revert(r).unwrap();
    assert_eq!(snapshot(r), original);
}

/// Fails once the host's own sources join, quoting the password as a
/// tool could.
struct Conflicting;

impl PostCheck for Conflicting {
    fn check(&self, _: Family) -> Result<(), String> {
        Ok(())
    }
    fn check_together(&self, _: Family) -> Result<(), String> {
        Err(format!("E: Conflicting values, {PASSWORD}"))
    }
}

#[test]
fn a_repository_the_server_has_with_another_key_is_undone_without_the_password() {
    let root = debian();
    let r = root.path();
    let before = snapshot(r);
    let spec = alone(ProtoFamily::Apt, with_login(docker()));
    let error = apply(&spec, r, &Conflicting).unwrap_err().to_string();
    assert!(error.contains("Conflicting values, ***"), "{error}");
    assert!(!error.contains(PASSWORD));
    assert_eq!(snapshot(r), before);
    // Mirrors alone have addresses of their own: nothing to compare.
    apply(&apt_spec(ProtoMode::Add, "current"), r, &Conflicting).unwrap();
}

#[test]
fn bad_repositories_are_refused_before_any_change() {
    let root = debian();
    let r = root.path();
    let before = snapshot(r);
    let cases: Vec<(&str, RepositoryChange)> = vec![
        ("slug", Box::new(|d| d.slug = "../x".into())),
        ("name", Box::new(|d| d.name = "a\nb".into())),
        (
            "URL",
            Box::new(|d| d.url = "https://x/\nTrusted: yes".into()),
        ),
        ("suite", Box::new(|d| d.suite = "a b".into())),
        ("no components", Box::new(|d| d.components.clear())),
        ("component", Box::new(|d| d.components[0] = "../..".into())),
        ("missing", Box::new(|d| d.key = None)),
        (
            "fingerprint",
            Box::new(|d| d.key.as_mut().unwrap().fingerprint = key::tests::test_key(9).1),
        ),
        // Removed on the central server after the command was queued.
        (
            "login of repository docker-ce is missing",
            Box::new(|d| {
                d.login = true;
            }),
        ),
        (
            "in clear",
            Box::new(|d| {
                *d = with_login(d.clone());
                d.url = "http://x/".into();
            }),
        ),
    ];
    for (expected, change) in cases {
        let mut repo = docker();
        change(&mut repo);
        let error = apply(&alone(ProtoFamily::Apt, repo), r, &Check::ok())
            .unwrap_err()
            .to_string();
        assert!(error.contains(expected), "{expected}: {error}");
    }
    let mut replace = alone(ProtoFamily::Apt, docker());
    replace.set_mode(ProtoMode::Replace);
    let mut twice = alone(ProtoFamily::Apt, docker());
    twice.direct.push(docker());
    let mut mirror = apt_spec(ProtoMode::Add, "current");
    mirror.direct = vec![DirectRepository {
        slug: "archive".into(),
        ..docker()
    }];
    let dnf = alone(ProtoFamily::Dnf, docker());
    for (expected, spec) in [
        ("replace nothing", replace),
        ("repeated", twice),
        ("repeated", mirror),
        ("apt fields", dnf),
    ] {
        let error = apply(&spec, r, &Check::ok()).unwrap_err().to_string();
        assert!(error.contains(expected), "{expected}: {error}");
    }
    assert_eq!(snapshot(r), before);
}

#[test]
fn a_debug_print_holds_no_login() {
    let text = format!("{:?}", alone(ProtoFamily::Apt, with_login(docker())));
    assert!(text.contains("docker-ce") && !text.contains(PASSWORD) && !text.contains("acme"));
}
