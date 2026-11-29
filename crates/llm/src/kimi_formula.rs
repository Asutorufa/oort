//! Kimi (Moonshot) official tools: the Formula & Fibers API.
//!
//! A "formula" such as `moonshot/web-search:latest` publishes its tool declarations, which go
//! into a Chat Completions request like any function tool. When the model calls one, the caller
//! runs it as a "fiber" and sends the output back as the tool result. Nothing here loops: the
//! caller stays in charge of every round.

use reqwest::Client as HttpClient;
use serde_json::{Value, json};

use crate::Error;
use crate::http::{ensure_success, normalize_base_url};
use crate::types::ToolDefinition;
use crate::vendor::KIMI_BASE_URL;

/// Client of `/v1/formulas/...`.
#[derive(Clone)]
pub struct KimiFormulaClient {
    http: HttpClient,
    base_url: String,
    api_key: String,
}

impl std::fmt::Debug for KimiFormulaClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KimiFormulaClient")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

/// A finished (succeeded) fiber.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormulaFiberResult {
    pub id: Option<String>,
    /// Content of the `role: "tool"` message. An encrypted payload is passed on untouched.
    pub output: String,
    /// `output` came from `context.encrypted_output`.
    pub encrypted: bool,
    pub raw: Value,
}

impl KimiFormulaClient {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            http: HttpClient::new(),
            base_url: KIMI_BASE_URL.to_string(),
            api_key: api_key.into(),
        }
    }

    /// The `/v1` base, e.g. [`crate::vendor::KIMI_CN_BASE_URL`].
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    pub fn with_http_client(mut self, http: HttpClient) -> Self {
        self.http = http;
        self
    }

    fn url(&self, formula_uri: &str, leaf: &str) -> Result<String, Error> {
        let uri = formula_uri.trim().trim_matches('/');
        // The URI is spliced into the path, so it must not be able to leave it.
        let safe = !uri.is_empty()
            && uri.split('/').all(|s| !matches!(s, "" | "." | ".."))
            && uri
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "/-_.:".contains(c));
        if !safe {
            return Err(Error::InvalidConfig(format!(
                "invalid formula URI '{formula_uri}'"
            )));
        }
        let base = normalize_base_url(&self.base_url, KIMI_BASE_URL);
        Ok(format!("{base}/formulas/{uri}/{leaf}"))
    }

    async fn json(&self, mut builder: reqwest::RequestBuilder) -> Result<Value, Error> {
        if !self.api_key.trim().is_empty() {
            builder = builder.bearer_auth(&self.api_key);
        }
        Ok(ensure_success(builder.send().await?).await?.json().await?)
    }

    /// `GET /v1/formulas/{uri}/tools`: the declarations to add to `ChatRequest::tools`.
    pub async fn fetch_formula_tools(
        &self,
        formula_uri: &str,
    ) -> Result<Vec<ToolDefinition>, Error> {
        let url = self.url(formula_uri, "tools")?;
        let body = self.json(self.http.get(url)).await?;
        let tools = body
            .get("tools")
            .and_then(Value::as_array)
            .ok_or_else(|| Error::api("formula tools response has no `tools` array"))?;
        Ok(tools
            .iter()
            .filter_map(|tool| {
                let function = tool.get("function")?;
                let name = function.get("name")?.as_str()?;
                let description = function
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let parameters = function
                    .get("parameters")
                    .cloned()
                    .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                Some(ToolDefinition::new(name, description, parameters))
            })
            .collect())
    }

    /// `POST /v1/formulas/{uri}/fibers` for one tool call: `function_name` and `arguments` are
    /// the call's name and arguments (a string is sent as is, anything else as JSON text).
    pub async fn execute_formula_fiber(
        &self,
        formula_uri: &str,
        function_name: &str,
        arguments: Value,
    ) -> Result<FormulaFiberResult, Error> {
        let url = self.url(formula_uri, "fibers")?;
        let arguments = match arguments {
            Value::String(s) => s,
            other => other.to_string(),
        };
        let body = json!({ "name": function_name, "arguments": arguments });
        let raw = self.json(self.http.post(url).json(&body)).await?;

        let status = raw.get("status").and_then(Value::as_str).unwrap_or("");
        if status != "succeeded" {
            let detail = raw
                .pointer("/context/error")
                .or_else(|| raw.get("error"))
                .map(|e| e.as_str().map_or_else(|| e.to_string(), str::to_string))
                .unwrap_or_default();
            return Err(Error::api(format!(
                "Kimi fiber ended with status '{status}' {detail}"
            )));
        }
        let text = |key: &str| {
            raw.pointer(&format!("/context/{key}"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let (output, encrypted) = match (text("output"), text("encrypted_output")) {
            (Some(output), _) => (output, false),
            (None, Some(output)) => (output, true),
            (None, None) => return Err(Error::api("Kimi fiber returned no output")),
        };
        Ok(FormulaFiberResult {
            id: raw.get("id").and_then(Value::as_str).map(str::to_string),
            output,
            encrypted,
            raw,
        })
    }
}
