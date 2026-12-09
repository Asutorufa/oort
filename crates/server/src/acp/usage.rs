//! External agents' usage in Oort's usage ledger (#126, #144, #176): what the agent reports is
//! booked with Oort's own calls, so Usage & budget count both.
//!
//! Two reports feed it. `usage_update.cost` is the agent's running USD cost for the session;
//! end-of-turn usage (`ExternalTurnUsage`, populated from ACP `PromptResponse.usage` or a direct
//! backend's turn stats) is the tokens one turn consumed. Within a turn the cost grows are added
//! up and booked with the turn's tokens as one ledger row, so a turn is counted once. An agent
//! that reports tokens but no cost (a subscription such as `codex-acp`) books the tokens at `$0`;
//! one that reports only cost books the cost alone. `usage_update.used` / `size` is the context
//! window's occupancy, not consumption: it stays with the chat's context bar (`sessions.acp_usage`).

use oort_acp::protocol::{Usage, UsageUpdate};
use oort_storage::acp::AcpSessionBinding;
use oort_storage::pricing::TokenCounts;

use crate::acp::driver::ExternalTurnUsage;
use crate::registry::Registry;

/// What the agent's running cost grew by since its last `usage_update` (the binding before this
/// one was stored). A cost that went down (a new agent session) counts from zero. `None` when
/// the update has no USD cost or it did not grow.
pub fn cost_delta(before: Option<&AcpSessionBinding>, u: &UsageUpdate) -> Option<f64> {
    let cost = u.cost.as_ref()?;
    if !cost.currency.eq_ignore_ascii_case("USD") || !cost.amount.is_finite() {
        return None;
    }
    let previous = before
        .and_then(|b| b.acp_usage.as_ref())
        .and_then(|v| v.pointer("/cost/amount"))
        .and_then(serde_json::Value::as_f64)
        .unwrap_or(0.0);
    let delta = if cost.amount >= previous {
        cost.amount - previous
    } else {
        cost.amount
    };
    (delta > 0.0).then_some(delta)
}

/// A turn's `PromptResponse.usage` as the ledger's disjoint counts. Agents differ on whether
/// `inputTokens` includes cache reads and writes and whether `outputTokens` includes thoughts;
/// when the parts add up to more than `totalTokens`, the overlap is taken out.
pub fn turn_tokens(u: &Usage) -> TokenCounts {
    let read = u.cached_read_tokens.unwrap_or(0);
    let write = u.cached_write_tokens.unwrap_or(0);
    let thought = u.thought_tokens.unwrap_or(0);
    let mut t = TokenCounts {
        input: u.input_tokens,
        cached_input: read,
        cache_write: write,
        output: u.output_tokens,
        thinking: thought,
    };
    let sum = |t: &TokenCounts| t.input + t.cached_input + t.cache_write + t.output + t.thinking;
    if u.total_tokens > 0 && sum(&t) > u.total_tokens && t.input >= read + write {
        t.input -= read + write;
    }
    if u.total_tokens > 0 && sum(&t) > u.total_tokens && t.output >= thought {
        t.output -= thought;
    }
    t
}

/// Books one external-agent turn in the usage ledger (vendor `acp`, the agent's name as the
/// model): its tokens, if the agent reported them, with the cost it grew by during the turn
/// (`$0` for an agent that reports no cost). Nothing is booked when the agent reported neither.
pub async fn book_turn(
    registry: &Registry,
    session_id: &str,
    agent_id: Option<&str>,
    usage: Option<&ExternalTurnUsage>,
    cost: f64,
) {
    let tokens = usage.map(|u| u.tokens).unwrap_or_default();
    let total_cost = cost + usage.and_then(|u| u.reported_cost_usd).unwrap_or(0.0);
    let has_tokens = tokens != TokenCounts::default();
    if !has_tokens && total_cost <= 0.0 {
        return;
    }
    let agent = match agent_id {
        Some(id) => registry.acp_agents.get_acp_agent(id).await.ok(),
        None => None,
    };
    let record = oort_storage::analytics::LlmUsageRecord {
        session_id: Some(session_id.to_string()),
        provider_id: agent.as_ref().map(|a| a.id.clone()),
        vendor: oort_storage::analytics::ACP_VENDOR.into(),
        model: agent.map(|a| a.name).unwrap_or_else(|| "ACP agent".into()),
        purpose: oort_storage::analytics::CallPurpose::Turn,
        tokens,
        ttft_ms: None,
        duration_ms: None,
        at_ms: crate::now_ms(),
        reported_cost_usd: Some(total_cost.max(0.0)),
    };
    if let Err(e) = registry.analytics.record_llm_call(&record).await {
        tracing::warn!(session = %session_id, error = %e, "ACP usage not booked");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(v: serde_json::Value) -> Usage {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn disjoint_counts_are_kept() {
        // Anthropic-style: input excludes cache, output excludes thoughts.
        let t = turn_tokens(&usage(serde_json::json!({
            "totalTokens": 1000, "inputTokens": 100, "outputTokens": 200,
            "thoughtTokens": 50, "cachedReadTokens": 600, "cachedWriteTokens": 50
        })));
        assert_eq!(
            (t.input, t.cached_input, t.cache_write, t.output, t.thinking),
            (100, 600, 50, 200, 50)
        );
    }

    #[test]
    fn overlapping_counts_are_split() {
        // OpenAI-style: input includes cache reads, output includes reasoning.
        let t = turn_tokens(&usage(serde_json::json!({
            "totalTokens": 1700, "inputTokens": 1200, "outputTokens": 500,
            "thoughtTokens": 100, "cachedReadTokens": 800
        })));
        assert_eq!(
            (t.input, t.cached_input, t.output, t.thinking),
            (400, 800, 400, 100)
        );
    }
}
