//! Glide's voice, the same on every system: it hears, and it speaks.
//! Everything happens on this computer. Nothing here blocks the caller.
//!
//! macOS uses Apple's own recogniser and voices (`apple/voice.swift`). Linux
//! and Windows run open models on the processor (`voice_engine.rs`). Windows
//! has its built-in speech until those are installed.
//! What to do with all they report is decided once, here.

use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Instant;

#[path = "voice_logic.rs"]
pub mod logic;

#[cfg(any(target_os = "linux", windows, test))]
#[path = "voice_engine.rs"]
pub mod engine;
#[cfg(any(target_os = "linux", windows, test))]
#[path = "voice_install.rs"]
pub mod install_files;
#[cfg(any(target_os = "linux", windows, test))]
#[path = "voice_sherpa.rs"]
mod sherpa;
#[cfg(target_os = "linux")]
#[path = "voice_pulse.rs"]
mod audio;
#[cfg(windows)]
#[path = "voice_wasapi.rs"]
mod audio;
#[cfg(all(test, not(any(target_os = "linux", windows))))]
#[path = "voice_pulse.rs"]
mod audio;
#[cfg(windows)]
#[path = "voice_windows.rs"]
pub mod windows_speech;

#[cfg(all(target_os = "macos", vouy_preview))]
#[path = "voice_mac.rs"]
mod sys;
#[cfg(any(target_os = "linux", windows))]
use engine as sys;
#[cfg(not(any(all(target_os = "macos", vouy_preview), target_os = "linux", windows)))]
#[path = "voice_none.rs"]
mod sys;

use logic::{EndOfSpeech, Loudness, Splitter, TalkOver};

#[derive(Clone, Debug, Default)]
pub struct State {
    pub listening: bool,
    pub speaking: bool,
    pub level: f32,
    pub partial: String,
    pub error: Option<String>,
    /// `install` would bring a speech model this computer lacks. On Linux
    /// nothing works without it. Elsewhere it only makes the voice better.
    pub needs_model: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Install {
    pub running: bool,
    /// What it does now, ready to show.
    pub step: String,
    pub error: Option<String>,
}

/// What a system reports while it listens and speaks.
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub enum Event {
    /// The microphone is open. `echo_free` when it does not hear Vouy.
    Ready { echo_free: bool },
    /// About 20 ms of sound. `voiced` when the system knows speech itself.
    Sound { rms: f32, voiced: Option<bool> },
    /// All words of this utterance so far.
    Partial(String),
    /// The recogniser found the end of an utterance on its own.
    Settled(String),
    /// The answer to `flush`.
    Flushed { id: u64, text: String },
    Failed(String),
}

#[derive(Debug, PartialEq)]
enum Act {
    Flush(u64),
    Hush,
    Tell,
}

struct Flush {
    id: u64,
    since: u64,
    /// The guess was used already, or the words are not wanted.
    answered: bool,
}

#[derive(Default)]
struct Core {
    epoch: u64,
    turn: u64,
    flushes: u64,
    wanted: bool,
    listening: bool,
    muted: bool,
    echo_free: bool,
    level: f32,
    partial: String,
    finals: Vec<String>,
    error: Option<String>,
    needs_model: bool,
    language: String,
    end: EndOfSpeech,
    loud: Loudness,
    over: TalkOver,
    flush: Option<Flush>,
    /// Pieces handed to the system and not heard yet.
    pending: usize,
    split: Splitter,
    /// Vouy's latest words, to know them when they come back as an echo.
    said: String,
    said_until: u64,
}

/// How long the recogniser may take before its last guess is used instead.
const FINAL_WAIT: u64 = 250;
const ECHO_TAIL: u64 = 1200;

impl Core {
    fn listen(&mut self, language: &str) -> u64 {
        self.epoch += 1;
        self.wanted = true;
        self.listening = false;
        self.muted = false;
        self.error = None;
        self.finals.clear();
        self.language = language.to_string();
        self.clear();
        self.epoch
    }

    fn clear(&mut self) {
        self.partial.clear();
        self.level = 0.;
        self.flush = None;
        self.end.reset();
        self.over = TalkOver::default();
    }

    fn quiet(&mut self) {
        self.epoch += 1;
        self.wanted = false;
        self.listening = false;
        self.clear();
    }

    /// Stops Vouy's own voice. What it still had to say is dropped.
    fn hush(&mut self) {
        self.turn += 1;
        self.pending = 0;
        self.split = Splitter::default();
        self.said.clear();
    }

    fn echo(&self, now: u64, text: &str) -> bool {
        (self.pending > 0 || now < self.said_until) && logic::is_echo(text, &self.said)
    }

    fn flush(&mut self, now: u64, answered: bool) -> Act {
        self.flushes += 1;
        self.flush = Some(Flush { id: self.flushes, since: now, answered });
        Act::Flush(self.flushes)
    }

    /// Takes a finished utterance. True when there was something to hear.
    fn take(&mut self, now: u64, text: &str) -> bool {
        let mut text = logic::tidy(text);
        if text.is_empty() {
            text = logic::tidy(&self.partial);
        }
        self.partial.clear();
        self.end.reset();
        if text.is_empty() || self.echo(now, &text) {
            return false;
        }
        self.finals.push(text);
        true
    }

    fn hear(&mut self, now: u64, event: Event) -> Vec<Act> {
        let mut acts = Vec::new();
        if !self.wanted {
            return acts;
        }
        match event {
            Event::Ready { echo_free } => {
                self.listening = true;
                self.echo_free = echo_free;
                acts.push(Act::Tell);
            }
            Event::Failed(why) => {
                self.quiet();
                self.error = Some(why);
                acts.push(Act::Tell);
            }
            Event::Sound { rms, voiced } => {
                let voiced = voiced.unwrap_or_else(|| self.loud.hear(rms));
                if self.muted || (self.pending > 0 && !self.echo_free) {
                    self.level = 0.;
                    return acts;
                }
                self.level = self.level * 0.62 + (rms * 11.).min(1.) * 0.38;
                if self.pending > 0 && self.over.hear(now, voiced, rms) {
                    self.hush();
                    acts.extend([Act::Hush, Act::Tell]);
                }
                match &self.flush {
                    Some(f) if !f.answered && now.saturating_sub(f.since) >= FINAL_WAIT && logic::has_words(&self.partial) => {
                        if let Some(f) = &mut self.flush {
                            f.answered = true;
                        }
                        if self.take(now, "") {
                            acts.push(Act::Tell);
                        }
                    }
                    Some(f) if now.saturating_sub(f.since) >= 1500 => self.flush = None,
                    Some(_) => {}
                    None => {
                        if self.end.hear(now, voiced, &self.partial) {
                            acts.push(self.flush(now, false));
                        }
                    }
                }
            }
            Event::Partial(text) => {
                // Words of an utterance that was already taken.
                if self.muted || self.flush.as_ref().is_some_and(|f| f.answered) {
                    return acts;
                }
                let text = logic::tidy(&text);
                if self.pending > 0 {
                    if !self.echo_free || text.is_empty() || self.echo(now, &text) {
                        return acts;
                    }
                    self.hush();
                    acts.extend([Act::Hush, Act::Tell]);
                }
                self.partial = text;
            }
            Event::Settled(text) => {
                if !self.muted && !(self.pending > 0 && !self.echo_free) && self.take(now, &text) {
                    acts.push(Act::Tell);
                }
            }
            Event::Flushed { id, text } => {
                let Some(f) = self.flush.take_if(|f| f.id == id) else { return acts };
                if !f.answered && self.take(now, &text) {
                    acts.push(Act::Tell);
                }
            }
        }
        acts
    }

    fn mute(&mut self, now: u64, on: bool) -> Option<Act> {
        if self.muted == on {
            return None;
        }
        self.muted = on;
        if !on {
            return None;
        }
        self.clear();
        // Half a sentence from before must not come out later.
        Some(self.flush(now, true))
    }

    fn speak(&mut self, piece: &str) {
        self.pending += 1;
        self.said.push(' ');
        self.said.push_str(piece);
        // The end is enough to know an echo.
        if self.said.len() > 1200 {
            let mut at = self.said.len() - 800;
            while !self.said.is_char_boundary(at) {
                at += 1;
            }
            self.said.drain(..at);
        }
    }

    /// A piece was heard to its end. True when it was the last one.
    fn spoken(&mut self, now: u64, turn: u64) -> bool {
        if turn != self.turn || self.pending == 0 {
            return false;
        }
        self.pending -= 1;
        self.said_until = now + ECHO_TAIL;
        self.pending == 0
    }
}

static CORE: LazyLock<Mutex<Core>> = LazyLock::new(Default::default);
static CHANGED: Mutex<Option<fn()>> = Mutex::new(None);

fn core() -> MutexGuard<'static, Core> {
    CORE.lock().unwrap_or_else(|e| e.into_inner())
}

fn now() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_millis() as u64
}

fn tell() {
    let call = *CHANGED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(call) = call {
        call();
    }
}

/// Called by the systems, from any thread.
#[cfg_attr(not(any(target_os = "macos", target_os = "linux", windows)), allow(dead_code))]
fn emit(epoch: u64, event: Event) {
    let acts = {
        let mut core = core();
        if core.epoch != epoch {
            return;
        }
        let failed = matches!(event, Event::Failed(_));
        let acts = core.hear(now(), event);
        drop(core);
        if failed {
            sys::stop();
        }
        acts
    };
    for act in acts {
        match act {
            Act::Flush(id) => sys::flush(id),
            Act::Hush => sys::hush(),
            Act::Tell => tell(),
        }
    }
}

#[cfg_attr(not(any(target_os = "macos", target_os = "linux", windows)), allow(dead_code))]
fn spoken(turn: u64) {
    let last = core().spoken(now(), turn);
    if last {
        tell();
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn set_needs_model(needs: bool) {
    let changed = {
        let mut core = core();
        std::mem::replace(&mut core.needs_model, needs) != needs
    };
    if changed {
        tell();
    }
}

/// `language` is a code such as "en" or "pt-BR".
pub fn start(language: &str) {
    let epoch = core().listen(language);
    sys::start(language, epoch);
}

/// Stops listening. What is being said aloud goes on; see `hush`.
pub fn stop() {
    core().quiet();
    sys::stop();
}

/// The microphone stays open, but nothing is recognised.
pub fn mute(on: bool) {
    let act = core().mute(now(), on);
    sys::mute(on);
    if let Some(Act::Flush(id)) = act {
        sys::flush(id);
    }
}

pub fn state() -> State {
    let needs = sys::needs_model();
    let core = core();
    State {
        listening: core.listening,
        speaking: core.pending > 0,
        level: core.level,
        partial: core.partial.clone(),
        error: core.error.as_deref().map(crate::i18n::tr),
        needs_model: needs.unwrap_or(core.needs_model),
    }
}

/// What the person said, once they are done. Gives each text once.
pub fn take_final() -> Option<String> {
    let texts = std::mem::take(&mut core().finals);
    texts.into_iter().reduce(|a, b| logic::join(&a, &b))
}

/// Says this instead of what is being said now.
pub fn say(text: &str) {
    hush();
    say_more(text);
    finish_saying();
}

/// Adds text as it arrives. Each sentence is spoken once it is complete,
/// after those before it.
pub fn say_more(text: &str) {
    let mut core = core();
    let pieces = core.split.push(text);
    speak(core, pieces);
}

/// No more text comes. Says what is left.
pub fn finish_saying() {
    let mut core = core();
    let rest = core.split.finish();
    speak(core, rest);
}

fn speak(mut core: MutexGuard<'static, Core>, pieces: impl IntoIterator<Item = String>) {
    let language = if core.language.is_empty() { crate::i18n::code().to_string() } else { core.language.clone() };
    // Under the lock, so two callers cannot mix their sentences.
    for piece in pieces {
        core.speak(&piece);
        sys::say(&language, &piece, core.turn);
    }
}

/// Stops speaking at once.
pub fn hush() {
    let was = {
        let mut core = core();
        let was = core.pending > 0;
        core.hush();
        was
    };
    if was {
        sys::hush();
    }
}

/// `call` runs on any thread when a final text, an error or the end of speech
/// arrives, and when the microphone opens. It should only wake the panel.
pub fn on_change(call: fn()) {
    *CHANGED.lock().unwrap_or_else(|e| e.into_inner()) = Some(call);
}

/// Fetches the missing speech model. Only after the person asked for it.
#[allow(dead_code)]
pub fn install() {
    let language = core().language.clone();
    sys::install(if language.is_empty() { crate::i18n::code() } else { &language });
}

#[allow(dead_code)]
pub fn install_status() -> Install {
    sys::install_status()
}

/// False when only a basic voice is installed and the system offers better
/// ones, so the panel can say where to get one.
#[allow(dead_code)]
pub fn natural_voice() -> bool {
    sys::natural_voice(crate::i18n::code())
}

/// Before the app quits.
pub fn shutdown() {
    hush();
    stop();
    sys::shutdown();
}

/// Explains when the local voice models on Linux or Windows do not cover this language.
pub fn language_gap(code: &str) -> Option<&'static str> {
    if !cfg!(any(target_os = "linux", windows)) {
        return None;
    }
    let base = code.split('-').next().unwrap_or(code).to_ascii_lowercase();
    match base.as_str() {
        "fa" => Some("Persian is not supported by the local voice models yet."),
        "id" => Some("Indonesian speech recognition is not supported by the local voice model yet."),
        "zh" if cfg!(target_os = "linux") => Some("Chinese voice output is not available on Linux yet."),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> Core {
        let mut c = Core::default();
        c.listen("en");
        c.hear(0, Event::Ready { echo_free: true });
        c
    }

    fn sound(c: &mut Core, from: u64, to: u64, rms: f32) -> Option<(u64, Vec<Act>)> {
        (from / 20..to / 20).map(|t| t * 20).find_map(|t| {
            let acts = c.hear(t, Event::Sound { rms, voiced: None });
            (!acts.is_empty()).then_some((t, acts))
        })
    }

    #[test]
    fn the_answer_is_there_within_400_ms() {
        let mut c = on();
        assert!(sound(&mut c, 0, 1000, 0.08).is_none());
        c.hear(1000, Event::Partial("Open the settings".into()));
        assert_eq!(c.partial, "Open the settings");
        let (at, acts) = sound(&mut c, 1000, 2000, 0.001).unwrap();
        assert!(at - 1000 <= 320);
        assert_eq!(acts, [Act::Flush(1)]);
        assert_eq!(c.hear(at + 20, Event::Flushed { id: 1, text: "Open the settings.".into() }), [Act::Tell]);
        assert_eq!(c.finals, ["Open the settings."]);
        assert!(c.partial.is_empty());
        assert!(sound(&mut c, at + 40, at + 3000, 0.001).is_none(), "said once");
    }

    #[test]
    fn a_slow_recogniser_does_not_hold_up_the_answer() {
        let mut c = on();
        sound(&mut c, 0, 1000, 0.08);
        c.hear(1000, Event::Partial("Stop it".into()));
        let (at, _) = sound(&mut c, 1000, 2000, 0.001).unwrap();
        let (then, acts) = sound(&mut c, at + 20, 3000, 0.001).unwrap();
        assert!(then - at <= 260);
        assert_eq!(acts, [Act::Tell]);
        assert_eq!(c.finals, ["Stop it"]);
        // The late answer is the same words, so it is dropped.
        c.hear(then + 20, Event::Partial("Stop it.".into()));
        assert!(c.hear(then + 40, Event::Flushed { id: 1, text: "Stop it.".into() }).is_empty());
        assert_eq!(c.finals.len(), 1);
        assert!(c.partial.is_empty());
    }

    #[test]
    fn dots_from_the_recogniser_fall_back_to_the_words() {
        let mut c = on();
        sound(&mut c, 0, 1000, 0.08);
        c.hear(1000, Event::Partial("What is this".into()));
        let (at, _) = sound(&mut c, 1000, 2000, 0.001).unwrap();
        c.hear(at, Event::Flushed { id: 1, text: ",...".into() });
        assert_eq!(c.finals, ["What is this"]);
    }

    #[test]
    fn talking_over_vouy_stops_it() {
        let mut c = on();
        c.speak("I opened the settings page.");
        let (at, acts) = sound(&mut c, 1000, 2000, 0.08).unwrap();
        assert!(at - 1000 <= 200);
        assert_eq!(acts, [Act::Hush, Act::Tell]);
        assert_eq!(c.pending, 0);
        // Its own words do not stop it. Other words do.
        c.speak("I opened the settings page.");
        assert!(c.hear(3000, Event::Partial("the settings page".into())).is_empty());
        assert!(c.partial.is_empty());
        assert_eq!(c.hear(3020, Event::Partial("no wait".into())), [Act::Hush, Act::Tell]);
        assert_eq!(c.partial, "no wait");
    }

    #[test]
    fn without_echo_cancelling_it_does_not_listen_to_itself() {
        let mut c = on();
        c.echo_free = false;
        c.speak("Hello there.");
        assert!(sound(&mut c, 0, 2000, 0.2).is_none());
        assert!(c.hear(2000, Event::Partial("anything".into())).is_empty());
        assert_eq!(c.level, 0.);
    }

    #[test]
    fn speaking_ends_with_the_last_piece_of_this_turn() {
        let mut c = on();
        c.speak("One.");
        c.speak("Two.");
        assert!(!c.spoken(10, c.turn));
        assert!(c.spoken(20, c.turn));
        c.speak("Old.");
        let old = c.turn;
        c.hush();
        c.speak("New.");
        assert!(!c.spoken(30, old));
        assert_eq!(c.pending, 1);
    }

    #[test]
    fn muted_words_are_gone_and_an_error_stops_it() {
        let mut c = on();
        c.hear(0, Event::Partial("a secret".into()));
        assert_eq!(c.mute(0, true), Some(Act::Flush(1)));
        assert!(sound(&mut c, 0, 500, 0.2).is_none());
        c.mute(500, false);
        assert!(c.hear(510, Event::Flushed { id: 1, text: "a secret".into() }).is_empty());
        assert!(c.finals.is_empty());
        c.hear(600, Event::Failed("No microphone connected.".into()));
        assert!(!c.listening && c.error.is_some());
        assert!(c.hear(620, Event::Partial("late".into())).is_empty());
    }
}
