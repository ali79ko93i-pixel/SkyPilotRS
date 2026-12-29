use crate::actions::AgentAction;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct SafetyFlags {
    pub running: Arc<AtomicBool>,
    pub paused: Arc<AtomicBool>,
    pub aborted: Arc<AtomicBool>,
}

impl SafetyFlags {
    pub fn start_session(&self) {
        self.aborted.store(false, Ordering::Release);
        self.paused.store(false, Ordering::Release);
        self.running.store(true, Ordering::Release);
    }

    pub fn pause(&self) {
        self.paused.store(true, Ordering::Release);
    }

    pub fn resume(&self) {
        self.paused.store(false, Ordering::Release);
    }

    pub fn abort(&self) {
        self.aborted.store(true, Ordering::Release);
        self.running.store(false, Ordering::Release);
        self.paused.store(false, Ordering::Release);
    }

    pub fn finish(&self) {
        self.running.store(false, Ordering::Release);
        self.paused.store(false, Ordering::Release);
    }

    pub fn is_aborted(&self) -> bool {
        self.aborted.load(Ordering::Acquire)
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }
}

pub enum GateDecision {
    Allow,
    RequireConfirm(String),
}

/// Client-enforced safety gate — never relies solely on the model.
pub fn check_action(action: &AgentAction) -> GateDecision {
    match action {
        AgentAction::AskConfirm { risk, reason, .. } => {
            GateDecision::RequireConfirm(format!("[{risk}] {reason}"))
        }
        AgentAction::Hotkey { keys } => {
            let norm: Vec<String> = keys.iter().map(|k| k.to_ascii_lowercase()).collect();
            let has_win = norm.iter().any(|k| k == "win" || k == "super" || k == "meta");
            let has_ctrl = norm.iter().any(|k| k == "ctrl" || k == "control");
            let has_alt = norm.iter().any(|k| k == "alt");
            let has_del = norm.iter().any(|k| k == "del" || k == "delete");
            let has_r = norm.iter().any(|k| k == "r");
            if (has_win && has_r) || (has_ctrl && has_alt && has_del) {
                GateDecision::RequireConfirm(format!(
                    "اختصار نظام حساس يتطلب تأكيدك: {}",
                    keys.join("+")
                ))
            } else {
                GateDecision::Allow
            }
        }
        _ => GateDecision::Allow,
    }
}
