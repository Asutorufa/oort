//! Getting one message to one channel: split to fit, in order, with retries (#98, #282).

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use oort_channels::adapter::{
    ATTEMPT_TIMEOUT, ChannelAdapter, ChannelError, ChannelTarget, MARKDOWN, OutboundMessage, PLAIN,
    SentMessageRef,
};
use oort_channels::chunk;
use oort_channels::files::{ChannelAttachment, MediaKind};
use oort_storage::attachments::Attachment;
use oort_storage::notifications::{ChannelRecord, Notification};

use super::dispatch::session_url;
use super::media;
use crate::attachments::MAX_PER_MESSAGE;
use crate::manager::SessionManager;

/// Delivery attempts per message (waiting 1 s, then 2 s between them unless the channel says).
const ATTEMPTS: u32 = 3;

/// A message on its way, and what Oort keeps about it.
#[derive(Default)]
pub(crate) struct Delivery {
    pub msg: OutboundMessage,
    /// The notification it carries: replies to it and later updates find it.
    pub notification: Option<String>,
    /// The session it belongs to: reactions to it are told there.
    pub session: Option<String>,
    /// Sent after the text, to channels that take files.
    pub files: Vec<Attachment>,
}

/// Runs a request until it works, cannot work, or failed [`ATTEMPTS`] times.
pub(super) async fn attempts<T, F: Future<Output = Result<T, ChannelError>>>(
    channel: &str,
    timeout: Duration,
    mut call: impl FnMut() -> F,
) -> Option<T> {
    let mut wait = Duration::from_secs(1);
    for attempt in 1..=ATTEMPTS {
        let e = match tokio::time::timeout(timeout, call()).await {
            Ok(Ok(v)) => return Some(v),
            Ok(Err(e)) => e,
            Err(_) => ChannelError::Timeout,
        };
        if attempt == ATTEMPTS || !e.retryable() {
            tracing::warn!(%channel, error = %e, "message not delivered");
            return None;
        }
        tokio::time::sleep(e.retry_after().unwrap_or(wait)).await;
        wait *= 2;
    }
    None
}

/// Leaves only a text format the channel takes, and none for one that did not list any.
pub(super) fn settle_format(adapter: &dyn ChannelAdapter, msg: &mut OutboundMessage) {
    let formats = adapter.formats();
    msg.format = match msg.format.take() {
        _ if formats.is_empty() => None,
        Some(f) if formats.contains(&f) => Some(f),
        _ => Some(PLAIN.into()),
    };
}

/// The messages `msg` goes out as: the title and the reply on the first, what follows the text
/// on the last.
fn parts(msg: OutboundMessage, max: usize) -> Vec<OutboundMessage> {
    // What the adapter puts around the text counts too.
    let around = [Some(&msg.title), msg.url.as_ref()]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().count() + 2)
        .sum::<usize>();
    let texts = chunk::split(&msg.text, max.saturating_sub(around));
    let last = texts.len() - 1;
    let mut rest = msg;
    let mut out = Vec::with_capacity(texts.len());
    for (i, text) in texts.into_iter().enumerate() {
        if i == last {
            rest.text = text;
            out.push(rest);
            break;
        }
        out.push(OutboundMessage {
            target: rest.target.clone(),
            title: std::mem::take(&mut rest.title),
            text,
            severity: rest.severity.clone(),
            format: rest.format.clone(),
            ..Default::default()
        });
        rest.target.reply_to_message_id = None;
    }
    out
}

/// Sends in a detached task: a slow or unreachable channel never holds anything up.
pub(crate) fn deliver(m: &Arc<SessionManager>, ch: ChannelRecord, d: Delivery) {
    let m = Arc::clone(m);
    tokio::spawn(async move {
        deliver_now(&m, &ch, d).await;
    });
}

/// Sends the text, then the files. `false`: not all of it arrived.
pub(super) async fn deliver_now(m: &Arc<SessionManager>, ch: &ChannelRecord, d: Delivery) -> bool {
    let hub = &m.registry().channels;
    let adapter = match hub.adapter(ch) {
        Ok(a) => a,
        Err(e) => {
            tracing::debug!(channel = %ch.name, error = %e, "channel skipped");
            return false;
        }
    };
    let Delivery {
        mut msg,
        notification,
        session,
        files,
    } = d;
    let target = msg.target.clone();
    super::stickers::prepare(m, &mut msg, adapter.stickers()).await;
    settle_format(adapter.as_ref(), &mut msg);
    let mut sent = None;
    if !(msg.text.trim().is_empty()
        && msg.title.is_empty()
        && msg.stickers.is_empty()
        && msg.attachments.is_empty())
    {
        for part in parts(msg, adapter.max_message_len()) {
            let r = attempts(&ch.name, adapter.timeout(&part), || adapter.send(&part)).await;
            let Some(r) = r else {
                return false;
            };
            if let Some(s) = &session {
                hub.recent.sent(&ch.id, &r, s, &part.text);
            }
            sent = Some(r);
        }
    }
    if let (Some(n), Some(r)) = (&notification, sent) {
        hub.remember(n, &ch.id, r).await;
        // Answered while it was on its way.
        if let Some(card) = hub.questions.settled(n) {
            update_card(m, n, &card.card, &card.how).await;
        }
    }
    send_files(m, ch, adapter.as_ref(), &target, &files, session.as_deref()).await
}

/// Files as messages of their own, at most [`MAX_PER_MESSAGE`] each.
pub(super) async fn send_files(
    m: &SessionManager,
    ch: &ChannelRecord,
    adapter: &dyn ChannelAdapter,
    target: &ChannelTarget,
    files: &[Attachment],
    session: Option<&str>,
) -> bool {
    if !adapter.capabilities().attachments {
        return true;
    }
    let staging = adapter.staging_dir();
    let mut ok = true;
    for batch in files.chunks(MAX_PER_MESSAGE) {
        let (mut attachments, mut guards) = (vec![], vec![]);
        for a in batch {
            match media::hand_over(m, staging.as_deref(), a).await {
                Ok((a, guard)) => {
                    attachments.push(a);
                    guards.extend(guard);
                }
                Err(e) => {
                    tracing::warn!(attachment = %a.id, error = %e, "file not handed to a channel");
                    ok = false;
                }
            }
        }
        if attachments.is_empty() {
            continue;
        }
        let photo = attachments.iter().all(|a| a.kind == MediaKind::Image);
        busy(
            adapter,
            target,
            if photo { "upload_photo" } else { "upload_file" },
        )
        .await;
        ok &= send_media(m, ch, adapter, target, attachments, session).await;
        // The files stay until the channel is done with them.
        drop(guards);
    }
    ok
}

/// One message that is only files.
pub(super) async fn send_media(
    m: &SessionManager,
    ch: &ChannelRecord,
    adapter: &dyn ChannelAdapter,
    target: &ChannelTarget,
    attachments: Vec<ChannelAttachment>,
    session: Option<&str>,
) -> bool {
    let names: Vec<_> = attachments
        .iter()
        .filter_map(|a| a.filename.clone())
        .collect();
    let mut msg = OutboundMessage {
        target: ChannelTarget {
            reply_to_message_id: None,
            ..target.clone()
        },
        severity: "info".into(),
        attachments,
        ..Default::default()
    };
    settle_format(adapter, &mut msg);
    match attempts(&ch.name, adapter.timeout(&msg), || adapter.send(&msg)).await {
        Some(r) => {
            if let Some(s) = session {
                let hub = &m.registry().channels;
                hub.recent.sent(&ch.id, &r, s, &names.join(", "));
            }
            true
        }
        None => false,
    }
}

/// Shows an activity in the chat, where the channel can (once, and never in the way).
pub(super) async fn busy(adapter: &dyn ChannelAdapter, target: &ChannelTarget, action: &str) {
    if adapter.capabilities().typing
        && let Ok(Err(e)) =
            tokio::time::timeout(ATTEMPT_TIMEOUT, adapter.typing(target, action)).await
    {
        tracing::debug!(error = %e, %action, "activity not shown");
    }
}

/// What a message that asked for something says, to show it again with the outcome.
#[derive(Debug, Clone, Default)]
pub(crate) struct Card {
    pub title: String,
    pub body: String,
    pub session_id: Option<String>,
}

impl From<&Notification> for Card {
    fn from(n: &Notification) -> Self {
        Self {
            title: n.title.clone(),
            body: n.body.clone(),
            session_id: n.session_id.clone(),
        }
    }
}

/// Shows how an approval or a question ended on the messages channels got for it. A channel
/// that cannot edit but delete loses the message: its buttons mean nothing any more.
pub(crate) async fn update_card(m: &SessionManager, id: &str, card: &Card, how: &str) {
    let hub = &m.registry().channels;
    for (channel, sent) in hub.sent_for(id).await {
        let Ok(Some(ch)) = hub.store.get_channel(&channel).await else {
            continue;
        };
        let Ok(adapter) = hub.adapter(&ch) else {
            continue;
        };
        let mut msg = OutboundMessage {
            target: ChannelTarget {
                chat_id: sent.chat_id.clone(),
                thread_id: sent.thread_id.clone(),
                reply_to_message_id: None,
            },
            title: card.title.clone(),
            text: format!("{}\n{how}", card.body),
            severity: "info".into(),
            url: session_url(m, card.session_id.as_deref()),
            ..Default::default()
        };
        // An edit changes text only.
        super::stickers::prepare(m, &mut msg, false).await;
        settle_format(adapter.as_ref(), &mut msg);
        let can = adapter.capabilities();
        tokio::spawn(async move {
            if can.edit || !can.delete {
                attempts(&ch.name, ATTEMPT_TIMEOUT, || adapter.edit(&sent, &msg)).await;
            } else {
                attempts(&ch.name, ATTEMPT_TIMEOUT, || adapter.delete(&sent)).await;
            }
        });
    }
}

/// Marks answered approvals, and updates the messages channels got for them.
pub(crate) async fn settled(m: &SessionManager, list: Vec<Notification>, how: &str) {
    for n in &list {
        update_card(m, &n.id, &n.into(), how).await;
    }
    m.registry().channels.updated(list).await;
}

/// An answer of the model, in the format it writes.
pub(super) fn answer(target: ChannelTarget, text: String) -> OutboundMessage {
    OutboundMessage {
        target,
        text,
        severity: "info".into(),
        format: Some(MARKDOWN.into()),
        ..Default::default()
    }
}

/// Takes a message back, if the channel can.
pub(super) async fn take_back(adapter: &dyn ChannelAdapter, sent: &SentMessageRef) -> bool {
    adapter.capabilities().delete
        && matches!(
            tokio::time::timeout(ATTEMPT_TIMEOUT, adapter.delete(sent)).await,
            Ok(Ok(()))
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn rejected(retryable: Option<bool>, ms: Option<u64>) -> ChannelError {
        ChannelError::Rejected {
            message: "no".into(),
            retryable,
            retry_after: ms.map(Duration::from_millis),
        }
    }

    /// Attempts made, and how long they took.
    async fn tried(fail: impl Fn() -> ChannelError, works_at: u32) -> (u32, Duration, bool) {
        let n = AtomicU32::new(0);
        let start = tokio::time::Instant::now();
        let r = attempts("t", ATTEMPT_TIMEOUT, || {
            let done = n.fetch_add(1, Ordering::SeqCst) + 1 >= works_at;
            let e = fail();
            async move { if done { Ok(()) } else { Err(e) } }
        })
        .await;
        (n.load(Ordering::SeqCst), start.elapsed(), r.is_some())
    }

    #[tokio::test(start_paused = true)]
    async fn retries_wait_as_long_as_the_channel_says() {
        let secs = Duration::from_secs;
        let near = |d: Duration, want: Duration| d >= want && d < want + Duration::from_millis(50);
        let (n, took, ok) = tried(|| ChannelError::Delivery("x".into()), 9).await;
        assert!(n == 3 && !ok && near(took, secs(3)), "{n} {took:?}");
        let (n, took, ok) = tried(|| rejected(None, Some(5000)), 2).await;
        assert!(n == 2 && ok && near(took, secs(5)), "{n} {took:?}");
        // At most a minute.
        let (_, took, _) = tried(|| rejected(Some(true), Some(9_000_000)), 2).await;
        assert!(near(took, secs(60)), "{took:?}");
        // What cannot work is not tried again.
        let (n, _, ok) = tried(|| rejected(Some(false), Some(5)), 2).await;
        assert!(n == 1 && !ok);
        let (n, _, _) = tried(|| ChannelError::Unsupported("x"), 2).await;
        assert_eq!(n, 1);
    }

    #[test]
    fn a_long_message_keeps_its_buttons_for_the_end() {
        let msg = OutboundMessage {
            target: ChannelTarget {
                chat_id: "c".into(),
                reply_to_message_id: Some("m".into()),
                ..Default::default()
            },
            title: "T".into(),
            text: "word ".repeat(100),
            url: Some("http://x".into()),
            actions: vec![oort_channels::adapter::MessageAction {
                id: "a".into(),
                label: "A".into(),
                style: "primary".into(),
            }],
            ..Default::default()
        };
        let all = parts(msg.clone(), 300);
        assert_eq!(all.len(), 2);
        assert_eq!((all[0].title.as_str(), all[1].title.as_str()), ("T", ""));
        assert!(all[0].actions.is_empty() && all[1].actions.len() == 1);
        assert!(all[0].target.reply_to_message_id.is_some());
        assert!(all[1].target.reply_to_message_id.is_none());
        assert!(all[0].url.is_none() && all[1].url.is_some());
        assert_eq!(parts(msg, 3500).len(), 1);
    }
}
