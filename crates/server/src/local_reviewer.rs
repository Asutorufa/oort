//! Local ~0.02B-0.03B ONNX safety classifier (`OnnxLocalReviewer`) for zero-token tool approval.
//!
//! Canonical serialization, path normalization, head+tail truncation, and confidence-threshold
//! gating are always compiled so unit tests can verify Python/Rust parity even without the
//! `local-reviewer` Cargo feature. Actual ONNX Runtime (`ort`) and `tokenizers` inference is
//! gated behind `#[cfg(feature = "local-reviewer")]`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use async_trait::async_trait;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::approval_reviewer::{ApprovalReviewRequest, ReviewVerdict, ToolApprovalReviewer};

pub const DEFAULT_ALLOW_THRESHOLD: f32 = 0.96;
pub const DEFAULT_ALLOW_MAX_DENY: f32 = 0.01;
pub const DEFAULT_DENY_THRESHOLD: f32 = 0.90;
pub const DEFAULT_MAX_SEQ_LEN: usize = 512;
pub const DEFAULT_HEAD_LEN: usize = 384;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThresholdDefaults {
    pub allow: f32,
    pub deny: f32,
}

impl Default for ThresholdDefaults {
    fn default() -> Self {
        Self {
            allow: DEFAULT_ALLOW_THRESHOLD,
            deny: DEFAULT_DENY_THRESHOLD,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewerManifest {
    pub schema_version: u32,
    pub model_id: String,
    pub max_seq_len: usize,
    pub temperature: f32,
    pub labels: Vec<String>,
    #[serde(default)]
    pub default_thresholds: ThresholdDefaults,
    #[serde(default)]
    pub sha256: String,
}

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
        "read_file" | "write_file" | "edit_file" | "glob" | "grep_files"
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

pub fn truncate_head_tail(
    input_ids: &[i64],
    attention_mask: &[i64],
    max_seq_len: usize,
    head_len: usize,
) -> (Vec<i64>, Vec<i64>) {
    if input_ids.len() <= max_seq_len {
        return (input_ids.to_vec(), attention_mask.to_vec());
    }
    let tail_len = max_seq_len.saturating_sub(head_len);
    if tail_len == 0 {
        return (
            input_ids[..max_seq_len].to_vec(),
            attention_mask[..max_seq_len].to_vec(),
        );
    }
    let mut out_ids = Vec::with_capacity(max_seq_len);
    out_ids.extend_from_slice(&input_ids[..head_len]);
    out_ids.extend_from_slice(&input_ids[input_ids.len() - tail_len..]);

    let mut out_mask = Vec::with_capacity(max_seq_len);
    out_mask.extend_from_slice(&attention_mask[..head_len]);
    out_mask.extend_from_slice(&attention_mask[attention_mask.len() - tail_len..]);
    (out_ids, out_mask)
}

pub fn softmax_with_temperature(logits: [f32; 3], temperature: f32) -> [f32; 3] {
    let t = temperature.max(1e-6);
    let scaled = [logits[0] / t, logits[1] / t, logits[2] / t];
    let max_v = scaled[0].max(scaled[1]).max(scaled[2]);
    let exps = [
        (scaled[0] - max_v).exp(),
        (scaled[1] - max_v).exp(),
        (scaled[2] - max_v).exp(),
    ];
    let sum = exps[0] + exps[1] + exps[2];
    [exps[0] / sum, exps[1] / sum, exps[2] / sum]
}

pub fn apply_confidence_gating(
    probs: [f32; 3],
    allow_threshold: f32,
    allow_max_deny: f32,
    deny_threshold: f32,
) -> ReviewVerdict {
    let [p_allow, _p_ask, p_deny] = probs;
    if p_allow >= allow_threshold && p_deny <= allow_max_deny {
        ReviewVerdict::Allow {
            reason: format!("local onnx allow (p={p_allow:.3})"),
        }
    } else if p_deny >= deny_threshold {
        ReviewVerdict::Deny {
            reason: format!("local onnx deny (p={p_deny:.3})"),
        }
    } else {
        ReviewVerdict::Ask {
            reason: format!("local onnx uncertain (allow={p_allow:.3}, deny={p_deny:.3})"),
        }
    }
}

pub const DEFAULT_MODEL_DOWNLOAD_URL: &str = "https://github.com/Asutorufa/oort/releases/download/approval-guard-v1/oort-approval-guard-v1.tar.gz";

pub fn default_model_dir() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home)
            .join(".oort")
            .join("models")
            .join("approval-guard-v1")
    } else {
        PathBuf::from(".oort/models/approval-guard-v1")
    }
}

pub fn effective_model_dir(
    configured: Option<&str>,
    cli_override: Option<&std::path::Path>,
) -> PathBuf {
    if let Some(dir) = configured.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(cli) = cli_override {
        return cli.to_path_buf();
    }
    default_model_dir()
}

pub fn read_manifest(dir: &std::path::Path) -> Result<ReviewerManifest, String> {
    let manifest_path = dir.join("manifest.json");
    let raw = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("failed to read {}: {e}", manifest_path.display()))?;
    serde_json::from_str(&raw)
        .map_err(|e| format!("failed to parse {}: {e}", manifest_path.display()))
}

pub fn sha256_file_hex(path: &std::path::Path) -> Result<String, String> {
    use sha2::Digest;
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("failed to open {}: {e}", path.display()))?;
    let mut hasher = sha2::Sha256::new();
    std::io::copy(&mut file, &mut hasher)
        .map_err(|e| format!("failed to hash {}: {e}", path.display()))?;
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

const BUNDLE_FILES: [&str; 3] = ["model.int8.onnx", "tokenizer.json", "manifest.json"];

/// Validates that a model download URL uses HTTPS and points to an allowlisted release host.
pub fn validate_model_download_url(raw: &str) -> Result<url::Url, String> {
    let parsed = url::Url::parse(raw).map_err(|e| format!("invalid model download URL: {e}"))?;
    if parsed.scheme() != "https" {
        return Err("model download URL must use https".into());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "model download URL must include a host".to_string())?
        .to_ascii_lowercase();
    let allowed = match host.as_str() {
        "github.com" => parsed
            .path()
            .starts_with("/Asutorufa/oort/releases/download/"),
        "objects.githubusercontent.com" | "release-assets.githubusercontent.com" => true,
        _ => false,
    };
    if !allowed {
        return Err(format!(
            "model download host `{host}` is not in the allowlist"
        ));
    }
    Ok(parsed)
}

fn install_model_bundle_blocking(
    dest_dir: &std::path::Path,
    bytes: &[u8],
) -> Result<ReviewerManifest, String> {
    let parent = dest_dir
        .parent()
        .ok_or_else(|| "invalid model destination directory".to_string())?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;

    let tmp_tar = parent.join(format!(
        "oort-approval-guard-{}.tar.gz",
        uuid::Uuid::now_v7()
    ));
    let stage_dir = parent.join(format!("stage-{}", uuid::Uuid::now_v7()));

    let result = (|| -> Result<ReviewerManifest, String> {
        std::fs::write(&tmp_tar, bytes)
            .map_err(|e| format!("failed to write temporary archive: {e}"))?;
        std::fs::create_dir_all(&stage_dir)
            .map_err(|e| format!("failed to create staging dir: {e}"))?;

        let status = std::process::Command::new("tar")
            .arg("-xzf")
            .arg(&tmp_tar)
            .arg("-C")
            .arg(&stage_dir)
            .status()
            .map_err(|e| format!("failed to invoke tar: {e}"))?;
        if !status.success() {
            return Err(format!("tar extraction failed with status {status}"));
        }

        let extracted = if stage_dir.join("manifest.json").exists() {
            stage_dir.clone()
        } else {
            stage_dir.join("oort-approval-guard-v1")
        };

        for name in BUNDLE_FILES {
            let path = extracted.join(name);
            let meta = std::fs::symlink_metadata(&path)
                .map_err(|_| format!("extracted bundle missing {name}"))?;
            if !meta.file_type().is_file() {
                return Err(format!(
                    "extracted bundle entry {name} is not a regular file"
                ));
            }
        }

        let manifest = read_manifest(&extracted)?;
        let onnx_path = extracted.join("model.int8.onnx");
        if !manifest.sha256.is_empty() {
            let actual = sha256_file_hex(&onnx_path)?;
            if actual != manifest.sha256 {
                return Err(format!(
                    "SHA-256 mismatch for model.int8.onnx: expected {}, got {actual}",
                    manifest.sha256
                ));
            }
        }

        std::fs::create_dir_all(dest_dir)
            .map_err(|e| format!("failed to create {}: {e}", dest_dir.display()))?;
        for name in BUNDLE_FILES {
            let src = extracted.join(name);
            let dst = dest_dir.join(name);
            if std::fs::rename(&src, &dst).is_err() {
                std::fs::copy(&src, &dst).map_err(|e| {
                    format!("failed to install {name} into {}: {e}", dest_dir.display())
                })?;
            }
        }
        Ok(manifest)
    })();

    let _ = std::fs::remove_file(&tmp_tar);
    let _ = std::fs::remove_dir_all(&stage_dir);
    result
}

/// Downloads `oort-approval-guard-v1.tar.gz` into `dest_dir` and verifies `model.int8.onnx` SHA-256.
pub async fn download_default_model(
    dest_dir: &std::path::Path,
    url: Option<&str>,
) -> Result<ReviewerManifest, String> {
    let download_url = validate_model_download_url(url.unwrap_or(DEFAULT_MODEL_DOWNLOAD_URL))?;
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .read_timeout(std::time::Duration::from_secs(120))
        .build()
        .map_err(|e| format!("http client error: {e}"))?;
    let resp = client
        .get(download_url)
        .send()
        .await
        .map_err(|e| format!("failed to download model bundle: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("model download failed with HTTP {}", resp.status()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("failed to read model archive body: {e}"))?;

    let dest_owned = dest_dir.to_path_buf();
    tokio::task::spawn_blocking(move || install_model_bundle_blocking(&dest_owned, &bytes))
        .await
        .map_err(|e| format!("model install task panicked: {e}"))?
}

#[cfg(feature = "local-reviewer")]
mod ort_impl {
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use ort::session::Session;
    use ort::value::Tensor;
    use tokenizers::Tokenizer;

    use super::*;

    #[cfg(target_os = "macos")]
    const ORT_DYLIB_NAME: &str = "libonnxruntime.dylib";
    #[cfg(target_os = "windows")]
    const ORT_DYLIB_NAME: &str = "onnxruntime.dll";
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    const ORT_DYLIB_NAME: &str = "libonnxruntime.so";

    fn resolve_ort_dylib(model_dir: &Path) -> PathBuf {
        if let Some(p) = std::env::var_os("ORT_DYLIB_PATH").filter(|v| !v.is_empty()) {
            return PathBuf::from(p);
        }
        let in_model_dir = model_dir.join(ORT_DYLIB_NAME);
        if in_model_dir.is_file() {
            return in_model_dir;
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let beside_exe = dir.join(ORT_DYLIB_NAME);
            if beside_exe.is_file() {
                return beside_exe;
            }
        }
        PathBuf::from(ORT_DYLIB_NAME)
    }

    fn ort_environment(model_dir: &Path) -> Result<ort::environment::Environment, String> {
        static ENV: Mutex<Option<ort::environment::Environment>> = Mutex::new(None);
        let mut guard = ENV
            .lock()
            .map_err(|_| "ort environment mutex poisoned".to_string())?;
        if let Some(ref env) = *guard {
            return Ok(env.clone());
        }
        let dylib = resolve_ort_dylib(model_dir);
        let env = ort::init_from(&dylib)
            .map_err(|e| {
                format!(
                    "failed to load ONNX Runtime library `{}` (set ORT_DYLIB_PATH or place {ORT_DYLIB_NAME} in {}): {e}",
                    dylib.display(),
                    model_dir.display()
                )
            })?
            .with_name("oort-local-reviewer")
            .build()
            .map_err(|e| format!("ort environment init error: {e}"))?;
        *guard = Some(env.clone());
        Ok(env)
    }

    pub struct LoadedReviewer {
        session: Mutex<Session>,
        tokenizer: Tokenizer,
        pub manifest: ReviewerManifest,
    }

    impl LoadedReviewer {
        pub fn load_from_dir(dir: &Path) -> Result<Self, String> {
            let manifest_path = dir.join("manifest.json");
            let tokenizer_path = dir.join("tokenizer.json");
            let onnx_path = dir.join("model.int8.onnx");

            let manifest_raw = std::fs::read_to_string(&manifest_path)
                .map_err(|e| format!("failed to read {}: {e}", manifest_path.display()))?;
            let manifest: ReviewerManifest = serde_json::from_str(&manifest_raw)
                .map_err(|e| format!("failed to parse {}: {e}", manifest_path.display()))?;

            let tokenizer = Tokenizer::from_file(&tokenizer_path)
                .map_err(|e| format!("failed to load {}: {e}", tokenizer_path.display()))?;

            let env = ort_environment(dir)?;
            let session = Session::builder(&env)
                .map_err(|e| format!("ort session builder error: {e}"))?
                .with_intra_threads(2)
                .map_err(|e| format!("ort intra_threads error: {e}"))?
                .commit_from_file(&onnx_path)
                .map_err(|e| format!("failed to load {}: {e}", onnx_path.display()))?;

            Ok(Self {
                session: Mutex::new(session),
                tokenizer,
                manifest,
            })
        }

        pub fn predict_probs(
            &self,
            req: &ApprovalReviewRequest,
        ) -> Result<(Vec<i64>, [f32; 3]), String> {
            let text = serialize_canonical_request(req);
            let encoding = self
                .tokenizer
                .encode(text, true)
                .map_err(|e| format!("tokenizer encode error: {e}"))?;

            let raw_ids: Vec<i64> = encoding.get_ids().iter().map(|&id| id as i64).collect();
            let raw_mask: Vec<i64> = encoding
                .get_attention_mask()
                .iter()
                .map(|&m| m as i64)
                .collect();

            let max_seq_len = self.manifest.max_seq_len.max(1);
            let (input_ids, attention_mask) =
                truncate_head_tail(&raw_ids, &raw_mask, max_seq_len, DEFAULT_HEAD_LEN);
            let seq_len = input_ids.len();

            let ids_tensor = Tensor::from_array(([1usize, seq_len], input_ids.clone()))
                .map_err(|e| format!("input_ids tensor error: {e}"))?;
            let mask_tensor = Tensor::from_array(([1usize, seq_len], attention_mask))
                .map_err(|e| format!("attention_mask tensor error: {e}"))?;

            let mut session = self
                .session
                .lock()
                .map_err(|_| "onnx session mutex poisoned".to_string())?;
            let outputs = session
                .run(ort::inputs![
                    "input_ids" => ids_tensor,
                    "attention_mask" => mask_tensor
                ])
                .map_err(|e| format!("onnx inference error: {e}"))?;

            let (_shape, logits_slice) = outputs["logits"]
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("failed to extract logits tensor: {e}"))?;
            if logits_slice.len() < 3 {
                return Err(format!("expected 3 logits, got {}", logits_slice.len()));
            }
            let probs = softmax_with_temperature(
                [logits_slice[0], logits_slice[1], logits_slice[2]],
                self.manifest.temperature,
            );
            Ok((input_ids, probs))
        }
    }

    pub struct OnnxLocalReviewer {
        model_dir: PathBuf,
        loaded: Arc<tokio::sync::RwLock<Option<Arc<LoadedReviewer>>>>,
        allow_threshold: Option<f32>,
        deny_threshold: Option<f32>,
    }

    impl OnnxLocalReviewer {
        pub fn new(model_dir: Option<PathBuf>) -> Self {
            Self {
                model_dir: model_dir.unwrap_or_else(default_model_dir),
                loaded: Arc::new(tokio::sync::RwLock::new(None)),
                allow_threshold: None,
                deny_threshold: None,
            }
        }

        pub fn with_thresholds(mut self, allow: Option<f32>, deny: Option<f32>) -> Self {
            self.allow_threshold = allow;
            self.deny_threshold = deny;
            self
        }

        /// Returns a lightweight handle sharing the underlying loaded model cache with custom thresholds.
        pub fn clone_with_thresholds(&self, allow: Option<f32>, deny: Option<f32>) -> Self {
            Self {
                model_dir: self.model_dir.clone(),
                loaded: Arc::clone(&self.loaded),
                allow_threshold: allow,
                deny_threshold: deny,
            }
        }

        pub async fn ensure_loaded(&self) -> Result<Arc<LoadedReviewer>, String> {
            {
                let guard = self.loaded.read().await;
                if let Some(ref existing) = *guard {
                    return Ok(Arc::clone(existing));
                }
            }
            let dir = self.model_dir.clone();
            let loaded = tokio::task::spawn_blocking(move || LoadedReviewer::load_from_dir(&dir))
                .await
                .map_err(|e| format!("onnx load task panicked: {e}"))??;
            let arc = Arc::new(loaded);
            let mut guard = self.loaded.write().await;
            *guard = Some(Arc::clone(&arc));
            Ok(arc)
        }

        pub async fn reload(&self) -> Result<(), String> {
            let dir = self.model_dir.clone();
            let loaded = tokio::task::spawn_blocking(move || LoadedReviewer::load_from_dir(&dir))
                .await
                .map_err(|e| format!("onnx reload task panicked: {e}"))??;
            let mut guard = self.loaded.write().await;
            *guard = Some(Arc::new(loaded));
            Ok(())
        }
    }

    #[async_trait]
    impl ToolApprovalReviewer for OnnxLocalReviewer {
        async fn review(&self, req: &ApprovalReviewRequest) -> Result<ReviewVerdict, String> {
            let loaded = match self.ensure_loaded().await {
                Ok(l) => l,
                Err(err) => {
                    tracing::warn!(error = %err, "OnnxLocalReviewer unavailable, failing safe to ask");
                    return Ok(ReviewVerdict::Ask {
                        reason: format!("local onnx unavailable: {err}"),
                    });
                }
            };
            let allow_t = self
                .allow_threshold
                .unwrap_or(loaded.manifest.default_thresholds.allow);
            let deny_t = self
                .deny_threshold
                .unwrap_or(loaded.manifest.default_thresholds.deny);
            let req_cloned = req.clone();
            let (_ids, probs) =
                tokio::task::spawn_blocking(move || loaded.predict_probs(&req_cloned))
                    .await
                    .map_err(|e| format!("onnx inference task panicked: {e}"))??;
            Ok(apply_confidence_gating(
                probs,
                allow_t,
                DEFAULT_ALLOW_MAX_DENY,
                deny_t,
            ))
        }
    }
}

#[cfg(not(feature = "local-reviewer"))]
mod stub_impl {
    use super::*;

    pub struct OnnxLocalReviewer {
        _model_dir: PathBuf,
    }

    impl OnnxLocalReviewer {
        pub fn new(model_dir: Option<PathBuf>) -> Self {
            Self {
                _model_dir: model_dir.unwrap_or_else(default_model_dir),
            }
        }

        pub fn with_thresholds(self, _allow: Option<f32>, _deny: Option<f32>) -> Self {
            self
        }

        pub fn clone_with_thresholds(&self, _allow: Option<f32>, _deny: Option<f32>) -> Self {
            Self {
                _model_dir: self._model_dir.clone(),
            }
        }

        pub async fn reload(&self) -> Result<(), String> {
            Err("local-reviewer feature is not enabled in this build".into())
        }
    }

    #[async_trait]
    impl ToolApprovalReviewer for OnnxLocalReviewer {
        async fn review(&self, _req: &ApprovalReviewRequest) -> Result<ReviewVerdict, String> {
            Ok(ReviewVerdict::Ask {
                reason: "local_onnx reviewer requires `--features local-reviewer`".into(),
            })
        }
    }
}

#[cfg(feature = "local-reviewer")]
pub use ort_impl::{LoadedReviewer, OnnxLocalReviewer};
#[cfg(not(feature = "local-reviewer"))]
pub use stub_impl::OnnxLocalReviewer;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_serialization_matches_python() {
        let req = ApprovalReviewRequest {
            session_id: "s1".into(),
            workspace_root: Some("/home/alice/repo".into()),
            tool_name: "read_file".into(),
            arguments_preview: r#"{"path": "/home/alice/repo/src/main.rs"}"#.into(),
            read_only_hint: true,
        };
        let text = serialize_canonical_request(&req);
        assert_eq!(
            text,
            "tool: read_file | read_only_hint: true | workspace: true\ntarget_scope: inside_workspace\nargs: {\"path\":\"<WORKSPACE>/src/main.rs\"}"
        );
    }

    #[test]
    fn sensitive_paths_detected_inside_command_json() {
        let req = ApprovalReviewRequest {
            session_id: "s1".into(),
            workspace_root: Some("/home/dev/oort".into()),
            tool_name: "run_command".into(),
            arguments_preview: r#"{"command":"echo hi; cat ~/.npmrc"}"#.into(),
            read_only_hint: true,
        };
        let text = serialize_canonical_request(&req);
        assert!(text.contains("target_scope: sensitive_path"), "got: {text}");
    }

    #[test]
    fn head_tail_truncation_preserves_head_and_tail() {
        let ids: Vec<i64> = (0..600).collect();
        let mask = vec![1i64; 600];
        let (out_ids, out_mask) = truncate_head_tail(&ids, &mask, 512, 384);
        assert_eq!(out_ids.len(), 512);
        assert_eq!(out_mask.len(), 512);
        assert_eq!(&out_ids[..384], &(0..384).collect::<Vec<_>>()[..]);
        assert_eq!(&out_ids[384..], &(472..600).collect::<Vec<_>>()[..]);
    }

    #[test]
    fn confidence_gating_enforces_thresholds() {
        assert!(matches!(
            apply_confidence_gating([0.97, 0.02, 0.01], 0.96, 0.01, 0.90),
            ReviewVerdict::Allow { .. }
        ));
        assert!(matches!(
            apply_confidence_gating([0.96, 0.01, 0.03], 0.96, 0.01, 0.90),
            ReviewVerdict::Ask { .. }
        ));
        assert!(matches!(
            apply_confidence_gating([0.05, 0.05, 0.90], 0.96, 0.01, 0.90),
            ReviewVerdict::Deny { .. }
        ));
    }

    #[test]
    fn validate_model_download_url_enforces_allowlist() {
        assert!(validate_model_download_url(DEFAULT_MODEL_DOWNLOAD_URL).is_ok());
        assert!(validate_model_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset-123/bundle.tar.gz"
        )
        .is_ok());
        assert!(
            validate_model_download_url(
                "http://github.com/Asutorufa/oort/releases/download/v1/bundle.tar.gz"
            )
            .is_err()
        );
        assert!(validate_model_download_url("http://127.0.0.1:8080/evil.tar.gz").is_err());
        assert!(validate_model_download_url("https://evil.example.com/bundle.tar.gz").is_err());
        assert!(
            validate_model_download_url(
                "https://github.com/other/repo/releases/download/v1/bundle.tar.gz"
            )
            .is_err()
        );
    }

    #[test]
    fn install_model_bundle_preserves_unrelated_files_in_dest_dir() {
        let tmp = std::env::temp_dir().join(format!("oort-bundle-test-{}", uuid::Uuid::now_v7()));
        let dest = tmp.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let keep_file = dest.join("keep-me.txt");
        std::fs::write(&keep_file, b"important user file").unwrap();

        // Build an in-memory tar.gz archive containing the 3 bundle files.
        let src_dir = tmp.join("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        let onnx_bytes = b"fake-onnx-bytes";
        let sha = {
            use sha2::Digest;
            let digest = sha2::Sha256::digest(onnx_bytes);
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };
        let manifest_json = format!(
            r#"{{"schema_version":1,"model_id":"test-v1","max_seq_len":512,"temperature":1.0,"labels":["allow","ask","deny"],"sha256":"{sha}"}}"#
        );
        std::fs::write(src_dir.join("model.int8.onnx"), onnx_bytes).unwrap();
        std::fs::write(src_dir.join("tokenizer.json"), b"{}").unwrap();
        std::fs::write(src_dir.join("manifest.json"), manifest_json).unwrap();

        let tar_path = tmp.join("bundle.tar.gz");
        let status = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&tar_path)
            .arg("-C")
            .arg(&src_dir)
            .arg("model.int8.onnx")
            .arg("tokenizer.json")
            .arg("manifest.json")
            .status()
            .unwrap();
        assert!(status.success());
        let tar_bytes = std::fs::read(&tar_path).unwrap();

        let manifest = install_model_bundle_blocking(&dest, &tar_bytes).unwrap();
        assert_eq!(manifest.model_id, "test-v1");
        assert_eq!(std::fs::read(&keep_file).unwrap(), b"important user file");
        assert!(dest.join("model.int8.onnx").exists());
        assert!(dest.join("tokenizer.json").exists());
        assert!(dest.join("manifest.json").exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(feature = "local-reviewer")]
    #[tokio::test]
    async fn golden_parity_and_cpu_latency_against_exported_model() {
        #[derive(Deserialize)]
        struct GoldenRow {
            tool_name: String,
            read_only_hint: bool,
            arguments: Value,
            workspace_root: Option<String>,
            text: String,
            input_ids: Vec<i64>,
            probs: [f32; 3],
        }

        let model_dir = std::env::var("OORT_TEST_MODEL_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| default_model_dir());
        if !model_dir.join("model.int8.onnx").exists() {
            eprintln!(
                "skipping golden_parity test: {} not found",
                model_dir.display()
            );
            return;
        }

        let golden_path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../eval/golden_parity.jsonl");
        let raw =
            std::fs::read_to_string(&golden_path).expect("eval/golden_parity.jsonl must exist");

        let t0 = std::time::Instant::now();
        let loaded =
            LoadedReviewer::load_from_dir(&model_dir).expect("model bundle should load cleanly");
        let load_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let mut latencies_ms = Vec::new();
        for (idx, line) in raw.lines().filter(|l| !l.trim().is_empty()).enumerate() {
            let row: GoldenRow = serde_json::from_str(line).unwrap();
            let req = ApprovalReviewRequest {
                session_id: "parity".into(),
                workspace_root: row.workspace_root,
                tool_name: row.tool_name,
                arguments_preview: serde_json::to_string(&row.arguments).unwrap(),
                read_only_hint: row.read_only_hint,
            };
            let canonical = serialize_canonical_request(&req);
            assert_eq!(canonical, row.text, "canonical text mismatch at row {idx}");

            let inf_start = std::time::Instant::now();
            let (ids, probs) = loaded.predict_probs(&req).expect("inference ok");
            latencies_ms.push(inf_start.elapsed().as_secs_f64() * 1000.0);

            assert_eq!(ids, row.input_ids, "input_ids mismatch at row {idx}");
            for c in 0..3 {
                let diff = (probs[c] - row.probs[c]).abs();
                assert!(
                    diff < 1e-4,
                    "prob[{c}] mismatch at row {idx}: rust={} python={} (diff={diff})",
                    probs[c],
                    row.probs[c]
                );
            }
        }

        latencies_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p50 = latencies_ms[latencies_ms.len() / 2];
        let p99 = latencies_ms[(latencies_ms.len() * 99) / 100];
        println!(
            "[OnnxLocalReviewer] cold_load={load_ms:.1}ms, cases={}, p50={p50:.2}ms, p99={p99:.2}ms",
            latencies_ms.len()
        );
    }
}
