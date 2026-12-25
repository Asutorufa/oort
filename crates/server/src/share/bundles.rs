//! Bots, presets and prompt templates as share files and PNG cards.

use axum::body::Bytes;
use axum::extract::{Json, Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use oort_agent::PresetRecord;
use oort_share::conversation::Bot;
use oort_share::schema::{AgentPayload, Meta, ModelHint, Parsed, Payload, Persona, PromptPayload};
use oort_share::{ShareBundle, ShareKind, card};
use serde::{Deserialize, Serialize};

use super::{AppState, sanitizer};
use crate::api::{ApiError, SessionBot};
use crate::manager::SessionManager;

/// Avatars kept as attachments travel inside the file, up to this size.
const MAX_AVATAR_BYTES: u64 = 512 * 1024;

pub(super) async fn export(
    State(m): State<AppState>,
    Path((kind, id)): Path<(String, String)>,
) -> Result<Json<ShareBundle>, ApiError> {
    let kind = ShareKind::parse(&kind)?;
    let (meta, payload) = match kind {
        ShareKind::Bot | ShareKind::Preset => {
            let p = m.registry().config.get_preset(&id).await?;
            if kind == ShareKind::Bot && !p.bot.is_bot {
                return Err(ApiError::NotFound(format!("bot {id}")));
            }
            let meta = Meta {
                name: p.name.clone(),
                description: p.description.clone(),
                ..Meta::default()
            };
            let agent = agent(&m, &p, kind == ShareKind::Bot).await?;
            (meta, Payload::Agent(Box::new(agent)))
        }
        ShareKind::PromptTemplate => {
            let s = m.registry().skills.get(&id).await?;
            let meta = Meta {
                name: s.name,
                description: s.description,
                tags: s.tags,
                ..Meta::default()
            };
            let prompt = PromptPayload {
                prompt: s.body,
                argument_hint: s.invocation.argument_hint,
                suggested_tools: s.allowed_tools,
            };
            (meta, Payload::Prompt(prompt))
        }
    };
    let clean = sanitizer(&m, None, true).await?;
    Ok(Json(ShareBundle::new(
        kind,
        meta,
        payload,
        crate::now_ms(),
        &clean,
    )))
}

async fn agent(
    m: &SessionManager,
    p: &PresetRecord,
    persona: bool,
) -> Result<AgentPayload, ApiError> {
    let reg = m.registry();
    let provider = reg.config.get_provider(&p.provider_id).await.ok();
    let servers = reg.config.list_mcp_servers().await?;
    let names = |ids: &[String]| -> Vec<String> {
        servers
            .iter()
            .filter(|s| ids.contains(&s.id))
            .map(|s| s.name.clone())
            .collect()
    };
    let skills = reg.skills.list().await?;
    let model = match p.model.trim() {
        "" => provider.as_ref().map(|r| r.default_model.clone()),
        model => Some(model.to_string()),
    };
    Ok(AgentPayload {
        system_prompt: p.system_prompt.clone(),
        model: ModelHint {
            vendor: provider
                .map(|r| r.vendor_id().to_string())
                .filter(|v| v != oort_llm::Vendor::Custom.as_str()),
            model: model.unwrap_or_default(),
            reasoning_effort: p.reasoning_effort.as_str().into(),
        },
        builtin_groups: p.builtin_groups.clone(),
        mcp_servers: names(&p.mcp_server_ids),
        skills: skills
            .into_iter()
            .filter(|s| p.skill_ids.contains(&s.id))
            .map(|s| s.name)
            .collect(),
        approval_policy: p.approval_policy.as_str().into(),
        session_mode: p.session_mode.as_str().into(),
        visuals: p.visuals.as_str().into(),
        persona: match persona {
            false => None,
            true => Some(Persona {
                display_name: p.bot.display_name.clone().unwrap_or_default(),
                bio: p.bot.bio.clone(),
                avatar_kind: p.bot.avatar_kind.clone(),
                avatar_ref: avatar(m, p).await,
                memory_scope: p.bot.memory_scope.as_str().into(),
                allowed_tools: p.bot.allowed_tools.clone(),
                allowed_mcp_servers: p.bot.allowed_mcp_servers.as_deref().map(names),
            }),
        },
    })
}

/// The face of the bot a session is with, if it still exists.
pub(super) async fn session_bot(m: &SessionManager, meta: &oort_agent::SessionMeta) -> Option<Bot> {
    let id = SessionBot::id_of(meta)?;
    let p = m.registry().config.get_preset(id).await.ok()?;
    let bot = SessionBot::of(&p)?;
    let shown = bot.display_name.filter(|n| !n.trim().is_empty());
    Some(Bot {
        name: shown.unwrap_or(bot.name),
        avatar_kind: bot.avatar_kind,
        avatar_ref: avatar(m, &p).await,
    })
}

/// The avatar, with a picture kept on this server read into the file.
async fn avatar(m: &SessionManager, p: &PresetRecord) -> Option<String> {
    let r = p.bot.avatar_ref.as_deref()?;
    let Some(rest) = r.strip_prefix("/api/attachments/") else {
        return Some(r.to_string());
    };
    let id = rest.split(['/', '?']).next()?;
    let files = &m.registry().attachments;
    let a = files.get_attachment(id).await.ok()??;
    if a.size_bytes > MAX_AVATAR_BYTES {
        return None;
    }
    let bytes = files.read_attachment(&a).await.ok()?;
    oort_share::image_data_url(&a.mime_type, &bytes)
}

#[derive(Debug, Serialize)]
pub(super) struct Decoded {
    bundle: ShareBundle,
    /// Fields of the file this version does not know; they are left out.
    ignored: Vec<String>,
}

pub(super) async fn decode(body: Bytes) -> Result<Json<Decoded>, ApiError> {
    let Parsed { bundle, ignored } = if body.starts_with(b"\x89PNG") {
        ShareBundle::parse(card::decode(&body)?.as_bytes())?
    } else {
        ShareBundle::parse(&body)?
    };
    Ok(Json(Decoded { bundle, ignored }))
}

#[derive(Debug, Deserialize)]
pub(super) struct CardRequest {
    /// The drawn card, base64.
    png: String,
    bundle: ShareBundle,
}

pub(super) async fn card(
    State(m): State<AppState>,
    Json(req): Json<CardRequest>,
) -> Result<Response, ApiError> {
    let png = STANDARD
        .decode(req.png.trim())
        .map_err(|e| ApiError::BadRequest(format!("`png` is not base64: {e}")))?;
    let clean = sanitizer(&m, None, true).await?;
    let card = card::encode(&png, &req.bundle.cleaned(&clean).to_json())?;
    Ok(([(header::CONTENT_TYPE, "image/png")], card).into_response())
}
