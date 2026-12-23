//! Signs of life in bound chats while a turn runs (#282): `typing`, and an emoji on the
//! messages that started it (👀, then ✅ or ❌).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use oort_agent::AgentEvent;
use oort_channels::adapter::{
    ATTEMPT_TIMEOUT, ChannelAdapter, ChannelTarget, ReactionStatus, SentMessageRef,
};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::delivery::busy;
use crate::api::Envelope;
use crate::manager::SessionManager;

/// Platforms show `typing` for about five seconds.
const EVERY: Duration = Duration::from_secs(4);
/// A chat whose streamed reply was updated this recently needs no `typing`.
const QUIET: Duration = Duration::from_secs(5);
/// Messages of one session that wait for their final reaction.
const MAX_ACKS: usize = 20;

type Mark = (&'static str, ReactionStatus);
const SEEN: Mark = ("👀", ReactionStatus::Seen);
const DONE: Mark = ("✅", ReactionStatus::Done);
const FAILED: Mark = ("❌", ReactionStatus::Failed);

/// By channel, chat and thread.
type Shown = BTreeMap<(String, String, Option<String>), Instant>;

/// When a chat last saw a streamed reply change.
#[derive(Default)]
pub struct Activity(Mutex<Shown>);

impl Activity {
    fn lock(&self) -> std::sync::MutexGuard<'_, Shown> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn shown(&self, channel: &str, t: &ChannelTarget) {
        let mut all = self.lock();
        all.retain(|_, at| at.elapsed() < QUIET);
        all.insert(
            (channel.into(), t.chat_id.clone(), t.thread_id.clone()),
            Instant::now(),
        );
    }

    fn recent(&self, channel: &str, t: &ChannelTarget) -> bool {
        self.lock()
            .get(&(channel.into(), t.chat_id.clone(), t.thread_id.clone()))
            .is_some_and(|at| at.elapsed() < QUIET)
    }
}

/// A message that carries [`SEEN`].
pub(super) struct Ack {
    channel: String,
    message: SentMessageRef,
    /// Putting it there.
    marking: JoinHandle<()>,
}

/// Messages waiting for their final reaction, by session.
#[derive(Default)]
pub struct Acks(Mutex<BTreeMap<String, Vec<Ack>>>);

impl Acks {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Vec<Ack>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn push(&self, session: &str, ack: Ack) {
        let mut all = self.lock();
        let list = all.entry(session.into()).or_default();
        if list.len() == MAX_ACKS {
            list.remove(0);
        }
        list.push(ack);
    }

    /// Takes [`SEEN`] off a message that gets another reaction; it gets no final one then.
    pub(super) async fn lift(
        &self,
        session: &str,
        channel: &str,
        adapter: &dyn ChannelAdapter,
        message: &SentMessageRef,
    ) -> Option<Ack> {
        let mut ack = {
            let mut all = self.lock();
            let list = all.get_mut(session)?;
            let at = list.iter().position(|a| {
                a.channel == channel
                    && a.message.chat_id == message.chat_id
                    && a.message.platform_message_id == message.platform_message_id
            })?;
            list.remove(at)
        };
        let _ = (&mut ack.marking).await;
        react(adapter, &ack.message, SEEN, true).await;
        Some(ack)
    }

    /// The other reaction failed: the message gets its final one after all.
    pub(super) fn put_back(&self, session: &str, ack: Ack) {
        let marking = tokio::spawn(async {});
        self.push(session, Ack { marking, ..ack });
    }
}

/// Marks a received message as seen, until the turn it is part of ends.
pub(super) fn ack(
    m: &SessionManager,
    session: &str,
    channel: &str,
    adapter: Arc<dyn ChannelAdapter>,
    message: SentMessageRef,
) {
    if !adapter.capabilities().reactions {
        return;
    }
    let to = message.clone();
    let marking = tokio::spawn(async move { react(adapter.as_ref(), &to, SEEN, false).await });
    let ack = Ack {
        channel: channel.into(),
        message,
        marking,
    };
    m.registry().channels.acks.push(session, ack);
}

async fn react(adapter: &dyn ChannelAdapter, to: &SentMessageRef, mark: Mark, remove: bool) {
    let (emoji, status) = mark;
    let set = adapter.react(to, emoji, remove, Some(status));
    let r = tokio::time::timeout(ATTEMPT_TIMEOUT, set).await;
    if let Ok(Err(e)) = r {
        tracing::debug!(error = %e, "reaction not set");
    }
}

/// Shows on the messages of a turn how it went; `None`: it was cancelled.
pub(super) fn settle_acks(m: &Arc<SessionManager>, session: &str, ok: Option<bool>) {
    let Some(list) = m.registry().channels.acks.lock().remove(session) else {
        return;
    };
    let m = m.clone();
    tokio::spawn(async move {
        let hub = &m.registry().channels;
        for Ack {
            channel,
            message,
            marking,
        } in list
        {
            let _ = marking.await;
            let Ok(Some(ch)) = hub.store.get_channel(&channel).await else {
                continue;
            };
            let Ok(adapter) = hub.adapter(&ch) else {
                continue;
            };
            react(adapter.as_ref(), &message, SEEN, true).await;
            if let Some(ok) = ok {
                let mark = if ok { DONE } else { FAILED };
                react(adapter.as_ref(), &message, mark, false).await;
            }
        }
    });
}

struct Chat {
    channel: String,
    adapter: Arc<dyn ChannelAdapter>,
    target: ChannelTarget,
    /// A `typing` still on its way.
    sending: Arc<AtomicBool>,
}

/// Follows a turn that just began.
pub(super) async fn start(m: &Arc<SessionManager>, sid: &str) {
    let hub = &m.registry().channels;
    let Ok(bindings) = hub.store.session_bindings(sid).await else {
        return;
    };
    let mut chats = vec![];
    let mut reacts = false;
    for b in bindings {
        let Ok(Some(ch)) = hub.store.get_channel(&b.channel_id).await else {
            continue;
        };
        if !ch.enabled || ch.mode != "bidirectional" {
            continue;
        }
        let Ok(adapter) = hub.adapter(&ch) else {
            continue;
        };
        reacts |= adapter.capabilities().reactions;
        if adapter.capabilities().typing {
            chats.push(Chat {
                channel: ch.id,
                adapter,
                target: ChannelTarget {
                    chat_id: b.external_chat_id,
                    thread_id: Some(b.external_thread_id).filter(|t| !t.is_empty()),
                    reply_to_message_id: None,
                },
                sending: Arc::default(),
            });
        }
    }
    if chats.is_empty() && !reacts {
        return;
    }
    let events = m.hub(sid).await.subscribe(None).rx;
    tokio::spawn(run(m.clone(), sid.to_string(), chats, events));
}

async fn run(
    m: Arc<SessionManager>,
    sid: String,
    chats: Vec<Chat>,
    mut events: broadcast::Receiver<Envelope>,
) {
    let mut tick = tokio::time::interval(EVERY);
    let closing = m.closing();
    // An approval or a question waits for the user: Oort is not at work.
    let mut waiting = false;
    loop {
        tokio::select! {
            _ = closing.cancelled() => return,
            _ = tick.tick() => {
                // The end was missed (see `Lagged`).
                if m.mission().turn_started(&sid).is_none() {
                    return;
                }
                if !waiting {
                    show(&m, &chats);
                }
            }
            r = events.recv() => match r {
                Ok(Envelope::Agent { event, .. }) => match event {
                    // The dispatcher reacts to these.
                    AgentEvent::Completed | AgentEvent::Halted { .. } => return,
                    AgentEvent::ApprovalRequired { .. }
                    | AgentEvent::ElicitationRequested { .. } => waiting = true,
                    AgentEvent::ToolStarted { .. }
                    | AgentEvent::ToolFinished { .. }
                    | AgentEvent::TurnStarted { .. }
                    | AgentEvent::ElicitationResolved { .. } => waiting = false,
                    _ => {}
                },
                Ok(Envelope::LoopExited { error, .. }) => {
                    let cancelled = oort_agent::AgentError::Cancelled.to_string();
                    if error.is_none_or(|e| e == cancelled) {
                        settle_acks(&m, &sid, None);
                    }
                    return;
                }
                Ok(Envelope::Deleted { .. }) | Err(RecvError::Closed) => return,
                Ok(_) | Err(RecvError::Lagged(_)) => {}
            }
        }
    }
}

fn show(m: &SessionManager, chats: &[Chat]) {
    for c in chats {
        if m.registry().channels.activity.recent(&c.channel, &c.target)
            || c.sending.swap(true, Ordering::SeqCst)
        {
            continue;
        }
        let (adapter, target, sending) = (c.adapter.clone(), c.target.clone(), c.sending.clone());
        tokio::spawn(async move {
            busy(adapter.as_ref(), &target, "typing").await;
            sending.store(false, Ordering::SeqCst);
        });
    }
}
