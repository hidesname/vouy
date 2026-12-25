//! The decisions behind Glide's voice, with no audio and no system calls, so
//! they can be tested: where a sentence ends, when a person is done talking,
//! when they talk over Vouy, and which voice sounds best.

/// Cuts streamed text into pieces that can be spoken while the rest arrives.
#[derive(Default)]
pub struct Splitter {
    held: String,
    began: bool,
}

/// Latin sentence marks need a space after them. These do not.
const WIDE_ENDS: &[char] = &['。', '！', '？', '…'];
const ENDS: &[char] = &['.', '!', '?', '؟', '।', '۔'];
const SHORT_FORMS: &[&str] = &[
    "mr", "mrs", "ms", "dr", "prof", "st", "vs", "etc", "e.g", "i.e", "no", "fig", "approx", "bzw", "z.b", "usw", "sr", "sra", "av", "ca",
];
/// Shorter pieces wait for the next sentence, so the voice does not stutter.
const LEAST: usize = 12;
/// A long sentence is cut at a comma, or at a space if there is none.
const MOST: usize = 220;
/// The very first piece may end at a comma, so the voice starts early.
const FIRST: usize = 48;

impl Splitter {
    pub fn push(&mut self, text: &str) -> Vec<String> {
        self.held.push_str(text);
        let mut out = Vec::new();
        while let Some(at) = self.cut() {
            let rest = self.held.split_off(at);
            let piece = plain(&std::mem::replace(&mut self.held, rest));
            if !piece.is_empty() {
                self.began = true;
                out.push(piece);
            }
        }
        out
    }

    /// What is left once no more text comes.
    pub fn finish(&mut self) -> Option<String> {
        self.began = false;
        let piece = plain(&std::mem::take(&mut self.held));
        (!piece.is_empty()).then_some(piece)
    }

    fn cut(&self) -> Option<usize> {
        let s = &self.held;
        let mut chars = 0;
        let mut comma = None;
        let mut space = None;
        let mut it = s.char_indices().peekable();
        while let Some((i, c)) = it.next() {
            chars += 1;
            let end = i + c.len_utf8();
            let next = it.peek().map(|&(_, n)| n);
            if c == '\n' && s[..i].trim().chars().count() > 0 {
                return Some(end);
            }
            if WIDE_ENDS.contains(&c) && !next.is_some_and(|n| WIDE_ENDS.contains(&n)) && chars >= 4 {
                return Some(end);
            }
            if ENDS.contains(&c) && next.is_some_and(char::is_whitespace) && chars >= LEAST && !short_form(&s[..i], c) {
                return Some(end);
            }
            if matches!(c, ',' | ';' | ':' | '،') && next.is_some_and(char::is_whitespace) || matches!(c, '，' | '、' | '；') {
                if !self.began && chars >= FIRST {
                    return Some(end);
                }
                comma = Some(end);
            }
            if c.is_whitespace() {
                space = Some(end);
            }
            if chars >= MOST {
                return comma.or(space).or(Some(end));
            }
        }
        None
    }
}

/// "Dr." and "3." do not end a sentence.
fn short_form(before: &str, mark: char) -> bool {
    if mark != '.' {
        return false;
    }
    let word = before.rsplit(|c: char| c.is_whitespace() || c == '(').next().unwrap_or("");
    let word = word.to_lowercase();
    SHORT_FORMS.contains(&word.as_str())
        || (word.chars().count() == 1 && word.chars().all(char::is_alphabetic))
        || (!word.is_empty() && word.len() <= 2 && word.chars().all(|c| c.is_ascii_digit()) && line_start(before, &word))
}

fn line_start(before: &str, word: &str) -> bool {
    before.rsplit('\n').next().unwrap_or("").trim() == word
}

/// Takes out the marks a voice would read aloud.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let text = text.trim().trim_start_matches(['#', '>', '-', '*', '•', ' ']);
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        // [words](address) is read as its words.
        if c == '['
            && let Some(mid) = rest.find("](")
            && let Some(end) = rest[mid..].find(')')
        {
            out.push_str(&rest[1..mid]);
            rest = &rest[mid + end + 1..];
            continue;
        }
        if !matches!(c, '*' | '`' | '#' | '|') {
            out.push(if c.is_whitespace() { ' ' } else { c });
        }
        rest = &rest[c.len_utf8()..];
    }
    let out = out.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    if out.chars().any(char::is_alphanumeric) { out } else { String::new() }
}

/// A recogniser can put stray dots before the words, or give only dots.
pub fn tidy(text: &str) -> String {
    let t = text.trim().trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '.' | ',' | '…' | '!' | '?' | '。' | '，' | '、' | ';' | ':'));
    if t.chars().any(char::is_alphanumeric) { t.to_string() } else { String::new() }
}

pub fn has_words(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

/// Joins two pieces of speech. Chinese and Japanese need no space.
pub fn join(a: &str, b: &str) -> String {
    let (a, b) = (a.trim(), b.trim());
    let wide = |c: char| matches!(c as u32, 0x2E80..=0xABFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF);
    if a.is_empty() || b.is_empty() || b.chars().next().is_some_and(wide) {
        format!("{a}{b}")
    } else {
        format!("{a} {b}")
    }
}

/// Tells speech from the noise of the room by its loudness. Used where the
/// system has already cleaned the sound.
pub struct Loudness {
    floor: f32,
    on: bool,
}

impl Default for Loudness {
    fn default() -> Self {
        Self { floor: 0.003, on: false }
    }
}

impl Loudness {
    pub fn hear(&mut self, rms: f32) -> bool {
        // Falls fast to a quieter room, and rises so slowly that a long
        // sentence does not count as noise.
        let pace = if rms < self.floor { 0.2 } else { 0.0015 };
        self.floor += (rms - self.floor) * pace;
        let gate = (self.floor * 3.).max(0.006);
        self.on = rms > if self.on { gate * 0.6 } else { gate };
        self.on
    }
}

/// Finds the end of what a person says: a short silence, shorter when the
/// words sound complete and longer when they clearly go on.
#[derive(Default)]
pub struct EndOfSpeech {
    voiced: u64,
    last_voice: Option<u64>,
    last_tick: Option<u64>,
}

pub const PAUSE: u64 = 300;

impl EndOfSpeech {
    /// `now` in milliseconds. True once, when the utterance is over.
    pub fn hear(&mut self, now: u64, voiced: bool, partial: &str) -> bool {
        let step = self.last_tick.map_or(20, |t| now.saturating_sub(t).min(60));
        self.last_tick = Some(now);
        if voiced {
            self.voiced += step;
            self.last_voice = Some(now);
            return false;
        }
        // A click or a cough is not speech, unless words came out of it.
        if self.voiced < 80 && !has_words(partial) {
            if self.last_voice.is_none_or(|t| now.saturating_sub(t) > 200) {
                self.voiced = 0;
            }
            return false;
        }
        let quiet = now.saturating_sub(*self.last_voice.get_or_insert(now));
        if quiet < patience(partial) {
            return false;
        }
        *self = Self { last_tick: self.last_tick, ..Self::default() };
        true
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

fn patience(partial: &str) -> u64 {
    const GO_ON: &[&str] = &["and", "or", "but", "the", "a", "an", "to", "of", "for", "with", "my", "your", "because", "if", "then", "um", "uh"];
    let t = partial.trim_end();
    if !has_words(t) {
        return 400;
    }
    let word = t.trim_end_matches(['.', '…']).rsplit(char::is_whitespace).next().unwrap_or("").to_lowercase();
    if t.ends_with([',', '，', '、', '،']) || GO_ON.contains(&word.as_str()) {
        return 700;
    }
    if t.ends_with(['?', '？', '؟', '!', '！', '。']) { PAUSE - 60 } else { PAUSE }
}

/// Notices a person who talks over Vouy.
#[derive(Default)]
pub struct TalkOver {
    held: u64,
    last: Option<u64>,
}

impl TalkOver {
    /// Steady voice for a fifth of a second. Short leaks of echo die out.
    pub fn hear(&mut self, now: u64, voiced: bool, rms: f32) -> bool {
        let step = self.last.map_or(20, |t| now.saturating_sub(t).min(60));
        self.last = Some(now);
        if voiced && rms > 0.012 {
            self.held += step;
        } else {
            self.held = self.held.saturating_sub(step * 2);
        }
        if self.held < 200 {
            return false;
        }
        self.held = 0;
        true
    }
}

/// True when what was heard is only Vouy's own words coming back.
pub fn is_echo(heard: &str, said: &str) -> bool {
    let words = |s: &str| {
        s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect::<Vec<_>>()
    };
    let (heard, said) = (words(heard), words(said));
    if heard.is_empty() || said.is_empty() {
        return false;
    }
    // In order, as an echo is. A new sentence with the same words is not one.
    let mut from = 0;
    let mut same = 0;
    for w in &heard {
        if let Some(i) = said[from..].iter().position(|s| s == w) {
            from += i + 1;
            same += 1;
        }
    }
    same * 5 >= heard.len() * 4
}

/// An installed voice, as Windows lists them.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
#[derive(Clone, Debug)]
pub struct Voice {
    pub id: String,
    pub name: String,
    pub language: String,
}

/// The index of the best voice for a language such as "en" or "pt-BR".
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn best_voice(voices: &[Voice], language: &str) -> Option<usize> {
    let want = language.to_lowercase();
    let base = want.split('-').next().unwrap_or("");
    // The plain code means the most common region.
    let usual = match want.as_str() {
        "en" => "en-us",
        "zh" => "zh-cn",
        "pt" => "pt-br",
        "ar" => "ar-sa",
        "es" => "es-es",
        "fr" => "fr-fr",
        "de" => "de-de",
        other => other,
    };
    voices
        .iter()
        .enumerate()
        .filter_map(|(i, v)| {
            let lang = v.language.to_lowercase();
            if lang.split('-').next() != Some(base) {
                return None;
            }
            let name = v.name.to_lowercase();
            let mut score = 0;
            if name.contains("natural") || name.contains("neural") {
                score += 100;
            }
            if name.contains("online") {
                return None;
            }
            if lang == usual {
                score += 50;
            }
            if v.id.to_lowercase().contains("onecore") {
                score += 10;
            }
            // The old desktop voices.
            if name.contains("desktop") {
                score -= 10;
            }
            Some((score, std::cmp::Reverse(i)))
        })
        .max()
        .map(|(_, std::cmp::Reverse(i))| i)
}

/// The samples of a WAV file with 16 bit mono or stereo sound.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn wav(bytes: &[u8]) -> Option<(Vec<f32>, u32)> {
    let word = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let half = |at: usize| bytes.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    if bytes.get(..4)? != b"RIFF" {
        return None;
    }
    let (mut at, mut rate, mut channels) = (12, 0, 1);
    loop {
        let (name, size) = (bytes.get(at..at + 4)?, word(at + 4)? as usize);
        at += 8;
        if name == b"fmt " {
            channels = half(at + 2)?.max(1) as usize;
            rate = word(at + 4)?;
            if half(at + 14)? != 16 {
                return None;
            }
        } else if name == b"data" {
            let data = &bytes[at..bytes.len().min(at.saturating_add(size))];
            let samples: Vec<f32> = data.chunks_exact(2 * channels).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.).collect();
            return (rate > 0 && !samples.is_empty()).then_some((samples, rate));
        }
        at = at.checked_add(size + (size & 1))?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_come_out_as_they_arrive() {
        let mut s = Splitter::default();
        assert!(s.push("I opened the set").is_empty());
        assert!(s.push("tings page.").is_empty(), "the next letter could be a digit");
        assert_eq!(s.push(" Dark mode is on."), ["I opened the settings page."]);
        assert_eq!(s.finish().as_deref(), Some("Dark mode is on."));
        assert_eq!(s.finish(), None);
    }

    #[test]
    fn numbers_and_short_forms_do_not_end_a_sentence() {
        let mut s = Splitter::default();
        assert_eq!(s.push("Version 3.5 by Dr. Lee is out now. Next"), ["Version 3.5 by Dr. Lee is out now."]);
        s.finish();
        assert_eq!(s.push("1. Open the app and wait.\n"), ["1. Open the app and wait."]);
    }

    #[test]
    fn chinese_needs_no_space_and_short_pieces_wait() {
        let mut s = Splitter::default();
        assert_eq!(s.push("我打开了设置。现在"), ["我打开了设置。"]);
        s.finish();
        assert!(s.push("Yes. I ").is_empty());
        assert_eq!(s.push("can do that. "), ["Yes. I can do that."]);
    }

    #[test]
    fn a_long_start_is_cut_at_a_comma_and_marks_are_dropped() {
        let mut s = Splitter::default();
        assert_eq!(s.push("I looked through every open window on the screen, and "), ["I looked through every open window on the screen,"]);
        assert_eq!(s.finish().as_deref(), Some("and"));
        assert_eq!(s.push("## **See** [the guide](https://a.b/c) in `main`\n"), ["See the guide in main"]);
        assert!(s.push("```\n").is_empty());
        s.finish();
        let long = "word ".repeat(100);
        assert!(s.push(&long).iter().all(|p| p.chars().count() <= MOST));
    }

    fn quiet_until_end(partial: &str) -> Option<u64> {
        let mut e = EndOfSpeech::default();
        for t in 0..50 {
            assert!(!e.hear(t * 20, true, partial));
        }
        (50..150).map(|t| t * 20).find(|&t| e.hear(t, false, partial)).map(|t| t - 980)
    }

    #[test]
    fn speech_ends_soon_after_the_last_word() {
        assert!(quiet_until_end("Open the settings.").is_some_and(|t| t <= 320));
        assert!(quiet_until_end("What is this?").is_some_and(|t| t <= 260));
        assert!(quiet_until_end("Open the").is_some_and(|t| t >= 700));
        assert!(quiet_until_end("").is_some_and(|t| t <= 420));
    }

    #[test]
    fn a_click_is_not_speech_but_a_late_word_is() {
        let mut e = EndOfSpeech::default();
        e.hear(0, true, "");
        assert!((1..100).all(|t| !e.hear(t * 20, false, "")));
        assert!((100..140).any(|t| e.hear(t * 20, false, "Yes.")));
    }

    #[test]
    fn a_pause_inside_a_sentence_does_not_end_it() {
        let mut e = EndOfSpeech::default();
        for t in 0..20 {
            e.hear(t * 20, true, "Open");
        }
        assert!((20..32).all(|t| !e.hear(t * 20, false, "Open")));
        assert!(!e.hear(640, true, "Open"));
        assert!((33..46).all(|t| !e.hear(t * 20, false, "Open Safari")));
    }

    #[test]
    fn talking_over_needs_a_steady_voice() {
        let mut o = TalkOver::default();
        assert!((0..40).all(|t| !o.hear(t * 20, t % 3 == 0, 0.05)));
        let mut o = TalkOver::default();
        assert_eq!((0..40).position(|t| o.hear(t * 20, true, 0.05)), Some(9));
        assert!((0..40).all(|t| !TalkOver::default().hear(t, true, 0.005)));
    }

    #[test]
    fn loudness_follows_the_room() {
        let mut l = Loudness::default();
        for _ in 0..200 {
            l.hear(0.004);
        }
        assert!(!l.hear(0.005));
        // Eight seconds of speech is still speech.
        assert!((0..400).all(|_| l.hear(0.08)));
        assert!(!l.hear(0.004));
    }

    #[test]
    fn echo_is_told_from_an_answer() {
        assert!(is_echo("the settings page", "I opened the settings page for you."));
        assert!(!is_echo("no close it again", "I opened the settings page for you."));
        assert!(!is_echo("page settings the opened", "I opened the settings page for you."));
        assert!(!is_echo("stop", ""));
    }

    #[test]
    fn stray_marks_are_dropped() {
        assert_eq!(tidy("... Open Safari."), "Open Safari.");
        assert_eq!(tidy(",..."), "");
        assert_eq!(join("Hello.", "World"), "Hello. World");
        assert_eq!(join("你好。", "世界"), "你好。世界");
    }

    #[test]
    fn wav_files_are_read() {
        let mut f = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
        f.extend(16000u32.to_le_bytes());
        f.extend(32000u32.to_le_bytes());
        f.extend([2, 0, 16, 0]);
        f.extend(b"LIST\x03\0\0\0abc\0data\x04\0\0\0\0\x40\0\xc0");
        assert_eq!(wav(&f), Some((vec![0.5, -0.5], 16000)));
        assert_eq!(wav(&f[..30]), None);
        assert_eq!(wav(b""), None);
    }

    #[test]
    fn the_best_voice_is_local_and_of_the_right_region() {
        let v = |id: &str, name: &str, language: &str| Voice { id: id.into(), name: name.into(), language: language.into() };
        let all = [
            v("Speech\\David", "Microsoft David Desktop", "en-US"),
            v("Speech_OneCore\\Hazel", "Microsoft Hazel", "en-GB"),
            v("Speech_OneCore\\Zira", "Microsoft Zira", "en-US"),
            v("x", "Microsoft Ava Online (Natural)", "en-US"),
            v("Speech_OneCore\\Hedda", "Microsoft Hedda", "de-DE"),
        ];
        assert_eq!(best_voice(&all, "en"), Some(2));
        assert_eq!(best_voice(&all, "en-GB"), Some(1));
        assert_eq!(best_voice(&all, "de"), Some(4));
        assert_eq!(best_voice(&all, "ja"), None);
        let natural = [all[2].clone(), v("n", "Microsoft Ava (Natural)", "en-US")];
        assert_eq!(best_voice(&natural, "en"), Some(1));
    }
}
