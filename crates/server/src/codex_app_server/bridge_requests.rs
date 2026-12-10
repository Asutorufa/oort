//! Server-initiated `codex app-server` requests (approvals, elicitation, user input) translated
//! into [`ExternalEvent`]s. A subagent's request is shown in the parent session, its card id kept
//! apart from the parent's items and its title naming the subagent (#181).

use oort_codex_app_server::CodexServerRequestHandle;
use oort_codex_app_server::protocol::{CodexServerRequest, RpcId};
use serde_json::{Value, json};

use super::bridge_children::Children;
use crate::external_agent::events::{
    ExternalElicitationAction, ExternalElicitationMode, ExternalElicitationRequest, ExternalEvent,
    ExternalPermissionKind, ExternalPermissionOption, ExternalPermissionOutcome,
    ExternalPermissionRequest, ExternalToolCallUpdate, ExternalToolKind, ExternalToolStatus,
};

fn standard_approval_options() -> Vec<ExternalPermissionOption> {
    vec![
        ExternalPermissionOption {
            option_id: "accept".into(),
            name: "Allow once".into(),
            kind: ExternalPermissionKind::AllowOnce,
        },
        ExternalPermissionOption {
            option_id: "acceptForSession".into(),
            name: "Allow for session".into(),
            kind: ExternalPermissionKind::AllowAlways,
        },
        ExternalPermissionOption {
            option_id: "decline".into(),
            name: "Decline".into(),
            kind: ExternalPermissionKind::RejectOnce,
        },
    ]
}

fn outcome_to_decision(outcome: ExternalPermissionOutcome) -> &'static str {
    match outcome {
        ExternalPermissionOutcome::Selected(id) => match id.as_str() {
            "accept" => "accept",
            "acceptForSession" => "acceptForSession",
            "decline" => "decline",
            _ => "cancel",
        },
        ExternalPermissionOutcome::Cancelled => "cancel",
    }
}

/// A message that names the subagent asking, if a subagent asks.
fn from_child(children: &Children, thread_id: Option<&str>, message: String) -> String {
    match thread_id.and_then(|t| children.label(t)) {
        Some(label) => format!("[{label}] {message}"),
        None => message,
    }
}

/// The key `serverRequest/resolved` names a request by.
pub(super) fn request_key(id: &RpcId) -> String {
    match id {
        RpcId::Int(i) => i.to_string(),
        RpcId::Str(s) => s.clone(),
    }
}

/// The event for one server request (`None` for requests Oort does not handle), keyed so
/// `serverRequest/resolved` can take its card away.
pub(super) fn server_request(
    handle: CodexServerRequestHandle,
    children: &mut Children,
) -> Option<ExternalEvent> {
    let key = Some(request_key(&handle.id));
    Some(match unkeyed_request(handle, children)? {
        ExternalEvent::Permission(p) => ExternalEvent::Permission(p.with_key(key)),
        ExternalEvent::Elicitation(e) => ExternalEvent::Elicitation(e.with_key(key)),
        other => other,
    })
}

fn unkeyed_request(
    handle: CodexServerRequestHandle,
    children: &mut Children,
) -> Option<ExternalEvent> {
    Some(match handle.request.clone() {
        CodexServerRequest::CommandExecutionApproval {
            item_id,
            thread_id,
            command,
            cwd,
            reason,
            ..
        } => {
            let title = command
                .clone()
                .or(reason)
                .unwrap_or_else(|| "Run command".into());
            let (id, title) = children.approval_for(thread_id.as_deref(), &item_id, title);
            let tool_call = ExternalToolCallUpdate {
                id,
                title: Some(title),
                name: Some("command_execution".into()),
                kind: Some(ExternalToolKind::Execute),
                status: Some(ExternalToolStatus::Pending),
                raw_input: Some(json!({ "command": command, "cwd": cwd })),
                ..Default::default()
            };
            ExternalEvent::Permission(ExternalPermissionRequest::new(
                tool_call,
                standard_approval_options(),
                move |outcome| {
                    handle.respond(json!({ "decision": outcome_to_decision(outcome) }));
                },
            ))
        }
        CodexServerRequest::FileChangeApproval {
            item_id,
            thread_id,
            reason,
            grant_root,
            ..
        } => {
            let title = reason.unwrap_or_else(|| "Apply file changes".into());
            let (id, title) = children.approval_for(thread_id.as_deref(), &item_id, title);
            let tool_call = ExternalToolCallUpdate {
                id,
                title: Some(title),
                name: Some("file_change".into()),
                kind: Some(ExternalToolKind::Edit),
                status: Some(ExternalToolStatus::Pending),
                raw_input: Some(json!({ "grantRoot": grant_root })),
                ..Default::default()
            };
            ExternalEvent::Permission(ExternalPermissionRequest::new(
                tool_call,
                standard_approval_options(),
                move |outcome| {
                    handle.respond(json!({ "decision": outcome_to_decision(outcome) }));
                },
            ))
        }
        CodexServerRequest::PermissionsApproval {
            item_id,
            thread_id,
            cwd,
            reason,
            permissions,
            ..
        } => {
            let title = reason.unwrap_or_else(|| "Grant permissions".into());
            let (id, title) = children.approval_for(thread_id.as_deref(), &item_id, title);
            let tool_call = ExternalToolCallUpdate {
                id,
                title: Some(title),
                name: Some("permissions".into()),
                kind: Some(ExternalToolKind::Other),
                status: Some(ExternalToolStatus::Pending),
                raw_input: Some(json!({ "cwd": cwd, "permissions": permissions })),
                ..Default::default()
            };
            let granted_perms = permissions;
            ExternalEvent::Permission(ExternalPermissionRequest::new(
                tool_call,
                standard_approval_options(),
                move |outcome| {
                    let resp = match outcome {
                        ExternalPermissionOutcome::Selected(ref id) if id == "acceptForSession" => {
                            json!({ "permissions": granted_perms, "scope": "session" })
                        }
                        ExternalPermissionOutcome::Selected(ref id) if id == "accept" => {
                            json!({ "permissions": granted_perms, "scope": "turn" })
                        }
                        _ => json!({ "permissions": {} }),
                    };
                    handle.respond(resp);
                },
            ))
        }
        CodexServerRequest::McpElicitation {
            thread_id,
            mode,
            message,
            requested_schema,
            url,
            ..
        } => {
            let el_mode = if mode == "url" {
                ExternalElicitationMode::Url {
                    url: url.unwrap_or_default(),
                }
            } else {
                ExternalElicitationMode::Form {
                    requested_schema: requested_schema.unwrap_or_else(|| json!({})),
                }
            };
            let message = from_child(children, thread_id.as_deref(), message);
            ExternalEvent::Elicitation(ExternalElicitationRequest::new(
                message,
                el_mode,
                move |action| {
                    let resp = match action {
                        ExternalElicitationAction::Accept { content } => json!({
                            "action": "accept",
                            "content": content.unwrap_or_default(),
                        }),
                        ExternalElicitationAction::Decline => json!({ "action": "decline" }),
                        ExternalElicitationAction::Cancel => json!({ "action": "cancel" }),
                    };
                    handle.respond(resp);
                },
            ))
        }
        CodexServerRequest::ToolRequestUserInput {
            thread_id,
            questions,
            ..
        } => {
            let schema = synthesize_questions_schema(&questions);
            let message = from_child(
                children,
                thread_id.as_deref(),
                "Codex requested additional input".into(),
            );
            ExternalEvent::Elicitation(ExternalElicitationRequest::new(
                message,
                ExternalElicitationMode::Form {
                    requested_schema: schema,
                },
                move |action| {
                    let resp = match action {
                        ExternalElicitationAction::Accept { content } => {
                            let mut answers = serde_json::Map::new();
                            for (k, v) in content.unwrap_or_default() {
                                let val = match v {
                                    Value::String(s) => vec![s],
                                    Value::Array(arr) => arr
                                        .into_iter()
                                        .map(|item| match item {
                                            Value::String(s) => s,
                                            other => other.to_string(),
                                        })
                                        .collect(),
                                    other => vec![other.to_string()],
                                };
                                answers.insert(k, json!({ "answers": val }));
                            }
                            json!({ "answers": answers })
                        }
                        _ => json!({ "answers": {} }),
                    };
                    handle.respond(resp);
                },
            ))
        }
        CodexServerRequest::Unknown { .. } => return None,
    })
}

pub(super) fn synthesize_questions_schema(questions: &[Value]) -> Value {
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    for (idx, q) in questions.iter().enumerate() {
        let id = q
            .get("id")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("q_{idx}"));
        let header = q
            .get("header")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let question = q
            .get("question")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let (title, description) = match (header, question) {
            (Some(h), Some(qs)) if h != qs => (h, Some(qs)),
            (_, Some(qs)) => (qs, None),
            (Some(h), None) => (h, None),
            (None, None) => (id.as_str(), None),
        };
        let mut prop = json!({ "type": "string", "title": title });
        if let Some(desc) = description {
            prop["description"] = Value::String(desc.to_string());
        }
        if q.get("isSecret").and_then(Value::as_bool) == Some(true) {
            prop["format"] = Value::String("password".into());
        }
        if let Some(opts) = q.get("options").and_then(Value::as_array) {
            let one_of: Vec<Value> = opts
                .iter()
                .filter_map(|o| {
                    let label = o.get("label").and_then(Value::as_str)?;
                    let mut entry = json!({ "const": label, "title": label });
                    if let Some(desc) = o
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        entry["description"] = Value::String(desc.to_string());
                    }
                    Some(entry)
                })
                .collect();
            if !one_of.is_empty() {
                prop["oneOf"] = Value::Array(one_of);
                if q.get("isOther").and_then(Value::as_bool) == Some(true) {
                    prop["x-allow-other"] = Value::Bool(true);
                }
            }
        }
        properties.insert(id.clone(), prop);
        required.push(Value::String(id));
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
    })
}
