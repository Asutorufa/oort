//! Model unit prices (USD per 1M tokens) and the cost / cache-savings calculation.
//!
//! Resolution order: user override → the models.dev catalog ([`oort_catalog`]: exact, then the
//! model it is a variant of) → `ollama` is free → unknown (`None`, billed as $0 and reported as
//! unpriced).
//!
//! List prices are only an estimate: the higher ones of a long context, batch or off-peak
//! discounts are not modelled. Users correct them with overrides.

use oort_agent::ProviderKind;
use oort_llm::Usage;
use serde::{Deserialize, Serialize};

/// The tokens of one call, split so that no token is counted twice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenCounts {
    /// Input that was neither read from nor written to the cache.
    pub input: u64,
    pub cached_input: u64,
    pub cache_write: u64,
    /// Visible output (without thinking).
    pub output: u64,
    pub thinking: u64,
}

impl TokenCounts {
    /// Normalizes a provider's usage report. Anthropic's `input_tokens` already excludes cache
    /// reads and writes; the other protocols include them. Gemini counts thoughts outside the
    /// candidate tokens; the others include reasoning in the output tokens.
    pub fn from_usage(u: &Usage, kind: ProviderKind) -> Self {
        let cached = u.cache_read_tokens.unwrap_or(0);
        let write = u.cache_creation_tokens.unwrap_or(0);
        let thinking = u.reasoning_tokens.unwrap_or(0);
        let input = match kind {
            ProviderKind::Anthropic => u.input_tokens,
            _ => u.input_tokens.saturating_sub(cached + write),
        };
        let (output, thinking) = match kind {
            ProviderKind::Gemini => (u.output_tokens, thinking),
            _ => {
                let thinking = thinking.min(u.output_tokens);
                (u.output_tokens - thinking, thinking)
            }
        };
        Self {
            input,
            cached_input: cached,
            cache_write: write,
            output,
            thinking,
        }
    }

    pub fn total(&self) -> u64 {
        self.input + self.cached_input + self.cache_write + self.output + self.thinking
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub input: f64,
    pub cached_input: f64,
    pub cache_write: f64,
    pub output: f64,
}

impl Price {
    const fn new(input: f64, cached_input: f64, cache_write: f64, output: f64) -> Self {
        Self {
            input,
            cached_input,
            cache_write,
            output,
        }
    }

    pub const FREE: Price = Price::new(0.0, 0.0, 0.0, 0.0);
}

/// A user-defined price. Missing cache prices fall back to the input price.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PricingOverride {
    /// Exact model id, or a prefix followed by `*`.
    pub model_pattern: String,
    pub input_per_m: Option<f64>,
    pub cached_input_per_m: Option<f64>,
    pub cache_write_per_m: Option<f64>,
    pub output_per_m: Option<f64>,
    #[serde(default, skip_deserializing)]
    pub updated_at: Option<String>,
}

impl PricingOverride {
    pub fn price(&self) -> Price {
        let input = self.input_per_m.unwrap_or(0.0);
        Price {
            input,
            cached_input: self.cached_input_per_m.unwrap_or(input),
            cache_write: self.cache_write_per_m.unwrap_or(input),
            output: self.output_per_m.unwrap_or(0.0),
        }
    }

    pub fn matches(&self, model: &str) -> bool {
        match self.model_pattern.strip_suffix('*') {
            Some(prefix) => model.starts_with(prefix),
            None => self.model_pattern == model,
        }
    }
}

/// The list price in the models.dev catalog. The endpoint tells apart the regions of a vendor,
/// which charge differently.
fn listed(vendor: &str, base_url: Option<&str>, model: &str) -> Option<Price> {
    let provider = oort_catalog::overlay::provider_id(vendor, base_url)?;
    let cost = oort_catalog::current().cost(provider, model)?;
    Some(Price {
        input: cost.input,
        cached_input: cost.cache_read.unwrap_or(cost.input),
        cache_write: cost.cache_write.unwrap_or(cost.input),
        output: cost.output,
    })
}

/// `None`: no price is known (the UI asks the user to set one).
pub fn resolve(
    overrides: &[PricingOverride],
    vendor: &str,
    base_url: Option<&str>,
    model: &str,
) -> Option<Price> {
    // An exact override beats a prefix one; among prefixes the longest wins.
    overrides
        .iter()
        .filter(|o| o.matches(model))
        .max_by_key(|o| (!o.model_pattern.ends_with('*'), o.model_pattern.len()))
        .map(PricingOverride::price)
        .or_else(|| listed(vendor, base_url, model))
        .or_else(|| (vendor == "ollama").then_some(Price::FREE))
}

/// `(actual cost, what caching saved)` in USD. Thinking is billed as output.
pub fn cost(price: Price, t: TokenCounts) -> (f64, f64) {
    let out = (t.output + t.thinking) as f64 * price.output;
    let actual = (t.input as f64 * price.input
        + t.cached_input as f64 * price.cached_input
        + t.cache_write as f64 * price.cache_write
        + out)
        / 1_000_000.0;
    let without_cache =
        ((t.input + t.cached_input + t.cache_write) as f64 * price.input + out) / 1_000_000.0;
    (actual, (without_cache - actual).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn over(pattern: &str, input: f64, output: f64) -> PricingOverride {
        PricingOverride {
            model_pattern: pattern.into(),
            input_per_m: Some(input),
            cached_input_per_m: None,
            cache_write_per_m: None,
            output_per_m: Some(output),
            updated_at: None,
        }
    }

    #[test]
    fn override_beats_catalog_beats_ollama_free() {
        let resolve = |all: &[PricingOverride], vendor, model| resolve(all, vendor, None, model);
        let sonnet = resolve(&[], "anthropic", "claude-sonnet-4-6").unwrap();
        assert_eq!((sonnet.input, sonnet.output), (3.0, 15.0));

        let custom = [over("claude-sonnet-4-6", 1.0, 2.0)];
        let p = resolve(&custom, "anthropic", "claude-sonnet-4-6").unwrap();
        assert_eq!((p.input, p.cached_input, p.output), (1.0, 1.0, 2.0));

        assert_eq!(resolve(&[], "ollama", "llama4"), Some(Price::FREE));
        assert_eq!(
            resolve(&[over("llama4", 5.0, 6.0)], "ollama", "llama4")
                .unwrap()
                .input,
            5.0
        );
        assert_eq!(resolve(&[], "custom", "claude-sonnet-4-6"), None);
        assert_eq!(resolve(&[], "openai", "my-finetune"), None);
    }

    #[test]
    fn exact_override_beats_prefix_and_longest_prefix_wins() {
        let all = [
            over("gpt-*", 1.0, 1.0),
            over("gpt-5*", 2.0, 2.0),
            over("gpt-5-mini", 3.0, 3.0),
        ];
        let input = |model| resolve(&all, "openai", None, model).unwrap().input;
        assert_eq!(input("gpt-5-mini"), 3.0);
        assert_eq!(input("gpt-5.2"), 2.0);
        assert_eq!(input("gpt-4o"), 1.0);
    }

    #[test]
    fn the_endpoint_selects_the_price_list() {
        let input = |url| resolve(&[], "zai", url, "glm-5.3").unwrap().input;
        let global = input(None);
        assert_eq!(input(Some("https://api.z.ai/api/paas/v4")), global);
        assert_ne!(input(Some("https://open.bigmodel.cn/api/paas/v4")), global);
        // A subscription.
        assert_eq!(input(Some("https://api.z.ai/api/coding/paas/v4")), 0.0);
        // A provider without rules of its own.
        assert!(resolve(&[], "groq", None, "openai/gpt-oss-120b").is_some());
    }

    #[test]
    fn cost_and_cache_savings() {
        let price = Price::new(3.0, 0.3, 3.75, 15.0);
        let tokens = TokenCounts {
            input: 1_000_000,
            cached_input: 2_000_000,
            cache_write: 400_000,
            output: 100_000,
            thinking: 100_000,
        };
        let (actual, saved) = cost(price, tokens);
        assert!((actual - (3.0 + 0.6 + 1.5 + 3.0)).abs() < 1e-9);
        // Without a cache every input token costs the input price.
        assert!((saved - ((3.4 * 3.0 + 3.0) - actual)).abs() < 1e-9);
        // A cache write that was never read costs more than no cache: savings never go negative.
        let write_only = TokenCounts {
            cache_write: 1_000_000,
            ..Default::default()
        };
        assert_eq!(cost(price, write_only), (3.75, 0.0));
    }

    #[test]
    fn usage_is_normalized_per_protocol() {
        let u = Usage {
            input_tokens: 100,
            output_tokens: 50,
            total_tokens: None,
            reasoning_tokens: Some(20),
            cache_read_tokens: Some(60),
            cache_creation_tokens: None,
            ..Default::default()
        };
        let openai = TokenCounts::from_usage(&u, ProviderKind::Openai);
        assert_eq!((openai.input, openai.output, openai.thinking), (40, 30, 20));
        let anthropic = TokenCounts::from_usage(&u, ProviderKind::Anthropic);
        assert_eq!((anthropic.input, anthropic.cached_input), (100, 60));
        let gemini = TokenCounts::from_usage(&u, ProviderKind::Gemini);
        assert_eq!((gemini.input, gemini.output, gemini.thinking), (40, 50, 20));
    }
}
