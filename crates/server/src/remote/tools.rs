//! Tool sessions (ADR-0241): the central server's half of the
//! Processes, Services and Registry tabs.
//!
//! As for files (ADR-0198) there is no WebSocket: each instance keeps at
//! most one session per person, server and tool ([`RemoteHub::tool`]),
//! opened at the person's first request there with the terminals' signed
//! command, handshake and sealed frames, and reused until it goes idle.
//! A call crosses it as parts of an encoded `ToolCall`, its answer as
//! parts of a `ToolAnswer`, each part at most `MAX_CHUNK` bytes, so a
//! frame fits in a notification between instances.
//!
//! A change is a command this instance signs with the CA's key for the
//! session's agent, living [`CHANGE_LIFETIME_MS`], and sends inside a
//! call: the agent's privileged side checks it again (ADR-0108). Each
//! change is audited once its answer comes, or with the outcome
//! `unknown` when none does ([`ToolSession::record`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use monitorflow_common::command;
use monitorflow_common::proto::v1::{
    remote_data, remote_frame, tool_answer, tool_call, Command, RemoteClosed, RemoteData,
    RemoteFrame, ToolAnswer, ToolCall, ToolChanged, ToolError,
};
use monitorflow_common::remote::{self as sealing, Channel};
use monitorflow_common::remote_tools::{
    parts, Assembler, Tool, CHANGE_LIFETIME_MS, MAX_CALLS, MAX_MESSAGE,
};
use monitorflow_common::tls::PeerRole;
use prost::Message;
use serde_json::json;
use tokio::sync::{mpsc, oneshot, watch, Semaphore};
use tokio::time::{interval, sleep_until, Instant, MissedTickBehavior};
use uuid::Uuid;

use super::files::OPEN_WAIT;
use super::session::{audit, bounded, sealed, Attached, Totals};
use super::{Inbound, RemoteHub};
use crate::ca::CertificateAuthority;

/// How long a call waits for its answer once sent: a service's job takes
/// up to 90 seconds, the update service a minute before its turn.
const ANSWER_WAIT: Duration = Duration::from_secs(4 * 60);
/// Frames from the agent one session holds.
const INBOX: usize = 256;
const SEEN_EVERY: Duration = Duration::from_secs(20);
const AGENT_GONE: Duration = Duration::from_secs(30);

/// Why a call of a tool session failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ToolsError {
    /// The request is not one to send.
    #[error("{0}")]
    Invalid(String),
    /// The session did not open within [`OPEN_WAIT`].
    #[error("the agent did not open the session yet; it may be running another command, try again when it ends")]
    AgentBusy,
    /// The session ended, or could not open, before the call went out.
    #[error("{0}")]
    Closed(String),
    /// The call went out and no answer came: whether a change was done is
    /// not known.
    #[error("{0}")]
    NoAnswer(String),
    /// The agent refused or failed the call.
    #[error("{}", .0.message)]
    Agent(ToolError),
    #[error("the central server cannot sign the change")]
    Sign,
    #[error("the database is unavailable")]
    Database,
}

impl From<sqlx::Error> for ToolsError {
    fn from(error: sqlx::Error) -> Self {
        tracing::error!(%error, "tool session: database error");
        ToolsError::Database
    }
}

/// Who opens a tool session, on which server, for which tool.
#[derive(Debug, Clone)]
pub struct Opener {
    pub server_id: Uuid,
    pub peer_id: String,
    pub hostname: String,
    pub user_id: Uuid,
    pub username: String,
    pub idle_timeout_seconds: i32,
    pub tool: Tool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    Opening,
    Open,
    Closed(String),
}

/// A call for the session's task: its number, the encoded `ToolCall`,
/// and where its encoded answer goes.
struct Call {
    id: u32,
    message: Vec<u8>,
    answer: oneshot::Sender<Vec<u8>>,
}

/// A tool session of this instance, shared by the requests of one person
/// on one server for one tool.
pub struct ToolSession {
    attached: Attached,
    tool: Tool,
    calls: mpsc::UnboundedSender<Call>,
    phase: watch::Receiver<Phase>,
    next_id: AtomicU32,
    permits: Semaphore,
    pool: sqlx::PgPool,
    ca: Arc<CertificateAuthority>,
}

impl ToolSession {
    /// The session's ID, as `remote_sessions` and the audit log name it.
    pub fn id(&self) -> Uuid {
        self.attached.id
    }

    pub fn tool(&self) -> Tool {
        self.tool
    }

    fn closed(&self) -> bool {
        matches!(*self.phase.borrow(), Phase::Closed(_))
    }

    fn reason(&self) -> String {
        match &*self.phase.borrow() {
            Phase::Closed(reason) => reason.clone(),
            _ => "the session ended".into(),
        }
    }

    /// Sends `call` once the session is open, and returns its answer; an
    /// error answer is [`ToolsError::Agent`].
    pub async fn call(&self, call: &ToolCall) -> Result<ToolAnswer, ToolsError> {
        let message = call.encode_to_vec();
        if message.len() > MAX_MESSAGE {
            return Err(ToolsError::Invalid(format!(
                "the request is larger than {MAX_MESSAGE} bytes"
            )));
        }
        let mut phase = self.phase.clone();
        let opened =
            tokio::time::timeout(OPEN_WAIT, phase.wait_for(|p| !matches!(p, Phase::Opening)))
                .await
                .map_err(|_| ToolsError::AgentBusy)?
                .map(|p| p.clone())
                .unwrap_or(Phase::Closed("the session ended".into()));
        if let Phase::Closed(reason) = opened {
            return Err(ToolsError::Closed(reason));
        }
        let _permit = self
            .permits
            .acquire()
            .await
            .map_err(|_| ToolsError::Closed(self.reason()))?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (answer, answered) = oneshot::channel();
        self.calls
            .send(Call {
                id,
                message,
                answer,
            })
            .map_err(|_| ToolsError::Closed(self.reason()))?;
        let bytes = match tokio::time::timeout(ANSWER_WAIT, answered).await {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(_)) => return Err(ToolsError::NoAnswer(self.reason())),
            Err(_) => {
                return Err(ToolsError::NoAnswer(
                    "the agent did not answer in time".into(),
                ))
            }
        };
        let answer = ToolAnswer::decode(bytes.as_slice())
            .map_err(|_| ToolsError::NoAnswer("the agent's answer does not decode".into()))?;
        match answer.body {
            Some(tool_answer::Body::Error(error)) => Err(ToolsError::Agent(error)),
            Some(_) => Ok(answer),
            None => Err(ToolsError::NoAnswer(
                "the agent answered nothing; it may be older than the central server".into(),
            )),
        }
    }

    /// `payload` as a change of this session's tool, signed for its
    /// agent.
    fn sign(&self, payload: Vec<u8>) -> Result<Command, ToolsError> {
        let now = jiff::Timestamp::now().as_millisecond();
        let mut command = Command {
            command_id: Uuid::new_v4().to_string(),
            kind: self.tool.change_kind().to_owned(),
            payload,
            signature: Vec::new(),
            issued_at_unix_ms: now,
            expires_at_unix_ms: now + CHANGE_LIFETIME_MS,
            agent_id: self.attached.peer_id.clone(),
        };
        command.signature = self
            .ca
            .sign_command(&command::signed_bytes(&command))
            .map_err(|error| {
                tracing::error!(%error, "cannot sign a change of a tool");
                ToolsError::Sign
            })?;
        Ok(command)
    }

    /// Asks the agent for the change `payload` describes, signed here.
    pub async fn change(&self, payload: Vec<u8>) -> Result<ToolChanged, ToolsError> {
        let call = ToolCall {
            op: Some(tool_call::Op::Change(self.sign(payload)?)),
        };
        match self.call(&call).await?.body {
            Some(tool_answer::Body::Changed(changed)) => Ok(*changed),
            other => {
                tracing::warn!(?other, "tool session: unexpected answer to a change");
                Err(ToolsError::NoAnswer(
                    "the agent answered something unexpected".into(),
                ))
            }
        }
    }

    /// Writes the audit entry `action` of a change, with `details` and
    /// its outcome: `done`, the agent's error code, or `unknown` when no
    /// answer came. Nothing is written when the change never went out.
    pub async fn record<T>(
        &self,
        action: &str,
        mut details: serde_json::Value,
        result: &Result<T, ToolsError>,
    ) -> Result<(), ToolsError> {
        let (outcome, error) = match result {
            Ok(_) => ("done", None),
            Err(ToolsError::Agent(error)) => (error.code.as_str(), Some(error.message.as_str())),
            Err(ToolsError::NoAnswer(why)) => ("unknown", Some(why.as_str())),
            Err(_) => return Ok(()),
        };
        if let Some(fields) = details.as_object_mut() {
            fields.insert("outcome".into(), json!(outcome));
            if let Some(error) = error {
                fields.insert("error".into(), json!(error));
            }
        }
        let mut tx = self.pool.begin().await?;
        audit(&mut tx, &self.attached, action, details).await?;
        tx.commit().await?;
        Ok(())
    }
}

impl RemoteHub {
    /// The session of this person on this server for `opener.tool`,
    /// opened if there is none on this instance.
    pub async fn tool(&self, opener: Opener) -> Result<Arc<ToolSession>, ToolsError> {
        let key = (opener.server_id, opener.user_id, opener.tool);
        if let Some(session) = self.open_tool(key).await {
            return Ok(session);
        }
        // The lock is not held across the database transaction: it would
        // stall every other person's tool requests behind it, as for files.
        let session = self.start_tool(opener).await?;
        let mut sessions = self.inner.tools.lock().await;
        if let Some(existing) = sessions.get(&key).filter(|s| !s.closed()) {
            // Another request opened one meanwhile. Dropping ours drops
            // its call channel, which ends it.
            return Ok(existing.clone());
        }
        sessions.insert(key, session.clone());
        sessions.retain(|_, s| !s.closed());
        Ok(session)
    }

    /// The open session of `key` on this instance, if any.
    async fn open_tool(&self, key: (Uuid, Uuid, Tool)) -> Option<Arc<ToolSession>> {
        let sessions = self.inner.tools.lock().await;
        sessions.get(&key).filter(|s| !s.closed()).cloned()
    }

    async fn start_tool(&self, opener: Opener) -> Result<Arc<ToolSession>, ToolsError> {
        let kind = opener.tool.name();
        let id = Uuid::new_v4();
        // Nobody attaches to a tool session: this hash is of random bytes
        // nobody holds.
        let mut nobody = [0u8; 32];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nobody)
            .map_err(|_| ToolsError::Closed("cannot start the session".into()))?;
        let nobody: String = nobody.iter().map(|b| format!("{b:02x}")).collect();
        let mut tx = self.pool().begin().await?;
        sqlx::query(
            "INSERT INTO remote_sessions (id, server_id, kind, requested_by, username, token_sha256,
                 token_expires_at, connected_at, recorded, idle_timeout_seconds)
             VALUES ($1, $2, $3, $4, $5, $6, now(), now(), false, $7)",
        )
        .bind(id)
        .bind(opener.server_id)
        .bind(kind)
        .bind(opener.user_id)
        .bind(&opener.username)
        .bind(super::token_hash(&nobody))
        .bind(opener.idle_timeout_seconds)
        .execute(&mut *tx)
        .await?;
        let attached = Attached {
            id,
            kind: kind.into(),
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
            max_transfer_bytes: 0,
        };
        audit(
            &mut tx,
            &attached,
            "remote_session.start",
            json!({ "recorded": false }),
        )
        .await?;
        tx.commit().await?;
        let (calls, calls_rx) = mpsc::unbounded_channel();
        let (phase_tx, phase) = watch::channel(Phase::Opening);
        let session = Arc::new(ToolSession {
            attached: attached.clone(),
            tool: opener.tool,
            calls,
            phase,
            next_id: AtomicU32::new(1),
            permits: Semaphore::new(MAX_CALLS),
            pool: self.pool().clone(),
            ca: self.inner.ca.clone(),
        });
        let hub = self.clone();
        tokio::spawn(async move { hub.run_tool(attached, calls_rx, phase_tx).await });
        tracing::info!(session = %id, agent_id = %session.attached.peer_id, kind, "tool session requested");
        Ok(session)
    }

    /// Runs a tool session until it ends.
    async fn run_tool(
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
        // `open` follows a browser; a tool session has none.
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
                self.serve_tool(&attached, channel, &mut inbox, &mut calls, &mut totals)
                    .await
            }
            Err(reason) => reason,
        };
        // Calls waiting for an answer get none.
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
            tracing::error!(session = %attached.id, %error, "cannot record the end of a tool session");
        }
    }

    async fn serve_tool(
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
        let mut pending: HashMap<u32, oneshot::Sender<Vec<u8>>> = HashMap::new();
        let mut answers = Assembler::default();
        loop {
            tokio::select! {
                call = calls.recv() => {
                    idle_at = Instant::now() + idle;
                    let Some(call) = call else {
                        return "closed by the central server".into();
                    };
                    pending.retain(|_, answer| !answer.is_closed());
                    pending.insert(call.id, call.answer);
                    totals.bytes_in += call.message.len() as i64;
                    for part in parts(call.id, &call.message) {
                        let data = RemoteData {
                            body: Some(remote_data::Body::ToolRequest(part)),
                        };
                        if !self.to_agent(&attached.peer_id, sealed(attached, channel, &data)).await {
                            return "the agent is not connected to the central server".into();
                        }
                    }
                }
                inbound = inbox.recv() => match inbound {
                    Some(Inbound::Frame { agent, frame }) if agent == attached.peer_id => {
                        match frame.body {
                            Some(remote_frame::Body::Sealed(bytes)) => match channel.open(frame.counter, &bytes) {
                                Ok(RemoteData { body: Some(remote_data::Body::ToolResponse(part)) }) => {
                                    totals.bytes_out += part.part.len() as i64;
                                    match answers.push(part) {
                                        Ok(Some((id, answer))) => {
                                            if let Some(waiting) = pending.remove(&id) {
                                                let _ = waiting.send(answer);
                                            }
                                        }
                                        Ok(None) => {}
                                        Err(error) => return format!("closed: {error}"),
                                    }
                                }
                                Ok(RemoteData { body: Some(remote_data::Body::Close(reason)) }) => {
                                    return bounded(&reason, "the agent closed the session");
                                }
                                Ok(_) => {}
                                Err(error) => {
                                    tracing::warn!(session = %attached.id, %error, "refused a tool session frame");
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
}

/// `code` of an agent's error, for the API.
pub fn error_code(error: &ToolError) -> &str {
    use monitorflow_common::remote_tools::code;
    match error.code.as_str() {
        code::INVALID
        | code::NOT_FOUND
        | code::PROTECTED
        | code::CHANGED
        | code::PERMISSION_DENIED
        | code::CHANGES_OFF
        | code::BUSY
        | code::UNSUPPORTED => &error.code,
        _ => code::FAILED,
    }
}
