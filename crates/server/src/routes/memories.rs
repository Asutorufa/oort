//! The Memory Notebook API (#257): everything every assistant remembers, unfiltered, for the
//! person to browse, edit, switch off and share with chosen bots.
//!
//! - `GET    /api/memories?q=&tag=&scope=&category=&enabled=&bot=&limit=`
//! - `POST   /api/memories`, `GET|PUT|DELETE /api/memories/{id}`
//!
//! Anything written here is marked `updated_by: user`, which locks it against silent agent
//! overwrites (see `memory_save`).

use axum::extract::{Json, Path, State};
use axum::http::StatusCode;
use oort_agent::{
    MemoryAuthor, MemoryCategory, MemoryHit, MemoryQuery, MemoryRecord, MemoryVisibility,
};

use super::{ApiResult, AppState};
use crate::api::ApiError;
use crate::bots::MemoryPolicy;

#[derive(serde::Deserialize, Default)]
pub(super) struct MemoryParams {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    tag: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    category: Option<MemoryCategory>,
    #[serde(default)]
    enabled: Option<bool>,
    /// Only what this bot (preset id) can read.
    #[serde(default)]
    bot: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
}

pub(super) async fn search_memories(
    State(m): State<AppState>,
    axum::extract::Query(p): axum::extract::Query<MemoryParams>,
) -> ApiResult<Vec<MemoryHit>> {
    let reader = match p.bot.as_deref().filter(|b| !b.is_empty()) {
        Some(id) => {
            let preset = m.registry().config.get_preset(id).await?;
            Some(MemoryPolicy::reader(
                MemoryPolicy::of(Some(&preset)).as_ref(),
            ))
        }
        None => None,
    };
    let q = MemoryQuery {
        text: p.q.unwrap_or_default(),
        tags: p.tag.into_iter().filter(|t| !t.is_empty()).collect(),
        scope: p.scope.filter(|s| !s.is_empty()),
        category: p.category,
        enabled: p.enabled,
        reader,
        limit: Some(p.limit.unwrap_or(500)),
    };
    Ok(Json(m.registry().memories.search_memories(&q).await?))
}

#[derive(serde::Deserialize, Default)]
pub(super) struct MemoryInput {
    title: Option<String>,
    content: Option<String>,
    tags: Option<Vec<String>>,
    scope: Option<String>,
    category: Option<MemoryCategory>,
    scope_type: Option<MemoryVisibility>,
    allowed_bot_ids: Option<Vec<String>>,
    enabled: Option<bool>,
}

impl MemoryInput {
    /// `cur` with this input applied. Editing what it says (not just who sees it or whether it
    /// is on) makes it the person's: `updated_by: user`.
    fn apply(self, cur: MemoryRecord, bots: &[String]) -> Result<MemoryRecord, ApiError> {
        let mut rec = MemoryRecord {
            title: self
                .title
                .map(|t| t.trim().to_string())
                .unwrap_or_else(|| cur.title.clone()),
            content: self.content.unwrap_or_else(|| cur.content.clone()),
            tags: self.tags.unwrap_or_else(|| cur.tags.clone()),
            scope: self
                .scope
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| cur.scope.clone()),
            category: self.category.unwrap_or(cur.category),
            scope_type: self.scope_type.unwrap_or(cur.scope_type),
            allowed_bot_ids: self
                .allowed_bot_ids
                .unwrap_or_else(|| cur.allowed_bot_ids.clone()),
            enabled: self.enabled.unwrap_or(cur.enabled),
            updated_at: crate::now_ms(),
            ..cur.clone()
        };
        if rec.title.is_empty() || rec.content.trim().is_empty() {
            return Err(ApiError::BadRequest(
                "`title` and `content` are required".into(),
            ));
        }
        let mut ids: Vec<String> = Vec::new();
        for id in rec.allowed_bot_ids.iter().map(|i| i.trim()) {
            if !id.is_empty() && !ids.iter().any(|x| x == id) {
                ids.push(id.to_string());
            }
        }
        if let Some(unknown) = ids.iter().find(|id| !bots.contains(id)) {
            return Err(ApiError::BadRequest(format!("`{unknown}` is not a bot")));
        }
        rec.allowed_bot_ids = match (rec.scope_type, ids.len()) {
            (MemoryVisibility::Global, _) => vec![],
            (MemoryVisibility::BotOnly, 1) | (MemoryVisibility::SelectedBots, 1..) => ids,
            (MemoryVisibility::BotOnly, _) => {
                return Err(ApiError::BadRequest(
                    "a `bot_only` memory names exactly one bot".into(),
                ));
            }
            (MemoryVisibility::SelectedBots, _) => {
                return Err(ApiError::BadRequest(
                    "a `selected_bots` memory names at least one bot".into(),
                ));
            }
        };
        let edited = rec.title != cur.title
            || rec.content != cur.content
            || rec.tags != cur.tags
            || rec.category != cur.category
            || rec.scope != cur.scope;
        if edited || cur.title.is_empty() {
            rec.updated_by = MemoryAuthor::User;
        }
        Ok(rec)
    }
}

/// The ids of every bot preset (what `allowed_bot_ids` may name).
async fn bot_ids(m: &AppState) -> Result<Vec<String>, ApiError> {
    Ok(m.registry()
        .config
        .list_presets()
        .await?
        .into_iter()
        .filter(|p| p.bot.is_bot)
        .map(|p| p.id)
        .collect())
}

pub(super) async fn get_memory(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<MemoryRecord> {
    Ok(Json(m.registry().memories.get_memory(&id).await?))
}

pub(super) async fn create_memory(
    State(m): State<AppState>,
    Json(input): Json<MemoryInput>,
) -> ApiResult<MemoryRecord> {
    let blank = MemoryRecord::new(crate::new_id(), "", "", crate::now_ms());
    let rec = input.apply(blank, &bot_ids(&m).await?)?;
    m.registry().memories.create_memory(&rec).await?;
    Ok(Json(rec))
}

pub(super) async fn update_memory(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<MemoryInput>,
) -> ApiResult<MemoryRecord> {
    let store = &m.registry().memories;
    let rec = input.apply(store.get_memory(&id).await?, &bot_ids(&m).await?)?;
    store.update_memory(&rec).await?;
    Ok(Json(rec))
}

pub(super) async fn delete_memory(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    m.registry().memories.delete_memory(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(v: serde_json::Value) -> MemoryInput {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn edits_mark_the_memory_as_the_users_and_check_bots() {
        let bots = vec!["mia".to_string(), "leo".to_string()];
        let cur = MemoryRecord::new("m", "Seat", "Window", 1);
        // Switching it off is not an edit of what it says.
        let off = input(serde_json::json!({ "enabled": false }))
            .apply(cur.clone(), &bots)
            .unwrap();
        assert!(!off.enabled);
        assert_eq!(off.updated_by, MemoryAuthor::Agent);
        let edited = input(serde_json::json!({ "content": "Aisle" }))
            .apply(cur.clone(), &bots)
            .unwrap();
        assert_eq!(edited.updated_by, MemoryAuthor::User);

        let shared = input(serde_json::json!({
            "scope_type": "selected_bots", "allowed_bot_ids": ["mia", " leo", "mia"]
        }))
        .apply(cur.clone(), &bots)
        .unwrap();
        assert_eq!(shared.allowed_bot_ids, ["mia", "leo"]);
        assert!(
            input(
                serde_json::json!({ "scope_type": "bot_only", "allowed_bot_ids": ["mia", "leo"] })
            )
            .apply(cur.clone(), &bots)
            .is_err()
        );
        assert!(
            input(serde_json::json!({ "scope_type": "bot_only", "allowed_bot_ids": ["zed"] }))
                .apply(cur.clone(), &bots)
                .is_err()
        );
        let global =
            input(serde_json::json!({ "scope_type": "global", "allowed_bot_ids": ["mia"] }))
                .apply(cur, &bots)
                .unwrap();
        assert!(global.allowed_bot_ids.is_empty());
    }
}
