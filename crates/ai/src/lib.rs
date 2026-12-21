//! Provider-agnostic AI layer of the remediation loop (ADR-0003, ADR-0039).
//!
//! An [`AiProvider`] gets a system prompt, the incident context as data
//! blocks, the steps so far and what the people handling the incident
//! wrote, and returns the next [`Step`]: a diagnosis plus either one shell
//! command to run or a decision to stop, and a short [`Chat`] reply for
//! the incident page. People's messages are not data:
//! they travel apart from it, as requests to follow within the rules
//! (ADR-0223). The answer is untrusted text: it carries no risk opinion,
//! and the server classifies every command by its own rules
//! (architecture §8).
//!
//! The same providers also suggest the checks a server lacks
//! ([`AiProvider::suggest_checks`], ADR-0239): a list a person reads, each
//! suggestion added, changed or refused by them, never by the AI.
//!
//! [`claude::ClaudeProvider`] calls the Anthropic Messages API,
//! [`openai::OpenAiProvider`] the Chat Completions API of OpenAI or of any
//! server speaking it, local models included (ADR-0096), and
//! [`subscription::SubscriptionProvider`] runs Claude Code signed in to a
//! Claude plan (ADR-0222). The `testing` feature adds a scripted
//! [`testing::MockProvider`].

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use monitorflow_common::config::{AiConfig, AiProviderKind};
use monitorflow_common::redact::Secret;
use serde::Serialize;

mod answer;
pub mod claude;
mod http;
pub mod openai;
pub mod subscription;
// The adapters that read these checks come in the next changes.
#[cfg_attr(not(test), allow(dead_code))]
mod suggest;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use suggest::SUGGEST_TOOL;

/// Asks an AI for the next step of an incident, one command at a time,
/// and for the checks a server lacks.
#[async_trait]
pub trait AiProvider: Send + Sync + std::fmt::Debug {
    /// Short name for logs and the audit trail, like `claude`.
    fn name(&self) -> &str;

    async fn next_step(&self, request: &StepRequest) -> Result<Step, AiError>;

    /// The checks the server described in `request` lacks, each with its
    /// alert (ADR-0239). One request, asked for by a person; the answer
    /// is untrusted text the server checks like a check added by hand.
    /// A provider that cannot suggest checks answers [`AiError::Setup`].
    async fn suggest_checks(&self, request: &SuggestRequest) -> Result<Suggestions, AiError> {
        let _ = request;
        Err(AiError::Setup(format!(
            "{} cannot suggest checks",
            self.name()
        )))
    }
}

/// Everything a provider sees to suggest checks. `context` comes from the
/// server and its monitored host, and must already be redacted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestRequest {
    /// Instructions from the server, the catalogue of kinds included: the
    /// only trusted text sent.
    pub system_prompt: String,
    pub context: Vec<DataBlock>,
}

/// Suggestions kept at most in one answer.
pub const MAX_SUGGESTIONS: usize = 10;

/// The comparisons an alert may use, the side of the values that alarms.
pub const COMPARISONS: [&str; 4] = [">", ">=", "<", "<="];

/// What a provider suggested, each suggestion checked for its shape.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Suggestions {
    pub checks: Vec<CheckSuggestion>,
    /// Suggestions that failed their checks, or came after
    /// [`MAX_SUGGESTIONS`].
    pub left_out: usize,
}

/// One check the AI suggests, with the alert that comes with it. Its
/// shape is checked; whether it is a valid check is the server's to say.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckSuggestion {
    /// Lowercase letters, digits and `_`, like `systemd`.
    pub kind: String,
    /// Names and values as given, on one line each.
    pub params: BTreeMap<String, String>,
    /// 10 to 86400.
    pub interval_seconds: u32,
    /// The suffix of the metric the alert watches, like `active`.
    pub metric: String,
    /// One of [`COMPARISONS`].
    pub comparison: &'static str,
    /// At least one of the two is given.
    pub warning: Option<f64>,
    pub critical: Option<f64>,
    /// How long the value must stay past it, 0 to 1440.
    pub duration_minutes: u32,
    /// Why, in one line of at most 300 characters. Untrusted text.
    pub justification: String,
}

/// Everything a provider sees for one step. `context` and the outcomes in
/// `history` come from monitored hosts, and `messages` from people: all
/// must already be redacted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepRequest {
    /// Instructions from the server, the only trusted text sent.
    pub system_prompt: String,
    pub context: Vec<DataBlock>,
    /// Earlier steps with what became of them, oldest first.
    pub history: Vec<EarlierStep>,
    /// What the people handling the incident wrote, oldest first. Not
    /// data: providers send them apart from it, as requests to follow
    /// within the rules (ADR-0223).
    pub messages: Vec<PersonMessage>,
}

/// A message from a person handling the incident, a user with the right
/// to approve its commands (ADR-0223).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonMessage {
    /// The person's user name.
    pub author: String,
    pub text: String,
    /// How many steps of `history` came before it.
    pub after_step: usize,
}

/// A named piece of untrusted data, like recent logs or sensor history.
/// Providers send it apart from the instructions, never inlined in them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataBlock {
    pub title: String,
    pub content: String,
}

/// One earlier answer of the AI and what became of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EarlierStep {
    /// A command it proposed.
    Command(Exchange),
    /// A decision to stop, after which a person's message resumed the
    /// incident.
    Stop {
        diagnosis: String,
        decision: StopDecision,
    },
}

impl From<Exchange> for EarlierStep {
    fn from(exchange: Exchange) -> Self {
        Self::Command(exchange)
    }
}

/// One earlier step that proposed a command, and its outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exchange {
    pub diagnosis: String,
    pub proposal: ProposedCommand,
    pub outcome: CommandOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CommandOutcome {
    /// `command` is what actually ran, which an approver may have edited.
    /// `exit_code` is `None` when the process was killed by a signal or
    /// timed out.
    Executed {
        command: String,
        exit_code: Option<i32>,
        output: String,
    },
    /// Rejected by an approver, blocked by policy, or left when the
    /// incident stopped before it ran.
    NotRun { reason: String },
}

/// What the provider wants next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub diagnosis: String,
    pub action: Action,
    /// The short texts the incident page shows as a conversation.
    pub chat: Chat,
}

/// What the AI says to people at a step, apart from its diagnosis
/// (ADR-0223). Every field is optional: one the model left out, or that
/// failed its check, is `None` or empty, and the step stands without it.
/// Untrusted text, on one line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chat {
    /// 1 to 3 short sentences: what it is doing or did, and the answer to
    /// the newest message when people wrote.
    pub reply: Option<String>,
    /// A few words on what the previous command showed or changed.
    pub previous_result: Option<String>,
    /// With a command: what it will do, as an approver needs it.
    pub effect: Option<String>,
    /// With a stop: at most [`MAX_CHOICES`] next steps a person can pick.
    pub options: Vec<Choice>,
}

/// Next steps offered with a stop, at most.
pub const MAX_CHOICES: usize = 3;

/// A next step offered to people when the AI stops. Picking it sends
/// `request` as their own message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Choice {
    /// 1 to 3 words, like "Docker".
    pub title: String,
    /// One short sentence.
    pub detail: String,
    /// A button label, one verb, like "Analyse".
    pub action: String,
    /// The message sent in the person's name, written as them asking.
    pub request: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Run(ProposedCommand),
    Stop(StopDecision),
}

/// One shell command, on one line, with the AI's reasoning shown to
/// approvers. There is deliberately no risk field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposedCommand {
    pub command: String,
    pub reasoning: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopDecision {
    pub outcome: StopOutcome,
    pub reason: String,
}

impl Step {
    pub fn run(
        diagnosis: impl Into<String>,
        command: impl Into<String>,
        reasoning: impl Into<String>,
    ) -> Self {
        Self {
            diagnosis: diagnosis.into(),
            action: Action::Run(ProposedCommand {
                command: command.into(),
                reasoning: reasoning.into(),
            }),
            chat: Chat::default(),
        }
    }

    pub fn stop(
        diagnosis: impl Into<String>,
        outcome: StopOutcome,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            diagnosis: diagnosis.into(),
            action: Action::Stop(StopDecision {
                outcome,
                reason: reason.into(),
            }),
            chat: Chat::default(),
        }
    }

    /// The same step with `chat`.
    pub fn with_chat(self, chat: Chat) -> Self {
        Self { chat, ..self }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopOutcome {
    /// The AI believes the problem is fixed; the sensor decides.
    Resolved,
    /// A human must take over.
    Escalate,
}

/// Errors of a provider. Messages never hold the API key or request URL.
#[derive(Debug, thiserror::Error)]
pub enum AiError {
    /// `reason` never holds the key.
    #[error("AI API key file {}: {reason}", path.display())]
    ApiKeyFile { path: PathBuf, reason: String },
    #[error("invalid AI API key: {0}")]
    InvalidApiKey(&'static str),
    /// A base URL that is not one, or plain HTTP to a public address.
    #[error("AI address: {0}")]
    InvalidAddress(String),
    #[error("AI request failed: {0}")]
    Transport(String),
    #[error("AI API answered HTTP {status} ({}): {message}", error_type.as_deref().unwrap_or("unknown error"))]
    Api {
        status: u16,
        error_type: Option<String>,
        message: String,
        request_id: Option<String>,
    },
    #[error("AI declined to answer (category: {})", category.as_deref().unwrap_or("none"))]
    Refused { category: Option<String> },
    #[error("AI answer was cut off by max_tokens")]
    Truncated,
    #[error("malformed AI answer: {0}")]
    Malformed(String),
    /// Claude Code, for a Claude plan, is missing or signed out: what to
    /// do, in plain words.
    #[error("{0}")]
    Setup(String),
}

impl AiError {
    /// Whether the same request may succeed later. Providers already
    /// retried these before giving up.
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Transport(_) => true,
            Self::Api { status, .. } => is_retryable_status(*status),
            _ => false,
        }
    }
}

/// HTTP statuses worth retrying: rate limits, server errors, overload.
pub(crate) fn is_retryable_status(status: u16) -> bool {
    matches!(status, 408 | 409 | 429 | 500..=599)
}

/// What a provider needs, from the configuration or the web interface.
/// `Debug` hides the key.
#[derive(Debug, Clone)]
pub struct Connection {
    pub kind: AiProviderKind,
    /// Required but for [`AiProviderKind::OpenAiCompatible`].
    pub api_key: Option<Secret>,
    /// Required for [`AiProviderKind::OpenAiCompatible`]; otherwise
    /// replaces the provider's own address, which only tests do.
    pub base_url: Option<String>,
    pub model: String,
    /// `None` takes the provider's default.
    pub max_tokens: Option<u32>,
    pub request_timeout: Duration,
    /// Claude Code's home, for [`AiProviderKind::ClaudeSubscription`];
    /// `None` takes the server's own.
    pub claude_home: Option<PathBuf>,
}

/// A built provider, kept typed for what only the web interface asks:
/// tests and model lists.
enum Built {
    Claude(claude::ClaudeProvider),
    OpenAi(openai::OpenAiProvider),
    Subscription(subscription::SubscriptionProvider),
}

impl Connection {
    /// The configured key, model and limits, without the key.
    pub fn from_config(config: &AiConfig) -> Self {
        Self {
            kind: config.provider,
            api_key: None,
            base_url: config.base_url.clone(),
            model: config.model.clone(),
            max_tokens: config.max_tokens,
            request_timeout: Duration::from_secs(config.request_timeout),
            claude_home: config.claude_home.clone(),
        }
    }

    /// The provider these settings describe.
    pub fn provider(&self) -> Result<Arc<dyn AiProvider>, AiError> {
        Ok(match self.build()? {
            Built::Claude(provider) => Arc::new(provider),
            Built::OpenAi(provider) => Arc::new(provider),
            Built::Subscription(provider) => Arc::new(provider),
        })
    }

    fn build(&self) -> Result<Built, AiError> {
        let flavor = match self.kind {
            AiProviderKind::Anthropic => {
                let key = self
                    .api_key
                    .clone()
                    .ok_or(AiError::InvalidApiKey("Anthropic needs an API key"))?;
                let mut options = claude::ClaudeOptions::new(key);
                options.model.clone_from(&self.model);
                options.max_tokens = self.max_tokens.unwrap_or(claude::DEFAULT_MAX_TOKENS);
                options.request_timeout = self.request_timeout;
                if let Some(url) = &self.base_url {
                    options.base_url.clone_from(url);
                }
                return Ok(Built::Claude(claude::ClaudeProvider::new(options)?));
            }
            AiProviderKind::ClaudeSubscription => {
                return Ok(Built::Subscription(self.subscription()?));
            }
            AiProviderKind::OpenAi => openai::Flavor::OpenAi,
            AiProviderKind::OpenAiCompatible => openai::Flavor::Compatible,
        };
        let base_url = match (&self.base_url, flavor) {
            (Some(url), _) => url.clone(),
            (None, openai::Flavor::OpenAi) => openai::OPENAI_BASE_URL.to_owned(),
            (None, openai::Flavor::Compatible) => {
                return Err(AiError::InvalidAddress(
                    "enter the address of the model server".into(),
                ))
            }
        };
        let mut options = openai::OpenAiOptions::new(flavor, base_url, &self.model);
        options.api_key.clone_from(&self.api_key);
        if let Some(max_tokens) = self.max_tokens {
            options.max_tokens = max_tokens;
        }
        options.request_timeout = self.request_timeout;
        Ok(Built::OpenAi(openai::OpenAiProvider::new(options)?))
    }

    fn subscription(&self) -> Result<subscription::SubscriptionProvider, AiError> {
        let mut options = subscription::SubscriptionOptions::new(self.claude_home.clone());
        options.model.clone_from(&self.model);
        options.request_timeout = self.request_timeout;
        subscription::SubscriptionProvider::new(options)
    }

    /// Whether Claude Code is installed and signed in, for
    /// [`AiProviderKind::ClaudeSubscription`].
    pub async fn subscription_status(&self) -> subscription::SubscriptionStatus {
        match self.subscription() {
            Ok(provider) => provider.status().await,
            Err(error) => subscription::SubscriptionStatus {
                error: Some(subscription::explain(&error)),
                ..Default::default()
            },
        }
    }

    /// Whether these settings work, with the smallest real request, or
    /// what is wrong in plain words.
    pub async fn check(&self) -> Result<(), String> {
        let result = match self.build() {
            Ok(Built::Claude(provider)) => provider.check().await,
            Ok(Built::OpenAi(provider)) => provider.check().await,
            Ok(Built::Subscription(provider)) => provider.check().await,
            Err(error) => Err(error),
        };
        result.map_err(|error| self.explain(&error))
    }

    /// The models the provider's server offers, or what is wrong in plain
    /// words. Anthropic's short list lives in [`claude::MODELS`], also for
    /// a Claude plan.
    pub async fn models(&self) -> Result<Vec<String>, String> {
        let result = match self.build() {
            Ok(Built::Claude(_) | Built::Subscription(_)) => {
                Ok(claude::MODELS.iter().map(|m| m.id.to_owned()).collect())
            }
            Ok(Built::OpenAi(provider)) => provider.models().await,
            Err(error) => Err(error),
        };
        result.map_err(|error| self.explain(&error))
    }

    fn explain(&self, error: &AiError) -> String {
        match self.kind {
            AiProviderKind::Anthropic => claude::explain(error),
            AiProviderKind::OpenAi => {
                openai::explain(openai::Flavor::OpenAi, openai::OPENAI_BASE_URL, error)
            }
            AiProviderKind::OpenAiCompatible => openai::explain(
                openai::Flavor::Compatible,
                self.base_url.as_deref().unwrap_or_default(),
                error,
            ),
            AiProviderKind::ClaudeSubscription => subscription::explain(error),
        }
    }
}

/// Builds the configured provider, or `None` when AI is disabled. The key
/// is read from `api_key_file`, which a model server without keys does
/// not need.
pub async fn from_config(config: &AiConfig) -> Result<Option<Arc<dyn AiProvider>>, AiError> {
    if !config.enabled {
        return Ok(None);
    }
    let mut connection = Connection::from_config(config);
    connection.api_key = read_config_key(config).await?;
    connection.provider().map(Some)
}

/// The key of `config`'s `api_key_file`, if any.
pub async fn read_config_key(config: &AiConfig) -> Result<Option<Secret>, AiError> {
    match config.api_key_file {
        Some(_) => claude::read_config_key(config).await.map(Some),
        None => Ok(None),
    }
}
