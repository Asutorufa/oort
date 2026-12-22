//! `memory_save` / `memory_search`: cross-session memory, searched on demand (never injected
//! into prompts automatically, which would break the prefix cache). Everything saved shows up in
//! the user's Memory Notebook (#257) with the conversation it came from.

use std::sync::Arc;

use async_trait::async_trait;
use oort_agent::{
    LocalTool, LocalToolExecutor, MemoryAuthor, MemoryCategory, MemoryQuery, MemoryRecord,
    MemoryStore, ToolContext, ToolError, ToolOutput,
};
use serde_json::{Value, json};

use super::{BuiltinContext, missing, now_ms, opt_str, str_arg, str_list, tool_def};

pub const MEMORY_SAVE: &str = "memory_save";
pub const MEMORY_SEARCH: &str = "memory_search";

/// Static system-prompt policy frozen into sessions that expose the memory tools.
pub const POLICY: &str = "## Memory
Memories are not preloaded into this prompt—use `memory_search` and `memory_save` proactively across sessions:
- **Recall proactively**: Before asking the user about preferences, style, routines, people, places, environment, or project conventions—or when they refer to prior context, past choices, or \"the usual\"—call `memory_search` (omit `query` to browse saved memories when unsure of exact keywords).
- **Save proactively**: Without waiting to be asked, call `memory_save` whenever the user shares durable information useful in future conversations: personal preferences or response style, language, background, routines, key people or places, tools/stack, recurring project conventions, or corrections to how you should behave.
- **Update instead of duplicating**: Before creating a new memory on a topic that may already be saved, check with `memory_search` and pass `id` to update the existing entry.
- **What not to save**: Skip one-off task details, temporary debugging state, casual chatter, and secrets (passwords, API keys, tokens). Save quietly without interrupting the flow or over-announcing it.";

/// [`POLICY`] of a private chat (#278), which only has `memory_search`.
pub const READ_ONLY_POLICY: &str = "## Memory
This is a private chat: memories from other conversations can be read but nothing said here is saved.
- **Recall proactively**: Before asking the user about preferences, style, routines, people, places, environment, or project conventions—or when they refer to prior context, past choices, or \"the usual\"—call `memory_search` (omit `query` to browse saved memories when unsure of exact keywords).
- **Saving is not possible**: If the user asks you to remember something, tell them that this is a private chat and that they can add it in the Memory Notebook themselves.";

pub struct MemorySave {
    store: Option<Arc<dyn MemoryStore>>,
    session_id: Option<String>,
}

const CATEGORIES: [&str; 6] = [
    "preferences",
    "routines",
    "people",
    "places",
    "work",
    "general",
];

tool_def!(MemorySave, MEMORY_SAVE, false,
"Proactively save or update a durable memory for future conversations—do not wait for the user to ask when they share stable preferences, routines, people, places, work/project facts, or behavioral corrections. Check `memory_search` first to update an existing entry with `id` instead of duplicating. The user sees every memory in their Memory Notebook and can edit or switch it off; a memory the user edited themselves is locked unless they explicitly asked you in this conversation to change it (then pass `user_requested: true`).",
{
    "type": "object",
    "properties": {
        "id": { "type": "string", "description": "Existing memory ID to update (omit to create a new memory)" },
        "title": { "type": "string", "description": "Short summary title for the memory" },
        "content": { "type": "string", "description": "Detailed fact, preference, or convention to remember" },
        "category": { "type": "string", "enum": CATEGORIES, "description": "What it is about (default `general`)" },
        "tags": { "type": "array", "items": { "type": "string" }, "description": "Optional lowercase keywords for filtering" },
        "scope": { "type": "string", "description": "`global` (default) or a project identifier" },
        "user_requested": { "type": "boolean", "description": "Only when updating a memory the user edited: true if the user explicitly asked to change it" }
    },
    "required": ["title", "content"]
});

fn category(args: &Value) -> Result<Option<MemoryCategory>, ToolError> {
    opt_str(args, "category")
        .map(|c| {
            MemoryCategory::parse(c.trim()).map_err(|_| {
                ToolError::InvalidArguments(format!(
                    "`category` must be one of {}",
                    CATEGORIES.join(", ")
                ))
            })
        })
        .transpose()
}

#[async_trait]
impl LocalTool for MemorySave {
    async fn run(&self, args: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let store = self.store.as_ref().ok_or_else(|| missing("memory"))?;
        let now = now_ms();
        let fail = |e: oort_agent::StoreError| ToolError::Failed(e.to_string());
        let category = category(&args)?;
        let mut rec = MemoryRecord {
            tags: str_list(&args, "tags"),
            scope: opt_str(&args, "scope").unwrap_or("global").to_string(),
            category: category.unwrap_or_default(),
            source_session_id: self.session_id.clone(),
            source_message_id: Some(ctx.call_id.clone()).filter(|c| !c.is_empty()),
            updated_by: MemoryAuthor::Agent,
            ..MemoryRecord::new(
                uuid::Uuid::now_v7().to_string(),
                str_arg(&args, "title")?.trim(),
                str_arg(&args, "content")?,
                now,
            )
        };
        let status = if let Some(id) = opt_str(&args, "id") {
            let cur = store.get_memory(id).await.map_err(fail)?;
            let asked = args.get("user_requested").and_then(Value::as_bool) == Some(true);
            if cur.updated_by == MemoryAuthor::User && !asked {
                return Err(ToolError::Failed(format!(
                    "memory {id} ({}) was written by the user and is locked: ask them before \
                     changing it, or suggest they edit it in the Memory Notebook",
                    cur.title
                )));
            }
            rec = MemoryRecord {
                id: cur.id,
                category: category.unwrap_or(cur.category),
                scope_type: cur.scope_type,
                allowed_bot_ids: cur.allowed_bot_ids,
                enabled: cur.enabled,
                created_at: cur.created_at,
                ..rec
            };
            store.update_memory(&rec).await.map_err(fail)?;
            "updated"
        } else {
            store.create_memory(&rec).await.map_err(fail)?;
            "saved"
        };
        let out = json!({
            "status": status,
            "id": rec.id,
            "title": rec.title,
            "category": rec.category,
        });
        Ok(ToolOutput::ok(out.to_string()))
    }
}

pub struct MemorySearch {
    store: Option<Arc<dyn MemoryStore>>,
}

tool_def!(MemorySearch, MEMORY_SEARCH, true,
"Proactively search saved memories before asking the user about preferences, routines, background, or project conventions, or when they reference prior context (full text, any language; filter by tags, scope, or category). Omit `query` to list saved memories.",
{
    "type": "object",
    "properties": {
        "query": { "type": "string", "description": "Optional search keywords (matches title and content); omit to list memories" },
        "tags": { "type": "array", "items": { "type": "string" }, "description": "Optional tags filter (must match all specified tags)" },
        "scope": { "type": "string", "description": "Optional scope filter (e.g. `global` or a project identifier)" },
        "category": { "type": "string", "enum": CATEGORIES, "description": "Optional category filter" },
        "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Maximum number of results to return (default 10, max 50)" }
    }
});

#[async_trait]
impl LocalTool for MemorySearch {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let store = self.store.as_ref().ok_or_else(|| missing("memory"))?;
        let q = MemoryQuery {
            text: args
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            tags: str_list(&args, "tags"),
            scope: opt_str(&args, "scope").map(str::to_string),
            category: category(&args)?,
            limit: args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|l| l.min(50) as u32),
            ..Default::default()
        };
        let hits = store
            .search_memories(&q)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        if hits.is_empty() {
            return Ok(ToolOutput::ok("No matching memories."));
        }
        let out: Vec<Value> = hits
            .iter()
            .map(|h| json!({ "id": h.memory.id, "title": h.memory.title, "content": h.memory.content, "category": h.memory.category, "tags": h.memory.tags, "scope": h.memory.scope, "locked": h.memory.updated_by == MemoryAuthor::User }))
            .collect();
        Ok(ToolOutput::ok(
            serde_json::to_string_pretty(&out).unwrap_or_default(),
        ))
    }
}

pub(super) fn add(ex: LocalToolExecutor, ctx: &BuiltinContext) -> LocalToolExecutor {
    let ex = if ctx.memory_read_only {
        ex
    } else {
        ex.with_tool(Arc::new(MemorySave {
            store: ctx.memories.clone(),
            session_id: ctx.session_id.clone(),
        }))
    };
    ex.with_tool(Arc::new(MemorySearch {
        store: ctx.memories.clone(),
    }))
}
