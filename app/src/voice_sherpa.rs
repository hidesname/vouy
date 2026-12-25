//! The parts of sherpa-onnx's C library (v2.0.4, Apache-2.0) that the voice
//! needs, loaded at run time from the folder it was installed to.
//! The layouts follow `c-api.h` of exactly that version.

use std::ffi::{CStr, CString, c_char, c_float, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

type Str = *const c_char;

#[repr(C)]
struct Transducer {
    encoder: Str,
    decoder: Str,
    joiner: Str,
}

#[repr(C)]
struct OnlineModel {
    transducer: Transducer,
    paraformer: [Str; 2],
    zipformer2_ctc: Str,
    tokens: Str,
    num_threads: c_int,
    provider: Str,
    debug: c_int,
    model_type: Str,
    modeling_unit: Str,
    bpe_vocab: Str,
    tokens_buf: Str,
    tokens_buf_size: c_int,
    nemo_ctc: Str,
    t_one_ctc: Str,
    kaldi: Str,
}

#[repr(C)]
struct OnlineConfig {
    sample_rate: c_int,
    feature_dim: c_int,
    model: OnlineModel,
    decoding_method: Str,
    max_active_paths: c_int,
    enable_endpoint: c_int,
    rules: [c_float; 3],
    hotwords_file: Str,
    hotwords_score: c_float,
    fst_graph: Str,
    fst_max_active: c_int,
    rule_fsts: Str,
    rule_fars: Str,
    blank_penalty: c_float,
    hotwords_buf: Str,
    hotwords_buf_size: c_int,
    homophones: [Str; 3],
}

#[repr(C)]
struct OnlineResult {
    text: Str,
    tokens: Str,
    tokens_arr: *const Str,
    timestamps: *mut c_float,
    count: c_int,
    json: Str,
}

#[repr(C)]
struct VadModel {
    model: Str,
    threshold: c_float,
    min_silence: c_float,
    min_speech: c_float,
    window: c_int,
    max_speech: c_float,
}

#[repr(C)]
struct VadConfig {
    silero: VadModel,
    sample_rate: c_int,
    num_threads: c_int,
    provider: Str,
    debug: c_int,
    ten: VadModel,
}

#[repr(C)]
struct Vits {
    paths: [Str; 4],
    scales: [c_float; 3],
    dict_dir: Str,
}

#[repr(C)]
struct Matcha {
    paths: [Str; 5],
    scales: [c_float; 2],
    dict_dir: Str,
}

#[repr(C)]
struct Kokoro {
    paths: [Str; 4],
    length_scale: c_float,
    more: [Str; 3],
}

#[repr(C)]
struct Kitten {
    paths: [Str; 4],
    length_scale: c_float,
    lexicon: Str,
}

#[repr(C)]
struct Zipvoice {
    paths: [Str; 6],
    scales: [c_float; 4],
}

#[repr(C)]
struct Pocket {
    paths: [Str; 7],
    cache: c_int,
}

#[repr(C)]
struct Supertonic {
    duration_predictor: Str,
    text_encoder: Str,
    vector_estimator: Str,
    vocoder: Str,
    tts_json: Str,
    unicode_indexer: Str,
    voice_style: Str,
}

#[repr(C)]
struct TtsConfig {
    vits: Vits,
    num_threads: c_int,
    debug: c_int,
    provider: Str,
    matcha: Matcha,
    kokoro: Kokoro,
    kitten: Kitten,
    zipvoice: Zipvoice,
    pocket: Pocket,
    supertonic: Supertonic,
    rule_fsts: Str,
    max_num_sentences: c_int,
    rule_fars: Str,
    silence_scale: c_float,
}

#[repr(C)]
struct Generation {
    silence_scale: c_float,
    speed: c_float,
    sid: c_int,
    reference_audio: *const c_float,
    reference_audio_len: c_int,
    reference_sample_rate: c_int,
    reference_text: Str,
    num_steps: c_int,
    extra: Str,
    codepoints: *const c_int,
    codepoints_lens: *const c_int,
    codepoints_num: c_int,
    tokens: *const Str,
    tokens_lens: *const c_int,
    tokens_num: c_int,
}

#[repr(C)]
struct Audio {
    samples: *const c_float,
    n: c_int,
    sample_rate: c_int,
}

type Handle = *const c_void;
type Progress = unsafe extern "C" fn(*const c_float, c_int, c_float, *mut c_void) -> c_int;

/// A library that stays loaded until the app quits.
pub struct Library(*mut c_void);
unsafe impl Send for Library {}
unsafe impl Sync for Library {}

#[cfg(unix)]
mod loader {
    use super::*;
    unsafe extern "C" {
        fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    const NOW: c_int = 2;
    const GLOBAL: c_int = if cfg!(target_os = "macos") { 8 } else { 0x100 };
    pub fn open(path: &Path) -> *mut c_void {
        use std::os::unix::ffi::OsStrExt;
        let Ok(path) = CString::new(path.as_os_str().as_bytes()) else { return std::ptr::null_mut() };
        // Global, so one library finds the other without a search path.
        unsafe { dlopen(path.as_ptr(), NOW | GLOBAL) }
    }
    pub fn symbol(lib: *mut c_void, name: &CStr) -> *mut c_void {
        unsafe { dlsym(lib, name.as_ptr()) }
    }
}

#[cfg(windows)]
mod loader {
    use super::*;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(lib: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    pub fn open(path: &Path) -> *mut c_void {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // Its own folder and the system's, never the current folder or PATH.
        // Windows itself carries an older onnxruntime.dll.
        unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), 0x100 | 0x800) }
    }
    pub fn symbol(lib: *mut c_void, name: &CStr) -> *mut c_void {
        unsafe { GetProcAddress(lib, name.as_ptr()) }
    }
}

impl Library {
    pub fn open(path: &Path) -> Option<Self> {
        let lib = loader::open(path);
        (!lib.is_null()).then_some(Self(lib))
    }

    /// # Safety
    /// `F` must be the function pointer type of `name`.
    pub unsafe fn get<F: Copy>(&self, name: &CStr) -> Option<F> {
        const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
        let p = loader::symbol(self.0, name);
        (!p.is_null()).then(|| unsafe { std::mem::transmute_copy(&p) })
    }
}

macro_rules! library {
    ($name:ident { $($field:ident = $symbol:literal: fn($($arg:ty),*) $(-> $ret:ty)?;)* }) => {
        pub struct $name { $($field: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* _lib: Library }
        impl $name {
            fn load(lib: Library) -> Option<Self> {
                Some(Self { $($field: unsafe { lib.get($symbol) }?,)* _lib: lib })
            }
        }
    };
}

library!(Sherpa {
    ear_new = c"SherpaOnnxCreateOnlineRecognizer": fn(*const OnlineConfig) -> Handle;
    ear_free = c"SherpaOnnxDestroyOnlineRecognizer": fn(Handle);
    take_new = c"SherpaOnnxCreateOnlineStream": fn(Handle) -> Handle;
    take_free = c"SherpaOnnxDestroyOnlineStream": fn(Handle);
    take_option = c"SherpaOnnxOnlineStreamSetOption": fn(Handle, Str, Str);
    take_feed = c"SherpaOnnxOnlineStreamAcceptWaveform": fn(Handle, c_int, *const c_float, c_int);
    take_ready = c"SherpaOnnxIsOnlineStreamReady": fn(Handle, Handle) -> c_int;
    take_decode = c"SherpaOnnxDecodeOnlineStream": fn(Handle, Handle);
    take_end = c"SherpaOnnxOnlineStreamInputFinished": fn(Handle);
    take_result = c"SherpaOnnxGetOnlineStreamResult": fn(Handle, Handle) -> *const OnlineResult;
    result_free = c"SherpaOnnxDestroyOnlineRecognizerResult": fn(*const OnlineResult);
    vad_new = c"SherpaOnnxCreateVoiceActivityDetector": fn(*const VadConfig, c_float) -> Handle;
    vad_free = c"SherpaOnnxDestroyVoiceActivityDetector": fn(Handle);
    vad_feed = c"SherpaOnnxVoiceActivityDetectorAcceptWaveform": fn(Handle, *const c_float, c_int);
    vad_on = c"SherpaOnnxVoiceActivityDetectorDetected": fn(Handle) -> c_int;
    vad_clear = c"SherpaOnnxVoiceActivityDetectorClear": fn(Handle);
    tts_new = c"SherpaOnnxCreateOfflineTts": fn(*const TtsConfig) -> Handle;
    tts_free = c"SherpaOnnxDestroyOfflineTts": fn(Handle);
    tts_make = c"SherpaOnnxOfflineTtsGenerateWithConfig": fn(Handle, Str, *const Generation, Option<Progress>, *mut c_void) -> *const Audio;
    audio_free = c"SherpaOnnxDestroyOfflineTtsGeneratedAudio": fn(*const Audio);
});

/// Where the installed files are.
#[derive(Clone, Debug, PartialEq)]
pub struct Files {
    pub library: PathBuf,
    pub runtime: PathBuf,
    pub hearing: PathBuf,
    pub voice: PathBuf,
    pub vad: PathBuf,
}

fn sherpa(files: &Files) -> Result<&'static Arc<Sherpa>, String> {
    static LIB: OnceLock<Option<Arc<Sherpa>>> = OnceLock::new();
    LIB.get_or_init(|| {
        // The larger one first. sherpa-onnx needs it.
        std::mem::forget(Library::open(&files.runtime)?);
        Library::open(&files.library).and_then(Sherpa::load).map(Arc::new)
    })
    .as_ref()
    .ok_or_else(|| "The voice models could not be loaded. Install them again.".into())
}

fn path(dir: &Path, name: &str) -> CString {
    CString::new(dir.join(name).to_string_lossy().as_bytes()).unwrap_or_default()
}

/// The library ends the whole app when a model file is missing.
fn all_there(paths: &[&CString]) -> Result<(), String> {
    let ok = paths.iter().all(|p| p.to_str().is_ok_and(|p| Path::new(p).is_file()));
    ok.then_some(()).ok_or_else(|| "The voice models could not be loaded. Install them again.".into())
}

fn threads(most: usize) -> c_int {
    let cores = std::thread::available_parallelism().map_or(2, usize::from);
    (cores / 2).clamp(1, most) as c_int
}

/// Streaming speech recognition.
pub struct Ear {
    lib: Arc<Sherpa>,
    ear: Handle,
}
unsafe impl Send for Ear {}
unsafe impl Sync for Ear {}

impl Ear {
    pub fn new(files: &Files) -> Result<Self, String> {
        let lib = sherpa(files)?.clone();
        let d = &files.hearing;
        let [encoder, decoder, joiner, tokens] = ["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt"].map(|n| path(d, n));
        all_there(&[&encoder, &decoder, &joiner, &tokens])?;
        let mut c: OnlineConfig = unsafe { std::mem::zeroed() };
        c.model.transducer = Transducer { encoder: encoder.as_ptr(), decoder: decoder.as_ptr(), joiner: joiner.as_ptr() };
        c.model.tokens = tokens.as_ptr();
        c.model.num_threads = threads(4);
        c.model.provider = c"cpu".as_ptr();
        c.decoding_method = c"greedy_search".as_ptr();
        let ear = unsafe { (lib.ear_new)(&c) };
        if ear.is_null() {
            return Err("The voice models could not be loaded. Install them again.".into());
        }
        Ok(Self { lib, ear })
    }

    pub fn take(self: &Arc<Self>, language: &str) -> Take {
        let take = unsafe { (self.lib.take_new)(self.ear) };
        let language = CString::new(language).unwrap_or_default();
        unsafe { (self.lib.take_option)(take, c"language".as_ptr(), language.as_ptr()) };
        Take { ear: self.clone(), take, last: String::new() }
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        unsafe { (self.lib.ear_free)(self.ear) }
    }
}

/// One utterance.
pub struct Take {
    ear: Arc<Ear>,
    take: Handle,
    last: String,
}
unsafe impl Send for Take {}

impl Take {
    /// 16 kHz samples. Gives the words so far when they changed.
    pub fn feed(&mut self, samples: &[f32]) -> Option<&str> {
        let l = &self.ear.lib;
        unsafe { (l.take_feed)(self.take, 16000, samples.as_ptr(), samples.len() as c_int) };
        self.read().then_some(self.last.as_str())
    }

    /// Reads what is still in the model and gives the whole text.
    pub fn end(mut self) -> String {
        // The model looks a little ahead, so the last word needs silence.
        self.feed(&[0.; 8000]);
        unsafe { (self.ear.lib.take_end)(self.take) };
        self.read();
        std::mem::take(&mut self.last)
    }

    fn read(&mut self) -> bool {
        let l = &self.ear.lib;
        let ear = self.ear.ear;
        let mut decoded = false;
        unsafe {
            while (l.take_ready)(ear, self.take) != 0 {
                (l.take_decode)(ear, self.take);
                decoded = true;
            }
            if !decoded {
                return false;
            }
            let r = (l.take_result)(ear, self.take);
            if r.is_null() {
                return false;
            }
            let text = if (*r).text.is_null() { String::new() } else { CStr::from_ptr((*r).text).to_string_lossy().trim().to_string() };
            (l.result_free)(r);
            let new = text != self.last;
            self.last = text;
            new
        }
    }
}

impl Drop for Take {
    fn drop(&mut self) {
        unsafe { (self.ear.lib.take_free)(self.take) }
    }
}

/// Tells speech from any other sound.
pub struct Vad {
    lib: Arc<Sherpa>,
    vad: Handle,
}
unsafe impl Send for Vad {}

impl Vad {
    pub fn new(files: &Files) -> Result<Self, String> {
        let lib = sherpa(files)?.clone();
        let model = CString::new(files.vad.to_string_lossy().as_bytes()).unwrap_or_default();
        all_there(&[&model])?;
        let mut c: VadConfig = unsafe { std::mem::zeroed() };
        // The end of speech is decided in voice_logic.rs, so this is short.
        c.silero = VadModel { model: model.as_ptr(), threshold: 0.5, min_silence: 0.06, min_speech: 0.06, window: 512, max_speech: 30. };
        c.sample_rate = 16000;
        c.num_threads = 1;
        c.provider = c"cpu".as_ptr();
        let vad = unsafe { (lib.vad_new)(&c, 35.) };
        if vad.is_null() {
            return Err("The voice models could not be loaded. Install them again.".into());
        }
        Ok(Self { lib, vad })
    }

    pub fn hear(&mut self, samples: &[f32]) -> bool {
        unsafe {
            (self.lib.vad_feed)(self.vad, samples.as_ptr(), samples.len() as c_int);
            (self.lib.vad_clear)(self.vad);
            (self.lib.vad_on)(self.vad) != 0
        }
    }
}

impl Drop for Vad {
    fn drop(&mut self) {
        unsafe { (self.lib.vad_free)(self.vad) }
    }
}

/// Text to speech.
pub struct Mouth {
    lib: Arc<Sherpa>,
    tts: Handle,
}
unsafe impl Send for Mouth {}

impl Mouth {
    pub fn new(files: &Files) -> Result<Self, String> {
        let lib = sherpa(files)?.clone();
        let names = [
            "duration_predictor.int8.onnx",
            "text_encoder.int8.onnx",
            "vector_estimator.int8.onnx",
            "vocoder.int8.onnx",
            "tts.json",
            "unicode_indexer.bin",
            "voice.bin",
        ];
        let p = names.map(|n| path(&files.voice, n));
        all_there(&p.iter().collect::<Vec<_>>())?;
        let mut c: TtsConfig = unsafe { std::mem::zeroed() };
        c.supertonic = Supertonic {
            duration_predictor: p[0].as_ptr(),
            text_encoder: p[1].as_ptr(),
            vector_estimator: p[2].as_ptr(),
            vocoder: p[3].as_ptr(),
            tts_json: p[4].as_ptr(),
            unicode_indexer: p[5].as_ptr(),
            voice_style: p[6].as_ptr(),
        };
        c.num_threads = threads(4);
        c.provider = c"cpu".as_ptr();
        c.max_num_sentences = 1;
        let tts = unsafe { (lib.tts_new)(&c) };
        if tts.is_null() {
            return Err("The voice models could not be loaded. Install them again.".into());
        }
        Ok(Self { lib, tts })
    }

    /// The sound of a sentence and its sample rate. `go` false ends it early.
    pub fn speak(&self, text: &str, language: &str, go: &dyn Fn() -> bool) -> Option<(Vec<f32>, u32)> {
        unsafe extern "C" fn progress(_: *const c_float, _: c_int, _: c_float, go: *mut c_void) -> c_int {
            let go = unsafe { &*(go as *const &dyn Fn() -> bool) };
            go() as c_int
        }
        let text = CString::new(text.replace('\0', " ")).ok()?;
        let extra = CString::new(format!("{{\"lang\": \"{language}\"}}")).ok()?;
        let mut g: Generation = unsafe { std::mem::zeroed() };
        g.speed = 1.1;
        g.num_steps = 6;
        g.silence_scale = 0.2;
        g.extra = extra.as_ptr();
        let arg = &go as *const &dyn Fn() -> bool as *mut c_void;
        unsafe {
            let a = (self.lib.tts_make)(self.tts, text.as_ptr(), &g, Some(progress), arg);
            if a.is_null() {
                return None;
            }
            let (n, rate) = ((*a).n.max(0) as usize, (*a).sample_rate.max(0) as u32);
            let samples = if n == 0 || (*a).samples.is_null() { Vec::new() } else { std::slice::from_raw_parts((*a).samples, n).to_vec() };
            (self.lib.audio_free)(a);
            (!samples.is_empty() && rate > 0).then_some((samples, rate))
        }
    }
}

impl Drop for Mouth {
    fn drop(&mut self) {
        unsafe { (self.lib.tts_free)(self.tts) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    /// Measured with clang on sherpa-onnx v2.0.4's c-api.h, 64 bit.
    #[test]
    fn layouts_match_the_header() {
        assert_eq!(
            [size_of::<OnlineConfig>(), offset_of!(OnlineConfig, model), offset_of!(OnlineConfig, decoding_method), offset_of!(OnlineConfig, homophones), size_of::<OnlineModel>(), offset_of!(OnlineModel, tokens), offset_of!(OnlineModel, provider), offset_of!(OnlineModel, kaldi)],
            LAYOUT_EAR
        );
        assert_eq!([size_of::<VadConfig>(), offset_of!(VadConfig, sample_rate), offset_of!(VadConfig, provider), offset_of!(VadConfig, ten)], LAYOUT_VAD);
        assert_eq!(
            [size_of::<TtsConfig>(), offset_of!(TtsConfig, num_threads), offset_of!(TtsConfig, provider), offset_of!(TtsConfig, matcha), offset_of!(TtsConfig, kokoro), offset_of!(TtsConfig, kitten), offset_of!(TtsConfig, zipvoice), offset_of!(TtsConfig, pocket), offset_of!(TtsConfig, supertonic), offset_of!(TtsConfig, max_num_sentences), offset_of!(TtsConfig, silence_scale)],
            LAYOUT_TTS
        );
        assert_eq!([size_of::<Generation>(), offset_of!(Generation, sid), offset_of!(Generation, num_steps), offset_of!(Generation, extra), offset_of!(Generation, tokens_num)], LAYOUT_GEN);
        assert_eq!([size_of::<OnlineResult>(), size_of::<Audio>(), offset_of!(Audio, sample_rate)], LAYOUT_OUT);
    }

    const LAYOUT_EAR: [usize; 8] = [280, 8, 152, 256, 144, 48, 64, 136];
    const LAYOUT_VAD: [usize; 4] = [88, 32, 40, 56];
    const LAYOUT_TTS: [usize; 11] = [456, 56, 64, 72, 128, 192, 240, 304, 368, 432, 448];
    const LAYOUT_GEN: [usize; 5] = [104, 8, 40, 48, 96];
    const LAYOUT_OUT: [usize; 3] = [48, 16, 12];
}
