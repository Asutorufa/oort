//! Which deliveries may run now: at most `max_concurrent` per trigger, and one per entity, in
//! the order they came.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

/// Deliveries waiting per trigger at most.
const MAX_WAITING: usize = 100;

#[derive(Default)]
struct Line {
    next: u64,
    waiting: Vec<(u64, Option<String>)>,
    running: Vec<(u64, Option<String>)>,
}

impl Line {
    fn ready(&self, ticket: u64, max: usize) -> bool {
        if self.running.len() >= max {
            return false;
        }
        let Some(at) = self.waiting.iter().position(|(t, _)| *t == ticket) else {
            return false;
        };
        let entity = &self.waiting[at].1;
        let blocks = |(_, e): &(u64, Option<String>)| e.is_some() && e == entity;
        !self.running.iter().any(blocks) && !self.waiting[..at].iter().any(blocks)
    }
}

#[derive(Default)]
pub struct Queue {
    lines: Mutex<BTreeMap<String, Line>>,
    changed: Notify,
}

/// A place in the queue. Dropping it lets the next one in.
pub struct Ticket {
    queue: Arc<Queue>,
    trigger: String,
    id: u64,
    max: usize,
}

impl Queue {
    fn lines(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Line>> {
        self.lines.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `None` when too many wait already.
    pub fn join(
        self: &Arc<Self>,
        trigger: &str,
        entity: Option<String>,
        max: usize,
    ) -> Option<Ticket> {
        let mut lines = self.lines();
        let line = lines.entry(trigger.to_string()).or_default();
        if line.waiting.len() >= MAX_WAITING {
            return None;
        }
        line.next += 1;
        let id = line.next;
        line.waiting.push((id, entity));
        Some(Ticket {
            queue: self.clone(),
            trigger: trigger.to_string(),
            id,
            max: max.max(1),
        })
    }
}

impl Ticket {
    pub async fn wait(&self) {
        loop {
            let changed = self.queue.changed.notified();
            tokio::pin!(changed);
            // Registered before looking, so a change in between is not missed.
            changed.as_mut().enable();
            {
                let mut lines = self.queue.lines();
                let line = lines.entry(self.trigger.clone()).or_default();
                if line.ready(self.id, self.max) {
                    let at = line.waiting.iter().position(|(t, _)| *t == self.id);
                    if let Some(at) = at {
                        let entry = line.waiting.remove(at);
                        line.running.push(entry);
                    }
                    return;
                }
            }
            changed.await;
        }
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut lines = self.queue.lines();
        if let Some(line) = lines.get_mut(&self.trigger) {
            line.waiting.retain(|(t, _)| *t != self.id);
            line.running.retain(|(t, _)| *t != self.id);
        }
        drop(lines);
        self.queue.changed.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    async fn starts(t: &Ticket) -> bool {
        tokio::time::timeout(Duration::from_millis(20), t.wait())
            .await
            .is_ok()
    }

    #[tokio::test]
    async fn limits_runs_and_keeps_an_entity_in_order() {
        let q = Arc::new(Queue::default());
        let join = |e: &str| q.join("t", Some(e.into()), 2).unwrap();
        let (a1, a2, b, c) = (join("a"), join("a"), join("b"), join("c"));
        assert!(starts(&a1).await);
        assert!(!starts(&a2).await, "one run per entity");
        assert!(starts(&b).await);
        assert!(!starts(&c).await, "two at once");
        drop(a1);
        assert!(starts(&a2).await);
        assert!(!starts(&c).await);
        drop(b);
        assert!(starts(&c).await);
        // Another trigger has its own line.
        assert!(starts(&q.join("u", Some("a".into()), 1).unwrap()).await);
    }
}
