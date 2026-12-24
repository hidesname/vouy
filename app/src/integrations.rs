use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub struct Client {
    pub name: &'static str,
    pub binary: &'static str,
    pub command: &'static str,
    pub install_url: &'static str,
    pub hint: &'static str,
}

pub const CLIENTS: [Client; 4] = [
    Client { name: "Claude Code", binary: "claude", command: "claude auth login", install_url: "https://docs.anthropic.com/en/docs/claude-code", hint: "Connect with the official Claude Code CLI" },
    Client { name: "Antigravity", binary: "agy", command: "agy login", install_url: "https://antigravity.google", hint: "Install and connect with the official Antigravity CLI" },
    Client { name: "OpenCode", binary: "opencode", command: "opencode auth login", install_url: "https://opencode.ai/docs", hint: "Connect with the official OpenCode CLI" },
    Client { name: "Muse Code", binary: "muse", command: "muse auth set", install_url: "https://dev.meta.ai", hint: "Connect with the official Muse Code CLI" },
];

pub fn resolve_binary(binary: &str) -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    let candidates = [
        format!("{binary}.exe"),
        format!("{binary}.cmd"),
        format!("{binary}.bat"),
        // npm also puts a shell script with no extension here, which Windows
        // can't start.
    ];
    #[cfg(not(windows))]
    let candidates = [binary.to_string()];

    let mut dirs: Vec<std::path::PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    // `.` in PATH would find a program in whatever folder is open.
    dirs.retain(|d| d.is_absolute());
    if let Some(home) = dirs::home_dir() {
        for rel in [
            ".local/bin",
            ".claude/local",
            ".bun/bin",
            ".antigravity/antigravity/bin",
            ".antigravity/bin",
            ".npm-global/bin",
            ".opencode/bin",
            ".muse/bin",
            ".volta/bin",
            ".asdf/shims",
            ".local/share/mise/shims",
            ".local/share/pnpm",
            "Library/pnpm",
            "scoop/shims",
        ] {
            dirs.push(home.join(rel));
        }
        // nvm sets PATH only in a shell, which an app opened from the desktop
        // never had. The newest Node goes first.
        let mut nodes: Vec<_> = std::fs::read_dir(home.join(".nvm/versions/node")).into_iter().flatten().flatten().map(|e| e.path()).collect();
        nodes.sort_by_key(|p| std::cmp::Reverse(node_version(p)));
        dirs.extend(nodes.into_iter().map(|p| p.join("bin")));
    }
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(std::path::PathBuf::from(appdata).join("npm"));
        }
        if let Some(localappdata) = std::env::var_os("LOCALAPPDATA") {
            let local = std::path::PathBuf::from(localappdata);
            dirs.push(local.join("Microsoft").join("WinGet").join("Links"));
            dirs.push(local.join("pnpm"));
            let programs = local.join("Programs");
            dirs.push(programs.join(binary).join("bin"));
            dirs.push(programs.join(binary));
            dirs.push(programs);
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let profile = std::path::PathBuf::from(profile);
            dirs.push(profile.join(".local").join("bin"));
            dirs.push(profile.join(".bun").join("bin"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        dirs.push(std::path::PathBuf::from("/opt/homebrew/bin"));
        dirs.push(std::path::PathBuf::from("/usr/local/bin"));
    }
    #[cfg(target_os = "linux")]
    {
        dirs.push(std::path::PathBuf::from("/usr/local/bin"));
    }
    for dir in dirs {
        for name in &candidates {
            let p = dir.join(name);
            if is_program(&p) {
                return Some(p);
            }
        }
    }
    None
}

fn is_program(path: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    path.is_file()
}

/// `v22.3.0` as numbers, so v9 doesn't sort above v22.
fn node_version(path: &std::path::Path) -> Vec<u32> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    name.trim_start_matches('v').split('.').map(|n| n.parse().unwrap_or(0)).collect()
}

pub fn is_installed(binary: &str) -> bool {
    resolve_binary(binary).is_some()
}

pub fn check_status(binary: &str) -> (bool, String) {
    let Some(bin) = resolve_binary(binary) else {
        return (false, String::new());
    };
    match binary {
        "claude" => {
            if let Ok(out) = crate::engine::silent_cmd(bin).args(["auth", "status"]).stdin(Stdio::null()).stderr(Stdio::null()).output()
                && let Ok(v) = serde_json::from_slice::<Value>(&out.stdout)
                && v["loggedIn"] == true
            {
                let sub = v["subscriptionType"].as_str().unwrap_or("");
                let detail = if sub.is_empty() { "Connected".to_string() } else { format!("Connected · {sub}") };
                return (true, detail);
            }
            (false, "CLI ready".into())
        }
        "agy" => {
            let models = crate::cli_bridge::agy_models();
            if !models.is_empty() {
                (true, format!("Connected · {} models", models.len()))
            } else {
                (false, "CLI ready".into())
            }
        }
        "opencode" => {
            let authed = opencode_has_auth(&bin);
            let models = crate::cli_bridge::opencode_models();
            if authed || !models.is_empty() {
                if !models.is_empty() {
                    (true, format!("Connected · {} models", models.len()))
                } else {
                    (true, "Connected".into())
                }
            } else {
                (false, "CLI ready".into())
            }
        }
        _ => (false, "CLI ready".into()),
    }
}

fn opencode_auth_files() -> Vec<std::path::PathBuf> {
    let mut paths = Vec::new();
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        paths.push(std::path::PathBuf::from(xdg).join("opencode").join("auth.json"));
    }
    if let Some(home) = dirs::home_dir() {
        paths.push(home.join(".local").join("share").join("opencode").join("auth.json"));
    }
    #[cfg(windows)]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            paths.push(std::path::PathBuf::from(profile).join(".local").join("share").join("opencode").join("auth.json"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            paths.push(std::path::PathBuf::from(local).join("opencode").join("auth.json"));
        }
        if let Some(roaming) = std::env::var_os("APPDATA") {
            paths.push(std::path::PathBuf::from(roaming).join("opencode").join("auth.json"));
        }
    }
    paths
}

fn opencode_has_auth(bin: &std::path::Path) -> bool {
    for p in opencode_auth_files() {
        if let Ok(raw) = std::fs::read_to_string(&p)
            && let Ok(v) = serde_json::from_str::<Value>(&raw)
            && v.as_object().is_some_and(|o| !o.is_empty())
        {
            return true;
        }
    }
    if let Ok(out) = crate::engine::silent_cmd(bin).args(["auth", "list"]).env("NO_COLOR", "1").stdin(Stdio::null()).stderr(Stdio::null()).output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        if text.lines().any(|l| {
            let low = l.trim().to_ascii_lowercase();
            !low.is_empty() && (low.contains("oauth") || low.contains("api") || low.contains("token") || low.contains("credential")) && !low.contains("0 credentials") && !low.contains("no credentials")
        }) {
            return true;
        }
    }
    false
}

#[cfg(any(windows, target_os = "linux"))]
fn prepend_binary_dir_to_path(cmd: &mut Command, command: &str) {
    let Some(bin_name) = command.split_whitespace().next() else { return };
    let Some(resolved) = resolve_binary(bin_name) else { return };
    let Some(bin_dir) = resolved.parent() else { return };
    let mut paths: Vec<std::path::PathBuf> = vec![bin_dir.to_path_buf()];
    if let Some(existing) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&existing));
    }
    if let Ok(joined) = std::env::join_paths(paths) {
        cmd.env("PATH", joined);
    }
}

pub fn launch(command: &str) -> std::io::Result<()> {
    if !CLIENTS.iter().any(|c| c.command == command) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    #[cfg(target_os = "macos")]
    let child = Command::new("osascript")
        .args([
            "-e",
            &format!(r#"tell application "Terminal" to do script "{command}""#),
            "-e",
            r#"tell application "Terminal" to activate"#,
        ])
        .spawn()?;
    #[cfg(windows)]
    let child = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = Command::new("cmd.exe");
        prepend_binary_dir_to_path(&mut cmd, command);
        cmd.creation_flags(CREATE_NO_WINDOW)
            .args(["/c", "start", "", "cmd", "/k", command])
            .spawn()?
    };
    #[cfg(target_os = "linux")]
    let child = {
        let shell_cmd = format!("{command}; printf '\\nPress Enter to close...'; read _");
        let terminals: [(&str, &[&str]); 8] = [
            ("x-terminal-emulator", &["-e", "sh", "-lc"]),
            ("gnome-terminal", &["--", "sh", "-lc"]),
            ("konsole", &["-e", "sh", "-lc"]),
            ("xfce4-terminal", &["-x", "sh", "-lc"]),
            ("kitty", &["sh", "-lc"]),
            ("alacritty", &["-e", "sh", "-lc"]),
            ("wezterm", &["start", "--", "sh", "-lc"]),
            ("xterm", &["-e", "sh", "-lc"]),
        ];
        let mut spawned = None;
        let mut last_err = None;
        for (term, prefix) in terminals {
            let Some(term_path) = resolve_binary(term) else { continue };
            let mut cmd = Command::new(term_path);
            prepend_binary_dir_to_path(&mut cmd, command);
            match cmd.args(prefix).arg(&shell_cmd).spawn() {
                Ok(c) => {
                    spawned = Some(c);
                    break;
                }
                Err(e) => last_err = Some(e),
            }
        }
        match spawned {
            Some(c) => c,
            None => {
                return Err(last_err.unwrap_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "No supported terminal emulator found (tried x-terminal-emulator, gnome-terminal, konsole, xfce4-terminal, kitty, alacritty, wezterm, xterm)",
                    )
                }));
            }
        }
    };
    std::thread::spawn(move || {
        let _ = {
            let mut c = child;
            c.wait()
        };
    });
    Ok(())
}

fn api(token: &str, method: &str, data: Value) -> Result<Value, String> {
    let mut child = crate::engine::silent_cmd("curl")
        .args(["-q", "-fsS", "--max-time", "40", "-K", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Install curl first")?;
    let payload = serde_json::to_string(&data.to_string()).unwrap();
    writeln!(child.stdin.take().unwrap(),"url = \"https://api.telegram.org/bot{token}/{method}\"\nheader = \"Content-Type: application/json\"\ndata = {payload}").map_err(|_|"Telegram request failed")?;
    let out = child
        .wait_with_output()
        .map_err(|_| "Telegram unavailable")?;
    let result: Value = serde_json::from_slice(&out.stdout)
        .map_err(|_| "Check bot token, network and webhook settings")?;
    if result["ok"] != true {
        return Err("Telegram rejected the request".into());
    }
    Ok(result["result"].clone())
}

fn incoming(m: &Value, id: i64, now: u64) -> Option<&str> {
    if m["chat"]["type"] != "private"
        || m["chat"]["id"] != id
        || m["from"]["id"] != id
        || m["from"]["is_bot"] != false
        || m.get("forward_origin").is_some()
        || now.abs_diff(m["date"].as_u64()?) > 120
    {
        return None;
    }
    m["text"]
        .as_str()
        .or_else(|| m["caption"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn known_projects() -> Vec<(String, std::path::PathBuf)> {
    let mut out = Vec::new();
    let app_json = crate::config::dir().join("app.json");
    if let Ok(raw) = std::fs::read_to_string(app_json)
        && let Ok(v) = serde_json::from_str::<Value>(&raw)
        && let Some(arr) = v["known_projects"].as_array()
    {
        for item in arr {
            let Some(p_str) = item.as_str() else { continue };
            let p = std::path::PathBuf::from(p_str);
            if p.is_dir() {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or(p_str).to_string();
                if !out.iter().any(|(_, existing)| existing == &p) {
                    out.push((name, p));
                }
            }
        }
    }
    out
}

fn find_project<'a>(projects: &'a [(String, std::path::PathBuf)], query: &str) -> Option<&'a (String, std::path::PathBuf)> {
    let q = query.trim().trim_start_matches('@').to_lowercase();
    if q.is_empty() {
        return None;
    }
    projects.iter().find(|(name, _)| name.to_lowercase() == q)
        .or_else(|| projects.iter().find(|(name, _)| name.to_lowercase().contains(&q)))
}

fn extract_at_project(text: &str, projects: &[(String, std::path::PathBuf)]) -> (Option<std::path::PathBuf>, String) {
    let mut picked: Option<std::path::PathBuf> = None;
    let mut kept: Vec<&str> = Vec::new();
    for tok in text.split_whitespace() {
        if picked.is_none()
            && let Some(tag) = tok.strip_prefix('@')
            && let Some((_, path)) = find_project(projects, tag)
        {
            picked = Some(path.clone());
            continue;
        }
        kept.push(tok);
    }
    (picked, kept.join(" "))
}

fn send_multipart(token: &str, method: &str, chat_id: i64, field: &str, file: &std::path::Path) -> bool {
    let (args, config) = multipart_call(token, method, chat_id, field, file);
    let Ok(mut child) = crate::engine::silent_cmd("curl").args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return false };
    let wrote = child.stdin.take().is_some_and(|mut i| i.write_all(config.as_bytes()).is_ok());
    child.wait().is_ok_and(|s| s.success()) && wrote
}

/// curl's arguments and what it reads from stdin. Every user of the computer
/// can read a program's arguments, so the token is never among them.
fn multipart_call(token: &str, method: &str, chat_id: i64, field: &str, file: &std::path::Path) -> (Vec<String>, String) {
    // In quotes, or curl would read `;` and `,` in a name as options.
    let name = file.display().to_string().replace('\\', "\\\\").replace('"', "\\\"");
    let args = ["-q", "-fsS", "--max-time", "45", "-K", "-", "-F"].map(str::to_string).into_iter().chain([format!("chat_id={chat_id}"), "-F".into(), format!("{field}=@\"{name}\"")]).collect();
    (args, format!("url = \"https://api.telegram.org/bot{token}/{method}\"\n"))
}

#[cfg(test)]
#[test]
fn the_bot_token_is_not_a_process_argument() {
    let (args, config) = multipart_call("12:SECRET", "sendPhoto", 7, "photo", std::path::Path::new("/tmp/a;type=b.png"));
    assert!(!args.iter().any(|a| a.contains("SECRET")), "{args:?}");
    assert!(config.contains("bot12:SECRET/sendPhoto"));
    assert_eq!(args.last().unwrap(), "photo=@\"/tmp/a;type=b.png\"");
}

fn find_shareable_files(reply: &str, cwd: &std::path::Path) -> Vec<(bool, std::path::PathBuf)> {
    let mut found = Vec::new();
    let home = dirs::home_dir();
    for raw in reply.split(|c: char| c.is_whitespace() || matches!(c, '`' | '\'' | '"' | '(' | ')' | ',' | ';')) {
        let tok = raw.trim_end_matches('.');
        if tok.len() < 5 {
            continue;
        }
        let lower = tok.to_ascii_lowercase();
        let is_img = [".png", ".jpg", ".jpeg", ".webp", ".gif"].iter().any(|ext| lower.ends_with(ext));
        let is_doc = [".pdf", ".md", ".txt", ".zip", ".html", ".csv"].iter().any(|ext| lower.ends_with(ext));
        if !is_img && !is_doc {
            continue;
        }
        let candidate = if let Some(rest) = tok.strip_prefix("~/") {
            match &home {
                Some(h) => h.join(rest),
                None => continue,
            }
        } else {
            let p = std::path::PathBuf::from(tok);
            if p.is_absolute() { p } else { cwd.join(p) }
        };
        if !candidate.is_file() {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&candidate) else { continue };
        if meta.len() == 0 || meta.len() > 20 * 1024 * 1024 {
            continue;
        }
        if !found.iter().any(|(_, existing)| existing == &candidate) {
            found.push((is_img, candidate));
        }
        if found.len() >= 4 {
            break;
        }
    }
    found
}

fn chunk_message(text: &str, max_chars: usize) -> Vec<String> {
    if text.chars().count() <= max_chars {
        return vec![text.to_string()];
    }
    let mut chunks = Vec::new();
    let mut cur = String::new();
    for line in text.lines() {
        let line_len = line.chars().count() + 1;
        if !cur.is_empty() && cur.chars().count() + line_len > max_chars {
            chunks.push(cur.trim_end().to_string());
            cur.clear();
        }
        cur.push_str(line);
        cur.push('\n');
    }
    if !cur.trim().is_empty() {
        chunks.push(cur.trim_end().to_string());
    }
    chunks
}

fn send_reply_chunks(token: &str, id: i64, msg: &str, app_url: Option<&str>) -> Result<(), String> {
    let chunks = chunk_message(msg, 3800);
    let last = chunks.len().saturating_sub(1);
    for (i, chunk) in chunks.into_iter().enumerate() {
        let mut payload = json!({
            "chat_id": id,
            "text": chunk,
            "link_preview_options": {"is_disabled": true}
        });
        if i == last && let Some(url) = app_url {
            payload["reply_markup"] = json!({
                "inline_keyboard": [[{
                    "text": "Open Vouy",
                    "web_app": {"url": url}
                }]]
            });
        }
        api(token, "sendMessage", payload)?;
    }
    Ok(())
}

pub fn load_saved_telegram_creds() -> Result<(String, i64), String> {
    let env_token = std::env::var("VOUY_TELEGRAM_TOKEN").unwrap_or_default();
    let env_owner = std::env::var("VOUY_TELEGRAM_OWNER")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0);
    if env_owner > 0 && env_token.contains(':') {
        return Ok((env_token, env_owner));
    }
    let path = crate::config::dir().join("telegram.json");
    let raw = std::fs::read_to_string(&path).map_err(|_| "Telegram is not configured yet. Connect it in Vouy Settings.".to_string())?;
    let val: Value = serde_json::from_str(&raw).map_err(|e| format!("Invalid telegram.json: {e}"))?;
    let token = val["token"].as_str().unwrap_or_default().trim().to_string();
    let owner = val["owner_id"]
        .as_str()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .or_else(|| val["owner_id"].as_i64())
        .or_else(|| val["owner"].as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        .or_else(|| val["owner"].as_i64())
        .unwrap_or(0);
    if owner <= 0 || !token.contains(':') {
        return Err("Telegram token or owner ID missing in ~/.vouy/telegram.json.".into());
    }
    Ok((token, owner))
}

pub fn send_telegram_proactive(text: Option<&str>, file_path: Option<&std::path::Path>) -> Result<(), String> {
    let (token, id) = load_saved_telegram_creds()?;
    if let Some(msg) = text.map(str::trim).filter(|s| !s.is_empty()) {
        send_reply_chunks(&token, id, msg, None)?;
    }
    if let Some(path) = file_path {
        if !path.is_file() {
            return Err(format!("Attachment not found: {}", path.display()));
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        let is_img = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif");
        let (method, field) = if is_img { ("sendPhoto", "photo") } else { ("sendDocument", "document") };
        let _ = api(&token, "sendChatAction", json!({"chat_id": id, "action": if is_img { "upload_photo" } else { "upload_document" }}));
        if !send_multipart(&token, method, id, field, path) {
            return Err(format!("Failed to upload {} to Telegram.", path.display()));
        }
    }
    Ok(())
}

const TELEGRAM_SYSTEM: &str = "You are Vouy, texting the user directly on Telegram. Talk like a sharp, friendly human teammate — direct, warm, natural, concise. No robotic filler or boilerplate. You have full access to the active project folder and tools. If you generate or inspect an image or document worth sending, include its exact path so it attaches automatically. You can also send proactive messages, reminders, images, or files anytime with `vouy telegram-send \"<message>\" --file <path>`.";

/// One poller per bot. Telegram drops one of two that poll at once and hands a
/// message to either, so a second one waits here until the first has ended.
/// The system releases the lock however the holder ends.
fn telegram_lock(token: &str) -> Result<std::fs::File, String> {
    use sha2_legacy::{Digest, Sha256};
    let id: String = Sha256::digest(token.as_bytes()).iter().take(6).map(|b| format!("{b:02x}")).collect();
    let dir = crate::config::dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(format!("telegram-{id}.lock"))).map_err(|e| e.to_string())?;
    if file.try_lock().is_err() {
        eprintln!("This bot is already running. Waiting for it to stop.");
        file.lock().map_err(|e| e.to_string())?;
    }
    Ok(file)
}

pub fn telegram() -> Result<(), String> {
    let token = std::env::var("VOUY_TELEGRAM_TOKEN").unwrap_or_default();
    let id = std::env::var("VOUY_TELEGRAM_OWNER")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0);
    if id <= 0
        || !token.contains(':')
        || !token
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b":-_".contains(&c))
    {
        return Err("Set VOUY_TELEGRAM_TOKEN and VOUY_TELEGRAM_OWNER (your numeric user ID).".into());
    }
    let _lock = telegram_lock(&token)?;
    let models = std::env::var("VOUY_TELEGRAM_MODELS").unwrap_or_default();
    let choices: Vec<String> = models
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let allow_all = std::env::var("VOUY_TELEGRAM_ALLOW_ALL").as_deref() == Ok("1");
    let app_url = std::env::var("VOUY_TELEGRAM_APP_URL").ok().filter(|s| s.starts_with("https://"));
    let mut model: Option<String> = None;
    let mut active_cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    if let Some((_, first)) = known_projects().first() {
        active_cwd = first.clone();
    }
    let mut offset = 0i64;
    let bot = api(&token, "getMe", json!({}))?;
    let _ = api(
        &token,
        "setMyCommands",
        json!({"commands":[
            {"command":"projects","description":"List your projects"},
            {"command":"use","description":"Switch active project"},
            {"command":"models","description":"Show available models"},
            {"command":"model","description":"Switch model"},
            {"command":"status","description":"Show current project and model"},
            {"command":"app","description":"Open the Vouy mini app"},
            {"command":"help","description":"Show quick tips"}
        ]}),
    );
    println!(
        "Listening as {} in {}. Ctrl+C stops the bridge.",
        bot["username"],
        active_cwd.display()
    );
    loop {
        let updates = match api(
            &token,
            "getUpdates",
            json!({"timeout":25,"limit":1,"offset":offset,"allowed_updates":["message"]}),
        ) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("{e}");
                std::thread::sleep(Duration::from_secs(10));
                continue;
            }
        };
        let Some(update) = updates.get(0) else {
            continue;
        };
        offset = update["update_id"]
            .as_i64()
            .ok_or("Missing Telegram update ID")?
            + 1;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let Some(text) = incoming(&update["message"], id, now) else {
            continue;
        };
        let send = |msg: &str| send_reply_chunks(&token, id, msg, app_url.as_deref());
        let projects = known_projects();
        let active_name = active_cwd.file_name().and_then(|n| n.to_str()).unwrap_or("home").to_string();

        let reply = if text == "/help" || text == "/start" {
            "Hey — just text me like you'd text a teammate.\n\nTag a project anytime with @name (like \"@vouy check tests\"). I'll send back images and files automatically when I make or find them.\n\n/projects  Your projects\n/use NAME  Switch project\n/models    Available models\n/model ID  Switch model\n/status    What I'm on right now\n/app       Open the mini app".into()
        } else if text == "/status" {
            let m = model.as_deref().unwrap_or("default");
            let perm = if allow_all { "full access" } else { "asks before sensitive actions" };
            format!("On {active_name} using {m} ({perm}).")
        } else if text == "/app" {
            match &app_url {
                Some(_) => "Here's the mini app:".into(),
                None => "Host dev/mobile over HTTPS and set VOUY_TELEGRAM_APP_URL to launch it here.".into(),
            }
        } else if text == "/projects" {
            if projects.is_empty() {
                format!("I'm in {active_name} right now. No other projects saved in Vouy yet.")
            } else {
                let mut lines = vec!["Projects I can jump into (@name or /use name):".to_string()];
                for (name, path) in &projects {
                    let mark = if path == &active_cwd { " (active)" } else { "" };
                    lines.push(format!("- {name}{mark}"));
                }
                lines.join("\n")
            }
        } else if let Some(target) = text.strip_prefix("/use ") {
            match find_project(&projects, target) {
                Some((name, path)) => {
                    active_cwd = path.clone();
                    format!("Got it, switched to {name}.")
                }
                None => "Didn't find that project — send /projects to see the list.".into(),
            }
        } else if text == "/models" {
            if choices.is_empty() {
                "Using all connected models. Send /model ID to pick one, or /model default to reset.".into()
            } else {
                format!("Currently on {}. Available: {}", model.as_deref().unwrap_or("default"), choices.join(", "))
            }
        } else if let Some(name) = text.strip_prefix("/model ") {
            let name = name.trim();
            if name == "default" {
                model = None;
                "Back on the default model.".to_string()
            } else if choices.is_empty() || choices.iter().any(|c| c == name) {
                model = Some(name.to_owned());
                format!("Switched to {name}.")
            } else {
                "Pick one from /models.".into()
            }
        } else {
            let raw = text.strip_prefix("/ask ").unwrap_or(text);
            let (tagged_dir, prompt) = extract_at_project(raw, &projects);
            if let Some(dir) = tagged_dir {
                active_cwd = dir;
                if prompt.is_empty() {
                    let name = active_cwd.file_name().and_then(|n| n.to_str()).unwrap_or("project");
                    send(&format!("On {name} now — what do you need?"))?;
                    continue;
                }
            }
            let prompt = prompt.trim();
            if prompt.is_empty() {
                continue;
            }
            let _ = api(&token, "sendChatAction", json!({"chat_id": id, "action": "typing"}));
            let _ = api(&token, "getUpdates", json!({"offset": offset, "limit": 1, "timeout": 0}));
            let mut cmd = crate::engine::command();
            cmd.current_dir(&active_cwd)
                .env_remove("VOUY_TELEGRAM_TOKEN")
                .args([
                    "ask",
                    if allow_all { "--allow-all" } else { "--ask" },
                    "--system",
                    TELEGRAM_SYSTEM,
                    "--no-color",
                    "--timeout",
                    "300",
                ]);
            if let Some(m) = &model {
                cmd.arg("--model").arg(m);
            }
            let out_text = match cmd.arg("--").arg(prompt).stdin(Stdio::null()).output() {
                Ok(o) if !o.stdout.is_empty() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
                Ok(o) if !o.stderr.is_empty() => {
                    let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    format!("Ran into an error: {}", err.lines().next().unwrap_or(&err))
                }
                _ => "Ran into a snag on that — check that your provider is connected in Vouy and try again.".into(),
            };
            let files = find_shareable_files(&out_text, &active_cwd);
            send(&out_text)?;
            for (is_img, path) in files {
                let (method, field) = if is_img { ("sendPhoto", "photo") } else { ("sendDocument", "document") };
                let _ = api(&token, "sendChatAction", json!({"chat_id": id, "action": if is_img { "upload_photo" } else { "upload_document" }}));
                let _ = send_multipart(&token, method, id, field, &path);
            }
            continue;
        };
        send(&reply)?;
    }
}

#[test]
fn chunks_long_telegram_replies() {
    let long = (0..100).map(|i| format!("Line {i}: some helpful output text")).collect::<Vec<_>>().join("\n");
    let parts = chunk_message(&long, 400);
    assert!(parts.len() > 2);
    assert!(parts.iter().all(|p| p.chars().count() <= 400));
}

#[test]
fn parses_at_project_mentions() {
    let projects = vec![
        ("vouy".into(), std::path::PathBuf::from("/tmp/vouy")),
        ("shiopa-app".into(), std::path::PathBuf::from("/tmp/shiopa-app")),
    ];
    let (dir, rest) = extract_at_project("@shiopa-app fix the crash", &projects);
    assert_eq!(dir, Some(std::path::PathBuf::from("/tmp/shiopa-app")));
    assert_eq!(rest, "fix the crash");
    let (dir2, rest2) = extract_at_project("hi there", &projects);
    assert_eq!(dir2, None);
    assert_eq!(rest2, "hi there");
}
#[test]
fn telegram_owner_only() {
    let mut m = json!({"chat":{"type":"private","id":45},"from":{"id":45,"is_bot":false},"date":10,"text":"/ask hello"});
    assert_eq!(incoming(&m, 45, 10), Some("/ask hello"));
    assert!(incoming(&m, 46, 10).is_none());
    assert!(incoming(&m, 45, 300).is_none());
    m["chat"]["type"] = json!("group");
    assert!(incoming(&m, 45, 10).is_none());
}

#[test]
fn connect_clients_exclude_duplicates() {
    let names: Vec<&str> = CLIENTS.iter().map(|c| c.name).collect();
    assert_eq!(names, vec!["Claude Code", "Antigravity", "OpenCode", "Muse Code"]);
    assert!(!names.contains(&"Codex CLI"));
    assert!(!names.contains(&"Grok Build"));
}

#[test]
fn launch_rejects_unknown_command() {
    assert!(launch("rm -rf /").is_err());
}

#[test]
fn resolve_binary_missing_returns_none() {
    assert!(resolve_binary("__vouy_nonexistent_cli_binary__").is_none());
}
