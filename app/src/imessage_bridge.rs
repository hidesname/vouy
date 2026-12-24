use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

const HUMAN_REPLY_INSTRUCTION: &str = "You are texting the user over iMessage from their Mac like a real, warm human teammate. Write short, natural sentences in plain text with no markdown headings, no bullet walls, no filler, and never dump raw tool logs or command output. Summarize what you did or found clearly, and if visual output helps, take a screenshot and attach it with the imessage tool. Task: ";
const DYNAMIC_WORKSPACE_INSTRUCTION: &str = "You are in dynamic workspace mode starting from the user's home directory, so you are free to inspect or work in any folder on their Mac that they mention. ";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageRoute {
    ListProjects,
    Dynamic(String),
    Project { name: String, task: String },
    Remind { when: String, message: String },
    Default(String),
}

pub struct WakeGuard {
    child: Option<Child>,
}

impl Drop for WakeGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub fn enabled() -> bool {
    crate::db::pref("imessage_bridge").and_then(|v| v.as_bool()).unwrap_or(false)
}

pub fn set_enabled(on: bool) {
    let _ = crate::db::set_pref("imessage_bridge", json!(on));
}

pub fn wake_mac_enabled() -> bool {
    crate::db::pref("imessage_wake_mac").and_then(|v| v.as_bool()).unwrap_or(false)
}

pub fn set_wake_mac_enabled(on: bool) {
    let _ = crate::db::set_pref("imessage_wake_mac", json!(on));
}

pub fn wake_mac() -> WakeGuard {
    #[cfg(not(target_os = "macos"))]
    {
        WakeGuard { child: None }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("caffeinate")
            .args(["-u", "-t", "5"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let child = Command::new("caffeinate")
            .args(["-i", "-w", &std::process::id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok();
        WakeGuard { child }
    }
}

pub fn voice_model() -> String {
    crate::db::pref("voice_model")
        .and_then(|v| v.as_str().map(str::to_string))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "auto".to_string())
}

#[cfg(target_os = "macos")]
fn chat_db_path() -> PathBuf {
    dirs::home_dir().unwrap_or_default().join("Library/Messages/chat.db")
}

pub fn has_full_disk_access() -> bool {
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
    #[cfg(target_os = "macos")]
    {
        let path = chat_db_path();
        let Ok(conn) = rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else {
            return false;
        };
        conn.query_row("SELECT 1 FROM message LIMIT 1", [], |r| r.get::<_, i64>(0)).is_ok()
            || conn.query_row("SELECT COUNT(*) FROM message", [], |r| r.get::<_, i64>(0)).is_ok()
    }
}

pub fn open_full_disk_access_settings() {
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

pub fn normalize_handle(handle: &str) -> String {
    let trimmed = handle.trim();
    if trimmed.contains('@') {
        trimmed.to_lowercase()
    } else {
        trimmed.chars().filter(|c| c.is_ascii_digit()).collect()
    }
}

pub fn handles_match(configured: &str, incoming: &str) -> bool {
    let a = normalize_handle(configured);
    let b = normalize_handle(incoming);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a.contains('@') || b.contains('@') {
        return a == b;
    }
    if a == b {
        return true;
    }
    // Messages names a sender by the full number, `+` and country first. A
    // number saved without its country matches one with it, and nothing looser:
    // the sender gives this computer orders.
    let full = |s: &str| s.trim_start().starts_with('+');
    let (long, short) = match (full(configured), full(incoming)) {
        (true, false) => (&a, &b),
        (false, true) => (&b, &a),
        _ => return false,
    };
    // The 0 a country puts before its own numbers is dropped after the `+`.
    let short = short.strip_prefix("00").or_else(|| short.strip_prefix('0')).unwrap_or(short);
    short.len() >= 8 && long.strip_suffix(short).is_some_and(|country| country.len() <= 3)
}

pub fn parse_project_route(text: &str) -> MessageRoute {
    let trimmed = text.trim();
    let lower = trimmed.to_lowercase();
    if lower == "projects" || lower == "list" || lower == "list projects" {
        return MessageRoute::ListProjects;
    }
    for prefix in ["dynamic:", "anywhere:"] {
        if lower.starts_with(prefix) {
            let task = trimmed[prefix.len()..].trim();
            if !task.is_empty() {
                return MessageRoute::Dynamic(task.to_string());
            }
        }
    }
    if lower.starts_with("remind ") {
        let rest = &trimmed[7..];
        let sep = rest
            .match_indices(':')
            .find(|(i, _)| !rest[i + 1..].chars().next().is_some_and(|c| c.is_ascii_digit()))
            .map(|(i, _)| i);
        if let Some(colon) = sep {
            let when = rest[..colon].trim();
            let message = rest[colon + 1..].trim();
            if !when.is_empty() && when.len() <= 64 && !when.contains('\n') && !message.is_empty() {
                return MessageRoute::Remind {
                    when: when.to_string(),
                    message: message.to_string(),
                };
            }
        }
    }
    if lower.starts_with("in ") {
        let rest = &trimmed[3..];
        if let Some(colon) = rest.find(':') {
            let candidate = rest[..colon].trim();
            let task = rest[colon + 1..].trim();
            if !candidate.is_empty() && candidate.len() <= 64 && !candidate.contains('\n') && !task.is_empty() {
                return MessageRoute::Project {
                    name: candidate.to_string(),
                    task: task.to_string(),
                };
            }
        }
    }
    MessageRoute::Default(trimmed.to_string())
}

fn format_projects_reply() -> String {
    let mut names: Vec<String> = Vec::new();
    for p in crate::threads::load() {
        if Path::new(&p.path).is_dir() && !names.iter().any(|n| n.eq_ignore_ascii_case(&p.name)) {
            names.push(p.name);
        }
    }
    for path in crate::threads::known() {
        if Path::new(&path).is_dir() {
            let name = crate::threads::display_name(&path);
            if !names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                names.push(name);
            }
        }
    }
    if names.is_empty() {
        "No saved projects yet. Text \"dynamic: <task>\" and I can work anywhere on your Mac.".to_string()
    } else {
        let joined = names.join(", ");
        format!(
            "Here are your projects: {joined}. Text \"in <project>: <task>\" to target one, or \"dynamic: <task>\" to work anywhere on your Mac."
        )
    }
}

fn slugify_reminder(text: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 40 {
            break;
        }
    }
    let trimmed = slug.trim_matches('-');
    let base = if trimmed.is_empty() { "reminder" } else { trimmed };
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{base}-{stamp}")
}

fn create_reminder_tide_in(tides_dir: &Path, when: &str, message: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(tides_dir).map_err(|e| e.to_string())?;
    let slug = slugify_reminder(message);
    let file_path = tides_dir.join(format!("{slug}.md"));
    let created_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let content = format!(
        "---\nname: {message}\nschedule: {when}\nsource: imessage\ncreated_at: {created_at}\n---\n\nSend a friendly iMessage reminder to the user: {message}\n"
    );
    std::fs::write(&file_path, content).map_err(|e| e.to_string())?;
    Ok(file_path)
}

fn handle_reminder(when: &str, message: &str) -> String {
    let home = dirs::home_dir().unwrap_or_default();
    let tides_dir = home.join(".vouy/tides");
    match create_reminder_tide_in(&tides_dir, when, message) {
        Ok(_) => {
            let prompt = format!("Send a warm, concise iMessage reminder to the user: {message}");
            let folder = home.to_string_lossy().to_string();
            let _ = crate::tides::create(message, &prompt, &folder, None, "full", when);
            format!("All set! I saved a Tide reminder for {when}: {message}")
        }
        Err(_) => "Could not save that reminder on your Mac right now.".to_string(),
    }
}

fn resolve_workspace(project_hint: Option<&str>) -> PathBuf {
    let projects = crate::threads::load();
    if let Some(hint) = project_hint {
        let needle = hint.trim().to_lowercase();
        if let Some(found) = projects.iter().find(|p| {
            let base = Path::new(&p.path).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            (p.name.to_lowercase() == needle || base == needle) && Path::new(&p.path).is_dir()
        }) {
            return PathBuf::from(&found.path);
        }
        if let Some(found) = projects.iter().find(|p| {
            let base = Path::new(&p.path).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            (p.name.to_lowercase().contains(&needle) || base.contains(&needle)) && Path::new(&p.path).is_dir()
        }) {
            return PathBuf::from(&found.path);
        }
    }
    if let Some(last) = crate::threads::last_cwd() {
        return PathBuf::from(last);
    }
    if let Some(first) = projects.into_iter().find(|p| Path::new(&p.path).is_dir()) {
        return PathBuf::from(first.path);
    }
    dirs::home_dir().unwrap_or_default()
}

pub fn send_with_attachment(to: &str, text: &str, attachment: Option<&Path>) -> Result<(), String> {
    crate::config::remember_sent(text);
    let to = to.trim();
    if !crate::config::valid_handle(to) {
        return Err("Enter a valid phone number or email".into());
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (text, attachment);
        Err("iMessage works only on a Mac".into())
    }
    #[cfg(target_os = "macos")]
    {
        let text = text.trim();
        match attachment {
            None => {
                if text.is_empty() {
                    return Err("Message text is empty".into());
                }
                crate::config::send_imessage(to, text)
            }
            Some(path) => {
                if !path.is_file() {
                    return Err("Attachment file was not found".into());
                }
                let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
                let abs_str = abs.to_string_lossy().to_string();
                let out = if text.is_empty() {
                    Command::new("osascript")
                        .args([
                            "-e",
                            "on run argv",
                            "-e",
                            "tell application \"Messages\"",
                            "-e",
                            "set svc to 1st account whose service type = iMessage",
                            "-e",
                            "send (POSIX file (item 2 of argv)) to participant (item 1 of argv) of svc",
                            "-e",
                            "end tell",
                            "-e",
                            "end run",
                            to,
                            &abs_str,
                        ])
                        .stdin(Stdio::null())
                        .output()
                        .map_err(|e| e.to_string())?
                } else {
                    Command::new("osascript")
                        .args([
                            "-e",
                            "on run argv",
                            "-e",
                            "tell application \"Messages\"",
                            "-e",
                            "set svc to 1st account whose service type = iMessage",
                            "-e",
                            "set targetBuddy to participant (item 1 of argv) of svc",
                            "-e",
                            "send (item 2 of argv) to targetBuddy",
                            "-e",
                            "send (POSIX file (item 3 of argv)) to targetBuddy",
                            "-e",
                            "end tell",
                            "-e",
                            "end run",
                            to,
                            text,
                            &abs_str,
                        ])
                        .stdin(Stdio::null())
                        .output()
                        .map_err(|e| e.to_string())?
                };
                if out.status.success() {
                    Ok(())
                } else {
                    Err("Messages could not send it. Open Messages and sign in to iMessage.".into())
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn run_engine_reply(workspace: &Path, task: &str, dynamic_mode: bool) -> String {
    let prompt = if dynamic_mode {
        format!("{DYNAMIC_WORKSPACE_INSTRUCTION}{HUMAN_REPLY_INSTRUCTION}{task}")
    } else {
        format!("{HUMAN_REPLY_INSTRUCTION}{task}")
    };
    let out = crate::engine::command()
        .args(["ask", &prompt])
        .current_dir(workspace)
        .stdin(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if text.is_empty() {
                "Done, nothing extra to report.".to_string()
            } else if text.chars().count() > 1600 {
                let clipped: String = text.chars().take(1597).collect();
                format!("{clipped}...")
            } else {
                text
            }
        }
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            if err.is_empty() {
                "Hit a snag running that task on your Mac.".to_string()
            } else {
                let first = err.lines().next().unwrap_or(&err);
                format!("Could not finish that: {first}")
            }
        }
        Err(_) => "Could not start Vouy on your Mac to handle that message.".to_string(),
    }
}

/// Only iMessage says who really sent it. The sender of an SMS is free text that
/// anyone can set to the user's own number, so those are never orders.
#[cfg(any(target_os = "macos", test))]
const NEW_MESSAGES: &str = "SELECT m.ROWID, CASE WHEN m.service = 'iMessage' THEN COALESCE(m.text, '') ELSE '' END, COALESCE(h.id, '') \
     FROM message m \
     LEFT JOIN handle h ON m.handle_id = h.ROWID \
     WHERE m.is_from_me = 0 AND m.ROWID > ?1 \
     ORDER BY m.ROWID ASC \
     LIMIT 20";

pub fn poll_once() {
    #[cfg(not(target_os = "macos"))]
    {}
    #[cfg(target_os = "macos")]
    {
        if !enabled() {
            return;
        }
        let Some(allowed_to) = crate::config::imessage_to() else {
            return;
        };
        let path = chat_db_path();
        let Ok(conn) = rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else {
            return;
        };
        let last_rowid = crate::db::pref("imessage_last_rowid").and_then(|v| v.as_i64());
        let Some(last_rowid) = last_rowid else {
            let current_max: i64 = conn.query_row("SELECT COALESCE(MAX(ROWID), 0) FROM message", [], |r| r.get(0)).unwrap_or(0);
            let _ = crate::db::set_pref("imessage_last_rowid", json!(current_max));
            return;
        };
        let Ok(mut stmt) = conn.prepare(NEW_MESSAGES) else {
            return;
        };
        let Ok(rows) = stmt.query_map([last_rowid], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))) else {
            return;
        };
        let mut max_rowid = last_rowid;
        let mut matched: Vec<String> = Vec::new();
        for row in rows.flatten() {
            let (rowid, text, sender) = row;
            if rowid > max_rowid {
                max_rowid = rowid;
            }
            if !text.trim().is_empty() && handles_match(&allowed_to, &sender) && !crate::config::was_sent(&text) {
                matched.push(text);
            }
        }
        if max_rowid > last_rowid {
            let _ = crate::db::set_pref("imessage_last_rowid", json!(max_rowid));
        }
        if matched.is_empty() {
            return;
        }
        std::thread::spawn(move || {
            let _wake_guard = if wake_mac_enabled() { Some(wake_mac()) } else { None };
            for incoming in matched {
                let reply = match parse_project_route(&incoming) {
                    MessageRoute::ListProjects => format_projects_reply(),
                    MessageRoute::Dynamic(task) => {
                        let home = dirs::home_dir().unwrap_or_default();
                        run_engine_reply(&home, &task, true)
                    }
                    MessageRoute::Project { name, task } => {
                        let workspace = resolve_workspace(Some(&name));
                        run_engine_reply(&workspace, &task, false)
                    }
                    MessageRoute::Remind { when, message } => handle_reminder(&when, &message),
                    MessageRoute::Default(task) => {
                        if task.is_empty() {
                            continue;
                        }
                        let workspace = resolve_workspace(None);
                        run_engine_reply(&workspace, &task, false)
                    }
                };
                let _ = send_with_attachment(&allowed_to, &reply, None);
            }
        });
    }
}

pub fn detect_local_voice_tools() -> Vec<String> {
    #[cfg(not(target_os = "macos"))]
    {
        vec![]
    }
    #[cfg(target_os = "macos")]
    {
        let home = dirs::home_dir().unwrap_or_default();
        let mut dirs_to_check: Vec<PathBuf> = vec![
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
            home.join(".local/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
        ];
        if let Ok(path_env) = std::env::var("PATH") {
            for entry in std::env::split_paths(&path_env) {
                if !dirs_to_check.contains(&entry) {
                    dirs_to_check.push(entry);
                }
            }
        }
        let candidates = ["mlx_audio", "kokoro", "whisper-cli", "whisper", "piper", "ollama", "say"];
        let mut found = Vec::new();
        for bin in candidates {
            if dirs_to_check.iter().any(|d| d.join(bin).is_file()) {
                found.push(bin.to_string());
            }
        }
        found
    }
}

static KOKORO_INSTALLED: OnceLock<bool> = OnceLock::new();

pub fn kokoro_installed() -> bool {
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
    #[cfg(target_os = "macos")]
    {
        *KOKORO_INSTALLED.get_or_init(|| {
            Command::new("python3")
                .args(["-c", "import mlx_audio"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        })
    }
}

#[cfg(target_os = "macos")]
fn speak_with_kokoro(text: &str) -> Result<(), String> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_dir = std::env::temp_dir().join(format!("vouy-kokoro-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&tmp_dir).map_err(|e| e.to_string())?;
    let prefix = tmp_dir.join("speech");
    let prefix_str = prefix.to_string_lossy().to_string();
    let gen_args = [
        "--model",
        "prince-canuma/Kokoro-82M-bf16",
        "--voice",
        "af_heart",
        "--text",
        text,
        "--file_prefix",
        &prefix_str,
        "--audio_format",
        "wav",
    ];
    let mut generated = Command::new("python3")
        .args(["-m", "mlx_audio.tts.generate"])
        .args(gen_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !generated {
        generated = Command::new("mlx_audio.tts.generate")
            .args(gen_args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
    }
    if !generated {
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return Err("Kokoro-82M generation failed".into());
    }
    let mut wavs: Vec<PathBuf> = std::fs::read_dir(&tmp_dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| p.extension().and_then(|s| s.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("wav")))
        .collect();
    wavs.sort();
    if wavs.is_empty() {
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return Err("Kokoro-82M produced no wav output".into());
    }
    let mut played = true;
    for wav in &wavs {
        let ok = Command::new("afplay")
            .arg(wav)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            played = false;
            break;
        }
    }
    let _ = std::fs::remove_dir_all(&tmp_dir);
    if played {
        Ok(())
    } else {
        Err("afplay could not play generated audio".into())
    }
}

pub fn speak_local(message: &str) -> Result<String, String> {
    let text = message.trim();
    if text.is_empty() {
        return Err("Message is empty".into());
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err("Local voice playback works only on a Mac".into())
    }
    #[cfg(target_os = "macos")]
    {
        let selected = voice_model();
        if selected != "say" && kokoro_installed() && speak_with_kokoro(text).is_ok() {
            return Ok("Spoken locally with Kokoro-82M.".into());
        }
        let mut cmd = Command::new("say");
        if selected != "auto" && !selected.is_empty() && !["mlx_audio", "kokoro", "whisper-cli", "whisper", "piper", "ollama", "say"].contains(&selected.as_str()) {
            cmd.args(["-v", &selected]);
        }
        cmd.arg(text)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok("Spoken locally on Mac.".into())
    }
}

pub fn call_user(to: &str, message: Option<&str>) -> Result<String, String> {
    let to = to.trim();
    if !crate::config::valid_handle(to) {
        return Err("Add a valid phone number or email in Settings -> iMessage first.".into());
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = message;
        Err("FaceTime Audio calls work only on a Mac".into())
    }
    #[cfg(target_os = "macos")]
    {
        let target = if to.contains('@') {
            to.to_string()
        } else {
            to.chars().filter(|c| c.is_ascii_digit() || *c == '+').collect()
        };
        let url = format!("facetime-audio://{target}");
        let status = Command::new("open")
            .arg(&url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("Could not open FaceTime Audio.".into());
        }
        if let Some(msg) = message.map(str::trim).filter(|s| !s.is_empty()) {
            let _ = speak_local(msg);
            return Ok(format!("Calling {to} via FaceTime Audio and speaking prompt locally."));
        }
        Ok(format!("Calling {to} via FaceTime Audio."))
    }
}

pub fn run_imessage_tool(input: &Value) -> String {
    let message = input["message"].as_str().unwrap_or("").trim();
    let image_path = input["image_path"].as_str().map(str::trim).filter(|s| !s.is_empty());
    if message.is_empty() && image_path.is_none() {
        return "Provide a short, natural message or an image_path to send via iMessage.".into();
    }
    let Some(to) = crate::config::imessage_to() else {
        return "No iMessage recipient is set. Ask the user to add their phone number or Apple Account email in Settings -> General -> iMessage.".into();
    };
    match send_with_attachment(&to, message, image_path.map(Path::new)) {
        Ok(()) => "Sent.".to_string(),
        Err(e) => format!("Could not send iMessage: {e}"),
    }
}

pub fn run_voice_tool(input: &Value) -> String {
    let action = input["action"].as_str().unwrap_or("status").trim();
    let message = input["message"].as_str().map(str::trim).filter(|s| !s.is_empty());
    match action {
        "status" => {
            let tools = detect_local_voice_tools();
            let engines = if tools.is_empty() { "none".to_string() } else { tools.join(", ") };
            let recipient = crate::config::imessage_to().unwrap_or_else(|| "not configured".into());
            format!(
                "Voice engines: {engines}. Active voice: {}. Bridge enabled: {}. Wake Mac: {}. Full Disk Access: {}. Recipient: {recipient}.",
                voice_model(),
                enabled(),
                wake_mac_enabled(),
                has_full_disk_access()
            )
        }
        "speak" => match message {
            Some(msg) => speak_local(msg).unwrap_or_else(|e| format!("Could not speak message: {e}")),
            None => "Provide a message to speak.".into(),
        },
        "call" => match crate::config::imessage_to() {
            Some(to) => call_user(&to, message).unwrap_or_else(|e| format!("Could not start call: {e}")),
            None => "No phone number or Apple Account email is configured in Settings -> General -> iMessage.".into(),
        },
        _ => "Unknown voice_call action. Use call, speak, or status.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_phone_numbers_and_emails() {
        assert!(handles_match("+1 (555) 010-2000", "5550102000"));
        assert!(handles_match("+15550102000", "+1 555-010-2000"));
        assert!(handles_match("Me@iCloud.com", "me@icloud.com"));
        assert!(!handles_match("+15550102000", "+15550109999"));
        assert!(!handles_match("me@icloud.com", "other@icloud.com"));
        assert!(!handles_match("", "5550102000"));
        assert!(handles_match("06 12 34 56 78", "+33612345678"));
        // The same last digits in another country are another person.
        assert!(!handles_match("+15550102000", "+445550102000"));
        assert!(!handles_match("+15550102000", "0102000"));
        assert!(!handles_match("5550102000", "+99995550102000"));
    }

    #[test]
    fn a_text_message_cannot_give_orders() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE handle (id TEXT); CREATE TABLE message (text TEXT, handle_id INTEGER, is_from_me INTEGER, service TEXT);
             INSERT INTO handle VALUES ('+15550102000');
             INSERT INTO message VALUES ('spoofed', 1, 0, 'SMS'), ('unknown', 1, 0, NULL), ('mine', 1, 0, 'iMessage'), ('reply', 1, 1, 'iMessage');",
        )
        .unwrap();
        let mut stmt = db.prepare(NEW_MESSAGES).unwrap();
        let rows: Vec<(i64, String)> = stmt.query_map([0], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect();
        // The others still move the place it reads from.
        assert_eq!(rows, [(1, String::new()), (2, String::new()), (3, "mine".into())]);
    }

    #[test]
    fn parses_project_route_prefixes() {
        assert_eq!(
            parse_project_route("in sample-app: build it"),
            MessageRoute::Project {
                name: "sample-app".into(),
                task: "build it".into(),
            }
        );
        assert_eq!(
            parse_project_route("In Vouy: check the tests"),
            MessageRoute::Project {
                name: "Vouy".into(),
                task: "check the tests".into(),
            }
        );
        assert_eq!(
            parse_project_route("dynamic: inspect desktop screenshots"),
            MessageRoute::Dynamic("inspect desktop screenshots".into())
        );
        assert_eq!(
            parse_project_route("Anywhere: organize my downloads"),
            MessageRoute::Dynamic("organize my downloads".into())
        );
        assert_eq!(parse_project_route("projects"), MessageRoute::ListProjects);
        assert_eq!(parse_project_route("LIST"), MessageRoute::ListProjects);
        assert_eq!(
            parse_project_route("remind 30m: check deploy status"),
            MessageRoute::Remind {
                when: "30m".into(),
                message: "check deploy status".into(),
            }
        );
        assert_eq!(
            parse_project_route("Remind 09:00: review PRs"),
            MessageRoute::Remind {
                when: "09:00".into(),
                message: "review PRs".into(),
            }
        );
        assert_eq!(
            parse_project_route("just check status"),
            MessageRoute::Default("just check status".into())
        );
        assert_eq!(
            parse_project_route("note: not a route"),
            MessageRoute::Default("note: not a route".into())
        );
        assert_eq!(
            parse_project_route("in : empty project"),
            MessageRoute::Default("in : empty project".into())
        );
        assert_eq!(
            parse_project_route("dynamic:   "),
            MessageRoute::Default("dynamic:".into())
        );
        assert_eq!(
            parse_project_route("remind : missing time"),
            MessageRoute::Default("remind : missing time".into())
        );
    }

    #[test]
    fn wake_mac_pref_roundtrips() {
        let original = wake_mac_enabled();
        set_wake_mac_enabled(true);
        assert!(wake_mac_enabled());
        set_wake_mac_enabled(false);
        assert!(!wake_mac_enabled());
        set_wake_mac_enabled(original);
        assert_eq!(wake_mac_enabled(), original);
    }

    #[test]
    fn creates_reminder_tide_markdown_file() {
        let temp_dir = std::env::temp_dir().join(format!(
            "vouy-imessage-tide-test-{}",
            SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
        ));
        let path = create_reminder_tide_in(&temp_dir, "30m", "check production build").unwrap();
        assert!(path.is_file());
        let body = std::fs::read_to_string(&path).unwrap();
        assert!(body.contains("schedule: 30m"));
        assert!(body.contains("name: check production build"));
        assert!(body.contains("source: imessage"));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn tool_handlers_return_non_empty_responses() {
        assert!(run_imessage_tool(&json!({})).contains("message"));
        let status = run_voice_tool(&json!({"action": "status"}));
        assert!(status.contains("Voice engines:"));
        assert!(status.contains("Wake Mac:"));
        assert!(run_voice_tool(&json!({"action": "speak"})).contains("message"));
        assert!(run_voice_tool(&json!({"action": "invalid"})).contains("Unknown"));
    }
}
