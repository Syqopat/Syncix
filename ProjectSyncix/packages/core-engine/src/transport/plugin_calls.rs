//! Calls to other Studio plugins that are waiting for their answer.
//!
//! A call goes out through the outbox and its answer comes back on another request
//! (/sync/push), so the two are paired by request id. These messages never reach the
//! message loop: they change neither the tree nor the disk.

use std::collections::HashMap;
use std::sync::Mutex;

use tokio::sync::oneshot;

#[derive(Default)]
pub struct PluginCalls {
    waiting: Mutex<HashMap<String, oneshot::Sender<serde_json::Value>>>,
}

impl PluginCalls {
    pub fn register(&self, request_id: &str) -> oneshot::Receiver<serde_json::Value> {
        let (tx, rx) = oneshot::channel();
        self.waiting.lock().unwrap().insert(request_id.to_string(), tx);
        rx
    }

    /// Hands an answer to its caller. False when nobody waits for it: an unknown id, or
    /// an answer that came after the caller gave up.
    pub fn complete(&self, request_id: &str, answer: serde_json::Value) -> bool {
        match self.waiting.lock().unwrap().remove(request_id) {
            Some(tx) => tx.send(answer).is_ok(),
            None => false,
        }
    }

    pub fn forget(&self, request_id: &str) {
        self.waiting.lock().unwrap().remove(request_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_reaches_its_caller_once() {
        let calls = PluginCalls::default();
        let mut rx = calls.register("a");
        assert!(calls.complete("a", serde_json::json!(1)));
        assert_eq!(rx.try_recv().unwrap(), serde_json::json!(1));
        assert!(!calls.complete("a", serde_json::json!(2)));
    }

    #[test]
    fn an_unknown_or_late_answer_is_dropped() {
        let calls = PluginCalls::default();
        assert!(!calls.complete("nobody", serde_json::json!(1)));
        let _rx = calls.register("b");
        calls.forget("b");
        assert!(!calls.complete("b", serde_json::json!(1)));
    }
}
