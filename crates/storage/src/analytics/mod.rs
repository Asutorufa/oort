//! Usage ledgers, budget and price settings, and the aggregated usage report.
//!
//! Recording happens beside the conversation (never inside it): nothing here reads or writes
//! messages, the frozen prefix or request parameters.

use async_trait::async_trait;
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};

use crate::pricing::{PricingOverride, TokenCounts};

/// Why a model was called.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CallPurpose {
    #[default]
    Turn,
    Compaction,
    Title,
    SideAsk,
    ApprovalReview,
    /// Sticker auto-tagging (#45): a contact sheet sent to a vision model.
    StickerTagging,
    /// Picking the project of a trigger's event before its session exists (#218).
    TriggerRouting,
}

impl CallPurpose {
    /// Every purpose. `usage_ledger.purpose` has a CHECK listing them too, so a new one needs a
    /// migration.
    pub const ALL: [Self; 7] = [
        Self::Turn,
        Self::Compaction,
        Self::Title,
        Self::SideAsk,
        Self::ApprovalReview,
        Self::StickerTagging,
        Self::TriggerRouting,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Turn => "turn",
            Self::Compaction => "compaction",
            Self::Title => "title",
            Self::SideAsk => "side_ask",
            Self::ApprovalReview => "approval_review",
            Self::StickerTagging => "sticker_tagging",
            Self::TriggerRouting => "trigger_routing",
        }
    }
}

/// One completed LLM call, before pricing.
#[derive(Debug, Clone)]
pub struct LlmUsageRecord {
    /// The calling session (a subagent's rows are booked on its top-level chat).
    /// A private chat's (#278) are only marked as private: its id is never written.
    pub session_id: Option<String>,
    /// Made by a subagent. Only needed for private chats, whose sessions the ledger cannot
    /// look up.
    pub is_subagent: bool,
    pub provider_id: Option<String>,
    pub vendor: String,
    /// The provider's endpoint, which tells regions with their own prices apart. Not stored.
    pub base_url: Option<String>,
    pub model: String,
    pub purpose: CallPurpose,
    pub tokens: TokenCounts,
    pub ttft_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    /// Unix milliseconds.
    pub at_ms: i64,
    /// The cost the caller was told (an ACP agent's `usage_update`), used instead of pricing
    /// the tokens. Such rows are never re-priced.
    pub reported_cost_usd: Option<f64>,
}

/// The vendor of usage reported by external ACP agents (#126).
pub const ACP_VENDOR: &str = "acp";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Builtin,
    /// Hosted by the model provider.
    Server,
    Mcp,
}

impl ToolKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::Server => "server",
            Self::Mcp => "mcp",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolUsageRecord {
    pub session_id: Option<String>,
    pub tool_name: String,
    pub tool_kind: ToolKind,
    pub duration_ms: Option<u64>,
    pub is_error: bool,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BudgetSettings {
    /// `None`: no limit.
    pub monthly_budget_usd: Option<f64>,
    pub warning_threshold_pct: u32,
    /// Optional per model / provider budgets (stored as given).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scoped_budgets: Option<serde_json::Value>,
}

impl Default for BudgetSettings {
    fn default() -> Self {
        Self {
            monthly_budget_usd: None,
            warning_threshold_pct: 80,
            scoped_budgets: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetState {
    Ok,
    Warning,
    Exceeded,
    Unset,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BudgetStatus {
    pub monthly_budget_usd: Option<f64>,
    pub warning_threshold_pct: u32,
    pub usage_pct: f64,
    pub status: BudgetState,
}

/// `warning` from the threshold on, `exceeded` from 100 % on.
pub fn budget_status(settings: &BudgetSettings, month_cost_usd: f64) -> BudgetStatus {
    let limit = settings.monthly_budget_usd.filter(|b| *b > 0.0);
    let usage_pct = limit.map_or(0.0, |b| month_cost_usd / b * 100.0);
    // Sums of floats: 0.1 + 0.7 must still count as having reached 80 % of 1.
    let reached = |pct: f64| usage_pct >= pct - 1e-9;
    let status = match limit {
        None => BudgetState::Unset,
        Some(_) if reached(100.0) => BudgetState::Exceeded,
        Some(_) if reached(f64::from(settings.warning_threshold_pct)) => BudgetState::Warning,
        Some(_) => BudgetState::Ok,
    };
    BudgetStatus {
        monthly_budget_usd: limit,
        warning_threshold_pct: settings.warning_threshold_pct,
        usage_pct,
        status,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportRange {
    Days7,
    Days30,
    /// The current calendar month so far.
    Month,
    Weeks20,
}

impl ReportRange {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "7d" => Self::Days7,
            "30d" => Self::Days30,
            "month" => Self::Month,
            "20w" => Self::Weeks20,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ReportQuery {
    pub range: ReportRange,
    /// Minutes east of UTC; days are cut at the client's local midnight.
    pub tz_offset_minutes: i32,
    /// `(year, month)` of the calendar view; the current month when `None`.
    pub calendar_month: Option<(i32, u32)>,
    pub now_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct UsageSummary {
    pub cost_usd: f64,
    pub cache_saved_usd: f64,
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub thinking_tokens: u64,
    /// Cached share of all input.
    pub cache_hit_rate_pct: f64,
    /// Thinking share of all output.
    pub thinking_share_pct: f64,
    pub turns: u64,
    pub avg_ttft_ms: Option<f64>,
    pub active_days: u64,
    pub total_days: u64,
    pub current_month_cost_usd: f64,
    pub projected_month_cost_usd: f64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DayUsage {
    /// Local date, `YYYY-MM-DD`.
    pub date: String,
    pub cost_usd: f64,
    pub cache_saved_usd: f64,
    pub total_tokens: u64,
    pub cached_tokens: u64,
    /// Uncached input, including cache writes.
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub thinking_tokens: u64,
    pub turns: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelUsage {
    pub model: String,
    pub vendor: String,
    pub calls: u64,
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub output_tokens: u64,
    pub thinking_tokens: u64,
    pub cache_hit_rate_pct: f64,
    pub avg_ttft_ms: Option<f64>,
    pub cost_usd: f64,
    pub cache_saved_usd: f64,
    pub cost_share_pct: f64,
    /// Whether the cost is known: a price applies, or the vendor reports its own (ACP agents).
    pub has_pricing: bool,
    /// Chats that used the model.
    pub sessions: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolStats {
    pub tool_name: String,
    pub tool_kind: String,
    pub calls: u64,
    pub avg_duration_ms: Option<f64>,
    pub error_rate_pct: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionUsage {
    /// `None` once the chat was deleted.
    pub session_id: Option<String>,
    pub title: String,
    pub model: String,
    pub turns: u64,
    pub cache_hit_rate_pct: f64,
    pub cost_usd: f64,
    pub exists: bool,
}

/// What private chats (#278) used, all of them together: nothing tells them apart.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PrivateUsage {
    pub cost_usd: f64,
    pub total_tokens: u64,
    pub turns: u64,
    pub calls: u64,
    pub tool_calls: u64,
    pub cache_hit_rate_pct: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct UsageReport {
    pub summary: UsageSummary,
    /// Part of `summary`; `None` when no private chat was used in the range.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private_usage: Option<PrivateUsage>,
    pub budget: BudgetStatus,
    pub daily_heatmap: Vec<DayUsage>,
    pub month_calendar: Vec<DayUsage>,
    pub trend_14d: Vec<DayUsage>,
    pub by_model: Vec<ModelUsage>,
    pub top_tools: Vec<ToolStats>,
    pub top_sessions: Vec<SessionUsage>,
    /// `YYYY-MM` shown by `month_calendar`.
    pub calendar_month: String,
    /// Ledger rows ever recorded (0: nothing to show yet).
    pub total_records: u64,
}

#[async_trait]
pub trait AnalyticsStore: Send + Sync {
    async fn record_llm_call(&self, call: &LlmUsageRecord) -> Result<(), StoreError>;
    async fn record_tool_call(&self, call: &ToolUsageRecord) -> Result<(), StoreError>;
    async fn usage_report(&self, query: ReportQuery) -> Result<UsageReport, StoreError>;
    async fn budget_settings(&self) -> Result<BudgetSettings, StoreError>;
    async fn set_budget_settings(&self, settings: &BudgetSettings) -> Result<(), StoreError>;
    /// Cost of the current local month so far.
    async fn month_cost(&self, tz_offset_minutes: i32, now_ms: i64) -> Result<f64, StoreError>;
    async fn list_pricing(&self) -> Result<Vec<PricingOverride>, StoreError>;
    /// Adds or replaces an override; `recalculate` re-prices the recorded calls.
    async fn put_pricing(
        &self,
        pricing: &PricingOverride,
        recalculate: bool,
    ) -> Result<(), StoreError>;
    async fn delete_pricing(&self, pattern: &str, recalculate: bool) -> Result<(), StoreError>;
    /// Estimated cost per top-level session (subagent calls roll up into their root), for the
    /// sessions that have any recorded cost.
    async fn session_costs(&self) -> Result<std::collections::BTreeMap<String, f64>, StoreError> {
        Ok(Default::default())
    }
}

mod store;

#[cfg(test)]
use store::tokens_of;
pub(crate) use store::{backfill, rfc3339, snapshot_title};

#[cfg(test)]
mod tests;
