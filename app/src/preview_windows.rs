//! The browser on Windows: a real WebView2 inside the window, the same engine
//! as Edge. It is a child window, so Windows draws it over the panel and sends
//! it the mouse and the keyboard without Vouy in between.
use super::{PreviewState, touch};
use gpui::{Bounds, Pixels, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, CapturePreviewCompletedHandler, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, ExecuteScriptCompletedHandler, HistoryChangedEventHandler, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, SourceChangedEventHandler, WebMessageReceivedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::{E_FAIL, E_POINTER, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize, STGM_CREATE, STGM_WRITE};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SHCreateStreamOnFileEx, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR, Result, w};

const PAGE: &str = include_str!("preview_page.js");
const DOM: &str = include_str!("preview_dom.js");
const AUDIT: &str = include_str!("preview_audit.js");
const RUN: u32 = WM_APP + 71;
const FOCUS_ID: usize = 0x766f7579;
/// The panel's corners.
const RADIUS: f32 = 12.;

type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Live {
    state: PreviewState,
    version: u64,
    console: Vec<String>,
    errors: usize,
    inspected: Option<String>,
    dead: bool,
}

/// What any thread may reach: the window that runs its jobs, and what the page
/// last said.
#[derive(Clone)]
struct Remote {
    host: isize,
    thread: u32,
    live: Arc<Mutex<Live>>,
    jobs: Arc<Mutex<Vec<Job>>>,
}

struct View {
    host: HWND,
    parent: HWND,
    controller: Option<ICoreWebView2Controller>,
    web: Option<ICoreWebView2>,
    /// What was asked before the page engine was ready.
    waiting: Option<String>,
    place: (i32, i32, i32, i32, bool),
    inspect: bool,
    live: Arc<Mutex<Live>>,
}

thread_local! {
    static VIEWS: RefCell<HashMap<i64, View>> = RefCell::new(HashMap::new());
}

static NEXT_ID: AtomicI64 = AtomicI64::new(1);
static REMOTES: OnceLock<Mutex<HashMap<i64, Remote>>> = OnceLock::new();

fn remotes() -> &'static Mutex<HashMap<i64, Remote>> {
    REMOTES.get_or_init(Default::default)
}

fn remote(id: i64) -> Option<Remote> {
    remotes().lock().ok()?.get(&id).cloned()
}

fn with<R>(id: i64, f: impl FnOnce(&mut Live) -> R) -> Option<R> {
    let live = remote(id)?.live;
    live.lock().ok().map(|mut l| f(&mut l))
}

fn view<R>(id: i64, f: impl FnOnce(&mut View) -> R) -> Option<R> {
    VIEWS.with(|v| v.try_borrow_mut().ok().and_then(|mut map| map.get_mut(&id).map(f)))
}

/// The page of `id`, taken out first: a call into it may come back here.
fn web(id: i64) -> Option<ICoreWebView2> {
    view(id, |v| v.web.clone()).flatten()
}

/// Runs `job` on the thread that owns the page.
fn run(id: i64, job: impl FnOnce() + Send + 'static) {
    let Some(r) = remote(id) else { return };
    if unsafe { GetCurrentThreadId() } == r.thread {
        job();
        return;
    }
    if let Ok(mut jobs) = r.jobs.lock() { jobs.push(Box::new(job)); }
    unsafe { let _ = PostMessageW(Some(HWND(r.host as _)), RUN, WPARAM(id as usize), LPARAM(0)); }
}

fn changed(live: &Mutex<Live>, f: impl FnOnce(&mut Live)) {
    if let Ok(mut l) = live.lock() {
        f(&mut l);
        l.version += 1;
    }
    touch();
}

pub fn supported() -> bool {
    static FOUND: OnceLock<bool> = OnceLock::new();
    *FOUND.get_or_init(|| unsafe {
        let mut version = PWSTR::null();
        GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version).is_ok() && !take_pwstr(version).is_empty()
    })
}

unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == RUN {
        let jobs = remote(wp.0 as i64).and_then(|r| r.jobs.lock().ok().map(|mut j| std::mem::take(&mut *j))).unwrap_or_default();
        for job in jobs { job(); }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// A click on Vouy's own part of the window takes the keyboard back from the
/// page.
unsafe extern "system" fn parent_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, _: usize) -> LRESULT {
    unsafe {
        match msg {
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_NCLBUTTONDOWN => { let _ = SetFocus(Some(hwnd)); }
            WM_NCDESTROY => { let _ = RemoveWindowSubclass(hwnd, Some(parent_proc), id); }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

fn host_window(parent: Option<HWND>, w: i32, h: i32) -> Result<HWND> {
    unsafe {
        let module = GetModuleHandleW(None)?;
        let class = WNDCLASSW { lpfnWndProc: Some(host_proc), hInstance: module.into(), lpszClassName: w!("VouyPage"), ..Default::default() };
        RegisterClassW(&class);
        let (ex, style, x) = match parent {
            Some(_) => (WINDOW_EX_STYLE(0), WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS, 0),
            // A page nobody sees still has to be drawn to be captured.
            None => (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, WS_POPUP | WS_VISIBLE | WS_CLIPCHILDREN, -32000),
        };
        CreateWindowExW(ex, w!("VouyPage"), PCWSTR::null(), style, x, x, w, h, parent, None, Some(module.into()), None)
    }
}

fn open(parent: Option<HWND>, w: i32, h: i32, dark: bool) -> Result<i64> {
    let host = host_window(parent, w, h)?;
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let live = Arc::new(Mutex::new(Live::default()));
    let here = Remote { host: host.0 as isize, thread: unsafe { GetCurrentThreadId() }, live: live.clone(), jobs: Default::default() };
    if let Ok(mut map) = remotes().lock() { map.insert(id, here); }
    let place = (0, 0, w, h, parent.is_none());
    VIEWS.with(|v| v.borrow_mut().insert(id, View { host, parent: parent.unwrap_or_default(), controller: None, web: None, waiting: None, place, inspect: false, live }));
    let ready = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |code, env| {
        let begun = code.and_then(|_| env.ok_or_else(|| E_POINTER.into())).and_then(|env: ICoreWebView2Environment| {
            let made = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |code, controller| {
                let done = code.and_then(|_| controller.ok_or_else(|| E_POINTER.into())).and_then(|c| begin(id, c, dark));
                if done.is_err() { failed(id); }
                Ok(())
            }));
            unsafe { env.CreateCoreWebView2Controller(host, &made) }
        });
        if begun.is_err() { failed(id); }
        Ok(())
    }));
    let folder = HSTRING::from(crate::config::dir().join("cache").join("webview2").as_os_str());
    let asked = unsafe { CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &folder, None, &ready) };
    if let Err(e) = asked {
        destroy(id);
        return Err(e);
    }
    Ok(id)
}

fn failed(id: i64) {
    let _ = with(id, |l| {
        l.dead = true;
        l.state.loading = false;
        l.errors += 1;
        l.console.push("[error] The page could not be opened. Update Microsoft Edge WebView2 and try again.".into());
        l.version += 1;
    });
    touch();
}

fn begin(id: i64, controller: ICoreWebView2Controller, dark: bool) -> Result<()> {
    let Some(live) = view(id, |v| v.live.clone()) else {
        // Closed before it was ready.
        return unsafe { controller.Close() };
    };
    unsafe {
        if let Ok(c) = controller.cast::<ICoreWebView2Controller2>() {
            let (r, g, b) = if dark { (20, 20, 23) } else { (255, 255, 255) };
            let _ = c.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: r, G: g, B: b });
        }
        let web = controller.CoreWebView2()?;
        let settings = web.Settings()?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        let mut token = 0;

        let l = live.clone();
        web.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut raw = PWSTR::null();
            args.WebMessageAsJson(&mut raw)?;
            let said: Value = serde_json::from_str(&take_pwstr(raw)).unwrap_or_default();
            changed(&l, |l| heard(l, &said));
            Ok(())
        })), &mut token)?;

        let l = live.clone();
        web.add_NavigationStarting(&NavigationStartingEventHandler::create(Box::new(move |_, _| {
            changed(&l, |l| l.state.loading = true);
            Ok(())
        })), &mut token)?;

        let l = live.clone();
        web.add_NavigationCompleted(&NavigationCompletedEventHandler::create(Box::new(move |_, _| {
            changed(&l, |l| l.state.loading = false);
            if let Some(web) = web_if_inspecting(id) { ask(&web, "window.__vouySetInspect(true)", |_| {}); }
            Ok(())
        })), &mut token)?;

        let l = live.clone();
        web.add_SourceChanged(&SourceChangedEventHandler::create(Box::new(move |web, _| {
            let Some(web) = web else { return Ok(()) };
            let mut url = PWSTR::null();
            web.Source(&mut url)?;
            let url = take_pwstr(url);
            changed(&l, |l| if url != "about:blank" { l.state.url = url });
            Ok(())
        })), &mut token)?;

        let l = live.clone();
        web.add_HistoryChanged(&HistoryChangedEventHandler::create(Box::new(move |web, _| {
            let Some(web) = web else { return Ok(()) };
            let (mut back, mut forward) = (BOOL(0), BOOL(0));
            web.CanGoBack(&mut back)?;
            web.CanGoForward(&mut forward)?;
            changed(&l, |l| (l.state.can_back, l.state.can_forward) = (back.as_bool(), forward.as_bool()));
            Ok(())
        })), &mut token)?;

        // A link to a new window opens here.
        web.add_NewWindowRequested(&NewWindowRequestedEventHandler::create(Box::new(move |web, args| {
            let (Some(web), Some(args)) = (web, args) else { return Ok(()) };
            let mut url = PWSTR::null();
            args.Uri(&mut url)?;
            args.SetHandled(true)?;
            let url = take_pwstr(url);
            if url.starts_with("http://") || url.starts_with("https://") { web.Navigate(&HSTRING::from(url))?; }
            Ok(())
        })), &mut token)?;

        let first = web.clone();
        let added = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |_, _| {
            // The first page loads once it can be listened to.
            if let Some(Some(url)) = view(id, |v| { v.web = Some(first.clone()); v.waiting.take() }) {
                let _ = first.Navigate(&HSTRING::from(url));
            }
            Ok(())
        }));
        if view(id, |v| v.controller = Some(controller.clone())).is_none() { return controller.Close(); }
        web.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(PAGE), &added)?;
    }
    settle(id);
    Ok(())
}

fn web_if_inspecting(id: i64) -> Option<ICoreWebView2> {
    view(id, |v| v.web.clone().filter(|_| v.inspect)).flatten()
}

fn heard(l: &mut Live, said: &Value) {
    if let Some(picked) = said["inspected"].as_str() {
        l.inspected = Some(picked.to_string());
        return;
    }
    let level = match said["level"].as_str() { Some("error") => "error", Some("warn") => "warn", _ => "log" };
    l.errors += usize::from(level == "error");
    l.console.push(format!("[{level}] {}", said["text"].as_str().unwrap_or_default().chars().take(500).collect::<String>()));
    if l.console.len() > 200 { l.console.drain(..40); }
}

/// Puts the page where the panel is.
fn settle(id: i64) {
    let Some((host, controller, (x, y, w, h, visible), radius)) = view(id, |v| {
        let scale = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(v.host) } as f32 / 96.;
        (v.host, v.controller.clone(), v.place, if v.parent.is_invalid() { 0. } else { RADIUS * scale })
    }) else { return };
    unsafe {
        let shown = visible && w > 1 && h > 1;
        if shown && radius > 0. {
            let round = (radius * 2.).round() as i32;
            let _ = SetWindowRgn(host, Some(CreateRoundRectRgn(0, 0, w + 1, h + 1, round, round)), true);
        }
        if radius > 0. {
            let show = if shown { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
            let _ = SetWindowPos(host, Some(HWND_TOP), x, y, w.max(1), h.max(1), SWP_NOACTIVATE | show);
        }
        if let Some(c) = controller {
            let _ = c.SetBounds(RECT { left: 0, top: 0, right: w.max(1), bottom: h.max(1) });
            let _ = c.SetIsVisible(shown);
        }
    }
}

fn hwnd_of(window: &Window) -> Option<HWND> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as _)),
        _ => None,
    }
}

pub fn create(window: &Window) -> Option<i64> {
    if !supported() { return None; }
    let parent = hwnd_of(window)?;
    let dark = matches!(window.appearance(), gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark);
    let id = open(Some(parent), 1, 1, dark).ok()?;
    unsafe { let _ = SetWindowSubclass(parent, Some(parent_proc), FOCUS_ID, 0); }
    Some(id)
}

pub fn sync_frame(id: i64, window: Option<&Window>, bounds: Option<Bounds<Pixels>>, visible: bool) {
    let scale = window.map_or(1., |w| w.scale_factor());
    let moved = view(id, |v| {
        let mut next = v.place;
        if let Some(b) = bounds {
            let px = |n: Pixels| (f32::from(n) * scale).round() as i32;
            let (x, y) = (px(b.origin.x), px(b.origin.y));
            next = (x, y, px(b.origin.x + b.size.width) - x, px(b.origin.y + b.size.height) - y, visible);
        }
        next.4 = visible;
        let hid = v.place.4 && !visible;
        (v.place != next).then(|| { v.place = next; (hid, v.parent) })
    }).flatten();
    if let Some((hid, parent)) = moved {
        settle(id);
        if hid && !parent.is_invalid() { unsafe { let _ = SetFocus(Some(parent)); } }
    }
}

pub fn load(id: i64, url: &str) {
    let url = url.to_string();
    run(id, move || {
        let ready = view(id, |v| {
            if v.web.is_none() { v.waiting = Some(url.clone()); }
            v.web.clone()
        }).flatten();
        if let Some(web) = ready { unsafe { let _ = web.Navigate(&HSTRING::from(url)); } }
    });
}

pub fn reload(id: i64) { run(id, move || if let Some(w) = web(id) { unsafe { let _ = w.Reload(); } }); }
pub fn back(id: i64) { run(id, move || if let Some(w) = web(id) { unsafe { let _ = w.GoBack(); } }); }
pub fn forward(id: i64) { run(id, move || if let Some(w) = web(id) { unsafe { let _ = w.GoForward(); } }); }
pub fn state(id: i64) -> PreviewState { with(id, |l| l.state.clone()).unwrap_or_default() }
pub fn console_logs(id: i64) -> Vec<String> { with(id, |l| l.console.clone()).unwrap_or_default() }
pub fn console_clear(id: i64) { with(id, |l| { l.console.clear(); l.errors = 0; }); }
pub fn error_count(id: i64) -> usize { with(id, |l| l.errors).unwrap_or(0) }
pub fn take_inspected(id: i64) -> Option<String> { with(id, |l| l.inspected.take()).flatten() }
pub fn frame_version(id: i64) -> u64 { with(id, |l| l.version).unwrap_or(0) }

pub fn set_inspect(id: i64, enabled: bool) {
    run(id, move || {
        view(id, |v| v.inspect = enabled);
        if let Some(w) = web(id) { ask(&w, &format!("window.__vouySetInspect({enabled})"), |_| {}); }
    });
}

pub fn destroy(id: i64) {
    run(id, move || {
        let Some(v) = VIEWS.with(|v| v.try_borrow_mut().ok().and_then(|mut m| m.remove(&id))) else { return };
        unsafe {
            if let Some(c) = v.controller { let _ = c.Close(); }
            let _ = DestroyWindow(v.host);
        }
        if let Ok(mut map) = remotes().lock() { map.remove(&id); }
    });
}

/// Runs a script. A script that answers with text answers with that text.
fn ask(web: &ICoreWebView2, script: &str, then: impl FnOnce(String) + 'static) {
    let done = ExecuteScriptCompletedHandler::create(Box::new(move |_, raw: String| {
        then(serde_json::from_str::<Value>(&raw).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default());
        Ok(())
    }));
    unsafe { let _ = web.ExecuteScript(&HSTRING::from(script), &done); }
}

fn capture(web: &ICoreWebView2, path: &Path, then: impl FnOnce(bool) + 'static) -> Result<()> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    unsafe {
        let file = SHCreateStreamOnFileEx(&HSTRING::from(path.as_os_str()), (STGM_CREATE | STGM_WRITE).0, 0x80, true, None)?;
        let keep = file.clone();
        let done = CapturePreviewCompletedHandler::create(Box::new(move |code| {
            drop(keep);
            then(code.is_ok());
            Ok(())
        }));
        web.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &file, &done)
    }
}

/// Asks the page's thread and waits for the answer. That thread itself cannot
/// wait, so it gets none.
fn wait_for<R: Send + 'static>(id: i64, limit: Duration, job: impl FnOnce(ICoreWebView2, mpsc::Sender<R>) + Send + 'static) -> Option<R> {
    if unsafe { GetCurrentThreadId() } == remote(id)?.thread { return None; }
    let (tx, rx) = mpsc::channel();
    run(id, move || if let Some(w) = web(id) { job(w, tx) });
    rx.recv_timeout(limit).ok()
}

pub fn snapshot(id: i64, path: &Path) -> bool {
    let path = path.to_path_buf();
    wait_for(id, Duration::from_secs(4), move |web, tx| {
        let _ = capture(&web, &path, move |ok| { let _ = tx.send(ok); });
    }).unwrap_or(false)
}

pub fn dom_summary(id: i64) -> String {
    wait_for(id, Duration::from_secs(2), |web, tx| ask(&web, DOM, move |text| { let _ = tx.send(text); })).unwrap_or_default()
}

/// Opens a page out of sight on a thread of its own, and says how it looks at
/// one size.
pub fn audit_viewport(url: &str, width: u32, height: u32, wait_ms: u32, out_png: &Path) -> Option<String> {
    if !supported() { return None; }
    let (url, png) = (url.to_string(), out_png.to_path_buf());
    std::thread::spawn(move || unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let report = audit(&url, width as i32, height as i32, wait_ms, &png);
        CoUninitialize();
        report
    }).join().ok().flatten()
}

fn audit(url: &str, w: i32, h: i32, wait_ms: u32, png: &Path) -> Option<String> {
    let id = open(None, w, h, false).ok()?;
    load(id, url);
    let end = Instant::now() + Duration::from_millis(10_000 + u64::from(wait_ms));
    let live = remote(id)?.live;
    let done = |live: &Mutex<Live>| live.lock().map(|l| l.dead || (!l.state.loading && !l.state.url.is_empty())).unwrap_or(true);
    let report = (|| {
        pump(end, || done(&live).then_some(()))?;
        let settled = Instant::now() + Duration::from_millis(u64::from(wait_ms));
        pump(end, || (Instant::now() >= settled).then_some(()))?;
        let web = web(id)?;
        let (tx, rx) = mpsc::channel();
        ask(&web, AUDIT, move |text| { let _ = tx.send(text); });
        let mut report: Value = serde_json::from_str(&pump(end, || rx.try_recv().ok())?).ok()?;
        let (tx, rx) = mpsc::channel();
        let shot = capture(&web, png, move |ok| { let _ = tx.send(ok); }).and_then(|_| pump(end, || rx.try_recv().ok()).ok_or_else(|| E_FAIL.into()));
        let errors: Vec<String> = live.lock().ok()?.console.iter().filter_map(|l| l.strip_prefix("[error] ").map(str::to_string)).take(20).collect();
        report["width"] = json!(w);
        report["height"] = json!(h);
        report["consoleErrorCount"] = json!(errors.len());
        report["consoleErrors"] = json!(errors);
        report["snapshotOk"] = json!(shot.unwrap_or(false));
        Some(report.to_string())
    })();
    destroy(id);
    report
}

/// Handles this thread's messages until `ready` has an answer or time is up.
fn pump<R>(end: Instant, mut ready: impl FnMut() -> Option<R>) -> Option<R> {
    loop {
        if let Some(found) = ready() { return Some(found); }
        if Instant::now() >= end { return None; }
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            MsgWaitForMultipleObjects(None, false, 15, QS_ALLINPUT);
        }
    }
}

pub use super::quiet::*;
pub fn screen_capture_allowed() -> bool { false }
pub fn request_screen_capture() -> bool { false }
