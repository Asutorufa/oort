//! Account rate limits (`account/rateLimits/read`, `account/rateLimits/updated`).
//!
//! Parsed leniently: every field is optional, keys are read in `camelCase` or `snake_case`, and
//! the original object is kept in `raw`. Rolling updates are sparse, so they are
//! [merged](RateLimitsSnapshot::merge) into the last snapshot rather than replacing it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One rate-limit window, such as the 5-hour (`primary`) or weekly (`secondary`) one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RateLimitWindow {
    pub used_percent: Option<f64>,
    pub window_duration_mins: Option<i64>,
    /// Unix seconds.
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CreditsSnapshot {
    pub has_credits: Option<bool>,
    pub unlimited: Option<bool>,
    pub balance: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RateLimitsSnapshot {
    pub primary: Option<RateLimitWindow>,
    pub secondary: Option<RateLimitWindow>,
    pub credits: Option<CreditsSnapshot>,
    pub plan_type: Option<String>,
    pub limit_id: Option<String>,
    pub limit_name: Option<String>,
    /// Why usage is blocked, e.g. `rate_limit_reached`.
    pub rate_limit_reached_type: Option<String>,
    pub raw: Value,
}

/// `v[camel]`, else `v[snake]`, skipping nulls.
fn field<'a>(v: &'a Value, camel: &str, snake: &str) -> Option<&'a Value> {
    [camel, snake]
        .iter()
        .find_map(|k| v.get(*k).filter(|x| !x.is_null()))
}

fn string(v: &Value, camel: &str, snake: &str) -> Option<String> {
    field(v, camel, snake)
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

fn int(v: &Value, camel: &str, snake: &str) -> Option<i64> {
    let x = field(v, camel, snake)?;
    x.as_i64()
        .or_else(|| x.as_f64().map(|f| f as i64))
        .or_else(|| x.as_str()?.parse().ok())
}

impl RateLimitWindow {
    fn parse(v: &Value) -> Option<Self> {
        if !v.is_object() {
            return None;
        }
        let used = field(v, "usedPercent", "used_percent")
            .and_then(|x| x.as_f64().or_else(|| x.as_str()?.parse().ok()));
        Some(Self {
            used_percent: used,
            window_duration_mins: int(v, "windowDurationMins", "window_duration_mins")
                .or_else(|| int(v, "windowMinutes", "window_minutes")),
            resets_at: int(v, "resetsAt", "resets_at"),
        })
    }
}

impl RateLimitsSnapshot {
    /// Reads a `RateLimitSnapshot` object; `None` if `v` is not an object.
    pub fn parse(v: &Value) -> Option<Self> {
        if !v.is_object() {
            return None;
        }
        let credits = field(v, "credits", "credits")
            .filter(|c| c.is_object())
            .map(|c| CreditsSnapshot {
                has_credits: field(c, "hasCredits", "has_credits").and_then(Value::as_bool),
                unlimited: field(c, "unlimited", "unlimited").and_then(Value::as_bool),
                balance: field(c, "balance", "balance").and_then(|b| match b {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                }),
            });
        Some(Self {
            primary: field(v, "primary", "primary").and_then(RateLimitWindow::parse),
            secondary: field(v, "secondary", "secondary").and_then(RateLimitWindow::parse),
            credits,
            plan_type: string(v, "planType", "plan_type"),
            limit_id: string(v, "limitId", "limit_id"),
            limit_name: string(v, "limitName", "limit_name"),
            rate_limit_reached_type: string(v, "rateLimitReachedType", "rate_limit_reached_type"),
            raw: v.clone(),
        })
    }

    /// Applies a sparse update: fields it leaves out, down to a window's own, keep their earlier
    /// values.
    pub fn merge(&mut self, update: Self) {
        fn keep<T>(old: &mut Option<T>, new: Option<T>) {
            if new.is_some() {
                *old = new;
            }
        }
        fn merge_window(old: &mut Option<RateLimitWindow>, new: Option<RateLimitWindow>) {
            match (old.as_mut(), new) {
                (Some(o), Some(n)) => {
                    keep(&mut o.used_percent, n.used_percent);
                    keep(&mut o.window_duration_mins, n.window_duration_mins);
                    keep(&mut o.resets_at, n.resets_at);
                }
                (None, n) => *old = n,
                (Some(_), None) => {}
            }
        }
        // A missing reason alone is no recovery; fresh windows all below 100% are.
        let windows = [&update.primary, &update.secondary];
        let below_limit = windows.iter().any(|w| w.is_some())
            && windows
                .iter()
                .filter_map(|w| w.as_ref())
                .all(|w| w.used_percent.is_some_and(|p| p < 100.0));
        if update.rate_limit_reached_type.is_some() || below_limit {
            self.rate_limit_reached_type = update.rate_limit_reached_type;
        }
        merge_window(&mut self.primary, update.primary);
        merge_window(&mut self.secondary, update.secondary);
        keep(&mut self.credits, update.credits);
        keep(&mut self.plan_type, update.plan_type);
        keep(&mut self.limit_id, update.limit_id);
        keep(&mut self.limit_name, update.limit_name);
        self.raw = update.raw;
    }
}
