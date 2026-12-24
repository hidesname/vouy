use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    AnyElement, Context, Entity, FontWeight, IntoElement, ParentElement, SharedString, Styled,
    Subscription, div, linear_color_stop, linear_gradient, prelude::*, px,
};
use serde_json::Value;

use crate::app::VouyApp;
use crate::glide::{Computer, Event, Model, Run};
use crate::i18n::tr;
use crate::markdown;
use crate::preview;
use crate::theme::Theme;
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::{appear, button, icon, working_indicator};

#[derive(Clone)]
pub struct GlideTurn {
    pub user: bool,
    pub text: String,
}

pub struct GlideState {
    pub open: bool,
    pub hud_open: bool,
    pub live: bool,
    pub thinking_mode: bool,
    pub voice_live: bool,
    pub speaking: bool,
    pub voice_level: f32,
    pub live_transcript: String,
    pub voice_error: Option<String>,
    pub screen_denied: bool,
    pub busy: bool,
    pub screen_frame: Option<Arc<gpui::Image>>,
    pub screen_path: Option<String>,
    pub selected_model: String,
    pub model_label: String,
    pub turns: Vec<GlideTurn>,
    pub input: Entity<TextInput>,
    live_gen: u64,
    voice_gen: u64,
    req_gen: u64,
    /// Tells the running task to stop at once.
    stop: Arc<AtomicBool>,
    /// What it waits for a yes or no on.
    asking: Option<(String, mpsc::Sender<bool>)>,
    doing: String,
    paused: bool,
    /// The small floating window, where there is no native one.
    pill: Option<gpui::AnyWindowHandle>,
    /// Tokens read and written by the last task.
    used: (u64, u64),
}

impl GlideState {
    pub fn new(cx: &mut Context<VouyApp>) -> (Self, Vec<Subscription>) {
        let input = cx.new(|cx| TextInput::new("Talk live or type a desktop instruction", cx).translated());
        let sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit(_) => this.send_glide(cx),
            _ => cx.notify(),
        });
        (
            Self {
                open: false,
                hud_open: false,
                live: false,
                thinking_mode: false,
                voice_live: false,
                speaking: false,
                voice_level: 0.0,
                live_transcript: String::new(),
                voice_error: None,
                screen_denied: false,
                busy: false,
                screen_frame: None,
                screen_path: None,
                selected_model: String::new(),
                model_label: "Instant · Local / Active".into(),
                turns: Vec::new(),
                input,
                live_gen: 0,
                voice_gen: 0,
                req_gen: 0,
                stop: Arc::default(),
                asking: None,
                doing: String::new(),
                paused: false,
                pill: None,
                used: (0, 0),
            },
            vec![sub],
        )
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn strip_markdown_for_speech(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_code_fence = false;
    for line in input.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if in_code_fence {
            continue;
        }
        let cleaned = trimmed
            .trim_start_matches('#')
            .trim_start_matches('-')
            .trim_start_matches('*')
            .trim()
            .replace("**", "")
            .replace("__", "")
            .replace('`', "");
        if !cleaned.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&cleaned);
        }
    }
    if out.len() > 420 {
        let mut end = 420;
        while !out.is_char_boundary(end) && end > 0 {
            end -= 1;
        }
        out.truncate(end);
    }
    out
}

#[cfg(target_os = "macos")]
fn capture_desktop_frame() -> Option<(Arc<gpui::Image>, String)> {
    if !preview::screen_capture_allowed() {
        return None;
    }
    let dir = crate::config::dir().join("cache/glide");
    let _ = std::fs::create_dir_all(&dir);
    let raw = dir.join("live-raw.png");
    let scaled = dir.join("live-frame.jpg");
    let cap = crate::computer::without_overlay(|| std::process::Command::new("screencapture").args(["-x", "-C", "-t", "png"]).arg(&raw).status()).ok()?;
    if !cap.success() {
        return None;
    }
    let resized = std::process::Command::new("sips")
        .args(["-Z", "900", "-s", "format", "jpeg"])
        .arg(&raw)
        .arg("--out")
        .arg(&scaled)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .ok()?;
    let target = if resized.success() && scaled.exists() { &scaled } else { &raw };
    let bytes = std::fs::read(target).ok()?;
    if bytes.is_empty() {
        return None;
    }
    let fmt = if target == &scaled {
        gpui::ImageFormat::Jpeg
    } else {
        gpui::ImageFormat::Png
    };
    Some((Arc::new(gpui::Image::from_bytes(fmt, bytes)), target.to_string_lossy().to_string()))
}

#[cfg(target_os = "linux")]
fn capture_desktop_frame() -> Option<(Arc<gpui::Image>, String)> {
    let dir = crate::config::dir().join("cache/glide");
    let _ = std::fs::create_dir_all(&dir);
    let raw = dir.join("live-raw.png");
    let scaled = dir.join("live-frame.jpg");
    crate::computer::without_overlay(|| crate::computer::take_linux_screenshot(&raw)).ok()?;
    let resized = crate::engine::silent_cmd("ffmpeg")
        .args(["-y", "-loglevel", "quiet", "-i"])
        .arg(&raw)
        .args(["-vf", "scale=900:-1", "-q:v", "4"])
        .arg(&scaled)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    let target = if resized && scaled.exists() { &scaled } else { &raw };
    let bytes = std::fs::read(target).ok()?;
    if bytes.is_empty() {
        return None;
    }
    let fmt = if target == &scaled { gpui::ImageFormat::Jpeg } else { gpui::ImageFormat::Png };
    Some((Arc::new(gpui::Image::from_bytes(fmt, bytes)), target.to_string_lossy().to_string()))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn capture_desktop_frame() -> Option<(Arc<gpui::Image>, String)> {
    None
}

impl VouyApp {
    fn glide_model_list(&self) -> (Vec<(String, String)>, String, String) {
        let mut models: Vec<(String, String)> = Vec::new();
        let mut active = self.glide.selected_model.clone();
        if let Some(cfg) = self.config("model") {
            if active.is_empty() && !cfg.current.trim().is_empty() {
                active = cfg.current.clone();
            }
            for opt in &cfg.options {
                if !opt.value.trim().is_empty() && !models.iter().any(|(v, _)| v == &opt.value) {
                    let label = crate::brand::model_name(&opt.value);
                    models.push((opt.value.clone(), label));
                }
            }
        }
        if !active.is_empty() && !models.iter().any(|(v, _)| v == &active) {
            let label = crate::brand::model_name(&active);
            models.insert(0, (active.clone(), label));
        }
        if models.is_empty() {
            let fallback = if active.is_empty() { "Active model".to_string() } else { active.clone() };
            let label = crate::brand::model_name(&fallback);
            models.push((fallback.clone(), label.clone()));
            active = fallback;
        }
        let active_label = models
            .iter()
            .find(|(v, _)| v == &active)
            .map(|(_, l)| l.clone())
            .unwrap_or_else(|| crate::brand::model_name(&active));
        (models, active, active_label)
    }

    pub fn open_glide(&mut self, cx: &mut Context<Self>) {
        self.finish_dictation(false, cx);
        self.menu = None;
        let (models, selected, selected_label) = self.glide_model_list();
        self.glide.selected_model = selected.clone();
        self.glide.model_label = format!("Instant · {selected_label}");

        if cfg!(vouy_preview) {
            self.glide.open = false;
            if self.glide.hud_open && preview::glide_hud_is_open() {
                self.close_glide_hud(cx);
                return;
            }
            self.glide.hud_open = true;
            self.glide.voice_live = true;
            self.glide.voice_error = None;
            self.glide.live_transcript.clear();
            let mut labels: Vec<String> = Vec::new();
            for (_, l) in &models {
                labels.push(format!("{l} · Instant"));
                labels.push(format!("{l} · Thinking"));
            }
            let selected_item = if self.glide.thinking_mode {
                format!("{selected_label} · Thinking")
            } else {
                format!("{selected_label} · Instant")
            };
            let menu = ["Model", "Copy", "More", "Voice", "Dictation", "Send", "Continue", "Stop", "Close"]
                .into_iter().map(|key| (key, crate::i18n::tr(key))).collect::<std::collections::BTreeMap<_, _>>();
            let models_json = serde_json::json!({"models":labels,"labels":menu}).to_string();
            preview::glide_hud_show(&models_json, &selected_item);
            preview::voice_stop_speaking();
            preview::voice_clear_transcript();
            preview::voice_start();
            self.start_glide_hud_loop(cx);
            cx.notify();
            return;
        }

        if crate::glide_pill::wanted() {
            if self.glide.hud_open {
                self.close_glide_hud(cx);
                return;
            }
            let app = cx.entity();
            self.glide.hud_open = true;
            // The window reads this app when it first draws, so it opens after this update.
            cx.defer(move |cx| {
                let opening = crate::glide_pill::open(app.clone(), cx);
                cx.spawn(async move |cx| {
                    let pill = match opening {
                        Some(task) => task.await.ok().map(gpui::AnyWindowHandle::from),
                        None => None,
                    };
                    app.update(cx, |app, cx| {
                        match pill {
                            // Closed again before it was ready.
                            Some(pill) if !app.glide.hud_open => cx.defer(move |cx| {
                                let _ = pill.update(cx, |_, window, _| window.remove_window());
                            }),
                            Some(pill) => app.glide.pill = Some(pill),
                            None => {
                                app.glide.hud_open = false;
                                app.show_glide_page(cx);
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            });
            return;
        }
        self.show_glide_page(cx);
    }

    pub fn show_glide_page(&mut self, cx: &mut Context<Self>) {
        self.settings_open = false;
        self.tides.open = false;
        self.crew.open = false;
        self.ext.open = false;
        self.glide.open = true;
        cx.notify();
    }

    pub fn ask_glide(&mut self, text: String, cx: &mut Context<Self>) {
        self.send_glide_text(text, true, cx);
    }

    /// Busy, waiting for a yes, the grey hint and the text below it.
    pub fn glide_panel(&self) -> (bool, bool, String, String) {
        let g = &self.glide;
        let hint = if g.paused {
            tr("You have the mouse")
        } else if g.doing.is_empty() {
            tr("Working…")
        } else {
            g.doing.clone()
        };
        (g.busy, g.asking.is_some(), hint, self.glide_said())
    }

    pub fn close_glide_hud(&mut self, cx: &mut Context<Self>) {
        self.halt_glide();
        if let Some(pill) = self.glide.pill.take() {
            cx.defer(move |cx| {
                let _ = pill.update(cx, |_, window, _| window.remove_window());
            });
        }
        self.glide.hud_open = false;
        self.glide.screen_frame = None;
        self.glide.screen_path = None;
        self.glide.live = false;
        self.glide.voice_live = false;
        self.glide.speaking = false;
        self.glide.busy = false;
        self.glide.voice_level = 0.0;
        self.glide.live_transcript.clear();
        self.glide.live_gen = self.glide.live_gen.wrapping_add(1);
        self.glide.voice_gen = self.glide.voice_gen.wrapping_add(1);
        self.glide.req_gen = self.glide.req_gen.wrapping_add(1);
        #[cfg(target_os = "linux")]
        {
            crate::linux_voice::stop_listening();
            crate::linux_voice::stop_speaking();
        }
        preview::voice_stop();
        preview::voice_stop_speaking();
        preview::glide_clear_annotations();
        preview::glide_hud_hide();
        cx.notify();
    }

    fn start_glide_hud_loop(&mut self, cx: &mut Context<Self>) {
        self.glide.voice_gen = self.glide.voice_gen.wrapping_add(1);
        let epoch = self.glide.voice_gen;
        let mut dictating = false;
        let mut dictated = String::new();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(75)).await;
                let vs = preview::voice_state();
                let mut polled_events: Vec<Value> = Vec::new();
                while let Some(raw) = preview::glide_hud_poll_event() {
                    if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                        polled_events.push(v);
                    }
                }
                let mut commit_text: Option<(String, bool)> = None;
                let keep = this
                    .update(cx, |app, cx| {
                        if !app.glide.hud_open || app.glide.voice_gen != epoch {
                            return false;
                        }
                        for ev in polled_events {
                            let kind = ev.get("type").and_then(Value::as_str).unwrap_or("");
                            match kind {
                                "close" => {
                                    app.close_glide_hud(cx);
                                    return false;
                                }
                                "stop" => app.halt_glide(),
                                "confirm" => app.answer_glide(ev["yes"] == true, cx),
                                "dictation" => {
                                    dictated.clear();
                                    dictating = ev["enabled"].as_bool().unwrap_or(false);
                                    preview::voice_clear_transcript();
                                    app.glide.live_transcript.clear();
                                    return true;
                                }
                                "toggle_voice" => {
                                    app.glide.voice_live = !app.glide.voice_live;
                                    if app.glide.voice_live {
                                        preview::voice_clear_transcript();
                                        preview::voice_start();
                                    } else {
                                        preview::voice_stop();
                                        preview::voice_stop_speaking();
                                    }
                                }
                                "toggle_mode" => {
                                    app.glide.thinking_mode = !app.glide.thinking_mode;
                                }
                                "model" => {
                                    if let Some(raw_label) = ev.get("model").and_then(Value::as_str) {
                                        let (base_label, think) = if let Some(b) = raw_label.strip_suffix(" · Thinking") {
                                            (b, true)
                                        } else if let Some(b) = raw_label.strip_suffix(" · Instant") {
                                            (b, false)
                                        } else {
                                            (raw_label, false)
                                        };
                                        let (list, _, _) = app.glide_model_list();
                                        let resolved = list
                                            .into_iter()
                                            .find(|(_, l)| l == base_label)
                                            .map(|(v, _)| v)
                                            .unwrap_or_else(|| base_label.to_string());
                                        app.glide.selected_model = resolved;
                                        app.glide.thinking_mode = think;
                                        app.glide.model_label = raw_label.to_string();
                                    }
                                }
                                "submit" => {
                                    if let Some(txt) = ev.get("text").and_then(Value::as_str) {
                                        let trimmed = txt.trim().to_string();
                                        if !trimmed.is_empty() {
                                            commit_text = Some((trimmed, true));
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }

                        app.glide.speaking = vs.speaking;
                        app.glide.voice_level = if vs.speaking { 0.42 } else { vs.level };

                        if app.glide.voice_live && vs.has_error {
                            app.glide.voice_live = false;
                            app.glide.voice_error = Some(vs.text.clone());
                        } else if app.glide.voice_live && !app.glide.busy && !vs.speaking {
                            let t = vs.text.trim().to_string();
                            if dictating {
                                let combined = format!("{dictated} {t}");
                                app.glide.live_transcript = combined.trim().chars().take(12000).collect();
                                if !t.is_empty() && vs.last_speech_ms > 0 && now_ms() - vs.last_speech_ms >= 1500 {
                                    dictated.clone_from(&app.glide.live_transcript);
                                    preview::voice_clear_transcript();
                                }
                            } else {
                                app.glide.live_transcript = t.clone();
                            }
                            if !dictating && commit_text.is_none()
                                && !t.is_empty()
                                && vs.last_speech_ms > 0
                                && now_ms() - vs.last_speech_ms >= if app.glide.thinking_mode { 850 } else { 550 }
                            {
                                commit_text = Some((t, true));
                                app.glide.live_transcript.clear();
                            }
                        }

                        let mut flags = 0i32;
                        if app.glide.voice_live { flags |= 1; }
                        if app.glide.busy { flags |= 2; }
                        if app.glide.speaking { flags |= 4; }
                        if app.glide.live { flags |= 8; }
                        if app.glide.thinking_mode { flags |= 16; }
                        if app.glide.asking.is_some() { flags |= 32; }

                        let hint = if app.glide.paused {
                            tr("You have the mouse")
                        } else if app.glide.busy {
                            if app.glide.doing.is_empty() { tr("Working…") } else { app.glide.doing.clone() }
                        } else if app.glide.speaking {
                            tr("Speaking…")
                        } else if app.glide.voice_live {
                            tr(if dictating { "Dictation" } else { "Listening…" })
                        } else {
                            tr("What should I do?")
                        };
                        let below = app.glide_said();
                        let status = format!("{hint}\u{1F}{below}");
                        preview::glide_hud_set_state(&status, &app.glide.live_transcript, flags, app.glide.voice_level);
                        true
                    })
                    .unwrap_or(false);

                if !keep {
                    break;
                }
                if let Some((text, speak)) = commit_text {
                    preview::voice_clear_transcript();
                    let _ = this.update(cx, |app, cx| {
                        app.send_glide_text(text, speak, cx);
                    });
                }
            }
        })
        .detach();
    }

    pub fn open_screen_recording_settings(&mut self, cx: &mut Context<Self>) {
        preview::request_screen_capture();
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("open")
                .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")
                .spawn();
        }
        cx.notify();
    }

    pub fn toggle_glide_live(&mut self, cx: &mut Context<Self>) {
        if self.glide.live {
            self.glide.live = false;
            self.glide.live_gen = self.glide.live_gen.wrapping_add(1);
            self.glide.screen_frame = None;
            self.glide.screen_path = None;
            self.glide.screen_denied = false;
            cx.notify();
            return;
        }
        #[cfg(target_os = "macos")]
        if !preview::screen_capture_allowed() {
            self.glide.screen_denied = true;
            self.glide.live = false;
            if self.glide.hud_open { self.open_screen_recording_settings(cx); }
            cx.notify();
            return;
        }
        self.glide.screen_denied = false;
        self.glide.live = true;
        self.glide.live_gen = self.glide.live_gen.wrapping_add(1);
        let live_epoch = self.glide.live_gen;
        cx.spawn(async move |this, cx| {
            loop {
                let active = this
                    .update(cx, |app, _| (app.glide.open || app.glide.hud_open) && app.glide.live && app.glide.live_gen == live_epoch)
                    .unwrap_or(false);
                if !active {
                    break;
                }
                #[cfg(target_os = "macos")]
                if !preview::screen_capture_allowed() {
                    let _ = this.update(cx, |app, cx| {
                        app.glide.live = false;
                        app.glide.screen_denied = true;
                        app.glide.screen_path = None;
                        app.glide.screen_frame = None;
                        cx.notify();
                    });
                    break;
                }
                let captured = cx.background_executor().spawn(async { capture_desktop_frame() }).await;
                let still_active = this
                    .update(cx, |app, cx| {
                        if (!app.glide.open && !app.glide.hud_open) || !app.glide.live || app.glide.live_gen != live_epoch {
                            return false;
                        }
                        if let Some((img, path)) = captured {
                            app.glide.screen_path = Some(path);
                            if app.glide.open {
                                app.glide.screen_frame = Some(img);
                                cx.notify();
                            }
                        } else {
                            app.glide.screen_frame = None;
                            app.glide.screen_path = None;
                        }
                        true
                    })
                    .unwrap_or(false);
                if !still_active {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(1800)).await;
            }
        })
        .detach();
        cx.notify();
    }

    pub fn toggle_glide_voice(&mut self, cx: &mut Context<Self>) {
        if self.glide.voice_live {
            self.glide.voice_live = false;
            self.glide.speaking = false;
            self.glide.voice_level = 0.0;
            self.glide.live_transcript.clear();
            self.glide.voice_gen = self.glide.voice_gen.wrapping_add(1);
            #[cfg(target_os = "linux")]
            {
                crate::linux_voice::stop_listening();
                crate::linux_voice::stop_speaking();
            }
            #[cfg(not(target_os = "linux"))]
            {
                preview::voice_stop();
                preview::voice_stop_speaking();
            }
            cx.notify();
            return;
        }
        #[cfg(target_os = "linux")]
        {
            if !crate::linux_voice::models_installed() {
                self.glide.voice_error = Some("Install the local neural voice models (Kokoro + Whisper) below to talk live.".into());
                cx.notify();
                return;
            }
            self.glide.voice_error = None;
            self.glide.live_transcript.clear();
            self.glide.voice_live = true;
            self.glide.voice_gen = self.glide.voice_gen.wrapping_add(1);
            let epoch = self.glide.voice_gen;
            crate::linux_voice::stop_speaking();
            crate::linux_voice::clear_transcript();
            crate::linux_voice::start_listening();

            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(60)).await;
                    let vs = crate::linux_voice::voice_state();
                    let mut commit_text: Option<String> = None;
                    let keep = this
                        .update(cx, |app, cx| {
                            if !app.glide.open || !app.glide.voice_live || app.glide.voice_gen != epoch {
                                return false;
                            }
                            app.glide.speaking = vs.speaking;
                            app.glide.voice_level = if vs.speaking { 0.42 } else { vs.level };
                            if vs.has_error {
                                app.glide.voice_error = Some(vs.text.clone());
                                app.glide.voice_live = false;
                                app.glide.voice_level = 0.0;
                                cx.notify();
                                return false;
                            }
                            if !app.glide.busy && !vs.speaking {
                                let t = vs.text.trim().to_string();
                                if !t.is_empty() && vs.last_speech_ms > 0 {
                                    commit_text = Some(t);
                                    app.glide.live_transcript.clear();
                                }
                            }
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !keep {
                        crate::linux_voice::stop_listening();
                        break;
                    }
                    if let Some(spoken) = commit_text {
                        crate::linux_voice::clear_transcript();
                        let _ = this.update(cx, |app, cx| {
                            app.send_glide_text(spoken, true, cx);
                        });
                    }
                }
            })
            .detach();
            cx.notify();
            return;
        }
        #[cfg(not(target_os = "linux"))]
        if !preview::supported() {
            self.glide.voice_error = Some("Live voice requires macOS or Linux.".into());
            cx.notify();
            return;
        }
        self.glide.voice_error = None;
        self.glide.live_transcript.clear();
        self.glide.voice_live = true;
        self.glide.voice_gen = self.glide.voice_gen.wrapping_add(1);
        let epoch = self.glide.voice_gen;
        preview::voice_stop_speaking();
        preview::voice_clear_transcript();
        preview::voice_start();

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(80)).await;
                let vs = preview::voice_state();
                let mut commit_text: Option<String> = None;
                let keep = this
                    .update(cx, |app, cx| {
                        if !app.glide.open || !app.glide.voice_live || app.glide.voice_gen != epoch {
                            return false;
                        }
                        app.glide.speaking = vs.speaking;
                        app.glide.voice_level = if vs.speaking { 0.35 } else { vs.level };
                        if vs.has_error {
                            app.glide.voice_error = Some(vs.text.clone());
                            app.glide.voice_live = false;
                            app.glide.voice_level = 0.0;
                            cx.notify();
                            return false;
                        }
                        if !app.glide.busy && !vs.speaking {
                            let t = vs.text.trim().to_string();
                            if app.glide.live_transcript != t {
                                app.glide.live_transcript = t.clone();
                            }
                            if !t.is_empty() && vs.last_speech_ms > 0 && now_ms() - vs.last_speech_ms >= if app.glide.thinking_mode { 850 } else { 550 } {
                                commit_text = Some(t);
                                app.glide.live_transcript.clear();
                            }
                        } else if !app.glide.live_transcript.is_empty() && app.glide.busy {
                            app.glide.live_transcript.clear();
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    preview::voice_stop();
                    break;
                }
                if let Some(spoken) = commit_text {
                    preview::voice_clear_transcript();
                    let _ = this.update(cx, |app, cx| {
                        app.send_glide_text(spoken, true, cx);
                    });
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// The answer, the question or the error to show under the pill.
    fn glide_said(&self) -> String {
        let g = &self.glide;
        if let Some((q, _)) = &g.asking {
            return q.clone();
        }
        if let Some(e) = &g.voice_error {
            return e.clone();
        }
        if g.busy {
            return String::new();
        }
        g.turns.last().filter(|t| !t.user).map(|t| t.text.chars().take(420).collect()).unwrap_or_default()
    }

    /// Ends the running task. The model, the clicks and the voice all stop.
    fn halt_glide(&mut self) {
        self.glide.stop.store(true, Ordering::Release);
        self.glide.asking = None;
        self.glide.doing.clear();
        self.glide.paused = false;
        self.glide.busy = false;
        self.glide.speaking = false;
        self.glide.req_gen = self.glide.req_gen.wrapping_add(1);
        #[cfg(target_os = "linux")]
        crate::linux_voice::stop_speaking();
        preview::voice_stop_speaking();
        #[cfg(target_os = "macos")]
        preview::glide_clear_annotations();
        #[cfg(not(target_os = "macos"))]
        std::thread::spawn(crate::computer::hide_overlay);
    }

    pub fn answer_glide(&mut self, yes: bool, cx: &mut Context<Self>) {
        if let Some((_, reply)) = self.glide.asking.take() {
            let _ = reply.send(yes);
        }
        cx.notify();
    }

    pub fn stop_glide(&mut self, cx: &mut Context<Self>) {
        self.halt_glide();
        self.glide.live = false;
        self.glide.voice_live = false;
        self.glide.speaking = false;
        self.glide.voice_level = 0.0;
        self.glide.live_transcript.clear();
        self.glide.busy = false;
        self.glide.screen_frame = None;
        self.glide.screen_path = None;
        self.glide.live_gen = self.glide.live_gen.wrapping_add(1);
        self.glide.voice_gen = self.glide.voice_gen.wrapping_add(1);
        self.glide.req_gen = self.glide.req_gen.wrapping_add(1);
        #[cfg(target_os = "linux")]
        {
            crate::linux_voice::stop_listening();
            crate::linux_voice::stop_speaking();
        }
        preview::voice_stop();
        preview::voice_stop_speaking();
        preview::glide_clear_annotations();
        cx.notify();
    }

    pub fn send_glide(&mut self, cx: &mut Context<Self>) {
        let text = self.glide.input.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.glide.input.update(cx, |i, cx| i.clear(cx));
        let speak_back = self.glide.voice_live || self.glide.hud_open;
        self.send_glide_text(text, speak_back, cx);
    }

    fn send_glide_text(&mut self, text: String, speak_reply: bool, cx: &mut Context<Self>) {
        if self.glide.busy || text.trim().is_empty() {
            return;
        }
        #[cfg(target_os = "linux")]
        crate::linux_voice::stop_speaking();
        preview::voice_stop_speaking();
        let prior_turns: Vec<(bool, String)> = self.glide.turns[self.glide.turns.len().saturating_sub(4)..].iter().map(|t| (t.user, t.text.clone())).collect();
        self.glide.turns.push(GlideTurn { user: true, text: text.clone() });
        self.glide.busy = true;
        self.glide.voice_error = None;
        self.glide.req_gen = self.glide.req_gen.wrapping_add(1);
        let req_gen = self.glide.req_gen;

        let model = if self.glide.selected_model.trim().is_empty() {
            self.config("model").map(|c| c.current.clone()).unwrap_or_default()
        } else {
            self.glide.selected_model.clone()
        };
        let think = self.glide.thinking_mode;
        let stop = Arc::new(AtomicBool::new(false));
        self.glide.stop = stop.clone();
        self.glide.asking = None;
        self.glide.doing.clear();
        self.glide.used = (0, 0);

        enum Note {
            Event(Event),
            Ask(String, mpsc::Sender<bool>),
        }
        let (tell, mut hear) = futures::channel::mpsc::unbounded::<Note>();
        let work = cx.background_executor().spawn(async move {
            let mut computer = Computer;
            let mut mind = Model { id: model, think, stop: stop.clone() };
            let ask = tell.clone();
            let out = Run::new(
                &mut computer,
                &stop,
                &mut |e| {
                    let _ = tell.unbounded_send(Note::Event(e));
                },
                &mut |q| {
                    let (reply, answer) = mpsc::channel();
                    let _ = ask.unbounded_send(Note::Ask(q.to_string(), reply));
                    // Dropped on Stop, which counts as no.
                    answer.recv().unwrap_or(false)
                },
            )
            .go(&text, &prior_turns, &mut mind);
            #[cfg(target_os = "macos")]
            preview::glide_clear_annotations();
            #[cfg(not(target_os = "macos"))]
            crate::computer::hide_overlay();
            out
        });
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(note) = hear.next().await {
                let going = this
                    .update(cx, |app, cx| {
                        if app.glide.req_gen != req_gen {
                            return false;
                        }
                        match note {
                            Note::Event(Event::Doing(what)) => app.glide.doing = what,
                            Note::Event(Event::Paused(on)) => app.glide.paused = on,
                            Note::Event(Event::Usage(read, wrote)) => {
                                app.glide.used.0 += read;
                                app.glide.used.1 += wrote;
                            }
                            Note::Event(Event::Say(_)) => {}
                            Note::Ask(q, reply) => app.glide.asking = Some((q, reply)),
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !going {
                    // Drops what is still waiting for a yes.
                    hear.close();
                    while hear.next().await.is_some() {}
                    break;
                }
            }
            let out = work.await;
            let _ = this.update(cx, |app, cx| {
                if app.glide.req_gen != req_gen {
                    return;
                }
                app.glide.busy = false;
                app.glide.asking = None;
                app.glide.paused = false;
                app.glide.doing.clear();
                let said = out.error.unwrap_or(out.say);
                if speak_reply && app.glide.voice_live {
                    let spoken = strip_markdown_for_speech(&said);
                    if !spoken.is_empty() {
                        #[cfg(target_os = "linux")]
                        crate::linux_voice::speak(&spoken);
                        #[cfg(not(target_os = "linux"))]
                        preview::voice_speak(&spoken);
                    }
                }
                app.glide.turns.push(GlideTurn { user: false, text: said });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn render_glide(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let s = &self.glide;
        let active_stop = s.live || s.voice_live || s.busy || s.speaking;
        let has_text = !s.input.read(cx).text().trim().is_empty();

        let mut canvas_solid = t.canvas;
        canvas_solid.a = 1.0;
        let mut canvas_clear = t.canvas;
        canvas_clear.a = 0.0;

        let topbar = div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bg(linear_gradient(
                180.,
                linear_color_stop(canvas_solid, 0.58),
                linear_color_stop(canvas_clear, 1.0),
            ))
            .child(
                div()
                    .w_full()
                    .max_w(px(780.))
                    .mx_auto()
                    .px(px(28.))
                    .pt(px(20.))
                    .pb(px(22.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon("glide", 18., t.text))
                    .child(
                        div()
                            .text_size(px(15.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text)
                            .child("Glide"),
                    )
                    .child(div().flex_1())
                    .child(
                        button(
                            "glide-voice",
                            if s.speaking {
                                tr("Speaking")
                            } else if s.voice_live {
                                tr("Listening")
                            } else {
                                tr("Talk live")
                            },
                            s.voice_live,
                            cx,
                        )
                        .h(px(30.))
                        .px(px(13.))
                        .text_size(px(12.5))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_glide_voice(cx))),
                    )
                    .child(
                        button(
                            "glide-watch",
                            if s.live { tr("Watching screen") } else { tr("Watch screen") },
                            s.live,
                            cx,
                        )
                        .h(px(30.))
                        .px(px(13.))
                        .text_size(px(12.5))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_glide_live(cx))),
                    )
                    .when(active_stop, |d| {
                        d.child(
                            button("glide-stop", tr("Stop"), false, cx)
                                .h(px(30.))
                                .px(px(13.))
                                .text_size(px(12.5))
                                .text_color(t.danger)
                                .on_click(cx.listener(|this, _, _, cx| this.stop_glide(cx))),
                        )
                    }),
            );

        let mut feed_col = div()
            .w_full()
            .max_w(px(720.))
            .mx_auto()
            .pt(px(74.))
            .pb(px(110.))
            .flex()
            .flex_col()
            .gap(px(16.));

        #[cfg(target_os = "linux")]
        {
            if !crate::linux_voice::models_installed() {
                let st = crate::linux_voice::install_status();
                let desc = if st.installing {
                    st.step.clone()
                } else if let Some(err) = st.error.clone() {
                    err
                } else {
                    "Install Kokoro neural voice & Whisper STT (~340 MB) for realistic live voice on Linux.".into()
                };
                feed_col = feed_col.child(
                    div()
                        .w_full()
                        .p(px(16.))
                        .rounded(px(14.))
                        .bg(t.field)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.text).child("Realistic neural voice"))
                                .child(div().text_size(px(12.5)).text_color(t.muted).child(desc)),
                        )
                        .child(
                            button(
                                "glide-install-voice",
                                if st.installing { "Installing..." } else { "Install voice models" },
                                !st.installing,
                                cx,
                            )
                            .h(px(32.))
                            .px(px(14.))
                            .text_size(px(12.5))
                            .on_click(cx.listener(|_, _, _, cx| {
                                crate::linux_voice::start_install_models();
                                cx.spawn(async move |this, cx| {
                                    loop {
                                        cx.background_executor().timer(Duration::from_millis(400)).await;
                                        let st = crate::linux_voice::install_status();
                                        let done = !st.installing;
                                        let _ = this.update(cx, |_, cx| cx.notify());
                                        if done {
                                            break;
                                        }
                                    }
                                })
                                .detach();
                                cx.notify();
                            })),
                        ),
                );
            }
            if !crate::config::computer_use_enabled() {
                feed_col = feed_col.child(
                    div()
                        .w_full()
                        .p(px(14.))
                        .rounded(px(14.))
                        .bg(t.field)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.text).child("Desktop control permission"))
                                .child(div().text_size(px(12.5)).text_color(t.muted).child("Allow Glide to open apps, capture your screen, and control your Linux desktop.")),
                        )
                        .child(
                            button("glide-enable-cu", "Allow control", true, cx)
                                .h(px(32.))
                                .px(px(14.))
                                .text_size(px(12.5))
                                .on_click(cx.listener(|_, _, _, cx| {
                                    let _ = crate::db::set_pref("computer_use", serde_json::json!(true));
                                    cx.notify();
                                })),
                        ),
                );
            }
        }

        if s.screen_denied {
            feed_col = feed_col.child(
                div()
                    .w_full()
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(12.))
                    .bg(t.field)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(div().text_size(px(12.5)).text_color(t.danger).child(tr("Screen recording permission is required for Watch screen.")))
                    .child(button("glide-perm", tr("Open Settings"), false, cx).on_click(cx.listener(|this, _, _, cx| this.open_screen_recording_settings(cx)))),
            );
        }

        if s.live
            && let Some(frame) = s.screen_frame.clone()
        {
            feed_col = feed_col.child(
                div()
                    .w_full()
                    .rounded(px(14.))
                    .overflow_hidden()
                    .bg(t.field)
                    .child(gpui::img(frame).w_full().max_h(px(220.)).object_fit(gpui::ObjectFit::Contain)),
            );
        }

        if s.voice_live && (!s.live_transcript.is_empty() || s.voice_level > 0.01) {
            let pct = (s.voice_level * 100.0).clamp(6.0, 100.0);
            feed_col = feed_col.child(
                div()
                    .w_full()
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(12.))
                    .bg(t.field)
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .w_full()
                            .h(px(4.))
                            .rounded_full()
                            .bg(t.line_strong)
                            .overflow_hidden()
                            .child(div().h_full().w(gpui::relative(pct / 100.0)).bg(t.accent)),
                    )
                    .when(!s.live_transcript.is_empty(), |d| {
                        d.child(div().text_size(px(12.5)).text_color(t.soft).child(s.live_transcript.clone()))
                    }),
            );
        }

        if let Some(err) = s.voice_error.as_deref() {
            feed_col = feed_col.child(
                div()
                    .w_full()
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(12.))
                    .bg(t.field)
                    .text_size(px(12.5))
                    .text_color(t.danger)
                    .child(err.to_string()),
            );
        }

        for (idx, turn) in s.turns.iter().enumerate() {
            if turn.user {
                feed_col = feed_col.child(
                    div()
                        .id(SharedString::from(format!("glide-turn-{idx}")))
                        .w_full()
                        .flex()
                        .justify_end()
                        .child(
                            div()
                                .max_w(px(560.))
                                .px(px(16.))
                                .py(px(10.))
                                .rounded(px(18.))
                                .bg(t.bubble)
                                .text_size(px(14.))
                                .line_height(px(20.))
                                .text_color(t.text)
                                .child(turn.text.clone()),
                        ),
                );
            } else {
                feed_col = feed_col.child(
                    div()
                        .id(SharedString::from(format!("glide-turn-{idx}")))
                        .w_full()
                        .text_size(px(14.))
                        .line_height(px(21.))
                        .text_color(t.text)
                        .child(markdown::render(&turn.text, &t, 14.)),
                );
            }
        }

        if s.busy {
            feed_col = feed_col.child(
                div()
                    .pt(px(4.))
                    .child(working_indicator("glide-working", if s.paused { tr("You have the mouse") } else if s.doing.is_empty() { tr("Working") } else { s.doing.clone() }, cx)),
            );
        }
        if let Some((question, _)) = &s.asking {
            feed_col = feed_col.child(
                div()
                    .w_full()
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(14.))
                    .bg(t.field)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().text_size(px(13.)).text_color(t.text).child(question.clone()))
                    .child(button("glide-no", tr("Stop"), false, cx).on_click(cx.listener(|this, _, _, cx| this.stop_glide(cx))))
                    .child(button("glide-yes", tr("Continue"), true, cx).on_click(cx.listener(|this, _, _, cx| this.answer_glide(true, cx)))),
            );
        }

        let send_btn = div()
            .id("glide-send")
            .size(px(34.))
            .rounded_full()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(t.accent)
            .when(!s.busy && !has_text, |d| d.opacity(0.35))
            .hover(|st| st.opacity(0.88))
            .child(if s.busy {
                icon("stop", 12., t.on_accent)
            } else {
                icon("send", 15., t.on_accent)
            })
            .on_click(cx.listener(|this, _, _, cx| {
                if this.glide.busy {
                    this.stop_glide(cx);
                } else {
                    this.send_glide(cx);
                }
            }));

        let thinking_pill = div()
            .id("glide-mode-toggle")
            .h(px(28.))
            .px(px(9.))
            .rounded(px(9.))
            .flex()
            .items_center()
            .gap(px(5.))
            .cursor_pointer()
            .bg(if s.thinking_mode { t.selected } else { t.hover })
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if s.thinking_mode { t.text } else { t.muted })
            .child(if s.thinking_mode { tr("Thinking") } else { tr("Instant") })
            .on_click(cx.listener(|this, _, _, cx| {
                this.glide.thinking_mode = !this.glide.thinking_mode;
                cx.notify();
            }));

        let model_pick = self.model_selector(cx);
        let pill = div()
            .w_full()
            .max_w(px(720.))
            .mx_auto()
            .min_h(px(48.))
            .pl(px(16.))
            .pr(px(8.))
            .py(px(7.))
            .rounded_full()
            .flex()
            .items_center()
            .gap(px(8.))
            .bg(t.composer)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(14.))
                    .child(s.input.clone()),
            )
            .child(thinking_pill)
            .children(model_pick)
            .child(send_btn);

        let composer = div()
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .px(px(28.))
            .pt(px(26.))
            .pb(px(18.))
            .bg(linear_gradient(
                180.,
                linear_color_stop(canvas_clear, 0.0),
                linear_color_stop(canvas_solid, 0.42),
            ))
            .child(pill);

        div()
            .id("glide-view")
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .id("glide-feed")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(28.))
                    .child(appear("glide-feed-body", feed_col, 6.)),
            )
            .child(topbar)
            .child(composer)
            .into_any_element()
    }
}
