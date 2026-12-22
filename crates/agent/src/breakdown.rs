//! What fills the context window: a local per-section estimate of one request, scaled to the
//! prompt tokens the provider billed for it.
//!
//! Everything is derived from the stored history, which is append-only and whose system prompt
//! and tool catalog are frozen, so the request of any call in the current epoch can be rebuilt
//! when it is looked at. Nothing extra is persisted and no provider is asked to count.

use std::collections::BTreeMap;

use oort_llm::{
    ContentPart, DocumentSource, ImageSource, Message, Role, ToolDefinition, is_text_media_type,
};
use serde::{Deserialize, Serialize};

/// How many of the largest tool results are listed.
const TOP_TOOL_RESULTS: usize = 5;
const LOAD_SKILL_TOOL: &str = "load_skill";
/// The only way memories enter the context.
const MEMORY_SEARCH_TOOL: &str = "memory_search";
const SKILL_INDEX: (&str, &str) = ("<available_skills>", "</available_skills>");
const SKILL_OPEN: &str = "<active_skill name=\"";
const SKILL_CLOSE: &str = "</active_skill>";
const PROJ_INST_OPEN: &str = "<project_instructions ";
const PROJ_INST_CLOSE: &str = "</project_instructions>";
const PROJ_INST_NOTICE_OPEN: &str = "<project_instructions_notice ";
const PROJ_INST_NOTICE_CLOSE: &str = "/>";
/// The meta tools that stand in for MCP servers too large to list in the request. Their
/// schemas count as MCP tools; the hidden catalog is never sent, so it counts nothing.
pub const SEARCH_MCP_TOOLS: &str = "search_mcp_tools";
pub const CALL_MCP_TOOL: &str = "call_mcp_tool";
/// Drill-down name of those two among the MCP servers.
pub const MCP_PROXY_ITEM: &str = "mcp_proxy";
/// Drill-down name of the skill index in the system prompt.
pub const SKILL_INDEX_ITEM: &str = "available_skills";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextCategory {
    /// User and assistant text, images and attachments (and the compaction summary).
    Messages,
    /// Tool call arguments and tool output.
    ToolResults,
    /// Project instructions (`AGENTS.md`, `CLAUDE.md`, project overrides, lazy nested rules, #207).
    ProjectInstructions,
    SystemPrompt,
    /// Skill index, loaded skill bodies and recalled memories.
    Skills,
    BuiltinTools,
    McpTools,
}

const CATEGORIES: [ContextCategory; 7] = [
    ContextCategory::Messages,
    ContextCategory::ToolResults,
    ContextCategory::ProjectInstructions,
    ContextCategory::SystemPrompt,
    ContextCategory::Skills,
    ContextCategory::BuiltinTools,
    ContextCategory::McpTools,
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextCategoryUsage {
    pub id: ContextCategory,
    pub tokens: u64,
    /// Messages, tool calls, tools or skills in the category (0 for the system prompt).
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedTokenUsage {
    pub name: String,
    pub tokens: u64,
    /// Tools of an MCP server, or times a skill's text appears.
    pub count: usize,
}

/// Summary metadata for project instructions in the Inspector (#207).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectInstructionsMeta {
    pub frozen_count: usize,
    pub lazy_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub truncated: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deduplicated: Vec<String>,
}

/// `used_tokens + auto_compact_buffer + free_tokens == context_window` while the window is not
/// exceeded, and the categories always sum to `used_tokens`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextBreakdown {
    pub context_window: u64,
    pub used_tokens: u64,
    /// No billed count exists for what is shown (no call yet, or just compacted).
    pub estimated: bool,
    /// Headroom above the compaction threshold.
    pub auto_compact_buffer: u64,
    pub free_tokens: u64,
    /// Against the previous billed call.
    pub delta_since_prev_turn: Option<i64>,
    /// Unix milliseconds.
    pub updated_at: i64,
    pub categories: Vec<ContextCategoryUsage>,
    pub mcp_servers: Vec<NamedTokenUsage>,
    pub skills: Vec<NamedTokenUsage>,
    pub top_tool_results: Vec<NamedTokenUsage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_instructions: Vec<NamedTokenUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_instructions_meta: Option<ProjectInstructionsMeta>,
}

/// The tools whose exposed names start with `tool_prefix` belong to MCP server `name`.
#[derive(Debug, Clone)]
pub struct McpPrefix {
    pub name: String,
    pub tool_prefix: String,
}

pub struct BreakdownInput<'a> {
    pub system_prompt: &'a str,
    pub tools: &'a [ToolDefinition],
    /// The messages of the request being described.
    pub messages: &'a [Message],
    pub mcp: &'a [McpPrefix],
    /// Byte size of text attachments by file id: history only references them.
    pub attachment_bytes: &'a BTreeMap<String, u64>,
    pub context_window: u64,
    pub compaction_threshold: u64,
    /// Prompt tokens the provider reported for this request.
    pub actual_tokens: Option<u64>,
    pub previous_tokens: Option<u64>,
    pub updated_at: i64,
}

/// Rough token count without a tokenizer: four ASCII bytes, one CJK character or two other
/// characters per token. Only the proportions matter once scaled to the billed count.
pub fn estimate_tokens(text: &str) -> u64 {
    let quarters: u64 = text
        .chars()
        .map(|c| match c {
            c if c.is_ascii() => 1,
            // Hangul Jamo, CJK punctuation through ideographs, Hangul syllables,
            // compatibility and full-width forms, supplementary ideographs.
            '\u{1100}'..='\u{11ff}'
            | '\u{2e80}'..='\u{9fff}'
            | '\u{ac00}'..='\u{d7af}'
            | '\u{f900}'..='\u{faff}'
            | '\u{ff00}'..='\u{ffef}'
            | '\u{20000}'..='\u{3ffff}' => 4,
            _ => 2,
        })
        .sum();
    quarters.div_ceil(4)
}

#[derive(Default)]
struct Tally {
    tokens: [u64; CATEGORIES.len()],
    counts: [usize; CATEGORIES.len()],
    skills: BTreeMap<String, (u64, usize)>,
    project_instructions: BTreeMap<String, (u64, usize)>,
    inst_meta: ProjectInstructionsMeta,
}

fn extract_xml_attr<'a>(attrs: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key}=\"");
    let start = attrs.find(&needle)? + needle.len();
    let end = attrs[start..].find('"')?;
    Some(&attrs[start..start + end])
}

fn instruction_label(attrs: &str, lazy: bool) -> String {
    let scope = extract_xml_attr(attrs, "scope");
    let path = extract_xml_attr(attrs, "path").unwrap_or("AGENTS.md");
    let root = extract_xml_attr(attrs, "root");
    match scope {
        Some("global") => format!("{path} (global)"),
        Some("override") => path.to_string(),
        _ => {
            let mode = if lazy || extract_xml_attr(attrs, "lazy") == Some("true") {
                "Lazy"
            } else {
                "Frozen"
            };
            match root {
                Some(r) if !r.is_empty() => format!("@{r}/{path} · {mode}"),
                _ => format!("{path} · {mode}"),
            }
        }
    }
}

impl Tally {
    fn add(&mut self, category: ContextCategory, tokens: u64) {
        self.tokens[category as usize] += tokens;
    }

    fn count(&mut self, category: ContextCategory) {
        self.counts[category as usize] += 1;
    }

    fn skill(&mut self, name: &str, tokens: u64) {
        self.add(ContextCategory::Skills, tokens);
        let entry = self.skills.entry(name.to_string()).or_default();
        entry.0 += tokens;
        entry.1 += 1;
    }

    fn project_instruction(&mut self, name: String, tokens: u64, lazy: bool) {
        self.add(ContextCategory::ProjectInstructions, tokens);
        let entry = self.project_instructions.entry(name).or_default();
        entry.0 += tokens;
        entry.1 += 1;
        if lazy {
            self.inst_meta.lazy_count += 1;
        } else {
            self.inst_meta.frozen_count += 1;
        }
    }

    /// Strips `<project_instructions ...>...</project_instructions>` blocks from `text`, tallying
    /// them under [`ContextCategory::ProjectInstructions`], and returns the remaining text.
    fn extract_project_instructions(&mut self, text: &str, lazy: bool) -> String {
        let mut rest = text;
        let mut out = String::with_capacity(text.len());
        while let Some(start) = rest.find(PROJ_INST_OPEN) {
            let after = &rest[start + PROJ_INST_OPEN.len()..];
            let Some(tag_end) = after.find('>') else {
                break;
            };
            let attrs = &after[..tag_end];
            let body_start = &after[tag_end + 1..];
            let Some(close) = body_start.find(PROJ_INST_CLOSE) else {
                break;
            };
            let end = start + PROJ_INST_OPEN.len() + tag_end + 1 + close + PROJ_INST_CLOSE.len();
            out.push_str(&rest[..start]);
            let block = &rest[start..end];
            let is_lazy = lazy || extract_xml_attr(attrs, "lazy") == Some("true");
            let label = instruction_label(attrs, is_lazy);
            self.project_instruction(label, estimate_tokens(block), is_lazy);
            rest = &rest[end..];
        }
        out.push_str(rest);
        out
    }

    /// Strips `<project_instructions_notice ... />` tags and parses their metadata.
    fn extract_instruction_notices(&mut self, text: &str) -> String {
        let mut rest = text;
        let mut out = String::with_capacity(text.len());
        while let Some(start) = rest.find(PROJ_INST_NOTICE_OPEN) {
            let after = &rest[start + PROJ_INST_NOTICE_OPEN.len()..];
            let Some(close) = after.find(PROJ_INST_NOTICE_CLOSE) else {
                break;
            };
            let attrs = &after[..close];
            let end = start + PROJ_INST_NOTICE_OPEN.len() + close + PROJ_INST_NOTICE_CLOSE.len();
            out.push_str(&rest[..start]);
            self.add(
                ContextCategory::ProjectInstructions,
                estimate_tokens(&rest[start..end]),
            );
            if let Some(v) = extract_xml_attr(attrs, "total_bytes").and_then(|s| s.parse().ok()) {
                self.inst_meta.total_bytes = Some(v);
            }
            if let Some(v) = extract_xml_attr(attrs, "max_bytes").and_then(|s| s.parse().ok()) {
                self.inst_meta.max_bytes = Some(v);
            }
            if let Some(v) = extract_xml_attr(attrs, "truncated") {
                for item in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    self.inst_meta.truncated.push(item.to_string());
                }
            }
            if let Some(v) = extract_xml_attr(attrs, "deduplicated") {
                for item in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    self.inst_meta.deduplicated.push(item.to_string());
                }
            }
            rest = &rest[end..];
        }
        out.push_str(rest);
        out
    }

    /// Counts the skill bodies in `text` and returns the estimate of what is left.
    fn without_skill_blocks(&mut self, text: &str) -> u64 {
        let mut rest = text;
        let mut left = 0;
        while let Some(start) = rest.find(SKILL_OPEN) {
            let after = &rest[start + SKILL_OPEN.len()..];
            let (Some(name_end), Some(close)) = (after.find('"'), after.find(SKILL_CLOSE)) else {
                break;
            };
            let end = start + SKILL_OPEN.len() + close + SKILL_CLOSE.len();
            left += estimate_tokens(&rest[..start]);
            self.skill(&after[..name_end], estimate_tokens(&rest[start..end]));
            rest = &rest[end..];
        }
        left + estimate_tokens(rest)
    }

    fn system_prompt(&mut self, system: &str) {
        let without_inst = self.extract_project_instructions(system, false);
        let cleaned = self.extract_instruction_notices(&without_inst);
        let index = cleaned.find(SKILL_INDEX.0).and_then(|start| {
            let end = start + cleaned[start..].find(SKILL_INDEX.1)? + SKILL_INDEX.1.len();
            Some(start..end)
        });
        let Some(index) = index else {
            self.add(ContextCategory::SystemPrompt, estimate_tokens(&cleaned));
            return;
        };
        self.skill(SKILL_INDEX_ITEM, estimate_tokens(&cleaned[index.clone()]));
        let rest =
            estimate_tokens(&cleaned[..index.start]) + estimate_tokens(&cleaned[index.end..]);
        self.add(ContextCategory::SystemPrompt, rest);
    }
}

fn image_tokens(source: &ImageSource) -> u64 {
    match source {
        ImageSource::Attachment {
            width: Some(w),
            height: Some(h),
            ..
        } => (u64::from(*w) * u64::from(*h) / 750).clamp(1, 1_600),
        _ => 1_000,
    }
}

/// `true` for Gemini server-tool result payloads that are not billed into subsequent
/// `promptTokenCount` values (`toolResponse` blobs such as `GOOGLE_SEARCH_WEB`, and
/// non-replayed `urlMetadata` entries).
fn is_gemini_unbilled_server_result(raw: &serde_json::Value) -> bool {
    raw.as_object().is_some_and(|obj| {
        obj.contains_key("toolResponse") || obj.contains_key("urlRetrievalStatus")
    })
}

/// About what the note that stands in for an opaque attachment takes.
const OPAQUE_NOTE_TOKENS: u64 = 80;

fn document_tokens(source: &DocumentSource, bytes: &BTreeMap<String, u64>) -> u64 {
    // What a text attachment is cut to when it is inlined.
    const MAX_INLINE_TEXT_BYTES: u64 = 256 * 1024;
    match source {
        DocumentSource::FileId {
            file_id,
            media_type,
            ..
        } => match bytes.get(file_id) {
            // An archive or another opaque file: only a note about it is sent.
            _ if media_type
                .as_deref()
                .is_some_and(|m| m != "application/pdf" && !is_text_media_type(m)) =>
            {
                OPAQUE_NOTE_TOKENS
            }
            Some(n) if media_type.as_deref() != Some("application/pdf") => {
                n.min(&MAX_INLINE_TEXT_BYTES) / 4
            }
            // A PDF is billed per page; its byte size is only a loose guide.
            Some(n) => (n / 40).clamp(1_000, 100_000),
            None => 1_000,
        },
        DocumentSource::Base64 { data, .. } => (data.len() as u64 / 50).clamp(1_000, 100_000),
        DocumentSource::Url { .. } => 1_000,
    }
}

/// Scales `values` to sum to exactly `total`; rounding differences go to the largest ones.
fn scale(values: &mut [u64], total: u64) {
    let sum: u64 = values.iter().sum();
    if sum == 0 {
        if let Some(first) = values.first_mut() {
            *first = total;
        }
        return;
    }
    for v in values.iter_mut() {
        *v = (*v as f64 * total as f64 / sum as f64).round() as u64;
    }
    loop {
        let now: u64 = values.iter().sum();
        let Some(largest) = values.iter_mut().max_by_key(|v| **v) else {
            return;
        };
        if now < total {
            *largest += total - now;
        } else if now > total {
            *largest -= (now - total).min(*largest);
        } else {
            return;
        }
    }
}

fn named(entries: BTreeMap<String, (u64, usize)>, total: u64) -> Vec<NamedTokenUsage> {
    let mut tokens: Vec<u64> = entries.values().map(|e| e.0).collect();
    scale(&mut tokens, total);
    let mut out: Vec<_> = entries
        .into_iter()
        .zip(tokens)
        .map(|((name, (_, count)), tokens)| NamedTokenUsage {
            name,
            tokens,
            count,
        })
        .collect();
    out.sort_by_key(|e| std::cmp::Reverse(e.tokens));
    out
}

impl ContextBreakdown {
    pub fn compute(input: BreakdownInput<'_>) -> Self {
        use ContextCategory as C;
        let mut tally = Tally::default();
        tally.system_prompt(input.system_prompt);

        let mut servers: BTreeMap<String, (u64, usize)> = BTreeMap::new();
        for tool in input.tools {
            let tokens = estimate_tokens(&tool.name)
                + estimate_tokens(&tool.description)
                + estimate_tokens(&tool.parameters.to_string());
            let server = if [SEARCH_MCP_TOOLS, CALL_MCP_TOOL].contains(&tool.name.as_str()) {
                Some(MCP_PROXY_ITEM)
            } else {
                input
                    .mcp
                    .iter()
                    .filter(|m| tool.name.starts_with(&m.tool_prefix))
                    .max_by_key(|m| m.tool_prefix.len())
                    .map(|m| m.name.as_str())
            };
            let category = match server {
                Some(server) => {
                    let entry = servers.entry(server.to_string()).or_default();
                    entry.0 += tokens;
                    entry.1 += 1;
                    C::McpTools
                }
                None => C::BuiltinTools,
            };
            tally.add(category, tokens);
            tally.count(category);
        }

        // Providers drop the reasoning of earlier exchanges; only the open one is billed.
        let last_prompt = input
            .messages
            .iter()
            .rposition(|m| {
                m.role == Role::User
                    && !m
                        .content
                        .iter()
                        .any(|p| matches!(p, ContentPart::ToolResult(_)))
            })
            .unwrap_or(0);
        // Call id → (tool, requested skill, proxied MCP tool).
        let mut calls: BTreeMap<&str, (&str, Option<&str>, Option<String>)> = BTreeMap::new();
        let mut call_idx: BTreeMap<&str, usize> = BTreeMap::new();
        let mut results: Vec<(String, u64)> = Vec::new();
        for (i, message) in input.messages.iter().enumerate() {
            let mut conversational = false;
            for part in &message.content {
                match part {
                    ContentPart::Text { text, .. } => {
                        conversational = true;
                        let tokens = tally.without_skill_blocks(text);
                        tally.add(C::Messages, tokens);
                    }
                    ContentPart::Image { source } => {
                        conversational = true;
                        tally.add(C::Messages, image_tokens(source));
                    }
                    ContentPart::Document { source, .. } => {
                        conversational = true;
                        tally.add(C::Messages, document_tokens(source, input.attachment_bytes));
                    }
                    ContentPart::Thinking { thinking, .. } => {
                        if i > last_prompt {
                            tally.add(C::Messages, estimate_tokens(thinking));
                        }
                    }
                    ContentPart::ToolCall(call) => {
                        let skill = call.arguments.get("name").and_then(|v| v.as_str());
                        let arg = |k: &str| call.arguments.get(k).and_then(|v| v.as_str());
                        let proxied = (call.name == CALL_MCP_TOOL)
                            .then(|| Some(format!("{}__{}", arg("server")?, arg("tool_name")?)))
                            .flatten();
                        let listed = proxied.clone().unwrap_or_else(|| call.name.clone());
                        calls.insert(&call.id, (&call.name, skill, proxied));
                        let tokens = estimate_tokens(&call.name)
                            + estimate_tokens(&call.arguments.to_string());
                        tally.add(C::ToolResults, tokens);
                        tally.count(C::ToolResults);
                        let idx = results.len();
                        results.push((listed, tokens));
                        call_idx.insert(call.id.as_str(), idx);
                    }
                    ContentPart::ToolResult(result) => {
                        let call = calls.get(result.tool_call_id.as_str());
                        let tool = result
                            .name
                            .as_deref()
                            .or(call.map(|c| c.0))
                            .unwrap_or("tool");
                        // A proxied result is listed under the tool that produced it.
                        let listed = call
                            .and_then(|c| c.2.clone())
                            .unwrap_or_else(|| tool.to_string());
                        let remaining_content = if result.content.contains(PROJ_INST_OPEN) {
                            Some(tally.extract_project_instructions(&result.content, true))
                        } else {
                            None
                        };
                        // Pictures the tool showed the model are billed as images.
                        let tokens = estimate_tokens(
                            remaining_content.as_deref().unwrap_or(&result.content),
                        ) + result.images.iter().map(image_tokens).sum::<u64>();
                        match (tool, call.and_then(|c| c.1)) {
                            (LOAD_SKILL_TOOL, Some(skill)) if !result.is_error => {
                                if let Some(&idx) = call_idx.get(result.tool_call_id.as_str()) {
                                    results[idx].1 = 0;
                                }
                                tally.skill(skill, tokens)
                            }
                            (MEMORY_SEARCH_TOOL, _) if !result.is_error => {
                                if let Some(&idx) = call_idx.get(result.tool_call_id.as_str()) {
                                    results[idx].1 = 0;
                                }
                                tally.skill(MEMORY_SEARCH_TOOL, tokens)
                            }
                            _ => {
                                tally.add(C::ToolResults, tokens);
                                if let Some(&idx) = call_idx.get(result.tool_call_id.as_str()) {
                                    results[idx].1 += tokens;
                                } else {
                                    results.push((listed, tokens));
                                }
                            }
                        }
                    }
                    ContentPart::ServerToolUse {
                        id, name, input, ..
                    } => {
                        let tokens = estimate_tokens(name) + estimate_tokens(&input.to_string());
                        tally.add(C::ToolResults, tokens);
                        tally.count(C::ToolResults);
                        let idx = results.len();
                        results.push((name.clone(), tokens));
                        call_idx.insert(id.as_str(), idx);
                    }
                    ContentPart::ServerToolResult {
                        tool_use_id,
                        name,
                        summary,
                        raw_provider_payload,
                        ..
                    } => {
                        let tokens = match raw_provider_payload {
                            // Gemini replays `toolResponse` parts (e.g. `GOOGLE_SEARCH_WEB`) for
                            // turn continuity, but does not count their raw search-result JSON in
                            // `promptTokenCount`. Measuring the raw blob would inflate local
                            // estimates and skew category proportions when scaled.
                            Some(raw) if is_gemini_unbilled_server_result(raw) => {
                                estimate_tokens(summary)
                            }
                            Some(raw) => estimate_tokens(&raw.to_string()),
                            None => estimate_tokens(summary),
                        };
                        tally.add(C::ToolResults, tokens);
                        if let Some(&idx) = call_idx.get(tool_use_id.as_str()) {
                            results[idx].1 += tokens;
                        } else {
                            results.push((name.clone(), tokens));
                        }
                    }
                }
            }
            if conversational {
                tally.count(C::Messages);
            }
        }
        tally.counts[C::Skills as usize] = tally.skills.len();
        tally.counts[C::ProjectInstructions as usize] = tally.project_instructions.len();

        let raw_total: u64 = tally.tokens.iter().sum();
        let used = input.actual_tokens.unwrap_or(raw_total);
        let mut tokens = tally.tokens;
        scale(&mut tokens, used);

        results.retain(|(_, t)| *t > 0);
        results.sort_by_key(|r| std::cmp::Reverse(r.1));
        results.truncate(TOP_TOOL_RESULTS);
        let ratio = if raw_total == 0 {
            0.0
        } else {
            used as f64 / raw_total as f64
        };
        let tool_results_total = tokens[C::ToolResults as usize];
        let top_tool_results = results
            .into_iter()
            .map(|(name, t)| NamedTokenUsage {
                name,
                tokens: ((t as f64 * ratio).round() as u64).min(tool_results_total),
                count: 1,
            })
            .collect();

        let window = input.context_window;
        let free = input.compaction_threshold.min(window).saturating_sub(used);
        Self {
            context_window: window,
            used_tokens: used,
            estimated: input.actual_tokens.is_none(),
            auto_compact_buffer: window.saturating_sub(used).saturating_sub(free),
            free_tokens: free,
            delta_since_prev_turn: input.previous_tokens.map(|p| used as i64 - p as i64),
            updated_at: input.updated_at,
            categories: CATEGORIES
                .iter()
                .map(|&id| ContextCategoryUsage {
                    id,
                    tokens: tokens[id as usize],
                    count: tally.counts[id as usize],
                })
                .collect(),
            mcp_servers: named(servers, tokens[C::McpTools as usize]),
            skills: named(tally.skills, tokens[C::Skills as usize]),
            top_tool_results,
            project_instructions: named(
                tally.project_instructions,
                tokens[C::ProjectInstructions as usize],
            ),
            project_instructions_meta: (tally.inst_meta.frozen_count > 0
                || tally.inst_meta.lazy_count > 0
                || !tally.inst_meta.truncated.is_empty()
                || !tally.inst_meta.deduplicated.is_empty())
            .then_some(tally.inst_meta),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skill_inject::active_skill_block;
    use oort_llm::{ToolCall, ToolResult};
    use serde_json::json;

    fn tool(name: &str) -> ToolDefinition {
        ToolDefinition::new(name, "does a thing", json!({"type": "object"}))
    }

    fn call(id: &str, name: &str, args: serde_json::Value) -> Message {
        let mut m = Message::assistant("");
        m.content = vec![ContentPart::ToolCall(ToolCall::new(id, name, args))];
        m
    }

    fn result(id: &str, name: &str, content: &str) -> Message {
        let mut m = Message::user("");
        m.role = Role::Tool;
        m.content = vec![ContentPart::ToolResult(ToolResult::ok(
            id,
            Some(name),
            content,
        ))];
        m
    }

    fn compute(messages: &[Message], actual: Option<u64>) -> ContextBreakdown {
        let tools = [tool("read_file"), tool("git__log"), tool("git__diff")];
        ContextBreakdown::compute(BreakdownInput {
            system_prompt: "Be useful.\n\n<available_skills>\n- review: code\n</available_skills>",
            tools: &tools,
            messages,
            mcp: &[McpPrefix {
                name: "git".into(),
                tool_prefix: "git__".into(),
            }],
            attachment_bytes: &BTreeMap::new(),
            context_window: 10_000,
            compaction_threshold: 8_000,
            actual_tokens: actual,
            previous_tokens: Some(1_000),
            updated_at: 7,
        })
    }

    fn of(b: &ContextBreakdown, id: ContextCategory) -> &ContextCategoryUsage {
        b.categories.iter().find(|c| c.id == id).unwrap()
    }

    #[test]
    fn estimates_cjk_denser_than_ascii() {
        assert_eq!(estimate_tokens("abcdefgh"), 2);
        assert_eq!(estimate_tokens("日本語한글"), 5);
        assert_eq!(estimate_tokens("éé"), 1);
        assert_eq!(estimate_tokens(""), 0);
    }

    #[test]
    fn tool_result_images_count_as_tool_output() {
        let mut shown = result("v", "view_image", "a.png");
        if let ContentPart::ToolResult(r) = &mut shown.content[0] {
            r.images.push(ImageSource::Attachment {
                attachment_id: "a".into(),
                media_type: "image/png".into(),
                filename: None,
                width: Some(750),
                height: Some(750),
            });
        }
        let messages = [call("v", "view_image", json!({})), shown];
        assert!(of(&compute(&messages, None), ContextCategory::ToolResults).tokens >= 750);
    }

    #[test]
    fn categories_and_drill_downs_sum_to_the_billed_tokens() {
        let messages = [
            Message::user(format!(
                "{}\n\nplease",
                active_skill_block("triage", "STEPS")
            )),
            call("a", "load_skill", json!({"name": "review"})),
            result("a", "load_skill", &"skill body ".repeat(20)),
            call("b", "read_file", json!({"path": "x"})),
            result("b", "read_file", &"data ".repeat(400)),
            call("c", "git__log", json!({})),
            result("c", "git__log", "one commit"),
        ];
        let b = compute(&messages, Some(3_333));
        assert!(!b.estimated);
        assert_eq!(b.used_tokens, 3_333);
        assert_eq!(b.categories.iter().map(|c| c.tokens).sum::<u64>(), 3_333);
        assert_eq!(
            b.used_tokens + b.free_tokens + b.auto_compact_buffer,
            b.context_window
        );
        assert_eq!(b.delta_since_prev_turn, Some(2_333));
        assert_eq!(of(&b, ContextCategory::Messages).count, 1);
        assert_eq!(of(&b, ContextCategory::ToolResults).count, 3);
        assert_eq!(of(&b, ContextCategory::BuiltinTools).count, 1);
        assert_eq!(of(&b, ContextCategory::McpTools).count, 2);
        assert_eq!(b.mcp_servers.len(), 1);
        assert_eq!(b.mcp_servers[0].count, 2);
        assert_eq!(
            b.mcp_servers[0].tokens,
            of(&b, ContextCategory::McpTools).tokens
        );
        let mut skills: Vec<_> = b.skills.iter().map(|s| s.name.as_str()).collect();
        skills.sort();
        assert_eq!(skills, [SKILL_INDEX_ITEM, "review", "triage"]);
        assert_eq!(
            b.skills.iter().map(|s| s.tokens).sum::<u64>(),
            of(&b, ContextCategory::Skills).tokens
        );
        // The loaded skill is not listed again as a tool result.
        let top: Vec<_> = b.top_tool_results.iter().map(|t| &t.name[..]).collect();
        assert_eq!(top, ["read_file", "git__log"]);
    }

    #[test]
    fn the_meta_tools_are_mcp_tools_and_results_name_their_target() {
        let tools = [
            tool("read_file"),
            tool(SEARCH_MCP_TOOLS),
            tool(CALL_MCP_TOOL),
        ];
        let b = ContextBreakdown::compute(BreakdownInput {
            system_prompt: "",
            tools: &tools,
            messages: &[
                call(
                    "a",
                    CALL_MCP_TOOL,
                    json!({"server": "gh", "tool_name": "list_issues", "arguments": {}}),
                ),
                result("a", CALL_MCP_TOOL, "no issues"),
            ],
            // A folded server has no tools in the request.
            mcp: &[McpPrefix {
                name: "gh".into(),
                tool_prefix: "gh__".into(),
            }],
            attachment_bytes: &BTreeMap::new(),
            context_window: 10_000,
            compaction_threshold: 8_000,
            actual_tokens: None,
            previous_tokens: None,
            updated_at: 0,
        });
        assert_eq!(of(&b, ContextCategory::McpTools).count, 2);
        assert_eq!(of(&b, ContextCategory::BuiltinTools).count, 1);
        assert_eq!(b.mcp_servers.len(), 1);
        assert_eq!(b.mcp_servers[0].name, MCP_PROXY_ITEM);
        assert_eq!(b.top_tool_results[0].name, "gh__list_issues");
    }

    #[test]
    fn without_a_billed_count_the_estimate_is_shown() {
        let b = compute(&[Message::user("hello there")], None);
        assert!(b.estimated);
        assert_eq!(
            b.used_tokens,
            b.categories.iter().map(|c| c.tokens).sum::<u64>()
        );
        assert_eq!(of(&b, ContextCategory::Messages).tokens, 3);
    }

    #[test]
    fn an_exceeded_window_leaves_no_free_space() {
        let b = compute(&[Message::user("x")], Some(12_000));
        assert_eq!((b.free_tokens, b.auto_compact_buffer), (0, 0));
        let b = compute(&[Message::user("x")], Some(9_000));
        assert_eq!((b.free_tokens, b.auto_compact_buffer), (0, 1_000));
    }

    #[test]
    fn tool_call_arguments_are_included_in_top_tool_results() {
        let large_html = "<div>widget</div>".repeat(100);
        let b = compute(
            &[
                call(
                    "w1",
                    "render_widget",
                    json!({ "title": "chart", "html": large_html }),
                ),
                result("w1", "render_widget", "ok"),
            ],
            None,
        );
        let cat = of(&b, ContextCategory::ToolResults);
        assert_eq!(b.top_tool_results.len(), 1);
        assert_eq!(b.top_tool_results[0].name, "render_widget");
        assert_eq!(b.top_tool_results[0].tokens, cat.tokens);
        assert!(cat.tokens > 400);
    }

    #[test]
    fn gemini_server_tool_response_payload_does_not_inflate_estimate() {
        let large_snippet = "search result snippet ".repeat(2_000);
        let msg = Message::assistant_parts(vec![
            ContentPart::ServerToolUse {
                id: "st_1".into(),
                name: "GOOGLE_SEARCH_WEB".into(),
                action: Some("GOOGLE_SEARCH_WEB".into()),
                input: json!({ "queries": ["rust"] }),
                raw_provider_payload: Some(json!({
                    "toolCall": {
                        "id": "st_1",
                        "toolType": "GOOGLE_SEARCH_WEB",
                        "args": { "queries": ["rust"] }
                    }
                })),
            },
            ContentPart::ServerToolResult {
                tool_use_id: "st_1".into(),
                name: "GOOGLE_SEARCH_WEB".into(),
                summary: "10 results".into(),
                is_error: false,
                raw_provider_payload: Some(json!({
                    "toolResponse": {
                        "id": "st_1",
                        "toolType": "GOOGLE_SEARCH_WEB",
                        "response": { "results": [{ "snippet": large_snippet }] }
                    }
                })),
            },
            ContentPart::text("Here is the answer."),
        ]);

        let estimated = compute(&[Message::user("search rust"), msg.clone()], None);
        assert!(
            of(&estimated, ContextCategory::ToolResults).tokens < 200,
            "unbilled Gemini toolResponse JSON must not inflate local estimate: {estimated:?}"
        );

        let calibrated = compute(&[Message::user("search rust"), msg], Some(1_000));
        assert!(
            of(&calibrated, ContextCategory::ToolResults).tokens < 300,
            "unbilled Gemini toolResponse JSON must not skew scaled proportions: {calibrated:?}"
        );
    }

    #[test]
    fn scaling_is_exact_even_when_rounding_overshoots() {
        for total in 0..20 {
            let mut v = [1, 1, 1, 1, 0, 0];
            scale(&mut v, total);
            assert_eq!(v.iter().sum::<u64>(), total);
        }
    }

    #[test]
    fn project_instructions_frozen_and_lazy_are_attributed_separately() {
        let system = concat!(
            "You are helpful.\n\n",
            "<project_instructions scope=\"global\" path=\"~/.oort/AGENTS.md\">\nGlobal rules.\n</project_instructions>\n\n",
            "<project_instructions root=\"backend\" path=\"AGENTS.md\" primary=\"true\">\nBackend rules.\n</project_instructions>\n\n",
            "<project_instructions_notice total_bytes=\"1024\" max_bytes=\"65536\" deduplicated=\"@backend/CLAUDE.md:symlink\" />"
        );
        let lazy_tool_out = concat!(
            "1: export const Button = () => null;\n\n",
            "<project_instructions root=\"web\" path=\"packages/ui/AGENTS.md\" lazy=\"true\">\nUI rules.\n</project_instructions>"
        );
        let msgs = vec![
            Message::user("check button"),
            call(
                "c1",
                "read_file",
                json!({ "path": "web/packages/ui/src/Button.tsx" }),
            ),
            result("c1", "read_file", lazy_tool_out),
        ];
        let b = ContextBreakdown::compute(BreakdownInput {
            system_prompt: system,
            tools: &[],
            messages: &msgs,
            mcp: &[],
            attachment_bytes: &BTreeMap::new(),
            context_window: 200_000,
            compaction_threshold: 160_000,
            actual_tokens: None,
            previous_tokens: None,
            updated_at: 0,
        });
        let cat = of(&b, ContextCategory::ProjectInstructions);
        assert_eq!(cat.count, 3);
        assert!(cat.tokens > 0);
        let names: Vec<&str> = b
            .project_instructions
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        assert!(names.contains(&"~/.oort/AGENTS.md (global)"));
        assert!(names.contains(&"@backend/AGENTS.md · Frozen"));
        assert!(names.contains(&"@web/packages/ui/AGENTS.md · Lazy"));
        let meta = b.project_instructions_meta.as_ref().unwrap();
        assert_eq!(meta.frozen_count, 2);
        assert_eq!(meta.lazy_count, 1);
        assert_eq!(meta.total_bytes, Some(1024));
        assert_eq!(meta.deduplicated, vec!["@backend/CLAUDE.md:symlink"]);
    }
}
