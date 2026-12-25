//! What the rest of the app calls on Linux. The work is in `voice_engine.rs`.
use crate::voice::engine::dictation;
use crate::voice::{engine, install_files};

#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub struct LinuxVoiceState {
    pub listening: bool,
    pub speaking: bool,
    pub level: f32,
    pub text: String,
    pub last_speech_ms: i64,
    pub has_error: bool,
}

#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub struct InstallStatus {
    pub installing: bool,
    pub step: String,
    pub error: Option<String>,
}

pub fn models_installed() -> bool {
    install_files::files().is_some()
}

#[allow(dead_code)]
pub fn install_status() -> InstallStatus {
    let s = install_files::status();
    InstallStatus { installing: s.running, step: s.step, error: s.error }
}

pub fn start_install_models() {
    engine::install("");
}

pub fn voice_state() -> LinuxVoiceState {
    let h = dictation::state();
    LinuxVoiceState {
        listening: h.listening,
        speaking: crate::voice::state().speaking,
        level: h.level,
        has_error: h.error.is_some(),
        text: h.error.map(|e| crate::i18n::tr(&e)).unwrap_or(h.text),
        last_speech_ms: h.last_ms,
    }
}

pub fn clear_transcript() {
    dictation::clear();
}

pub fn start_dictation(code: &str) {
    dictation::start(code);
}

#[allow(dead_code)]
pub fn start_listening() {
    dictation::start(crate::i18n::code());
}

pub fn finish_capture() {
    dictation::finish();
}

pub fn stop_listening() {
    dictation::stop();
}

pub fn speak(text: &str) {
    crate::voice::say(text);
}

pub fn stop_speaking() {
    crate::voice::hush();
}
