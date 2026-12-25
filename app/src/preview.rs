use gpui::{Bounds, Pixels, Window};

#[derive(Default, Clone)]
pub struct PreviewState {
    pub can_back: bool,
    pub can_forward: bool,
    pub loading: bool,
    pub url: String,
}

#[derive(Default, Clone)]
pub struct VoiceState {
    pub listening: bool,
    pub speaking: bool,
    pub has_error: bool,
    pub level: f32,
    pub last_speech_ms: i64,
    pub text: String,
}

pub fn supported() -> bool {
    #[cfg(vouy_preview)]
    {
        true
    }
    #[cfg(any(windows, target_os = "linux"))]
    {
        imp::supported()
    }
    #[cfg(all(not(any(windows, target_os = "linux")), not(vouy_preview)))]
    {
        false
    }
}

pub fn normalize_url(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if s.starts_with("http://") || s.starts_with("https://") || s.starts_with("file://") {
        return Some(s.to_string());
    }
    if s.starts_with('/') {
        return Some(format!("file://{s}"));
    }
    // A Windows path such as C:\site\index.html.
    let b = s.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/') {
        let mut uri = String::from("file:///");
        for c in s.chars() {
            match c {
                '\\' => uri.push('/'),
                ' ' => uri.push_str("%20"),
                '#' => uri.push_str("%23"),
                '?' => uri.push_str("%3F"),
                '%' => uri.push_str("%25"),
                c => uri.push(c),
            }
        }
        return Some(uri);
    }
    if let Some(port) = s.strip_prefix(':') {
        if port.chars().all(|c| c.is_ascii_digit()) && !port.is_empty() {
            return Some(format!("http://localhost:{port}"));
        }
    }
    if s.starts_with("localhost") || s.starts_with("127.0.0.1") || s.starts_with("0.0.0.0") || s.starts_with("[::1]") {
        let fixed = s.replacen("0.0.0.0", "localhost", 1);
        return Some(format!("http://{fixed}"));
    }
    Some(format!("https://{s}"))
}

pub fn detect_url(text: &str) -> Option<String> {
    for prefix in ["http://localhost:", "http://127.0.0.1:", "http://0.0.0.0:", "http://[::1]:", "https://localhost:"] {
        if let Some(pos) = text.rfind(prefix) {
            let tail = &text[pos..];
            let end = tail
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | ')' | ']' | '>' | '<' | ','))
                .unwrap_or(tail.len());
            let mut url = tail[..end].trim_end_matches('.').to_string();
            if url.contains("0.0.0.0") {
                url = url.replacen("0.0.0.0", "localhost", 1);
            }
            if url.len() > prefix.len() {
                return Some(url);
            }
        }
    }
    None
}

#[cfg(vouy_preview)]
mod imp {
    use std::ffi::{CString, c_char, c_void};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use super::*;

    unsafe extern "C" {
        fn vouy_preview_create(ns_view: *mut c_void) -> i64;
        fn vouy_preview_set_frame(id: i64, ns_view: *mut c_void, x: f64, y: f64, w: f64, h: f64, visible: bool);
        fn vouy_preview_load(id: i64, url: *const c_char);
        fn vouy_preview_reload(id: i64);
        fn vouy_preview_back(id: i64);
        fn vouy_preview_forward(id: i64);
        fn vouy_preview_state(id: i64, flags: *mut i32, buf: *mut c_char, cap: usize) -> usize;
        fn vouy_preview_destroy(id: i64);
        fn vouy_preview_console(id: i64, buf: *mut c_char, cap: usize) -> usize;
        fn vouy_preview_console_clear(id: i64);
        fn vouy_preview_error_count(id: i64) -> i32;
        fn vouy_preview_set_inspect(id: i64, enabled: bool);
        fn vouy_preview_take_inspected(id: i64, buf: *mut c_char, cap: usize) -> usize;
        fn vouy_preview_snapshot(id: i64, path: *const c_char) -> i32;
        fn vouy_preview_dom_summary(id: i64, buf: *mut c_char, cap: usize) -> usize;
        fn vouy_preview_audit_viewport(
            url: *const c_char,
            width: i32,
            height: i32,
            wait_ms: i32,
            png_path: *const c_char,
            buf: *mut c_char,
            cap: usize,
        ) -> i32;
        fn vouy_screen_capture_allowed() -> i32;
        fn vouy_request_screen_capture() -> i32;
        fn vouy_voice_start(language: *const c_char) -> i32;
        fn vouy_voice_stop();
        fn vouy_voice_clear_transcript();
        fn vouy_voice_state(flags: *mut i32, level: *mut f32, last_ms: *mut i64, buf: *mut c_char, cap: usize) -> usize;
        fn vouy_glide_hud_show(models_json: *const c_char, selected: *const c_char);
        fn vouy_glide_hud_hide();
        fn vouy_glide_hud_is_open() -> i32;
        fn vouy_glide_hud_set_state(status: *const c_char, transcript: *const c_char, flags: i32, level: f32);
        fn vouy_glide_hud_poll_event(buf: *mut c_char, cap: usize) -> usize;
        fn vouy_glide_on_event(call: extern "C" fn());
        fn vouy_glide_exec_action(json_ptr: *const c_char) -> i32;
        fn vouy_glide_clear_annotations();
        fn vouy_glide_query(what: *const c_char, name: *const c_char, buf: *mut c_char, cap: usize) -> usize;
    }

    fn ns_view(window: &Window) -> *mut c_void {
        let Ok(handle) = HasWindowHandle::window_handle(window) else { return std::ptr::null_mut() };
        match handle.as_raw() {
            RawWindowHandle::AppKit(h) => h.ns_view.as_ptr(),
            _ => std::ptr::null_mut(),
        }
    }

    pub fn create(window: &Window) -> Option<i64> {
        let view = ns_view(window);
        if view.is_null() {
            return None;
        }
        let id = unsafe { vouy_preview_create(view) };
        (id > 0).then_some(id)
    }

    pub fn sync_frame(id: i64, window: Option<&Window>, bounds: Option<Bounds<Pixels>>, visible: bool) {
        let view = window.map(ns_view).unwrap_or(std::ptr::null_mut());
        let (x, y, w, h) = match bounds {
            Some(b) => (f32::from(b.origin.x) as f64, f32::from(b.origin.y) as f64, f32::from(b.size.width) as f64, f32::from(b.size.height) as f64),
            None => (0., 0., 0., 0.),
        };
        unsafe { vouy_preview_set_frame(id, view, x, y, w, h, visible) };
    }

    pub fn load(id: i64, url: &str) {
        if let Ok(c) = CString::new(url) {
            unsafe { vouy_preview_load(id, c.as_ptr()) };
        }
    }

    pub fn reload(id: i64) {
        unsafe { vouy_preview_reload(id) };
    }

    pub fn back(id: i64) {
        unsafe { vouy_preview_back(id) };
    }

    pub fn forward(id: i64) {
        unsafe { vouy_preview_forward(id) };
    }

    pub fn state(id: i64) -> PreviewState {
        let mut flags = 0i32;
        let mut buf = [0u8; 2048];
        let n = unsafe { vouy_preview_state(id, &mut flags, buf.as_mut_ptr().cast(), buf.len()) };
        let url = String::from_utf8_lossy(&buf[..n.min(buf.len())]).to_string();
        PreviewState {
            can_back: (flags & 1) != 0,
            can_forward: (flags & 2) != 0,
            loading: (flags & 4) != 0,
            url,
        }
    }

    pub fn destroy(id: i64) {
        unsafe { vouy_preview_destroy(id) };
    }

    pub fn console_logs(id: i64) -> Vec<String> {
        let mut buf = vec![0u8; 16384];
        let n = unsafe { vouy_preview_console(id, buf.as_mut_ptr().cast(), buf.len()) };
        if n == 0 {
            return vec![];
        }
        String::from_utf8_lossy(&buf[..n.min(buf.len())]).lines().map(str::to_string).collect()
    }

    pub fn console_clear(id: i64) {
        unsafe { vouy_preview_console_clear(id) };
    }

    pub fn error_count(id: i64) -> usize {
        unsafe { vouy_preview_error_count(id).max(0) as usize }
    }

    pub fn set_inspect(id: i64, enabled: bool) {
        unsafe { vouy_preview_set_inspect(id, enabled) };
    }

    pub fn take_inspected(id: i64) -> Option<String> {
        let mut buf = vec![0u8; 4096];
        let n = unsafe { vouy_preview_take_inspected(id, buf.as_mut_ptr().cast(), buf.len()) };
        if n == 0 {
            return None;
        }
        Some(String::from_utf8_lossy(&buf[..n.min(buf.len())]).to_string())
    }

    pub fn snapshot(id: i64, path: &std::path::Path) -> bool {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let Ok(c) = CString::new(path.to_string_lossy().as_ref()) else { return false };
        unsafe { vouy_preview_snapshot(id, c.as_ptr()) != 0 }
    }

    pub fn dom_summary(id: i64) -> String {
        let mut buf = vec![0u8; 8192];
        let n = unsafe { vouy_preview_dom_summary(id, buf.as_mut_ptr().cast(), buf.len()) };
        String::from_utf8_lossy(&buf[..n.min(buf.len())]).to_string()
    }

    pub fn audit_viewport(
        url: &str,
        width: u32,
        height: u32,
        wait_ms: u32,
        out_png: &std::path::Path,
    ) -> Option<String> {
        if let Some(parent) = out_png.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let c_url = CString::new(url).ok()?;
        let c_png = CString::new(out_png.to_string_lossy().as_ref()).ok()?;
        let mut buf = vec![0u8; 32768];
        let n = unsafe {
            vouy_preview_audit_viewport(
                c_url.as_ptr(),
                width as i32,
                height as i32,
                wait_ms as i32,
                c_png.as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
            )
        };
        if n <= 0 {
            return None;
        }
        let len = (n as usize).min(buf.len());
        Some(String::from_utf8_lossy(&buf[..len]).to_string())
    }

    pub fn live_frame(_id: i64) -> Option<std::path::PathBuf> { None }
    pub fn send_click(_id: i64, _x: f32, _y: f32) {}
    pub fn send_scroll(_id: i64, _x: f32, _y: f32, _dx: f32, _dy: f32) {}

    pub fn screen_capture_allowed() -> bool {
        unsafe { vouy_screen_capture_allowed() != 0 }
    }

    pub fn request_screen_capture() -> bool {
        unsafe { vouy_request_screen_capture() != 0 }
    }

    pub fn voice_start_in(code: &str) -> bool {
        let language = CString::new(code).unwrap_or_default();
        unsafe { vouy_voice_start(language.as_ptr()) != 0 }
    }

    pub fn voice_stop() {
        unsafe { vouy_voice_stop() }
    }

    pub fn voice_clear_transcript() {
        unsafe { vouy_voice_clear_transcript() }
    }

    pub fn voice_state() -> VoiceState {
        let mut flags = 0i32;
        let mut level = 0f32;
        let mut last_ms = 0i64;
        let mut buf = [0u8; 65536];
        let n = unsafe { vouy_voice_state(&mut flags, &mut level, &mut last_ms, buf.as_mut_ptr().cast(), buf.len()) };
        let text = String::from_utf8_lossy(&buf[..n.min(buf.len())]).to_string();
        VoiceState {
            listening: (flags & 1) != 0,
            speaking: (flags & 2) != 0,
            has_error: (flags & 4) != 0,
            level,
            last_speech_ms: last_ms,
            text,
        }
    }

    pub fn glide_hud_show(models_json: &str, selected: &str) {
        if let (Ok(m), Ok(s)) = (CString::new(models_json), CString::new(selected)) {
            unsafe { vouy_glide_hud_show(m.as_ptr(), s.as_ptr()) };
        }
    }

    pub fn glide_hud_hide() {
        unsafe { vouy_glide_hud_hide() };
    }

    pub fn glide_hud_is_open() -> bool {
        unsafe { vouy_glide_hud_is_open() != 0 }
    }

    pub fn glide_hud_set_state(status: &str, transcript: &str, flags: i32, level: f32) {
        let s = CString::new(status).unwrap_or_default();
        let t = CString::new(transcript).unwrap_or_default();
        unsafe { vouy_glide_hud_set_state(s.as_ptr(), t.as_ptr(), flags, level) };
    }

    pub fn glide_hud_poll_event() -> Option<String> {
        let mut buf = [0u8; 4096];
        let n = unsafe { vouy_glide_hud_poll_event(buf.as_mut_ptr().cast(), buf.len()) };
        if n == 0 {
            return None;
        }
        Some(String::from_utf8_lossy(&buf[..n.min(buf.len())]).to_string())
    }

    /// `call` runs, on any thread, when the panel has an event.
    pub fn glide_on_event(call: extern "C" fn()) {
        unsafe { vouy_glide_on_event(call) };
    }

    pub fn glide_exec_action(json: &str) -> bool {
        let Ok(c) = CString::new(json) else { return false };
        unsafe { vouy_glide_exec_action(c.as_ptr()) != 0 }
    }

    pub fn glide_clear_annotations() {
        unsafe { vouy_glide_clear_annotations() };
    }

    /// Asks the native side about the screen: `scene`, `mouse` or `has_app`.
    pub fn glide_query(what: &str, name: &str) -> serde_json::Value {
        let (Ok(what), Ok(name)) = (CString::new(what), CString::new(name)) else { return serde_json::Value::Null };
        let mut buf = vec![0u8; 131_072];
        let n = unsafe { vouy_glide_query(what.as_ptr(), name.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        serde_json::from_slice(&buf[..n.min(buf.len())]).unwrap_or_default()
    }
}

#[cfg(not(vouy_preview))]
#[path = "preview_quiet.rs"]
mod quiet;

#[cfg(target_os = "linux")]
#[path = "preview_linux.rs"]
mod imp;

#[cfg(all(test, not(target_os = "linux")))]
#[path = "preview_linux.rs"]
#[allow(dead_code)]
mod linux;

#[cfg(windows)]
#[path = "preview_windows.rs"]
mod imp;

#[cfg(all(not(any(windows, target_os = "linux")), not(vouy_preview)))]
mod imp {
    use super::*;

    pub fn create(_window: &Window) -> Option<i64> { None }
    pub fn sync_frame(_id: i64, _window: Option<&Window>, _bounds: Option<Bounds<Pixels>>, _visible: bool) {}
    pub fn load(_id: i64, _url: &str) {}
    pub fn reload(_id: i64) {}
    pub fn back(_id: i64) {}
    pub fn forward(_id: i64) {}
    pub fn state(_id: i64) -> PreviewState { PreviewState::default() }
    pub fn destroy(_id: i64) {}
    pub fn console_logs(_id: i64) -> Vec<String> { vec![] }
    pub fn console_clear(_id: i64) {}
    pub fn error_count(_id: i64) -> usize { 0 }
    pub fn set_inspect(_id: i64, _enabled: bool) {}
    pub fn take_inspected(_id: i64) -> Option<String> { None }
    pub fn snapshot(_id: i64, _path: &std::path::Path) -> bool { false }
    pub fn dom_summary(_id: i64) -> String { String::new() }
    pub fn audit_viewport(
        _url: &str,
        _width: u32,
        _height: u32,
        _wait_ms: u32,
        _out_png: &std::path::Path,
    ) -> Option<String> {
        None
    }
    pub fn frame_version(_id: i64) -> u64 { 0 }
    pub use super::quiet::*;
    pub fn screen_capture_allowed() -> bool { false }
    pub fn request_screen_capture() -> bool { false }
    #[cfg(target_os = "macos")]
    pub fn glide_query(_what: &str, _name: &str) -> serde_json::Value { serde_json::Value::Null }
}

pub use imp::{
    audit_viewport, back, console_clear, console_logs, create, destroy, dom_summary, error_count,
    forward, glide_clear_annotations, glide_exec_action, glide_hud_hide,
    glide_hud_is_open, glide_hud_poll_event, glide_hud_set_state, glide_hud_show,
    load, reload, request_screen_capture, screen_capture_allowed,
    set_inspect, snapshot, state, sync_frame, take_inspected,
    voice_clear_transcript, voice_start_in, voice_state, voice_stop,
};

#[cfg(vouy_preview)]
pub use imp::glide_on_event;

#[cfg(target_os = "macos")]
pub use imp::glide_query;

#[cfg(not(target_os = "macos"))]
pub use imp::frame_version;

#[cfg(test)]
mod tests {
    use super::{detect_url, normalize_url};

    #[test]
    fn normalizes_and_detects_urls() {
        assert_eq!(normalize_url(":3000").as_deref(), Some("http://localhost:3000"));
        assert_eq!(normalize_url("localhost:5173").as_deref(), Some("http://localhost:5173"));
        assert_eq!(normalize_url("0.0.0.0:8080").as_deref(), Some("http://localhost:8080"));
        assert_eq!(normalize_url("/tmp/index.html").as_deref(), Some("file:///tmp/index.html"));
        assert_eq!(normalize_url(r"C:\Users\Derek\my site\index.html").as_deref(), Some("file:///C:/Users/Derek/my%20site/index.html"));
        assert_eq!(normalize_url("example.com").as_deref(), Some("https://example.com"));
        assert_eq!(
            detect_url("Ready in 420ms -> Local: http://localhost:3000/notes"),
            Some("http://localhost:3000/notes".to_string())
        );
    }
}

#[cfg(target_os = "linux")]
pub use imp::{create_video, cursor, input, live_image, load_video, take_copied};

/// Says that a page has something new to show. Whoever waits in `news` wakes.
#[cfg(any(windows, target_os = "linux", test))]
fn touch() {
    if let Some(tx) = NEWS.lock().ok().and_then(|n| n.clone()) {
        let _ = tx.unbounded_send(());
    }
}

#[cfg(any(windows, target_os = "linux", test))]
static NEWS: std::sync::Mutex<Option<futures::channel::mpsc::UnboundedSender<()>>> = std::sync::Mutex::new(None);

#[cfg(any(windows, target_os = "linux"))]
pub fn news() -> futures::channel::mpsc::UnboundedReceiver<()> {
    let (tx, rx) = futures::channel::mpsc::unbounded();
    if let Ok(mut n) = NEWS.lock() { *n = Some(tx); }
    rx
}
