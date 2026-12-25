//! The bridge to `apple/voice.swift`.
use super::{Event, Install, emit};
use std::ffi::{CStr, CString, c_char};
use std::sync::{Mutex, Once};

unsafe extern "C" {
    fn vouy_voice_live_events(f: Option<extern "C" fn(i32, u64, f32, *const c_char)>);
    fn vouy_voice_live_start(language: *const c_char, epoch: u64);
    fn vouy_voice_live_mute(on: i32);
    fn vouy_voice_live_flush(id: u64);
    fn vouy_voice_live_say(language: *const c_char, text: *const c_char, turn: u64);
    fn vouy_voice_live_model(language: *const c_char, done: extern "C" fn(i32));
    fn vouy_voice_live_install(language: *const c_char, done: extern "C" fn(i32));
    fn vouy_voice_live_natural(language: *const c_char) -> i32;
    fn vouy_voice_stop();
    fn vouy_voice_stop_speaking();
}

static INSTALL: Mutex<Install> = Mutex::new(Install { running: false, step: String::new(), error: None });

fn c(text: &str) -> CString {
    CString::new(text.replace('\0', " ")).unwrap_or_default()
}

/// `id` is the epoch, the flush or the turn, depending on the kind.
extern "C" fn event(kind: i32, id: u64, value: f32, text: *const c_char) {
    let text = if text.is_null() { String::new() } else { unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned() };
    match kind {
        0 => emit(id, Event::Sound { rms: value, voiced: None }),
        1 => emit(id, Event::Partial(text)),
        2 => {
            let epoch = super::core().epoch;
            emit(epoch, Event::Flushed { id, text });
        }
        3 => emit(id, Event::Ready { echo_free: value > 0. }),
        4 => emit(id, Event::Failed(text)),
        5 => super::spoken(id),
        _ => {}
    }
}

extern "C" fn model(answer: i32) {
    super::set_needs_model(answer == 1);
}

fn ready() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe { vouy_voice_live_events(Some(event)) });
}

pub fn start(language: &str, epoch: u64) {
    ready();
    let language = c(language);
    unsafe {
        vouy_voice_live_start(language.as_ptr(), epoch);
        vouy_voice_live_model(language.as_ptr(), model);
    }
}

pub fn stop() {
    unsafe { vouy_voice_stop() }
}

pub fn mute(on: bool) {
    unsafe { vouy_voice_live_mute(on as i32) }
}

pub fn flush(id: u64) {
    unsafe { vouy_voice_live_flush(id) }
}

pub fn say(language: &str, text: &str, turn: u64) {
    ready();
    unsafe { vouy_voice_live_say(c(language).as_ptr(), c(text).as_ptr(), turn) }
}

pub fn hush() {
    unsafe { vouy_voice_stop_speaking() }
}

pub fn needs_model() -> Option<bool> {
    None
}

pub fn install(language: &str) {
    extern "C" fn done(ok: i32) {
        *INSTALL.lock().unwrap() = Install {
            error: (ok == 0).then(|| crate::i18n::tr("macOS could not install the speech model.").to_string()),
            ..Install::default()
        };
        if ok != 0 {
            super::set_needs_model(false);
        }
        super::tell();
    }
    let mut now = INSTALL.lock().unwrap();
    if now.running {
        return;
    }
    *now = Install { running: true, step: crate::i18n::tr("Installing the speech model...").to_string(), error: None };
    drop(now);
    unsafe { vouy_voice_live_install(c(language).as_ptr(), done) }
}

pub fn install_status() -> Install {
    INSTALL.lock().unwrap().clone()
}

pub fn natural_voice(language: &str) -> bool {
    unsafe { vouy_voice_live_natural(c(language).as_ptr()) != 0 }
}

pub fn shutdown() {}
