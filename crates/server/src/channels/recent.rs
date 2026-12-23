//! What a channel's latest messages were (in memory only): edits, deletions and reactions name
//! a message by its id, and only messages Oort knows mean anything to a session (#282).

use std::collections::VecDeque;
use std::sync::Mutex;

use super::adapter::SentMessageRef;
use super::dispatch::clip;

const KEPT: usize = 2000;
const SNIPPET: usize = 120;

#[derive(Debug, Clone, PartialEq)]
pub struct Recent {
    pub channel: String,
    pub chat: String,
    pub message: String,
    pub session: String,
    /// Who sent it; `None`: Oort.
    pub sender: Option<String>,
    /// The start of its text.
    pub snippet: String,
}

#[derive(Default)]
pub struct RecentMessages(Mutex<VecDeque<Recent>>);

impl RecentMessages {
    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<Recent>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn add(&self, r: Recent) {
        let mut all = self.lock();
        if all.len() == KEPT {
            all.pop_front();
        }
        all.push_back(Recent {
            snippet: clip(&r.snippet.replace(['\n', '\r'], " "), SNIPPET),
            ..r
        });
    }

    /// A message Oort sent for a session.
    pub fn sent(&self, channel: &str, r: &SentMessageRef, session: &str, text: &str) {
        self.add(Recent {
            channel: channel.into(),
            chat: r.chat_id.clone(),
            message: r.platform_message_id.clone(),
            session: session.into(),
            sender: None,
            snippet: text.into(),
        });
    }

    pub fn find(&self, channel: &str, chat: &str, message: &str) -> Option<Recent> {
        self.lock()
            .iter()
            .rev()
            .find(|r| r.channel == channel && r.chat == chat && r.message == message)
            .cloned()
    }

    /// The message is gone: later events about it mean nothing.
    pub fn remove(&self, channel: &str, chat: &str, message: &str) {
        self.lock()
            .retain(|r| !(r.channel == channel && r.chat == chat && r.message == message));
    }
}
