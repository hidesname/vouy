//! A system with no voice.
use super::{Event, Install, emit};

pub fn start(_: &str, epoch: u64) {
    emit(epoch, Event::Failed("Voice is not available on this system.".into()));
}
pub fn stop() {}
pub fn mute(_: bool) {}
pub fn flush(_: u64) {}
pub fn say(_: &str, _: &str, turn: u64) {
    std::thread::spawn(move || super::spoken(turn));
}
pub fn hush() {}
pub fn needs_model() -> Option<bool> {
    Some(false)
}
pub fn install(_: &str) {}
pub fn install_status() -> Install {
    Install::default()
}
pub fn natural_voice(_: &str) -> bool {
    true
}
pub fn shutdown() {}
