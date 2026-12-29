use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProviderKind {
    OpenAiChat,
    OpenAiResponses,
    GeminiRest,
    AnthropicMessages,
}

impl ProviderKind {
    pub fn label(self) -> &'static str {
        match self {
            ProviderKind::OpenAiChat => "OpenAI Chat (OpenRouter / Groq / Ollama / LM Studio)",
            ProviderKind::OpenAiResponses => "OpenAI Responses (GPT-5.4 / GPT-6)",
            ProviderKind::GeminiRest => "Google Gemini REST",
            ProviderKind::AnthropicMessages => "Anthropic Messages (Claude 5.x)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelPreset {
    pub label: &'static str,
    pub provider: ProviderKind,
    pub base_url: &'static str,
    pub model: &'static str,
}

pub const MODEL_PRESETS: &[ModelPreset] = &[
    ModelPreset {
        label: "OpenAI gpt-5.4-mini (سريع ودقيق)",
        provider: ProviderKind::OpenAiResponses,
        base_url: "https://api.openai.com/v1",
        model: "gpt-5.4-mini",
    },
    ModelPreset {
        label: "OpenAI gpt-6-luna:fast (فائق السرعة)",
        provider: ProviderKind::OpenAiResponses,
        base_url: "https://api.openai.com/v1",
        model: "gpt-6-luna:fast",
    },
    ModelPreset {
        label: "Gemini gemini-3.5-flash-lite",
        provider: ProviderKind::GeminiRest,
        base_url: "https://generativelanguage.googleapis.com/v1beta",
        model: "gemini-3.5-flash-lite",
    },
    ModelPreset {
        label: "Gemini gemini-3.8-flash",
        provider: ProviderKind::GeminiRest,
        base_url: "https://generativelanguage.googleapis.com/v1beta",
        model: "gemini-3.8-flash",
    },
    ModelPreset {
        label: "Anthropic claude-haiku-5-5",
        provider: ProviderKind::AnthropicMessages,
        base_url: "https://api.anthropic.com/v1",
        model: "claude-haiku-5-5",
    },
    ModelPreset {
        label: "Anthropic claude-sonnet-5-6",
        provider: ProviderKind::AnthropicMessages,
        base_url: "https://api.anthropic.com/v1",
        model: "claude-sonnet-5-6",
    },
    ModelPreset {
        label: "OpenRouter (أي نموذج رؤية)",
        provider: ProviderKind::OpenAiChat,
        base_url: "https://openrouter.ai/api/v1",
        model: "google/gemini-3.5-flash-lite",
    },
    ModelPreset {
        label: "Groq (سريع جداً)",
        provider: ProviderKind::OpenAiChat,
        base_url: "https://api.groq.com/openai/v1",
        model: "qwen/qwen3.8-27b",
    },
    ModelPreset {
        label: "Ollama محلي (qwen3-vl:8b)",
        provider: ProviderKind::OpenAiChat,
        base_url: "http://localhost:11434/v1",
        model: "qwen3-vl:8b",
    },
    ModelPreset {
        label: "LM Studio محلي",
        provider: ProviderKind::OpenAiChat,
        base_url: "http://localhost:1234/v1",
        model: "local-model",
    },
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub provider: ProviderKind,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    pub max_capture_edge: u32,
    pub jpeg_quality: u8,
    pub mouse_speed_ms: u64,
    pub max_steps: usize,
    pub max_live_images: usize,
    pub pause_on_mouse_move: bool,
    pub show_overlay: bool,
    pub stt_base_url: String,
    pub stt_model: String,
    pub stt_api_key: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            provider: ProviderKind::GeminiRest,
            base_url: "https://generativelanguage.googleapis.com/v1beta".to_string(),
            model: "gemini-3.5-flash-lite".to_string(),
            api_key: String::new(),
            max_capture_edge: 1280,
            jpeg_quality: 70,
            mouse_speed_ms: 80,
            max_steps: 30,
            max_live_images: 2,
            pause_on_mouse_move: true,
            show_overlay: true,
            stt_base_url: "https://api.openai.com/v1".to_string(),
            stt_model: "whisper-1".to_string(),
            stt_api_key: String::new(),
        }
    }
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
        let base = std::env::var("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."));
        base.join("SkyPilotRS").join("config.json")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<AppConfig>(&text) {
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create_dir_all: {e}"))?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| format!("serialize: {e}"))?;
        fs::write(&path, json).map_err(|e| format!("write config: {e}"))
    }

    pub fn apply_preset(&mut self, preset: &ModelPreset) {
        self.provider = preset.provider;
        self.base_url = preset.base_url.to_string();
        self.model = preset.model.to_string();
    }
}
