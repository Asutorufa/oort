//! Chat stickers (#45).
//!
//! A sticker is a whole-line marker `[sticker:<pack>/<id>]` in ordinary message text: no new
//! content part, no provider changes. This module keeps a cached catalog of the packs and
//! uses it to
//!
//! - expand the user's markers with emoji, label and text right before a request leaves
//!   ([`StickerModel`]), so the model knows what was sent while history stays as typed;
//! - freeze an "L1 hot palette" of up to [`PALETTE_SIZE`] stickers into a new session's system
//!   prompt (balanced across moods, favorites and recent ones first, shuffled per session);
//! - answer the read-only `search_stickers` tool ("L2", SQLite FTS5) for larger libraries.

pub mod api;
pub mod builtin;
pub mod markers;
pub mod pack;
pub mod plugin;
pub mod tagging;
pub mod telegram;
pub mod tools;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use oort_agent::{LocalTool, ModelClient, SessionStore, Tool, ToolContext, ToolError, ToolOutput};
use oort_llm::{ChatRequest, ChatStream, ContentPart, Role, ToolDefinition};
use oort_storage::stickers::{Sticker, StickerPack, StickerStore};
use serde_json::{Value, json};
use tokio::sync::OnceCell;

use crate::api::ApiError;
use crate::config::SessionConfig;

pub use markers::Marker;

/// Stickers frozen into a session's prompt at most.
pub const PALETTE_SIZE: usize = 30;
pub const SEARCH_STICKERS: &str = "search_stickers";
const DEFAULT_SEARCH_RESULTS: usize = 6;
const MAX_SEARCH_RESULTS: usize = 8;

/// Every pack and sticker, as last read.
#[derive(Default)]
pub struct Catalog {
    pub packs: Vec<StickerPack>,
    pub stickers: Vec<Sticker>,
    by_key: HashMap<(String, String), usize>,
}

impl Catalog {
    pub fn get(&self, pack: &str, id: &str) -> Option<&Sticker> {
        self.by_key
            .get(&(pack.to_string(), id.to_string()))
            .map(|&i| &self.stickers[i])
    }

    pub fn pack(&self, id: &str) -> Option<&StickerPack> {
        self.packs.iter().find(|p| p.id == id)
    }

    fn enabled(&self, pack: &str) -> bool {
        self.pack(pack).is_some_and(|p| p.enabled)
    }
}

/// `😒 呆れ「それだけ？」`: what a sticker shows, in a few characters.
pub fn describe(s: &Sticker) -> String {
    let mut out = String::new();
    if !s.emoji.is_empty() {
        out.push_str(&s.emoji);
    }
    let label = if s.label.is_empty() {
        s.mood.first().map(String::as_str).unwrap_or_default()
    } else {
        s.label.as_str()
    };
    if !label.is_empty() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(label);
    }
    if !s.text.is_empty() {
        out.push_str(&format!("「{}」", s.text));
    }
    if out.is_empty() {
        out.push_str(&s.id);
    }
    out
}

/// One palette / search line: `[sticker:cat/side_eye] 😒 呆れ/ツッコミ「それだけ？」- when`.
pub fn line(s: &Sticker) -> String {
    let mut tags: Vec<&str> = Vec::new();
    for t in std::iter::once(s.label.as_str()).chain(s.mood.iter().map(String::as_str)) {
        if !t.is_empty() && !tags.contains(&t) && tags.len() < 3 {
            tags.push(t);
        }
    }
    let mut out = format!("[sticker:{}/{}]", s.pack_id, s.id);
    if !s.emoji.is_empty() {
        out.push(' ');
        out.push_str(&s.emoji);
    }
    if !tags.is_empty() {
        out.push(' ');
        out.push_str(&tags.join("/"));
    }
    if !s.text.is_empty() {
        out.push_str(&format!("「{}」", s.text));
    }
    if !s.when.is_empty() {
        out.push_str(" - ");
        out.push_str(&s.when.replace('\n', " "));
    }
    out
}

/// The user-facing label of a marker (`[呆れ]`), as in sidebar excerpts and titles.
pub fn label_of(s: &Sticker) -> String {
    let label = [
        s.label.as_str(),
        s.mood.first().map(String::as_str).unwrap_or(""),
        &s.emoji,
    ]
    .into_iter()
    .find(|l| !l.is_empty())
    .unwrap_or(&s.id)
    .to_string();
    format!("[{label}]")
}

pub struct StickerService {
    pub store: Arc<dyn StickerStore>,
    catalog: RwLock<Option<Arc<Catalog>>>,
    ready: OnceCell<()>,
    /// Telegram Bot API base URL (tests point it at a mock server).
    pub telegram_api: RwLock<String>,
}

impl StickerService {
    pub fn new(store: Arc<dyn StickerStore>) -> Self {
        Self {
            store,
            catalog: RwLock::default(),
            ready: OnceCell::new(),
            telegram_api: RwLock::new(telegram::DEFAULT_API.to_string()),
        }
    }

    /// Brings the built-in pack's rows in (once per process).
    async fn ensure_ready(&self) {
        self.ready
            .get_or_init(|| async {
                if let Err(e) = self
                    .store
                    .sync_builtin_sticker_pack(&builtin::get().pack)
                    .await
                {
                    tracing::warn!(error = %e, "built-in sticker pack not synced");
                }
            })
            .await;
    }

    /// Drops the cached catalog after a change.
    pub fn invalidate(&self) {
        *self.catalog.write().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub async fn catalog(&self) -> Result<Arc<Catalog>, ApiError> {
        self.ensure_ready().await;
        if let Some(c) = self
            .catalog
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return Ok(c);
        }
        let packs = self.store.list_sticker_packs().await?;
        let stickers = self.store.list_stickers(None).await?;
        let by_key = stickers
            .iter()
            .enumerate()
            .map(|(i, s)| ((s.pack_id.clone(), s.id.clone()), i))
            .collect();
        let c = Arc::new(Catalog {
            packs,
            stickers,
            by_key,
        });
        *self.catalog.write().unwrap_or_else(|e| e.into_inner()) = Some(c.clone());
        Ok(c)
    }

    /// The media of a sticker and its MIME type.
    pub async fn file(&self, pack: &str, id: &str) -> Result<(Vec<u8>, &'static str), ApiError> {
        let catalog = self.catalog().await?;
        let sticker = catalog
            .get(pack, id)
            .ok_or_else(|| ApiError::NotFound(format!("sticker {pack}/{id}")))?;
        let mime = pack::mime_type(&sticker.format);
        if catalog.pack(pack).is_some_and(|p| p.builtin) {
            let bytes = builtin::get()
                .files
                .get(&sticker.file)
                .ok_or_else(|| ApiError::NotFound(format!("sticker {pack}/{id}")))?;
            return Ok((bytes.to_vec(), mime));
        }
        Ok((self.store.read_sticker_file(sticker).await?, mime))
    }

    /// Downloads a Telegram set (`t.me/addstickers/<name>`) with `token` (unless it is the
    /// saved one's mask) or the saved token; `save` keeps a given token for next time.
    pub async fn fetch_telegram(
        &self,
        url: &str,
        token: Option<&str>,
        save: bool,
    ) -> Result<oort_storage::stickers::NewStickerPack, ApiError> {
        let name = telegram::set_name(url).ok_or_else(|| {
            ApiError::BadRequest("expected a link like https://t.me/addstickers/<name>".into())
        })?;
        let saved = self.store.telegram_bot_token().await?;
        let given = token.map(str::trim).filter(|t| {
            !t.is_empty()
                && saved
                    .as_deref()
                    .is_none_or(|c| oort_agent::secret::mask(c) != *t)
        });
        let raw = given.map(str::to_string).or(saved).ok_or_else(|| {
            ApiError::BadRequest(
                "a Telegram Bot API token is required (Settings → Sticker packs)".into(),
            )
        })?;
        let token =
            oort_agent::secret::resolve(&raw).map_err(|e| ApiError::BadRequest(e.to_string()))?;
        let api = self
            .telegram_api
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let new = telegram::fetch(&api, &token, &name)
            .await
            .map_err(ApiError::BadGateway)?;
        if save && let Some(t) = given {
            self.store.set_telegram_bot_token(Some(t)).await?;
        }
        Ok(new)
    }

    /// The media files of a pack (stored name → bytes), for export and tagging.
    pub async fn pack_files(&self, pack_id: &str) -> Result<Vec<(String, Vec<u8>)>, ApiError> {
        let catalog = self.catalog().await?;
        let mut out = Vec::new();
        for s in catalog.stickers.iter().filter(|s| s.pack_id == pack_id) {
            out.push((s.file.clone(), self.file(&s.pack_id, &s.id).await?.0));
        }
        Ok(out)
    }

    /// A user message with its markers expanded for the model (`None`: nothing to expand).
    pub fn expand(catalog: &Catalog, text: &str) -> Option<String> {
        markers::map_lines(text, |m| {
            let s = catalog.get(m.pack, m.id)?;
            Some(format!("[sticker:{}/{} ({})]", m.pack, m.id, describe(s)))
        })
    }

    /// Text for titles: markers removed, or (for a message of stickers only) their labels.
    pub fn title_text(catalog: &Catalog, text: &str) -> String {
        let mut labels = Vec::new();
        let stripped = markers::map_lines(text, |m| {
            labels.push(
                catalog
                    .get(m.pack, m.id)
                    .map(label_of)
                    .unwrap_or_else(|| "[sticker]".into()),
            );
            Some(String::new())
        });
        match stripped {
            None => text.to_string(),
            Some(rest) if rest.trim().is_empty() => labels.join(" "),
            Some(rest) => rest.trim().to_string(),
        }
    }

    /// `text` for a title or excerpt: markers become `[label]` (left as is without markers or
    /// when the catalog cannot be read).
    pub async fn title_user(&self, text: String) -> String {
        if !text.contains(markers::PREFIX) {
            return text;
        }
        match self.catalog().await {
            Ok(catalog) => Self::title_text(&catalog, &text),
            Err(_) => text,
        }
    }

    /// The packs the model may use in a new session: those `choice` names (a preset's or the
    /// request's), or without a choice every pack switched on for the AI; enabled ones only.
    pub async fn ai_packs(&self, choice: Option<&[String]>) -> Result<Vec<String>, ApiError> {
        let catalog = self.catalog().await?;
        Ok(catalog
            .packs
            .iter()
            .filter(|p| p.enabled)
            .filter(|p| match choice {
                Some(ids) => ids.contains(&p.id),
                None => p.ai_enabled,
            })
            .map(|p| p.id.clone())
            .collect())
    }

    /// The L1 palette of a new session over `packs`, and how many stickers those packs hold.
    pub async fn palette(
        &self,
        packs: &[String],
        seed: &str,
    ) -> Result<(Vec<Sticker>, usize), ApiError> {
        let catalog = self.catalog().await?;
        let all: Vec<Sticker> = catalog
            .stickers
            .iter()
            .filter(|s| packs.contains(&s.pack_id))
            .cloned()
            .collect();
        let total = all.len();
        Ok((sample(all, PALETTE_SIZE, seed), total))
    }

    pub async fn search(
        &self,
        query: &str,
        packs: Option<&[String]>,
        limit: usize,
    ) -> Result<Vec<Sticker>, ApiError> {
        let catalog = self.catalog().await?;
        let found = self.store.search_stickers(query, packs, limit * 2).await?;
        Ok(found
            .into_iter()
            .filter(|s| catalog.enabled(&s.pack_id))
            .take(limit)
            .collect())
    }
}

// ----- L1 palette ----------------------------------------------------------------------------

/// FNV-1a: a stable seed from a session id.
fn seed_of(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Picks at most `n` stickers balanced across moods (favorites and recently used first within
/// each), then shuffles them deterministically by `seed`, so a session's palette is fixed (its
/// prompt prefix stays cacheable) while sessions differ.
pub fn sample(stickers: Vec<Sticker>, n: usize, seed: &str) -> Vec<Sticker> {
    let mut picked = if stickers.len() <= n {
        stickers
    } else {
        let mut groups: BTreeMap<String, Vec<Sticker>> = BTreeMap::new();
        for s in stickers {
            let key = s
                .mood
                .first()
                .filter(|m| !m.is_empty())
                .cloned()
                .or_else(|| Some(s.label.clone()).filter(|l| !l.is_empty()))
                .unwrap_or_else(|| s.emoji.clone())
                .to_lowercase();
            groups.entry(key).or_default().push(s);
        }
        let mut groups: Vec<Vec<Sticker>> = groups.into_values().collect();
        for g in &mut groups {
            g.sort_by(|a, b| {
                b.starred
                    .cmp(&a.starred)
                    .then(b.last_used_at.cmp(&a.last_used_at))
                    .then(b.use_count.cmp(&a.use_count))
                    .then(a.position.cmp(&b.position))
            });
            g.reverse(); // popped from the back
        }
        // Moods with favorites first, then larger ones.
        groups.sort_by_key(|g| {
            (
                std::cmp::Reverse(g.iter().any(|s| s.starred)),
                std::cmp::Reverse(g.len()),
            )
        });
        let mut out = Vec::with_capacity(n);
        while out.len() < n {
            let mut any = false;
            for g in &mut groups {
                if out.len() == n {
                    break;
                }
                if let Some(s) = g.pop() {
                    out.push(s);
                    any = true;
                }
            }
            if !any {
                break;
            }
        }
        out
    };
    // Fisher-Yates with xorshift64*.
    let mut state = seed_of(seed) | 1;
    for i in (1..picked.len()).rev() {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let r = state.wrapping_mul(0x2545_f491_4f6c_dd1d);
        picked.swap(i, (r % (i as u64 + 1)) as usize);
    }
    picked
}

/// The system prompt section of a new session with stickers (`None` without any).
pub fn prompt_section(palette: &[Sticker], total: usize, searchable: bool) -> Option<String> {
    if palette.is_empty() {
        return None;
    }
    let mut out = String::from(
        "<stickers>\nYou can send a sticker by writing its marker alone on its own line. Use at \
         most one per reply and only when it comes naturally: a reaction, a playful tease, a \
         greeting or sign-off, or an answer to the user's own sticker (a reply may be just a \
         sticker). Skip stickers for errors, failures and serious or sensitive topics, do not \
         use one every turn, and avoid repeating one you used recently. Never put a marker \
         inside code.\nThe user's stickers reach you as `[sticker:pack/id (emoji label「text」)]`; \
         write markers as `[sticker:pack/id]` only.\n\nAvailable quick stickers (use at most 1 \
         per reply on its own line; skip for serious/error topics; avoid repeating recently \
         used ones):\n",
    );
    for s in palette {
        out.push_str(&line(s));
        out.push('\n');
    }
    if searchable {
        out.push_str(&format!(
            "\n{} stickers in all: when none above fits, `{SEARCH_STICKERS}` finds others by \
             emotion, emoji or words.\n",
            total
        ));
    }
    out.push_str("</stickers>");
    Some(out)
}

// ----- context expansion ---------------------------------------------------------------------

/// Expands the markers of user messages right before a request leaves (history keeps them as
/// typed). Deterministic for a given catalog, so repeated requests share their prefix.
pub struct StickerModel {
    inner: Arc<dyn ModelClient>,
    service: Arc<StickerService>,
}

impl StickerModel {
    pub fn wrap(inner: Arc<dyn ModelClient>, service: Arc<StickerService>) -> Arc<dyn ModelClient> {
        Arc::new(Self { inner, service })
    }
}

#[async_trait]
impl ModelClient for StickerModel {
    async fn stream(&self, mut request: ChatRequest) -> Result<ChatStream, oort_llm::Error> {
        let has_marker = request.messages.iter().any(|m| {
            m.role == Role::User
                && m.content.iter().any(
                    |p| matches!(p, ContentPart::Text { text, .. } if text.contains(markers::PREFIX)),
                )
        });
        if has_marker {
            match self.service.catalog().await {
                Ok(catalog) => {
                    for m in request.messages.iter_mut().filter(|m| m.role == Role::User) {
                        for part in &mut m.content {
                            if let ContentPart::Text { text, .. } = part
                                && let Some(expanded) = StickerService::expand(&catalog, text)
                            {
                                *text = expanded;
                            }
                        }
                    }
                }
                Err(e) => tracing::warn!(error = %e, "sticker markers not expanded"),
            }
        }
        self.inner.stream(request).await
    }
}

// ----- search_stickers -----------------------------------------------------------------------

/// Which packs a session's `search_stickers` covers: those frozen with its palette, plus
/// whatever its choice names now (a preset's packs, or every pack switched on for the AI), so a
/// pack made or switched on mid-session is found at once without touching the frozen prompt.
#[derive(Debug, Clone, Default)]
pub struct StickerScope {
    pub packs: Vec<String>,
    pub choice: Option<Vec<String>>,
}

impl StickerScope {
    pub async fn resolve(&self, service: &StickerService) -> Result<Vec<String>, ApiError> {
        let mut packs = service.ai_packs(self.choice.as_deref()).await?;
        for p in &self.packs {
            if !packs.contains(p) {
                packs.push(p.clone());
            }
        }
        Ok(packs)
    }
}

/// Reads a session's configured sticker scope from persisted session metadata.
pub(crate) async fn sticker_scope_from_store(
    store: &dyn SessionStore,
    session_id: &str,
) -> StickerScope {
    let Ok(stored) = store.load_state(session_id).await else {
        return StickerScope::default();
    };
    let Ok(cfg) = serde_json::from_value::<SessionConfig>(stored.meta.config) else {
        return StickerScope::default();
    };
    StickerScope {
        packs: cfg.sticker_packs,
        choice: cfg.sticker_choice,
    }
}

/// Builds the sticker prompt section for a session when stickers are active.
pub(crate) async fn sticker_prompt_for(
    store: &dyn SessionStore,
    stickers: &StickerService,
    session_id: &str,
    searchable: bool,
) -> Option<String> {
    let scope = sticker_scope_from_store(store, session_id).await;
    let packs = scope.resolve(stickers).await.ok()?;
    if packs.is_empty() {
        return None;
    }
    let (palette, total) = stickers.palette(&packs, session_id).await.ok()?;
    prompt_section(&palette, total, searchable)
}

/// L2: finds stickers of the session's packs beyond its frozen palette.
pub struct SearchStickers {
    /// Absent while only freezing a catalog.
    pub service: Option<Arc<StickerService>>,
    pub scope: StickerScope,
}

impl Tool for SearchStickers {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            SEARCH_STICKERS,
            "Find a sticker to send when none of the quick stickers fits: full-text search over \
             emoji, label, mood tags, words in the image, usage hints and pack names. Omit `query` \
             to browse available stickers. Returns marker lines; send one by writing its marker \
             alone on its own line.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "optional emotion, intent, emoji or phrase (e.g. \"facepalm\", \"🙏\", \"お疲れ\"); omit to browse" },
                    "limit": { "type": "integer", "description": "number of results (default 6, max 8)" }
                }
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for SearchStickers {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(DEFAULT_SEARCH_RESULTS, |l| l as usize)
            .clamp(1, MAX_SEARCH_RESULTS);
        let service = self
            .service
            .as_ref()
            .ok_or_else(|| ToolError::Failed("stickers are not available".into()))?;
        let packs = self
            .scope
            .resolve(service)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        let mut found = service
            .search(&query, Some(&packs), limit)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        // Every word must match; with nothing found, any single word may.
        if found.is_empty() && query.split_whitespace().count() > 1 {
            for word in query.split_whitespace() {
                for s in service
                    .search(word, Some(&packs), limit)
                    .await
                    .map_err(|e| ToolError::Failed(e.to_string()))?
                {
                    if found.len() < limit
                        && !found.iter().any(|f| f.pack_id == s.pack_id && f.id == s.id)
                    {
                        found.push(s);
                    }
                }
            }
        }
        if found.is_empty() {
            return Ok(ToolOutput::ok(format!(
                "No sticker matches `{query}`. Try another emotion or emoji, or send no sticker."
            )));
        }
        Ok(ToolOutput::ok(
            found.iter().map(line).collect::<Vec<_>>().join("\n"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sticker(id: &str, mood: &str, starred: bool) -> Sticker {
        Sticker {
            pack_id: "p".into(),
            id: id.into(),
            file: format!("{id}.png"),
            format: "png".into(),
            label: String::new(),
            emoji: "😀".into(),
            text: String::new(),
            mood: vec![mood.into()],
            when: String::new(),
            tagged: true,
            starred,
            position: 0,
            use_count: 0,
            last_used_at: None,
            updated_at: 0,
        }
    }

    #[test]
    fn palette_balances_moods_and_is_stable_per_session() {
        let mut all = Vec::new();
        for i in 0..40 {
            all.push(sticker(&format!("happy{i}"), "happy", false));
        }
        all.push(sticker("sad0", "sad", false));
        all.push(sticker("angry0", "angry", false));
        all.push(sticker("fav", "happy", true));
        let a = sample(all.clone(), 30, "session-a");
        assert_eq!(a.len(), 30);
        // Rare moods and favorites always make it in.
        for id in ["sad0", "angry0", "fav"] {
            assert!(a.iter().any(|s| s.id == id), "{id} missing");
        }
        // Same session, same palette; another session, another order.
        let ids = |v: &[Sticker]| v.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&a), ids(&sample(all.clone(), 30, "session-a")));
        assert_ne!(ids(&a), ids(&sample(all, 30, "session-b")));
    }

    #[test]
    fn expands_and_describes() {
        let mut s = sticker("side_eye", "ツッコミ", false);
        s.label = "呆れ".into();
        s.emoji = "😒".into();
        s.text = "それだけ？".into();
        let catalog = Catalog {
            by_key: [(("p".to_string(), "side_eye".to_string()), 0)].into(),
            stickers: vec![s.clone()],
            packs: vec![],
        };
        assert_eq!(
            StickerService::expand(&catalog, "ok\n[sticker:p/side_eye]").as_deref(),
            Some("ok\n[sticker:p/side_eye (😒 呆れ「それだけ？」)]")
        );
        // Unknown stickers stay as they are.
        assert_eq!(StickerService::expand(&catalog, "[sticker:p/gone]"), None);
        assert_eq!(
            line(&s),
            "[sticker:p/side_eye] 😒 呆れ/ツッコミ「それだけ？」"
        );
        assert_eq!(
            StickerService::title_text(&catalog, "[sticker:p/side_eye]"),
            "[呆れ]"
        );
        assert_eq!(
            StickerService::title_text(&catalog, "deploy?\n[sticker:p/side_eye]"),
            "deploy?"
        );
    }
}
