//! Replies streamed to bound chats while a turn runs (#219).
//!
//! When a turn starts in a session bound to bidirectional channels, a relay follows the
//! session's events and keeps one reply per chat up to date: with the channel's native stream
//! (`stream` capability), or by sending a message once and editing it (`edit` capability), at
//! most once per `stream_interval_ms`. Text past [`CHUNK`] goes on in another message. When the
//! turn ends the dispatcher hands the relay the final answer; the channels that then show it
//! whole get no second reply.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use oort_agent::AgentEvent;
use oort_storage::notifications::ChannelRecord;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::adapter::{ChannelAdapter, ChannelTarget, OutboundMessage, SentMessageRef};
use super::dispatch::{ATTEMPT_TIMEOUT, CHUNK, call_summary, clip};
use super::rules::{ChatPolicy, StreamMode};
use crate::api::Envelope;
use crate::manager::SessionManager;

/// The first text waits this long, so that the first message is not a single word.
const FIRST_DEBOUNCE: Duration = Duration::from_millis(300);
/// How long a relay waits for the dispatcher once the turn ended.
const FINISH_WAIT: Duration = Duration::from_secs(30);
/// How long the dispatcher waits for the final updates.
const FINAL_WAIT: Duration = Duration::from_secs(60);
/// What a message shows once the text that was in it went to an earlier one.
const PLACEHOLDER: &str = "⋯";

/// How a turn ended, for the relay's last update.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum End {
    /// The turn's answer.
    Completed(String),
    Halted(String),
    Cancelled,
}

struct Finish {
    end: End,
    done: oneshot::Sender<BTreeSet<String>>,
}

/// A running relay of one session.
pub(super) struct Relay {
    tx: mpsc::Sender<Finish>,
    task: JoinHandle<()>,
}

impl Relay {
    pub fn alive(&self) -> bool {
        !self.task.is_finished()
    }

    /// Ends the stream. Returns the channels whose streamed reply now shows the whole answer.
    pub async fn finish(self, end: End) -> BTreeSet<String> {
        let (done, rx) = oneshot::channel();
        if self.tx.send(Finish { end, done }).await.is_err() {
            return BTreeSet::new();
        }
        match tokio::time::timeout(FINAL_WAIT, rx).await {
            Ok(Ok(handled)) => handled,
            _ => BTreeSet::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum How {
    Native,
    Edit,
}

/// One bound chat.
struct Out {
    channel: ChannelRecord,
    adapter: Arc<dyn ChannelAdapter>,
    how: How,
    target: ChannelTarget,
    interval: Duration,
    /// `Edit`: the messages sent so far and what each shows.
    parts: Vec<(SentMessageRef, String)>,
    /// `Native`: the open stream and what it shows.
    stream: Option<(SentMessageRef, String)>,
    /// The text last shown.
    shown: String,
    last: Option<Instant>,
    /// An update failed: no more until the final one.
    broken: bool,
}

impl Out {
    fn started(&self) -> bool {
        !self.parts.is_empty() || self.stream.is_some()
    }

    fn message(&self, text: String, first: bool) -> OutboundMessage {
        OutboundMessage {
            target: ChannelTarget {
                reply_to_message_id: self.target.reply_to_message_id.clone().filter(|_| first),
                ..self.target.clone()
            },
            text,
            severity: "info".into(),
            ..Default::default()
        }
    }

    /// Shows `text`. `last`: closes a native stream.
    async fn show(&mut self, text: &str, last: bool) -> bool {
        let ok = match self.how {
            How::Native => self.show_native(text, last).await,
            How::Edit => self.show_edit(text).await,
        };
        if ok {
            self.shown = text.to_string();
        }
        self.last = Some(Instant::now());
        ok
    }

    async fn show_native(&mut self, text: &str, last: bool) -> bool {
        let msg = self.message(text.to_string(), true);
        match &mut self.stream {
            None if last => false,
            None => match call(self.adapter.stream_start(&msg)).await {
                Some(r) => {
                    self.stream = Some((r, text.to_string()));
                    true
                }
                None => false,
            },
            Some((r, shown)) => {
                let ok = match last {
                    true => call(self.adapter.stream_end(r, &msg)).await,
                    false => {
                        let delta = text.strip_prefix(shown.as_str()).unwrap_or_default();
                        call(self.adapter.stream_delta(r, delta, &msg)).await
                    }
                };
                *shown = text.to_string();
                ok.is_some()
            }
        }
    }

    async fn show_edit(&mut self, text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        let parts: Vec<String> = chars.chunks(CHUNK).map(|c| c.iter().collect()).collect();
        for i in 0..parts.len().max(self.parts.len()) {
            let body = parts.get(i).cloned().unwrap_or_else(|| PLACEHOLDER.into());
            let msg = self.message(body.clone(), i == 0);
            match self.parts.get_mut(i) {
                Some((_, shown)) if *shown == body => {}
                Some((r, shown)) => {
                    if call(self.adapter.edit(r, &msg)).await.is_none() {
                        return false;
                    }
                    *shown = body;
                }
                None => match call(self.adapter.send(&msg)).await {
                    Some(r) => self.parts.push((r, body)),
                    None => return false,
                },
            }
        }
        true
    }

    /// When the next update may go out.
    fn due(&self, since: Instant) -> Instant {
        match self.last {
            None => since + FIRST_DEBOUNCE,
            Some(at) => at + self.interval,
        }
    }
}

/// One adapter call, with the time a delivery attempt allows. `None` on failure.
async fn call<T>(
    f: impl std::future::Future<Output = Result<T, super::adapter::ChannelError>>,
) -> Option<T> {
    match tokio::time::timeout(ATTEMPT_TIMEOUT, f).await {
        Ok(Ok(v)) => Some(v),
        Ok(Err(e)) => {
            tracing::debug!(error = %e, "streamed reply not updated");
            None
        }
        Err(_) => None,
    }
}

/// What the relay knows of the turn.
#[derive(Debug, Default)]
struct Feed {
    /// The text of the latest step that wrote any: the answer, when the turn ends.
    text: String,
    step: Option<u32>,
    /// What runs now (a tool, an approval).
    status: Option<String>,
    /// When the first text came.
    since: Option<Instant>,
}

#[derive(Debug, PartialEq)]
enum Seen {
    Nothing,
    Changed,
    Ended,
    Cancelled,
}

impl Feed {
    fn apply(&mut self, env: &Envelope) -> Seen {
        match env {
            Envelope::Agent { event, .. } => match event {
                AgentEvent::TextDelta {
                    step_index, delta, ..
                } => {
                    // The next step's text replaces the last one's.
                    if self.step != Some(*step_index) {
                        self.step = Some(*step_index);
                        self.text.clear();
                    }
                    self.text.push_str(delta);
                    if !self.text.trim().is_empty() {
                        self.since.get_or_insert_with(Instant::now);
                    }
                    Seen::Changed
                }
                AgentEvent::ToolStarted { call } => {
                    let summary = call_summary(&call.arguments);
                    self.status = Some(format!("⚙️ {}: {summary}", call.name));
                    Seen::Changed
                }
                AgentEvent::ToolFinished { .. } => {
                    self.status = None;
                    Seen::Changed
                }
                AgentEvent::ApprovalRequired { .. } => {
                    self.status = Some("⏸️ Waiting for approval".into());
                    Seen::Changed
                }
                AgentEvent::Completed | AgentEvent::Halted { .. } => Seen::Ended,
                _ => Seen::Nothing,
            },
            Envelope::LoopExited {
                error: Some(error), ..
            } if *error == oort_agent::AgentError::Cancelled.to_string() => Seen::Cancelled,
            Envelope::LoopExited { .. } | Envelope::Deleted { .. } => Seen::Ended,
            _ => Seen::Nothing,
        }
    }

    /// What the chats show while the turn runs.
    fn render(&self) -> String {
        if self.text.trim().is_empty() {
            return String::new();
        }
        match &self.status {
            Some(s) => format!("{}\n\n{s}", self.text.trim_end()),
            None => self.text.clone(),
        }
    }
}

fn with_note(text: &str, note: &str) -> String {
    match text.trim() {
        "" => String::new(),
        t => format!("{t}\n\n{note}"),
    }
}

/// Starts a relay for the session's bound chats that stream, if it has any.
pub(super) async fn start(m: &Arc<SessionManager>, sid: &str) -> Option<Relay> {
    let hub = &m.registry().channels;
    let bindings = hub.store.session_bindings(sid).await.ok()?;
    let mut outs = vec![];
    for b in bindings {
        let Ok(Some(ch)) = hub.store.get_channel(&b.channel_id).await else {
            continue;
        };
        if !ch.enabled || ch.mode != "bidirectional" {
            continue;
        }
        let policy = ChatPolicy::parse(&ch.chat_policy_json);
        let Ok(adapter) = hub.adapter(&ch) else {
            continue;
        };
        let how = match policy.stream_mode {
            StreamMode::Off => continue,
            StreamMode::Auto if adapter.can_stream() => How::Native,
            StreamMode::Auto | StreamMode::Edit if adapter.can_edit() => How::Edit,
            _ => continue,
        };
        outs.push(Out {
            target: ChannelTarget {
                chat_id: b.external_chat_id,
                thread_id: Some(b.external_thread_id).filter(|t| !t.is_empty()),
                reply_to_message_id: b.last_message_id,
            },
            interval: policy.stream_interval(),
            channel: ch,
            adapter,
            how,
            parts: vec![],
            stream: None,
            shown: String::new(),
            last: None,
            broken: false,
        });
    }
    if outs.is_empty() {
        return None;
    }
    let sub = m.hub(sid).await.subscribe(None);
    let feed = Feed {
        since: (!sub.live.text.trim().is_empty()).then(Instant::now),
        step: sub.live.turn,
        text: sub.live.text,
        status: None,
    };
    let (tx, rx) = mpsc::channel(1);
    let task = tokio::spawn(run(m.clone(), outs, feed, sub.rx, rx));
    Some(Relay { tx, task })
}

async fn run(
    m: Arc<SessionManager>,
    mut outs: Vec<Out>,
    mut feed: Feed,
    mut events: broadcast::Receiver<Envelope>,
    mut rx: mpsc::Receiver<Finish>,
) {
    let mut open = true;
    let mut ended: Option<Instant> = None;
    loop {
        let now_text = feed.render();
        let due = match (feed.since, now_text.is_empty()) {
            (Some(since), false) => outs
                .iter()
                .filter(|o| !o.broken && o.shown != now_text)
                .map(|o| o.due(since))
                .min(),
            _ => None,
        };
        let far = Instant::now() + Duration::from_secs(3600);
        tokio::select! {
            f = rx.recv() => {
                match f {
                    Some(f) => {
                        let handled = finish(&m, &mut outs, &feed, f.end).await;
                        let _ = f.done.send(handled);
                    }
                    // The dispatcher let go of the relay: leave the reply whole.
                    None => drop(finish(&m, &mut outs, &feed, End::Completed(String::new())).await),
                }
                return;
            }
            r = events.recv(), if open => match r {
                Ok(env) => match feed.apply(&env) {
                    Seen::Cancelled => {
                        finish(&m, &mut outs, &feed, End::Cancelled).await;
                        return;
                    }
                    Seen::Ended => {
                        open = false;
                        ended = Some(Instant::now());
                    }
                    Seen::Changed | Seen::Nothing => {}
                },
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => {
                    open = false;
                    ended.get_or_insert_with(Instant::now);
                }
            },
            _ = tokio::time::sleep_until(due.unwrap_or(far)), if due.is_some() => {
                let now = Instant::now();
                let since = feed.since.unwrap_or(now);
                for o in outs.iter_mut() {
                    if o.broken || o.shown == now_text || o.due(since) > now {
                        continue;
                    }
                    let mut msg = o.message(now_text.clone(), false);
                    super::stickers::prepare(&m, &mut msg, false).await;
                    if !o.show(&msg.text, false).await {
                        o.broken = true;
                    }
                    // `shown` compares with what the feed rendered, not the prepared text.
                    o.shown = now_text.clone();
                }
            }
            _ = tokio::time::sleep_until(ended.map_or(far, |at| at + FINISH_WAIT)), if ended.is_some() => {
                finish(&m, &mut outs, &feed, End::Completed(String::new())).await;
                return;
            }
        }
    }
}

/// The last update of every chat that got a streamed reply. Returns the channels that show the
/// whole answer now.
async fn finish(m: &SessionManager, outs: &mut [Out], feed: &Feed, end: End) -> BTreeSet<String> {
    let mut ok = BTreeSet::new();
    let mut failed = BTreeSet::new();
    for o in outs.iter_mut().filter(|o| o.started()) {
        let (text, whole) = match &end {
            End::Completed(answer) if !answer.trim().is_empty() => (answer.clone(), true),
            End::Completed(_) => (feed.text.clone(), true),
            End::Halted(reason) => (
                with_note(&feed.text, &format!("⚠️ Halted: {}", clip(reason, 300))),
                false,
            ),
            End::Cancelled => (with_note(&feed.text, "⏹️ Cancelled"), false),
        };
        if text.trim().is_empty() {
            continue;
        }
        let mut msg = o.message(text, false);
        super::stickers::prepare(m, &mut msg, whole && o.adapter.stickers()).await;
        let mut done = o.show(&msg.text, true).await;
        if done && !msg.stickers.is_empty() {
            // An edit changes text only: the stickers follow on their own.
            let stickers = OutboundMessage {
                stickers: std::mem::take(&mut msg.stickers),
                ..o.message(String::new(), false)
            };
            done = call(o.adapter.send(&stickers)).await.is_some();
        }
        match done {
            true => ok.insert(o.channel.id.clone()),
            false => failed.insert(o.channel.id.clone()),
        };
    }
    ok.difference(&failed).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(event: AgentEvent) -> Envelope {
        Envelope::Agent { seq: 1, event }
    }

    fn delta(step: u32, text: &str) -> Envelope {
        agent(AgentEvent::TextDelta {
            step_index: step,
            block_id: format!("{step}:text"),
            delta: text.into(),
        })
    }

    #[test]
    fn a_new_step_replaces_the_text() {
        let mut f = Feed::default();
        assert_eq!(f.apply(&delta(1, "Let me look")), Seen::Changed);
        f.apply(&delta(1, "."));
        assert_eq!(f.render(), "Let me look.");
        f.apply(&delta(2, "Done"));
        assert_eq!(f.render(), "Done");
        assert_eq!(f.apply(&agent(AgentEvent::Completed)), Seen::Ended);
    }

    #[test]
    fn cancellation_is_told_apart() {
        let mut f = Feed::default();
        let cancelled = Envelope::LoopExited {
            seq: 2,
            error: Some(oort_agent::AgentError::Cancelled.to_string()),
        };
        assert_eq!(f.apply(&cancelled), Seen::Cancelled);
        let failed = Envelope::LoopExited {
            seq: 3,
            error: Some("boom".into()),
        };
        assert_eq!(f.apply(&failed), Seen::Ended);
    }

    #[test]
    fn notes_need_text() {
        assert_eq!(with_note("  ", "⏹️ Cancelled"), "");
        assert_eq!(with_note("Hi ", "⏹️ Cancelled"), "Hi\n\n⏹️ Cancelled");
        assert_eq!(Feed::default().render(), "");
    }
}
