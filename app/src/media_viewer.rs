//! Media in user messages: compact rounded thumbnails, and a full-window
//! viewer that shows images and plays videos inside the app.
//!
//! Video playback: on macOS the viewer hosts a native WebKit player (sound,
//! scrubbing). Elsewhere frames are decoded by ffmpeg when it is installed;
//! without ffmpeg the viewer offers the system player.

use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, atomic::{AtomicBool, Ordering}},
};

use gpui::{RenderImage, Task};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Image, Video }

pub fn kind_of(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => Some(Kind::Image),
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "ogv" => Some(Kind::Video),
        _ => None,
    }
}

/// One piece of media a user message carries.
#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub path: PathBuf,
    pub kind: Kind,
}

/// Splits a shown user message into its text and the media it carries.
/// Media lines are the `![Image](file://…)` / `![Video](file://…)` lines that
/// `send` writes; any other line stays text.
pub fn split_message(text: &str) -> (String, Vec<Attachment>) {
    let mut media = Vec::new();
    let mut kept = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let parsed = trimmed
            .strip_prefix("![")
            .and_then(|rest| rest.split_once("]("))
            .and_then(|(_, rest)| rest.strip_suffix(')'))
            .filter(|url| url.starts_with("file://"))
            .and_then(crate::markdown::local_file_path)
            .map(PathBuf::from)
            .and_then(|path| kind_of(&path).map(|kind| Attachment { path, kind }));
        match parsed {
            Some(item) => media.push(item),
            None => kept.push(line),
        }
    }
    (kept.join("\n").trim().to_string(), media)
}

/// Width over height of an image, read from its header and cached.
pub fn aspect(path: &Path) -> f32 {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, f32>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(ratio) = cache.lock().ok().and_then(|c| c.get(path).copied()) {
        return ratio;
    }
    let ratio = image::image_dimensions(path)
        .ok()
        .filter(|(w, h)| *w > 0 && *h > 0)
        .map_or(4. / 3., |(w, h)| (w as f32 / h as f32).clamp(0.4, 2.6));
    if let Ok(mut c) = cache.lock() {
        if c.len() > 512 { c.clear(); }
        c.insert(path.to_path_buf(), ratio);
    }
    ratio
}

/// ffmpeg, found on PATH or where package managers put it (GUI apps on macOS
/// do not inherit the shell's PATH).
pub fn ffmpeg() -> Option<&'static Path> {
    static FOUND: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOUND
        .get_or_init(|| {
            let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
            let mut candidates: Vec<PathBuf> = std::env::var_os("PATH")
                .map(|p| std::env::split_paths(&p).map(|d| d.join(exe)).collect())
                .unwrap_or_default();
            candidates.extend(["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg", "/usr/bin/ffmpeg"].map(PathBuf::from));
            #[cfg(windows)]
            {
                if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
                    candidates.push(local.join("Microsoft/WinGet/Links/ffmpeg.exe"));
                }
                if let Some(home) = dirs::home_dir() {
                    candidates.push(home.join("scoop/shims/ffmpeg.exe"));
                }
                candidates.push(PathBuf::from("C:/ProgramData/chocolatey/bin/ffmpeg.exe"));
                candidates.push(PathBuf::from("C:/ffmpeg/bin/ffmpeg.exe"));
            }
            candidates.into_iter().find(|p| p.is_file())
        })
        .as_deref()
}

fn poster_dir() -> PathBuf {
    crate::config::dir().join("cache/posters")
}

fn poster_path(video: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    video.hash(&mut h);
    if let Ok(meta) = video.metadata() {
        meta.len().hash(&mut h);
        meta.modified().ok().hash(&mut h);
    }
    poster_dir().join(format!("{:016x}.png", h.finish()))
}

#[derive(Clone)]
enum PosterState { Pending, Ready(PathBuf), Missing }

fn posters() -> &'static Mutex<HashMap<PathBuf, PosterState>> {
    static P: OnceLock<Mutex<HashMap<PathBuf, PosterState>>> = OnceLock::new();
    P.get_or_init(Default::default)
}

/// The poster frame of a video, if made. The flag is true exactly once per
/// video: the caller should then run `build_poster` off the main thread and
/// render again when it returns.
pub fn poster(video: &Path) -> (Option<PathBuf>, bool) {
    let Ok(mut map) = posters().lock() else { return (None, false) };
    match map.get(video) {
        Some(PosterState::Ready(p)) => return (Some(p.clone()), false),
        Some(_) => return (None, false),
        None => {}
    }
    let out = poster_path(video);
    if out.is_file() {
        map.insert(video.to_path_buf(), PosterState::Ready(out.clone()));
        return (Some(out), false);
    }
    map.insert(video.to_path_buf(), PosterState::Pending);
    (None, true)
}

/// Makes the poster that `poster` asked for. Blocking.
pub fn build_poster(video: PathBuf) {
    let out = poster_path(&video);
    let made = make_poster(&video, &out);
    if let Ok(mut map) = posters().lock() {
        map.insert(video, if made { PosterState::Ready(out) } else { PosterState::Missing });
    }
}

fn make_poster(video: &Path, out: &Path) -> bool {
    let _ = std::fs::create_dir_all(poster_dir());
    if let Some(ff) = ffmpeg() {
        for seek in ["1", "0"] {
            let ok = crate::engine::silent_cmd(ff)
                .args(["-y", "-v", "error", "-ss", seek, "-i"])
                .arg(video)
                .args(["-frames:v", "1", "-vf", "scale='min(640,iw)':-2"])
                .arg(out)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if ok && out.is_file() { return true; }
        }
    }
    #[cfg(target_os = "macos")]
    {
        // Quick Look makes `<name>.png` in the output folder.
        let tmp = poster_dir().join(format!("ql-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let ok = std::process::Command::new("qlmanage")
            .args(["-t", "-s", "640", "-o"])
            .arg(&tmp)
            .arg(video)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            if let Some(name) = video.file_name() {
                let made = tmp.join(format!("{}.png", name.to_string_lossy()));
                if std::fs::rename(&made, out).is_ok() {
                    let _ = std::fs::remove_dir_all(&tmp);
                    return true;
                }
            }
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
    false
}

/// What a click on a link in a reply does. The model writes the link, and what it
/// read can have told it to.
#[derive(Debug, PartialEq)]
enum LinkStep {
    Open(String),
    Folder(PathBuf),
    Nothing,
}

/// Web pages open, and so do files that only show something. Any other file is
/// shown in its folder, since too many types run code to list them all. A file
/// on another computer (`file://host/x.exe`) would run from there.
fn link_step(url: &str) -> LinkStep {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return LinkStep::Open(url.to_string());
    }
    let Some(path) = crate::markdown::local_file_path(url).map(PathBuf::from) else { return LinkStep::Nothing };
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    if matches!(ext.as_str(), "html" | "htm" | "pdf" | "txt" | "md" | "csv" | "json") || kind_of(&path).is_some() {
        LinkStep::Open(url.to_string())
    } else {
        LinkStep::Folder(path)
    }
}

/// Follows a link outside the app.
pub fn follow_link(url: &str) {
    match link_step(url) {
        LinkStep::Open(url) => open_external(Path::new(&url)),
        LinkStep::Folder(path) => show_in_folder(&path),
        LinkStep::Nothing => {}
    }
}

/// Opens a file in the system's default app (not the file manager).
pub fn open_external(path: &Path) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    // rundll32 opens files and URLs alike, with no shell to mangle `&` or spaces.
    #[cfg(windows)]
    let _ = crate::engine::silent_cmd("rundll32").arg("url.dll,FileProtocolHandler").arg(path).spawn();
}

/// Shows a file selected in the file manager.
pub fn show_in_folder(path: &Path) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(path.parent().unwrap_or(path)).spawn();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Explorer opens Documents instead when the quotes go around `/select,`
        // too, or when the path has forward slashes.
        let arg = format!("/select,\"{}\"", path.to_string_lossy().replace('/', "\\"));
        let _ = std::process::Command::new("explorer").raw_arg(arg).spawn();
    }
}

pub const FRAME_W: u32 = 960;
pub const FRAME_H: u32 = 540;
pub const FPS: u64 = 30;

/// A silent frame player fed by ffmpeg. Pausing stops reading, and the pipe's
/// backpressure pauses ffmpeg with it.
pub struct FramePlayer {
    pub frame: Option<Arc<RenderImage>>,
    pub playing: bool,
    pub ended: bool,
    pub failed: bool,
    pub frames_shown: u64,
    stop: Arc<AtomicBool>,
    pub rx: Option<std::sync::mpsc::Receiver<Vec<u8>>>,
    pub task: Option<Task<()>>,
}

impl Drop for FramePlayer {
    fn drop(&mut self) { self.stop.store(true, Ordering::SeqCst); }
}

impl FramePlayer {
    pub fn start(path: &Path) -> Option<Self> {
        let ff = ffmpeg()?;
        let filter = format!(
            "fps={FPS},scale={FRAME_W}:{FRAME_H}:force_original_aspect_ratio=decrease,pad={FRAME_W}:{FRAME_H}:(ow-iw)/2:(oh-ih)/2:color=black"
        );
        let mut child = crate::engine::silent_cmd(ff)
            .args(["-v", "error", "-nostdin", "-i"])
            .arg(path)
            .args(["-an", "-vf", &filter, "-f", "rawvideo", "-pix_fmt", "bgra", "-"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        let mut out = child.stdout.take()?;
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(3);
        let stop = Arc::new(AtomicBool::new(false));
        let halt = stop.clone();
        std::thread::spawn(move || {
            let size = (FRAME_W * FRAME_H * 4) as usize;
            loop {
                if halt.load(Ordering::SeqCst) { break; }
                let mut buf = vec![0u8; size];
                if out.read_exact(&mut buf).is_err() { break; }
                if tx.send(buf).is_err() { break; }
            }
            let _ = child.kill();
            let _ = child.wait();
        });
        Some(Self { frame: None, playing: true, ended: false, failed: false, frames_shown: 0, stop, rx: Some(rx), task: None })
    }
}

pub fn frame_image(bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    let img = image::RgbaImage::from_raw(FRAME_W, FRAME_H, bgra)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(img)])))
}

/// What the viewer shows.
pub struct MediaViewer {
    pub items: Vec<Attachment>,
    pub index: usize,
    /// Native WebKit player (macOS).
    pub web_id: Option<i64>,
    pub web_loaded: Option<PathBuf>,
    pub bounds: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    pub player: Option<FramePlayer>,
    pub opened: std::time::Instant,
}

impl MediaViewer {
    pub fn new(items: Vec<Attachment>, index: usize) -> Self {
        let index = index.min(items.len().saturating_sub(1));
        Self {
            items,
            index,
            web_id: None,
            web_loaded: None,
            bounds: Default::default(),
            player: None,
            opened: std::time::Instant::now(),
        }
    }

    pub fn current(&self) -> Option<&Attachment> { self.items.get(self.index) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_media_lines_from_text() {
        let text = "Change the palette\n![Image](file:///tmp/a%20b.png)\n![Video](file:///tmp/c.mp4)\n📎 notes.txt";
        let (rest, media) = split_message(text);
        assert_eq!(rest, "Change the palette\n📎 notes.txt");
        assert_eq!(media.len(), 2);
        assert_eq!(media[0], Attachment { path: PathBuf::from("/tmp/a b.png"), kind: Kind::Image });
        assert_eq!(media[1].kind, Kind::Video);
        let (only, none) = split_message("![x](https://e.com/a.png)");
        assert_eq!(only, "![x](https://e.com/a.png)");
        assert!(none.is_empty());
    }

    #[test]
    fn classifies_by_extension() {
        assert_eq!(kind_of(Path::new("A.PNG")), Some(Kind::Image));
        assert_eq!(kind_of(Path::new("clip.mov")), Some(Kind::Video));
        assert_eq!(kind_of(Path::new("notes.txt")), None);
    }

    #[test]
    fn a_link_never_runs_a_program() {
        for run in ["file:///C:/Users/x/setup.EXE", "file:///C:/x/a.msc", "file:///C:/x/a.settingcontent-ms", "file:///tmp/tool", "file:///tmp/a.terminal", "file:///tmp/a.html.lnk"] {
            assert!(matches!(link_step(run), LinkStep::Folder(_)), "{run}");
        }
        for none in ["file://host/share/x.exe", "file://host/share/x.html", "file:////host/share/x.exe", "ms-msdt:/id", "javascript:alert(1)", "FILE://host/x.exe"] {
            assert_eq!(link_step(none), LinkStep::Nothing, "{none}");
        }
        for open in ["https://vo.uy/a.exe", "http://localhost:3000", "file:///tmp/index.html"] {
            assert_eq!(link_step(open), LinkStep::Open(open.into()));
        }
    }
}
