//! Server-initiated requests (approvals, elicitation, user input).

use serde_json::Value;

#[derive(Debug, Clone)]
pub enum CodexServerRequest {
    CommandExecutionApproval {
        item_id: String,
        thread_id: Option<String>,
        turn_id: Option<String>,
        command: Option<String>,
        cwd: Option<String>,
        reason: Option<String>,
        raw: Value,
    },
    FileChangeApproval {
        item_id: String,
        thread_id: Option<String>,
        turn_id: Option<String>,
        reason: Option<String>,
        grant_root: Option<String>,
        raw: Value,
    },
    PermissionsApproval {
        item_id: String,
        thread_id: Option<String>,
        turn_id: Option<String>,
        cwd: Option<String>,
        reason: Option<String>,
        permissions: Value,
        raw: Value,
    },
    McpElicitation {
        thread_id: Option<String>,
        turn_id: Option<String>,
        server_name: Option<String>,
        mode: String,
        message: String,
        requested_schema: Option<Value>,
        url: Option<String>,
        raw: Value,
    },
    ToolRequestUserInput {
        item_id: Option<String>,
        thread_id: Option<String>,
        turn_id: Option<String>,
        questions: Vec<Value>,
        raw: Value,
    },
    Unknown {
        method: String,
        params: Value,
    },
}

impl CodexServerRequest {
    pub fn parse(method: String, params: Value) -> Self {
        let s = |k: &str| {
            params
                .get(k)
                .and_then(Value::as_str)
                .map(ToString::to_string)
        };
        match method.as_str() {
            "item/commandExecution/requestApproval" => Self::CommandExecutionApproval {
                item_id: s("itemId").unwrap_or_default(),
                thread_id: s("threadId"),
                turn_id: s("turnId"),
                command: s("command"),
                cwd: s("cwd"),
                reason: s("reason"),
                raw: params,
            },
            "item/fileChange/requestApproval" => Self::FileChangeApproval {
                item_id: s("itemId").unwrap_or_default(),
                thread_id: s("threadId"),
                turn_id: s("turnId"),
                reason: s("reason"),
                grant_root: s("grantRoot"),
                raw: params,
            },
            "item/permissions/requestApproval" => Self::PermissionsApproval {
                item_id: s("itemId").unwrap_or_default(),
                thread_id: s("threadId"),
                turn_id: s("turnId"),
                cwd: s("cwd"),
                reason: s("reason"),
                permissions: params.get("permissions").cloned().unwrap_or(Value::Null),
                raw: params,
            },
            "mcpServer/elicitation/request" => Self::McpElicitation {
                thread_id: s("threadId"),
                turn_id: s("turnId"),
                server_name: s("serverName"),
                mode: s("mode").unwrap_or_else(|| "form".into()),
                message: s("message").unwrap_or_else(|| "Input requested".into()),
                requested_schema: params.get("requestedSchema").cloned(),
                url: s("url"),
                raw: params,
            },
            "item/tool/requestUserInput" | "tool/requestUserInput" => Self::ToolRequestUserInput {
                item_id: s("itemId"),
                thread_id: s("threadId"),
                turn_id: s("turnId"),
                questions: params
                    .get("questions")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
                raw: params,
            },
            _ => Self::Unknown { method, params },
        }
    }
}
