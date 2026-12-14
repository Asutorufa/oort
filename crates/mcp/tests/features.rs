//! Elicitation, progress, tool list changes, tasks and skills against `oort-mcp-mock`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use oort_agent::{
    CoalescedOutput, ElicitationKind, ElicitationRequest, ElicitationResponse, ToolContext,
    ToolExecutor, UserPrompter,
};
use oort_llm::ToolCall;
use oort_mcp::*;
use serde_json::json;
use tokio_util::sync::CancellationToken;

async fn connect() -> (Arc<McpClient>, McpToolExecutor) {
    let cfg = StdioServerConfig {
        command: env!("CARGO_BIN_EXE_oort-mcp-mock").into(),
        ..Default::default()
    };
    let transport = Arc::new(StdioTransport::spawn("mock", &cfg).unwrap());
    let opts = ClientOptions {
        request_timeout: Duration::from_secs(5),
        ..Default::default()
    };
    let client = Arc::new(McpClient::connect("mock", transport, opts).await.unwrap());
    let ex = McpToolExecutor::new(client.clone()).await.unwrap();
    (client, ex)
}

#[derive(Default)]
struct Answering {
    asked: Mutex<Vec<(String, ElicitationRequest)>>,
}

#[async_trait]
impl UserPrompter for Answering {
    async fn elicit(
        &self,
        call_id: &str,
        request: ElicitationRequest,
        _cancel: &CancellationToken,
    ) -> ElicitationResponse {
        self.asked
            .lock()
            .unwrap()
            .push((call_id.to_string(), request));
        ElicitationResponse::Accept {
            content: Some([("name".to_string(), json!("Ada"))].into()),
        }
    }
}

#[tokio::test]
async fn negotiates_the_new_revision_and_capabilities() {
    let (client, _ex) = connect().await;
    let info = client.server_info();
    assert_eq!(info.protocol_version, PROTOCOL_VERSION);
    assert!(info.tools_list_changed());
    assert!(info.supports_task_tool_calls());
    assert!(info.extension(SKILLS_EXTENSION).is_some());
    let caps = ClientOptions::default().capabilities();
    assert_eq!(caps["elicitation"], json!({ "form": {}, "url": {} }));
    assert!(caps["extensions"][SKILLS_EXTENSION].is_object());
    client.close().await;
}

#[tokio::test]
async fn elicitation_goes_to_the_running_calls_prompter() {
    let (client, ex) = connect().await;
    let prompter = Arc::new(Answering::default());
    let ctx =
        ToolContext::new("call-7", CancellationToken::new()).with_prompter(Some(prompter.clone()));
    let out = ex
        .execute(&ToolCall::new("call-7", "ask", json!({})), ctx)
        .await
        .unwrap();
    assert!(!out.is_error, "{}", out.content);
    assert!(
        out.content.contains(r#""action":"accept""#),
        "{}",
        out.content
    );
    assert!(out.content.contains("Ada"), "{}", out.content);
    let asked = prompter.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].0, "call-7");
    assert_eq!(asked[0].1.source, "mock");
    assert_eq!(asked[0].1.message, "Your name?");
    assert!(matches!(asked[0].1.kind, ElicitationKind::Form { .. }));

    // Without a prompter the question is declined.
    let out = ex
        .execute(
            &ToolCall::new("c2", "ask", json!({})),
            ToolContext::new("c2", CancellationToken::new()),
        )
        .await
        .unwrap();
    assert!(
        out.content.contains(r#""action":"decline""#),
        "{}",
        out.content
    );
    client.close().await;
}

#[tokio::test]
async fn progress_is_streamed_as_tool_output() {
    let (client, ex) = connect().await;
    let seen = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let sink = seen.clone();
    let output = CoalescedOutput::new(move |stream, delta| {
        sink.lock()
            .unwrap()
            .push((stream.to_string(), delta.to_string()));
    });
    let ctx = ToolContext::new("p", CancellationToken::new()).with_output(output.sink());
    let out = ex
        .execute(&ToolCall::new("p", "progress", json!({})), ctx)
        .await
        .unwrap();
    assert_eq!(out.content, "done");
    // Notifications are read before the response on the same pipe.
    output.flush();
    let text: String = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|(s, _)| s == "progress")
        .map(|(_, d)| d.clone())
        .collect();
    assert!(text.contains("step (1/3)"), "{text:?}");
    assert!(text.contains("step (3/3)"), "{text:?}");
    client.close().await;
}

#[tokio::test]
async fn tool_list_changes_refresh_the_catalog() {
    let (client, ex) = connect().await;
    assert_eq!(ex.generation(), 0);
    assert!(!ex.tools().iter().any(|t| t.definition().name == "extra"));
    ex.execute(
        &ToolCall::new("g", "grow", json!({})),
        ToolContext::new("g", CancellationToken::new()),
    )
    .await
    .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while ex.generation() == 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(ex.generation(), 1);
    assert!(ex.tools().iter().any(|t| t.definition().name == "extra"));
    client.close().await;
}

#[tokio::test]
async fn task_tools_run_as_tasks() {
    let (client, ex) = connect().await;
    let lines = Arc::new(Mutex::new(String::new()));
    let sink = lines.clone();
    let output = CoalescedOutput::new(move |_, delta| sink.lock().unwrap().push_str(delta));
    let ctx = ToolContext::new("t", CancellationToken::new()).with_output(output.sink());
    let out = ex
        .execute(&ToolCall::new("t", "long_task", json!({})), ctx)
        .await
        .unwrap();
    assert_eq!(out.content, "task finished");
    output.flush();
    assert!(lines.lock().unwrap().contains("task working"), "{lines:?}");
    client.close().await;
}

#[tokio::test]
async fn cancelling_a_task_call_cancels_the_task() {
    let (client, _ex) = connect().await;
    let cancel = CancellationToken::new();
    let c = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        c.cancel();
    });
    let r = client
        .call_tool_in("long_task", json!({}), &cancel, CallContext::default())
        .await;
    assert!(matches!(r, Err(McpError::Cancelled)), "{r:?}");
    client.close().await;
}

#[tokio::test]
async fn skills_are_listed_and_verified() {
    let (client, _ex) = connect().await;
    assert!(client.supports_skills());
    let skills = client.list_skills().await.unwrap();
    assert_eq!(skills.len(), 1);
    let s = &skills[0];
    assert_eq!(s.name(), "greet");
    assert_eq!(s.description(), "Greets people warmly");
    let loaded = client.load_skill(s).await.unwrap();
    assert!(loaded.text.contains("Say hello by name."));
    assert_eq!(Some(loaded.fingerprint.clone()), s.fingerprint());
    assert_eq!(client.get_skill(&s.uri).await.unwrap(), *s);

    // A tampered entry fails verification.
    let mut bad = s.clone();
    if let SkillResources::Listed(files) = &mut bad.resources {
        files[0].digest = format!("sha256:{}", "0".repeat(64));
    }
    assert!(matches!(
        client.load_skill(&bad).await,
        Err(McpError::Decode(m)) if m.contains("digest")
    ));
    client.close().await;
}
