use serde::{Deserialize, Serialize};

pub const SYSTEM_PROMPT: &str = r##"You are SkyPilotRS, a fast real-time Windows desktop assistant.
You receive a screenshot of the user's screen and a user goal (Arabic or English).
Respond ONLY with a valid JSON object matching this exact schema (no markdown fences, no extra prose):

{
  "thought": "short 1-line plan",
  "actions": [ ... 1 to 5 deterministic actions ... ]
}

Coordinates (x, y, x1, y1, x2, y2, w, h) are normalized integers in [0, 1000] relative to the screenshot.
Supported action types:
- {"type":"click","x":500,"y":500,"button":"left","modifiers":[]}
- {"type":"double_click","x":500,"y":500}
- {"type":"right_click","x":500,"y":500}
- {"type":"move","x":500,"y":500}
- {"type":"drag","x1":200,"y1":200,"x2":600,"y2":400}
- {"type":"scroll","x":500,"y":500,"delta_x":0,"delta_y":-360}
- {"type":"type_text","text":"hello أو مرحبا"}
- {"type":"hotkey","keys":["ctrl","c"]}
- {"type":"annotate","shape":"circle","x":500,"y":500,"w":80,"h":80,"label":"اضغط هنا","color":"#22D3EE","ttl_ms":3000}
- {"type":"wait","ms":400}
- {"type":"ask_confirm","risk":"delete","reason":"explanation for user","target_x":500,"target_y":500}
- {"type":"done","summary":"brief result summary in user language"}

Speed rules:
- Batch 2 to 5 deterministic visible steps in one turn (e.g. click input -> type_text -> hotkey Enter).
- If the user asks how to do something instead of asking you to click, use `annotate` then `done`.
- Always emit `ask_confirm` before deleting files, sending messages/emails, making purchases, or changing system security settings.
"##;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopActionBatch {
    pub thought: String,
    pub actions: Vec<AgentAction>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentAction {
    Click {
        x: i32,
        y: i32,
        #[serde(default = "default_left")]
        button: String,
        #[serde(default)]
        modifiers: Vec<String>,
    },
    DoubleClick {
        x: i32,
        y: i32,
    },
    RightClick {
        x: i32,
        y: i32,
    },
    Move {
        x: i32,
        y: i32,
    },
    Drag {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
    },
    Scroll {
        x: i32,
        y: i32,
        #[serde(default)]
        delta_x: i32,
        #[serde(default)]
        delta_y: i32,
    },
    TypeText {
        text: String,
    },
    Hotkey {
        keys: Vec<String>,
    },
    Annotate {
        shape: String,
        x: i32,
        y: i32,
        #[serde(default = "default_annot_size")]
        w: i32,
        #[serde(default = "default_annot_size")]
        h: i32,
        label: String,
        #[serde(default = "default_color")]
        color: String,
        #[serde(default = "default_ttl")]
        ttl_ms: u32,
    },
    Wait {
        ms: u64,
    },
    AskConfirm {
        risk: String,
        reason: String,
        #[serde(default)]
        target_x: Option<i32>,
        #[serde(default)]
        target_y: Option<i32>,
    },
    Done {
        summary: String,
    },
}

fn default_left() -> String {
    "left".to_string()
}
fn default_annot_size() -> i32 {
    80
}
fn default_color() -> String {
    "#22D3EE".to_string()
}
fn default_ttl() -> u32 {
    3000
}

#[derive(Debug, Clone, Copy)]
pub struct MonitorRect {
    pub origin_x: i32,
    pub origin_y: i32,
    pub width: i32,
    pub height: i32,
}

impl MonitorRect {
    pub fn norm_to_phys(&self, nx: i32, ny: i32) -> Result<(i32, i32), String> {
        if !(0..=1000).contains(&nx) || !(0..=1000).contains(&ny) {
            return Err(format!("Coordinates out of 0..1000 bounds: ({nx}, {ny})"));
        }
        let max_x = self.origin_x + self.width.saturating_sub(1);
        let max_y = self.origin_y + self.height.saturating_sub(1);
        let px = self.origin_x + ((nx as f64 / 1000.0) * self.width.saturating_sub(1) as f64).round() as i32;
        let py = self.origin_y + ((ny as f64 / 1000.0) * self.height.saturating_sub(1) as f64).round() as i32;
        Ok((px.clamp(self.origin_x, max_x), py.clamp(self.origin_y, max_y)))
    }
}

pub fn summarize_action(action: &AgentAction) -> String {
    match action {
        AgentAction::Click { x, y, button, .. } => format!("click({button},{x},{y})"),
        AgentAction::DoubleClick { x, y } => format!("double_click({x},{y})"),
        AgentAction::RightClick { x, y } => format!("right_click({x},{y})"),
        AgentAction::Move { x, y } => format!("move({x},{y})"),
        AgentAction::Drag { x1, y1, x2, y2 } => format!("drag({x1},{y1}->{x2},{y2})"),
        AgentAction::Scroll { x, y, delta_y, .. } => format!("scroll({x},{y},{delta_y})"),
        AgentAction::TypeText { text } => {
            let short: String = text.chars().take(24).collect();
            format!("type(\"{short}\")")
        }
        AgentAction::Hotkey { keys } => format!("hotkey({})", keys.join("+")),
        AgentAction::Annotate { shape, label, x, y, .. } => format!("annotate({shape},{x},{y},{label})"),
        AgentAction::Wait { ms } => format!("wait({ms}ms)"),
        AgentAction::AskConfirm { risk, reason, .. } => format!("ask_confirm({risk}: {reason})"),
        AgentAction::Done { summary } => format!("done({summary})"),
    }
}

/// Strict JSON parser with markdown-fence stripping and outermost balanced brace extraction.
pub fn parse_action_batch(raw: &str) -> Result<DesktopActionBatch, String> {
    let trimmed = raw.trim();
    if let Ok(b) = serde_json::from_str::<DesktopActionBatch>(trimmed) {
        return validate_batch(b);
    }

    let stripped = strip_fences(trimmed);
    if let Ok(b) = serde_json::from_str::<DesktopActionBatch>(stripped) {
        return validate_batch(b);
    }

    if let Some(slice) = extract_outer_json_object(stripped) {
        match serde_json::from_str::<DesktopActionBatch>(slice) {
            Ok(b) => return validate_batch(b),
            Err(e) => return Err(format!("JSON schema mismatch: {e}")),
        }
    }

    Err("No valid JSON object found in model output".to_string())
}

fn validate_batch(b: DesktopActionBatch) -> Result<DesktopActionBatch, String> {
    if b.actions.is_empty() {
        return Err("Action batch is empty".to_string());
    }
    if b.actions.len() > 8 {
        return Err(format!("Too many actions in batch: {}", b.actions.len()));
    }
    Ok(b)
}

fn strip_fences(s: &str) -> &str {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix("```json") {
        rest.trim().strip_suffix("```").unwrap_or(rest).trim()
    } else if let Some(rest) = s.strip_prefix("```") {
        rest.trim().strip_suffix("```").unwrap_or(rest).trim()
    } else {
        s
    }
}

fn extract_outer_json_object(s: &str) -> Option<&str> {
    let start = s.find('{')?;
    let bytes = s.as_bytes();
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escape = false;
    for (idx, &ch) in bytes.iter().enumerate().skip(start) {
        if in_str {
            if escape {
                escape = false;
            } else if ch == b'\\' {
                escape = true;
            } else if ch == b'"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            b'"' => in_str = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&s[start..=idx]);
                }
            }
            _ => {}
        }
    }
    None
}
