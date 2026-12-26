//! Finding a model under the names it goes by.

use crate::{Catalog, Cost, Limit, Model, Provider, ThinkingSupport};

/// Vendors serving their own models. What they say about a model holds for a proxy or gateway that
/// serves it under the same name.
const MAKERS: [&str; 10] = [
    "anthropic",
    "openai",
    "google",
    "zai",
    "moonshotai",
    "minimax",
    "deepseek",
    "alibaba",
    "xai",
    "mistral",
];

/// Whether `model` is a variant (snapshot date, preview, …) of the catalog entry `base`. A short
/// number after the base is a different model version (`claude-opus-4` vs `claude-opus-4-9`),
/// and so is a dotted one (`gpt-5` vs `gpt-5.9`).
pub fn is_variant_of(model: &str, base: &str) -> bool {
    let Some(rest) = model.strip_prefix(base) else {
        return false;
    };
    let Some(tail) = rest.strip_prefix(['-', '@', ':', '[']) else {
        return false;
    };
    let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
    let is_minor_version =
        (1..=2).contains(&digits) && matches!(tail.as_bytes().get(digits), None | Some(b'-'));
    // `-09-2025`-style preview dates only follow a word (`-preview-09-2025`), so a leading
    // short number is always a version.
    !is_minor_version
}

/// The model named `id`, or the one it is a variant of. Names are lowercase.
fn best<'a>(id: &str, models: impl Iterator<Item = (String, &'a Model)>) -> Option<&'a Model> {
    let mut best: Option<(usize, &Model)> = None;
    for (name, model) in models {
        if name == id {
            return Some(model);
        }
        if is_variant_of(id, &name) && best.is_none_or(|(len, _)| name.len() > len) {
            best = Some((name.len(), model));
        }
    }
    best.map(|(_, m)| m)
}

impl Provider {
    /// The entry of `id`, or of the model it is a variant of.
    pub fn model(&self, id: &str) -> Option<&Model> {
        let id = id.trim();
        let id = id.strip_prefix("models/").unwrap_or(id);
        self.models.get(id).or_else(|| {
            let names = self.models.iter();
            best(
                &id.to_ascii_lowercase(),
                names.map(|(name, m)| (name.to_ascii_lowercase(), m)),
            )
        })
    }
}

impl Catalog {
    /// `provider` is a models.dev id (see [`crate::overlay::provider_id`]).
    pub fn model(&self, provider: &str, model: &str) -> Option<&Model> {
        self.provider(provider)?.model(model)
    }

    /// The list price of a model.
    pub fn cost(&self, provider: &str, model: &str) -> Option<Cost> {
        match self.model(provider, model) {
            Some(m) => m.cost,
            None => self.retired(provider, model)?.cost,
        }
    }

    /// models.dev drops a maker's models before its API does. Gateways that charge the maker's
    /// price list them longer, as `anthropic/claude-sonnet-4.5`.
    fn retired(&self, maker: &str, model: &str) -> Option<&Model> {
        if !["anthropic", "openai", "google"].contains(&maker) {
            return None;
        }
        let id = model.trim().to_ascii_lowercase().replace('.', "-");
        ["openrouter", "vercel"].iter().find_map(|gateway| {
            let models = self.provider(gateway)?.models.iter();
            let own = models.filter_map(|(name, m)| {
                let name = name.strip_prefix(maker)?.strip_prefix('/')?;
                Some((name.to_ascii_lowercase().replace('.', "-"), m))
            });
            best(&id, own)
        })
    }

    /// The limits of a model, also when only its maker lists it.
    pub fn limit(&self, provider: Option<&str>, model: &str) -> Option<Limit> {
        provider
            .and_then(|p| self.model(p, model).or_else(|| self.retired(p, model)))
            .or_else(|| self.by_maker(model))
            .map(|m| m.limit)
    }

    /// Whether `model` accepts image inputs; `None` when the model or its modalities are unknown.
    pub fn supports_vision(&self, provider: Option<&str>, model: &str) -> Option<bool> {
        let m = provider
            .and_then(|p| self.model(p, model).or_else(|| self.retired(p, model)))
            .or_else(|| self.by_maker(model))?;
        let mods = m.modalities.as_ref()?;
        if mods.input.is_empty() {
            return None;
        }
        Some(mods.input.iter().any(|x| x.eq_ignore_ascii_case("image")))
    }

    /// What `model` can be asked about thinking; `None` when that is not known.
    pub fn thinking(&self, provider: Option<&str>, model: &str) -> Option<ThinkingSupport> {
        let support = |m: &Model| m.reasoning_options.as_deref().map(ThinkingSupport::of);
        let maker = || self.by_maker(model).and_then(support);
        if let Some(m) = provider.and_then(|p| self.model(p, model)) {
            if !m.reasoning {
                return Some(ThinkingSupport::default());
            }
            // Resellers tend to list only the levels.
            return support(m).map(|s| ThinkingSupport {
                toggle: s.toggle || (!s.levels.is_empty() && maker().is_some_and(|m| m.toggle)),
                ..s
            });
        }
        // Someone else serves it: the levels are the model's own, but whether a model without them
        // takes any is up to the server.
        maker().filter(|s| !s.levels.is_empty())
    }

    /// `anthropic/claude-opus-4.8`, `us.anthropic.claude-opus-5-20260601-v1:0`, …
    fn by_maker(&self, model: &str) -> Option<&Model> {
        let name = model.rsplit('/').next()?.to_ascii_lowercase();
        let name = match name.find("claude-") {
            Some(at) => name[at..].replace('.', "-"),
            None => name,
        };
        MAKERS.iter().find_map(|id| self.model(id, &name))
    }
}
