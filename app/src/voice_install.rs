//! Brings the voice models of Linux and Windows. Runs only after the person
//! pressed Install. Every file is pinned to one SHA-256, so a changed file on
//! the server is refused.

use super::Install;
use super::sherpa::Files;
use crate::i18n::tr;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

struct Pack {
    /// The folder it goes to. A new version gets a new name.
    folder: &'static str,
    url: &'static str,
    sha256: &'static str,
    size: u64,
    archive: bool,
}

const RELEASES: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/";

// Sizes and hashes are those GitHub publishes for each release file.
// sherpa-onnx, Apache-2.0.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const LIBRARY: Pack = Pack {
    folder: "sherpa-2.0.4",
    url: "v2.0.4/sherpa-onnx-v2.0.4-linux-x64-shared-lib.tar.bz2",
    sha256: "aa6c181dc00285bb56ad0c9d7dcce77e536d44e265f96cb87da29cc8761ab242",
    size: 10803890,
    archive: true,
};
#[cfg(all(target_os = "linux", not(target_arch = "x86_64")))]
const LIBRARY: Pack = Pack {
    folder: "sherpa-2.0.4",
    url: "v2.0.4/sherpa-onnx-v2.0.4-linux-aarch64-shared-cpu-lib.tar.bz2",
    sha256: "1d2aa0aa974438cca101bb7cbf54995bf305ac0f6992d058f2b3fe29b5c2008c",
    size: 13572156,
    archive: true,
};
#[cfg(not(target_os = "linux"))]
const LIBRARY: Pack = Pack {
    folder: "sherpa-2.0.4",
    url: "v2.0.4/sherpa-onnx-v2.0.4-win-x64-shared-MT-Release-lib.tar.bz2",
    sha256: "895a0160132486804490370626028fc97eac9c2fa3fcf6284b838ebbe4d15050",
    size: 8720908,
    archive: true,
};
/// NVIDIA Nemotron 3.5 ASR Streaming 0.6B, OpenMDW-1.1.
const HEARING: Pack = Pack {
    folder: "nemotron-3.5-320ms",
    url: "asr-models/sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-320ms-int8-2026-06-11.tar.bz2",
    sha256: "5f311142337a5c161e92d49f7a3009d8607d3836f39d610bff5307c74d1d2c53",
    size: 475272949,
    archive: true,
};
/// Supertone Supertonic 3, OpenRAIL-M.
const VOICE: Pack = Pack {
    folder: "supertonic-3",
    url: "tts-models/sherpa-onnx-supertonic-3-tts-int8-2026-05-11.tar.bz2",
    sha256: "82fa96f91c4ef8abaae3a14a3f4153facf88bed821d1f7331cec2700f432c427",
    size: 128774318,
    archive: true,
};
/// Silero VAD, MIT.
const VAD: Pack = Pack {
    folder: "silero-vad",
    url: "asr-models/silero_vad.onnx",
    sha256: "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
    size: 643854,
    archive: false,
};
const PACKS: [&Pack; 4] = [&LIBRARY, &VAD, &VOICE, &HEARING];

static STATUS: Mutex<Install> = Mutex::new(Install { running: false, step: String::new(), error: None });
static FOUND: Mutex<Option<Files>> = Mutex::new(None);

fn root() -> PathBuf {
    crate::config::dir().join("voice")
}

fn library_names() -> [&'static str; 2] {
    if cfg!(windows) { ["sherpa-onnx-c-api.dll", "onnxruntime.dll"] } else { ["libsherpa-onnx-c-api.so", "libonnxruntime.so"] }
}

/// The installed files, or nothing when any is missing.
pub fn files() -> Option<Files> {
    let mut found = FOUND.lock().unwrap();
    if found.is_none() {
        *found = look(&root());
    }
    found.clone()
}

fn look(root: &Path) -> Option<Files> {
    let at = |p: &Pack| root.join(p.folder);
    let [library, runtime] = library_names().map(|n| find(&at(&LIBRARY), n, 4));
    let folder = |p: &Pack, file: &str| find(&at(p), file, 3).and_then(|f| f.parent().map(Path::to_path_buf));
    Some(Files {
        library: library?,
        runtime: runtime?,
        hearing: folder(&HEARING, "encoder.int8.onnx")?,
        voice: folder(&VOICE, "vocoder.int8.onnx")?,
        vad: find(&at(&VAD), "silero_vad.onnx", 1)?,
    })
}

/// Archives keep their files in a folder of their own.
fn find(dir: &Path, name: &str, deep: usize) -> Option<PathBuf> {
    let here = dir.join(name);
    if here.is_file() {
        return Some(here);
    }
    if deep == 0 {
        return None;
    }
    let mut inside: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect();
    inside.sort();
    inside.iter().find_map(|d| find(d, name, deep - 1))
}

pub fn status() -> Install {
    STATUS.lock().unwrap().clone()
}

fn step(text: String) {
    STATUS.lock().unwrap().step = text;
}

pub fn start(done: impl FnOnce() + Send + 'static) {
    {
        let mut s = STATUS.lock().unwrap();
        if s.running {
            return;
        }
        *s = Install { running: true, step: tr("Getting the voice models ready..."), error: None };
    }
    std::thread::spawn(move || {
        let result = run(&root());
        *STATUS.lock().unwrap() = match result {
            Ok(()) => Install { running: false, step: tr("Voice models ready"), error: None },
            Err(e) => Install { running: false, step: String::new(), error: Some(tr(&e)) },
        };
        done();
    });
}

fn run(root: &Path) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let total: u64 = PACKS.iter().map(|p| p.size).sum();
    let mut before = 0;
    for pack in PACKS {
        let home = root.join(pack.folder);
        if !home.is_dir() {
            let part = root.join(format!("{}.part", pack.folder));
            let work = root.join(format!("{}.new", pack.folder));
            let _ = std::fs::remove_dir_all(&work);
            let result = fetch(pack, &part, before, total).and_then(|()| {
                step(tr("Checking and unpacking..."));
                check(&part, pack.sha256)?;
                std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
                if pack.archive {
                    unpack(&part, &work)?;
                } else {
                    let name = pack.url.rsplit('/').next().unwrap_or(pack.url);
                    std::fs::rename(&part, work.join(name)).map_err(|e| e.to_string())?;
                }
                // The folder gets its name last, so half an unpacked archive
                // never counts as installed.
                std::fs::rename(&work, &home).map_err(|e| e.to_string())
            });
            let _ = std::fs::remove_file(&part);
            if result.is_err() {
                let _ = std::fs::remove_dir_all(&work);
            }
            result?;
        }
        before += pack.size;
    }
    if files().is_none() {
        return Err("The voice models could not be loaded. Install them again.".into());
    }
    Ok(())
}

fn fetch(pack: &Pack, to: &Path, before: u64, total: u64) -> Result<(), String> {
    let show = |now: u64| {
        let percent = ((before + now) * 100 / total.max(1)).min(99);
        step(crate::tf!("Downloading voice models, {percent}%", percent = percent));
    };
    show(0);
    let mut child = crate::engine::silent_cmd("curl")
        .args(["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--retry", "3", "--connect-timeout", "20", "--speed-limit", "1000", "--speed-time", "60"])
        // Nothing larger than expected fills the disk.
        .args(["--max-filesize", &pack.size.to_string(), "-o"])
        .arg(to)
        .arg(format!("{RELEASES}{}", pack.url))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Could not download the voice models. Check the connection and try again.")?;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return status.success().then_some(()).ok_or_else(|| "Could not download the voice models. Check the connection and try again.".into());
        }
        show(std::fs::metadata(to).map_or(0, |m| m.len()));
        std::thread::sleep(Duration::from_millis(300));
    }
}

fn check(file: &Path, want: &str) -> Result<(), String> {
    use std::io::Read;
    let mut f = std::fs::File::open(file).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    (got == want).then_some(()).ok_or_else(|| "A downloaded voice file is not the expected one, so it was deleted.".into())
}

fn unpack(file: &Path, to: &Path) -> Result<(), String> {
    let failed = || "Could not unpack the voice models. This needs tar and bzip2.".to_string();
    // Windows' own tar, not one that a developer tool put first in PATH.
    let tar = if cfg!(windows) {
        std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32").join("tar.exe")).ok_or_else(failed)?
    } else {
        "tar".into()
    };
    let mut child = crate::engine::silent_cmd(&tar)
        .arg("-xf")
        .arg(file)
        .arg("-C")
        .arg(to)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| failed())?;
    // The tar of some Windows 10 versions hangs on this kind of archive.
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return s.success().then_some(()).ok_or_else(failed),
            Ok(None) if started.elapsed() < Duration::from_secs(600) => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(failed());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pack_is_pinned() {
        for p in PACKS {
            assert!(p.sha256.len() == 64 && p.sha256.bytes().all(|b| b.is_ascii_hexdigit()), "{}", p.url);
            assert!(p.size > 0 && !p.url.contains("://") && p.archive == p.url.ends_with(".tar.bz2"));
        }
    }

    #[test]
    fn only_the_expected_file_passes_and_all_files_are_needed() {
        let dir = std::env::temp_dir().join(format!("vouy-voice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let put = |p: &str| {
            let p = dir.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "abc").unwrap();
        };
        put("f");
        assert!(check(&dir.join("f"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad").is_ok());
        assert!(check(&dir.join("f"), VAD.sha256).is_err());
        let [a, b] = library_names();
        put(&format!("sherpa-2.0.4/x/lib/{a}"));
        put(&format!("sherpa-2.0.4/x/lib/{b}"));
        put("nemotron-3.5-320ms/y/encoder.int8.onnx");
        put("supertonic-3/z/vocoder.int8.onnx");
        assert_eq!(look(&dir), None);
        put("silero-vad/silero_vad.onnx");
        let files = look(&dir).unwrap();
        assert!(files.hearing.ends_with("y") && files.voice.ends_with("z"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
