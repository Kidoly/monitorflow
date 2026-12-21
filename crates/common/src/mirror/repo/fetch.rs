//! Downloads from the upstream's mirror listener over plain HTTP
//! (ADR-0034). Every byte is counted and hashed on the way to disk; a
//! file goes through `.<name>.part` and gets its final name only once it
//! matches what the metadata says.

use std::fmt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use reqwest::StatusCode;
use tokio::io::AsyncWriteExt;

use super::meta::{size, Algorithm, Checksum, Digests, Entry};
use crate::redact::Secret;

/// Characters kept as they are in a URL path segment.
const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("GET {url}: {source}")]
    Request {
        url: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("GET {url}: {status}")]
    Status { url: String, status: StatusCode },
    #[error("GET {url}: no progress for {timeout:?}")]
    Timeout { url: String, timeout: Duration },
    #[error("GET {url}: larger than the {} expected", size(*limit))]
    TooLarge { url: String, limit: u64 },
    #[error("GET {url}: {got} does not match the metadata's {expected}")]
    Mismatch {
        url: String,
        expected: String,
        got: String,
    },
    #[error(transparent)]
    Io(#[from] IoError),
}

/// A file system error and the path it happened on.
#[derive(Debug, thiserror::Error)]
#[error("{}: {source}", path.display())]
pub struct IoError {
    pub path: PathBuf,
    #[source]
    pub source: std::io::Error,
}

/// Maps an I/O error on `path` to an [`IoError`], for `map_err`.
pub fn io(path: &Path) -> impl FnOnce(std::io::Error) -> IoError + '_ {
    move |source| IoError {
        path: path.to_owned(),
        source,
    }
}

/// What a download must be.
#[derive(Debug, Clone, Copy)]
pub enum Expect<'a> {
    /// Exactly this size and checksum.
    Entry(&'a Entry),
    /// Unknown content of at most this size, hashed with SHA-256.
    AtMost(u64),
}

/// The login an upstream asks for, sent as HTTP basic authentication
/// (ADR-0238). Both parts stay out of `Debug`: a subscription key is
/// often the username.
#[derive(Clone)]
pub struct Login {
    pub username: Secret,
    pub password: Secret,
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Login").finish_non_exhaustive()
    }
}

#[derive(Debug, Clone)]
pub struct Fetcher {
    client: reqwest::Client,
    base: String,
    timeout: Duration,
    login: Option<Arc<Login>>,
}

impl Fetcher {
    /// `base` is the upstream's mirror listener, `http://host:7480`;
    /// `timeout` bounds connecting and every wait for more data. Requests
    /// say they come from a relay. A mirror listener never redirects, and
    /// the link is plain HTTP: a redirect, which anyone in the middle can
    /// forge, would make the relay fetch and publish a page of its own
    /// network, so none is followed.
    pub fn new(base: &str, timeout: Duration) -> Result<Self, reqwest::Error> {
        Self::build(
            base,
            timeout,
            "monitorflow-relay",
            reqwest::redirect::Policy::none(),
        )
    }

    /// As [`Self::new`], naming the program `agent` in the `User-Agent`
    /// header, with this version, and following redirects, as public
    /// repositories send.
    pub fn with_agent(base: &str, timeout: Duration, agent: &str) -> Result<Self, reqwest::Error> {
        Self::build(base, timeout, agent, reqwest::redirect::Policy::default())
    }

    fn build(
        base: &str,
        timeout: Duration,
        agent: &str,
        redirect: reqwest::redirect::Policy,
    ) -> Result<Self, reqwest::Error> {
        let client = reqwest::Client::builder()
            .connect_timeout(timeout)
            .user_agent(format!("{agent}/{}", crate::VERSION))
            .redirect(redirect)
            .build()?;
        Ok(Self {
            client,
            base: base.trim_end_matches('/').to_owned(),
            timeout,
            login: None,
        })
    }

    /// The same client and timeout, at another base URL, without the
    /// login: it belongs to one upstream.
    pub fn at(&self, base: &str) -> Self {
        Self {
            client: self.client.clone(),
            base: base.trim_end_matches('/').to_owned(),
            timeout: self.timeout,
            login: None,
        }
    }

    /// Sends `login` with every request. A redirect to another host or
    /// port drops it (reqwest removes `Authorization` there).
    pub fn with_login(mut self, login: Login) -> Self {
        self.login = Some(Arc::new(login));
        self
    }

    /// URL of `path` (`/`-separated), each segment percent-encoded.
    pub fn url(&self, path: &str) -> String {
        let mut url = self.base.clone();
        for segment in path.split('/') {
            url.push('/');
            url.extend(utf8_percent_encode(segment, SEGMENT));
        }
        url
    }

    /// The response to a GET of `path`; `None` for 404. A response whose
    /// `Content-Length` is over `limit` is refused before its body is
    /// read; the body is still counted as it arrives, since the header may
    /// be absent or lie.
    async fn get(
        &self,
        path: &str,
        limit: u64,
    ) -> Result<Option<(String, reqwest::Response)>, FetchError> {
        let url = self.url(path);
        let mut request = self.client.get(&url);
        if let Some(login) = &self.login {
            request = request.basic_auth(login.username.expose(), Some(login.password.expose()));
        }
        let sent = tokio::time::timeout(self.timeout, request.send()).await;
        let response = match sent {
            Err(_) => {
                return Err(FetchError::Timeout {
                    url,
                    timeout: self.timeout,
                })
            }
            Ok(Err(source)) => return Err(FetchError::Request { url, source }),
            Ok(Ok(response)) => response,
        };
        match response.status() {
            StatusCode::OK if response.content_length().is_some_and(|n| n > limit) => {
                Err(FetchError::TooLarge { url, limit })
            }
            StatusCode::OK => Ok(Some((url, response))),
            StatusCode::NOT_FOUND => Ok(None),
            status => Err(FetchError::Status { url, status }),
        }
    }

    async fn chunk(
        &self,
        url: &str,
        response: &mut reqwest::Response,
    ) -> Result<Option<impl std::ops::Deref<Target = [u8]>>, FetchError> {
        match tokio::time::timeout(self.timeout, response.chunk()).await {
            Err(_) => Err(FetchError::Timeout {
                url: url.to_owned(),
                timeout: self.timeout,
            }),
            Ok(Err(source)) => Err(FetchError::Request {
                url: url.to_owned(),
                source,
            }),
            Ok(Ok(chunk)) => Ok(chunk),
        }
    }

    /// The body of `path`, at most `limit` bytes; `None` for 404.
    pub async fn bytes(&self, path: &str, limit: u64) -> Result<Option<Vec<u8>>, FetchError> {
        let Some((url, mut response)) = self.get(path, limit).await? else {
            return Ok(None);
        };
        let mut body = Vec::new();
        while let Some(chunk) = self.chunk(&url, &mut response).await? {
            if (body.len() + chunk.len()) as u64 > limit {
                return Err(FetchError::TooLarge { url, limit });
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Some(body))
    }

    /// Downloads `path` to `dest` through `.<name>.part`, checked against
    /// `expect`, and makes it read-only. Returns the size and SHA-256
    /// (whatever algorithm `expect` uses), or `None` for 404 (and leaves
    /// `dest` alone).
    pub async fn file(
        &self,
        path: &str,
        dest: &Path,
        expect: Expect<'_>,
    ) -> Result<Option<Entry>, FetchError> {
        let (limit, mut digests) = match expect {
            Expect::Entry(e) => (e.size, Digests::new(e.checksum.algorithm)),
            Expect::AtMost(limit) => (limit, Digests::new(Algorithm::Sha256)),
        };
        let Some((url, mut response)) = self.get(path, limit).await? else {
            return Ok(None);
        };
        let part = part_path(dest);
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(io(parent))?;
        }
        // A relay stopped just before the rename below leaves it read-only,
        // which opening it for writing would then refuse on every sync.
        match tokio::fs::remove_file(&part).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(&part)(e).into()),
            _ => {}
        }
        let mut file = tokio::fs::File::create(&part).await.map_err(io(&part))?;
        let written = async {
            let mut size = 0u64;
            while let Some(chunk) = self.chunk(&url, &mut response).await? {
                size += chunk.len() as u64;
                if size > limit {
                    return Err(FetchError::TooLarge {
                        url: url.clone(),
                        limit,
                    });
                }
                digests.update(&chunk);
                file.write_all(&chunk).await.map_err(io(&part))?;
            }
            file.sync_all().await.map_err(io(&part))?;
            Ok(size)
        }
        .await;
        drop(file);
        // A download cut short leaves no part behind: on-demand fetches use
        // a new name each time, and the store's usage does not count them.
        let size = match written {
            Ok(size) => size,
            Err(error) => {
                let _ = tokio::fs::remove_file(&part).await;
                return Err(error);
            }
        };
        let (listed, sha256) = digests.finish();
        if let Expect::Entry(e) = expect {
            if (size, &listed) != (e.size, &e.checksum) {
                let _ = tokio::fs::remove_file(&part).await;
                return Err(FetchError::Mismatch {
                    url,
                    expected: format!("{} bytes {}", e.size, e.checksum),
                    got: format!("{size} bytes {listed}"),
                });
            }
        }
        let got = Entry {
            path: path.to_owned(),
            size,
            checksum: sha256,
        };
        tokio::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o444))
            .await
            .map_err(io(&part))?;
        tokio::fs::rename(&part, dest).await.map_err(io(dest))?;
        Ok(Some(got))
    }
}

/// `<dir>/.<name>.part`: hidden, and never a name from the metadata,
/// whose segments cannot start with a dot.
pub fn part_path(dest: &Path) -> PathBuf {
    let name = dest.file_name().unwrap_or_default().to_string_lossy();
    dest.with_file_name(format!(".{name}.part"))
}

/// Size of the file at `path`, its checksum with `algorithm` and its
/// SHA-256. Blocking.
pub fn hash_file(path: &Path, algorithm: Algorithm) -> std::io::Result<(u64, Checksum, Checksum)> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut digests = Digests::new(algorithm);
    let mut buf = vec![0; 64 * 1024];
    let mut size = 0;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            let (listed, sha256) = digests.finish();
            return Ok((size, listed, sha256));
        }
        size += n as u64;
        digests.update(&buf[..n]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_encode_each_segment() {
        let f = Fetcher::new("http://up:7480/", Duration::from_secs(1)).unwrap();
        assert_eq!(
            f.url("apt/debian/s1/pool/main/a/a_1.0+b1~x_amd64.deb"),
            "http://up:7480/apt/debian/s1/pool/main/a/a_1.0%2Bb1~x_amd64.deb"
        );
        assert_eq!(
            f.url("dnf/r/s/P/a b#?.rpm"),
            "http://up:7480/dnf/r/s/P/a%20b%23%3F.rpm"
        );
    }

    #[test]
    fn part_files_are_hidden_and_hashing_matches() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.deb");
        assert_eq!(part_path(&path), dir.path().join(".a.deb.part"));
        std::fs::write(&path, "abc").unwrap();
        let (size, sum, sha256) = hash_file(&path, Algorithm::Sha256).unwrap();
        assert_eq!(size, 3);
        assert!(sum.to_string().starts_with("sha256:ba7816bf"));
        assert_eq!(sum, sha256);
        let (_, sum, sha256) = hash_file(&path, Algorithm::Sha512).unwrap();
        assert!(sum.to_string().starts_with("sha512:ddaf35a1"));
        assert!(sha256.to_string().starts_with("sha256:ba7816bf"));
    }

    /// Serves `answer` to every connection, then closes it.
    async fn upstream(answer: &'static [u8]) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = socket.read(&mut buf).await;
                let _ = socket.write_all(answer).await;
            }
        });
        base
    }

    /// Answers 200 with an empty body and sends each request's head.
    async fn recorder() -> (String, tokio::sync::mpsc::UnboundedReceiver<String>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let _ = tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
                let _ = socket
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                    .await;
            }
        });
        (base, rx)
    }

    #[tokio::test]
    async fn a_login_goes_to_its_upstream_only_and_never_shows() {
        let (base, mut heads) = recorder().await;
        let login = Login {
            username: Secret::new("pve1c-0123"),
            password: Secret::new("s3cr3t"),
        };
        let fetcher = Fetcher::with_agent(&base, Duration::from_secs(5), "test")
            .unwrap()
            .with_login(login);
        assert!(!format!("{fetcher:?}").contains("s3cr3t"));
        assert!(!format!("{fetcher:?}").contains("pve1c"));
        fetcher.bytes("Release", 10).await.unwrap();
        let head = heads.recv().await.unwrap().to_lowercase();
        // base64("pve1c-0123:s3cr3t")
        assert!(
            head.contains("authorization: basic chzlmwmtmdeymzpzm2nym3q="),
            "{head}"
        );
        fetcher.at(&base).bytes("Release", 10).await.unwrap();
        let head = heads.recv().await.unwrap().to_lowercase();
        assert!(!head.contains("authorization"), "{head}");
    }

    #[tokio::test]
    async fn a_download_cut_short_leaves_no_part_file() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("a.deb");
        // No length given, longer than allowed.
        let base = upstream(b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n0123456789abcdef").await;
        let fetcher = Fetcher::new(&base, Duration::from_secs(5)).unwrap();
        let error = fetcher
            .file("a.deb", &dest, Expect::AtMost(10))
            .await
            .unwrap_err();
        assert!(matches!(error, FetchError::TooLarge { .. }), "{error}");
        assert!(!part_path(&dest).exists());
        // The connection closes before the announced length.
        let base =
            upstream(b"HTTP/1.1 200 OK\r\ncontent-length: 100\r\nconnection: close\r\n\r\n01234")
                .await;
        let fetcher = Fetcher::new(&base, Duration::from_secs(5)).unwrap();
        assert!(fetcher
            .file("a.deb", &dest, Expect::AtMost(1000))
            .await
            .is_err());
        assert!(!part_path(&dest).exists());
        assert!(!dest.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
