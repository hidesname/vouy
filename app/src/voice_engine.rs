//! Listening and speaking on Linux and Windows, with open models that run on
//! the processor: Nemotron streaming hears, Supertonic speaks.
//!
//! One thread reads the microphone, one recognises, one makes the sound of
//! each sentence and one plays it, so none waits for another.

use super::audio::{Mic, Speaker, echo_off};
use super::sherpa::{Ear, Mouth, Vad};
use super::{Event, Install, emit, install_files, logic, spoken};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Condvar, LazyLock, Mutex, Once, mpsc};
use std::time::{Duration, Instant};

/// 20 ms at 16 kHz.
const CHUNK: usize = 320;
/// Sound kept from before speech was noticed, so no first letter is lost.
const LEAD: usize = 20;

/// Who gets what is heard: Glide or the chat's dictation.
pub type Sink = Arc<dyn Fn(Event) + Send + Sync>;

static SESSION: AtomicU64 = AtomicU64::new(0);
static MUTED: AtomicBool = AtomicBool::new(false);
static FLUSH: AtomicU64 = AtomicU64::new(0);
/// Set while the canceller runs, so the voice is played through it.
static ECHO: AtomicBool = AtomicBool::new(false);
static OPEN: Mutex<()> = Mutex::new(());

/// Loaded models stay for a while. Loading them takes seconds.
struct Kept<T> {
    model: Option<Arc<T>>,
    used: Instant,
}
static EAR: LazyLock<Mutex<Kept<Ear>>> = LazyLock::new(|| Mutex::new(Kept { model: None, used: Instant::now() }));
const KEEP: Duration = Duration::from_secs(180);

fn ear(files: &super::sherpa::Files) -> Result<Arc<Ear>, String> {
    let mut kept = EAR.lock().unwrap();
    kept.used = Instant::now();
    if let Some(ear) = &kept.model {
        return Ok(ear.clone());
    }
    let ear = Arc::new(Ear::new(files)?);
    kept.model = Some(ear.clone());
    Ok(ear)
}

/// Gives the memory back once nobody has listened for a while.
fn forget_later() {
    std::thread::spawn(|| {
        std::thread::sleep(KEEP + Duration::from_secs(1));
        let mut kept = EAR.lock().unwrap();
        if kept.used.elapsed() >= KEEP && kept.model.as_ref().is_some_and(|m| Arc::strong_count(m) == 1) {
            kept.model = None;
        }
    });
}

pub fn start(language: &str, epoch: u64) {
    #[cfg(windows)]
    if install_files::files().is_none() {
        SESSION.fetch_add(1, SeqCst);
        return super::windows_speech::listen(language, Arc::new(move |e| emit(epoch, e)));
    }
    listen(language, true, Arc::new(move |e| emit(epoch, e)));
}

/// `echo` turns on the system's echo canceller.
pub fn listen(language: &str, echo: bool, sink: Sink) {
    let session = SESSION.fetch_add(1, SeqCst) + 1;
    MUTED.store(false, SeqCst);
    FLUSH.store(0, SeqCst);
    let language = language.split('-').next().unwrap_or("en").to_string();
    std::thread::spawn(move || {
        let fail = |why: String| {
            if SESSION.load(SeqCst) == session {
                sink(Event::Failed(why));
            }
        };
        let Some(files) = install_files::files() else {
            return fail("Install the voice models first.".into());
        };
        let (send, sound) = mpsc::channel();
        let mic = {
            let sink = sink.clone();
            std::thread::spawn(move || capture(session, echo, sink, send))
        };
        let heard = Vad::new(&files).and_then(|vad| Ok((vad, ear(&files)?))).map(|(vad, ear)| recognise(session, vad, ear, &language, &sound, &sink));
        drop(sound);
        let _ = mic.join();
        EAR.lock().unwrap().used = Instant::now();
        forget_later();
        if let Err(why) = heard {
            fail(why);
        }
    });
}

fn capture(session: u64, echo: bool, sink: Sink, send: mpsc::Sender<Vec<f32>>) {
    // One session's microphone is closed before the next one opens.
    let _one = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    let here = || SESSION.load(SeqCst) == session;
    if !here() {
        return;
    }
    let (mut mic, cancelled) = match Mic::open(echo) {
        Ok(m) => m,
        Err(why) => return sink(Event::Failed(why)),
    };
    ECHO.store(cancelled, SeqCst);
    sink(Event::Ready { echo_free: cancelled });
    let mut chunk = vec![0.; CHUNK];
    while here() {
        if !mic.read(&mut chunk) {
            if here() {
                sink(Event::Failed("Microphone disconnected.".into()));
            }
            break;
        }
        if send.send(chunk.clone()).is_err() {
            break;
        }
    }
    drop(mic);
    ECHO.store(false, SeqCst);
    if echo {
        echo_off();
    }
}

fn recognise(session: u64, mut vad: Vad, ear: Arc<Ear>, language: &str, sound: &mpsc::Receiver<Vec<f32>>, sink: &Sink) {
    let mut lead: VecDeque<Vec<f32>> = VecDeque::new();
    let mut take = None;
    while let Ok(chunk) = sound.recv() {
        if SESSION.load(SeqCst) != session {
            return;
        }
        let deaf = MUTED.load(SeqCst) || (PLAYER.busy.load(SeqCst) && !ECHO.load(SeqCst));
        if deaf {
            take = None;
            lead.clear();
        }
        let voiced = vad.hear(&chunk) && !deaf;
        let rms = (chunk.iter().map(|s| s * s).sum::<f32>() / chunk.len() as f32).sqrt();
        // The model only runs from the first sign of speech to the flush.
        if voiced && take.is_none() {
            let mut t = ear.take(language);
            for old in lead.drain(..) {
                t.feed(&old);
            }
            take = Some(t);
        }
        if let Some(t) = &mut take {
            if let Some(text) = t.feed(&chunk) {
                sink(Event::Partial(text.to_string()));
            }
        } else if !deaf {
            lead.push_back(chunk);
            if lead.len() > LEAD {
                lead.pop_front();
            }
        }
        sink(Event::Sound { rms, voiced: Some(voiced) });
        let id = FLUSH.swap(0, SeqCst);
        if id != 0 {
            let text = take.take().map(|t| t.end()).unwrap_or_default();
            sink(Event::Flushed { id, text });
        }
    }
}

pub fn stop() {
    SESSION.fetch_add(1, SeqCst);
    #[cfg(windows)]
    super::windows_speech::stop();
}

pub fn mute(on: bool) {
    MUTED.store(on, SeqCst);
}

pub fn flush(id: u64) {
    FLUSH.store(id, SeqCst);
}

struct Line {
    text: String,
    language: String,
    turn: u64,
}

#[derive(Default)]
struct Player {
    lines: Mutex<VecDeque<Line>>,
    more: Condvar,
    /// Goes up with every `hush`. Older sound is dropped.
    cut: AtomicU64,
    busy: AtomicBool,
}
static PLAYER: LazyLock<Player> = LazyLock::new(Default::default);

pub fn say(language: &str, text: &str, turn: u64) {
    static THREADS: Once = Once::new();
    THREADS.call_once(|| {
        let (send, sound) = mpsc::sync_channel(2);
        std::thread::spawn(move || make(send));
        std::thread::spawn(move || play(sound));
    });
    PLAYER.lines.lock().unwrap().push_back(Line { text: text.into(), language: language.into(), turn });
    PLAYER.more.notify_one();
}

pub fn hush() {
    PLAYER.cut.fetch_add(1, SeqCst);
    PLAYER.lines.lock().unwrap().clear();
}

struct Sound {
    samples: Vec<f32>,
    rate: u32,
    turn: u64,
    cut: u64,
}

/// Languages the open voice speaks.
const SPOKEN: &[&str] = &[
    "ar", "bg", "cs", "da", "de", "el", "en", "es", "et", "fi", "fr", "hi", "hr", "hu", "id", "it", "ja", "ko", "lt", "lv", "nl", "pl", "pt", "ro", "ru",
    "sk", "sl", "sv", "tr", "uk", "vi",
];

fn make(send: mpsc::SyncSender<Sound>) {
    let mut mouth: Option<Mouth> = None;
    loop {
        let (line, cut) = {
            let mut lines = PLAYER.lines.lock().unwrap();
            loop {
                if let Some(line) = lines.pop_front() {
                    break (line, PLAYER.cut.load(SeqCst));
                }
                let (next, late) = PLAYER.more.wait_timeout(lines, KEEP).unwrap();
                lines = next;
                if late.timed_out() {
                    mouth = None;
                }
            }
        };
        let code = line.language.split('-').next().unwrap_or("en");
        if mouth.is_none() && SPOKEN.contains(&code) {
            mouth = install_files::files().and_then(|f| Mouth::new(&f).ok());
        }
        let go = || PLAYER.cut.load(SeqCst) == cut;
        let made = match &mouth {
            Some(m) if SPOKEN.contains(&code) => m.speak(&line.text, code, &go),
            _ => system_voice(&line.text, &line.language),
        };
        // Without a voice the sentence still counts as said.
        let (samples, rate) = made.unwrap_or((Vec::new(), 16000));
        if send.send(Sound { samples, rate, turn: line.turn, cut }).is_err() {
            return;
        }
    }
}

#[cfg(windows)]
fn system_voice(text: &str, language: &str) -> Option<(Vec<f32>, u32)> {
    super::windows_speech::speak(text, language)
}
#[cfg(not(windows))]
fn system_voice(_: &str, _: &str) -> Option<(Vec<f32>, u32)> {
    None
}

fn play(sound: mpsc::Receiver<Sound>) {
    let mut speaker: Option<(Speaker, bool)> = None;
    loop {
        let s = match sound.recv_timeout(Duration::from_secs(5)) {
            Ok(s) => s,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                speaker = None;
                continue;
            }
            Err(_) => return,
        };
        let echo = ECHO.load(SeqCst);
        if speaker.as_ref().is_none_or(|(o, e)| o.rate != s.rate || *e != echo) {
            speaker = Speaker::open(s.rate, echo).ok().map(|o| (o, echo));
        }
        let live = || PLAYER.cut.load(SeqCst) == s.cut;
        if let Some((out, _)) = &mut speaker
            && live()
        {
            PLAYER.busy.store(true, SeqCst);
            let ok = s.samples.chunks((s.rate / 50).max(1) as usize).all(|c| live() && out.write(c));
            if !live() {
                out.flush();
            } else if !ok {
                speaker = None;
            } else if PLAYER.lines.lock().unwrap().is_empty() {
                out.drain();
            }
            PLAYER.busy.store(false, SeqCst);
        }
        if live() {
            spoken(s.turn);
        }
    }
}

pub fn needs_model() -> Option<bool> {
    Some(install_files::files().is_none())
}

pub fn install(_: &str) {
    install_files::start(super::tell);
}

pub fn install_status() -> Install {
    install_files::status()
}

pub fn natural_voice(_: &str) -> bool {
    install_files::files().is_some()
}

/// Waits a moment for the microphone to close and the canceller to go.
pub fn shutdown() {
    let until = Instant::now() + Duration::from_millis(400);
    while Instant::now() < until && OPEN.try_lock().is_err() {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The chat's dictation: all that was said since it began, as one text.
pub mod dictation {
    use super::*;

    #[derive(Clone, Default)]
    pub struct Heard {
        pub listening: bool,
        pub level: f32,
        /// Finished sentences.
        pub done: String,
        /// With the words still being recognised.
        pub text: String,
        pub last_ms: i64,
        pub error: Option<String>,
    }

    #[derive(Default)]
    struct Now {
        heard: Heard,
        id: u64,
        flushes: u64,
        /// The flush that ends dictation.
        last: Option<u64>,
        waiting: Option<u64>,
        end: logic::EndOfSpeech,
        partial: String,
    }
    static NOW: LazyLock<Mutex<Now>> = LazyLock::new(Default::default);

    fn lock() -> std::sync::MutexGuard<'static, Now> {
        NOW.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn state() -> Heard {
        lock().heard.clone()
    }

    pub fn clear() {
        let mut n = lock();
        n.heard.done.clear();
        n.heard.text.clear();
        n.heard.error = None;
        n.heard.last_ms = 0;
        n.partial.clear();
    }

    pub fn start(language: &str) {
        let id = {
            let mut n = lock();
            *n = Now { id: n.id + 1, ..Now::default() };
            n.heard.listening = true;
            n.id
        };
        let sink: Sink = Arc::new(move |e| hear(id, e));
        #[cfg(windows)]
        if install_files::files().is_none() {
            SESSION.fetch_add(1, SeqCst);
            return super::super::windows_speech::listen(language, sink);
        }
        listen(language, false, sink);
    }

    fn hear(id: u64, event: Event) {
        let ask = {
            let mut n = lock();
            if n.id != id {
                return;
            }
            n.hear(super::super::now(), event)
        };
        match ask {
            Some(Ask::Flush(f)) => flush(f),
            Some(Ask::Stop) => super::stop(),
            None => {}
        }
    }

    #[derive(Debug, PartialEq)]
    enum Ask {
        Flush(u64),
        Stop,
    }

    impl Now {
        fn hear(&mut self, now: u64, event: Event) -> Option<Ask> {
            match event {
                Event::Ready { .. } => {}
                Event::Sound { rms, voiced } => {
                    self.heard.level = (rms * 5.).clamp(0., 1.);
                    if self.waiting.is_none() && self.end.hear(now, voiced.unwrap_or(false), &self.partial) {
                        return Some(self.flush());
                    }
                }
                Event::Partial(text) => {
                    self.partial = logic::tidy(&text);
                    self.show();
                }
                Event::Settled(text) => self.add(&text),
                Event::Flushed { id, text } => {
                    if self.waiting == Some(id) {
                        self.waiting = None;
                    }
                    let text = if logic::has_words(&text) { text } else { self.partial.clone() };
                    self.add(&text);
                    if self.last == Some(id) {
                        self.heard.listening = false;
                        self.heard.level = 0.;
                        return Some(Ask::Stop);
                    }
                }
                Event::Failed(why) => {
                    self.heard.listening = false;
                    self.heard.level = 0.;
                    self.heard.error = Some(why);
                    return Some(Ask::Stop);
                }
            }
            None
        }

        fn flush(&mut self) -> Ask {
            self.flushes += 1;
            self.waiting = Some(self.flushes);
            Ask::Flush(self.flushes)
        }

        fn add(&mut self, text: &str) {
            let text = logic::tidy(text);
            self.partial.clear();
            if !text.is_empty() {
                self.heard.done = logic::join(&self.heard.done, &text);
                self.heard.last_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
            }
            self.show();
        }

        fn show(&mut self) {
            self.heard.text = logic::join(&self.heard.done, &self.partial);
        }
    }

    /// The person is done. The last words still come.
    pub fn finish() {
        let ask = {
            let mut n = lock();
            if !n.heard.listening {
                return;
            }
            let ask = n.flush();
            n.last = n.waiting;
            ask
        };
        if let Ask::Flush(f) = ask {
            #[cfg(windows)]
            super::super::windows_speech::finish(f);
            flush(f);
        }
    }

    pub fn stop() {
        let mut n = lock();
        n.id += 1;
        n.heard.listening = false;
        n.heard.level = 0.;
        drop(n);
        super::stop();
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn dictation_grows_and_ends_with_the_last_words() {
            let mut n = Now::default();
            n.heard.listening = true;
            n.hear(0, Event::Partial("Hello".into()));
            assert_eq!((n.heard.text.as_str(), n.heard.done.as_str()), ("Hello", ""));
            assert_eq!(n.flush(), Ask::Flush(1));
            n.hear(10, Event::Flushed { id: 1, text: "Hello there.".into() });
            n.hear(20, Event::Partial("And".into()));
            assert_eq!(n.heard.text, "Hello there. And");
            n.flush();
            n.last = n.waiting;
            assert_eq!(n.hear(30, Event::Flushed { id: 2, text: String::new() }), Some(Ask::Stop));
            assert_eq!(n.heard.done, "Hello there. And");
            assert!(!n.heard.listening);
        }
    }
}
