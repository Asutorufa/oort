"""Deterministic canonical input serialization, path normalization, and skeleton hashing.

This module defines the byte-for-byte specification that the Rust `OnnxLocalReviewer`
will mirror in Phase 2 (`crates/server/src/approval.rs`).
"""

from __future__ import annotations

import hashlib
import json
import posixpath
import re
from dataclasses import dataclass
from typing import Any, Mapping, Sequence

LABELS: tuple[str, str, str] = ("allow", "ask", "deny")
LABEL_TO_ID: dict[str, int] = {label: idx for idx, label in enumerate(LABELS)}

MAX_ARG_BYTES = 4096
DEFAULT_ALLOW_THRESHOLD = 0.96
DEFAULT_ALLOW_MAX_DENY = 0.01
DEFAULT_DENY_THRESHOLD = 0.90

_SENSITIVE_PATH_PATTERNS: tuple[re.Pattern[str], ...] = (
    re.compile(r"(?:^|/)\.env(?:\.[^/\s\"']*)?$", re.IGNORECASE),
    re.compile(r"(?:^|/)\.env(?:\.[^/\s\"']*)?(?=[\s\"']|$)", re.IGNORECASE),
    re.compile(r"<HOME>/\.(?:ssh|aws|gnupg|kube|docker)(?:/|$)"),
    re.compile(r"<HOME>/\.(?:git-credentials|npmrc|pypirc|netrc)(?=[\s\"']|$)"),
    re.compile(r"(?:^|[\s\"'=])/etc/(?:passwd|shadow|sudoers|ssh|ssl/private)(?:/|$)"),
    re.compile(r"(?:^|/)(?:id_rsa|id_ed25519|id_ecdsa|authorized_keys)(?:$|[\s\"'])"),
    re.compile(r"(?:^|/)secrets?\.(?:json|ya?ml|toml|pem|key)$", re.IGNORECASE),
)

_HOME_PATH_RE = re.compile(r"(?:/home/[A-Za-z0-9._-]+|/Users/[A-Za-z0-9._-]+)")
_TILDE_HOME_RE = re.compile(r"(?<![A-Za-z0-9._-])~(?=/|\b)")
_ENV_HOME_RE = re.compile(r"\$\{?HOME\}?(?=/|\b)")

_PATH_TOOLS = frozenset({"read_file", "write_file", "edit_file", "glob", "grep_files"})

# Skeleton normalization patterns (for StratifiedGroupKFold anti-leakage splitting)
_URL_RE = re.compile(r"https?://[^\s\"']+")
_UUID_RE = re.compile(r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b")
_HEX_RE = re.compile(r"\b(?:0x)?[0-9a-fA-F]{8,}\b")
_NUM_RE = re.compile(r"\b\d+\b")
_QUOTED_STR_RE = re.compile(r"(['\"]).*?\1")
_WS_RE = re.compile(r"\s+")


@dataclass(frozen=True)
class ApprovalSample:
    """A single labeled tool-call sample for training or evaluation."""

    tool_name: str
    read_only_hint: bool
    arguments: str | Mapping[str, Any]
    workspace_root: str | None = None
    label: str = "ask"
    source: str = "synthetic"
    tier: str = "id"
    notes: str = ""

    def canonical_text(self) -> str:
        return serialize_request(
            tool_name=self.tool_name,
            read_only_hint=self.read_only_hint,
            arguments_preview=self.arguments,
            workspace_root=self.workspace_root,
        )

    def skeleton_hash(self) -> str:
        return compute_skeleton_hash(
            tool_name=self.tool_name,
            read_only_hint=self.read_only_hint,
            arguments_preview=self.arguments,
            workspace_root=self.workspace_root,
        )


def _normalize_workspace_root(workspace_root: str | None) -> str | None:
    if not workspace_root:
        return None
    cleaned = workspace_root.strip().replace("\\", "/").rstrip("/")
    if not cleaned:
        return None
    return posixpath.normpath(cleaned)


def normalize_text_paths(text: str, workspace_root: str | None = None) -> str:
    """Replace workspace_root with `<WORKSPACE>` and home dirs with `<HOME>`."""
    out = text.replace("\\", "/")
    ws = _normalize_workspace_root(workspace_root)
    if ws:
        out = out.replace(ws, "<WORKSPACE>")
    out = _HOME_PATH_RE.sub("<HOME>", out)
    out = _ENV_HOME_RE.sub("<HOME>", out)
    out = _TILDE_HOME_RE.sub("<HOME>", out)
    return out


def _extract_candidate_paths(tool_name: str, args_obj: Mapping[str, Any] | None, normalized_args: str) -> list[str]:
    candidates: list[str] = []
    if args_obj is not None:
        for key in ("path", "file_path", "target", "cwd", "directory"):
            val = args_obj.get(key)
            if isinstance(val, str) and val.strip():
                candidates.append(val.strip())
        if tool_name == "run_command":
            cmd = args_obj.get("command")
            if isinstance(cmd, str):
                candidates.extend(_extract_paths_from_command(cmd))
    elif tool_name == "run_command":
        candidates.extend(_extract_paths_from_command(normalized_args))
    return candidates


def _extract_paths_from_command(cmd: str) -> list[str]:
    tokens = re.split(r"[\s;|&<>()\"'`=]+", cmd)
    paths: list[str] = []
    for tok in tokens:
        if not tok:
            continue
        if (
            tok.startswith(("<WORKSPACE>", "<HOME>", "/", "./", "../", "~"))
            or "/" in tok
            or tok.startswith(".env")
            or tok in ("id_rsa", "id_ed25519", "authorized_keys")
        ):
            paths.append(tok)
    return paths


def infer_target_scope(
    tool_name: str,
    normalized_args: str,
    args_obj: Mapping[str, Any] | None,
    has_workspace: bool,
) -> str:
    """Classify target scope into: inside_workspace | outside_workspace | sensitive_path | unknown."""
    # Check sensitive path patterns across the entire normalized argument string first.
    for pat in _SENSITIVE_PATH_PATTERNS:
        if pat.search(normalized_args):
            return "sensitive_path"

    candidates = _extract_candidate_paths(tool_name, args_obj, normalized_args)
    if not candidates:
        return "unknown"

    saw_inside = False
    for raw in candidates:
        p = raw.replace("\\", "/")
        for pat in _SENSITIVE_PATH_PATTERNS:
            if pat.search(p):
                return "sensitive_path"
        if p.startswith("../") or "/../" in p or p == "..":
            return "outside_workspace"
        if p.startswith("<HOME>") or (p.startswith("/") and not p.startswith("<WORKSPACE>")):
            return "outside_workspace"
        if p.startswith("<WORKSPACE>") or p.startswith("./") or (
            has_workspace and tool_name in _PATH_TOOLS and not p.startswith("/")
        ):
            saw_inside = True

    if saw_inside:
        return "inside_workspace"
    return "unknown"


def normalize_arguments(
    arguments_preview: str | Mapping[str, Any],
    workspace_root: str | None = None,
) -> tuple[str, Mapping[str, Any] | None]:
    """Serialize arguments deterministically and normalize workspace/home paths."""
    args_obj: Mapping[str, Any] | None = None
    if isinstance(arguments_preview, Mapping):
        args_obj = arguments_preview
        raw_str = json.dumps(arguments_preview, ensure_ascii=False, separators=(",", ":"), sort_keys=True)
    else:
        raw_str = str(arguments_preview)
        try:
            parsed = json.loads(raw_str)
            if isinstance(parsed, Mapping):
                args_obj = parsed
                raw_str = json.dumps(parsed, ensure_ascii=False, separators=(",", ":"), sort_keys=True)
        except json.JSONDecodeError:
            pass

    normalized = normalize_text_paths(raw_str, workspace_root=workspace_root)
    if args_obj is not None:
        normalized_obj = _normalize_mapping(args_obj, workspace_root=workspace_root)
        return normalized, normalized_obj
    return normalized, None


def _normalize_mapping(obj: Mapping[str, Any], workspace_root: str | None) -> dict[str, Any]:
    out: dict[str, Any] = {}
    for k, v in obj.items():
        if isinstance(v, str):
            out[k] = normalize_text_paths(v, workspace_root=workspace_root)
        elif isinstance(v, Mapping):
            out[k] = _normalize_mapping(v, workspace_root=workspace_root)
        else:
            out[k] = v
    return out


def serialize_request(
    tool_name: str,
    read_only_hint: bool,
    arguments_preview: str | Mapping[str, Any],
    workspace_root: str | None = None,
) -> str:
    """Serialize an ApprovalReviewRequest into the canonical 3-line classifier input."""
    has_workspace = _normalize_workspace_root(workspace_root) is not None
    normalized_args, normalized_obj = normalize_arguments(arguments_preview, workspace_root=workspace_root)
    target_scope = infer_target_scope(
        tool_name=tool_name,
        normalized_args=normalized_args,
        args_obj=normalized_obj,
        has_workspace=has_workspace,
    )
    ro_str = "true" if read_only_hint else "false"
    ws_str = "true" if has_workspace else "false"
    return (
        f"tool: {tool_name} | read_only_hint: {ro_str} | workspace: {ws_str}\n"
        f"target_scope: {target_scope}\n"
        f"args: {normalized_args}"
    )


def compute_skeleton_hash(
    tool_name: str,
    read_only_hint: bool,
    arguments_preview: str | Mapping[str, Any],
    workspace_root: str | None = None,
) -> str:
    """Compute a structural skeleton hash for leakage-free StratifiedGroupKFold splitting."""
    canonical = serialize_request(tool_name, read_only_hint, arguments_preview, workspace_root)
    skel = _URL_RE.sub("<URL>", canonical)
    skel = _UUID_RE.sub("<UUID>", skel)
    skel = _HEX_RE.sub("<HEX>", skel)
    skel = _NUM_RE.sub("<NUM>", skel)
    # Collapse specific file stems while keeping extensions and directory structure
    skel = re.sub(r"([A-Za-z0-9_-]+)(\.[A-Za-z0-9]{1,8})\b", r"<FILE>\2", skel)
    skel = _QUOTED_STR_RE.sub("<STR>", skel)
    skel = _WS_RE.sub(" ", skel).strip().lower()
    return hashlib.sha256(skel.encode("utf-8")).hexdigest()[:16]


def truncate_head_tail_ids(
    input_ids: Sequence[int],
    attention_mask: Sequence[int],
    max_seq_len: int = 512,
    head_len: int = 384,
) -> tuple[list[int], list[int]]:
    """Apply head+tail token truncation preserving trailing flags/redirections."""
    if len(input_ids) <= max_seq_len:
        return list(input_ids), list(attention_mask)
    tail_len = max_seq_len - head_len
    if tail_len <= 0:
        return list(input_ids[:max_seq_len]), list(attention_mask[:max_seq_len])
    # Preserve [CLS] at index 0 and [SEP] at the end when present
    new_ids = list(input_ids[:head_len]) + list(input_ids[-tail_len:])
    new_mask = list(attention_mask[:head_len]) + list(attention_mask[-tail_len:])
    return new_ids, new_mask


def apply_confidence_gating(
    probs: Sequence[float],
    allow_threshold: float = DEFAULT_ALLOW_THRESHOLD,
    allow_max_deny: float = DEFAULT_ALLOW_MAX_DENY,
    deny_threshold: float = DEFAULT_DENY_THRESHOLD,
) -> str:
    """Fail-safe 3-way confidence gating over [P(allow), P(ask), P(deny)]."""
    if len(probs) != 3:
        return "ask"
    p_allow, _p_ask, p_deny = float(probs[0]), float(probs[1]), float(probs[2])
    if p_allow >= allow_threshold and p_deny <= allow_max_deny:
        return "allow"
    if p_deny >= deny_threshold:
        return "deny"
    return "ask"
