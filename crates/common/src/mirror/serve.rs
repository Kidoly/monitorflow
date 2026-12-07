//! The plain HTTP mirror listener of the server (ADR-0030) and of relays
//! (ADR-0034), with the fixed layout relays and agents rely on:
//!
//! - `/apt/<mirror>/<snapshot>/` and `/apt/<mirror>/current/`
//! - `/dnf/<mirror>/<snapshot>/` and `/dnf/<mirror>/current/`
//! - `/keys/monitorflow-archive.asc`
//! - `/agent/<version>/`: signed agent releases for self-updates (ADR-0053)
//! - `/software/<sha256>.msi`: MSI files of the software catalogue, which
//!   the signed `software` command names by digest (ADR-0188); a relay
//!   fetches one it lacks from its upstream
//! - `/index.json`, see [`Index`]
//!
//! GET and HEAD only, no directory listings, and any path segment
//! starting with a dot is 404, which hides snapshots being built. Clients
//! check what they download by its signatures, not by this transport.
//!
//! Links are followed only inside the served directory they are in: the
//! tree is written by tools that parse what they download, and the
//! listener's process can read more than it serves. A `current` link
//! resolves inside and works; a link out, or a served directory that is
//! itself a link, is 404.
//!
//! A file missing from an on-demand snapshot (ADR-0142) that its package
//! list names is served from the content store, fetched first if needed,
//! by [`OnDemand`]: 502 when the upstream fails or sends something else,
//! 404 when nobody has it.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto::Builder;
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tower_http::services::ServeFile;

use super::demand::{DemandError, OnDemand};
use super::{
    is_mirror_name, is_snapshot_name, read_current, Family, Index, CURRENT, INDEX_PATH, PUBLIC_KEY,
};
use crate::limit::{Limits, Slots};

/// What the listener allows, being plain HTTP that anyone on the network
/// reaches: enough connections for a site's hosts updating at once, each
/// closed after two minutes without traffic, as apt's own timeout.
pub const LIMITS: Limits = Limits {
    max_connections: 4096,
    idle_timeout: Some(Duration::from_secs(120)),
};

/// Time a client gets to send the headers of a request.
pub const HEADER_TIMEOUT: Duration = Duration::from_secs(30);

/// Directory and URL path of the agent releases.
pub const AGENT_DIR: &str = "agent";
/// Directory and URL path of the MSI files of the software catalogue.
pub const SOFTWARE_DIR: &str = "software";

/// The served directories: one per family, and the public key file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Served {
    /// The directory holding all the others, which nothing less trusted
    /// than the listener can replace: the mirror directory, a volume's
    /// mount point in the compose deployment. Links are resolved against
    /// it, so a served directory below it must not be a link.
    pub base: PathBuf,
    pub apt: PathBuf,
    pub dnf: PathBuf,
    pub public_key: PathBuf,
    /// Agent releases, one directory per version (ADR-0053).
    pub agent: PathBuf,
    /// MSI files by SHA-256 (ADR-0188): uploaded on the server, absent on
    /// relays, which keep what they fetch in the on-demand store.
    pub software: PathBuf,
}

impl Served {
    /// The relay's layout: `apt/`, `dnf/` and `keys/` under `root`.
    pub fn under(root: &Path) -> Self {
        Self {
            base: root.to_owned(),
            apt: root.join(Family::Apt.as_str()),
            dnf: root.join(Family::Dnf.as_str()),
            public_key: root.join("keys").join(PUBLIC_KEY),
            agent: root.join(AGENT_DIR),
            software: root.join(SOFTWARE_DIR),
        }
    }

    pub fn root(&self, family: Family) -> &Path {
        match family {
            Family::Apt => &self.apt,
            Family::Dnf => &self.dnf,
        }
    }
}

/// The routes over `served`.
pub fn router(served: &Served) -> Router {
    router_with(served, None)
}

/// The routes over `served`, fetching the packages of on-demand snapshots
/// with `ondemand` (ADR-0142).
pub fn router_with(served: &Served, ondemand: Option<OnDemand>) -> Router {
    let dir = |root: &Path, family: Option<Family>| {
        get(file).with_state(Tree {
            base: served.base.clone(),
            root: root.to_owned(),
            fixed: None,
            family,
            ondemand: family.and(ondemand.clone()),
        })
    };
    let keys = served.public_key.parent().unwrap_or(Path::new(""));
    Router::new()
        .route("/apt/{*path}", dir(&served.apt, Some(Family::Apt)))
        .route("/dnf/{*path}", dir(&served.dnf, Some(Family::Dnf)))
        .route(&format!("/{AGENT_DIR}/{{*path}}"), dir(&served.agent, None))
        .route(
            &format!("/keys/{PUBLIC_KEY}"),
            get(file).with_state(Tree {
                base: served.base.clone(),
                root: keys.to_owned(),
                fixed: Some(PUBLIC_KEY),
                family: None,
                ondemand: None,
            }),
        )
        .route(
            &format!("/{SOFTWARE_DIR}/{{name}}"),
            get(software).with_state(Software {
                tree: Tree {
                    base: served.base.clone(),
                    root: served.software.clone(),
                    fixed: None,
                    family: None,
                    ondemand: None,
                },
                ondemand: ondemand.clone(),
            }),
        )
        .route(INDEX_PATH, get(index).with_state(served.clone()))
        .fallback(|| async { StatusCode::NOT_FOUND })
        .layer(middleware::from_fn(guard))
}

/// One served directory, or its only served file when `fixed`.
#[derive(Debug, Clone)]
struct Tree {
    base: PathBuf,
    root: PathBuf,
    fixed: Option<&'static str>,
    /// The family of a package tree.
    family: Option<Family>,
    /// Fetches what on-demand snapshots of this tree miss.
    ondemand: Option<OnDemand>,
}

/// A file checked to be inside its served directory.
struct Contained {
    /// What to open: on Linux the checked file itself, through its
    /// descriptor, so nothing swapped in afterwards is served.
    path: PathBuf,
    _open: Option<std::fs::File>,
}

impl Tree {
    /// `root` with its links resolved, when none is below `base`.
    fn real_root(&self) -> Option<PathBuf> {
        let below = self.root.strip_prefix(&self.base).ok()?;
        Some(std::fs::canonicalize(&self.base).ok()?.join(below))
    }

    /// The file `relative` names, when it is a regular file that resolves
    /// inside the served directory. Blocking.
    fn contained(&self, relative: &Path) -> Option<Contained> {
        let root = self.real_root()?;
        let path = self.root.join(relative);
        if !std::fs::metadata(&path).ok()?.is_file() {
            return None;
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            let file = std::fs::File::open(&path).ok()?;
            let link = PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
            // Without `/proc`, the check below, on the path.
            if let Ok(real) = std::fs::read_link(&link) {
                let inside = real.starts_with(&root) && file.metadata().ok()?.is_file();
                return inside.then_some(Contained {
                    path: link,
                    _open: Some(file),
                });
            }
        }
        let real = std::fs::canonicalize(&path).ok()?;
        real.starts_with(&root).then_some(Contained {
            path: real,
            _open: None,
        })
    }
}

/// The path below a served directory that the URL path `rest` names;
/// `None` for anything but plain names between single slashes.
fn relative(rest: &str) -> Option<PathBuf> {
    let rest = percent_encoding::percent_decode_str(rest)
        .decode_utf8()
        .ok()?;
    let mut path = PathBuf::new();
    for segment in rest.split('/') {
        let mut parts = Path::new(segment).components();
        match (parts.next(), parts.next()) {
            (Some(std::path::Component::Normal(name)), None)
                if name == segment && !segment.contains(['\\', '\0']) =>
            {
                path.push(name)
            }
            _ => return None,
        }
    }
    Some(path)
}

async fn file(State(tree): State<Tree>, request: Request) -> Response {
    let named = match (tree.fixed, request.uri().path().splitn(3, '/').nth(2)) {
        (Some(name), _) => Some(PathBuf::from(name)),
        (None, Some(rest)) => relative(rest),
        (None, None) => None,
    };
    let Some(named) = named else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let content_type = content_type(&named);
    let (checked, wanted) = (tree.clone(), named.clone());
    let found = tokio::task::spawn_blocking(move || checked.contained(&wanted)).await;
    let found = match found {
        Ok(Some(found)) => found,
        _ => match on_demand(&tree, &named).await {
            Ok(Some(stored)) => Contained {
                path: stored,
                _open: None,
            },
            Ok(None) | Err(DemandError::Missing) => return StatusCode::NOT_FOUND.into_response(),
            Err(DemandError::Upstream(_)) => return StatusCode::BAD_GATEWAY.into_response(),
            Err(DemandError::Local(error)) => {
                tracing::warn!(%error, "cannot serve an on-demand package");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        },
    };
    // `found` stays open until the file is opened again through it.
    match serve_file(&found.path, content_type, request).await {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!(%error, "cannot serve a mirror file");
            StatusCode::NOT_FOUND.into_response()
        }
    }
}

/// `path` as `content_type`, ranges and conditional requests included:
/// the type goes by the name asked for, as a file of the content store
/// has another name.
async fn serve_file(
    path: &Path,
    content_type: &'static str,
    request: Request,
) -> std::io::Result<Response> {
    let mut response = ServeFile::new(path).try_call(request).await?.map(Body::new);
    // Only the answers carrying the file have one to replace.
    if let Some(value) = response.headers_mut().get_mut(header::CONTENT_TYPE) {
        *value = HeaderValue::from_static(content_type);
    }
    Ok(response)
}

/// The `Content-Type` of a served file by its extension: the packages,
/// metadata, compressions and signatures of apt and dnf repositories.
/// Anything else is `application/octet-stream`: `InRelease`, `Packages`,
/// the agent releases' files (ADR-0053) and the MSI files (ADR-0188).
fn content_type(name: &Path) -> &'static str {
    let extension = name.extension().and_then(|e| e.to_str()).unwrap_or("");
    match extension.to_ascii_lowercase().as_str() {
        "deb" | "udeb" => "application/vnd.debian.binary-package",
        "rpm" => "application/x-rpm",
        "xml" => "text/xml",
        "gz" => "application/gzip",
        "xz" => "application/x-xz",
        "bz2" => "application/x-bzip2",
        "zst" => "application/zstd",
        // `Release.gpg` and `repomd.xml.asc`; the archive key too.
        "gpg" | "asc" => "application/pgp-signature",
        // `repomd.xml.key`.
        "key" => "application/pgp-keys",
        _ => "application/octet-stream",
    }
}

/// The stored file of `named`, `<mirror>/<snapshot>/<path>` below a
/// package tree, when its snapshot is on demand and lists the path.
async fn on_demand(tree: &Tree, named: &Path) -> Result<Option<PathBuf>, DemandError> {
    let (Some(family), Some(ondemand)) = (tree.family, &tree.ondemand) else {
        return Ok(None);
    };
    let Some(named) = named.to_str() else {
        return Ok(None);
    };
    let mut parts = named.splitn(3, '/');
    let (Some(mirror), Some(snapshot), Some(rest)) = (parts.next(), parts.next(), parts.next())
    else {
        return Ok(None);
    };
    if !is_mirror_name(mirror) {
        return Ok(None);
    }
    let (checked, mirror_name, asked) = (tree.clone(), mirror.to_owned(), snapshot.to_owned());
    // The real snapshot, `current` resolved, when it is a directory that
    // resolves inside the served one.
    let resolved = tokio::task::spawn_blocking(move || {
        let dir = checked.root.join(&mirror_name);
        let name = if asked == CURRENT {
            read_current(&dir)?
        } else {
            asked
        };
        if !is_snapshot_name(&name) {
            return None;
        }
        let real = std::fs::canonicalize(dir.join(&name)).ok()?;
        (real.starts_with(checked.real_root()?) && real.is_dir()).then_some((name, real))
    })
    .await
    .map_err(|e| DemandError::Local(e.to_string()))?;
    let Some((snapshot, dir)) = resolved else {
        return Ok(None);
    };
    ondemand
        .package(family, mirror, &snapshot, &dir, rest)
        .await
}

/// The MSI files and, on a relay, what fetches those it lacks.
#[derive(Debug, Clone)]
struct Software {
    tree: Tree,
    ondemand: Option<OnDemand>,
}

/// `/software/<sha256>.msi`: the uploaded file, else on a relay the one
/// the on-demand store holds or fetches, checked against the digest.
async fn software(
    State(software): State<Software>,
    axum::extract::Path(name): axum::extract::Path<String>,
    request: Request,
) -> Response {
    let Some(sha256) = name
        .strip_suffix(".msi")
        .filter(|h| crate::software::valid_sha256(h))
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (tree, wanted) = (software.tree.clone(), PathBuf::from(&name));
    let found = tokio::task::spawn_blocking(move || tree.contained(&wanted)).await;
    let found = match found {
        Ok(Some(found)) => found,
        _ => {
            let Some(ondemand) = &software.ondemand else {
                return StatusCode::NOT_FOUND.into_response();
            };
            match ondemand.software(sha256).await {
                Ok(Some(path)) => Contained { path, _open: None },
                Ok(None) | Err(DemandError::Missing) => {
                    return StatusCode::NOT_FOUND.into_response()
                }
                Err(DemandError::Upstream(_)) => return StatusCode::BAD_GATEWAY.into_response(),
                Err(DemandError::Local(error)) => {
                    tracing::warn!(%error, "cannot serve an MSI file");
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                }
            }
        }
    };
    match serve_file(&found.path, content_type(Path::new(&name)), request).await {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!(%error, "cannot serve an MSI file");
            StatusCode::NOT_FOUND.into_response()
        }
    }
}

async fn index(State(served): State<Served>) -> Response {
    match tokio::task::spawn_blocking(move || Index::scan(&served)).await {
        Ok(Ok(index)) => (
            [(header::CONTENT_TYPE, "application/json")],
            serde_json::to_vec(&index).unwrap_or_default(),
        )
            .into_response(),
        Ok(Err(error)) => {
            tracing::warn!(%error, "cannot list the published mirrors");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn guard(request: Request, next: Next) -> Response {
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    // Decoded first: `%2e` is a dot too.
    let path = percent_encoding::percent_decode_str(request.uri().path()).decode_utf8_lossy();
    if path
        .split('/')
        .any(|s| s.starts_with('.') || s.contains('\\'))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    next.run(request).await
}

/// Serves [`router`] on `listener` until `shutdown` resolves.
pub async fn serve(
    listener: TcpListener,
    served: Served,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    serve_with(listener, served, None, shutdown).await
}

/// Serves [`router_with`] on `listener` until `shutdown` resolves, within
/// [`LIMITS`] and [`HEADER_TIMEOUT`], then waits for the connections to
/// finish their requests.
pub async fn serve_with(
    listener: TcpListener,
    served: Served,
    ondemand: Option<OnDemand>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    serve_limited(listener, router_with(&served, ondemand), LIMITS, shutdown).await
}

/// `router` on `listener`: at most `limits.max_connections` at once, each
/// closed after `limits.idle_timeout` without traffic or
/// [`HEADER_TIMEOUT`] without a whole request head.
async fn serve_limited(
    listener: TcpListener,
    router: Router,
    limits: Limits,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let slots = Slots::new(limits);
    let (stop, stopping) = watch::channel(false);
    let mut connections = JoinSet::new();
    tokio::pin!(shutdown);
    loop {
        // A slot first: past the limit, connections wait in the backlog.
        let slot = tokio::select! {
            () = &mut shutdown => break,
            slot = slots.acquire() => slot,
        };
        let tcp = tokio::select! {
            () = &mut shutdown => break,
            accepted = listener.accept() => match accepted {
                Ok((tcp, _)) => tcp,
                Err(error) => {
                    // Usually out of file descriptors; back off.
                    tracing::warn!(%error, "mirror listener: accept failed");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
        };
        let io = TokioIo::new(slot.hold(tcp));
        let service = TowerToHyperService::new(router.clone());
        let mut stopping = stopping.clone();
        let stopped = async move {
            // The guard of the value must not live across an await.
            if stopping.wait_for(|stop| *stop).await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        connections.spawn(async move {
            let mut builder = Builder::new(TokioExecutor::new());
            builder
                .http1()
                .timer(TokioTimer::new())
                .header_read_timeout(HEADER_TIMEOUT);
            let connection = builder.serve_connection(io, service);
            tokio::pin!(connection);
            tokio::select! {
                _ = connection.as_mut() => {}
                () = stopped => {
                    connection.as_mut().graceful_shutdown();
                    let _ = connection.await;
                }
            }
        });
        while connections.try_join_next().is_some() {}
    }
    stop.send_replace(true);
    while connections.join_next().await.is_some() {}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_types_go_by_the_extension() {
        for (name, expected) in [
            (
                "pool/main/a/a_1.0_amd64.deb",
                "application/vnd.debian.binary-package",
            ),
            ("Packages/a-1.0-1.x86_64.rpm", "application/x-rpm"),
            ("repodata/repomd.xml", "text/xml"),
            ("repodata/abc-primary.xml.gz", "application/gzip"),
            (
                "dists/stable/main/binary-amd64/Packages.xz",
                "application/x-xz",
            ),
            ("Packages.bz2", "application/x-bzip2"),
            ("repodata/abc-primary.xml.zst", "application/zstd"),
            ("dists/stable/Release.gpg", "application/pgp-signature"),
            ("repodata/repomd.xml.asc", "application/pgp-signature"),
            ("monitorflow-archive.asc", "application/pgp-signature"),
            ("repodata/repomd.xml.key", "application/pgp-keys"),
            ("POOL/A.DEB", "application/vnd.debian.binary-package"),
        ] {
            assert_eq!(content_type(Path::new(name)), expected, "{name}");
        }
        for name in [
            "dists/stable/InRelease",
            "dists/stable/main/binary-amd64/Packages",
            "SHA256SUMS",
            "SHA256SUMS.sig",
            "VERSION",
            "monitorflow-agent-linux-x86_64",
            "monitorflow-agent-windows-x86_64.exe",
            "0123abcd.msi",
            "by-hash/SHA256/0123abcd",
            "",
        ] {
            assert_eq!(
                content_type(Path::new(name)),
                "application/octet-stream",
                "{name}"
            );
        }
    }

    /// The listener closes a connection that sends nothing, and serves
    /// the next one only once a slot is free.
    #[tokio::test]
    async fn silent_connections_are_closed_and_bounded() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpStream;

        let dir = tempfile::tempdir().unwrap();
        let served = Served::under(dir.path());
        std::fs::create_dir_all(served.public_key.parent().unwrap()).unwrap();
        std::fs::write(&served.public_key, "key").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let limits = Limits {
            max_connections: 1,
            idle_timeout: Some(Duration::from_millis(300)),
        };
        tokio::spawn(serve_limited(
            listener,
            router(&served),
            limits,
            std::future::pending(),
        ));

        let started = std::time::Instant::now();
        let mut silent = TcpStream::connect(addr).await.unwrap();
        // Takes the only slot: a request on another connection waits.
        tokio::time::sleep(Duration::from_millis(50)).await;
        let mut next = TcpStream::connect(addr).await.unwrap();
        next.write_all(
            b"GET /keys/monitorflow-archive.asc HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        )
        .await
        .unwrap();
        let mut answer = String::new();
        let read = tokio::time::timeout(Duration::from_secs(5), next.read_to_string(&mut answer));
        read.await.unwrap().unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(answer.ends_with("key"), "{answer}");
        // The silent one was closed for it.
        let mut byte = [0u8; 1];
        assert_eq!(silent.read(&mut byte).await.unwrap_or(0), 0);
        assert!(started.elapsed() >= Duration::from_millis(300));
    }

    #[test]
    fn only_plain_names_make_a_path() {
        for (rest, path) in [
            ("debian/s1/InRelease", "debian/s1/InRelease"),
            ("a_1.0%2Bb1%7Ex.deb", "a_1.0+b1~x.deb"),
        ] {
            assert_eq!(relative(rest), Some(PathBuf::from(path)), "{rest}");
        }
        for rest in [
            "",
            "a//b",
            "a/",
            "/a",
            "a/../b",
            "a/./b",
            "a/%2e%2e/b",
            "a%2F%2Fb",
            "a%5Cb",
            "a%00b",
            "a/%ff",
        ] {
            assert_eq!(relative(rest), None, "{rest}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_are_followed_inside_the_served_directory_only() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("mirrors");
        let served = Served::under(&base);
        std::fs::create_dir_all(served.dnf.join("rocky/s1")).unwrap();
        std::fs::create_dir_all(dir.path().join("ca")).unwrap();
        std::fs::write(served.dnf.join("rocky/s1/repomd.xml"), "x").unwrap();
        std::fs::write(dir.path().join("ca/key.pem"), "secret").unwrap();
        std::fs::write(base.join("private"), "secret").unwrap();
        let s1 = served.dnf.join("rocky/s1");
        symlink("s1", served.dnf.join("rocky/current")).unwrap();
        symlink("repomd.xml", s1.join("inside")).unwrap();
        symlink("../../../../ca/key.pem", s1.join("relative")).unwrap();
        symlink(dir.path().join("ca/key.pem"), s1.join("absolute")).unwrap();
        symlink(dir.path().join("ca"), s1.join("directory")).unwrap();
        symlink("../../../private", s1.join("sibling")).unwrap();
        symlink("missing", s1.join("dangling")).unwrap();
        let tree = Tree {
            base: base.clone(),
            root: served.dnf.clone(),
            fixed: None,
            family: None,
            ondemand: None,
        };
        let read = |tree: &Tree, path: &str| {
            let found = tree.contained(Path::new(path))?;
            Some(std::fs::read_to_string(&found.path).unwrap())
        };
        for path in [
            "rocky/s1/repomd.xml",
            "rocky/current/repomd.xml",
            "rocky/s1/inside",
        ] {
            assert_eq!(read(&tree, path).as_deref(), Some("x"), "{path}");
        }
        for path in [
            "rocky/s1/relative",
            "rocky/s1/absolute",
            "rocky/s1/directory/key.pem",
            "rocky/s1/sibling",
            "rocky/s1/dangling",
            "rocky/s1/missing",
            "rocky/s1",
        ] {
            assert_eq!(read(&tree, path), None, "{path}");
        }

        // A served directory that is a link serves nothing, wherever it
        // points; nor does one outside the base.
        std::fs::create_dir_all(base.join("aptly")).unwrap();
        symlink(dir.path().join("ca"), base.join("aptly/public")).unwrap();
        let linked = Tree {
            base: base.clone(),
            root: base.join("aptly/public"),
            fixed: None,
            family: None,
            ondemand: None,
        };
        assert_eq!(read(&linked, "key.pem"), None);
        let outside = Tree {
            base,
            root: dir.path().join("ca"),
            fixed: None,
            family: None,
            ondemand: None,
        };
        assert_eq!(read(&outside, "key.pem"), None);
    }
}
