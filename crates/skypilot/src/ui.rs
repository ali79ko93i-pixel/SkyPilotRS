use crate::actions::{summarize_action, AgentAction};
use crate::capture::capture_primary_monitor;
use crate::config::{AppConfig, ProviderKind, MODEL_PRESETS};
use crate::input::execute_action;
use crate::overlay::{OverlayAnnotation, OverlayHandle};
use crate::providers::{HistoryTurn, ProviderClient};
use crate::safety::{check_action, GateDecision, SafetyFlags};
use crate::theme::{
    ar, card_frame, status_pill, ACCENT_AMBER, ACCENT_CYAN, ACCENT_GREEN, ACCENT_RED, BG_DEEP,
    TEXT_MUTED, TEXT_PRIMARY,
};
use crate::voice::{transcribe_wav, VoiceRecorder};
use eframe::egui;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub enum AgentEvent {
    Log(String),
    Status(String),
    NeedConfirm { reason: String },
    Finished(String),
    Transcribed(String),
    VoiceError(String),
}

pub struct SkyPilotApp {
    cfg: AppConfig,
    goal: String,
    logs: Vec<String>,
    status_text: String,
    pending_confirm: Option<String>,
    confirm_tx: Option<Sender<bool>>,
    flags: SafetyFlags,
    overlay: OverlayHandle,
    event_tx: Sender<AgentEvent>,
    event_rx: Receiver<AgentEvent>,
    runtime: tokio::runtime::Runtime,
    client: Option<ProviderClient>,
    recorder: Option<VoiceRecorder>,
    show_settings: bool,
    save_msg: String,
}

impl SkyPilotApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        cfg: AppConfig,
        flags: SafetyFlags,
        overlay: OverlayHandle,
    ) -> Self {
        crate::theme::apply_theme(&cc.egui_ctx);
        let (event_tx, event_rx) = mpsc::channel();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(2)
            .build()
            .expect("tokio runtime");
        let client = ProviderClient::new().ok();

        Self {
            cfg,
            goal: String::new(),
            logs: vec!["SkyPilotRS v1.0 جاهز — اربط أي نموذج ذكاء اصطناعي ثم اكتب أو انطق مهمتك.".to_string()],
            status_text: "جاهز".to_string(),
            pending_confirm: None,
            confirm_tx: None,
            flags,
            overlay,
            event_tx,
            event_rx,
            runtime,
            client,
            recorder: None,
            show_settings: true,
            save_msg: String::new(),
        }
    }

    fn start_agent(&mut self) {
        let goal = self.goal.trim().to_string();
        if goal.is_empty() {
            self.logs.push("أدخل مهمة أولاً قبل التشغيل.".to_string());
            return;
        }
        if self.cfg.provider != ProviderKind::OpenAiChat && self.cfg.api_key.trim().is_empty() {
            self.logs.push("أدخل مفتاح API للنموذج المختار في الإعدادات أولاً.".to_string());
            return;
        }
        let Some(client) = self.client.clone() else {
            self.logs.push("تعذّر تهيئة عميل الشبكة.".to_string());
            return;
        };

        let (confirm_tx, confirm_rx) = mpsc::channel::<bool>();
        self.confirm_tx = Some(confirm_tx);
        self.pending_confirm = None;
        self.flags.start_session();
        self.status_text = "يعمل...".to_string();
        self.logs.push(format!("▶ بدء المهمة: {goal}"));

        let cfg = self.cfg.clone();
        let flags = self.flags.clone();
        let overlay = self.overlay.clone();
        let tx = self.event_tx.clone();

        self.runtime.spawn(async move {
            let mut history: Vec<HistoryTurn> = Vec::new();
            let mut last_hash: u64 = 0;

            for step in 1..=cfg.max_steps {
                if flags.is_aborted() {
                    let _ = tx.send(AgentEvent::Finished("تم الإيقاف الفوري.".to_string()));
                    return;
                }
                while flags.is_paused() {
                    if flags.is_aborted() {
                        let _ = tx.send(AgentEvent::Finished("تم الإيقاف الفوري.".to_string()));
                        return;
                    }
                    let _ = tx.send(AgentEvent::Status("متوقف مؤقتاً (حُرك الماوس)".to_string()));
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }

                let t_cap = Instant::now();
                let max_edge = cfg.max_capture_edge;
                let quality = cfg.jpeg_quality;
                let cap_res = tokio::task::spawn_blocking(move || capture_primary_monitor(max_edge, quality))
                    .await
                    .unwrap_or_else(|e| Err(format!("capture task join: {e}")));

                let frame = match cap_res {
                    Ok(f) => f,
                    Err(e) => {
                        let _ = tx.send(AgentEvent::Finished(format!("خطأ الالتقاط: {e}")));
                        flags.finish();
                        return;
                    }
                };
                let cap_ms = t_cap.elapsed().as_millis();
                if step > 1 && frame.hash == last_hash {
                    tokio::time::sleep(Duration::from_millis(160)).await;
                }
                last_hash = frame.hash;

                let _ = tx.send(AgentEvent::Status(format!("خطوة {step}/{}: يفكر...", cfg.max_steps)));
                let t_llm = Instant::now();
                let res = client.next_actions(&cfg, &goal, &history, &frame.jpeg_b64).await;
                let llm_ms = t_llm.elapsed().as_millis();

                let (batch, _) = match res {
                    Ok(ok) => ok,
                    Err(e) => {
                        let _ = tx.send(AgentEvent::Finished(format!("خطأ النموذج: {e}")));
                        flags.finish();
                        return;
                    }
                };

                let kb = frame.raw_jpeg_bytes / 1024;
                let _ = tx.send(AgentEvent::Log(format!(
                    "[خطوة {step}] التقاط {cap_ms}ms ({kb}KB) | نموذج {llm_ms}ms | {}",
                    batch.thought
                )));

                let mut step_summaries = Vec::new();
                let mut finished = false;

                for action in &batch.actions {
                    if flags.is_aborted() {
                        let _ = tx.send(AgentEvent::Finished("تم الإيقاف الفوري.".to_string()));
                        return;
                    }

                    // Enforce pre-action safety gate
                    if let GateDecision::RequireConfirm(reason) = check_action(action) {
                        let _ = tx.send(AgentEvent::NeedConfirm { reason: reason.clone() });
                        // Poll channel without holding non-Send across await
                        let decision = loop {
                            if flags.is_aborted() {
                                break false;
                            }
                            match confirm_rx.try_recv() {
                                Ok(v) => break v,
                                Err(mpsc::TryRecvError::Empty) => {
                                    tokio::time::sleep(Duration::from_millis(80)).await;
                                }
                                Err(mpsc::TryRecvError::Disconnected) => break false,
                            }
                        };
                        if !decision {
                            let _ = tx.send(AgentEvent::Finished("ألغى المستخدم الإجراء الحساس.".to_string()));
                            flags.finish();
                            return;
                        }
                        if matches!(action, AgentAction::AskConfirm { .. }) {
                            step_summaries.push(format!("confirmed({reason})"));
                            continue;
                        }
                    }

                    match action {
                        AgentAction::Annotate {
                            shape, x, y, w, h, label, color, ttl_ms,
                        } => {
                            if cfg.show_overlay {
                                overlay.show(OverlayAnnotation::from_action(
                                    shape, *x, *y, *w, *h, label, color, *ttl_ms,
                                ));
                            }
                        }
                        AgentAction::Done { summary } => {
                            let _ = tx.send(AgentEvent::Finished(format!("✔ تم: {summary}")));
                            flags.finish();
                            finished = true;
                            break;
                        }
                        other => {
                            let mon = frame.monitor;
                            let act = other.clone();
                            let speed = cfg.mouse_speed_ms;
                            let exec_res = tokio::task::spawn_blocking(move || execute_action(&act, mon, speed))
                                .await
                                .unwrap_or_else(|e| Err(format!("input join: {e}")));
                            if let Err(e) = exec_res {
                                let _ = tx.send(AgentEvent::Log(format!("⚠ تعذّر التنفيذ: {e}")));
                            }
                        }
                    }
                    step_summaries.push(summarize_action(action));
                }

                if finished {
                    return;
                }

                history.push(HistoryTurn {
                    step,
                    summary: step_summaries.join(", "),
                    screenshot_b64: Some(frame.jpeg_b64),
                });
                // Cap retained raw screenshots strictly
                if history.len() > cfg.max_live_images.max(2) {
                    let drop_idx = history.len() - cfg.max_live_images.max(2);
                    for old in &mut history[..drop_idx] {
                        old.screenshot_b64 = None;
                    }
                }
            }

            flags.finish();
            let _ = tx.send(AgentEvent::Finished("وصل الوكيل إلى الحد الأقصى للخطوات.".to_string()));
        });
    }

    fn toggle_voice(&mut self) {
        if let Some(rec) = self.recorder.take() {
            match rec.stop_to_wav_bytes() {
                Ok(wav) => {
                    let tx = self.event_tx.clone();
                    let url = self.cfg.stt_base_url.clone();
                    let key = if self.cfg.stt_api_key.trim().is_empty() {
                        self.cfg.api_key.clone()
                    } else {
                        self.cfg.stt_api_key.clone()
                    };
                    let model = self.cfg.stt_model.clone();
                    self.status_text = "جارٍ تحويل الصوت...".to_string();
                    self.runtime.spawn(async move {
                        match transcribe_wav(&url, &key, &model, wav).await {
                            Ok(text) => { let _ = tx.send(AgentEvent::Transcribed(text)); }
                            Err(e) => { let _ = tx.send(AgentEvent::VoiceError(e)); }
                        }
                    });
                }
                Err(e) => self.logs.push(format!("خطأ الصوت: {e}")),
            }
        } else {
            match VoiceRecorder::start() {
                Ok(rec) => {
                    self.recorder = Some(rec);
                    self.status_text = "يسجّل صوتك...".to_string();
                }
                Err(e) => self.logs.push(format!("تعذّر تشغيل الميكروفون: {e}")),
            }
        }
    }
}

impl eframe::App for SkyPilotApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(ev) = self.event_rx.try_recv() {
            match ev {
                AgentEvent::Log(line) => self.logs.push(line),
                AgentEvent::Status(s) => self.status_text = s,
                AgentEvent::NeedConfirm { reason } => {
                    self.pending_confirm = Some(reason);
                    self.status_text = "بانتظار تأكيدك".to_string();
                }
                AgentEvent::Finished(msg) => {
                    self.logs.push(msg);
                    self.status_text = "جاهز".to_string();
                    self.pending_confirm = None;
                }
                AgentEvent::Transcribed(text) => {
                    if !self.goal.is_empty() {
                        self.goal.push(' ');
                    }
                    self.goal.push_str(&text);
                    self.status_text = "جاهز".to_string();
                    self.logs.push(format!("🎙 صوت: {text}"));
                }
                AgentEvent::VoiceError(e) => {
                    self.logs.push(format!("خطأ STT: {e}"));
                    self.status_text = "جاهز".to_string();
                }
            }
        }

        if self.flags.is_running() || self.recorder.is_some() {
            ctx.request_repaint_after(Duration::from_millis(80));
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG_DEEP).inner_margin(14.0))
            .show(ctx, |ui| {
                // Header
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(ar("SkyPilotRS v1.0"))
                            .size(20.0)
                            .strong()
                            .color(ACCENT_CYAN),
                    );
                    let pill_color = if self.flags.is_paused() {
                        ACCENT_AMBER
                    } else if self.flags.is_running() {
                        ACCENT_GREEN
                    } else {
                        TEXT_MUTED
                    };
                    status_pill(ui, &ar(&self.status_text), pill_color);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(ar("الإعدادات")).clicked() {
                            self.show_settings = !self.show_settings;
                        }
                        ui.label(
                            egui::RichText::new(ar("Esc × 2 للإيقاف الفوري"))
                                .size(11.5)
                                .color(TEXT_MUTED),
                        );
                    });
                });

                ui.add_space(10.0);

                // Prompt & Control Bar
                card_frame().show(ui, |ui| {
                    ui.label(egui::RichText::new(ar("المهمة (بالعربي أو الإنجليزي):")).color(TEXT_PRIMARY));
                    ui.add_space(4.0);
                    ui.add(
                        egui::TextEdit::multiline(&mut self.goal)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY)
                            .hint_text(ar("مثال: افتح المفكرة واكتب مرحباً أو دلّني أين أضغط")),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let running = self.flags.is_running();
                        if !running {
                            if ui
                                .add(egui::Button::new(ar("تشغيل الوكيل")).fill(ACCENT_GREEN))
                                .clicked()
                            {
                                self.start_agent();
                            }
                        } else {
                            if self.flags.is_paused() {
                                if ui.button(ar("استئناف")).clicked() {
                                    self.flags.resume();
                                }
                            } else if ui.button(ar("إيقاف مؤقت")).clicked() {
                                self.flags.pause();
                            }
                            if ui
                                .add(egui::Button::new(ar("إيقاف فوري")).fill(ACCENT_RED))
                                .clicked()
                            {
                                self.flags.abort();
                            }
                        }

                        let voice_label = if self.recorder.is_some() {
                            "إيقاف التسجيل"
                        } else {
                            "إدخال صوتي"
                        };
                        if ui.button(ar(voice_label)).clicked() {
                            self.toggle_voice();
                        }
                    });
                });

                // Safety Confirmation Gate Banner
                if let Some(reason) = self.pending_confirm.clone() {
                    ui.add_space(8.0);
                    card_frame().show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(ar(&format!("تأكيد إجراء حساس: {reason}")))
                                .color(ACCENT_AMBER)
                                .strong(),
                        );
                        ui.horizontal(|ui| {
                            if ui
                                .add(egui::Button::new(ar("موافقة ومتابعة")).fill(ACCENT_GREEN))
                                .clicked()
                            {
                                if let Some(tx) = &self.confirm_tx {
                                    let _ = tx.send(true);
                                }
                                self.pending_confirm = None;
                            }
                            if ui
                                .add(egui::Button::new(ar("إلغاء")).fill(ACCENT_RED))
                                .clicked()
                            {
                                if let Some(tx) = &self.confirm_tx {
                                    let _ = tx.send(false);
                                }
                                self.pending_confirm = None;
                            }
                        });
                    });
                }

                // Provider & Speed Settings
                if self.show_settings {
                    ui.add_space(8.0);
                    card_frame().show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(ar("ربط النموذج وإعدادات السرعة"))
                                .strong()
                                .color(ACCENT_CYAN),
                        );
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            for preset in MODEL_PRESETS {
                                if ui.small_button(ar(preset.label)).clicked() {
                                    self.cfg.apply_preset(preset);
                                }
                            }
                        });
                        ui.add_space(6.0);
                        egui::Grid::new("cfg_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                            ui.label(ar("البروتوكول:"));
                            egui::ComboBox::from_id_salt("provider_kind")
                                .selected_text(self.cfg.provider.label())
                                .show_ui(ui, |ui| {
                                    for p in [
                                        ProviderKind::OpenAiChat,
                                        ProviderKind::OpenAiResponses,
                                        ProviderKind::GeminiRest,
                                        ProviderKind::AnthropicMessages,
                                    ] {
                                        ui.selectable_value(&mut self.cfg.provider, p, p.label());
                                    }
                                });
                            ui.end_row();

                            ui.label("Base URL:");
                            ui.add(egui::TextEdit::singleline(&mut self.cfg.base_url).desired_width(360.0));
                            ui.end_row();

                            ui.label("Model:");
                            ui.add(egui::TextEdit::singleline(&mut self.cfg.model).desired_width(360.0));
                            ui.end_row();

                            ui.label("API Key:");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.cfg.api_key)
                                    .password(true)
                                    .desired_width(360.0),
                            );
                            ui.end_row();

                            ui.label(ar("الدقة القصوى / JPEG:"));
                            ui.horizontal(|ui| {
                                ui.add(egui::Slider::new(&mut self.cfg.max_capture_edge, 640..=1920).suffix("px"));
                                ui.add(egui::Slider::new(&mut self.cfg.jpeg_quality, 45..=90).suffix("%"));
                            });
                            ui.end_row();

                            ui.label(ar("تأخير الحركة / الخطوات:"));
                            ui.horizontal(|ui| {
                                ui.add(egui::Slider::new(&mut self.cfg.mouse_speed_ms, 15..=400).suffix("ms"));
                                ui.add(egui::Slider::new(&mut self.cfg.max_steps, 5..=60));
                            });
                            ui.end_row();
                        });

                        ui.horizontal(|ui| {
                            ui.checkbox(&mut self.cfg.pause_on_mouse_move, ar("إيقاف مؤقت عند تحريك الماوس"));
                            ui.checkbox(&mut self.cfg.show_overlay, ar("تفعيل الطبقة الشفافة للتأشير"));
                            if ui.button(ar("حفظ الإعدادات")).clicked() {
                                self.save_msg = match self.cfg.save() {
                                    Ok(()) => "تم الحفظ".to_string(),
                                    Err(e) => format!("خطأ: {e}"),
                                };
                            }
                            if !self.save_msg.is_empty() {
                                ui.label(egui::RichText::new(ar(&self.save_msg)).color(ACCENT_GREEN));
                            }
                        });
                    });
                }

                // Live Action Log
                ui.add_space(8.0);
                card_frame().show(ui, |ui| {
                    ui.label(egui::RichText::new(ar("سجل الخطوات والأداء")).color(TEXT_MUTED));
                    egui::ScrollArea::vertical()
                        .max_height(180.0)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for line in &self.logs {
                                ui.label(egui::RichText::new(ar(line)).size(12.0).color(TEXT_PRIMARY));
                            }
                        });
                });
            });
    }
}
