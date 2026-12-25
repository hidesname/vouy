//! The microphone and the loudspeaker on Windows, through WASAPI. The
//! microphone is opened as a call, so Windows uses its own echo canceller.

use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::AUDIO_EFFECT_TYPE_ACOUSTIC_ECHO_CANCELLATION;
use windows::Win32::System::Com::*;
use windows::core::Interface;

/// WAVE_FORMAT_IEEE_FLOAT
const FLOAT: u16 = 3;
/// 100 ns units.
const MS: i64 = 10_000;

fn com() {
    // Again on the same thread is harmless.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

fn mono(rate: u32) -> WAVEFORMATEX {
    WAVEFORMATEX { wFormatTag: FLOAT, nChannels: 1, nSamplesPerSec: rate, nAvgBytesPerSec: rate * 4, nBlockAlign: 4, wBitsPerSample: 32, cbSize: 0 }
}

fn open(flow: EDataFlow, role: ERole, rate: u32, length: i64, call: bool) -> windows::core::Result<IAudioClient> {
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let client: IAudioClient = all.GetDefaultAudioEndpoint(flow, role)?.Activate(CLSCTX_ALL, None)?;
        if call && let Ok(c) = client.cast::<IAudioClient2>() {
            let kind = AudioClientProperties {
                cbSize: size_of::<AudioClientProperties>() as u32,
                eCategory: AudioCategory_Communications,
                ..Default::default()
            };
            let _ = c.SetClientProperties(&kind);
        }
        let convert = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, convert, length, 0, &mono(rate), None)?;
        Ok(client)
    }
}

/// True when Windows says the echo canceller runs on this microphone.
fn cancels_echo(client: &IAudioClient) -> bool {
    unsafe {
        let Ok(effects) = client.GetService::<IAudioEffectsManager>() else { return false };
        let (mut list, mut count) = (std::ptr::null_mut(), 0);
        if effects.GetAudioEffects(&mut list, &mut count).is_err() || list.is_null() {
            return false;
        }
        let on = std::slice::from_raw_parts(list, count as usize)
            .iter()
            .any(|e| e.id == AUDIO_EFFECT_TYPE_ACOUSTIC_ECHO_CANCELLATION && e.state == AUDIO_EFFECT_STATE_ON);
        CoTaskMemFree(Some(list as *const _));
        on
    }
}

pub struct Mic {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    held: Vec<f32>,
}

impl Mic {
    /// The microphone, and whether it no longer hears what Vouy says.
    pub fn open(echo: bool) -> Result<(Self, bool), String> {
        com();
        let made = || -> windows::core::Result<(Self, bool)> {
            unsafe {
                let client = open(eCapture, eCommunications, 16000, 400 * MS, echo)?;
                let capture = client.GetService()?;
                client.Start()?;
                let cancelled = echo && cancels_echo(&client);
                Ok((Self { client, capture, held: Vec::new() }, cancelled))
            }
        };
        made().map_err(|e| {
            // Access denied: the microphone is off in the privacy settings.
            if e.code().0 as u32 == 0x8007_0005 { "Turn on microphone access for desktop apps in Windows Settings." } else { "No microphone connected." }.into()
        })
    }

    /// Waits for the next 16 kHz samples. False when the microphone is gone.
    pub fn read(&mut self, samples: &mut [f32]) -> bool {
        let mut waited = 0;
        while self.held.len() < samples.len() {
            unsafe {
                match self.capture.GetNextPacketSize() {
                    Ok(0) => {
                        // Ten seconds without any sound data: it is dead.
                        waited += 1;
                        if waited > 2000 {
                            return false;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(5));
                        continue;
                    }
                    Ok(_) => waited = 0,
                    Err(_) => return false,
                }
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                if self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None).is_err() {
                    return false;
                }
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    self.held.resize(self.held.len() + frames as usize, 0.);
                } else {
                    self.held.extend_from_slice(std::slice::from_raw_parts(data as *const f32, frames as usize));
                }
                if self.capture.ReleaseBuffer(frames).is_err() {
                    return false;
                }
            }
        }
        samples.copy_from_slice(&self.held[..samples.len()]);
        self.held.drain(..samples.len());
        true
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

/// Nothing to undo. The canceller ends with the microphone.
pub fn echo_off() {}

pub struct Speaker {
    client: IAudioClient,
    render: IAudioRenderClient,
    room: u32,
    going: bool,
    pub rate: u32,
}

impl Speaker {
    pub fn open(rate: u32, _echo: bool) -> Result<Self, String> {
        com();
        let made = || -> windows::core::Result<Self> {
            unsafe {
                // The canceller listens to the normal output, so play there.
                let client = open(eRender, eConsole, rate, 100 * MS, false)?;
                let render = client.GetService()?;
                let room = client.GetBufferSize()?;
                Ok(Self { client, render, room, going: false, rate })
            }
        };
        made().map_err(|_| "No loudspeaker connected.".into())
    }

    /// Waits until there is room for these samples.
    pub fn write(&mut self, samples: &[f32]) -> bool {
        let mut left = samples;
        let mut waited = 0;
        while !left.is_empty() {
            unsafe {
                let Ok(full) = self.client.GetCurrentPadding() else { return false };
                let n = (self.room.saturating_sub(full) as usize).min(left.len());
                if n == 0 {
                    waited += 1;
                    if waited > 400 || !self.play() {
                        return false;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                }
                waited = 0;
                let Ok(to) = self.render.GetBuffer(n as u32) else { return false };
                std::ptr::copy_nonoverlapping(left.as_ptr(), to as *mut f32, n);
                if self.render.ReleaseBuffer(n as u32, 0).is_err() {
                    return false;
                }
                left = &left[n..];
            }
        }
        self.play()
    }

    fn play(&mut self) -> bool {
        if !self.going {
            self.going = unsafe { self.client.Start() }.is_ok();
        }
        self.going
    }

    /// Drops what was not heard yet.
    pub fn flush(&mut self) {
        unsafe {
            let _ = self.client.Stop();
            let _ = self.client.Reset();
        }
        self.going = false;
    }

    pub fn drain(&mut self) {
        for _ in 0..60 {
            match unsafe { self.client.GetCurrentPadding() } {
                Ok(n) if n > 0 => std::thread::sleep(std::time::Duration::from_millis(5)),
                _ => break,
            }
        }
        self.flush();
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}
