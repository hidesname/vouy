use serde_json::{Value, json};
use std::process::{Command, Stdio};

#[cfg(target_os = "linux")]
mod linux_runtime {
    use serde_json::{Value, json};
    use std::io::{BufRead, BufReader, Write};
    use std::path::PathBuf;
    use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
    use std::sync::{Mutex, OnceLock};

    const OVERLAY_PY: &str = include_str!("cu_overlay.py");
    const DAEMON_PY: &str = include_str!("cu_linux_daemon.py");

    struct OverlayProc {
        child: Child,
        stdin: ChildStdin,
    }

    struct DaemonProc {
        child: Child,
        stdin: ChildStdin,
        stdout: BufReader<ChildStdout>,
    }

    static OVERLAY: OnceLock<Mutex<Option<OverlayProc>>> = OnceLock::new();
    static DAEMON: OnceLock<Mutex<Option<DaemonProc>>> = OnceLock::new();

    fn ensure_script(name: &str, content: &str) -> Result<PathBuf, String> {
        let dir = crate::config::dir().join("cache");
        std::fs::create_dir_all(&dir).map_err(|e| format!("create cache dir: {e}"))?;
        let path = dir.join(name);
        let needs_write = match std::fs::read_to_string(&path) {
            Ok(existing) => existing != content,
            Err(_) => true,
        };
        if needs_write {
            std::fs::write(&path, content).map_err(|e| format!("write {name}: {e}"))?;
        }
        Ok(path)
    }

    fn spawn_overlay() -> Option<OverlayProc> {
        let script = ensure_script("cu_overlay.py", OVERLAY_PY).ok()?;
        let mut child = Command::new("python3")
            .arg(&script)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdin = child.stdin.take()?;
        Some(OverlayProc { child, stdin })
    }

    pub fn send_overlay(cmd: &Value) {
        let lock = OVERLAY.get_or_init(|| Mutex::new(None));
        let Ok(mut guard) = lock.lock() else { return };
        let mut line = match serde_json::to_vec(cmd) {
            Ok(b) => b,
            Err(_) => return,
        };
        line.push(b'\n');

        for attempt in 0..2 {
            if let Some(proc) = guard.as_mut() {
                if proc.stdin.write_all(&line).is_ok() && proc.stdin.flush().is_ok() {
                    return;
                }
                let _ = proc.child.kill();
                let _ = proc.child.wait();
                *guard = None;
            }
            if attempt == 0 {
                let op = cmd["op"].as_str().unwrap_or("");
                if op == "hide" || op == "quit" {
                    return;
                }
                *guard = spawn_overlay();
            }
        }
    }

    pub fn hide_overlay() {
        send_overlay(&json!({"op": "hide"}));
    }

    /// Takes the overlay off the screen while a picture is taken. Starts nothing.
    pub fn capturing(on: bool) {
        let shown = OVERLAY.get_or_init(|| Mutex::new(None)).lock().is_ok_and(|g| g.is_some());
        if shown {
            send_overlay(&json!({"op": "capturing", "on": on}));
        }
    }

    pub fn shutdown_overlay() {
        let lock = OVERLAY.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = lock.lock()
            && let Some(mut proc) = guard.take()
        {
            let _ = proc.stdin.write_all(b"{\"op\":\"quit\"}\n");
            let _ = proc.stdin.flush();
            let _ = proc.child.kill();
            let _ = proc.child.wait();
        }
    }

    fn spawn_daemon() -> Result<DaemonProc, String> {
        let script = ensure_script("cu_linux_daemon.py", DAEMON_PY)?;
        let mut child = Command::new("python3")
            .arg(&script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to start Linux computer-use daemon: {e}"))?;
        let stdin = child.stdin.take().ok_or("daemon missing stdin")?;
        let stdout = child.stdout.take().ok_or("daemon missing stdout")?;
        Ok(DaemonProc { child, stdin, stdout: BufReader::new(stdout) })
    }

    pub fn call_daemon(req: &Value) -> Result<Value, String> {
        let lock = DAEMON.get_or_init(|| Mutex::new(None));
        let mut guard = lock.lock().map_err(|_| "daemon lock poisoned".to_string())?;
        let mut payload = serde_json::to_vec(req).map_err(|e| e.to_string())?;
        payload.push(b'\n');

        let mut last_err = String::from("Linux computer-use daemon did not respond");
        for _attempt in 0..2 {
            if guard.is_none() {
                *guard = Some(spawn_daemon()?);
            }
            if let Some(proc) = guard.as_mut() {
                if proc.stdin.write_all(&payload).is_ok() && proc.stdin.flush().is_ok() {
                    let mut line = String::new();
                    match proc.stdout.read_line(&mut line) {
                        Ok(n) if n > 0 => {
                            if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                                return Ok(v);
                            }
                            last_err = format!("Invalid JSON from daemon: {}", line.trim());
                        }
                        Ok(_) => {
                            last_err = "Linux computer-use daemon exited unexpectedly".into();
                        }
                        Err(e) => {
                            last_err = format!("Daemon read error: {e}");
                        }
                    }
                } else {
                    last_err = "Daemon write failed".into();
                }
                let _ = proc.child.kill();
                let _ = proc.child.wait();
                *guard = None;
            }
        }
        Err(last_err)
    }

    pub fn shutdown_daemon() {
        let lock = DAEMON.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = lock.lock()
            && let Some(mut proc) = guard.take()
        {
            let _ = proc.child.kill();
            let _ = proc.child.wait();
        }
    }

    pub fn overlay_payload_for(action: &str, input: &Value) -> Option<Value> {
        let mut cmd = match action {
            "hide_overlay" => return Some(json!({"op": "hide"})),
            "pill" => {
                let text = input["text"].as_str().unwrap_or("Working...");
                let mut v = json!({"op": "pill", "text": text, "status": "Vouy"});
                if let Some(ttl) = input["ttl"].as_f64() {
                    v["ttl"] = json!(ttl);
                }
                return Some(v);
            }
            "callout" | "highlight" | "point" => {
                let text = input["text"].as_str().unwrap_or("Look here");
                let mut v = json!({"op": action, "text": text, "status": "Showing"});
                if let (Some(x), Some(y)) = (input["x"].as_f64(), input["y"].as_f64()) {
                    v["x"] = json!(x);
                    v["y"] = json!(y);
                }
                if let Some(w) = input["w"].as_f64().or_else(|| input["width"].as_f64()) {
                    v["w"] = json!(w);
                }
                if let Some(h) = input["h"].as_f64().or_else(|| input["height"].as_f64()) {
                    v["h"] = json!(h);
                }
                if let Some(ttl) = input["ttl"].as_f64() {
                    v["ttl"] = json!(ttl);
                }
                return Some(v);
            }
            "click" => json!({"op": "click", "status": "Clicking"}),
            "double_click" => json!({"op": "double_click", "status": "Double-click"}),
            "right_click" => json!({"op": "right_click", "status": "Right-click"}),
            "middle_click" => json!({"op": "middle_click", "status": "Middle-click"}),
            "move" => json!({"op": "move", "status": "Moving"}),
            "drag" => {
                let mut v = json!({"op": "drag", "status": "Dragging"});
                if let (Some(tx), Some(ty)) = (input["to_x"].as_f64(), input["to_y"].as_f64()) {
                    v["to_x"] = json!(tx);
                    v["to_y"] = json!(ty);
                }
                v
            }
            "type" => json!({"op": "type", "status": "Typing"}),
            "key" => {
                let combo = input["combo"].as_str().or_else(|| input["text"].as_str()).unwrap_or("Key");
                let short: String = combo.chars().take(16).collect();
                json!({"op": "key", "status": format!("Key {short}")})
            }
            "scroll" => json!({"op": "scroll", "status": "Scrolling"}),
            "screenshot" => json!({"op": "screenshot", "status": "Looking"}),
            "inspect_state" | "state" | "desktop_state" => json!({"op": "read", "status": "Inspecting"}),
            "read_ui" | "read_screen" => json!({"op": "read", "status": "Reading UI"}),
            "click_text" => {
                let txt = input["text"].as_str().unwrap_or("element");
                let short: String = txt.chars().take(16).collect();
                json!({"op": "read", "status": format!("Click {short}")})
            }
            "list_windows" | "list_apps" => json!({"op": "read", "status": "Scanning apps"}),
            "focus_window" | "window_action" => {
                let target = input["app"].as_str().or_else(|| input["title"].as_str()).unwrap_or("window");
                let short: String = target.chars().take(16).collect();
                json!({"op": "focus", "status": format!("Focus {short}")})
            }
            "open_app" => {
                let app = input["app"].as_str().unwrap_or("app");
                let short: String = app.chars().take(16).collect();
                json!({"op": "open_app", "status": format!("Open {short}")})
            }
            "open_url" => json!({"op": "browser", "status": "Opening URL"}),
            "browser" => {
                let b = input["browser"].as_str().filter(|s| !s.is_empty()).unwrap_or("Browser");
                let act = input["browser_action"].as_str().unwrap_or("control");
                let short: String = format!("{b} {act}").chars().take(20).collect();
                json!({"op": "browser", "status": short})
            }
            "clipboard_get" | "clipboard_set" => json!({"op": "show", "status": "Clipboard"}),
            "wait" => json!({"op": "show", "status": "Waiting"}),
            _ => json!({"op": "show", "status": "Vouy"}),
        };
        if let Some(obj) = cmd.as_object_mut() {
            if let (Some(x), Some(y)) = (input["x"].as_f64(), input["y"].as_f64()) {
                obj.insert("x".into(), json!(x));
                obj.insert("y".into(), json!(y));
            }
            obj.insert("timeout".into(), json!(12.0));
        }
        Some(cmd)
    }
}

#[cfg(target_os = "windows")]
mod windows_runtime {
    use serde_json::{Value, json};
    use std::io::{BufRead, BufReader, Write};
    use std::path::PathBuf;
    use std::process::{Child, ChildStdin, ChildStdout, Stdio};
    use std::sync::{Mutex, OnceLock};

    const DAEMON_PS1: &str = include_str!("cu_windows_daemon.ps1");

    struct WinDaemonProc {
        child: Child,
        stdin: ChildStdin,
        stdout: BufReader<ChildStdout>,
    }

    static WIN_DAEMON: OnceLock<Mutex<Option<WinDaemonProc>>> = OnceLock::new();

    fn ensure_script() -> Result<PathBuf, String> {
        let dir = crate::config::dir().join("cache");
        std::fs::create_dir_all(&dir).map_err(|e| format!("create cache dir: {e}"))?;
        let path = dir.join("cu_windows_daemon.ps1");
        let needs_write = match std::fs::read_to_string(&path) {
            Ok(existing) => existing != DAEMON_PS1,
            Err(_) => true,
        };
        if needs_write {
            std::fs::write(&path, DAEMON_PS1).map_err(|e| format!("write cu_windows_daemon.ps1: {e}"))?;
        }
        Ok(path)
    }

    fn spawn_daemon() -> Result<WinDaemonProc, String> {
        let script = ensure_script()?;
        let mut child = crate::engine::silent_cmd("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                &script.to_string_lossy(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to start Windows computer-use daemon: {e}"))?;
        let stdin = child.stdin.take().ok_or("windows daemon missing stdin")?;
        let stdout = child.stdout.take().ok_or("windows daemon missing stdout")?;
        Ok(WinDaemonProc { child, stdin, stdout: BufReader::new(stdout) })
    }

    pub fn call_daemon(req: &Value) -> Result<Value, String> {
        let lock = WIN_DAEMON.get_or_init(|| Mutex::new(None));
        let mut guard = lock.lock().map_err(|_| "windows daemon lock poisoned".to_string())?;
        let mut payload = serde_json::to_vec(req).map_err(|e| e.to_string())?;
        payload.push(b'\n');

        let mut last_err = String::from("Windows computer-use daemon did not respond");
        for _attempt in 0..2 {
            if guard.is_none() {
                *guard = Some(spawn_daemon()?);
            }
            if let Some(proc) = guard.as_mut() {
                if proc.stdin.write_all(&payload).is_ok() && proc.stdin.flush().is_ok() {
                    let mut line = String::new();
                    match proc.stdout.read_line(&mut line) {
                        Ok(n) if n > 0 => {
                            if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                                return Ok(v);
                            }
                            last_err = format!("Invalid JSON from Windows daemon: {}", line.trim());
                        }
                        Ok(_) => last_err = "Windows computer-use daemon exited unexpectedly".into(),
                        Err(e) => last_err = format!("Windows daemon read error: {e}"),
                    }
                } else {
                    last_err = "Windows daemon write failed".into();
                }
                let _ = proc.child.kill();
                let _ = proc.child.wait();
                *guard = None;
            }
        }
        Err(last_err)
    }

    pub fn hide_overlay() {
        let lock = WIN_DAEMON.get_or_init(|| Mutex::new(None));
        if let Ok(guard) = lock.lock()
            && guard.is_none()
        {
            return;
        }
        let _ = call_daemon(&json!({"action": "hide_overlay"}));
    }

    pub fn shutdown_daemon() {
        let lock = WIN_DAEMON.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = lock.lock()
            && let Some(mut proc) = guard.take()
        {
            let _ = proc.child.kill();
            let _ = proc.child.wait();
        }
    }
}

pub fn hide_overlay() {
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let _ = crate::desktop::call(json!({}), "hide_overlay");
    #[cfg(target_os = "linux")]
    linux_runtime::hide_overlay();
    #[cfg(target_os = "windows")]
    windows_runtime::hide_overlay();
    #[cfg(target_os = "macos")]
    crate::preview::glide_clear_annotations();
}

pub fn shutdown() {
    #[cfg(target_os = "linux")]
    {
        linux_runtime::shutdown_overlay();
        linux_runtime::shutdown_daemon();
    }
    #[cfg(target_os = "windows")]
    windows_runtime::shutdown_daemon();
    #[cfg(target_os = "macos")]
    {
        crate::preview::glide_clear_annotations();
        crate::preview::glide_hud_hide();
    }
}

#[cfg(target_os = "linux")]
pub fn take_linux_screenshot(path: &std::path::Path) -> Result<(), String> {
    let attempts: &[(&str, Vec<String>)] = &[
        ("spectacle", vec!["-b".into(), "-n".into(), "-f".into(), "-o".into(), path.to_string_lossy().into_owned()]),
        ("grim", vec![path.to_string_lossy().into_owned()]),
        ("gnome-screenshot", vec!["-f".into(), path.to_string_lossy().into_owned()]),
        ("scrot", vec![path.to_string_lossy().into_owned()]),
        ("import", vec!["-window".into(), "root".into(), path.to_string_lossy().into_owned()]),
    ];
    for (bin, args) in attempts {
        if let Ok(st) = Command::new(bin)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            && st.success()
            && path.is_file()
        {
            return Ok(());
        }
    }
    Err("No Linux screenshot tool succeeded (tried spectacle, grim, gnome-screenshot, scrot, import).".into())
}

#[cfg(target_os = "linux")]
fn open_linux_app(name: &str) -> Result<(), String> {
    let clean = name.trim();
    if clean.is_empty() {
        return Err("Missing app name".into());
    }
    let lower = clean.to_lowercase();
    let desktop_id = if lower.ends_with(".desktop") { lower.clone() } else { format!("{lower}.desktop") };
    if Command::new("gtk-launch")
        .arg(&desktop_id)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
    {
        return Ok(());
    }
    if Command::new("setsid")
        .arg(&lower)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
    {
        return Ok(());
    }
    Command::new("xdg-open")
        .arg(clean)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not open {clean}: {e}"))
}

#[cfg(target_os = "linux")]
fn parse_resolution_from_text(text: &str) -> Option<(i32, i32)> {
    for tok in text.split_whitespace() {
        if let Some((w, h)) = tok.split_once('x')
            && let (Ok(wi), Ok(hi)) = (
                w.trim_matches(|c: char| !c.is_ascii_digit()).parse::<i32>(),
                h.split(['@', '+', '*']).next().unwrap_or("").trim_matches(|c: char| !c.is_ascii_digit()).parse::<i32>(),
            )
            && wi >= 640
            && hi >= 480
        {
            return Some((wi, hi));
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn list_linux_gui_apps_fallback() -> Result<Vec<String>, String> {
    if let Ok(out) = Command::new("hyprctl").args(["clients", "-j"]).output()
        && out.status.success()
        && let Ok(arr) = serde_json::from_slice::<Vec<Value>>(&out.stdout)
    {
        let mut apps: Vec<String> = arr
            .into_iter()
            .filter_map(|w| {
                let class = w["class"].as_str().unwrap_or("").trim();
                let title = w["title"].as_str().unwrap_or("").trim();
                if class.is_empty() && title.is_empty() {
                    None
                } else if title.is_empty() {
                    Some(class.to_string())
                } else {
                    Some(format!("{class}: {title}"))
                }
            })
            .collect();
        if !apps.is_empty() {
            apps.sort();
            apps.dedup();
            return Ok(apps);
        }
    }
    if let Ok(out) = Command::new("wmctrl").arg("-l").output()
        && out.status.success()
    {
        let mut wins: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| {
                let parts: Vec<&str> = line.splitn(4, char::is_whitespace).collect();
                parts.get(3).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
            })
            .collect();
        if !wins.is_empty() {
            wins.sort();
            wins.dedup();
            return Ok(wins);
        }
    }
    match Command::new("ps").args(["-u", &std::env::var("USER").unwrap_or_default(), "-o", "comm="]).output() {
        Ok(out) if out.status.success() => {
            let mut apps: Vec<String> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.starts_with("systemd") && !s.starts_with("dbus") && !s.starts_with("gvfs") && !s.starts_with("xdg-"))
                .map(str::to_string)
                .collect();
            apps.sort();
            apps.dedup();
            apps.truncate(60);
            Ok(apps)
        }
        Ok(out) => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(target_os = "linux")]
fn run_linux_single(action: &str, input: &Value) -> Value {
    if action == "hide_overlay" {
        linux_runtime::hide_overlay();
        return json!({"ok": true});
    }

    if let Some(mut ov) = linux_runtime::overlay_payload_for(action, input) {
        if let Some(label) = doing(action, input) {
            ov["status"] = json!(label);
        }
        linux_runtime::send_overlay(&ov);
    }

    if matches!(action, "pill" | "callout" | "highlight" | "point") {
        return json!({"ok": true, "shown": action});
    }

    let mut req = input.clone();
    if !req.is_object() {
        req = json!({});
    }
    if let Some(obj) = req.as_object_mut() {
        obj.insert("action".into(), json!(action));
    }

    let answer = if action == "screenshot" { without_overlay(|| linux_runtime::call_daemon(&req)) } else { linux_runtime::call_daemon(&req) };
    match answer {
        Ok(res) => {
            if res["ok"].as_bool() == Some(true) {
                if action == "click_text"
                    && let (Some(x), Some(y)) = (res["x"].as_f64(), res["y"].as_f64())
                {
                    let label = res["clicked"]["name"].as_str().unwrap_or("Clicked");
                    linux_runtime::send_overlay(&json!({
                        "op": "click",
                        "x": x,
                        "y": y,
                        "status": crate::tf!("Clicking {what}", what = brief(label)),
                        "timeout": 12.0,
                    }));
                } else if action == "drag"
                    && let (Some(tx), Some(ty)) = (input["to_x"].as_f64(), input["to_y"].as_f64())
                {
                    linux_runtime::send_overlay(&json!({
                        "op": "move",
                        "x": tx,
                        "y": ty,
                        "status": crate::i18n::tr("Dragging"),
                        "timeout": 12.0,
                    }));
                }
            }
            res
        }
        Err(daemon_err) => match action {
            "list_apps" | "list_windows" | "inspect_state" | "state" | "desktop_state" => match list_linux_gui_apps_fallback() {
                Ok(apps) => json!({"ok": true, "apps": apps, "note": daemon_err}),
                Err(e) => json!({"ok": false, "error": e}),
            },
            "screenshot" => {
                let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                let dir = crate::config::dir().join("cache/screen");
                let _ = std::fs::create_dir_all(&dir);
                let path = dir.join(format!("screen-{ts}.png"));
                match without_overlay(|| take_linux_screenshot(&path)) {
                    Ok(()) => json!({"ok": true, "path": path.to_string_lossy()}),
                    Err(e) => json!({"ok": false, "error": e}),
                }
            }
            "open_app" => {
                let name = input["app"].as_str().unwrap_or("").trim();
                match open_linux_app(name) {
                    Ok(()) => json!({"ok": true, "opened": name}),
                    Err(e) => json!({"ok": false, "error": e}),
                }
            }
            _ => json!({"ok": false, "error": daemon_err}),
        },
    }
}

#[cfg(target_os = "windows")]
fn run_windows_single(action: &str, input: &Value) -> Value {
    let mut req = input.clone();
    if !req.is_object() {
        req = json!({});
    }
    if let Some(obj) = req.as_object_mut() {
        obj.insert("action".into(), json!(action));
        obj.insert("label".into(), json!(doing(action, input)));
    }
    let answer = if action == "screenshot" { without_overlay(|| windows_runtime::call_daemon(&req)) } else { windows_runtime::call_daemon(&req) };
    match answer {
        Ok(res) => res,
        Err(e) => json!({"ok": false, "error": e}),
    }
}

#[cfg(target_os = "macos")]
fn run_macos_osascript(script: &str) -> Result<String, String> {
    match Command::new("osascript").args(["-e", script]).output() {
        Ok(out) if out.status.success() => Ok(String::from_utf8_lossy(&out.stdout).trim().to_string()),
        Ok(out) => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(target_os = "macos")]
fn macos_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(target_os = "macos")]
fn run_macos_single(action: &str, input: &Value) -> Value {
    match action {
        "hide_overlay" => {
            hide_overlay();
            json!({"ok": true})
        }
        "pill" => {
            let text = input["text"].as_str().unwrap_or("Vouy is working...");
            crate::preview::glide_exec_action(&json!({"op": "activity", "label": brief(text)}).to_string());
            json!({"ok": true, "shown": "pill"})
        }
        "callout" | "highlight" | "point" => {
            let x = input["x"].as_f64().unwrap_or(0.5);
            let y = input["y"].as_f64().unwrap_or(0.5);
            let w = input["w"].as_f64().or_else(|| input["width"].as_f64()).unwrap_or(0.0);
            let h = input["h"].as_f64().or_else(|| input["height"].as_f64()).unwrap_or(0.0);
            let label = input["text"].as_str().unwrap_or("Look here");
            let kind = if w > 0.0 && h > 0.0 { "box" } else { "circle" };
            let ptr = json!({"op": "pointer", "x": x, "y": y, "label": ""});
            let _ = crate::preview::glide_exec_action(&ptr.to_string());
            let ann = json!({"op": "annotate", "kind": kind, "x": x, "y": y, "w": w, "h": h, "text": label});
            let ok = crate::preview::glide_exec_action(&ann.to_string());
            json!({"ok": ok, "shown": action})
        }
        "wait" => {
            let ms = input["ms"].as_u64().unwrap_or(300).clamp(10, 10000);
            std::thread::sleep(std::time::Duration::from_millis(ms));
            json!({"ok": true, "waited_ms": ms})
        }
        "inspect_state" | "state" | "desktop_state" => {
            let script = r#"
tell application "System Events"
  set frontApp to name of first application process whose frontmost is true
  set frontWin to ""
  try
    set frontWin to name of front window of first application process whose frontmost is true
  end try
  set appNames to name of every application process whose background only is false
  return frontApp & "|||" & frontWin & "|||" & (appNames as string)
end tell"#;
            match run_macos_osascript(script) {
                Ok(out) => {
                    let parts: Vec<&str> = out.splitn(3, "|||").collect();
                    let active_app = parts.first().copied().unwrap_or("");
                    let active_title = parts.get(1).copied().unwrap_or("");
                    let apps: Vec<&str> = parts.get(2).copied().unwrap_or("").split(", ").filter(|s| !s.is_empty()).collect();
                    json!({
                        "ok": true,
                        "active_window": {"app": active_app, "title": active_title, "active": true},
                        "apps": apps
                    })
                }
                Err(e) => json!({"ok": false, "error": e}),
            }
        }
        "list_apps" | "list_windows" => {
            let script = r#"tell application "System Events" to get name of every application process whose background only is false"#;
            match run_macos_osascript(script) {
                Ok(out) => {
                    let apps: Vec<&str> = out.split(", ").filter(|s| !s.is_empty()).collect();
                    json!({"ok": true, "apps": apps})
                }
                Err(e) => json!({"ok": false, "error": e}),
            }
        }
        "focus_window" | "window_action" => {
            let target = input["app"].as_str().or_else(|| input["title"].as_str()).unwrap_or("").trim();
            if target.is_empty() {
                return json!({"ok": false, "error": "Missing app/title"});
            }
            let esc = macos_escape(target);
            let op = input["window_op"].as_str().unwrap_or("focus");
            let script = match op {
                "close" => format!(r#"tell application "{esc}" to close front window"#),
                "minimize" => format!(r#"tell application "{esc}" to set miniaturized of front window to true"#),
                _ => format!(r#"tell application "{esc}" to activate"#),
            };
            match run_macos_osascript(&script) {
                Ok(_) => json!({"ok": true, "app": target, "window_op": op}),
                Err(e) => json!({"ok": false, "error": e}),
            }
        }
        "screenshot" => {
            let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
            let dir = crate::config::dir().join("cache/screen");
            let _ = std::fs::create_dir_all(&dir);
            let path = dir.join(format!("screen-{ts}.jpg"));
            let max_w = input["max_width"].as_u64().unwrap_or(1280).clamp(640, 2560);
            match without_overlay(|| Command::new("screencapture").args(["-x", "-t", "jpg"]).arg(&path).status()) {
                Ok(st) if st.success() => {
                    let _ = Command::new("sips").args(["--resampleWidth", &max_w.to_string()]).arg(&path).stdout(Stdio::null()).stderr(Stdio::null()).status();
                    json!({"ok": true, "path": path.to_string_lossy()})
                }
                Ok(st) => json!({"ok": false, "error": format!("screencapture exited with {st}")}),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            }
        }
        "open_app" => {
            let name = input["app"].as_str().unwrap_or("").trim();
            if name.is_empty() {
                return json!({"ok": false, "error": "Missing app name"});
            }
            match Command::new("open").args(["-a", name]).status() {
                Ok(st) if st.success() => json!({"ok": true, "opened": name}),
                Ok(st) => json!({"ok": false, "error": format!("open exited with {st}")}),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            }
        }
        "clipboard_get" => match Command::new("pbpaste").output() {
            Ok(out) if out.status.success() => json!({"ok": true, "text": String::from_utf8_lossy(&out.stdout)}),
            Ok(out) => json!({"ok": false, "error": String::from_utf8_lossy(&out.stderr).trim()}),
            Err(e) => json!({"ok": false, "error": e.to_string()}),
        },
        "clipboard_set" => {
            let txt = input["text"].as_str().unwrap_or("");
            match Command::new("pbcopy").stdin(Stdio::piped()).spawn() {
                Ok(mut child) => {
                    if let Some(mut stdin) = child.stdin.take() {
                        use std::io::Write;
                        let _ = stdin.write_all(txt.as_bytes());
                    }
                    let _ = child.wait();
                    json!({"ok": true})
                }
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            }
        }
        "applescript" => {
            let script = input["script"].as_str().unwrap_or("").trim();
            if script.is_empty() {
                return json!({"ok": false, "error": "Missing script"});
            }
            match run_macos_osascript(script) {
                Ok(out) => json!({"ok": true, "output": out}),
                Err(e) => json!({"ok": false, "error": e}),
            }
        }
        _ => json!({"ok": false, "error": format!("Unknown computer_use action: {action}")}),
    }
}

#[cfg(target_os = "macos")]
fn needs_access() -> String {
    crate::i18n::tr("Allow Vouy in System Settings, Privacy & Security, Accessibility. Then try again.")
}

/// What a driver's answer means, in words the model and the person understand.
fn refused(code: &str) -> String {
    match code {
        #[cfg(target_os = "macos")]
        "NotAllowed" => needs_access(),
        #[cfg(not(target_os = "macos"))]
        "NotAllowed" => crate::i18n::tr("The system does not let Vouy control this computer."),
        "NotFound" => "that is not on the screen any more".into(),
        "BadRequest" => "that request is not complete or not valid".into(),
        // The older helper answers in words.
        words if words.contains(' ') => words.into(),
        _ => "the system did not accept that".into(),
    }
}

/// Asks the native driver, and the old helper only for what that cannot do on
/// this desktop.
fn drive(action: &str, input: &Value) -> Result<Value, String> {
    match crate::desktop::call(input.clone(), action) {
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        Err(e) if e == "Unsupported" => {
            let mut req = if input.is_object() { input.clone() } else { json!({}) };
            req["action"] = json!(action);
            #[cfg(target_os = "windows")]
            let v = windows_runtime::call_daemon(&req)?;
            #[cfg(target_os = "linux")]
            let v = linux_runtime::call_daemon(&req)?;
            if v["ok"] == true { Ok(v) } else { Err(v["error"].as_str().unwrap_or("that did not work").to_string()) }
        }
        other => other,
    }
}

fn is_web(url: &str) -> bool {
    !url.chars().any(|c| c.is_whitespace() || c.is_control()) && ["http://", "https://"].iter().any(|s| url.strip_prefix(s).is_some_and(|rest| !rest.is_empty()))
}

/// Hands the address to the system as it is. It is never typed, so no keyboard
/// layout or suggestion can change it.
fn open_url(input: &Value) -> Value {
    let url = input["url"].as_str().unwrap_or("").trim();
    if !is_web(url) {
        return json!({"ok": false, "error": "URL must start with http:// or https://"});
    }
    #[cfg(target_os = "macos")]
    if let Some(browser) = input["browser"].as_str().map(str::trim).filter(|b| !b.is_empty() && !b.starts_with('-'))
        && std::process::Command::new("open").args(["-a", browser, url]).status().is_ok_and(|s| s.success())
    {
        return json!({"ok": true, "opened": url});
    }
    match drive("open_url", &json!({"url": url})) {
        Ok(_) => json!({"ok": true, "opened": url}),
        Err(e) => json!({"ok": false, "error": refused(&e)}),
    }
}

/// Shows Vouy's pointer where the next step lands.
fn show_pointer(action: &str, input: &Value) {
    let label = doing(action, input);
    #[cfg(target_os = "macos")]
    crate::preview::glide_exec_action(&json!({"op": "pointer", "x": input["x"], "y": input["y"], "to_x": input["to_x"], "to_y": input["to_y"], "click": action.ends_with("click"), "label": label}).to_string());
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let (x, y) = if input["to_x"].is_number() { ("to_x", "to_y") } else { ("x", "y") };
        let shown = crate::desktop::call(json!({"x": input[x], "y": input[y], "text": label, "window_op": if action.ends_with("click") { "click" } else { "" }}), "pointer");
        #[cfg(target_os = "linux")]
        if shown.is_err()
            && let Some(mut ov) = linux_runtime::overlay_payload_for(action, input)
        {
            ov["status"] = json!(label);
            linux_runtime::send_overlay(&ov);
        }
        let _ = shown;
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    let _ = label;
}

/// The mouse and the keys, the same way on every system.
fn use_input(action: &str, input: &Value) -> Value {
    let mut act = if input.is_object() { input.clone() } else { json!({}) };
    for (x, y) in [("x", "y"), ("to_x", "to_y")] {
        if let (Some(px), Some(py)) = (act[x].as_f64(), act[y].as_f64()) {
            let at = crate::desktop::place(px, py);
            (act[x], act[y]) = (json!(at.0), json!(at.1));
        }
    }
    if action == "key" && act["combo"].is_null() {
        act["combo"] = input["text"].clone();
    }
    if action == "scroll" && act["dy"].is_null() {
        act["dy"] = json!(-240);
    }
    // The panel lets go of the keyboard, so nothing is typed into it.
    #[cfg(target_os = "macos")]
    crate::preview::glide_exec_action(r#"{"op":"release"}"#);
    if act["x"].is_number() {
        show_pointer(action, &act);
    }
    match drive(action, &act) {
        Ok(_) => json!({"ok": true}),
        Err(e) if action == "key" && (e == "BadRequest" || e == "NotFound") => json!({"ok": false, "error": format!("'{}' is not a key Vouy knows", act["combo"].as_str().unwrap_or_default())}),
        Err(e) => json!({"ok": false, "error": refused(&e)}),
    }
}

fn read_ui(input: &Value) -> Value {
    match glide_scene() {
        Ok(v) => {
            let max = input["max_items"].as_u64().unwrap_or(80).clamp(1, 220) as usize;
            let elements: Vec<Value> = v["elements"]
                .as_array()
                .into_iter()
                .flatten()
                .take(max)
                .map(|e| {
                    let mut one = json!({"role": e["role"].as_str().unwrap_or_default().trim_start_matches("AX"), "name": e["name"], "cx": e["cx"], "cy": e["cy"]});
                    if e["value"].as_str().is_some_and(|v| !v.is_empty()) {
                        one["value"] = e["value"].clone();
                    }
                    if e["focused"] == true {
                        one["focused"] = json!(true);
                    }
                    one
                })
                .collect();
            json!({"ok": true, "app": v["app"], "title": v["title"], "count": elements.len(), "elements": elements})
        }
        Err(e) => json!({"ok": false, "error": e}),
    }
}

fn click_text(input: &Value) -> Value {
    let needle = input["text"].as_str().unwrap_or("").trim().to_lowercase();
    if needle.is_empty() {
        return json!({"ok": false, "error": "Missing text to click"});
    }
    let list = match glide_scene() {
        Ok(v) => v["elements"].as_array().cloned().unwrap_or_default(),
        Err(e) => return json!({"ok": false, "error": e}),
    };
    let name = |e: &Value| e["name"].as_str().unwrap_or_default().to_lowercase();
    let usable = |e: &&Value| e["role"] != "AXStaticText";
    let hit = list.iter().filter(usable).find(|e| name(e) == needle).or_else(|| list.iter().filter(usable).find(|e| name(e).contains(&needle))).or_else(|| list.iter().find(|e| name(e).contains(&needle)));
    let Some(el) = hit else { return json!({"ok": false, "error": format!("Could not find UI element matching '{needle}'")}) };
    let done = use_input("click", &json!({"x": el["cx"], "y": el["cy"], "handle": el["handle"], "label": el["name"]}));
    if done["ok"] == true { json!({"ok": true, "clicked": {"role": el["role"], "name": el["name"]}, "x": el["cx"], "y": el["cy"]}) } else { done }
}

fn browser(input: &Value) -> Value {
    let op = input["browser_action"].as_str().unwrap_or("open_url");
    let url = input["url"].as_str().unwrap_or("").trim();
    let pause = || std::thread::sleep(std::time::Duration::from_millis(60));
    if op == "open_url" || (matches!(op, "address_bar" | "navigate") && !url.is_empty()) {
        // "example.com" is fine here, as it is in an address bar.
        let full = if url.contains("://") { url.to_string() } else { format!("https://{url}") };
        return open_url(&json!({"url": full, "browser": input["browser"]}));
    }
    if let Some(app) = input["browser"].as_str().map(str::trim).filter(|b| !b.is_empty()) {
        run_single("focus_window", &json!({"app": app}));
        pause();
    }
    let mac = cfg!(target_os = "macos");
    let combo = match op {
        "new_tab" => if mac { "cmd+t" } else { "ctrl+t" },
        "close_tab" => if mac { "cmd+w" } else { "ctrl+w" },
        "next_tab" => "ctrl+tab",
        "prev_tab" => "ctrl+shift+tab",
        "back" => if mac { "cmd+left" } else { "alt+left" },
        "forward" => if mac { "cmd+right" } else { "alt+right" },
        "refresh" | "reload" => if mac { "cmd+r" } else { "ctrl+r" },
        "address_bar" | "navigate" => if mac { "cmd+l" } else { "ctrl+l" },
        "find" => if mac { "cmd+f" } else { "ctrl+f" },
        "scroll_down" => return use_input("scroll", &json!({"dy": -420})),
        "scroll_up" => return use_input("scroll", &json!({"dy": 420})),
        _ => return json!({"ok": false, "error": format!("Unknown browser_action: {op}")}),
    };
    let done = use_input("key", &json!({"combo": combo}));
    if op == "find"
        && done["ok"] == true
        && let Some(text) = input["text"].as_str().filter(|t| !t.is_empty())
    {
        pause();
        use_input("type", &json!({"text": text}));
        return use_input("key", &json!({"combo": "return"}));
    }
    done
}

/// The app in front with its controls, as fast as each system can give them.
pub fn glide_scene() -> Result<Value, String> {
    if !crate::config::computer_use_enabled() {
        return Err(crate::i18n::tr("Computer use is off. Turn it on in Settings."));
    }
    #[cfg(target_os = "macos")]
    {
        crate::desktop::call(json!({}), "scene").map_err(|e| {
            if e == "NotAllowed" {
                // Shows the system's own question, once per start.
                crate::preview::glide_exec_action(r#"{"op":"ask_access"}"#);
            }
            refused(&e)
        })
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        drive("scene", &json!({})).map_err(|e| refused(&e))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    Err("Computer use is not supported on this platform.".into())
}

/// Where the mouse is, to notice when the person takes it.
pub fn mouse() -> Option<(f64, f64)> {
    let v = drive("mouse", &json!({})).ok()?;
    Some((v["x"].as_f64()?, v["y"].as_f64()?))
}

pub fn has_app(name: &str) -> bool {
    #[cfg(target_os = "macos")]
    return crate::preview::glide_query("has_app", name)["ok"] == true;
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    return drive("has_app", &json!({"app": name})).is_ok();
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = name;
        false
    }
}

/// One short line for the label beside the pointer.
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
fn brief(what: &str) -> String {
    let line = what.lines().next().unwrap_or_default().trim();
    if line.chars().count() <= 26 { line.to_string() } else { format!("{}…", line.chars().take(25).collect::<String>().trim_end()) }
}

/// What Vouy is doing now, shown beside its pointer. Typed text is never
/// shown, because it can be private. `None` for things that show their own text.
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
fn doing(action: &str, input: &Value) -> Option<String> {
    use crate::i18n::tr;
    let get = |k: &str| input[k].as_str().map(brief).filter(|s| !s.is_empty());
    let app = || get("app").or_else(|| get("title"));
    Some(match action {
        "pill" | "callout" | "highlight" | "point" | "circle" | "annotate" | "hide_overlay" | "wait" => return None,
        "click" | "double_click" | "right_click" | "middle_click" => match get("label") {
            Some(what) => crate::tf!("Clicking {what}", what = what),
            None => tr("Clicking"),
        },
        "click_text" => crate::tf!("Clicking {what}", what = get("text").unwrap_or_default()),
        "move" => tr("Moving"),
        "drag" => tr("Dragging"),
        "type" => tr("Typing"),
        "key" => match get("combo").or_else(|| get("text")) {
            Some(key) => crate::tf!("Pressing {key}", key = key),
            None => tr("Typing"),
        },
        "scroll" => tr("Scrolling"),
        "screenshot" => tr("Looking at the screen"),
        "read_ui" | "read_screen" => tr("Reading the screen"),
        "inspect_state" | "state" | "desktop_state" | "list_apps" | "list_windows" => tr("Looking around"),
        "focus_window" | "window_action" => app().map_or_else(|| tr("Switching windows"), |a| crate::tf!("Switching to {app}", app = a)),
        "open_app" => app().map_or_else(|| tr("Opening an app"), |a| crate::tf!("Opening {app}", app = a)),
        "open_url" => {
            let host = input["url"].as_str().and_then(|u| u.split_once("://")).map(|(_, r)| r.split(['/', '?', '#']).next().unwrap_or_default().rsplit('@').next().unwrap_or_default().trim_start_matches("www."));
            host.filter(|h| !h.is_empty()).map_or_else(|| tr("Opening a page"), |h| crate::tf!("Opening {app}", app = brief(h)))
        }
        "browser" => tr("Using the browser"),
        "clipboard_get" | "clipboard_set" => tr("Using the clipboard"),
        _ => tr("Working"),
    })
}

/// Runs `take` while Vouy's pointer is off the screen, so it is never in a picture.
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
pub fn without_overlay<T>(take: impl FnOnce() -> T) -> T {
    let set = |on: bool| {
        #[cfg(target_os = "macos")]
        crate::preview::glide_exec_action(&json!({"op": "capturing", "on": on}).to_string());
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        let _ = crate::desktop::call(json!({"window_op": if on { "on" } else { "off" }}), "capturing");
        #[cfg(target_os = "linux")]
        linux_runtime::capturing(on);
    };
    set(true);
    // One or two frames, until the screen shows it gone.
    std::thread::sleep(std::time::Duration::from_millis(if cfg!(target_os = "linux") { 90 } else { 40 }));
    let out = take();
    set(false);
    out
}

fn run_single(action: &str, input: &Value) -> Value {
    if action == "circle" {
        let mut target = input.clone();
        for key in ["w", "h", "width", "height"] { target[key] = json!(0); }
        return run_single("point", &target);
    }
    if action == "wait" {
        let ms = input["ms"].as_i64().unwrap_or(300).clamp(10, 10_000) as u64;
        std::thread::sleep(std::time::Duration::from_millis(ms));
        return json!({"ok": true, "waited_ms": ms});
    }
    match action {
        "click" | "double_click" | "right_click" | "middle_click" | "move" | "drag" | "type" | "key" | "scroll" => return use_input(action, input),
        "click_text" => return click_text(input),
        "read_ui" | "read_screen" => return read_ui(input),
        "open_url" => return open_url(input),
        "browser" => return browser(input),
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        "open_app" | "focus_window" | "list_windows" => match crate::desktop::call(input.clone(), action) {
            Ok(v) => return v,
            Err(e) if action == "open_app" && e == "NotFound" => return json!({"ok": false, "error": format!("No app named '{}' is installed", input["app"].as_str().unwrap_or_default())}),
            // The older way knows a few more cases.
            Err(_) => {}
        },
        _ => {}
    }
    #[cfg(target_os = "linux")]
    {
        run_linux_single(action, input)
    }
    #[cfg(target_os = "windows")]
    {
        run_windows_single(action, input)
    }
    #[cfg(target_os = "macos")]
    {
        if !matches!(action, "hide_overlay" | "click" | "double_click" | "right_click" | "middle_click" | "move" | "drag") {
            crate::preview::glide_exec_action(&json!({"op": "activity", "label": doing(action, input)}).to_string());
        }
        run_macos_single(action, input)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = (action, input);
        json!({"ok": false, "error": "Computer use is not supported on this platform."})
    }
}

fn run_batch(input: &Value, agent: bool) -> Value {
    let Some(steps) = input["actions"].as_array() else {
        return json!({"ok": false, "error": "batch requires an 'actions' array of step objects"});
    };
    if steps.is_empty() {
        return json!({"ok": true, "count": 0, "results": []});
    }
    let continue_on_error = input["continue_on_error"].as_bool().unwrap_or(false);
    let mut results = Vec::with_capacity(steps.len().min(32));
    let mut all_ok = true;
    for (idx, step) in steps.iter().take(32).enumerate() {
        let act = step["action"].as_str().or_else(|| step["op"].as_str()).unwrap_or("");
        if act.is_empty() || act == "batch" {
            all_ok = false;
            results.push(json!({"step": idx, "action": act, "ok": false, "error": "Expected a step object with a non-batch action, e.g. {\"action\":\"wait\",\"ms\":500}"}));
            if !continue_on_error {
                break;
            }
            continue;
        }
        let res = if agent { commands_blocked(act, step) } else { None }.unwrap_or_else(|| run_single(act, step));
        let ok = res["ok"].as_bool().unwrap_or(false);
        results.push(json!({"step": idx, "action": act, "result": res}));
        if !ok {
            all_ok = false;
            if !continue_on_error {
                break;
            }
        }
    }
    json!({"ok": all_ok, "count": results.len(), "results": results})
}

/// Whether text typed here would run as a command.
fn runs_commands(app: &str) -> bool {
    let low = app.to_lowercase();
    ["terminal", "iterm", "warp", "ghostty", "kitty", "alacritty", "wezterm", "konsole", "xterm", "tilix", "powershell", "pwsh", "cmd", "script editor", "vouy"].iter().any(|a| low.contains(a))
}

/// Commands go through the shell tool, which asks. A terminal window must not be a way around it.
fn commands_blocked(action: &str, input: &Value) -> Option<Value> {
    let run_box = action == "key" && {
        let combo = input["combo"].as_str().or(input["keys"].as_str()).or(input["key"].as_str()).unwrap_or_default().to_lowercase();
        ["win+r", "super+r", "meta+r", "alt+f2"].contains(&combo.replace(' ', "").as_str())
    };
    let writes = matches!(action, "type" | "key" | "middle_click");
    if !run_box && !(writes && glide_scene().is_ok_and(|s| runs_commands(s["app"].as_str().unwrap_or_default()))) {
        return None;
    }
    Some(json!({"ok": false, "error": "Computer use does not type into terminals. Run commands with the shell tool."}))
}

/// For Glide, which asks by itself before Return in a terminal.
pub fn run(action: &str, input: &Value) -> Value {
    start(action, input, false)
}

/// For the agent's computer tool.
pub fn run_for_agent(action: &str, input: &Value) -> Value {
    start(action, input, true)
}

fn start(action: &str, input: &Value, agent: bool) -> Value {
    if !crate::config::computer_use_enabled() {
        return json!({"ok": false, "error": "Computer use is disabled. Enable it in Settings -> Agent & Runtime -> Computer use."});
    }
    if action == "batch" {
        return run_batch(input, agent);
    }
    if agent && let Some(no) = commands_blocked(action, input) {
        return no;
    }
    run_single(action, input)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn links_open_as_they_are_or_not_at_all() {
        for good in ["https://example.com/a?b=1&c=2#d", "http://localhost:3000"] {
            assert!(super::is_web(good), "{good}");
        }
        for bad in ["", "https://", "file:///etc/passwd", "javascript:alert(1)", "https://a b", "https://a\nb", "-a Terminal"] {
            assert!(!super::is_web(bad), "{bad}");
            assert_eq!(super::open_url(&json!({"url": bad}))["ok"], false);
        }
        // A bad address typed into the bar never becomes keys.
        assert_eq!(super::browser(&json!({"browser_action": "navigate", "url": "file:///etc/passwd"}))["ok"], false);
    }

    #[test]
    fn a_terminal_is_no_way_around_permission() {
        for app in ["Terminal", "iTerm2", "WindowsTerminal", "powershell", "cmd", "gnome-terminal-server", "Script Editor"] {
            assert!(super::runs_commands(app), "{app}");
        }
        assert!(!super::runs_commands("Safari") && !super::runs_commands("Notes"));
        assert!(super::commands_blocked("key", &json!({"combo": "Win+R"})).is_some());
        assert!(super::commands_blocked("scroll", &json!({"dy": 3})).is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parses_monitor_resolutions_across_compositors() {
        assert_eq!(super::parse_resolution_from_text("HDMI-1 connected 2560x1440+0+0"), Some((2560, 1440)));
        assert_eq!(super::parse_resolution_from_text("Mode: 3840x2160@60.00Hz*"), Some((3840, 2160)));
        assert_eq!(super::parse_resolution_from_text("no resolution here"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn overlay_payload_maps_coordinates_sky_pill_and_callout() {
        let click = super::linux_runtime::overlay_payload_for("click", &json!({"x": 0.4, "y": 0.6})).unwrap();
        assert_eq!(click["op"], "click");
        assert_eq!(click["x"], 0.4);
        assert_eq!(click["y"], 0.6);

        let pill = super::linux_runtime::overlay_payload_for("pill", &json!({"text": "Opening Firefox"})).unwrap();
        assert_eq!(pill["op"], "pill");
        assert_eq!(pill["text"], "Opening Firefox");

        let callout = super::linux_runtime::overlay_payload_for(
            "callout",
            &json!({"x": 0.3, "y": 0.4, "w": 0.2, "h": 0.1, "text": "Click Save here"}),
        )
        .unwrap();
        assert_eq!(callout["op"], "callout");
        assert_eq!(callout["w"], 0.2);
        assert_eq!(callout["text"], "Click Save here");

        let hide = super::linux_runtime::overlay_payload_for("hide_overlay", &json!({})).unwrap();
        assert_eq!(hide["op"], "hide");
    }

    #[test]
    fn the_pointer_says_what_it_does_but_never_what_it_types() {
        use super::doing;
        let says = |a: &str, v: serde_json::Value| doing(a, &v).unwrap_or_default();
        assert_eq!(says("click_text", json!({"text": "Sign in"})), "Clicking Sign in");
        assert_eq!(says("click", json!({"x": 0.1, "y": 0.2})), "Clicking");
        assert_eq!(says("type", json!({"text": "hunter2"})), "Typing");
        assert_eq!(says("open_url", json!({"url": "https://me:secret@www.example.com/a?b"})), "Opening example.com");
        assert_eq!(says("open_app", json!({"app": "Safari"})), "Opening Safari");
        assert!(says("click_text", json!({"text": "x".repeat(90)})).chars().count() < 40);
        assert_eq!(doing("callout", &json!({"text": "Look"})), None);
    }

    #[test]
    fn batch_runs_wait_steps_without_a_desktop_daemon() {
        let res = super::run_batch(&json!({"actions": [{"action": "wait", "ms": 10}, {"action": "wait", "ms": 0}]}), true);
        assert_eq!(res["ok"], true);
        assert_eq!(res["count"], 2);
        assert_eq!(res["results"][1]["result"]["waited_ms"], 10);
    }

    #[test]
    fn batch_rejects_missing_actions_array() {
        let res = super::run_batch(&json!({}), true);
        assert_eq!(res["ok"], false);
    }
}
