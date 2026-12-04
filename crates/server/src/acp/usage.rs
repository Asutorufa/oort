//! ACP agents' cost in Oort's usage ledger (#126): what `usage_update` reports is booked with
//! Oort's own calls, so Usage & budget count both.

use oort_storage::acp::AcpSessionBinding;

use crate::registry::Registry;

/// Books what the agent's running cost grew by since its last `usage_update` in the usage
/// ledger (vendor `acp`, the agent's name as the model), where Usage & budget count it with
/// Oort's own calls. A cost that went down (a new agent session) counts from zero.
pub async fn book_cost(
    registry: &Registry,
    session_id: &str,
    before: Option<&AcpSessionBinding>,
    u: &oort_acp::protocol::UsageUpdate,
) {
    let Some(cost) = &u.cost else { return };
    if !cost.currency.eq_ignore_ascii_case("USD") || !cost.amount.is_finite() {
        return;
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
    if delta <= 0.0 {
        return;
    }
    let agent = match before.and_then(|b| b.acp_agent_id.as_deref()) {
        Some(id) => registry.acp_agents.get_acp_agent(id).await.ok(),
        None => None,
    };
    let record = oort_storage::analytics::LlmUsageRecord {
        session_id: Some(session_id.to_string()),
        provider_id: agent.as_ref().map(|a| a.id.clone()),
        vendor: oort_storage::analytics::ACP_VENDOR.into(),
        model: agent.map(|a| a.name).unwrap_or_else(|| "ACP agent".into()),
        purpose: oort_storage::analytics::CallPurpose::Turn,
        tokens: Default::default(),
        ttft_ms: None,
        duration_ms: None,
        at_ms: crate::now_ms(),
        reported_cost_usd: Some(delta),
    };
    if let Err(e) = registry.analytics.record_llm_call(&record).await {
        tracing::warn!(session = %session_id, error = %e, "ACP cost not booked");
    }
}
