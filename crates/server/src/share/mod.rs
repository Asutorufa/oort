//! Sharing (#305): what `oort-share` renders and checks, fed with what only the host can read.
//!
//! - `POST /api/share/preview` — a source as the cleaned snapshot everything else is made from
//! - `POST /api/share/html` — the snapshot as one self-contained HTML file
//! - `GET  /api/share/bundle/{kind}/{id}` — a bot, preset or prompt template as a share file
//! - `POST /api/share/decode` — a share file or a PNG card, checked
//! - `POST /api/share/card` — a picture and a share file → a PNG card
//! - `POST /api/share/import?dry_run=true` — what importing would do, or doing it
//! - `POST /api/share/picture` — a picture of a card at a web address, for the browser to draw
//! - `/api/shares`, `/s/{token}` — read-only links (see [`links`])
//!
//! A source is named, never sent: conversations and canvases are read here and cleaned again on
//! every request, so nothing a client holds can end up in a shared page by mistake.
//!
//! Mermaid diagrams a caller sent no picture of are drawn by a local browser (see [`render`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Json, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use oort_agent::McpAuth;
use oort_agent::secret::{is_sensitive_name, resolve};
use oort_llm::Message;
use oort_share::canvas::{self, CANVAS_KINDS, CanvasSource, LiveFile};
use oort_share::conversation::{self, About, Assets, Options};
use oort_share::richtext::diagram_key;
use oort_share::{Look, Sanitizer, ShareBundle, ShareError, Snapshot};
use serde::Deserialize;

use crate::api::ApiError;
use crate::export_md::content_disposition;
use crate::manager::SessionManager;
use crate::manager::private::reject_private;

mod bundles;
mod import;
pub(crate) mod links;
pub(crate) mod pictures;
pub(crate) mod render;

/// Pictures drawn by the client travel with the request.
const MAX_REQUEST_BYTES: usize = 32 * 1024 * 1024;
/// Larger pictures are only named in a shared page.
const MAX_IMAGE_BYTES: u64 = 4 * 1024 * 1024;
/// All pictures of one page together.
const MAX_IMAGES_BYTES: u64 = 16 * 1024 * 1024;

type AppState = Arc<SessionManager>;

pub(crate) fn routes() -> Router<AppState> {
    let large = || DefaultBodyLimit::max(MAX_REQUEST_BYTES);
    Router::new()
        .route("/share/preview", post(preview).layer(large()))
        .route("/share/html", post(html).layer(large()))
        .route("/share/bundle/{kind}/{id}", get(bundles::export))
        .route("/share/decode", post(bundles::decode).layer(large()))
        .route("/share/card", post(bundles::card).layer(large()))
        .route("/share/import", post(import::import))
        .route("/share/picture", post(pictures::picture))
        .route(
            "/shares",
            get(links::list).post(links::create).layer(large()),
        )
        .route(
            "/shares/{id}",
            axum::routing::patch(links::update).delete(links::delete),
        )
        .route("/shares/{id}/revoke", post(links::revoke))
}

impl From<ShareError> for ApiError {
    fn from(e: ShareError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

/// What to share.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Source {
    Conversation {
        session_id: String,
        #[serde(default)]
        options: Options,
        /// Drawn Mermaid diagrams: source (as the preview has it) → data URL. An empty one says
        /// that the source cannot be drawn.
        #[serde(default)]
        diagrams: BTreeMap<String, String>,
        /// Drawn widgets: tool call id → data URL.
        #[serde(default)]
        widgets: HashMap<String, String>,
        /// The cells of table widgets by call id.
        #[serde(default)]
        tables: HashMap<String, conversation::Table>,
    },
    Canvas {
        session_id: String,
        canvas_id: String,
        /// The newest one when absent.
        #[serde(default)]
        version: Option<usize>,
        #[serde(default)]
        look: Look,
        /// A drawn Mermaid diagram (data URL); empty when it cannot be drawn.
        #[serde(default)]
        image: Option<String>,
        /// Drawn Mermaid diagrams in a `markdown` canvas: source → data URL.
        #[serde(default)]
        diagrams: BTreeMap<String, String>,
    },
    /// Content that is no canvas of its own yet: a widget, or a code block opened in the pane.
    Inline {
        /// The chat it stands in.
        #[serde(default)]
        session_id: Option<String>,
        #[serde(default)]
        title: String,
        kind: String,
        content: String,
        #[serde(default)]
        look: Look,
        #[serde(default)]
        image: Option<String>,
        /// Drawn Mermaid diagrams in a `markdown` canvas: source → data URL.
        #[serde(default)]
        diagrams: BTreeMap<String, String>,
    },
    Bundle {
        bundle: ShareBundle,
        #[serde(default)]
        look: Look,
    },
}

impl Source {
    fn session_id(&self) -> Option<&str> {
        match self {
            Self::Conversation { session_id, .. } | Self::Canvas { session_id, .. } => {
                Some(session_id)
            }
            Self::Inline { session_id, .. } => session_id.as_deref(),
            Self::Bundle { .. } => None,
        }
    }

    /// The Mermaid sources the caller has an answer for, be it that they cannot be drawn. `None`:
    /// for the one diagram this is.
    fn settled_diagrams(&self) -> Option<HashSet<String>> {
        let given = match self {
            Self::Canvas { image: Some(_), .. } | Self::Inline { image: Some(_), .. } => {
                return None;
            }
            Self::Conversation { diagrams, .. }
            | Self::Canvas { diagrams, .. }
            | Self::Inline { diagrams, .. } => diagrams,
            Self::Bundle { .. } => return None,
        };
        Some(given.keys().map(|s| diagram_key(s)).collect())
    }

    /// With everything a page needs inside of it: what [`Self::snapshot`] embeds, and the
    /// diagrams the caller left out if there is a browser to draw them.
    pub(crate) async fn page(self, m: &SessionManager) -> Result<Snapshot, ApiError> {
        let settled = self.settled_diagrams();
        let mut snapshot = self.snapshot(m, true).await?;
        if let Some(settled) = settled {
            let mut missing = snapshot.missing_diagrams();
            missing.retain(|s| !settled.contains(s));
            if !missing.is_empty() {
                let drawn = m.registry().diagrams.draw(missing, snapshot.look()).await;
                snapshot.add_missing_diagrams(drawn);
            }
        }
        Ok(snapshot)
    }

    pub(crate) async fn snapshot(
        self,
        m: &SessionManager,
        embed_markdown_images: bool,
    ) -> Result<Snapshot, ApiError> {
        match self {
            Self::Conversation {
                session_id,
                options,
                diagrams,
                widgets,
                tables,
            } => {
                let mut c = conversation(m, &session_id, &options).await?;
                if c.turns.is_empty() {
                    return Err(ApiError::BadRequest(
                        "nothing to share: no message is selected".into(),
                    ));
                }
                c.add_pictures(diagrams, &widgets, tables);
                if embed_markdown_images {
                    let texts: Vec<&str> = c
                        .turns
                        .iter()
                        .filter(|t| t.role == conversation::Speaker::Assistant)
                        .flat_map(|t| &t.blocks)
                        .filter_map(|b| match b {
                            conversation::Block::Text { text, .. } => Some(text.as_str()),
                            conversation::Block::Canvas { canvas, .. }
                                if canvas.kind == "markdown" =>
                            {
                                Some(canvas.content.as_str())
                            }
                            _ => None,
                        })
                        .collect();
                    if !texts.is_empty() {
                        c.add_images(
                            pictures::markdown_images(m, &texts, MAX_IMAGES_BYTES as usize).await,
                        );
                    }
                }
                Ok(Snapshot::Conversation(c))
            }
            Self::Canvas {
                session_id,
                canvas_id,
                version,
                look,
                image,
                diagrams,
            } => {
                let stored = m.store().load_state(&session_id).await?;
                let mut versions = canvas::derive_versions(stored.state.messages());
                versions.retain(|v| v.canvas_id == canvas_id);
                let version = match version {
                    None => versions.pop(),
                    Some(n) => versions.into_iter().find(|v| v.version == n),
                }
                .ok_or_else(|| ApiError::NotFound(format!("canvas `{canvas_id}`")))?;
                let live = match &version.source {
                    CanvasSource::LiveFile(f) => Some(live_file(m, &session_id, f).await?),
                    CanvasSource::Inline(_) => None,
                };
                let clean = sanitizer(m, Some(&session_id), true).await?;
                let mut c = version.freeze(live.as_deref(), look, &clean);
                c.image = image.filter(|i| oort_share::is_image_data_url(i));
                c.add_diagrams(diagrams);
                if embed_markdown_images && c.kind == "markdown" {
                    c.add_images(
                        pictures::markdown_images(m, &[&c.content], MAX_IMAGES_BYTES as usize)
                            .await,
                    );
                }
                c.exported_at = Some(crate::now_ms());
                Ok(Snapshot::Canvas(c))
            }
            Self::Inline {
                session_id,
                title,
                kind,
                content,
                look,
                image,
                diagrams,
            } => {
                if !CANVAS_KINDS.contains(&kind.as_str()) {
                    return Err(ApiError::BadRequest(format!("unknown kind `{kind}`")));
                }
                let clean = sanitizer(m, session_id.as_deref(), true).await?;
                let mut c = canvas::freeze("inline", &title, &kind, 1, &content, look, &clean);
                c.image = image.filter(|i| oort_share::is_image_data_url(i));
                c.add_diagrams(diagrams);
                if embed_markdown_images && c.kind == "markdown" {
                    c.add_images(
                        pictures::markdown_images(m, &[&c.content], MAX_IMAGES_BYTES as usize)
                            .await,
                    );
                }
                c.exported_at = Some(crate::now_ms());
                Ok(Snapshot::Canvas(c))
            }
            Self::Bundle { bundle, look } => {
                // A person may have edited it since it was exported.
                let clean = sanitizer(m, None, true).await?;
                Ok(Snapshot::Bundle {
                    bundle: bundle.cleaned(&clean),
                    look,
                })
            }
        }
    }
}

/// The messages as a chat shows them: what the bot sent by itself reads as its own words.
pub(crate) async fn shown_messages(
    m: &SessionManager,
    id: &str,
    messages: &[Message],
) -> Result<Vec<Message>, ApiError> {
    let mut messages = messages.to_vec();
    for (seq, tag) in m.registry().proactive.message_tags(id).await? {
        if let Some(m) = messages.get_mut(seq) {
            *m = Message::assistant(tag.text);
        }
    }
    Ok(messages)
}

async fn conversation(
    m: &SessionManager,
    id: &str,
    options: &Options,
) -> Result<oort_share::ConversationSnapshot, ApiError> {
    let stored = m.store().load_state(id).await?;
    let messages = shown_messages(m, id, stored.state.messages()).await?;
    let needs = conversation::needs(&messages, options);
    let mut assets = Assets::default();
    let mut left = MAX_IMAGES_BYTES;
    let files = &m.registry().attachments;
    for id in needs.images {
        // A file that is gone leaves its name behind, like in the chat.
        let Some(a) = files.get_attachment(&id).await? else {
            continue;
        };
        if a.size_bytes > MAX_IMAGE_BYTES || a.size_bytes > left {
            continue;
        }
        if let Ok(bytes) = files.read_attachment(&a).await
            && let Some(url) = oort_share::image_data_url(&a.mime_type, &bytes)
        {
            left -= a.size_bytes;
            assets.images.insert(id, url);
        }
    }
    for file in needs.live_files {
        if let Ok(content) = live_file(m, id, &file).await {
            assets.live_files.insert(file, content);
        }
    }
    let clean = sanitizer(m, Some(id), options.redact_paths).await?;
    let bot = bundles::session_bot(m, &stored.meta).await;
    let about = About {
        title: &stored.meta.title,
        model: &stored.meta.model,
        created_at: stored.meta.created_at,
        now: crate::now_ms(),
        bot: bot.as_ref(),
    };
    Ok(conversation::snapshot(
        &about, &messages, options, &clean, &assets,
    ))
}

async fn live_file(m: &SessionManager, id: &str, file: &LiveFile) -> Result<String, ApiError> {
    let ws = m.session_workspace_set(id).await?;
    let read = crate::canvas_file::read(ws.as_deref(), file.root.as_deref(), &file.path, None)
        .await
        .map_err(ApiError::BadRequest)?;
    Ok(read.content.unwrap_or_default())
}

/// A sanitizer that knows this installation's credentials and folders, and those of the session.
pub(crate) async fn sanitizer(
    m: &SessionManager,
    session: Option<&str>,
    redact_paths: bool,
) -> Result<Sanitizer, ApiError> {
    let reg = m.registry();
    let mut secrets: Vec<String> = Vec::new();
    let mut named = |values: &BTreeMap<String, String>| {
        for (name, value) in values {
            if is_sensitive_name(name) {
                // `Bearer x` stands in a text without its scheme as well.
                secrets.extend(value.split_whitespace().last().map(str::to_string));
                secrets.push(value.clone());
            }
        }
    };
    let providers = reg.config.list_providers().await?;
    let servers = reg.config.list_mcp_servers().await?;
    for p in &providers {
        named(&p.extra_headers);
    }
    for s in &servers {
        named(&s.headers);
        named(&s.env);
    }
    secrets.extend(providers.into_iter().filter_map(|p| p.api_key));
    secrets.extend(servers.into_iter().filter_map(|s| match s.auth {
        McpAuth::Bearer { token } => Some(token),
        _ => None,
    }));
    secrets.extend(reg.web_search.get_web_search_settings().await?.api_key);

    let mut clean = Sanitizer::new().keep_paths(!redact_paths);
    for s in &secrets {
        // The reference itself is no secret, what it stands for is.
        if let Ok(value) = resolve(s) {
            clean = clean.secret(&value);
        }
    }
    if let Some(id) = session {
        let stored = m.store().load_state(id).await?;
        let lineage = &stored.meta.lineage;
        for root in reg.named_roots_for_lineage(lineage).await {
            clean = clean.folder(&root.path.to_string_lossy(), "<workspace>");
        }
        if let Some(root) = &lineage.workspace_root {
            clean = clean.folder(root, "<workspace>");
        }
    }
    for w in reg.workspaces.recent_workspaces(200).await? {
        clean = clean.folder(&w.path, oort_share::sanitize::REDACTED_PATH);
    }
    Ok(clean)
}

async fn preview(
    State(m): State<AppState>,
    Json(source): Json<Source>,
) -> Result<Json<Snapshot>, ApiError> {
    Ok(Json(source.snapshot(&m, false).await?))
}

async fn html(State(m): State<AppState>, Json(source): Json<Source>) -> Result<Response, ApiError> {
    let snapshot = source.page(&m).await?;
    let name = format!("{}.html", oort_share::file_stem(snapshot.title()));
    Ok((
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, content_disposition(&name)),
            // Only ever saved; opened in place it must not run as a page of the app.
            (
                header::CONTENT_SECURITY_POLICY,
                links::SANDBOX_CSP.to_string(),
            ),
        ],
        snapshot.to_html(),
    )
        .into_response())
}
