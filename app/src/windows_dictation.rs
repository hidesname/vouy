//! The chat's dictation on Windows. The work is in `voice_engine.rs`.
use crate::preview::VoiceState;
use crate::voice::engine::dictation;
pub use dictation::{clear as voice_clear_transcript, finish as finish_capture, stop as voice_stop};

pub fn voice_state() -> VoiceState {
    let h = dictation::state();
    VoiceState {
        listening: h.listening,
        level: h.level,
        has_error: h.error.is_some(),
        text: h.error.map(|e| crate::i18n::tr(&e)).unwrap_or(h.text),
        last_speech_ms: h.last_ms,
        ..Default::default()
    }
}

pub fn voice_start_in(code: &str) -> bool {
    dictation::start(code);
    true
}
