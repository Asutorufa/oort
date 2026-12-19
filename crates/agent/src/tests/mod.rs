//! Scenario tests for the agent loop using scripted mocks.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use oort_llm::{ChatRequest, ContentPart, Message, PromptCacheConfig, Role, ToolResult};
use tokio::sync::{Barrier, Notify, mpsc};
use tokio::task::JoinHandle;

use crate::testing::{Behavior, Gate, MockModel, MockTool, MockTurn, executor};
use crate::*;

pub(super) const SYSTEM: &str = "You are a careful coding agent.";

// ----- helpers ---------------------------------------------------------------------------

pub(super) fn cached_context() -> DefaultContextManager {
    DefaultContextManager::new(RequestParams {
        model: Some("mock-model".into()),
        max_tokens: Some(1024),
        prompt_cache: Some(PromptCacheConfig::enabled().with_key("session-1")),
        ..Default::default()
    })
}

pub(super) fn build(model: Arc<dyn ModelClient>, tools: &[Arc<MockTool>]) -> AgentBuilder {
    Agent::builder(model, executor(tools)).context_manager(Arc::new(cached_context()))
}

pub(super) fn spawn_loop(
    agent: Arc<Agent>,
    mut state: AgentState,
    mut inbox: Inbox,
) -> JoinHandle<(AgentState, Result<(), AgentError>)> {
    tokio::spawn(async move {
        let r = agent.run_loop(&mut state, &mut inbox).await;
        (state, r)
    })
}

pub(super) async fn join(
    h: JoinHandle<(AgentState, Result<(), AgentError>)>,
) -> (AgentState, Result<(), AgentError>) {
    tokio::time::timeout(Duration::from_secs(5), h)
        .await
        .expect("loop did not finish in time")
        .unwrap()
}

pub(super) fn drain(rx: &mut mpsc::Receiver<AgentEvent>) -> Vec<AgentEvent> {
    let mut out = Vec::new();
    while let Ok(e) = rx.try_recv() {
        out.push(e);
    }
    out
}

pub(super) async fn wait_for(rx: &mut mpsc::Receiver<AgentEvent>, want: fn(&AgentEvent) -> bool) {
    let fut = async {
        while let Some(e) = rx.recv().await {
            if want(&e) {
                return;
            }
        }
        panic!("event stream ended");
    };
    tokio::time::timeout(Duration::from_secs(5), fut)
        .await
        .expect("event not observed");
}

pub(super) fn results(msg: &Message) -> Vec<&ToolResult> {
    msg.content
        .iter()
        .filter_map(|p| match p {
            ContentPart::ToolResult(r) => Some(r),
            _ => None,
        })
        .collect()
}

pub(super) fn call_ids(msg: &Message) -> Vec<&str> {
    msg.content
        .iter()
        .filter_map(|p| match p {
            ContentPart::ToolCall(c) => Some(c.id.as_str()),
            _ => None,
        })
        .collect()
}

/// Every ToolCall is answered by ToolResults before any other message, and vice versa.
pub(super) fn assert_protocol_valid(messages: &[Message]) {
    let mut open: Vec<String> = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        if m.role == Role::Tool {
            for r in results(m) {
                let pos = open
                    .iter()
                    .position(|id| *id == r.tool_call_id)
                    .unwrap_or_else(|| panic!("orphan tool result {} at {i}", r.tool_call_id));
                open.remove(pos);
            }
        } else {
            assert!(
                open.is_empty(),
                "message {i} interleaves unresolved calls {open:?}"
            );
            open.extend(call_ids(m).into_iter().map(String::from));
        }
    }
    assert!(open.is_empty(), "unresolved calls at end: {open:?}");
}

/// `next` must be a strict byte-level extension of `prev`.
pub(super) fn assert_prefix_stable(prev: &ChatRequest, next: &ChatRequest) {
    let bytes = |v: &dyn erased::Ser| v.to_bytes();
    assert_eq!(bytes(&prev.system), bytes(&next.system), "system changed");
    assert_eq!(bytes(&prev.tools), bytes(&next.tools), "tools changed");
    assert!(next.messages.len() > prev.messages.len());
    for (i, (a, b)) in prev.messages.iter().zip(&next.messages).enumerate() {
        assert_eq!(bytes(a), bytes(b), "message {i} was rewritten");
    }
    // Whole request (minus moving cache markers) is a prefix extension.
    let mut a = prev.clone();
    let mut b = next.clone();
    a.cache_breakpoints.clear();
    b.cache_breakpoints.clear();
    b.messages.truncate(a.messages.len());
    assert_eq!(bytes(&a), bytes(&b), "request parameters changed");
}

mod erased {
    pub trait Ser {
        fn to_bytes(&self) -> Vec<u8>;
    }
    impl<T: serde::Serialize> Ser for T {
        fn to_bytes(&self) -> Vec<u8> {
            serde_json::to_vec(self).unwrap()
        }
    }
}

// ----- 1. multi-turn tool calling --------------------------------------------------------

#[tokio::test]
pub(super) async fn multi_turn_tool_calling_loop() {
    let read = MockTool::new("read_file", true, Behavior::Ok("contents".into()));
    let write = MockTool::new("write_file", false, Behavior::Ok("written".into()));
    let model = MockModel::new(vec![
        MockTurn::tools(&[("c1", "read_file", r#"{"path":"a.rs"}"#)], 100),
        MockTurn::tools(
            &[("c2", "write_file", r#"{"path":"a.rs","content":"x"}"#)],
            150,
        ),
        MockTurn::text("All done.", 200),
    ]);
    let agent = build(model.clone(), &[read.clone(), write.clone()])
        .build()
        .unwrap();
    let mut state = agent.new_state(SYSTEM, vec![Message::user("Fix a.rs")]);

    agent
        .run_loop(&mut state, &mut Inbox::detached())
        .await
        .unwrap();

    let roles: Vec<Role> = state.messages().iter().map(|m| m.role).collect();
    use Role::*;
    assert_eq!(roles, [User, Assistant, Tool, Assistant, Tool, Assistant]);
    assert_eq!(state.phase, Phase::Idle);
    assert_eq!(state.turn, 3);
    assert_eq!(state.usage.llm_calls, 3);
    assert_eq!((read.runs(), write.runs()), (1, 1));
    assert!(
        results(&state.messages()[2])[0]
            .content
            .starts_with("contents")
    );
    assert_eq!(
        results(&state.messages()[4])[0].name.as_deref(),
        Some("write_file")
    );
    assert_eq!(state.messages()[5].text(), "All done.");
    assert_protocol_valid(state.messages());
    assert_eq!(model.requests().len(), 3);
}

#[tokio::test]
pub(super) async fn read_only_tools_run_concurrently() {
    let barrier = Arc::new(Barrier::new(2));
    let a = MockTool::new("grep_a", true, Behavior::Barrier(barrier.clone()));
    let b = MockTool::new("grep_b", true, Behavior::Barrier(barrier));
    let model = MockModel::new(vec![
        MockTurn::tools(&[("c1", "grep_a", "{}"), ("c2", "grep_b", "{}")], 10),
        MockTurn::text("ok", 10),
    ]);
    let agent = build(model, &[a, b]).build().unwrap();
    let mut state = agent.new_state(SYSTEM, vec![Message::user("search")]);
    agent
        .run_loop(&mut state, &mut Inbox::detached())
        .await
        .unwrap();

    // Sequential execution would deadlock on the barrier and time out into an error.
    for (m, id) in state.messages()[2..4].iter().zip(["c1", "c2"]) {
        let r = results(m)[0];
        assert_eq!(r.tool_call_id, id, "results keep call order");
        assert!(!r.is_error, "{}", r.content);
    }
}

// ----- 2. prefix stability ---------------------------------------------------------------

#[tokio::test]
pub(super) async fn request_prefix_is_byte_stable_across_turns() {
    // Registered out of order: the frozen catalog must be sorted by name.
    let tools = [
        MockTool::new("zeta_write", false, Behavior::Ok("w".into())),
        MockTool::new("alpha_read", true, Behavior::Ok("r".into())),
        MockTool::new("mid_search", true, Behavior::Ok("s".into())),
    ];
    let model = MockModel::new(vec![
        MockTurn::tools(
            &[("c1", "alpha_read", r#"{"path":"x","content":"y"}"#)],
            100,
        ),
        MockTurn::tools(
            &[("c2", "mid_search", "{}"), ("c3", "alpha_read", "{}")],
            120,
        ),
        MockTurn::tools(
            &[("c4", "zeta_write", r#"{"content":"b","path":"a"}"#)],
            140,
        ),
        MockTurn::text("done", 160),
    ]);
    let agent = build(model.clone(), &tools).build().unwrap();
    let mut state = agent.new_state(SYSTEM, vec![Message::user("go")]);
    agent
        .run_loop(&mut state, &mut Inbox::detached())
        .await
        .unwrap();

    let reqs = model.requests();
    assert_eq!(reqs.len(), 4);
    let names: Vec<&str> = reqs[0].tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["alpha_read", "mid_search", "zeta_write"]);
    for pair in reqs.windows(2) {
        assert_prefix_stable(&pair[0], &pair[1]);
    }

    // Abstract breakpoints: static prefix + previous tail + current tail.
    let last = reqs.last().unwrap();
    let n = last.messages.len();
    let prev_tail = last
        .messages
        .iter()
        .rposition(|m| m.role == Role::Assistant)
        .unwrap()
        - 1;
    assert_eq!(
        last.cache_breakpoints,
        [
            oort_llm::CacheBreakpoint::ToolsAndSystem,
            oort_llm::CacheBreakpoint::AfterMessage { index: prev_tail },
            oort_llm::CacheBreakpoint::AfterMessage { index: n - 1 },
        ]
    );

    // Rebuilding the agent yields byte-identical tool schemas (deterministic serialization).
    let again = build(MockModel::new(vec![]), &tools).build().unwrap();
    assert_eq!(
        serde_json::to_vec(again.tools().definitions()).unwrap(),
        serde_json::to_vec(&reqs[0].tools).unwrap()
    );
}

/// Dynamic info (e.g. a clock) is appended to the tail and never edits the prefix.
#[tokio::test]
pub(super) async fn hook_appended_context_goes_to_tail() {
    struct Clock;
    #[async_trait]
    impl LoopHook for Clock {
        async fn before_llm(&self, ctx: &mut BeforeLlm<'_>) -> HookAction {
            ctx.append_tail(Message::system(format!(
                "<env>turn={}</env>",
                ctx.state.turn
            )));
            HookAction::Continue
        }
    }
    let read = MockTool::new("read", true, Behavior::Ok("r".into()));
    let model = MockModel::new(vec![
        MockTurn::tools(&[("c1", "read", "{}")], 10),
        MockTurn::text("done", 10),
    ]);
    let agent = build(model.clone(), &[read])
        .hook(Arc::new(Clock))
        .build()
        .unwrap();
    let mut state = agent.new_state(SYSTEM, vec![Message::user("go")]);
    agent
        .run_loop(&mut state, &mut Inbox::detached())
        .await
        .unwrap();

    let reqs = model.requests();
    assert_prefix_stable(&reqs[0], &reqs[1]);
    let tail = reqs[1].messages.last().unwrap();
    assert_eq!(
        tail.role,
        Role::User,
        "system notices are demoted to user to keep the system prompt fixed"
    );
    assert_eq!(tail.text(), "<env>turn=1</env>");
    assert_eq!(reqs[1].system.as_deref(), Some(SYSTEM));
}

// ----- 3. steer --------------------------------------------------------------------------

#[tokio::test]
pub(super) async fn steer_during_stream_is_applied_next_turn() {
    let reached = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let model = MockModel::new(vec![
        MockTurn::text("first answer", 10).with_gate(Gate::Pause {
            after: 1,
            reached: reached.clone(),
            release: release.clone(),
        }),
        MockTurn::text("answer with steer", 10),
    ]);
    let (ev_tx, mut ev_rx) = mpsc::channel(1024);
    let agent = Arc::new(build(model.clone(), &[]).events(ev_tx).build().unwrap());
    let state = agent.new_state(SYSTEM, vec![Message::user("question")]);
    let (tx, inbox) = Inbox::channel(8);
    let handle = spawn_loop(agent, state, inbox);

    reached.notified().await;
    tx.send(LoopInput::Steer(Message::user("also consider X")))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    release.notify_one();
    drop(tx);
    let (state, r) = join(handle).await;
    r.unwrap();

    let texts: Vec<String> = state.messages().iter().map(Message::text).collect();
    // The stream was NOT cut: the model's full answer is kept, then the steer, then a new turn
    // (even though the model tried to finish without tool calls).
    assert_eq!(
        texts,
        [
            "question",
            "first answer",
            "also consider X",
            "answer with steer"
        ]
    );
    let reqs = model.requests();
    assert_eq!(reqs[1].messages.last().unwrap().text(), "also consider X");
    assert_prefix_stable(&reqs[0], &reqs[1]);
    let events = drain(&mut ev_rx);
    // It was announced as queued while the stream ran, then applied.
    let queued = events.iter().position(|e| {
        *e == AgentEvent::SteerQueued {
            text: "also consider X".into(),
        }
    });
    let applied = events
        .iter()
        .position(|e| *e == AgentEvent::SteerApplied { count: 1 });
    assert!(queued.unwrap() < applied.unwrap(), "{events:?}");
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::Interrupted { .. }))
    );
}

#[tokio::test]
pub(super) async fn steer_during_tools_waits_for_results() {
    let started = Arc::new(Notify::new());
    let slow = MockTool::new("slow", false, Behavior::Hang(started.clone()));
    let model = MockModel::new(vec![
        MockTurn::tools(&[("c1", "slow", "{}")], 10),
        MockTurn::text("done", 10),
    ]);
    let agent = Arc::new(build(model.clone(), &[slow]).build().unwrap());
    let cancel = agent.session_cancel().clone();
    let state = agent.new_state(SYSTEM, vec![Message::user("go")]);
    let (tx, inbox) = Inbox::channel(8);
    let handle = spawn_loop(agent, state, inbox);

    started.notified().await;
    tx.send(LoopInput::Steer(Message::user("fyi")))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    // The steer must not cancel the tool; it is still running.
    assert!(!handle.is_finished());
    cancel.cancel();
    let (state, r) = join(handle).await;
    assert!(matches!(r, Err(AgentError::Cancelled)));
    // Even on session cancel the history stays protocol-valid; the steer remains queued.
    assert_protocol_valid(state.messages());
    assert_eq!(state.pending_steers.len(), 1);
}

// ----- 4. interrupt ----------------------------------------------------------------------

#[tokio::test]
pub(super) async fn interrupt_during_stream_discards_partial_output() {
    let reached = Arc::new(Notify::new());
    let model = MockModel::new(vec![
        MockTurn::text("partial output that must vanish", 10).with_gate(Gate::Hang {
            after: 1,
            reached: reached.clone(),
        }),
        MockTurn::text("ok, switching to Y", 10),
    ]);
    let (ev_tx, mut ev_rx) = mpsc::channel(1024);
    let agent = Arc::new(build(model.clone(), &[]).events(ev_tx).build().unwrap());
    let state = agent.new_state(SYSTEM, vec![Message::user("do X")]);
    let (tx, inbox) = Inbox::channel(8);
    let handle = spawn_loop(agent, state, inbox);

    reached.notified().await;
    tx.send(LoopInput::Interrupt(Message::user("stop, do Y")))
        .await
        .unwrap();
    drop(tx);
    let (state, r) = join(handle).await;
    r.unwrap();

    let texts: Vec<String> = state.messages().iter().map(Message::text).collect();
    assert_eq!(texts, ["do X", "stop, do Y", "ok, switching to Y"]);
    let reqs = model.requests();
    assert_prefix_stable(&reqs[0], &reqs[1]);
    assert_eq!(reqs[1].messages.len(), 2);
    let events = drain(&mut ev_rx);
    assert!(events.contains(&AgentEvent::Interrupted {
        during: InterruptPoint::LlmStream
    }));
    // Deltas were streamed to the UI, but never committed to history.
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::TextDelta { .. }))
    );
}

#[tokio::test]
pub(super) async fn interrupt_during_multiple_tools_synthesizes_results() {
    let started = Arc::new(Notify::new());
    let t1 = MockTool::new("t1_read", true, Behavior::Ok("one".into()));
    let t2 = MockTool::new("t2_build", false, Behavior::Hang(started.clone()));
    let t3 = MockTool::new("t3_deploy", false, Behavior::Ok("three".into()));
    let model = MockModel::new(vec![
        MockTurn::tools(
            &[
                ("c1", "t1_read", "{}"),
                ("c2", "t2_build", "{}"),
                ("c3", "t3_deploy", "{}"),
            ],
            10,
        ),
        MockTurn::text("acknowledged", 10),
    ]);
    let agent = Arc::new(
        build(model.clone(), &[t1.clone(), t2.clone(), t3.clone()])
            .build()
            .unwrap(),
    );
    let state = agent.new_state(SYSTEM, vec![Message::user("ship it")]);
    let (tx, inbox) = Inbox::channel(8);
    let handle = spawn_loop(agent, state, inbox);

    started.notified().await;
    tx.send(LoopInput::Interrupt(Message::user("wait, don't deploy")))
        .await
        .unwrap();
    drop(tx);
    let (state, r) = join(handle).await;
    r.unwrap();

    let msgs = state.messages();
    assert_eq!(call_ids(&msgs[1]), ["c1", "c2", "c3"]);
    let rs: Vec<&ToolResult> = msgs[2..5].iter().map(|m| results(m)[0]).collect();
    assert_eq!(
        rs.iter()
            .map(|r| r.tool_call_id.as_str())
            .collect::<Vec<_>>(),
        ["c1", "c2", "c3"]
    );
    assert!(!rs[0].is_error, "completed result is kept");
    for r in &rs[1..] {
        assert!(r.is_error);
        assert_eq!(r.content, INTERRUPTED_TOOL_RESULT);
        assert!(r.name.is_some(), "Gemini needs the function name");
    }
    // The user message comes only after every tool_call_id is answered.
    assert_eq!(msgs[5].role, Role::User);
    assert_eq!(msgs[5].text(), "wait, don't deploy");
    assert_eq!(msgs[6].text(), "acknowledged");
    assert_protocol_valid(msgs);
    assert_protocol_valid(&model.requests()[1].messages);
    assert_eq!(
        (t1.runs(), t2.runs(), t3.runs()),
        (1, 1, 0),
        "t3 never started"
    );
}

// ----- 5. approval / resume --------------------------------------------------------------

#[tokio::test]
pub(super) async fn needs_approval_pauses_and_resumes_from_serialized_state() {
    let read = MockTool::new("read", true, Behavior::Ok("r".into()));
    let write = MockTool::new("write", false, Behavior::Ok("w".into()));
    let policy = Arc::new(ApprovalPolicy::default());

    // --- process 1: run until approval is needed, then persist.
    let model1 = MockModel::new(vec![MockTurn::tools(
        &[("c1", "read", "{}"), ("c2", "write", "{}")],
        10,
    )]);
    let agent1 = build(model1, &[read.clone(), write.clone()])
        .hook(policy.clone())
        .build()
        .unwrap();
    let mut state = agent1.new_state(SYSTEM, vec![Message::user("edit")]);
    let mut inbox = Inbox::detached();
    assert_eq!(
        agent1.step(&mut state, &mut inbox).await.unwrap(),
        StepOutcome::Continue
    );
    let outcome = agent1.step(&mut state, &mut inbox).await.unwrap();
    let StepOutcome::NeedsApproval(pending) = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(
        pending.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        ["c2"]
    );
    assert!(matches!(state.phase, Phase::AwaitingApproval { .. }));
    assert_eq!(
        (read.runs(), write.runs()),
        (0, 0),
        "nothing runs while paused"
    );
    let saved = serde_json::to_string(&state).unwrap();
    drop((agent1, state));

    // --- process 2: restore and approve.
    let model2 = MockModel::new(vec![MockTurn::text("edited", 10)]);
    let agent2 = Arc::new(
        build(model2.clone(), &[read.clone(), write.clone()])
            .hook(policy)
            .build()
            .unwrap(),
    );
    let restored: AgentState = serde_json::from_str(&saved).unwrap();
    let (tx, inbox) = Inbox::channel(8);
    let handle = spawn_loop(agent2, restored, inbox);
    tx.send(LoopInput::Approval {
        call_id: "c2".into(),
        decision: ApprovalDecision::Approve,
    })
    .await
    .unwrap();
    drop(tx);
    let (state, r) = join(handle).await;
    r.unwrap();

    assert_eq!((read.runs(), write.runs()), (1, 1));
    assert_eq!(state.messages().last().unwrap().text(), "edited");
    assert_eq!(state.phase, Phase::Idle);
    assert_protocol_valid(state.messages());
    assert_eq!(model2.requests()[0].messages.len(), 4);
}

#[tokio::test]
pub(super) async fn denied_approval_becomes_error_result_and_catalog_is_checked() {
    let write = MockTool::new("write", false, Behavior::Ok("w".into()));
    let model = MockModel::new(vec![
        MockTurn::tools(&[("c1", "write", "{}")], 10),
        MockTurn::text("fine", 10),
    ]);
    let agent = build(model, std::slice::from_ref(&write))
        .hook(Arc::new(ApprovalPolicy::default()))
        .build()
        .unwrap();
    let mut state = agent.new_state(SYSTEM, vec![Message::user("edit")]);
    let (tx, mut inbox) = Inbox::channel(8);
    agent.step(&mut state, &mut inbox).await.unwrap();
    assert!(matches!(
        agent.step(&mut state, &mut inbox).await.unwrap(),
        StepOutcome::NeedsApproval(_)
    ));
    tx.send(LoopInput::Approval {
        call_id: "c1".into(),
        decision: ApprovalDecision::Deny {
            reason: "too risky".into(),
        },
    })
    .await
    .unwrap();
    drop(tx);
    agent.run_loop(&mut state, &mut inbox).await.unwrap();
    assert_eq!(write.runs(), 0);
    let r = results(&state.messages()[2])[0];
    assert!(r.is_error && r.content.contains("too risky"));

    // Resuming with a different tool catalog is refused (it would break the cached prefix).
    let other = build(
        MockModel::new(vec![]),
        &[MockTool::new("other", true, Behavior::Ok("".into()))],
    )
    .build()
    .unwrap();
    assert!(matches!(
        other.step(&mut state, &mut Inbox::detached()).await,
        Err(AgentError::ToolCatalogMismatch(_))
    ));
}

// ----- 6. compaction ---------------------------------------------------------------------

mod approval_and_budget;

// ----- calls being written ------------------------------------------------------------------

#[tokio::test]
pub(super) async fn plain_calls_send_a_light_draft_not_their_arguments() {
    let write = MockTool::new("write_file", false, Behavior::Ok("written".into()));
    let widget = MockTool::new("render_widget", true, Behavior::Ok("shown".into()));
    let big = "x".repeat(20_000);
    let model = MockModel::new(vec![
        MockTurn::tools(
            &[
                (
                    "c1",
                    "write_file",
                    &format!(r#"{{"path":"a.rs","content":"{big}"}}"#),
                ),
                ("c2", "render_widget", r#"{"widget_type":"chart"}"#),
            ],
            10,
        ),
        MockTurn::text("ok", 10),
    ]);
    let (tx, mut rx) = mpsc::channel(1024);
    let agent = build(model, &[write, widget])
        .stream_tool_arguments(["render_widget"])
        .events(tx)
        .build()
        .unwrap();
    let mut state = agent.new_state(SYSTEM, vec![Message::user("go")]);
    agent
        .run_loop(&mut state, &mut Inbox::detached())
        .await
        .unwrap();
    let events = drain(&mut rx);

    let drafts: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ToolCallDraft {
                call_id,
                name,
                target,
                args_bytes,
                ..
            } => Some((
                call_id.as_str(),
                name.as_str(),
                target.as_ref().map(|t| t.1.as_str()),
                *args_bytes,
            )),
            _ => None,
        })
        .collect();
    // One at the start, one once the target is known; none for the streamed UI tool.
    assert_eq!(drafts[0], ("c1", "write_file", None, 0));
    assert!(drafts.iter().any(|d| d.2 == Some("a.rs")));
    assert!(drafts.iter().all(|d| d.0 == "c1"), "{drafts:?}");
    // The plain call's argument text never travels as deltas, and the drafts stay tiny.
    let relayed: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ToolArgsDelta { call_id, delta, .. } => {
                Some((call_id.as_str(), delta.len()))
            }
            _ => None,
        })
        .collect();
    assert!(relayed.iter().all(|(id, _)| *id == "c2"), "{relayed:?}");
    assert!(!relayed.is_empty());
    let draft_bytes: usize = events
        .iter()
        .filter(|e| matches!(e, AgentEvent::ToolCallDraft { .. }))
        .map(|e| serde_json::to_string(e).unwrap().len())
        .sum();
    assert!(draft_bytes < 500, "{draft_bytes}");
}
