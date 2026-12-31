//! Database-agnostic storage of workbench configuration: LLM providers, MCP servers and
//! presets (agent templates).
//!
//! The engine never reads this. Applications resolve a record into a `ModelClient` /
//! `ToolExecutor` when a session is created or resumed. Editing or deleting a record never
//! touches existing sessions: their system prompt and tool catalog are frozen in the session
//! store.
//!
//! Secret fields (`api_key`, header values, stdio env values, bearer tokens) are stored as given:
//! either a literal or an `env:NAME` reference (see [`crate::secret`]).

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::store::StoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// OpenAI (Responses API).
    Openai,
    Anthropic,
    Gemini,
    /// Any server implementing OpenAI Chat Completions (`base_url` required).
    OpenaiCompatible,
    /// Offline echo model (for trying the workbench without keys).
    Mock,
}

impl ProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::OpenaiCompatible => "openai_compatible",
            Self::Mock => "mock",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        serde_json::from_value(serde_json::Value::String(s.to_string()))
            .map_err(|_| StoreError::Corrupt(format!("unknown provider kind {s:?}")))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderRecord {
    pub id: String,
    pub name: String,
    pub kind: ProviderKind,
    /// Vendor preset identity, orthogonal to wire protocol (`kind`).
    #[serde(default)]
    pub vendor: oort_llm::Vendor,
    /// The models.dev provider, when it is not one of the [`oort_llm::Vendor`]s (`vendor` is then
    /// `Custom`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_id: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub default_model: String,
    pub extra_headers: BTreeMap<String, String>,
    /// Default provider-hosted server tools for new sessions using this provider.
    #[serde(default)]
    pub default_server_tools: oort_llm::ServerToolConfig,
    /// Optional top-level JSON fields merged into requests (e.g. for custom vendors).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_body: Option<serde_json::Value>,
    pub is_enabled: bool,
    /// Retry a session loop that failed with a transient error (429, 5xx, network).
    #[serde(default)]
    pub auto_retry: AutoRetry,
    /// Generation defaults for sessions created with this provider.
    #[serde(default)]
    pub defaults: ProviderDefaults,
    /// Unix milliseconds.
    pub created_at: i64,
    pub updated_at: i64,
}

impl ProviderRecord {
    /// What the vendor is called in storage, the API and the usage ledger.
    pub fn vendor_id(&self) -> &str {
        self.catalog_id
            .as_deref()
            .unwrap_or_else(|| self.vendor.as_str())
    }

    /// Reads a [`Self::vendor_id`] back: `(vendor, catalog_id)`.
    pub fn parse_vendor(id: &str) -> (oort_llm::Vendor, Option<String>) {
        match oort_llm::Vendor::parse(id) {
            Some(vendor) => (vendor, None),
            None => (oort_llm::Vendor::Custom, Some(id.to_string())),
        }
    }
}

/// How readily a session answers with `render_widget` cards.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Visuals {
    /// Use cards whenever structure or interaction helps.
    #[default]
    Auto,
    /// Only when asked, or when a decision needs one.
    Minimal,
    /// No cards: `render_widget` is not offered.
    Off,
}

impl Visuals {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Minimal => "minimal",
            Self::Off => "off",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        serde_json::from_value(serde_json::Value::String(s.to_string()))
            .map_err(|_| StoreError::Corrupt(format!("unknown visuals preference {s:?}")))
    }
}

/// Which saved memories a Named Bot's sessions may read and write (#256).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScope {
    /// The shared notebook (what every non-bot session sees).
    #[default]
    Global,
    /// Only the bot's own private notebook (`bot:<preset id>`).
    BotOnly,
    /// Reads the shared notebook and its own; writes go to its own.
    Custom,
}

impl MemoryScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::BotOnly => "bot_only",
            Self::Custom => "custom",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        serde_json::from_value(serde_json::Value::String(s.to_string()))
            .map_err(|_| StoreError::Corrupt(format!("unknown memory scope {s:?}")))
    }
}

/// The persona side of a preset (#256): a preset with `is_bot` is shown to people as a named
/// assistant, and its allowlists cap what any session made from it can use.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BotProfile {
    /// Shown as a contact in the Bot roster (Everyday Mode) instead of a technical preset.
    pub is_bot: bool,
    /// Human-friendly name (`Mia · Life Steward`); the preset's `name` when unset.
    pub display_name: Option<String>,
    /// `emoji`, `icon` or `image`.
    pub avatar_kind: Option<String>,
    /// The emoji, the icon's name, or the image's URL / blob reference.
    pub avatar_ref: Option<String>,
    /// The revision of the animated avatar pack it shows (#328); `avatar_ref` is then the pack's
    /// still picture. Unset, it shows none.
    pub avatar_pack_version: Option<String>,
    /// One-line role description.
    pub bio: String,
    pub memory_scope: MemoryScope,
    /// MCP servers a session of this bot may ever bind (`None`: no cap).
    pub allowed_mcp_servers: Option<Vec<String>>,
    /// Builtin tool groups a session of this bot may ever have (`None`: no cap).
    pub allowed_tools: Option<Vec<String>>,
    /// Position in the roster (ascending).
    pub sort_order: i64,
    /// The accent theme of its chats (#309); unset, that of the app.
    pub accent: Option<String>,
    /// The chat scene of its chats (`off`, `auto`, `own` or a scene); unset, that of the app.
    pub chat_scene: Option<String>,
    /// The page of its `own` scene, when it made one; unset, the one every bot has.
    pub scene_html: Option<String>,
    /// A change an external agent proposed with `save_bot` (#256), not applied until the person
    /// reviews it: the fields above stay in force meanwhile.
    pub pending_review: Option<serde_json::Value>,
}

/// Whether a session may change things (#201). Not part of the cached prefix: the host enforces
/// it when tools are dispatched, so it may change at any time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionMode {
    /// Work on the task directly.
    #[default]
    Act,
    /// Explore read-only, then propose a plan for review.
    Plan,
}

impl SessionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Act => "act",
            Self::Plan => "plan",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        Ok(match s {
            "act" => Self::Act,
            "plan" => Self::Plan,
            other => {
                return Err(StoreError::Corrupt(format!(
                    "unknown session mode {other:?}"
                )));
            }
        })
    }
}

/// Provider-neutral thinking level. Each adapter maps it onto its own parameter
/// (`reasoning_effort`, Anthropic `thinking`, Gemini `thinkingConfig`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffort {
    /// Send nothing: the provider's / model's own default.
    #[default]
    Default,
    Off,
    Minimal,
    Low,
    Medium,
    High,
    /// Of a level the model does not have, the closest one it has is sent.
    XHigh,
    Max,
}

impl ReasoningEffort {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Off => "off",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        serde_json::from_value(serde_json::Value::String(s.to_string()))
            .map_err(|_| StoreError::Corrupt(format!("unknown reasoning effort {s:?}")))
    }

    /// `self` unless it is `Default`, then `fallback`.
    pub fn or(self, fallback: Self) -> Self {
        if self == Self::Default {
            fallback
        } else {
            self
        }
    }

    /// The request-level setting (`None` = leave it to the provider).
    pub fn thinking(self) -> Option<oort_llm::ThinkingConfig> {
        use oort_llm::{ReasoningEffort as E, ThinkingConfig};
        match self {
            Self::Default => None,
            Self::Off => Some(ThinkingConfig::default()),
            Self::Minimal => Some(ThinkingConfig::with_effort(E::Minimal)),
            Self::Low => Some(ThinkingConfig::with_effort(E::Low)),
            Self::Medium => Some(ThinkingConfig::with_effort(E::Medium)),
            Self::High => Some(ThinkingConfig::with_effort(E::High)),
            Self::XHigh => Some(ThinkingConfig::with_effort(E::XHigh)),
            Self::Max => Some(ThinkingConfig::with_effort(E::Max)),
        }
    }
}

impl From<oort_llm::ReasoningEffort> for ReasoningEffort {
    fn from(effort: oort_llm::ReasoningEffort) -> Self {
        use oort_llm::ReasoningEffort as E;
        match effort {
            E::Minimal => Self::Minimal,
            E::Low => Self::Low,
            E::Medium => Self::Medium,
            E::High => Self::High,
            E::XHigh => Self::XHigh,
            E::Max => Self::Max,
        }
    }
}

/// What sessions of a provider use unless they say otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ProviderDefaults {
    pub reasoning_effort: ReasoningEffort,
    /// `None`: the provider's default.
    pub temperature: Option<f32>,
    pub max_output_tokens: Option<u32>,
    /// Context window used for compaction thresholds of new sessions.
    pub context_window: Option<u64>,
    /// Per request; long streams count as long as bytes keep arriving.
    pub timeout_secs: u32,
    /// Nucleus sampling, `0..=1`. `None`: the provider's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f32>,
    /// Prompt cache lifetime hint (Anthropic `5m` / `1h`, OpenAI `24h`). `None`: the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_cache_ttl: Option<PromptCacheTtl>,
    /// Processing tier sent as `service_tier` (OpenAI `auto` / `default` / `flex` /
    /// `priority`). `None`: not sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<ServiceTierChoice>,
}

impl Default for ProviderDefaults {
    fn default() -> Self {
        Self {
            reasoning_effort: ReasoningEffort::Default,
            temperature: None,
            max_output_tokens: None,
            context_window: None,
            timeout_secs: 120,
            top_p: None,
            prompt_cache_ttl: None,
            service_tier: None,
        }
    }
}

/// A provider's prompt cache lifetime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PromptCacheTtl {
    #[serde(rename = "5m")]
    FiveMinutes,
    #[serde(rename = "1h")]
    OneHour,
    #[serde(rename = "24h")]
    TwentyFourHours,
}

impl PromptCacheTtl {
    pub fn cache_ttl(self) -> oort_llm::CacheTtl {
        match self {
            Self::FiveMinutes => oort_llm::CacheTtl::FiveMinutes,
            Self::OneHour => oort_llm::CacheTtl::OneHour,
            Self::TwentyFourHours => oort_llm::CacheTtl::TwentyFourHours,
        }
    }
}

/// A provider's processing tier (`service_tier` in the request body).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceTierChoice {
    Auto,
    Default,
    Flex,
    Priority,
}

impl ServiceTierChoice {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Default => "default",
            Self::Flex => "flex",
            Self::Priority => "priority",
        }
    }
}

impl Eq for ProviderDefaults {}

/// Automatic retry of failed loops for one provider. Off by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoRetry {
    pub enabled: bool,
    /// Attempts after the first failure before giving up (1–10).
    pub max_attempts: u32,
}

impl Default for AutoRetry {
    fn default() -> Self {
        Self {
            enabled: false,
            max_attempts: 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpTransportKind {
    StreamableHttp,
    Stdio,
}

impl McpTransportKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StreamableHttp => "streamable_http",
            Self::Stdio => "stdio",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        serde_json::from_value(serde_json::Value::String(s.to_string()))
            .map_err(|_| StoreError::Corrupt(format!("unknown MCP transport {s:?}")))
    }
}

/// Authentication of a Streamable HTTP server. `OAuth` is a reserved extension point: its
/// fields are stored verbatim until a flow is implemented.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum McpAuth {
    #[default]
    None,
    Bearer {
        token: String,
    },
    #[serde(rename = "oauth")]
    OAuth {
        #[serde(flatten)]
        config: BTreeMap<String, serde_json::Value>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerRecord {
    pub id: String,
    /// Also the tool-name prefix (`{name}__{tool}`) inside sessions.
    pub name: String,
    pub transport: McpTransportKind,
    pub url: Option<String>,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
    pub auth: McpAuth,
    pub is_enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Which tool calls need a human decision. Not part of the request prefix, so it may change
/// during a session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalPolicyKind {
    /// Everything runs without asking.
    AutoAll,
    /// Read-only tools run; others ask.
    #[default]
    AutoReadonly,
    /// Every tool call asks.
    AlwaysAsk,
}

impl ApprovalPolicyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AutoAll => "auto_all",
            Self::AutoReadonly => "auto_readonly",
            Self::AlwaysAsk => "always_ask",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        serde_json::from_value(serde_json::Value::String(s.to_string()))
            .map_err(|_| StoreError::Corrupt(format!("unknown approval policy {s:?}")))
    }
}

/// One workspace folder of a preset or standalone session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceRootSpec {
    pub path: String,
    /// Short name tools address it by (`<alias>/<path>`); derived from the folder when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(default)]
    pub is_primary: bool,
    #[serde(default)]
    pub read_only: bool,
}

impl PresetRecord {
    /// The folders new sessions mount: `workspace_roots`, else `workspace_root` as the only
    /// (primary) one.
    pub fn effective_workspace_roots(&self) -> Vec<WorkspaceRootSpec> {
        if !self.workspace_roots.is_empty() {
            return self.workspace_roots.clone();
        }
        self.workspace_root
            .iter()
            .filter(|p| !p.trim().is_empty())
            .map(|p| WorkspaceRootSpec {
                path: p.clone(),
                alias: None,
                is_primary: true,
                read_only: false,
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetRecord {
    pub id: String,
    pub name: String,
    pub description: String,
    pub provider_id: String,
    /// Empty: the provider's default model.
    pub model: String,
    pub system_prompt: String,
    pub mcp_server_ids: Vec<String>,
    /// Include the server's built-in local tools.
    pub builtin_tools: bool,
    pub approval_policy: ApprovalPolicyKind,
    /// Skills whose index is frozen into new sessions (DB ids or `file:<name>`).
    #[serde(default)]
    pub skill_ids: Vec<String>,
    /// Builtin tool groups for new sessions.
    #[serde(default)]
    pub builtin_groups: Vec<String>,
    /// Workspace root for the `workspace` group: the primary root's path when
    /// `workspace_roots` is set (kept in step for older readers).
    #[serde(default)]
    pub workspace_root: Option<String>,
    /// Folders new sessions mount, exactly one of them primary. Empty: `workspace_root` alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspace_roots: Vec<WorkspaceRootSpec>,
    /// Thinking level of new sessions (`default`: the provider's default).
    #[serde(default)]
    pub reasoning_effort: ReasoningEffort,
    /// Widget preference of new sessions.
    #[serde(default)]
    pub visuals: Visuals,
    /// Optional provider-hosted server tools override for new sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled_server_tools: Option<oort_llm::ServerToolConfig>,
    /// Sticker packs the model may use in new sessions (#45): `None` follows each pack's own
    /// switch, an empty list turns stickers off.
    #[serde(default)]
    pub sticker_packs: Option<Vec<String>>,
    /// The mode new sessions start in.
    #[serde(default)]
    pub session_mode: SessionMode,
    /// Named Bot identity and capability boundary (#256).
    #[serde(flatten)]
    pub bot: BotProfile,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Configuration persistence. `create_*` fails with `Conflict` on a duplicate id or name,
/// `update_*` with `NotFound` for an unknown id, and `delete_*` with `Conflict` while a preset
/// still references the record.
#[async_trait]
pub trait ConfigStore: Send + Sync {
    async fn list_providers(&self) -> Result<Vec<ProviderRecord>, StoreError>;
    async fn get_provider(&self, id: &str) -> Result<ProviderRecord, StoreError>;
    async fn create_provider(&self, rec: &ProviderRecord) -> Result<(), StoreError>;
    async fn update_provider(&self, rec: &ProviderRecord) -> Result<(), StoreError>;
    async fn delete_provider(&self, id: &str) -> Result<(), StoreError>;

    async fn list_mcp_servers(&self) -> Result<Vec<McpServerRecord>, StoreError>;
    async fn get_mcp_server(&self, id: &str) -> Result<McpServerRecord, StoreError>;
    async fn create_mcp_server(&self, rec: &McpServerRecord) -> Result<(), StoreError>;
    async fn update_mcp_server(&self, rec: &McpServerRecord) -> Result<(), StoreError>;
    async fn delete_mcp_server(&self, id: &str) -> Result<(), StoreError>;

    async fn list_presets(&self) -> Result<Vec<PresetRecord>, StoreError>;
    async fn get_preset(&self, id: &str) -> Result<PresetRecord, StoreError>;
    async fn create_preset(&self, rec: &PresetRecord) -> Result<(), StoreError>;
    async fn update_preset(&self, rec: &PresetRecord) -> Result<(), StoreError>;
    async fn delete_preset(&self, id: &str) -> Result<(), StoreError>;
}

// ----- MCP OAuth -----------------------------------------------------------------------------

/// How the OAuth client was obtained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OAuthClientSource {
    /// Dynamic Client Registration (RFC 7591).
    Dcr,
    /// `client_id` / `client_secret` configured on the server record.
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OAuthStatus {
    Connected,
    /// Refresh failed or no token yet: the user must authorize again.
    AuthRequired,
}

/// OAuth state of one MCP server. Kept apart from [`McpServerRecord`] so that token refreshes
/// do not change the server record (whose `updated_at` versions pooled connections).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthTokenRecord {
    pub server_id: String,
    pub issuer: String,
    /// Canonical resource URI (RFC 8707) the tokens are bound to.
    pub resource: String,
    pub token_endpoint: String,
    pub registration_endpoint: Option<String>,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub client_source: OAuthClientSource,
    /// Redirect URI of the authorization (empty on records stored before it was kept).
    pub redirect_uri: String,
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    /// Unix milliseconds.
    pub expires_at: Option<i64>,
    /// Space-separated, stored in full (never truncated).
    pub scopes: String,
    pub status: OAuthStatus,
    pub updated_at: i64,
}

#[async_trait]
pub trait OAuthTokenStore: Send + Sync {
    async fn get_oauth_token(
        &self,
        server_id: &str,
    ) -> Result<Option<OAuthTokenRecord>, StoreError>;
    async fn put_oauth_token(&self, rec: &OAuthTokenRecord) -> Result<(), StoreError>;
    async fn delete_oauth_token(&self, server_id: &str) -> Result<(), StoreError>;
}

// ----- skills --------------------------------------------------------------------------------

/// A skill stored in the database (file-based skills live in `SKILL.md` files).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillRecord {
    pub id: String,
    /// `[a-z0-9-]+`, unique; also the `/name` command.
    pub name: String,
    pub description: String,
    /// Markdown instructions, loaded on demand.
    pub body: String,
    pub allowed_tools: Vec<String>,
    pub tags: Vec<String>,
    #[serde(default)]
    pub invocation: SkillInvocation,
    /// Counts the changes of the content, from 1. The store sets it; writes ignore it.
    #[serde(skip, default = "first_version")]
    pub version: i64,
    /// Who wrote this version.
    #[serde(default)]
    pub author: SkillAuthor,
    /// The session whose agent wrote it (local to this database, so never exported).
    #[serde(skip)]
    pub session_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

fn first_version() -> i64 {
    1
}

impl SkillRecord {
    /// Whether both say the same, whoever saved them and when.
    pub fn same_content(&self, other: &Self) -> bool {
        self.name == other.name
            && self.description == other.description
            && self.body == other.body
            && self.allowed_tools == other.allowed_tools
            && self.tags == other.tags
            && self.invocation == other.invocation
    }
}

/// Who wrote a version of a skill.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillAuthor {
    #[default]
    User,
    Agent,
}

/// Settings shared by all skills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillSettings {
    /// New chats that can save skills are told to propose improvements on their own (#265).
    pub suggest_updates: bool,
}

impl Default for SkillSettings {
    fn default() -> Self {
        Self {
            suggest_updates: true,
        }
    }
}

/// How a skill can be invoked explicitly (`/name`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillInvocation {
    /// Offered as `/name` in the composer.
    pub user_invocable: bool,
    /// Shown after the command, e.g. `<domain>`.
    pub argument_hint: Option<String>,
    pub execution_mode: SkillExecutionMode,
    /// Subagent profile for `execution_mode = subagent`.
    pub subagent_profile: Option<String>,
}

impl Default for SkillInvocation {
    fn default() -> Self {
        Self {
            user_invocable: true,
            argument_hint: None,
            execution_mode: SkillExecutionMode::Inline,
            subagent_profile: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillExecutionMode {
    /// The body is appended to the user's message.
    #[default]
    Inline,
    /// An isolated subagent follows the skill; only its summary returns.
    Subagent,
}

#[async_trait]
pub trait SkillStore: Send + Sync {
    async fn list_skills(&self) -> Result<Vec<SkillRecord>, StoreError>;
    async fn get_skill(&self, id: &str) -> Result<SkillRecord, StoreError>;
    async fn create_skill(&self, rec: &SkillRecord) -> Result<(), StoreError>;
    /// Replaces a skill; the version it replaces stays in the history.
    async fn update_skill(&self, rec: &SkillRecord) -> Result<(), StoreError>;
    /// [`Self::update_skill`], refused with [`StoreError::Conflict`] unless the skill is still at
    /// `base_version`.
    async fn update_skill_at(&self, rec: &SkillRecord, base_version: i64)
    -> Result<(), StoreError>;
    /// Deletes a skill and its history.
    async fn delete_skill(&self, id: &str) -> Result<(), StoreError>;
    /// The versions that later ones replaced, newest first.
    async fn list_skill_versions(&self, id: &str) -> Result<Vec<SkillRecord>, StoreError>;
    async fn get_skill_settings(&self) -> Result<SkillSettings, StoreError>;
    async fn save_skill_settings(&self, settings: &SkillSettings) -> Result<(), StoreError>;
}

// ----- memories ------------------------------------------------------------------------------

pub use crate::memory_store::{
    MemoryAuthor, MemoryCategory, MemoryHit, MemoryQuery, MemoryReader, MemoryRecord, MemoryStore,
    MemoryVisibility,
};
