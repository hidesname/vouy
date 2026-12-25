//! What Windows brings itself, for when the open models are not installed:
//! its voices through WinRT, and the recogniser of System.Speech.
//!
//! Windows.Media.SpeechRecognition is not used. Microsoft documents that its
//! free dictation sends the sound to a web service, and Glide's speech must
//! stay on this computer. System.Speech works offline.

use super::engine::Sink;
use super::{Event, logic};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use windows::Media::SpeechSynthesis::SpeechSynthesizer;
use windows::Storage::Streams::DataReader;
use windows::core::HSTRING;

/// The sound of a sentence in the best local voice of the language.
pub fn speak(text: &str, language: &str) -> Option<(Vec<f32>, u32)> {
    let make = || -> windows::core::Result<Vec<u8>> {
        let synth = SpeechSynthesizer::new()?;
        let all: Vec<_> = SpeechSynthesizer::AllVoices()?.into_iter().collect();
        let known: Vec<_> = all
            .iter()
            .map(|v| logic::Voice {
                id: v.Id().unwrap_or_default().to_string(),
                name: v.DisplayName().unwrap_or_default().to_string(),
                language: v.Language().unwrap_or_default().to_string(),
            })
            .collect();
        // No voice of the language: silence is better than a wrong accent.
        let Some(best) = logic::best_voice(&known, language) else { return Ok(Vec::new()) };
        synth.SetVoice(&all[best])?;
        if let Ok(o) = synth.Options() {
            let _ = o.SetSpeakingRate(1.08);
        }
        let stream = synth.SynthesizeTextToStreamAsync(&HSTRING::from(text))?.join()?;
        let size = stream.Size()? as u32;
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
        reader.LoadAsync(size)?.join()?;
        let mut bytes = vec![0; size as usize];
        reader.ReadBytes(&mut bytes)?;
        Ok(bytes)
    };
    logic::wav(&make().ok()?)
}

const SCRIPT: &str = r#"
$ErrorActionPreference='Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName System.Speech
Add-Type -ReferencedAssemblies ([System.Speech.Recognition.SpeechRecognitionEngine].Assembly.Location) -TypeDefinition @'
using System;
using System.Speech.Recognition;
using System.Threading;
public static class VouySpeech {
 public static void Listen(string code) {
    RecognizerInfo match=null;
    foreach(var r in SpeechRecognitionEngine.InstalledRecognizers()){
      if (String.Equals(r.Culture.Name,code,StringComparison.OrdinalIgnoreCase)){match=r;break;}
      if(match==null && r.Culture.TwoLetterISOLanguageName==code.Split('-')[0])match=r;
    }
    if(match==null){ Console.WriteLine("missing");return; }
    using(var engine=new SpeechRecognitionEngine(match))
    using(var done=new ManualResetEvent(false)){
      engine.LoadGrammar(new DictationGrammar());
      engine.EndSilenceTimeout=TimeSpan.FromMilliseconds(300);
      engine.EndSilenceTimeoutAmbiguous=TimeSpan.FromMilliseconds(400);
      try { engine.SetInputToDefaultAudioDevice(); } catch { Console.WriteLine("nomic"); return; }
      engine.AudioLevelUpdated+=(s,e)=>Console.WriteLine("level "+e.AudioLevel);
      engine.SpeechHypothesized+=(s,e)=>Console.WriteLine("guess "+e.Result.Text);
      engine.SpeechRecognized+=(s,e)=>Console.WriteLine("text "+e.Result.Text);
      engine.RecognizeCompleted+=(s,e)=>{if(e.Error!=null)Console.WriteLine("error");done.Set();};
      engine.RecognizeAsync(RecognizeMode.Multiple);
      Console.WriteLine("ready");
      Console.ReadLine();
      engine.RecognizeAsyncStop();
      if(!done.WaitOne(3500))Console.WriteLine("error");
    }
 }
}
'@
[VouySpeech]::Listen($env:VOUY_LANGUAGE)
"#;

#[derive(Default)]
struct Running {
    child: Option<Child>,
    /// Goes up with every start and stop.
    number: u64,
    /// The flush to answer once the recogniser has ended.
    last: Option<u64>,
}
static RUNNING: Mutex<Running> = Mutex::new(Running { child: None, number: 0, last: None });

fn running() -> std::sync::MutexGuard<'static, Running> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn listen(language: &str, sink: Sink) {
    stop();
    let number = running().number;
    let language = language.to_string();
    std::thread::spawn(move || {
        let child = Command::new("powershell.exe")
            .creation_flags(0x0800_0000)
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", SCRIPT])
            .env("VOUY_LANGUAGE", &language)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else {
            return sink(Event::Failed("On-device speech recognition unavailable. Install a Windows speech language pack.".into()));
        };
        let Some(out) = child.stdout.take() else { return };
        {
            let mut r = running();
            if r.number != number {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            r.child = Some(child);
        }
        let mut error = None;
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if running().number != number {
                return;
            }
            let (kind, text) = line.split_once(' ').unwrap_or((&line, ""));
            match kind {
                // It hears the loudspeaker as well.
                "ready" => sink(Event::Ready { echo_free: false }),
                "level" => sink(Event::Sound { rms: text.parse::<f32>().unwrap_or(0.) / 500., voiced: Some(false) }),
                "guess" => sink(Event::Partial(text.into())),
                "text" => sink(Event::Settled(text.into())),
                "missing" => error = Some("On-device speech recognition unavailable. Install a Windows speech language pack."),
                "nomic" => error = Some("No microphone connected."),
                "error" => error = Some("Speech recognition stopped unexpectedly."),
                _ => {}
            }
        }
        let (child, last) = {
            let mut r = running();
            if r.number != number {
                return;
            }
            (r.child.take(), r.last.take())
        };
        let ok = child.is_some_and(|mut c| c.wait().is_ok_and(|s| s.success()));
        match last {
            _ if error.is_some() || !ok => {
                sink(Event::Failed(error.unwrap_or("Check Windows microphone permissions and speech language settings.").into()))
            }
            Some(id) => sink(Event::Flushed { id, text: String::new() }),
            None => sink(Event::Failed("Speech recognition stopped unexpectedly.".into())),
        }
    });
}

/// Lets it finish the last words. `id` is answered after them.
pub fn finish(id: u64) {
    let mut r = running();
    r.last = Some(id);
    if let Some(input) = r.child.as_mut().and_then(|c| c.stdin.as_mut()) {
        let _ = input.write_all(b"\n");
    }
}

pub fn stop() {
    let mut r = running();
    r.number += 1;
    r.last = None;
    if let Some(mut child) = r.child.take() {
        let _ = child.kill();
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}
