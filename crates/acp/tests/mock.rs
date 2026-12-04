//! End-to-end tests against the scripted `oort-acp-mock` agent.

use std::time::Duration;

use oort_acp::protocol::{
    ContentBlock, PermissionChoice, SessionUpdate, StopReason, ToolCallStatus, content_text,
    pick_option, text_block,
};
use oort_acp::{AcpEvent, ProcessSpec, TransportSpec, connect};

fn mock() -> TransportSpec {
    TransportSpec::Process(ProcessSpec {
        command: env!("CARGO_BIN_EXE_oort-acp-mock").into(),
        inherit_env: true,
        ..Default::default()
    })
}

fn text(s: &str) -> Vec<ContentBlock> {
    vec![text_block(s)]
}

#[tokio::test]
async fn initialize_new_session_and_prompt() {
    let mut c = connect(&mock(), Duration::from_secs(10)).await.unwrap();
    assert!(c.init.agent_capabilities.load_session);
    assert!(c.init.agent_capabilities.prompt_capabilities.image);
    assert_eq!(c.init.agent_info.as_ref().unwrap().name, "oort-acp-mock");

    let s = c.client.new_session("/tmp", vec![]).await.unwrap();
    assert_eq!(s.modes.as_ref().unwrap().available_modes.len(), 3);

    let client = c.client.clone();
    let sid = s.session_id.0.to_string();
    let turn = tokio::spawn(async move { client.prompt(&sid, text("hello plan tool")).await });
    let mut answer = String::new();
    let mut saw = (false, false, false);
    loop {
        tokio::select! {
            Some(ev) = c.events.recv() => match ev {
                AcpEvent::Update(n) => match n.update {
                    SessionUpdate::AgentMessageChunk(ch) => answer.push_str(&content_text(&ch.content).unwrap()),
                    SessionUpdate::AgentThoughtChunk(_) => saw.0 = true,
                    SessionUpdate::Plan(p) => { saw.1 = p.entries.len() == 3 }
                    SessionUpdate::ToolCallUpdate(u)
                        if u.fields.status == Some(ToolCallStatus::Completed) => saw.2 = true,
                    _ => {}
                },
                AcpEvent::Permission(_) => panic!("unexpected permission request"),
                AcpEvent::Elicitation(_) | AcpEvent::ElicitationComplete(_) => panic!("unexpected elicitation"),
                AcpEvent::TerminalCreate(_) | AcpEvent::TerminalOutput(_) | AcpEvent::TerminalWaitForExit(_) | AcpEvent::TerminalKill(_) | AcpEvent::TerminalRelease(_) => panic!("unexpected terminal request"),
                AcpEvent::FsRead(_) | AcpEvent::FsWrite(_) => panic!("unexpected fs request"),
            },
            _ = async { while !turn.is_finished() { tokio::time::sleep(Duration::from_millis(10)).await } } => break,
        }
    }
    // Updates sent before the response may still be on their way: drain until quiet.
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(300), c.events.recv()).await
    {
        if let AcpEvent::Update(n) = ev {
            match n.update {
                SessionUpdate::AgentMessageChunk(ch) => {
                    answer.push_str(&content_text(&ch.content).unwrap())
                }
                SessionUpdate::AgentThoughtChunk(_) => saw.0 = true,
                SessionUpdate::Plan(p) => saw.1 = p.entries.len() == 3,
                SessionUpdate::ToolCallUpdate(u)
                    if u.fields.status == Some(ToolCallStatus::Completed) =>
                {
                    saw.2 = true
                }
                _ => {}
            }
        }
    }
    let stop = turn.await.unwrap().unwrap();
    assert_eq!(stop.stop_reason, StopReason::EndTurn);
    assert_eq!(saw, (true, true, true));
    assert!(answer.ends_with("Echo: hello plan tool"), "{answer}");
    c.client.shutdown().await;
    assert!(c.client.is_closed());
}

#[tokio::test]
async fn permission_round_trip_and_cancel() {
    let mut c = connect(&mock(), Duration::from_secs(10)).await.unwrap();
    let s = c.client.new_session("/tmp", vec![]).await.unwrap();
    let client = c.client.clone();
    let sid = s.session_id.0.to_string();
    let turn = tokio::spawn(async move { client.prompt(&sid, text("permission please")).await });
    let mut outcome = None;
    while outcome.is_none() {
        match c.events.recv().await.unwrap() {
            AcpEvent::Permission(p) => {
                assert_eq!(&*p.request.tool_call.tool_call_id.0, "call_exec");
                let choice = pick_option(&p.request.options, PermissionChoice::AllowAlways);
                p.respond(choice);
            }
            AcpEvent::Update(n) => {
                if let SessionUpdate::ToolCallUpdate(u) = n.update
                    && matches!(
                        u.fields.status,
                        Some(ToolCallStatus::Completed | ToolCallStatus::Failed)
                    )
                {
                    outcome = u.fields.status;
                }
            }
            AcpEvent::Elicitation(_)
            | AcpEvent::ElicitationComplete(_)
            | AcpEvent::TerminalCreate(_)
            | AcpEvent::TerminalOutput(_)
            | AcpEvent::TerminalWaitForExit(_)
            | AcpEvent::TerminalKill(_)
            | AcpEvent::TerminalRelease(_)
            | AcpEvent::FsRead(_)
            | AcpEvent::FsWrite(_) => {}
        }
    }
    assert_eq!(outcome, Some(ToolCallStatus::Completed));
    assert_eq!(
        turn.await.unwrap().unwrap().stop_reason,
        StopReason::EndTurn
    );

    // A slow turn stops on session/cancel.
    let client = c.client.clone();
    let sid = s.session_id.0.to_string();
    let turn = tokio::spawn(async move { client.prompt(&sid, text("slow")).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    c.client.cancel(&s.session_id.0).await.unwrap();
    let stop = tokio::time::timeout(Duration::from_secs(5), turn)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(stop.stop_reason, StopReason::Cancelled);
    c.client.shutdown().await;
}

#[tokio::test]
async fn missing_command_and_rpc_errors() {
    let bad = TransportSpec::Process(ProcessSpec {
        command: "/nonexistent/acp-agent".into(),
        ..Default::default()
    });
    assert!(connect(&bad, Duration::from_secs(2)).await.is_err());

    let c = connect(&mock(), Duration::from_secs(10)).await.unwrap();
    let s = c.client.new_session("/tmp", vec![]).await.unwrap();
    let err = c
        .client
        .prompt(&s.session_id.0, text("please fail"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("mock failure"), "{err}");
    c.client.set_mode(&s.session_id.0, "plan").await.unwrap();
    c.client.shutdown().await;
}
