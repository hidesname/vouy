use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Entity, FontWeight, IntoElement, ParentElement, SharedString, Styled,
    Subscription, div, linear_color_stop, linear_gradient, prelude::*, px,
};
use serde_json::Value;

use crate::app::VouyApp;
use crate::glide::{Computer, Event, Model, Run, Said};
use crate::i18n::tr;
use crate::markdown;
use crate::preview;
use crate::theme::Theme;
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::{appear, button, icon, working_indicator};
use crate::voice;

/// What stands between the person and a working Glide, with a button to fix it.
#[derive(Clone, Copy, PartialEq)]
enum Block {
    /// macOS does not let this copy of Vouy control the computer.
    Access,
    /// Voice needs files that are not here yet.
    Voice,
}

/// What the floating panel shows, the same on every system.
#[derive(Clone, Default, PartialEq)]
pub struct Panel {
    pub busy: bool,
    pub asking: bool,
    pub listening: bool,
    pub speaking: bool,
    pub level: f32,
    pub hint: String,
    /// A question, or what is wrong.
    pub note: String,
    /// The button under the note. Empty without one.
    pub button: String,
    pub heard: String,
}

/// Wakes the panel's loop, so it needs no fast polling.
static WAKE: Mutex<Option<futures::channel::mpsc::UnboundedSender<()>>> = Mutex::new(None);

pub fn wake() {
    if let Some(tell) = WAKE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = tell.unbounded_send(());
    }
}

#[cfg(vouy_preview)]
extern "C" fn wake_from_panel() {
    wake();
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
    pub model_notice: Option<String>,
    pub turns: Vec<Said>,
    /// The older turns in a few lines, and how many of them that covers.
    brief: String,
    folded: usize,
    folding: bool,
    chat_gen: u64,
    dictating: bool,
    dictated: String,
    block: Option<Block>,
    checked: Option<Instant>,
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
                model_notice: None,
                turns: Vec::new(),
                brief: String::new(),
                folded: 0,
                folding: false,
                chat_gen: 0,
                dictating: false,
                dictated: String::new(),
                block: None,
                checked: None,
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

/// An answer without the marks of its formatting, for the small panel.
pub fn plain(text: &str) -> String {
    text.lines().map(|l| l.trim_start_matches('#').replace("**", "").replace('`', "")).collect::<Vec<_>>().join("\n").trim().to_string()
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
        if self.glide.hud_open && (!cfg!(vouy_preview) || preview::glide_hud_is_open()) {
            self.close_glide_hud(cx);
            return;
        }
        if self.glide.selected_model.is_empty() {
            let (models, current, _) = self.glide_model_list();
            let ids: Vec<String> = models.into_iter().map(|(id, _)| id).collect();
            let saved = crate::db::pref("glide_model").and_then(|v| v.as_str().map(str::to_string)).filter(|m| ids.contains(m));
            self.glide.selected_model = saved.or_else(|| crate::glide::quick(&current, &ids)).unwrap_or(current);
        }
        self.glide.model_label = crate::brand::model_name(&self.glide.selected_model);

        self.glide.hud_open = true;
        self.glide.voice_error = None;
        self.glide.dictating = false;
        self.glide.checked = None;
        if cfg!(vouy_preview) {
            self.glide.open = false;
            self.show_native_panel();
            self.start_glide_loop(cx);
            self.listen(crate::db::pref("glide_voice") != Some(Value::Bool(false)), cx);
            return;
        }

        let app = cx.entity();
        // The window reads this app when it first draws, so it opens after this update.
        cx.defer(move |cx| {
            let opening = crate::glide_pill::open(app.clone(), cx);
            cx.spawn(async move |cx| {
                let pill = opening.await;
                app.update(cx, |app, cx| {
                    match pill {
                        // Closed again before it was ready.
                        Some(pill) if !app.glide.hud_open => cx.defer(move |cx| {
                            let _ = pill.update(cx, |_, window, _| window.remove_window());
                        }),
                        Some(pill) => {
                            app.glide.pill = Some(pill);
                            app.start_glide_loop(cx);
                            app.listen(crate::db::pref("glide_voice") != Some(Value::Bool(false)), cx);
                        }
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
    }

    /// Opens the macOS panel with its words and models.
    fn show_native_panel(&self) {
        let (models, ..) = self.glide_model_list();
        let names: Vec<&String> = models.iter().map(|(_, name)| name).collect();
        let words = ["Model", "Copy", "More", "Voice", "Dictation", "Thinking", "New chat", "Show chat", "Hide chat", "Send", "Stop", "Close"];
        let words: std::collections::BTreeMap<_, _> = words.into_iter().map(|key| (key, tr(key))).collect();
        let info = serde_json::json!({"models": names, "labels": words, "thinking": self.glide.thinking_mode});
        preview::glide_hud_show(&info.to_string(), &self.glide.model_label);
    }

    /// Turns the microphone on or off.
    fn listen(&mut self, on: bool, cx: &mut Context<Self>) {
        self.glide.voice_live = on;
        self.glide.voice_error = None;
        self.glide.live_transcript.clear();
        if self.glide.block == Some(Block::Voice) {
            self.glide.block = None;
        }
        if on {
            voice::start(crate::i18n::code());
        } else {
            self.glide.speaking = false;
            self.glide.voice_level = 0.0;
            voice::stop();
            voice::hush();
        }
        wake();
        cx.notify();
    }

    /// A click on the voice bars. Remembered for the next time.
    pub fn switch_glide_voice(&mut self, cx: &mut Context<Self>) {
        let on = !self.glide.voice_live;
        let _ = crate::db::set_pref("glide_voice", Value::Bool(on));
        self.listen(on, cx);
    }

    pub fn pick_glide_model(&mut self, id: String, cx: &mut Context<Self>) {
        let _ = crate::db::set_pref("glide_model", Value::String(id.clone()));
        self.glide.model_label = crate::brand::model_name(&id);
        self.glide.selected_model = id;
        self.glide.model_notice = None;
        cx.notify();
    }

    /// Models for the panel's menu, and the one in use.
    pub fn glide_models(&self) -> (Vec<(String, String)>, String) {
        let (models, active, _) = self.glide_model_list();
        (models, active)
    }

    pub fn new_glide_chat(&mut self, cx: &mut Context<Self>) {
        self.halt_glide();
        self.glide.turns.clear();
        self.glide.brief.clear();
        self.glide.folded = 0;
        self.glide.folding = false;
        self.glide.chat_gen += 1;
        self.glide.voice_error = None;
        wake();
        cx.notify();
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

    /// What the panel shows now.
    pub fn glide_panel(&self) -> Panel {
        let g = &self.glide;
        let hint = if g.paused {
            tr("You have the mouse")
        } else if g.busy {
            if g.doing.is_empty() { tr("Working…") } else { g.doing.clone() }
        } else if g.speaking {
            tr("Speaking…")
        } else if g.voice_live {
            tr(if g.dictating { "Dictation" } else { "Listening…" })
        } else {
            tr("What should I do?")
        };
        let (note, button) = if let Some((question, _)) = &g.asking {
            (question.clone(), tr("Continue"))
        } else if g.block == Some(Block::Access) {
            (tr("Vouy may not control this Mac yet. Open Settings and turn Vouy on. After an update this can be needed again."), tr("Open Settings"))
        } else if g.block == Some(Block::Voice) {
            let now = voice::install_status();
            if now.running {
                (now.step, String::new())
            } else {
                let default_msg = if cfg!(windows) {
                    tr("Install the better voice models (~615 MB), or keep using built-in Windows speech.")
                } else {
                    tr("Voice needs a one-time download. You can type in the meantime.")
                };
                (now.error.unwrap_or(default_msg), tr("Set up voice"))
            }
        } else if let Some(err) = &g.voice_error {
            (err.clone(), String::new())
        } else if let Some(notice) = &g.model_notice {
            (notice.clone(), String::new())
        } else if let Some(gap) = voice::language_gap(crate::i18n::code()) {
            (tr(gap), String::new())
        } else {
            (String::new(), String::new())
        };
        Panel { busy: g.busy, asking: g.asking.is_some(), listening: g.voice_live, speaking: g.speaking, level: g.voice_level, hint, note, button, heard: g.live_transcript.clone() }
    }

    /// The button under the note.
    pub fn press_glide_button(&mut self, cx: &mut Context<Self>) {
        if self.glide.asking.is_some() {
            self.answer_glide(true, cx);
            return;
        }
        match self.glide.block {
            Some(Block::Access) => {
                preview::glide_exec_action(r#"{"op":"fix_access"}"#);
            }
            Some(Block::Voice) => {
                voice::install();
                wake();
            }
            None => {}
        }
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
        voice::stop();
        voice::hush();
        preview::glide_clear_annotations();
        preview::glide_hud_hide();
        wake();
        cx.notify();
    }

    /// Runs while the panel or voice is open. It sleeps until something happens,
    /// and only looks on its own to draw the voice level.
    fn start_glide_loop(&mut self, cx: &mut Context<Self>) {
        use futures::{FutureExt, StreamExt};
        self.glide.voice_gen = self.glide.voice_gen.wrapping_add(1);
        let epoch = self.glide.voice_gen;
        let (tell, mut hear) = futures::channel::mpsc::unbounded();
        *WAKE.lock().unwrap_or_else(|e| e.into_inner()) = Some(tell);
        voice::on_change(wake);
        #[cfg(vouy_preview)]
        preview::glide_on_event(wake_from_panel);
        let mut shown = (Panel::default(), usize::MAX, 0, 0);
        cx.spawn(async move |this, cx| {
            while let Ok(Some(wait)) = this.update(cx, |app, cx| app.glide_tick(epoch, &mut shown, cx)) {
                let mut timer = std::pin::pin!(cx.background_executor().timer(Duration::from_millis(wait)).fuse());
                futures::select! {
                    _ = hear.next() => while hear.try_recv().is_ok() {},
                    _ = timer => {}
                }
            }
        })
        .detach();
    }

    /// One look at the panel, the voice and the permission. Gives back how long
    /// to sleep, or nothing when this loop is over.
    fn glide_tick(&mut self, epoch: u64, shown: &mut (Panel, usize, usize, u64), cx: &mut Context<Self>) -> Option<u64> {
        if self.glide.voice_gen != epoch || !(self.glide.hud_open || self.glide.voice_live) {
            return None;
        }
        while let Some(event) = preview::glide_hud_poll_event().and_then(|raw| serde_json::from_str::<Value>(&raw).ok()) {
            match event["type"].as_str().unwrap_or_default() {
                "close" => {
                    self.close_glide_hud(cx);
                    return None;
                }
                "stop" => {
                    self.halt_glide();
                    cx.notify();
                }
                "confirm" => self.press_glide_button(cx),
                "new_chat" => self.new_glide_chat(cx),
                "toggle_voice" => self.switch_glide_voice(cx),
                "toggle_mode" => self.glide.thinking_mode = !self.glide.thinking_mode,
                "dictation" => {
                    self.glide.dictating = event["enabled"] == true;
                    self.glide.dictated.clear();
                    self.glide.live_transcript.clear();
                    if self.glide.dictating && !self.glide.voice_live {
                        self.listen(true, cx);
                    }
                }
                "model" => {
                    let name = event["model"].as_str().unwrap_or_default();
                    if let Some((id, _)) = self.glide_model_list().0.into_iter().find(|(_, label)| label == name) {
                        self.pick_glide_model(id, cx);
                    }
                }
                "submit" => self.send_glide_text(event["text"].as_str().unwrap_or_default().trim().to_string(), true, cx),
                _ => {}
            }
        }

        if self.glide.voice_live {
            let now = voice::state();
            self.glide.speaking = now.speaking;
            self.glide.voice_level = if now.speaking { 0.42 } else { now.level };
            if now.needs_model {
                self.glide.block = Some(Block::Voice);
                if !cfg!(windows) {
                    self.glide.voice_live = false;
                    voice::stop();
                }
            } else if let Some(error) = now.error {
                self.glide.voice_live = false;
                self.glide.voice_error = Some(error);
            }
            let said = voice::take_final().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
            if self.glide.dictating {
                if let Some(said) = said {
                    self.glide.dictated = format!("{} {said}", self.glide.dictated).trim().chars().take(12_000).collect();
                }
                self.glide.live_transcript = format!("{} {}", self.glide.dictated, now.partial).trim().to_string();
            } else if let Some(said) = said {
                self.glide.live_transcript.clear();
                self.send_glide_text(said, true, cx);
            } else {
                self.glide.live_transcript = now.partial.trim().to_string();
            }
        }

        // The download is done: listen, as the person wanted.
        if self.glide.block == Some(Block::Voice) && !voice::state().needs_model && !voice::install_status().running {
            self.listen(true, cx);
        }

        // macOS can take the permission away, or give it, at any time.
        if cfg!(target_os = "macos") && self.glide.hud_open && self.glide.checked.is_none_or(|t| t.elapsed() > Duration::from_millis(900)) {
            self.glide.checked = Some(Instant::now());
            let trusted = crate::desktop::call(Value::Null, "trusted").is_ok_and(|v| v["trusted"] == true);
            if !trusted && self.glide.block.is_none() {
                self.glide.block = Some(Block::Access);
            } else if trusted && self.glide.block == Some(Block::Access) {
                self.glide.block = None;
            }
        }

        let panel = self.glide_panel();
        let chars = self.glide.turns.last().map_or(0, |t| t.text.len());
        let chat = (self.glide.turns.len(), chars, self.glide.chat_gen);
        let (new_panel, new_chat) = (panel != shown.0, chat != (shown.1, shown.2, shown.3));
        if new_panel || new_chat {
            if cfg!(vouy_preview) && self.glide.hud_open {
                let mut state = serde_json::json!({"hint": panel.hint, "ask": panel.note, "button": panel.button});
                if new_chat {
                    let from = self.glide.turns.len().saturating_sub(30);
                    state["turns"] = self.glide.turns[from..].iter().map(|t| serde_json::json!({"user": t.user, "text": plain(&t.text)})).collect();
                }
                let flags = panel.listening as i32 | (panel.busy as i32) << 1 | (panel.speaking as i32) << 2 | (panel.asking as i32) << 5;
                preview::glide_hud_set_state(&state.to_string(), &panel.heard, flags, panel.level);
            }
            if self.glide.open || self.glide.pill.is_some() {
                cx.notify();
            }
            *shown = (panel, chat.0, chat.1, chat.2);
        }
        Some(if self.glide.voice_live { 50 } else if self.glide.block.is_some() { 400 } else { 1000 })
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
        self.listen(!self.glide.voice_live, cx);
        if self.glide.voice_live && !self.glide.hud_open {
            self.start_glide_loop(cx);
        }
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
        voice::hush();
        #[cfg(target_os = "macos")]
        preview::glide_clear_annotations();
        #[cfg(not(target_os = "macos"))]
        std::thread::spawn(crate::computer::hide_overlay);
        wake();
    }

    pub fn answer_glide(&mut self, yes: bool, cx: &mut Context<Self>) {
        if let Some((_, reply)) = self.glide.asking.take() {
            let _ = reply.send(yes);
        }
        wake();
        cx.notify();
    }

    /// Stops the task and stays open, ready for the next words.
    pub fn stop_glide_run(&mut self, cx: &mut Context<Self>) {
        self.halt_glide();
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
        voice::stop();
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

    /// Starts on a request. New words while it works change what it does: the
    /// running step ends, and the new run knows what was done so far.
    fn send_glide_text(&mut self, text: String, speak_reply: bool, cx: &mut Context<Self>) {
        if text.trim().is_empty() {
            return;
        }
        self.halt_glide();
        let past = crate::glide::memory(&self.glide.brief, &self.glide.turns[self.glide.folded..]);
        let asked = self.glide.turns.len();
        self.glide.turns.push(Said { user: true, text: text.clone(), did: Vec::new() });
        self.glide.busy = true;
        self.glide.voice_error = None;
        let req_gen = self.glide.req_gen;

        let model = self.glide_model();
        let think = self.glide.thinking_mode;
        let stop = Arc::new(AtomicBool::new(false));
        self.glide.stop = stop.clone();
        self.glide.used = (0, 0);

        enum Note {
            Event(Event),
            Ask(String, mpsc::Sender<bool>),
        }
        let (tell, mut hear) = futures::channel::mpsc::unbounded::<Note>();
        let work = cx.background_executor().spawn(async move {
            // The run before this one lets go of the mouse and keys first.
            static ONE: Mutex<()> = Mutex::new(());
            let _alone = ONE.lock().unwrap_or_else(|e| e.into_inner());
            let mut computer = Computer;
            let mut mind = Model { id: model, think, stop: stop.clone(), fallback_from: None };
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
            .go(&text, &past, &mut mind);
            #[cfg(target_os = "macos")]
            preview::glide_clear_annotations();
            #[cfg(not(target_os = "macos"))]
            crate::computer::hide_overlay();
            (out, mind.fallback_from)
        });
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            // Where the answer is in the chat, once it began.
            let mut answer: Option<usize> = None;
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
                            Note::Event(Event::Did(what)) => app.glide.turns[asked].did.push(what),
                            Note::Event(Event::Say(said)) => {
                                if speak_reply && app.glide.voice_live {
                                    voice::say_more(&format!("{}\n", strip_markdown_for_speech(&said)));
                                }
                                match answer {
                                    Some(at) => app.glide.turns[at].text.push_str(&format!("\n{said}")),
                                    None => {
                                        answer = Some(app.glide.turns.len());
                                        app.glide.turns.push(Said { user: false, text: said, did: Vec::new() });
                                    }
                                }
                            }
                            Note::Ask(q, reply) => app.glide.asking = Some((q, reply)),
                        }
                        wake();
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
            let (out, fallback_from) = work.await;
            let _ = this.update(cx, |app, cx| {
                if app.glide.req_gen != req_gen {
                    return;
                }
                if let Some(bad) = fallback_from {
                    app.glide.model_notice = Some(crate::tf!(
                        "Saved model {model} does not work. Using default instead.",
                        model = crate::brand::model_name(&bad)
                    ));
                }
                app.glide.busy = false;
                app.glide.asking = None;
                app.glide.paused = false;
                app.glide.doing.clear();
                let failed = out.error.is_some();
                let said = out.error.unwrap_or(out.say);
                match answer {
                    Some(at) if !failed => app.glide.turns[at].text = said,
                    _ => {
                        if speak_reply && app.glide.voice_live {
                            voice::say_more(&format!("{}\n", strip_markdown_for_speech(&said)));
                        }
                        app.glide.turns.push(Said { user: false, text: said, did: Vec::new() });
                    }
                }
                voice::finish_saying();
                app.fold_glide(cx);
                wake();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn glide_model(&self) -> String {
        if self.glide.selected_model.trim().is_empty() { self.config("model").map(|c| c.current.clone()).unwrap_or_default() } else { self.glide.selected_model.clone() }
    }

    /// Makes the older part of a long chat short. This runs after an answer, so
    /// nobody waits for it, and the panel still shows every word.
    fn fold_glide(&mut self, cx: &mut Context<Self>) {
        let turns = &self.glide.turns[self.glide.folded..];
        let count = crate::glide::due(turns);
        if count == 0 || self.glide.folding {
            return;
        }
        self.glide.folding = true;
        let (old, brief, chat) = (turns[..count].to_vec(), self.glide.brief.clone(), self.glide.chat_gen);
        let mut mind = Model { id: self.glide_model(), think: false, stop: Arc::default(), fallback_from: None };
        let work = cx.background_executor().spawn(async move { crate::glide::shorten(&brief, &old, &mut mind) });
        cx.spawn(async move |this, cx| {
            let short = work.await;
            let _ = this.update(cx, |app, _| {
                if app.glide.chat_gen != chat {
                    return;
                }
                app.glide.folding = false;
                if let Some(short) = short {
                    app.glide.brief = short;
                    app.glide.folded += count;
                }
            });
        })
        .detach();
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
                    tr("Install Nemotron speech recognition, Supertonic voice, and Silero VAD (~615 MB) for live voice on Linux.")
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
                                .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(tr("Realistic neural voice")))
                                .child(div().text_size(px(12.5)).text_color(t.muted).child(desc)),
                        )
                        .child(
                            button(
                                "glide-install-voice",
                                if st.installing { tr("Installing...") } else { tr("Install voice models") },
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
                                .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(tr("Desktop control permission")))
                                .child(div().text_size(px(12.5)).text_color(t.muted).child(tr("Allow Glide to open apps, capture your screen, and control your Linux desktop."))),
                        )
                        .child(
                            button("glide-enable-cu", tr("Allow control"), true, cx)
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

        if let Some(notice) = s.model_notice.as_deref() {
            feed_col = feed_col.child(
                div()
                    .w_full()
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(12.))
                    .bg(t.field)
                    .text_size(px(12.5))
                    .text_color(t.muted)
                    .child(notice.to_string()),
            );
        }

        if let Some(gap) = voice::language_gap(crate::i18n::code()) {
            feed_col = feed_col.child(
                div()
                    .w_full()
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(12.))
                    .bg(t.field)
                    .text_size(px(12.5))
                    .text_color(t.muted)
                    .child(tr(gap)),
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
