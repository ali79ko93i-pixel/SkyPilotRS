use crate::actions::{parse_action_batch, DesktopActionBatch, SYSTEM_PROMPT};
use crate::config::{AppConfig, ProviderKind};
use reqwest::Client;
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone)]
pub struct HistoryTurn {
    pub step: usize,
    pub summary: String,
    pub screenshot_b64: Option<String>,
}

#[derive(Clone)]
pub struct ProviderClient {
    http: Client,
}

impl ProviderClient {
    pub fn new() -> Result<Self, String> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .pool_idle_timeout(Duration::from_secs(90))
            .pool_max_idle_per_host(8)
            .tcp_nodelay(true)
            .build()
            .map_err(|e| format!("reqwest client build: {e}"))?;
        Ok(Self { http })
    }

    pub async fn next_actions(
        &self,
        cfg: &AppConfig,
        goal: &str,
        history: &[HistoryTurn],
        current_jpeg_b64: &str,
    ) -> Result<(DesktopActionBatch, String), String> {
        let raw = self
            .call_raw(cfg, goal, history, Some(current_jpeg_b64), None)
            .await?;

        match parse_action_batch(&raw) {
            Ok(batch) => Ok((batch, raw)),
            Err(err) => {
                // Single fast repair retry without screenshot
                let repair_note = format!(
                    "Your previous JSON failed validation ({err}). Return ONLY corrected valid JSON matching the DesktopActionBatch schema. Previous output:\n{raw}"
                );
                let repaired = self.call_raw(cfg, goal, history, None, Some(&repair_note)).await?;
                let batch = parse_action_batch(&repaired)
                    .map_err(|e| format!("Parse failed after repair retry: {e}\nRaw: {repaired}"))?;
                Ok((batch, repaired))
            }
        }
    }

    async fn call_raw(
        &self,
        cfg: &AppConfig,
        goal: &str,
        history: &[HistoryTurn],
        current_jpeg_b64: Option<&str>,
        repair_note: Option<&str>,
    ) -> Result<String, String> {
        let base = cfg.base_url.trim_end_matches('/');
        let max_imgs = cfg.max_live_images.clamp(1, 3);

        // Build sliding-window summary of older steps + keep at most `max_imgs - 1` prior screenshots
        let mut prior_summary = String::new();
        let keep_from = history.len().saturating_sub(max_imgs.saturating_sub(1));
        for t in history {
            prior_summary.push_str(&format!("[step {}] {}\n", t.step, t.summary));
        }

        let user_text = if let Some(note) = repair_note {
            note.to_string()
        } else if prior_summary.is_empty() {
            format!("User goal: {goal}\nRespond with JSON only.")
        } else {
            format!("User goal: {goal}\nPrevious steps:\n{prior_summary}\nNow decide the next 1-5 actions. JSON only.")
        };

        let prior_imgs: Vec<&str> = history
            .iter()
            .skip(keep_from)
            .filter_map(|t| t.screenshot_b64.as_deref())
            .collect();

        match cfg.provider {
            ProviderKind::OpenAiChat => {
                let mut content = vec![json!({ "type": "text", "text": user_text })];
                for img in prior_imgs {
                    content.push(json!({
                        "type": "image_url",
                        "image_url": { "url": format!("data:image/jpeg;base64,{img}"), "detail": "auto" }
                    }));
                }
                if let Some(img) = current_jpeg_b64 {
                    content.push(json!({
                        "type": "image_url",
                        "image_url": { "url": format!("data:image/jpeg;base64,{img}"), "detail": "auto" }
                    }));
                }
                let body = json!({
                    "model": cfg.model,
                    "messages": [
                        { "role": "system", "content": SYSTEM_PROMPT },
                        { "role": "user", "content": content }
                    ],
                    "max_tokens": 512,
                    "temperature": 0.1
                });
                let url = format!("{base}/chat/completions");
                let key = if cfg.api_key.trim().is_empty() {
                    "ollama"
                } else {
                    cfg.api_key.trim()
                };
                let resp = self
                    .http
                    .post(&url)
                    .bearer_auth(key)
                    .json(&body)
                    .send()
                    .await
                    .map_err(|e| format!("HTTP error ({url}): {e}"))?;
                let status = resp.status();
                let val: Value = resp
                    .json()
                    .await
                    .map_err(|e| format!("Invalid JSON response ({status}): {e}"))?;
                if !status.is_success() {
                    return Err(format!("Provider HTTP {status}: {val}"));
                }
                val.pointer("/choices/0/message/content")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .ok_or_else(|| format!("Missing choices[0].message.content: {val}"))
            }

            ProviderKind::OpenAiResponses => {
                let mut content = vec![json!({ "type": "input_text", "text": user_text })];
                for img in prior_imgs {
                    content.push(json!({
                        "type": "input_image",
                        "image_url": format!("data:image/jpeg;base64,{img}"),
                        "detail": "auto"
                    }));
                }
                if let Some(img) = current_jpeg_b64 {
                    content.push(json!({
                        "type": "input_image",
                        "image_url": format!("data:image/jpeg;base64,{img}"),
                        "detail": "auto"
                    }));
                }
                let body = json!({
                    "model": cfg.model,
                    "instructions": SYSTEM_PROMPT,
                    "input": [{ "role": "user", "content": content }],
                    "max_output_tokens": 512,
                    "store": false
                });
                let url = format!("{base}/responses");
                let resp = self
                    .http
                    .post(&url)
                    .bearer_auth(cfg.api_key.trim())
                    .json(&body)
                    .send()
                    .await
                    .map_err(|e| format!("HTTP error ({url}): {e}"))?;
                let status = resp.status();
                let val: Value = resp
                    .json()
                    .await
                    .map_err(|e| format!("Invalid JSON response ({status}): {e}"))?;
                if !status.is_success() {
                    return Err(format!("Provider HTTP {status}: {val}"));
                }
                if let Some(t) = val.get("output_text").and_then(|v| v.as_str()) {
                    return Ok(t.to_string());
                }
                val.pointer("/output/0/content/0/text")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .ok_or_else(|| format!("Missing Responses API text output: {val}"))
            }

            ProviderKind::GeminiRest => {
                let mut parts = vec![json!({ "text": user_text })];
                for img in prior_imgs {
                    parts.push(json!({
                        "inline_data": { "mime_type": "image/jpeg", "data": img }
                    }));
                }
                if let Some(img) = current_jpeg_b64 {
                    parts.push(json!({
                        "inline_data": { "mime_type": "image/jpeg", "data": img }
                    }));
                }
                let body = json!({
                    "system_instruction": { "parts": [{ "text": SYSTEM_PROMPT }] },
                    "contents": [{ "role": "user", "parts": parts }],
                    "generationConfig": {
                        "response_mime_type": "application/json",
                        "temperature": 0.1,
                        "maxOutputTokens": 512
                    }
                });
                let url = format!("{base}/models/{}:generateContent", cfg.model.trim());
                let resp = self
                    .http
                    .post(&url)
                    .header("x-goog-api-key", cfg.api_key.trim())
                    .json(&body)
                    .send()
                    .await
                    .map_err(|e| format!("HTTP error ({url}): {e}"))?;
                let status = resp.status();
                let val: Value = resp
                    .json()
                    .await
                    .map_err(|e| format!("Invalid JSON response ({status}): {e}"))?;
                if !status.is_success() {
                    return Err(format!("Gemini HTTP {status}: {val}"));
                }
                val.pointer("/candidates/0/content/parts/0/text")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .ok_or_else(|| format!("Missing Gemini candidate text: {val}"))
            }

            ProviderKind::AnthropicMessages => {
                // Anthropic 2026-10-21: omit temperature/top_p/top_k (rejected with HTTP 400)
                let mut content = vec![json!({ "type": "text", "text": user_text })];
                for img in prior_imgs {
                    content.push(json!({
                        "type": "image",
                        "source": { "type": "base64", "media_type": "image/jpeg", "data": img }
                    }));
                }
                if let Some(img) = current_jpeg_b64 {
                    content.push(json!({
                        "type": "image",
                        "source": { "type": "base64", "media_type": "image/jpeg", "data": img }
                    }));
                }
                let body = json!({
                    "model": cfg.model,
                    "max_tokens": 1024,
                    "system": [{
                        "type": "text",
                        "text": SYSTEM_PROMPT,
                        "cache_control": { "type": "ephemeral" }
                    }],
                    "messages": [{ "role": "user", "content": content }]
                });
                let url = format!("{base}/messages");
                let resp = self
                    .http
                    .post(&url)
                    .header("x-api-key", cfg.api_key.trim())
                    .header("anthropic-version", "2026-10-21")
                    .json(&body)
                    .send()
                    .await
                    .map_err(|e| format!("HTTP error ({url}): {e}"))?;
                let status = resp.status();
                let val: Value = resp
                    .json()
                    .await
                    .map_err(|e| format!("Invalid JSON response ({status}): {e}"))?;
                if !status.is_success() {
                    return Err(format!("Anthropic HTTP {status}: {val}"));
                }
                if let Some(arr) = val.get("content").and_then(|v| v.as_array()) {
                    for item in arr {
                        if item.get("type").and_then(|t| t.as_str()) == Some("text") {
                            if let Some(s) = item.get("text").and_then(|t| t.as_str()) {
                                return Ok(s.to_string());
                            }
                        }
                    }
                }
                Err(format!("Missing Anthropic text block: {val}"))
            }
        }
    }
}
