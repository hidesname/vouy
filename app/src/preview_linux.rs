//! The browser on Linux: `linux_browser.py` runs the page and shares its
//! pixels, and everything a person does over the panel goes back to it.
use super::{PreviewState, touch};
use gpui::{Bounds, Pixels, RenderImage, Window};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const FILES: [(&str, &str); 4] = [
    ("linux_browser.py", include_str!("linux_browser.py")),
    ("preview_page.js", include_str!("preview_page.js")),
    ("preview_dom.js", include_str!("preview_dom.js")),
    ("preview_audit.js", include_str!("preview_audit.js")),
];

#[derive(Default)]
struct Live {
    state: PreviewState,
    image: Option<Arc<RenderImage>>,
    version: u64,
    console: Vec<String>,
    errors: usize,
    dom: String,
    inspected: Option<String>,
    copied: Option<String>,
    cursor: String,
    size: (i32, i32, bool),
    shots: HashMap<String, bool>,
    folder: Option<PathBuf>,
}

struct Page {
    child: Child,
    send: Sender<Value>,
    live: Arc<Mutex<Live>>,
}

static NEXT_ID: AtomicI64 = AtomicI64::new(1);
static PAGES: OnceLock<Mutex<HashMap<i64, Page>>> = OnceLock::new();

fn pages() -> &'static Mutex<HashMap<i64, Page>> {
    PAGES.get_or_init(Default::default)
}

fn with<R>(id: i64, f: impl FnOnce(&mut Live) -> R) -> Option<R> {
    let live = pages().lock().ok()?.get(&id)?.live.clone();
    live.lock().ok().map(|mut l| f(&mut l))
}

fn send(id: i64, cmd: Value) {
    if let Ok(map) = pages().lock() && let Some(page) = map.get(&id) {
        let _ = page.send.send(cmd);
    }
}

fn python() -> String {
    std::env::var("VOUY_BROWSER_PYTHON").unwrap_or_else(|_| "python3".into())
}

pub fn supported() -> bool {
    static FOUND: OnceLock<bool> = OnceLock::new();
    *FOUND.get_or_init(|| {
        Command::new(python()).args(["-c", "import PySide6.QtWebEngineWidgets"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
    })
}

fn helper() -> Option<PathBuf> {
    let dir = crate::config::dir().join("cache/browser");
    std::fs::create_dir_all(&dir).ok()?;
    for (name, text) in FILES {
        let path = dir.join(name);
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text) {
            std::fs::write(&path, text).ok()?;
        }
    }
    Some(dir.join(FILES[0].0))
}

pub fn create(window: &Window) -> Option<i64> {
    start(false, window.scale_factor())
}

pub fn create_video() -> Option<i64> {
    start(true, 1.)
}

fn start(video: bool, scale: f32) -> Option<i64> {
    if !supported() {
        return None;
    }
    let script = helper()?;
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let mut cmd = Command::new(python());
    cmd.arg(&script).env("QT_SCALE_FACTOR", format!("{scale:.3}")).env("QT_ENABLE_HIGHDPI_SCALING", "0");
    if video {
        let mut flags = std::env::var_os("QTWEBENGINE_CHROMIUM_FLAGS").unwrap_or_default();
        flags.push(" --disable-gpu --disable-gpu-compositing --autoplay-policy=no-user-gesture-required");
        cmd.env("QTWEBENGINE_CHROMIUM_FLAGS", flags);
    } else {
        cmd.arg(script.with_file_name("profile"));
    }
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;
    let live = Arc::new(Mutex::new(Live::default()));
    let (tx, rx) = std::sync::mpsc::channel::<Value>();
    // A page that hangs must never hold up the window, so a thread writes.
    std::thread::spawn(move || {
        for cmd in rx {
            if writeln!(stdin, "{cmd}").and_then(|_| stdin.flush()).is_err() { break; }
        }
    });
    let (seen, ack) = (live.clone(), tx.clone());
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            let Ok(ev) = serde_json::from_str::<Value>(&line) else { continue };
            take(&seen, &ev, &ack);
            touch();
        }
        if let Ok(mut map) = pages().lock() && let Some(mut page) = map.remove(&id) {
            let _ = page.child.wait();
        }
        clean(&seen);
        touch();
    });
    pages().lock().ok()?.insert(id, Page { child, send: tx, live });
    Some(id)
}

fn take(live: &Mutex<Live>, ev: &Value, ack: &Sender<Value>) {
    let text = |k: &str| ev[k].as_str().unwrap_or_default().to_string();
    let image = (ev["event"] == "frame").then(|| {
        let path = PathBuf::from(text("path"));
        let image = read_frame(&path, ev);
        let _ = ack.send(json!({"op": "ack"}));
        (path, image)
    });
    let Ok(mut l) = live.lock() else { return };
    match ev["event"].as_str().unwrap_or_default() {
        "frame" => if let Some((path, Some(image))) = image {
            l.folder = path.parent().map(Path::to_path_buf);
            l.image = Some(image);
            l.version += 1;
        },
        "state" => {
            l.state = PreviewState { url: text("url"), can_back: ev["can_back"] == true, can_forward: ev["can_forward"] == true, loading: ev["loading"] == true };
            l.errors = ev["errors"].as_u64().unwrap_or(0) as usize;
            l.console = ev["console"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
            l.dom = text("dom");
        }
        "cursor" => l.cursor = text("value"),
        "copy" => l.copied = Some(text("value")),
        "inspected" => l.inspected = Some(text("value")),
        "snapshot" => { l.shots.insert(text("path"), ev["ok"] == true); }
        _ => {}
    }
}

fn read_frame(path: &Path, ev: &Value) -> Option<Arc<RenderImage>> {
    let n = |k: &str| ev[k].as_u64().map(|v| v as usize);
    let (w, h, stride) = (n("w")?, n("h")?, n("stride")?);
    let mut data = std::fs::read(path).ok()?;
    if w == 0 || h == 0 || stride < w * 4 || data.len() < stride * h { return None; }
    if stride > w * 4 {
        data = data.chunks(stride).take(h).flat_map(|row| row[..w * 4].iter().copied()).collect();
    }
    data.truncate(w * h * 4);
    // Qt's pixels are blue first, the order the window draws in.
    let pixels = image::RgbaImage::from_raw(w as u32, h as u32, data)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
}

fn clean(live: &Mutex<Live>) {
    if let Some(dir) = live.lock().ok().and_then(|mut l| { l.image = None; l.folder.take() })
        && dir.file_name().is_some_and(|n| n.to_string_lossy().starts_with("vouy-page-"))
    {
        let _ = std::fs::remove_dir_all(dir);
    }
}

pub fn sync_frame(id: i64, _window: Option<&Window>, bounds: Option<Bounds<Pixels>>, visible: bool) {
    let size = with(id, |l| {
        let (w, h) = bounds.map_or((l.size.0.max(1), l.size.1.max(1)), |b| (f32::from(b.size.width).round() as i32, f32::from(b.size.height).round() as i32));
        let next = (w, h, visible);
        (l.size != next).then(|| { l.size = next; next })
    }).flatten();
    if let Some((w, h, visible)) = size {
        send(id, json!({"op": "resize", "w": w, "h": h, "visible": visible}));
    }
}

pub fn load_video(id: i64, url: &str) { send(id, json!({"op": "video", "url": url})); }
pub fn load(id: i64, url: &str) { send(id, json!({"op": "load", "url": url})); }
pub fn reload(id: i64) { send(id, json!({"op": "reload"})); }
pub fn back(id: i64) { send(id, json!({"op": "back"})); }
pub fn forward(id: i64) { send(id, json!({"op": "forward"})); }
pub fn state(id: i64) -> PreviewState { with(id, |l| l.state.clone()).unwrap_or_default() }
pub fn console_logs(id: i64) -> Vec<String> { with(id, |l| l.console.clone()).unwrap_or_default() }
pub fn console_clear(id: i64) { send(id, json!({"op": "console_clear"})); }
pub fn error_count(id: i64) -> usize { with(id, |l| l.errors).unwrap_or(0) }
pub fn set_inspect(id: i64, enabled: bool) { send(id, json!({"op": "set_inspect", "enabled": enabled})); }
pub fn take_inspected(id: i64) -> Option<String> { with(id, |l| l.inspected.take()).flatten() }
pub fn take_copied(id: i64) -> Option<String> { with(id, |l| l.copied.take()).flatten() }
pub fn cursor(id: i64) -> String { with(id, |l| l.cursor.clone()).unwrap_or_default() }
pub fn live_image(id: i64) -> Option<Arc<RenderImage>> { with(id, |l| l.image.clone()).flatten() }
pub fn frame_version(id: i64) -> u64 { with(id, |l| l.version).unwrap_or(0) }

/// Mouse, wheel, keys and pasted text, as `linux_browser.py` reads them.
pub fn input(id: i64, event: Value) { send(id, event); }

pub fn destroy(id: i64) {
    let Some(mut page) = pages().lock().ok().and_then(|mut m| m.remove(&id)) else { return };
    let _ = page.child.kill();
    let _ = page.child.wait();
    clean(&page.live);
}

pub fn snapshot(id: i64, path: &Path) -> bool {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let name = path.to_string_lossy().to_string();
    send(id, json!({"op": "snapshot", "path": name}));
    for _ in 0..100 {
        match with(id, |l| l.shots.remove(&name)) {
            Some(Some(ok)) => return ok,
            None => return false,
            _ => std::thread::sleep(Duration::from_millis(30)),
        }
    }
    false
}

pub fn dom_summary(id: i64) -> String {
    send(id, json!({"op": "refresh_dom"}));
    std::thread::sleep(Duration::from_millis(150));
    with(id, |l| l.dom.clone()).unwrap_or_default()
}

pub fn audit_viewport(url: &str, width: u32, height: u32, wait_ms: u32, out_png: &Path) -> Option<String> {
    if !supported() { return None; }
    if let Some(parent) = out_png.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let out = Command::new(python())
        .arg(helper()?)
        .args(["--audit", url, &width.to_string(), &height.to_string(), &wait_ms.to_string()])
        .arg(out_png)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    String::from_utf8(out.stdout).ok()?.lines().rev().find(|l| l.starts_with('{')).map(str::to_string)
}

#[cfg(target_os = "linux")]
pub use super::quiet::*;
#[cfg(target_os = "linux")]
pub fn screen_capture_allowed() -> bool { true }
#[cfg(target_os = "linux")]
pub fn request_screen_capture() -> bool { true }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_read_without_its_row_padding() {
        let path = std::env::temp_dir().join(format!("vouy-frame-{}", std::process::id()));
        std::fs::write(&path, [1, 2, 3, 255, 0, 0, 0, 0, 4, 5, 6, 255, 0, 0, 0, 0]).unwrap();
        let image = read_frame(&path, &json!({"w": 1, "h": 2, "stride": 8})).unwrap();
        assert_eq!(image.as_bytes(0).unwrap(), [1, 2, 3, 255, 4, 5, 6, 255]);
        assert!(read_frame(&path, &json!({"w": 9, "h": 9, "stride": 36})).is_none());
        let _ = std::fs::remove_file(path);
    }

    /// Needs PySide6: `VOUY_BROWSER_PYTHON=... cargo test real_page -- --ignored`.
    #[test]
    #[ignore]
    fn a_real_page_draws_and_answers_a_click() {
        let id = start(true, 1.).unwrap();
        sync_frame(id, None, Some(Bounds::new(Default::default(), gpui::size(gpui::px(320.), gpui::px(200.)))), true);
        load(id, "data:text/html,<body style='margin:0;background:red' onclick='console.log(\"hit\");document.body.style.background=\"blue\"'>");
        let wait = |ok: &dyn Fn() -> bool| (0..200).any(|_| ok() || { std::thread::sleep(Duration::from_millis(50)); false });
        let corner = |c: [u8; 4]| live_image(id).is_some_and(|i| i.as_bytes(0).unwrap()[..4] == c);
        assert!(wait(&|| corner([0, 0, 255, 255])));
        for phase in ["move", "down", "up"] {
            input(id, json!({"op": "mouse", "phase": phase, "button": "left", "x": 50, "y": 50}));
        }
        assert!(wait(&|| corner([255, 0, 0, 255])));
        assert!(wait(&|| console_logs(id).iter().any(|l| l.contains("hit"))));
        let folder = with(id, |l| l.folder.clone()).flatten().unwrap();
        destroy(id);
        assert!(!folder.exists() && live_image(id).is_none());
    }
}
