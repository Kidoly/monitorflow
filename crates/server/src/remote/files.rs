//! Files sessions (ADR-0198): the central server's half.
//!
//! There is no WebSocket: each HTTP request of the Files tab, or of an API
//! client, reaches any instance. Each instance keeps at most one files
//! session per person and server ([`RemoteHub::files`]), opened at the
//! person's first request there with the terminals' signed command,
//! handshake and sealed frames, and reused until it goes idle. Requests
//! travel inside it as `FileRequest`, answers as `FileResponse`.
//!
//! The operations here check every path, refuse transfers past the
//! session's largest one, and write the audit log themselves: a download
//! or a preview once the agent gave its size and before a byte goes back,
//! an upload before the agent puts it in place, a change once the agent
//! answered, whether it worked or not. Files are never held whole: a
//! download's chunks are read as the caller asks for them, at most a
//! window ahead, and an upload's are sent as the caller gives them, at
//! most a window beyond what the agent wrote.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use monitorflow_common::proto::v1::{
    file_request, file_response, remote_data, remote_frame, FileDelete, FileDone,
    FileDownloadStart, FileError, FileListing, FilePreview, FileRename, FileRequest, FileRoots,
    FileSignal, FileUploadStart, RemoteClosed, RemoteData, RemoteFrame,
};
use monitorflow_common::remote::{self as sealing, Channel, MAX_CHUNK};
use monitorflow_common::remote_files::{
    check_path, code, parent, System, DELIVERED_EVERY, FILES, MAX_REQUESTS, WINDOW,
};
use monitorflow_common::tls::PeerRole;
use serde_json::json;
use tokio::sync::{mpsc, watch, OwnedSemaphorePermit, Semaphore};
use tokio::time::{interval, sleep_until, Instant, MissedTickBehavior};
use uuid::Uuid;

use super::session::{audit, bounded, sealed, Attached, Totals};
use super::{Inbound, RemoteHub};

/// How long a request waits for its session to open, then answers
/// [`FilesError::AgentBusy`]; the session keeps waiting for the agent.
pub const OPEN_WAIT: Duration = Duration::from_secs(30);
/// Frames from the agent one files session holds: every download's
/// window, and room for the rest.
const INBOX: usize = MAX_REQUESTS * WINDOW as usize + 64;
/// Answers waiting for one request: a download's window and its end.
const ANSWERS: usize = WINDOW as usize + 8;
const SEEN_EVERY: Duration = Duration::from_secs(20);
const AGENT_GONE: Duration = Duration::from_secs(30);

/// Why a files operation failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FilesError {
    /// The path is not one both sides accept.
    #[error("{0}")]
    Invalid(String),
    /// The file is larger than the largest transfer.
    #[error("{0}")]
    TooLarge(String),
    /// The session did not open within [`OPEN_WAIT`]: the agent runs
    /// another command, or is slow to answer.
    #[error("the agent did not open the files session yet; it may be running another command, try again when it ends")]
    AgentBusy,
    /// The session ended, or could not open, with why.
    #[error("{0}")]
    Closed(String),
    /// The agent refused or failed the operation.
    #[error("{}", .0.message)]
    Agent(FileError),
    #[error("the database is unavailable")]
    Database,
}

impl From<sqlx::Error> for FilesError {
    fn from(error: sqlx::Error) -> Self {
        tracing::error!(%error, "files session: database error");
        FilesError::Database
    }
}

/// Who opens a files session, on which server, with which limits.
#[derive(Debug, Clone)]
pub struct Opener {
    pub server_id: Uuid,
    pub peer_id: String,
    pub hostname: String,
    /// The server's `os_family`: how its paths are written.
    pub system: System,
    pub user_id: Uuid,
    pub username: String,
    pub idle_timeout_seconds: i32,
    /// `remote_access_settings.files_max_bytes`.
    pub max_bytes: u64,
}

/// Where a session is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    Opening,
    Open,
    Closed(String),
}

/// What a request asks of the session's task.
enum Call {
    Start {
        id: u32,
        op: file_request::Op,
        answers: mpsc::Sender<file_response::Body>,
    },
    Send {
        id: u32,
        op: file_request::Op,
    },
    Cancel {
        id: u32,
    },
}

/// A files session of this instance, shared by the requests of one
/// person on one server.
pub struct FilesSession {
    attached: Attached,
    system: System,
    calls: mpsc::UnboundedSender<Call>,
    phase: watch::Receiver<Phase>,
    next_id: AtomicU32,
    permits: Arc<Semaphore>,
    pool: sqlx::PgPool,
}

/// One request under way; cancelled on the agent when dropped before its
/// end.
struct Request {
    id: u32,
    answers: mpsc::Receiver<file_response::Body>,
    session: Arc<FilesSession>,
    done: bool,
    _permit: OwnedSemaphorePermit,
}

impl Drop for Request {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.session.calls.send(Call::Cancel { id: self.id });
        }
    }
}

impl Request {
    /// The next answer; once nothing more comes, why.
    async fn next(&mut self) -> Result<file_response::Body, FilesError> {
        match self.answers.recv().await {
            Some(file_response::Body::Error(error)) => {
                self.done = true;
                Err(FilesError::Agent(error))
            }
            Some(body) => Ok(body),
            None => {
                self.done = true;
                Err(self.session.closed_reason())
            }
        }
    }

    fn send(&self, op: file_request::Op) -> Result<(), FilesError> {
        self.session
            .calls
            .send(Call::Send { id: self.id, op })
            .map_err(|_| self.session.closed_reason())
    }
}

fn unexpected(body: &file_response::Body) -> FilesError {
    tracing::warn!(?body, "files session: unexpected answer");
    FilesError::Closed("the agent answered something unexpected".into())
}

impl FilesSession {
    /// The session's ID, as `remote_sessions` and the audit log name it.
    pub fn id(&self) -> Uuid {
        self.attached.id
    }

    /// How the server writes paths.
    pub fn system(&self) -> System {
        self.system
    }

    /// The largest transfer of this session.
    pub fn max_bytes(&self) -> u64 {
        self.attached.max_transfer_bytes
    }

    fn closed(&self) -> bool {
        matches!(*self.phase.borrow(), Phase::Closed(_))
    }

    fn closed_reason(&self) -> FilesError {
        match &*self.phase.borrow() {
            Phase::Closed(reason) => FilesError::Closed(reason.clone()),
            _ => FilesError::Closed("the files session ended".into()),
        }
    }

    fn check(&self, path: &str) -> Result<(), FilesError> {
        check_path(path, self.system).map_err(|e| FilesError::Invalid(format!("{path}: {e}")))
    }

    /// Starts a request once the session is open.
    async fn begin(self: &Arc<Self>, op: file_request::Op) -> Result<Request, FilesError> {
        let mut phase = self.phase.clone();
        let opened =
            tokio::time::timeout(OPEN_WAIT, phase.wait_for(|p| !matches!(p, Phase::Opening)))
                .await
                .map_err(|_| FilesError::AgentBusy)?
                .map(|p| p.clone())
                .unwrap_or(Phase::Closed("the files session ended".into()));
        if let Phase::Closed(reason) = opened {
            return Err(FilesError::Closed(reason));
        }
        let permit = self
            .permits
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| self.closed_reason())?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (answers_tx, answers) = mpsc::channel(ANSWERS);
        self.calls
            .send(Call::Start {
                id,
                op,
                answers: answers_tx,
            })
            .map_err(|_| self.closed_reason())?;
        Ok(Request {
            id,
            answers,
            session: self.clone(),
            done: false,
            _permit: permit,
        })
    }

    /// A request answered once.
    async fn once(
        self: &Arc<Self>,
        op: file_request::Op,
    ) -> Result<file_response::Body, FilesError> {
        let mut request = self.begin(op).await?;
        let body = request.next().await?;
        request.done = true;
        Ok(body)
    }

    async fn audit(&self, action: &str, details: serde_json::Value) -> Result<(), FilesError> {
        let mut tx = self.pool.begin().await?;
        audit(&mut tx, &self.attached, action, details).await?;
        tx.commit().await?;
        Ok(())
    }

    /// The shortcuts or drives, and the account files are seen as.
    pub async fn roots(self: &Arc<Self>) -> Result<FileRoots, FilesError> {
        match self.once(file_request::Op::Roots(FileSignal {})).await? {
            file_response::Body::Roots(roots) => Ok(roots),
            other => Err(unexpected(&other)),
        }
    }

    pub async fn list(self: &Arc<Self>, path: &str) -> Result<FileListing, FilesError> {
        self.check(path)?;
        match self.once(file_request::Op::List(path.into())).await? {
            file_response::Body::Listing(listing) => Ok(listing),
            other => Err(unexpected(&other)),
        }
    }

    /// The start of a text file, audited before it is returned.
    pub async fn preview(self: &Arc<Self>, path: &str) -> Result<FilePreview, FilesError> {
        self.check(path)?;
        match self.once(file_request::Op::Preview(path.into())).await? {
            file_response::Body::Preview(preview) => {
                self.audit(
                    "remote_files.preview",
                    json!({ "path": path, "size": preview.size, "bytes_read": preview.text.len() }),
                )
                .await?;
                Ok(preview)
            }
            other => Err(unexpected(&other)),
        }
    }

    /// Audits a change with its outcome, whatever the agent answered. Once
    /// the request is queued for the agent, a session that ends before an
    /// answer comes back is audited too, with the outcome `unknown`: the
    /// agent may have carried the change out, and a deletion must not
    /// leave the log without a trace.
    async fn change(
        self: &Arc<Self>,
        action: &str,
        mut details: serde_json::Value,
        op: file_request::Op,
    ) -> Result<FileDone, FilesError> {
        // Nothing reached the agent if the request cannot start: the
        // session's own entries say why.
        let mut request = self.begin(op).await?;
        let result = match request.next().await {
            Ok(file_response::Body::Done(done)) => Ok(done),
            Ok(other) => Err(unexpected(&other)),
            Err(error) => Err(error),
        };
        request.done = true;
        let fields = details.as_object_mut().expect("an object");
        match &result {
            Ok(done) => {
                fields.insert("outcome".into(), json!("done"));
                fields.insert("size".into(), json!(done.size));
                fields.insert("entries".into(), json!(done.entries));
            }
            Err(FilesError::Agent(error)) => {
                fields.insert("outcome".into(), json!(error.code));
                fields.insert("error".into(), json!(error.message));
            }
            Err(error) => {
                fields.insert("outcome".into(), json!("unknown"));
                fields.insert("error".into(), json!(error.to_string()));
            }
        }
        self.audit(action, details).await?;
        result
    }

    pub async fn create_folder(self: &Arc<Self>, path: &str) -> Result<FileDone, FilesError> {
        self.check(path)?;
        self.change(
            "remote_files.create_folder",
            json!({ "path": path }),
            file_request::Op::CreateFolder(path.into()),
        )
        .await
    }

    /// Renames within a folder, or moves to another: audited as
    /// `remote_files.rename` or `remote_files.move`.
    pub async fn rename(
        self: &Arc<Self>,
        from: &str,
        to: &str,
        overwrite: bool,
    ) -> Result<FileDone, FilesError> {
        self.check(from)?;
        self.check(to)?;
        if from == to {
            return Err(FilesError::Invalid("the new path is the same".into()));
        }
        let action = if parent(from, self.system) == parent(to, self.system) {
            "remote_files.rename"
        } else {
            "remote_files.move"
        };
        self.change(
            action,
            json!({ "path": from, "to": to, "overwrite": overwrite }),
            file_request::Op::Rename(FileRename {
                from: from.into(),
                to: to.into(),
                overwrite,
            }),
        )
        .await
    }

    pub async fn delete(
        self: &Arc<Self>,
        path: &str,
        recursive: bool,
    ) -> Result<FileDone, FilesError> {
        self.check(path)?;
        self.change(
            "remote_files.delete",
            json!({ "path": path, "recursive": recursive }),
            file_request::Op::Delete(FileDelete {
                path: path.into(),
                recursive,
            }),
        )
        .await
    }

    /// Starts a download: audited once the agent opened the file and gave
    /// its size, before any byte is returned.
    pub async fn download(self: &Arc<Self>, path: &str) -> Result<Download, FilesError> {
        self.check(path)?;
        let mut request = self.begin(file_request::Op::Download(path.into())).await?;
        let start = match request.next().await? {
            file_response::Body::DownloadStart(start) => start,
            other => return Err(unexpected(&other)),
        };
        if start.size > self.max_bytes() {
            return Err(FilesError::TooLarge(format!(
                "{path} is {} bytes, larger than the largest transfer, {} bytes",
                start.size,
                self.max_bytes()
            )));
        }
        self.audit(
            "remote_files.download",
            json!({ "path": path, "size": start.size }),
        )
        .await?;
        Ok(Download {
            request,
            start,
            received: 0,
            chunks: 0,
            max_bytes: self.max_bytes(),
        })
    }

    /// Starts an upload of `size` bytes; the agent made its temporary
    /// file once this returns.
    pub async fn upload(
        self: &Arc<Self>,
        path: &str,
        size: u64,
        overwrite: bool,
    ) -> Result<Upload, FilesError> {
        self.check(path)?;
        if size > self.max_bytes() {
            return Err(FilesError::TooLarge(format!(
                "the file is {size} bytes, larger than the largest transfer, {} bytes",
                self.max_bytes()
            )));
        }
        let mut request = self
            .begin(file_request::Op::UploadStart(FileUploadStart {
                path: path.into(),
                size,
                overwrite,
            }))
            .await?;
        match request.next().await? {
            file_response::Body::Delivered(0) => {}
            other => return Err(unexpected(&other)),
        }
        Ok(Upload {
            request,
            path: path.into(),
            size,
            overwrite,
            sent: 0,
            chunks: 0,
            written: 0,
        })
    }
}

/// A download under way.
pub struct Download {
    request: Request,
    start: FileDownloadStart,
    received: u64,
    chunks: u64,
    max_bytes: u64,
}

impl Download {
    /// The size and time the agent read at the start.
    pub fn start(&self) -> &FileDownloadStart {
        &self.start
    }

    /// The next part of the file, `None` at its end.
    pub async fn chunk(&mut self) -> Result<Option<Vec<u8>>, FilesError> {
        if self.request.done {
            return Ok(None);
        }
        match self.request.next().await? {
            file_response::Body::Chunk(bytes) => {
                self.received += bytes.len() as u64;
                if self.received > self.max_bytes {
                    return Err(FilesError::TooLarge(
                        "the file grew past the largest transfer".into(),
                    ));
                }
                self.chunks += 1;
                if self.chunks.is_multiple_of(DELIVERED_EVERY) {
                    self.request
                        .send(file_request::Op::Delivered(self.chunks))?;
                }
                Ok(Some(bytes))
            }
            file_response::Body::Done(_) => {
                self.request.done = true;
                Ok(None)
            }
            other => Err(unexpected(&other)),
        }
    }
}

/// An upload under way.
pub struct Upload {
    request: Request,
    path: String,
    size: u64,
    overwrite: bool,
    sent: u64,
    chunks: u64,
    written: u64,
}

impl Upload {
    fn acknowledge(&mut self, body: file_response::Body) -> Result<(), FilesError> {
        match body {
            file_response::Body::Delivered(chunks) => {
                self.written = self.written.max(chunks.min(self.chunks));
                Ok(())
            }
            other => Err(unexpected(&other)),
        }
    }

    /// Sends the next bytes of the file, waiting while a window is in
    /// flight.
    pub async fn write(&mut self, bytes: &[u8]) -> Result<(), FilesError> {
        if self.sent + bytes.len() as u64 > self.size {
            return Err(FilesError::Invalid(
                "the body is longer than its Content-Length".into(),
            ));
        }
        for chunk in bytes.chunks(MAX_CHUNK) {
            while let Ok(body) = self.request.answers.try_recv() {
                self.acknowledge_or_fail(body)?;
            }
            while self.chunks - self.written >= WINDOW {
                let body = self.request.next().await?;
                self.acknowledge(body)?;
            }
            self.request
                .send(file_request::Op::UploadChunk(chunk.to_vec()))?;
            self.chunks += 1;
            self.sent += chunk.len() as u64;
        }
        Ok(())
    }

    fn acknowledge_or_fail(&mut self, body: file_response::Body) -> Result<(), FilesError> {
        if let file_response::Body::Error(error) = body {
            self.request.done = true;
            return Err(FilesError::Agent(error));
        }
        self.acknowledge(body)
    }

    /// Audits the upload, then has the agent put it in place.
    pub async fn finish(mut self) -> Result<FileDone, FilesError> {
        if self.sent != self.size {
            return Err(FilesError::Invalid(format!(
                "the body ended after {} of {} bytes",
                self.sent, self.size
            )));
        }
        let session = self.request.session.clone();
        // A file the audit log does not name never lands: when this
        // fails, dropping the request cancels the upload.
        session
            .audit(
                "remote_files.upload",
                json!({ "path": self.path, "size": self.size, "overwrite": self.overwrite }),
            )
            .await?;
        self.request
            .send(file_request::Op::UploadFinish(FileSignal {}))?;
        loop {
            match self.request.next().await? {
                file_response::Body::Done(done) => {
                    self.request.done = true;
                    return Ok(done);
                }
                body => self.acknowledge(body)?,
            }
        }
    }
}

impl RemoteHub {
    /// The files session of this person on this server, opened if there
    /// is none on this instance.
    pub async fn files(&self, opener: Opener) -> Result<Arc<FilesSession>, FilesError> {
        let key = (opener.server_id, opener.user_id);
        if let Some(session) = self.open_files(key).await {
            return Ok(session);
        }
        // The lock is not held across the database transaction: it would
        // stall every other person's files request behind it.
        let session = self.start_files(opener).await?;
        let mut sessions = self.inner.files.lock().await;
        if let Some(existing) = sessions.get(&key).filter(|s| !s.closed()) {
            // Another request opened one meanwhile. Dropping ours drops
            // its call channel, which ends it.
            return Ok(existing.clone());
        }
        sessions.insert(key, session.clone());
        sessions.retain(|_, s| !s.closed());
        Ok(session)
    }

    /// The open files session of `key` on this instance, if any.
    async fn open_files(&self, key: (Uuid, Uuid)) -> Option<Arc<FilesSession>> {
        let sessions = self.inner.files.lock().await;
        sessions.get(&key).filter(|s| !s.closed()).cloned()
    }

    async fn start_files(&self, opener: Opener) -> Result<Arc<FilesSession>, FilesError> {
        let id = Uuid::new_v4();
        // No token: nobody attaches to a files session; this hash is of
        // random bytes nobody holds.
        let mut nobody = [0u8; 32];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nobody)
            .map_err(|_| FilesError::Closed("cannot start the session".into()))?;
        let mut tx = self.pool().begin().await?;
        sqlx::query(
            "INSERT INTO remote_sessions (id, server_id, kind, requested_by, username, token_sha256,
                 token_expires_at, connected_at, recorded, idle_timeout_seconds)
             VALUES ($1, $2, $3, $4, $5, $6, now(), now(), false, $7)",
        )
        .bind(id)
        .bind(opener.server_id)
        .bind(FILES)
        .bind(opener.user_id)
        .bind(&opener.username)
        .bind(super::token_hash(&hex(&nobody)))
        .bind(opener.idle_timeout_seconds)
        .execute(&mut *tx)
        .await?;
        let attached = Attached {
            id,
            kind: FILES.into(),
            server_id: opener.server_id,
            peer_id: opener.peer_id,
            hostname: opener.hostname,
            username: opener.username,
            requested_by: Some(opener.user_id),
            recorded: false,
            idle_timeout_seconds: opener.idle_timeout_seconds,
            clipboard: false,
            file_transfer: false,
            cols: 0,
            rows: 0,
            max_transfer_bytes: opener.max_bytes,
        };
        audit(
            &mut tx,
            &attached,
            "remote_session.start",
            json!({ "recorded": false, "max_transfer_bytes": opener.max_bytes }),
        )
        .await?;
        tx.commit().await?;
        let (calls, calls_rx) = mpsc::unbounded_channel();
        let (phase_tx, phase) = watch::channel(Phase::Opening);
        let session = Arc::new(FilesSession {
            attached: attached.clone(),
            system: opener.system,
            calls,
            phase,
            next_id: AtomicU32::new(1),
            permits: Arc::new(Semaphore::new(MAX_REQUESTS)),
            pool: self.pool().clone(),
        });
        let hub = self.clone();
        tokio::spawn(async move { hub.run_files(attached, calls_rx, phase_tx).await });
        tracing::info!(session = %id, agent_id = %session.attached.peer_id, "files session requested");
        Ok(session)
    }

    /// Runs a files session until it ends.
    async fn run_files(
        &self,
        attached: Attached,
        mut calls: mpsc::UnboundedReceiver<Call>,
        phase: watch::Sender<Phase>,
    ) {
        let (inbox_tx, mut inbox) = mpsc::channel(INBOX);
        self.local().insert(attached.id, inbox_tx);
        let started = Instant::now();
        let mut totals = Totals {
            bytes_in: 0,
            bytes_out: 0,
        };
        // `open` follows a browser; a files session has none.
        let (_browser, mut from_browser) = mpsc::channel(1);
        let (to_browser, _shown) = mpsc::channel(4);
        let mut channel = None;
        let reason = match self
            .open(&attached, &mut inbox, &mut from_browser, &to_browser)
            .await
        {
            Ok(opened) => {
                let channel = channel.insert(opened);
                let _ = phase.send(Phase::Open);
                self.serve_files(&attached, channel, &mut inbox, &mut calls, &mut totals)
                    .await
            }
            Err(reason) => reason,
        };
        let _ = phase.send(Phase::Closed(reason.clone()));
        self.local().remove(&attached.id);
        let frame = match channel.as_mut() {
            Some(channel) => sealed(&attached, channel, &sealing::close(reason.clone())),
            None => RemoteFrame {
                session_id: attached.id.to_string(),
                body: Some(remote_frame::Body::Closed(RemoteClosed {
                    reason: reason.clone(),
                })),
                counter: 0,
            },
        };
        self.to_agent(&attached.peer_id, frame).await;
        if let Err(error) = self
            .finish_unattended(&attached, &reason, started.elapsed(), &totals)
            .await
        {
            tracing::error!(session = %attached.id, %error, "cannot record the end of a files session");
        }
    }

    async fn serve_files(
        &self,
        attached: &Attached,
        channel: &mut Channel,
        inbox: &mut mpsc::Receiver<Inbound>,
        calls: &mut mpsc::UnboundedReceiver<Call>,
        totals: &mut Totals,
    ) -> String {
        let idle = Duration::from_secs(attached.idle_timeout_seconds as u64);
        let mut idle_at = Instant::now() + idle;
        let mut seen = interval(SEEN_EVERY);
        seen.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut agent_gone_since: Option<Instant> = None;
        let mut pending: HashMap<u32, mpsc::Sender<file_response::Body>> = HashMap::new();
        loop {
            tokio::select! {
                call = calls.recv() => {
                    idle_at = Instant::now() + idle;
                    let (id, op) = match call {
                        Some(Call::Start { id, op, answers }) => {
                            pending.insert(id, answers);
                            (id, op)
                        }
                        Some(Call::Send { id, op }) if pending.contains_key(&id) => (id, op),
                        Some(Call::Send { .. }) => continue,
                        Some(Call::Cancel { id }) => {
                            if pending.remove(&id).is_none() {
                                continue;
                            }
                            (id, file_request::Op::Cancel(FileSignal {}))
                        }
                        None => return "closed by the central server".into(),
                    };
                    if let file_request::Op::UploadChunk(bytes) = &op {
                        totals.bytes_in += bytes.len() as i64;
                    }
                    let data = RemoteData {
                        body: Some(remote_data::Body::FileRequest(FileRequest { id, op: Some(op) })),
                    };
                    if !self.to_agent(&attached.peer_id, sealed(attached, channel, &data)).await {
                        return "the agent is not connected to the central server".into();
                    }
                }
                inbound = inbox.recv() => match inbound {
                    Some(Inbound::Frame { agent, frame }) if agent == attached.peer_id => {
                        match frame.body {
                            Some(remote_frame::Body::Sealed(bytes)) => match channel.open(frame.counter, &bytes) {
                                Ok(RemoteData { body: Some(remote_data::Body::FileResponse(answer)) }) => {
                                    let Some(body) = answer.body else { continue };
                                    if let file_response::Body::Chunk(bytes) = &body {
                                        totals.bytes_out += bytes.len() as i64;
                                    }
                                    let last = !matches!(
                                        body,
                                        file_response::Body::DownloadStart(_)
                                            | file_response::Body::Chunk(_)
                                            | file_response::Body::Delivered(_)
                                    );
                                    let Some(answers) = pending.get(&answer.id) else { continue };
                                    // A full queue is an agent past its window.
                                    if answers.try_send(body).is_err() || last {
                                        pending.remove(&answer.id);
                                    }
                                }
                                Ok(RemoteData { body: Some(remote_data::Body::Close(reason)) }) => {
                                    return bounded(&reason, "the agent closed the session");
                                }
                                Ok(_) => {}
                                Err(error) => {
                                    tracing::warn!(session = %attached.id, %error, "refused a files session frame");
                                    return format!("closed: {error}");
                                }
                            },
                            Some(remote_frame::Body::Closed(closed)) => {
                                return bounded(&closed.reason, "the agent closed the session");
                            }
                            _ => {}
                        }
                    }
                    Some(Inbound::Frame { .. }) => {}
                    Some(Inbound::Close { by }) => return format!("closed by {by}"),
                    None => return "the central server is stopping".into(),
                },
                _ = seen.tick() => {
                    self.seen(attached, totals).await;
                    if self.inner.registry.live(PeerRole::Agent, &attached.peer_id).is_some() {
                        agent_gone_since = None;
                    } else {
                        let since = *agent_gone_since.get_or_insert_with(Instant::now);
                        if since.elapsed() >= AGENT_GONE {
                            return "the agent disconnected from the central server".into();
                        }
                    }
                }
                () = sleep_until(idle_at) => {
                    return format!("closed after {} minutes without a request", idle.as_secs() / 60);
                }
            }
        }
    }

    /// Records the end of a session without a browser: files, or a
    /// tool's (ADR-0241).
    pub(super) async fn finish_unattended(
        &self,
        attached: &Attached,
        reason: &str,
        lasted: Duration,
        totals: &Totals,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.pool().begin().await?;
        let closed = sqlx::query(
            "UPDATE remote_sessions SET closed_at = now(), close_reason = $2, seen_at = now(),
                    bytes_in = $3, bytes_out = $4
             WHERE id = $1 AND closed_at IS NULL",
        )
        .bind(attached.id)
        .bind(reason)
        .bind(totals.bytes_in)
        .bind(totals.bytes_out)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if closed > 0 {
            audit(
                &mut tx,
                attached,
                "remote_session.close",
                json!({
                    "reason": reason,
                    "duration_seconds": lasted.as_secs(),
                    "bytes_in": totals.bytes_in,
                    "bytes_out": totals.bytes_out,
                }),
            )
            .await?;
        }
        tx.commit().await?;
        tracing::info!(session = %attached.id, agent_id = %attached.peer_id, kind = %attached.kind, %reason, seconds = lasted.as_secs(), "remote session closed");
        Ok(())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `code` of an agent's error, for the API.
pub fn error_code(error: &FileError) -> &str {
    match error.code.as_str() {
        code::INVALID
        | code::NOT_FOUND
        | code::EXISTS
        | code::PERMISSION_DENIED
        | code::NOT_TEXT
        | code::TOO_LARGE
        | code::CROSS_DEVICE
        | code::NOT_A_FILE
        | code::NOT_A_FOLDER
        | code::NOT_EMPTY
        | code::CANCELLED => &error.code,
        _ => code::FAILED,
    }
}
