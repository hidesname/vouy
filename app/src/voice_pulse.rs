//! The microphone and the loudspeaker on Linux, through PulseAudio's client
//! library. PipeWire answers it as well, so it works on nearly every desktop.
//! While Vouy listens, the sound server's own echo canceller is switched on.

use super::sherpa::Library;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

type Ptr = *mut c_void;

#[repr(C)]
struct Spec {
    format: c_int,
    rate: u32,
    channels: u8,
}

#[repr(C)]
struct Buffering {
    maxlength: u32,
    tlength: u32,
    prebuf: u32,
    minreq: u32,
    fragsize: u32,
}

const FLOAT_LE: c_int = 5;
const PLAYBACK: c_int = 1;
const RECORD: c_int = 2;
const UNSET: u32 = u32::MAX;

type Loaded = unsafe extern "C" fn(Ptr, u32, Ptr);
type Finished = unsafe extern "C" fn(Ptr, c_int, Ptr);

struct Simple {
    new: unsafe extern "C" fn(*const c_char, *const c_char, c_int, *const c_char, *const c_char, *const Spec, *const c_void, *const Buffering, *mut c_int) -> Ptr,
    free: unsafe extern "C" fn(Ptr),
    read: unsafe extern "C" fn(Ptr, Ptr, usize, *mut c_int) -> c_int,
    write: unsafe extern "C" fn(Ptr, *const c_void, usize, *mut c_int) -> c_int,
    flush: unsafe extern "C" fn(Ptr, *mut c_int) -> c_int,
    drain: unsafe extern "C" fn(Ptr, *mut c_int) -> c_int,
    loop_new: unsafe extern "C" fn() -> Ptr,
    loop_free: unsafe extern "C" fn(Ptr),
    loop_api: unsafe extern "C" fn(Ptr) -> Ptr,
    loop_step: unsafe extern "C" fn(Ptr, c_int, *mut c_int) -> c_int,
    context_new: unsafe extern "C" fn(Ptr, *const c_char) -> Ptr,
    context_connect: unsafe extern "C" fn(Ptr, *const c_char, c_int, *const c_void) -> c_int,
    context_state: unsafe extern "C" fn(Ptr) -> c_int,
    context_disconnect: unsafe extern "C" fn(Ptr),
    context_unref: unsafe extern "C" fn(Ptr),
    load: unsafe extern "C" fn(Ptr, *const c_char, *const c_char, Option<Loaded>, Ptr) -> Ptr,
    unload: unsafe extern "C" fn(Ptr, u32, Option<Finished>, Ptr) -> Ptr,
    operation_unref: unsafe extern "C" fn(Ptr),
}

fn pulse() -> Result<&'static Simple, String> {
    static LIB: OnceLock<Option<Simple>> = OnceLock::new();
    LIB.get_or_init(|| {
        let core = Library::open(Path::new("libpulse.so.0"))?;
        let simple = Library::open(Path::new("libpulse-simple.so.0"))?;
        unsafe {
            Some(Simple {
                new: simple.get(c"pa_simple_new")?,
                free: simple.get(c"pa_simple_free")?,
                read: simple.get(c"pa_simple_read")?,
                write: simple.get(c"pa_simple_write")?,
                flush: simple.get(c"pa_simple_flush")?,
                drain: simple.get(c"pa_simple_drain")?,
                loop_new: core.get(c"pa_mainloop_new")?,
                loop_free: core.get(c"pa_mainloop_free")?,
                loop_api: core.get(c"pa_mainloop_get_api")?,
                loop_step: core.get(c"pa_mainloop_iterate")?,
                context_new: core.get(c"pa_context_new")?,
                context_connect: core.get(c"pa_context_connect")?,
                context_state: core.get(c"pa_context_get_state")?,
                context_disconnect: core.get(c"pa_context_disconnect")?,
                context_unref: core.get(c"pa_context_unref")?,
                load: core.get(c"pa_context_load_module")?,
                unload: core.get(c"pa_context_unload_module")?,
                operation_unref: core.get(c"pa_operation_unref")?,
            })
        }
    })
    .as_ref()
    .ok_or_else(|| "Voice needs PipeWire or PulseAudio, and its library libpulse.".into())
}

fn open(direction: c_int, device: Option<&CStr>, rate: u32) -> Result<Ptr, String> {
    let p = pulse()?;
    let spec = Spec { format: FLOAT_LE, rate, channels: 1 };
    let ms = |n: u32| rate * 4 * n / 1000;
    let buffering = Buffering { maxlength: UNSET, tlength: ms(80), prebuf: ms(20), minreq: ms(20), fragsize: ms(20) };
    let mut error = 0;
    let s = unsafe { (p.new)(null(), c"Vouy".as_ptr(), direction, device.map_or(null(), CStr::as_ptr), c"Voice".as_ptr(), &spec, null(), &buffering, &mut error) };
    if s.is_null() {
        return Err(if direction == RECORD { "No microphone connected." } else { "No loudspeaker connected." }.into());
    }
    Ok(s)
}

const ECHO_MIC: &CStr = c"vouy_voice_in";
const ECHO_OUT: &CStr = c"vouy_voice_out";

/// The echo canceller of the sound server, while it is loaded.
static ECHO: Mutex<Option<u32>> = Mutex::new(None);

/// Runs one request against the sound server.
fn ask(request: impl FnOnce(&Simple, Ptr, *mut Option<u32>) -> Ptr) -> Option<u32> {
    const READY: c_int = 4;
    const FAILED: c_int = 5;
    let p = pulse().ok()?;
    let until = Instant::now() + Duration::from_millis(1500);
    let mut answer: Option<u32> = None;
    unsafe {
        let run = (p.loop_new)();
        if run.is_null() {
            return None;
        }
        let context = (p.context_new)((p.loop_api)(run), c"Vouy".as_ptr());
        if !context.is_null() {
            // 1: do not start a sound server that is not running.
            let mut good = (p.context_connect)(context, null(), 1, null()) >= 0;
            let step = |done: &dyn Fn() -> bool| {
                while !done() {
                    if Instant::now() > until || (p.context_state)(context) >= FAILED || (p.loop_step)(run, 0, null_mut()) < 0 {
                        return false;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                true
            };
            good = good && step(&|| (p.context_state)(context) == READY);
            if good {
                let slot = &raw mut answer;
                let operation = request(p, context, slot);
                if !operation.is_null() {
                    step(&|| (*slot).is_some());
                    (p.operation_unref)(operation);
                }
            }
            (p.context_disconnect)(context);
            (p.context_unref)(context);
        }
        (p.loop_free)(run);
    }
    answer
}

fn echo_on() {
    unsafe extern "C" fn loaded(_: Ptr, index: u32, slot: Ptr) {
        unsafe { *(slot as *mut Option<u32>) = Some(index) };
    }
    let mut echo = ECHO.lock().unwrap();
    if echo.is_some() {
        return;
    }
    let args = CString::new(format!(
        "aec_method=webrtc source_name={} sink_name={} source_properties=device.description=Vouy sink_properties=device.description=Vouy",
        ECHO_MIC.to_string_lossy(),
        ECHO_OUT.to_string_lossy()
    ))
    .unwrap_or_default();
    *echo = ask(|p, context, slot| unsafe { (p.load)(context, c"module-echo-cancel".as_ptr(), args.as_ptr(), Some(loaded), slot.cast()) }).filter(|&i| i != UNSET);
}

/// Takes the echo canceller out again, so the sound settings are as before.
pub fn echo_off() {
    unsafe extern "C" fn finished(_: Ptr, _: c_int, slot: Ptr) {
        unsafe { *(slot as *mut Option<u32>) = Some(0) };
    }
    if let Some(index) = ECHO.lock().unwrap().take() {
        ask(|p, context, slot| unsafe { (p.unload)(context, index, Some(finished), slot.cast()) });
    }
}

pub struct Mic(Ptr);
unsafe impl Send for Mic {}

impl Mic {
    /// The microphone, and whether it no longer hears what Vouy says.
    pub fn open(echo: bool) -> Result<(Self, bool), String> {
        if echo {
            echo_on();
            // It is there as well when an earlier run left it behind.
            if let Ok(s) = open(RECORD, Some(ECHO_MIC), 16000) {
                return Ok((Self(s), true));
            }
        }
        open(RECORD, None, 16000).map(|s| (Self(s), false))
    }

    /// Waits for the next 16 kHz samples. False when the microphone is gone.
    pub fn read(&mut self, samples: &mut [f32]) -> bool {
        let Ok(p) = pulse() else { return false };
        unsafe { (p.read)(self.0, samples.as_mut_ptr().cast(), size_of_val(samples), null_mut()) >= 0 }
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        if let Ok(p) = pulse() {
            unsafe { (p.free)(self.0) }
        }
    }
}

pub struct Speaker {
    stream: Ptr,
    pub rate: u32,
}
unsafe impl Send for Speaker {}

impl Speaker {
    /// `echo`: through the canceller, so it knows what to take out.
    pub fn open(rate: u32, echo: bool) -> Result<Self, String> {
        let stream = match echo.then(|| open(PLAYBACK, Some(ECHO_OUT), rate)) {
            Some(Ok(s)) => s,
            _ => open(PLAYBACK, None, rate)?,
        };
        Ok(Self { stream, rate })
    }

    /// Waits until there is room for these samples.
    pub fn write(&mut self, samples: &[f32]) -> bool {
        let Ok(p) = pulse() else { return false };
        unsafe { (p.write)(self.stream, samples.as_ptr().cast(), size_of_val(samples), null_mut()) >= 0 }
    }

    /// Drops what was not heard yet.
    pub fn flush(&mut self) {
        if let Ok(p) = pulse() {
            unsafe { (p.flush)(self.stream, null_mut()) };
        }
    }

    pub fn drain(&mut self) {
        if let Ok(p) = pulse() {
            unsafe { (p.drain)(self.stream, null_mut()) };
        }
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        if let Ok(p) = pulse() {
            unsafe { (p.free)(self.stream) }
        }
    }
}
