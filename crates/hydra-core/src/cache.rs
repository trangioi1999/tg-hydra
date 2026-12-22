//! Per-key queues, and a short in-memory cache of finished Kiro answers: clients resend
//! identical requests after a dropped connection, and each resend would be charged again.
use crate::app::lock;
use crate::protocol::to_json;
use crate::upstream_stream::Completion;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::OwnedMutexGuard;

type Queues = Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>;

/// Per-key locks; waiters get their turn in order of arrival.
#[derive(Default)]
pub struct Locks(Queues);

/// Removes the queue once nobody holds or waits for it (also when a waiter gives up).
struct Slot {
    queues: Queues,
    key: String,
    queue: Arc<tokio::sync::Mutex<()>>,
}
impl Drop for Slot {
    fn drop(&mut self) {
        let mut queues = lock(&self.queues);
        // One count is the map's, one is this slot's.
        if Arc::strong_count(&self.queue) <= 2 {
            queues.remove(&self.key);
        }
    }
}
/// Holding a key; released when dropped. The guard is dropped before the slot.
pub struct Held {
    _guard: OwnedMutexGuard<()>,
    _slot: Slot,
}

impl Locks {
    pub async fn acquire(&self, key: &str) -> Held {
        let queue = lock(&self.0).entry(key.to_owned()).or_default().clone();
        let slot = Slot {
            queues: self.0.clone(),
            key: key.to_owned(),
            queue,
        };
        let guard = slot.queue.clone().lock_owned().await;
        Held {
            _guard: guard,
            _slot: slot,
        }
    }
}

const MAX_ENTRIES: usize = 32;
const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub struct Cache(Mutex<HashMap<String, (Completion, Instant)>>);

impl Cache {
    pub fn get(&self, key: &str) -> Option<Completion> {
        let entries = lock(&self.0);
        entries
            .get(key)
            .filter(|(_, until)| *until > Instant::now())
            .map(|(c, _)| c.clone())
    }
    pub fn put(&self, key: String, mut answer: Completion, ttl: Duration) {
        let tools: usize = answer.tools.iter().map(|t| to_json(&t.arguments).len()).sum();
        if answer.text.len() + tools > MAX_BYTES {
            return;
        }
        // A replay costs nothing.
        answer.usage.reported_credits = None;
        answer.usage.context_percent = None;
        answer.terminal = true;
        let now = Instant::now();
        let mut entries = lock(&self.0);
        entries.retain(|_, (_, until)| *until > now);
        if entries.len() >= MAX_ENTRIES
            && let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, (_, until))| *until)
                .map(|(k, _)| k.clone())
        {
            entries.remove(&oldest);
        }
        entries.insert(key, (answer, now + ttl));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn waiters_go_in_order_and_queues_disappear() {
        let locks = Arc::new(Locks::default());
        let order = Arc::new(Mutex::new(vec![]));
        let first = locks.acquire("k").await;
        let mut tasks = vec![];
        for i in 0..3 {
            let (l, o) = (locks.clone(), order.clone());
            tasks.push(tokio::spawn(async move {
                let _held = l.acquire("k").await;
                lock(&o).push(i);
            }));
            tokio::task::yield_now().await;
        }
        // One that gives up does not block the others.
        assert!(
            tokio::time::timeout(Duration::from_millis(5), locks.acquire("k"))
                .await
                .is_err()
        );
        drop(first);
        for t in tasks {
            t.await.unwrap();
        }
        assert_eq!(*lock(&order), [0, 1, 2]);
        assert!(lock(&locks.0).is_empty());
    }

    #[test]
    fn answers_expire_and_the_oldest_makes_room() {
        let c = Cache::default();
        c.put("gone".into(), Completion::new(1), Duration::ZERO);
        assert!(c.get("gone").is_none());
        for i in 0..40u64 {
            c.put(format!("k{i}"), Completion::new(1), Duration::from_secs(60 + i));
        }
        assert!(c.get("k0").is_none() && c.get("k39").is_some());
        assert_eq!(lock(&c.0).len(), MAX_ENTRIES);
    }
}
