//! Cancellation is registered before entering the blocking pool. Only the
//! final, non-blocking handoff shares this lock with cancellation.
use super::*;
use std::sync::{MutexGuard, Weak};

static GATES: Mutex<Vec<Weak<Gate>>> = Mutex::new(Vec::new());
#[derive(Default)]
pub(super) struct Flags {
    pub plan: String,
    pub all: bool,
    pub stopped: HashSet<String>,
    pub sent: HashSet<String>,
}
impl Flags {
    pub fn check(&self, item: &str) -> Result<()> {
        ensure!(!self.all && !self.stopped.contains(item), "已停止复评");
        Ok(())
    }
}
pub(crate) struct Gate {
    session: String,
    flags: Mutex<Flags>,
}
impl Gate {
    pub(super) fn lock(&self) -> Result<MutexGuard<'_, Flags>> {
        self.flags
            .lock()
            .map_err(|_| anyhow::anyhow!("复评授权已失效"))
    }
    pub(super) fn live(&self, item: &str) -> bool {
        self.lock().is_ok_and(|v| v.check(item).is_ok())
    }
    pub(super) fn handoff<T: Send + 'static>(
        &self,
        item: &str,
        send: impl FnOnce() -> T + Send + 'static,
    ) -> Result<std::thread::JoinHandle<T>> {
        let mut flags = self.lock()?;
        flags.check(item)?;
        ensure!(flags.sent.insert(item.to_owned()), "此组已交付");
        Ok(std::thread::Builder::new()
            .name("static-photo-review".into())
            .spawn(send)?)
    }
}
pub(crate) fn queued(req: &Value) -> Option<Arc<Gate>> {
    let action = req["action"].as_str()?;
    let session = req["session"].as_str()?;
    if action == "review_preview" {
        let new = Arc::new(Gate {
            session: session.into(),
            flags: Default::default(),
        });
        let mut gates = GATES.lock().unwrap_or_else(|e| e.into_inner());
        gates.retain(|w| w.strong_count() != 0);
        gates.push(Arc::downgrade(&new));
        return Some(new);
    }
    match action {
        "review_end" | "review_cancel" => {
            if let Some(plan) = req["plan_id"].as_str() {
                revoke(Some(session), Some(plan), req["request_id"].as_str());
            }
        }
        "close" | "review_reset" | "review_configure" | "review_exclude" | "analysis_train" => {
            revoke(Some(session), None, None)
        }
        "analysis_edit" if req["edit"]["action"] != "resume" => revoke(Some(session), None, None),
        _ => {}
    }
    None
}
pub(super) fn revoke(session: Option<&str>, plan: Option<&str>, item: Option<&str>) {
    let mut gates = GATES.lock().unwrap_or_else(|e| e.into_inner());
    gates.retain(|weak| {
        let Some(gate) = weak.upgrade() else {
            return false;
        };
        if session.is_none_or(|s| s == gate.session) {
            let mut flags = gate.flags.lock().unwrap_or_else(|e| e.into_inner());
            if plan.is_none_or(|p| p == flags.plan) {
                if let Some(item) = item.filter(|item| !flags.sent.contains(*item)) {
                    flags.stopped.insert(item.to_string());
                } else {
                    flags.all = true;
                }
            }
        }
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancellations_union_across_the_queue_and_between_requests() -> Result<()> {
        let session = id();
        let gate = queued(&json!({"action":"review_preview","session":session})).unwrap();
        let plan = id();
        gate.lock()?.plan = plan.clone();
        for key in ["a", "b", "a"] {
            queued(
                &json!({"action":"review_cancel","session":session,"plan_id":plan,"request_id":key}),
            );
        }
        let sent = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let call = |item: &str| {
            let count = sent.clone();
            gate.handoff(item, move || {
                count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            })
        };
        assert!(call("a").is_err() && call("b").is_err());
        call("c")?.join().unwrap();
        assert!(call("c").is_err());
        revoke(Some(&session), Some(&plan), None);
        assert!(call("d").is_err());
        assert_eq!(sent.load(std::sync::atomic::Ordering::Relaxed), 1);
        Ok(())
    }
}
