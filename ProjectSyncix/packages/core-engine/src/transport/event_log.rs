//! The last changes the core told the editor about, numbered, for `syncix watch`.
//!
//! The editor channel is a broadcast: a CLI that connects later would see nothing of what
//! came before. This keeps the most recent events so a watcher can ask "what came after
//! number N" and wait for the next one.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use tokio::sync::Notify;

const KEEP: usize = 1000;

/// Events the watcher has no use for: whole-tree resends and the editor's own housekeeping.
const SKIPPED: &[&str] = &["FULL_SYNC", "GET_TREE", "TREE", "PONG"];

#[derive(Default)]
pub struct EventLog {
    events: Mutex<VecDeque<(u64, serde_json::Value)>>,
    next: Mutex<u64>,
    arrived: Notify,
}

impl EventLog {
    pub fn record(&self, text: &str) {
        let Ok(event) = serde_json::from_str::<serde_json::Value>(text) else { return };
        let kind = event.get("event_type").and_then(|t| t.as_str()).unwrap_or("");
        if kind.is_empty() || SKIPPED.contains(&kind) {
            return;
        }
        let seq = {
            let mut next = self.next.lock().unwrap();
            *next += 1;
            *next
        };
        let mut events = self.events.lock().unwrap();
        events.push_back((seq, event));
        while events.len() > KEEP {
            events.pop_front();
        }
        drop(events);
        self.arrived.notify_waiters();
    }

    pub fn latest(&self) -> u64 {
        *self.next.lock().unwrap()
    }

    fn after(&self, since: u64) -> Vec<serde_json::Value> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|(seq, _)| *seq > since)
            .map(|(seq, event)| serde_json::json!({ "seq": seq, "event": event }))
            .collect()
    }

    /// Events after `since`, waiting up to `wait` for the first one.
    pub async fn wait_after(&self, since: u64, wait: Duration) -> Vec<serde_json::Value> {
        let arrived = self.arrived.notified();
        let found = self.after(since);
        if !found.is_empty() || wait.is_zero() {
            return found;
        }
        let _ = tokio::time::timeout(wait, arrived).await;
        self.after(since)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_watcher_gets_what_came_after_its_number() {
        let log = EventLog::default();
        log.record(r#"{"event_type":"INSTANCE_CREATED","data":{"name":"Box"}}"#);
        log.record(r#"{"event_type":"FULL_SYNC","data":{}}"#);
        log.record("not json");
        log.record(r#"{"event_type":"INSTANCE_REMOVED","data":{"id":"x"}}"#);
        assert_eq!(log.latest(), 2);
        let after_first = log.wait_after(1, Duration::ZERO).await;
        assert_eq!(after_first.len(), 1);
        assert_eq!(after_first[0]["event"]["event_type"], "INSTANCE_REMOVED");
        assert!(log.wait_after(2, Duration::from_millis(20)).await.is_empty());
    }
}
