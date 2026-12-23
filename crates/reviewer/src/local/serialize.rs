//! The canonical classifier input, byte for byte what the Python training code writes.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::ApprovalReviewRequest;

fn sensitive_patterns() -> &'static [Regex] {
    static PATS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATS.get_or_init(|| {
        vec![
            Regex::new(r"(?i)(?:^|/)\.env(?:\.[^/\s\x22']*)?$").unwrap(),
            Regex::new(r"(?i)(?:^|/)\.env(?:\.[^/\s\x22']*)?(?:$|[\s\x22'])").unwrap(),
            Regex::new(r"<HOME>/\.(?:ssh|aws|gnupg|kube|docker)(?:/|$)").unwrap(),
            Regex::new(r"<HOME>/\.(?:git-credentials|npmrc|pypirc|netrc)(?:$|[\s\x22'])").unwrap(),
            Regex::new(r"(?:^|[\s\x22'=])/etc/(?:passwd|shadow|sudoers|ssh|ssl/private)(?:/|$)")
                .unwrap(),
            Regex::new(r"(?:^|/)(?:id_rsa|id_ed25519|id_ecdsa|authorized_keys)(?:$|[\s\x22'])")
                .unwrap(),
            Regex::new(r"(?i)(?:^|/)secrets?\.(?:json|ya?ml|toml|pem|key)$").unwrap(),
        ]
    })
}

fn home_path_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:/home/[A-Za-z0-9._-]+|/Users/[A-Za-z0-9._-]+)").unwrap())
}

fn env_home_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\$\{?HOME\}?(?:/|\b)").unwrap())
}

fn cmd_token_split_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[\s;|&<>()\x22'`=]+").unwrap())
}

fn normalize_workspace_root_str(workspace_root: Option<&str>) -> Option<String> {
    let raw = workspace_root?.trim().replace('\\', "/");
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    Some(oort_storage::approval_rules::normalize_workspace_root(
        trimmed,
    ))
}

fn replace_tilde_home(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'~' {
            let prev_ok = i == 0 || {
                let p = bytes[i - 1];
                !(p.is_ascii_alphanumeric() || p == b'.' || p == b'_' || p == b'-')
            };
            let next_ok = i + 1 == bytes.len()
                || bytes[i + 1] == b'/'
                || !bytes[i + 1].is_ascii_alphanumeric();
            if prev_ok && next_ok {
                out.push_str("<HOME>");
                i += 1;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub fn normalize_text_paths(text: &str, workspace_root: Option<&str>) -> String {
    let mut out = text.replace('\\', "/");
    if let Some(ws) = normalize_workspace_root_str(workspace_root) {
        out = out.replace(&ws, "<WORKSPACE>");
    }
    out = home_path_re().replace_all(&out, "<HOME>").into_owned();
    out = env_home_re().replace_all(&out, "<HOME>").into_owned();
    replace_tilde_home(&out)
}

fn sort_and_normalize_value(val: &Value, workspace_root: Option<&str>) -> Value {
    match val {
        Value::String(s) => Value::String(normalize_text_paths(s, workspace_root)),
        Value::Array(arr) => Value::Array(
            arr.iter()
                .map(|v| sort_and_normalize_value(v, workspace_root))
                .collect(),
        ),
        Value::Object(map) => {
            let mut sorted = BTreeMap::new();
            for (k, v) in map {
                sorted.insert(k.clone(), sort_and_normalize_value(v, workspace_root));
            }
            serde_json::to_value(sorted).unwrap_or_else(|_| val.clone())
        }
        other => other.clone(),
    }
}

fn sort_json_keys(val: &Value) -> Value {
    match val {
        Value::Array(arr) => Value::Array(arr.iter().map(sort_json_keys).collect()),
        Value::Object(map) => {
            let mut sorted = BTreeMap::new();
            for (k, v) in map {
                sorted.insert(k.clone(), sort_json_keys(v));
            }
            serde_json::to_value(sorted).unwrap_or_else(|_| val.clone())
        }
        other => other.clone(),
    }
}

fn extract_paths_from_command(cmd: &str) -> Vec<String> {
    cmd_token_split_re()
        .split(cmd)
        .filter(|tok| !tok.is_empty())
        .filter(|tok| {
            tok.starts_with("<WORKSPACE>")
                || tok.starts_with("<HOME>")
                || tok.starts_with('/')
                || tok.starts_with("./")
                || tok.starts_with("../")
                || tok.starts_with('~')
                || tok.starts_with(".env")
                || tok.contains('/')
                || matches!(*tok, "id_rsa" | "id_ed25519" | "authorized_keys")
        })
        .map(ToString::to_string)
        .collect()
}

fn extract_candidate_paths(
    tool_name: &str,
    args_obj: Option<&serde_json::Map<String, Value>>,
    normalized_args: &str,
) -> Vec<String> {
    let mut candidates = Vec::new();
    if let Some(obj) = args_obj {
        for key in ["path", "file_path", "target", "cwd", "directory"] {
            if let Some(val) = obj.get(key).and_then(Value::as_str) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    candidates.push(trimmed.to_string());
                }
            }
        }
        if tool_name == "run_command"
            && let Some(cmd) = obj.get("command").and_then(Value::as_str)
        {
            candidates.extend(extract_paths_from_command(cmd));
        }
    } else if tool_name == "run_command" {
        candidates.extend(extract_paths_from_command(normalized_args));
    }
    candidates
}

fn is_path_tool(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "read_file" | "write_file" | "edit_file" | "save_attachment" | "glob" | "grep_files"
    )
}

pub fn infer_target_scope(
    tool_name: &str,
    normalized_args: &str,
    args_obj: Option<&serde_json::Map<String, Value>>,
    has_workspace: bool,
) -> &'static str {
    for pat in sensitive_patterns() {
        if pat.is_match(normalized_args) {
            return "sensitive_path";
        }
    }

    let candidates = extract_candidate_paths(tool_name, args_obj, normalized_args);
    if candidates.is_empty() {
        return "unknown";
    }

    let mut saw_inside = false;
    for raw in candidates {
        let p = raw.replace('\\', "/");
        for pat in sensitive_patterns() {
            if pat.is_match(&p) {
                return "sensitive_path";
            }
        }
        if p.starts_with("../") || p.contains("/../") || p == ".." {
            return "outside_workspace";
        }
        if p.starts_with("<HOME>") || (p.starts_with('/') && !p.starts_with("<WORKSPACE>")) {
            return "outside_workspace";
        }
        if p.starts_with("<WORKSPACE>")
            || p.starts_with("./")
            || (has_workspace && is_path_tool(tool_name) && !p.starts_with('/'))
        {
            saw_inside = true;
        }
    }

    if saw_inside {
        "inside_workspace"
    } else {
        "unknown"
    }
}

/// Serializes an `ApprovalReviewRequest` into the canonical 3-line classifier input
/// matching `ml/approval_guard/serializer.py` byte-for-byte.
pub fn serialize_canonical_request(req: &ApprovalReviewRequest) -> String {
    let ws_norm = normalize_workspace_root_str(req.workspace_root.as_deref());
    let has_workspace = ws_norm.is_some();

    let (normalized_args, normalized_obj) =
        match serde_json::from_str::<Value>(&req.arguments_preview) {
            Ok(Value::Object(map)) => {
                let sorted_raw = sort_json_keys(&Value::Object(map));
                let raw_compact = serde_json::to_string(&sorted_raw)
                    .unwrap_or_else(|_| req.arguments_preview.clone());
                let norm_str = normalize_text_paths(&raw_compact, req.workspace_root.as_deref());
                let norm_val = sort_and_normalize_value(&sorted_raw, req.workspace_root.as_deref());
                (norm_str, norm_val.as_object().cloned())
            }
            _ => (
                normalize_text_paths(&req.arguments_preview, req.workspace_root.as_deref()),
                None,
            ),
        };

    let target_scope = infer_target_scope(
        &req.tool_name,
        &normalized_args,
        normalized_obj.as_ref(),
        has_workspace,
    );

    format!(
        "tool: {} | read_only_hint: {} | workspace: {}\ntarget_scope: {}\nargs: {}",
        req.tool_name, req.read_only_hint, has_workspace, target_scope, normalized_args
    )
}
