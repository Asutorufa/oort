//! One thing at a time per chat: a message from it, or one the bot sends by itself (#293).
//! Otherwise what the bot decided to say could go out just after the user wrote something else.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use tokio::sync::OwnedMutexGuard;

type Key = (String, String, String);

#[derive(Default)]
pub(super) struct Turns(Mutex<BTreeMap<Key, Arc<tokio::sync::Mutex<()>>>>);

impl Turns {
    /// Waits until the chat is free, and holds it until the guard is dropped.
    pub async fn take(&self, channel: &str, chat: &str, thread: &str) -> OwnedMutexGuard<()> {
        let lock = {
            let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
            // Chats nobody holds or waits for.
            all.retain(|_, l| Arc::strong_count(l) > 1);
            all.entry((channel.into(), chat.into(), thread.into()))
                .or_default()
                .clone()
        };
        lock.lock_owned().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn a_chat_is_held_until_its_guard_goes() {
        let t = Turns::default();
        let held = t.take("c", "1", "").await;
        let other = t.take("c", "2", "").await;
        let wait = |ms| Duration::from_millis(ms);
        assert!(
            tokio::time::timeout(wait(20), t.take("c", "1", ""))
                .await
                .is_err()
        );
        drop((held, other));
        let again = tokio::time::timeout(wait(20), t.take("c", "1", "")).await;
        assert!(again.is_ok());
        drop(again);
        drop(t.take("c", "3", "").await);
        assert_eq!(t.0.lock().unwrap().len(), 1);
    }
}
