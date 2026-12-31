use std::sync::Arc;

use async_trait::async_trait;
use oort_llm::{Message, StreamEvent};
use tokio::sync::mpsc;

use super::*;
use crate::testing::{Behavior, FailingModel, MockModel, MockTool, MockTurn, executor};

#[tokio::test]
async fn epoch_compaction_on_threshold() {
    let read = MockTool::new("read", true, Behavior::Ok("r".into()));
    let model = MockModel::new(vec![
        MockTurn::tools(&[("c1", "read", "{}")], 100),
        MockTurn::tools(&[("c2", "read", "{}")], 300),
        MockTurn::tools(&[("c3", "read", "{}")], 900), // crosses 80% of 1000
        MockTurn::tools(&[("c4", "read", "{}")], 200),
        MockTurn::tools(&[("c5", "read", "{}")], 250),
        MockTurn::text("done", 260),
    ]);
    let mut policy = CompactionPolicy::new(1000);
    policy.keep_recent_messages = 2;
    let (ev_tx, mut ev_rx) = mpsc::channel(1024);
    let agent = build(model.clone(), &[read])
        .context_manager(Arc::new(cached_context().with_compaction(policy)))
        .compactor(Arc::new(RuleBasedCompactor {
            max_chars_per_message: 40,
        }))
        .events(ev_tx)
        .build()
        .unwrap();
    let mut state = agent.new_state(SYSTEM, vec![Message::user("long task")]);
    agent
        .run_loop(&mut state, &mut Inbox::detached())
        .await
        .unwrap();

    // Exactly one epoch, cut at a turn boundary (before assistant c3, all earlier calls resolved).
    assert_eq!(state.checkpoints().len(), 1);
    let cp = &state.checkpoints()[0];
    assert_eq!(cp.up_to_index, 5);
    assert_eq!(call_ids(&state.messages()[5]), ["c3"]);
    assert!(compact::is_turn_boundary(state.messages(), cp.up_to_index));
    let compacted = drain(&mut ev_rx)
        .into_iter()
        .filter(|e| matches!(e, AgentEvent::Compacted { .. }))
        .count();
    assert_eq!(compacted, 1);

    // Raw history is untouched (append-only): the pre-compaction request is still its prefix.
    let reqs = model.requests();
    assert_eq!(reqs.len(), 6);
    assert_eq!(state.messages().len(), 1 + 5 * 2 + 1);
    assert_eq!(
        &state.messages()[..reqs[2].messages.len()],
        reqs[2].messages.as_slice()
    );
    assert_eq!(state.messages()[0].text(), "long task");

    // Old epoch: stable prefix.
    assert_prefix_stable(&reqs[0], &reqs[1]);
    assert_prefix_stable(&reqs[1], &reqs[2]);
    // New epoch: [summary, messages[5..]], no orphaned tool pairs, stable afterwards.
    assert_eq!(reqs[3].messages[0], cp.summary_message);
    assert!(cp.summary_message.text().contains("long task"));
    assert_eq!(&reqs[3].messages[1..], &state.messages()[5..7]);
    for r in &reqs {
        assert_protocol_valid(&r.messages);
    }
    assert_prefix_stable(&reqs[3], &reqs[4]);
    assert_prefix_stable(&reqs[4], &reqs[5]);
    // System + tools survive the epoch change, so that part of the cache still hits.
    for r in &reqs[1..] {
        assert_eq!(r.system, reqs[0].system);
        assert_eq!(
            serde_json::to_vec(&r.tools).unwrap(),
            serde_json::to_vec(&reqs[0].tools).unwrap()
        );
    }
}

#[tokio::test]
async fn manual_compaction_via_loop_input() {
    let model = MockModel::new(vec![
        MockTurn::text("first reply", 10),
        MockTurn::text("second reply", 10),
    ]);
    let (ev_tx, mut ev_rx) = mpsc::channel(1024);
    let agent = Arc::new(
        build(model.clone(), &[])
            .compactor(Arc::new(RuleBasedCompactor {
                max_chars_per_message: 100,
            }))
            .events(ev_tx)
            .build()
            .unwrap(),
    );
    let state = agent.new_state(SYSTEM, vec![Message::user("hello")]);
    let (tx, inbox) = Inbox::channel(8);
    let handle = spawn_loop(agent, state, inbox);

    // Compaction needs history: wait for the first turn to complete.
    wait_for(&mut ev_rx, |e| matches!(e, AgentEvent::Completed)).await;
    tx.send(LoopInput::Compact).await.unwrap();
    wait_for(&mut ev_rx, |e| matches!(e, AgentEvent::CompactionStarted)).await;
    wait_for(&mut ev_rx, |e| matches!(e, AgentEvent::Compacted { .. })).await;
    // Nothing older is left: the request says so instead of doing nothing silently.
    tx.send(LoopInput::Compact).await.unwrap();
    wait_for(&mut ev_rx, |e| matches!(e, AgentEvent::CompactionSkipped)).await;
    tx.send(LoopInput::Steer(Message::user("continue")))
        .await
        .unwrap();
    drop(tx);
    let (state, r) = join(handle).await;
    r.unwrap();

    assert_eq!(state.checkpoints().len(), 1);
    let cp = &state.checkpoints()[0];
    assert_eq!(cp.up_to_index, 1);
    let reqs = model.requests();
    assert_eq!(reqs[1].messages[0], cp.summary_message);
    assert!(cp.summary_message.text().contains("hello"));
    assert_eq!(
        reqs[1].messages[1..]
            .iter()
            .map(Message::text)
            .collect::<Vec<_>>(),
        ["first reply", "continue"]
    );
    assert_eq!(state.messages().len(), 4, "raw history keeps everything");
}

#[tokio::test]
async fn compaction_streams_a_preview_apart_from_the_answer() {
    let mut summary = MockTurn::text("", 10);
    summary.events = vec![
        StreamEvent::ThinkingDelta("let me ".into()),
        StreamEvent::ThinkingDelta("see".into()),
        StreamEvent::TextDelta("goal: ".into()),
        StreamEvent::TextDelta("hello".into()),
        StreamEvent::Done { stop_reason: None },
    ];
    let model = MockModel::new(vec![MockTurn::text("first reply", 10)]);
    let (ev_tx, mut ev_rx) = mpsc::channel(1024);
    let agent = Arc::new(
        build(model, &[])
            .compactor(Arc::new(LlmCompactor::new(MockModel::new(vec![summary]))))
            .events(ev_tx)
            .build()
            .unwrap(),
    );
    let state = agent.new_state(SYSTEM, vec![Message::user("hello")]);
    let (tx, inbox) = Inbox::channel(8);
    let handle = spawn_loop(agent, state, inbox);
    wait_for(&mut ev_rx, |e| matches!(e, AgentEvent::Completed)).await;
    tx.send(LoopInput::Compact).await.unwrap();
    wait_for(&mut ev_rx, |e| matches!(e, AgentEvent::CompactionStarted)).await;

    let (mut thinking, mut text, mut batches) = (String::new(), String::new(), 0);
    loop {
        match ev_rx.recv().await.unwrap() {
            AgentEvent::CompactionDelta { kind, delta } => {
                batches += 1;
                match kind {
                    CompactionDeltaKind::Thinking => thinking.push_str(&delta),
                    CompactionDeltaKind::Text => text.push_str(&delta),
                }
            }
            AgentEvent::Compacted { .. } => break,
            AgentEvent::TextDelta { .. } | AgentEvent::ThinkingDelta { .. } => {
                panic!("the summary leaked into the answer")
            }
            _ => {}
        }
    }
    // Everything arrived before `Compacted`, joined per kind.
    assert_eq!(
        (thinking.as_str(), text.as_str()),
        ("let me see", "goal: hello")
    );
    assert!(batches < 4, "{batches} batches");

    drop(tx);
    let (state, r) = join(handle).await;
    r.unwrap();
    let cp = &state.checkpoints()[0];
    assert!(cp.summary_message.text().contains("goal: hello"));
    assert!(!cp.summary_message.text().contains("let me see"));
}

// ----- 7. error classification & hooks ---------------------------------------------------

#[tokio::test]
async fn tool_failures_are_fed_back_not_fatal() {
    let bad = MockTool::new("bad", false, Behavior::Fail("file not found: x".into()));
    let good = MockTool::new("good", false, Behavior::Ok("g".into()));
    let model = MockModel::new(vec![
        MockTurn::tools(
            &[
                ("c1", "bad", "{}"),
                ("c2", "good", "{not json"),
                ("c3", "missing", "{}"),
            ],
            10,
        ),
        MockTurn::text("recovered", 10),
    ]);
    let agent = build(model, &[bad, good.clone()]).build().unwrap();
    let mut state = agent.new_state(SYSTEM, vec![Message::user("go")]);
    agent
        .run_loop(&mut state, &mut Inbox::detached())
        .await
        .unwrap();

    let rs: Vec<&ToolResult> = state.messages()[2..5]
        .iter()
        .map(|m| results(m)[0])
        .collect();
    assert!(rs.iter().all(|r| r.is_error));
    assert!(rs[0].content.contains("file not found"));
    assert!(rs[1].content.contains("Invalid JSON"));
    assert!(rs[2].content.contains("unknown tool"));
    assert_eq!(good.runs(), 0, "invalid arguments are never executed");
    assert_eq!(state.messages().last().unwrap().text(), "recovered");
    assert_protocol_valid(state.messages());
}

#[tokio::test]
async fn infrastructure_errors_propagate() {
    let agent = Agent::builder(Arc::new(FailingModel), executor(&[]))
        .build()
        .unwrap();
    let mut state = agent.new_state(SYSTEM, vec![Message::user("hi")]);
    let err = agent
        .run_loop(&mut state, &mut Inbox::detached())
        .await
        .unwrap_err();
    assert!(matches!(err, AgentError::Llm(ref e) if e.status_code() == Some(401)));
    assert_eq!(state.phase, Phase::Ready, "state stays resumable");
    assert_eq!(state.messages().len(), 1);
}

#[tokio::test]
async fn max_turns_and_budget_hooks_halt() {
    let read = MockTool::new("read", true, Behavior::Ok("r".into()));
    let script = || {
        MockModel::new(vec![
            MockTurn::tools(&[("c1", "read", "{}")], 500),
            MockTurn::tools(&[("c2", "read", "{}")], 500),
        ])
    };
    let agent = build(script(), std::slice::from_ref(&read))
        .hook(Arc::new(MaxTurns(1)))
        .build()
        .unwrap();
    let mut state = agent.new_state(SYSTEM, vec![Message::user("go")]);
    agent
        .run_loop(&mut state, &mut Inbox::detached())
        .await
        .unwrap();
    assert!(matches!(&state.phase, Phase::Halted { reason } if reason.contains("max turns")));
    assert_eq!(state.turn, 1);
    assert_protocol_valid(state.messages());

    let agent = build(script(), &[read])
        .hook(Arc::new(TokenBudget {
            max_total_tokens: 400,
        }))
        .build()
        .unwrap();
    let mut state = agent.new_state(SYSTEM, vec![Message::user("go")]);
    agent
        .run_loop(&mut state, &mut Inbox::detached())
        .await
        .unwrap();
    assert!(matches!(&state.phase, Phase::Halted { reason } if reason.contains("budget")));
    // Halting after a tool-call response still answers every call.
    assert_protocol_valid(state.messages());
}

#[tokio::test]
async fn pinned_catalog_survives_live_changes() {
    // Session started with {grep, write}; the live server now has {grep, new_tool}.
    let grep = MockTool::new("grep", true, Behavior::Ok("hit".into()));
    let write = MockTool::new("write", false, Behavior::Ok("w".into()));
    let pinned = FrozenToolset::freeze(executor(&[grep.clone(), write]).as_ref()).unwrap();
    let new_tool = MockTool::new("new_tool", true, Behavior::Ok("n".into()));
    let live = executor(&[grep.clone(), new_tool]);
    let ex = Arc::new(PinnedToolExecutor::new(pinned.definitions(), live));
    assert_eq!(ex.missing(), ["write"]);

    let model = MockModel::new(vec![
        MockTurn::tools(&[("c1", "grep", "{}"), ("c2", "write", "{}")], 10),
        MockTurn::text("ok", 10),
    ]);
    let agent = Agent::builder(model.clone(), ex)
        .context_manager(Arc::new(cached_context()))
        .build()
        .unwrap();
    let mut state = AgentState::with_tools(SYSTEM, vec![Message::user("go")], &pinned);
    agent
        .run_loop(&mut state, &mut Inbox::detached())
        .await
        .unwrap();

    // The model saw exactly the pinned catalog; the vanished tool answered with an error.
    let req = &model.requests.lock().unwrap()[0];
    let names: Vec<&str> = req.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["grep", "write"]);
    assert!(!results(&state.messages()[2])[0].is_error);
    let gone = results(&state.messages()[3])[0];
    assert!(
        gone.is_error && gone.content.contains("no longer available"),
        "{}",
        gone.content
    );
    assert_eq!(state.phase, Phase::Idle);
}

#[tokio::test]
async fn llm_calls_report_timing_and_request_summary() {
    let model = MockModel::new(vec![MockTurn::text("one", 10), MockTurn::text("two", 20)]);
    let (ev_tx, mut ev_rx) = mpsc::channel(64);
    let agent = build(model, &[]).events(ev_tx).build().unwrap();
    let mut state = agent.new_state(SYSTEM, vec![Message::user("a")]);
    agent
        .step(&mut state, &mut Inbox::detached())
        .await
        .unwrap();
    state.push_message(Message::user("b"));
    state.phase = Phase::Ready;
    agent
        .step(&mut state, &mut Inbox::detached())
        .await
        .unwrap();
    drop(agent);

    let mut stats = Vec::new();
    while let Some(ev) = ev_rx.recv().await {
        if let AgentEvent::LlmCall { stats: s } = ev {
            stats.push(s);
        }
    }
    assert_eq!(stats.len(), 2);
    assert_eq!((stats[0].turn, stats[0].seq), (1, 1));
    assert_eq!((stats[1].turn, stats[1].seq), (2, 3));
    assert!(stats[0].ttft_ms.is_some());
    assert_eq!(stats[1].request.messages, 3);
    // Same system prompt and tools → same prefix hashes; history grew.
    assert_eq!(stats[0].request.hash.system, stats[1].request.hash.system);
    assert_eq!(stats[0].request.hash.tools, stats[1].request.hash.tools);
    assert_ne!(
        stats[0].request.hash.messages,
        stats[1].request.hash.messages
    );
}

// ----- user input & explicit skills ----------------------------------------------------------

/// Asks the user for every call to `ask`.
struct AskHook;

#[async_trait]
impl LoopHook for AskHook {
    async fn before_tool(
        &self,
        _s: &AgentState,
        call: &oort_llm::ToolCall,
        _ro: bool,
    ) -> ToolDecision {
        if call.name == "ask" {
            ToolDecision::NeedUserInput {
                reason: "question for the user".into(),
            }
        } else {
            ToolDecision::Approve
        }
    }
}

#[tokio::test]
async fn user_input_pauses_persists_and_the_answer_becomes_the_result() {
    let ask = MockTool::new("ask", true, Behavior::Ok("never runs".into()));
    let model = MockModel::new(vec![
        MockTurn::tools(&[("c1", "ask", r#"{"question":"which?"}"#)], 10),
        MockTurn::text("thanks", 10),
    ]);
    let agent = build(model.clone(), std::slice::from_ref(&ask))
        .hook(Arc::new(AskHook))
        .build()
        .unwrap();
    let mut state = agent.new_state(SYSTEM, vec![Message::user("go")]);
    agent
        .run_loop(&mut state, &mut Inbox::detached())
        .await
        .unwrap();
    let Phase::AwaitingApproval { decisions, .. } = &state.phase else {
        panic!("{:?}", state.phase)
    };
    assert!(matches!(
        decisions["c1"],
        ToolDecision::NeedUserInput { .. }
    ));

    // Serialize / restore like a restart, then answer. An approval does not resolve an input.
    let mut state = AgentState::from_parts(state.into_parts()).unwrap();
    let (tx, mut inbox) = Inbox::channel(8);
    tx.send(LoopInput::Approval {
        call_id: "c1".into(),
        decision: ApprovalDecision::Approve,
    })
    .await
    .unwrap();
    tx.send(LoopInput::Approval {
        call_id: "c1".into(),
        decision: ApprovalDecision::Answer {
            content: "the blue one".into(),
        },
    })
    .await
    .unwrap();
    drop(tx);
    agent.run_loop(&mut state, &mut inbox).await.unwrap();
    let r = results(&state.messages()[2])[0];
    assert_eq!(r.content, "the blue one");
    assert!(!r.is_error);
    assert_eq!(
        ask.runs.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the tool never runs"
    );
    assert_eq!(state.phase, Phase::Idle);
}

#[tokio::test]
async fn explicit_skills_are_deduplicated_per_epoch_and_reset_by_compaction() {
    use crate::skill_inject::active_skill_block;
    let model = MockModel::new(vec![
        MockTurn::text("a", 10),
        MockTurn::text("b", 10),
        MockTurn::text("c", 10),
    ]);
    let (ev_tx, mut ev_rx) = mpsc::channel(1024);
    let agent = Arc::new(
        build(model.clone(), &[])
            .compactor(Arc::new(RuleBasedCompactor {
                max_chars_per_message: 100,
            }))
            .events(ev_tx)
            .build()
            .unwrap(),
    );
    let with_skill = |t: &str| {
        Message::user(format!(
            "{}\n\n{t}",
            active_skill_block("review", "REVIEW BODY")
        ))
    };
    let state = agent.new_state(SYSTEM, vec![]);
    let (tx, inbox) = Inbox::channel(8);
    let handle = spawn_loop(agent.clone(), state, inbox);

    tx.send(LoopInput::Steer(with_skill("one"))).await.unwrap();
    wait_for(&mut ev_rx, |e| matches!(e, AgentEvent::Completed)).await;
    tx.send(LoopInput::Steer(with_skill("two"))).await.unwrap();
    wait_for(&mut ev_rx, |e| matches!(e, AgentEvent::Completed)).await;
    tx.send(LoopInput::Compact).await.unwrap();
    wait_for(&mut ev_rx, |e| matches!(e, AgentEvent::Compacted { .. })).await;
    tx.send(LoopInput::Steer(with_skill("three")))
        .await
        .unwrap();
    wait_for(&mut ev_rx, |e| matches!(e, AgentEvent::Completed)).await;
    drop(tx);
    let (state, r) = join(handle).await;
    r.unwrap();

    let texts: Vec<String> = state.messages().iter().map(Message::text).collect();
    assert!(
        texts[0].contains("REVIEW BODY"),
        "first invocation loads the body"
    );
    assert!(
        texts[2].starts_with("<skill_already_loaded name=\"review\" />"),
        "{}",
        texts[2]
    );
    assert!(!texts[2].contains("REVIEW BODY"));
    assert!(
        texts[4].contains("REVIEW BODY"),
        "compaction resets the epoch"
    );
    assert_eq!(state.loaded_skills.iter().collect::<Vec<_>>(), ["review"]);

    // Earlier requests are a byte-identical prefix of later ones (only the tail grows).
    let reqs = model.requests();
    assert_prefix_stable(&reqs[0], &reqs[1]);
    // And the set survives a persist/restore.
    let restored = AgentState::from_parts(state.into_parts()).unwrap();
    assert!(restored.loaded_skills.contains("review"));
}

#[derive(Default)]
struct MemBlobs(std::sync::Mutex<Vec<ToolOutputBlob>>);

#[async_trait]
impl ToolOutputBlobStore for MemBlobs {
    async fn save_tool_output_blob(&self, blob: &ToolOutputBlob) -> Result<(), StoreError> {
        self.0.lock().unwrap().push(blob.clone());
        Ok(())
    }
    async fn get_tool_output_blob(&self, id: &str) -> Result<Option<ToolOutputBlob>, StoreError> {
        Ok(self.0.lock().unwrap().iter().find(|b| b.id == id).cloned())
    }
    async fn can_access_blob(&self, session: &str, owner: &str) -> Result<bool, StoreError> {
        Ok(session == owner)
    }
}

#[tokio::test]
async fn oversized_parallel_outputs_share_the_turn_budget_and_are_cached() {
    let big = "x".repeat(100_000);
    let tools = [
        MockTool::new("big", true, Behavior::Ok(big)),
        MockTool::new("small", true, Behavior::Ok("tiny".into())),
        MockTool::new("boom", true, Behavior::Fail("e".repeat(100_000))),
    ];
    let model = MockModel::new(vec![
        MockTurn::tools(
            &[
                ("a", "big", "{}"),
                ("b", "big", "{}"),
                ("c", "big", "{}"),
                ("d", "small", "{}"),
                ("e", "boom", "{}"),
            ],
            100,
        ),
        MockTurn::text("done", 200),
    ]);
    let blobs = Arc::new(MemBlobs::default());
    let (tx, mut rx) = mpsc::channel(256);
    let limits = OutputLimits::default();
    let agent = build(model, &tools)
        .output_guard(OutputGuard::new(limits).with_cache(blobs.clone(), "s"))
        .events(tx)
        .build()
        .unwrap();
    let mut state = agent.new_state(SYSTEM, vec![Message::user("go")]);
    let mut inbox = Inbox::detached();
    while agent.step(&mut state, &mut inbox).await.unwrap() == StepOutcome::Continue {}

    let committed: Vec<&ToolResult> = state.messages().iter().flat_map(results).collect();
    assert_eq!(committed.len(), 5);
    assert!(
        committed
            .iter()
            .all(|r| r.content.len() <= limits.per_call_bytes)
    );
    let total: usize = committed.iter().map(|r| r.content.len()).sum();
    assert!(total <= limits.per_turn_bytes, "{total}");
    assert_eq!(committed[3].content, "tiny {}");
    assert!(committed[4].is_error);

    // One cache entry per oversized call, even though the turn budget shortened it again.
    let stored = blobs.0.lock().unwrap().clone();
    assert_eq!(stored.len(), 4);
    assert!(stored.iter().all(|b| b.content.len() >= 100_000));
    let truncated: Vec<(usize, Option<String>)> = drain(&mut rx)
        .into_iter()
        .filter_map(|e| match e {
            AgentEvent::ToolOutputTruncated {
                sent_bytes,
                output_id,
                ..
            } => Some((sent_bytes, output_id)),
            _ => None,
        })
        .collect();
    assert_eq!(truncated.len(), 4);
    for (_, id) in truncated {
        assert!(stored.iter().any(|b| Some(&b.id) == id.as_ref()));
    }
}

#[tokio::test]
async fn completed_event_emits_after_step_persists() {
    use std::sync::atomic::{AtomicBool, Ordering};

    struct PersistHook {
        persisted: Arc<AtomicBool>,
    }

    #[async_trait]
    impl LoopHook for PersistHook {
        async fn after_step(&self, state: &AgentState) -> Result<(), AgentError> {
            if state.phase == Phase::Idle {
                self.persisted.store(true, Ordering::SeqCst);
            }
            Ok(())
        }
    }

    let persisted = Arc::new(AtomicBool::new(false));
    let model = MockModel::new(vec![MockTurn::text("hello", 50)]);
    let (tx, mut rx) = mpsc::channel(64);
    let agent = build(model, &[])
        .hook(Arc::new(PersistHook {
            persisted: Arc::clone(&persisted),
        }))
        .events(tx)
        .build()
        .unwrap();
    let mut state = agent.new_state(SYSTEM, vec![Message::user("hi")]);
    let mut inbox = Inbox::detached();

    let persisted_check = Arc::clone(&persisted);
    let observer = tokio::spawn(async move {
        let mut saw_completed = false;
        while let Some(ev) = rx.recv().await {
            if matches!(ev, AgentEvent::Completed) {
                assert!(
                    persisted_check.load(Ordering::SeqCst),
                    "AgentEvent::Completed must be emitted only after after_step persists Phase::Idle"
                );
                saw_completed = true;
            }
        }
        saw_completed
    });

    let outcome = agent.step(&mut state, &mut inbox).await.unwrap();
    assert_eq!(outcome, StepOutcome::Completed);
    drop(agent);
    assert!(observer.await.unwrap());
}
