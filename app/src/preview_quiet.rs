//! What only macOS has: its voice and Glide panel.
use super::VoiceState;

pub fn voice_start_in(_: &str) -> bool { false }
pub fn voice_stop() {}
pub fn voice_clear_transcript() {}
pub fn voice_state() -> VoiceState { VoiceState::default() }
pub fn glide_hud_show(_models_json: &str, _selected: &str) {}
pub fn glide_hud_hide() {}
pub fn glide_hud_is_open() -> bool { false }
pub fn glide_hud_set_state(_status: &str, _transcript: &str, _flags: i32, _level: f32) {}
pub fn glide_hud_poll_event() -> Option<String> { None }
pub fn glide_exec_action(_json: &str) -> bool { false }
pub fn glide_clear_annotations() {}
