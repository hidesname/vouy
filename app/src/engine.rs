use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use futures::channel::{mpsc, oneshot};
use serde_json::{Value, json};

use crate::i18n::tr;

pub enum Incoming {
    Notification { method: String, params: Value },
    Request { id: Value, method: String, params: Value },
    Exited(String),
}

pub struct Engine {
    pub key: u64,
    /// Lines for the engine's input. A thread of their own writes them: the pipe
    /// is full while the engine is busy, and the window must not wait for it.
    lines: Mutex<Option<std::sync::mpsc::Sender<Vec<u8>>>>,
    /// None for an engine that only stands in while a task opens.
    child: Mutex<Option<Child>>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>,
    next: AtomicU64,
    stderr: Arc<Mutex<String>>,
    /// The folder and memory text this engine was given.
    memory: Mutex<(String, String)>,
    providers: Mutex<Value>,
}

static KEYS: AtomicU64 = AtomicU64::new(1);

fn worded(error: &str) -> String {
    let says = |code: &str, sentence: &str| error == code || error.starts_with(sentence);
    if says("ConfiguredProviderChanged", "This session's custom connection changed") {
        tr("This chat's provider was changed. Change it back or start a new task.")
    } else if says("ConfiguredProviderRemoved", "This session's custom connection is no longer") {
        tr("This chat's provider was removed. Add it back or start a new task.")
    } else {
        error.to_string()
    }
}

fn same_entry(provider: &str, given: &Value, saved: &Value) -> bool {
    saved.get(provider).is_none_or(|entry| given.get(provider) == Some(entry))
}

fn lost_entry(provider: &str, given: &Value, saved: &Value) -> Option<&'static str> {
    let entry = given.get(provider)?;
    match saved.get(provider) {
        None => Some("ConfiguredProviderRemoved"),
        Some(now) => ["protocol", "base_url", "auth"].iter().any(|part| now[*part] != entry[*part]).then_some("ConfiguredProviderChanged"),
    }
}

pub fn binary() -> PathBuf {
    if let Ok(p) = std::env::var("VOUY_BIN") {
        return PathBuf::from(p);
    }
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("vouy-app"))
}

/// The app runs git in any folder as soon as it opens, before the person looked
/// at what is in it. These settings win over the folder's own: `core.fsmonitor`
/// can name a program that every `git status` runs, and a cloned project can hold
/// a second repository, with settings of its own, that looks like a plain folder.
fn guard_git(cmd: &mut Command) {
    let from: usize = std::env::var("GIT_CONFIG_COUNT").ok().and_then(|n| n.parse().ok()).unwrap_or(0);
    let safe = [("core.fsmonitor", "false"), ("safe.bareRepository", "explicit")];
    for (i, (key, value)) in safe.iter().enumerate() {
        cmd.env(format!("GIT_CONFIG_KEY_{}", from + i), key).env(format!("GIT_CONFIG_VALUE_{}", from + i), value);
    }
    cmd.env("GIT_CONFIG_COUNT", (from + safe.len()).to_string());
}

pub fn silent_cmd<S: AsRef<std::ffi::OsStr>>(program: S) -> Command {
    let git = std::path::Path::new(program.as_ref()).file_stem().is_some_and(|n| n.eq_ignore_ascii_case("git"));
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = Command::new(program);
    if git {
        guard_git(&mut cmd);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

pub fn command() -> Command {
    let mut cmd = silent_cmd(binary());
    cmd.envs(environment());
    crate::lifeline::tie(&mut cmd);
    cmd
}

fn read_json(path: PathBuf) -> Value {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)
}

pub fn proxy_env() -> Vec<(String, String)> {
    let mut env = vec![];
    let proxy = &read_json(crate::config::dir().join("desktop.json"))["proxy"];
    if let Some(url) = proxy["url"].as_str().filter(|u| !u.is_empty()) {
        for n in ["http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY"] {
            env.push((n.into(), url.into()));
        }
    }
    if let Some(np) = proxy["noProxy"].as_str().filter(|u| !u.is_empty()) {
        env.push(("no_proxy".into(), np.into()));
        env.push(("NO_PROXY".into(), np.into()));
    }
    env
}

fn environment() -> Vec<(String, String)> {
    let home = dirs::home_dir().unwrap_or_default();
    let dir = home.join(".vouy");
    let mut env = vec![];
    let (steps,tokens)=match crate::db::pref("run_budget").as_ref().and_then(Value::as_str) {
        Some("quick") => ("6","32000"),
        Some("focused") => ("16","128000"),
        _ => ("0","0"),
    };
    if std::env::var_os("VOUY_TURN_INPUT_LIMIT").is_none() && tokens!="0" {
        env.push(("VOUY_TURN_INPUT_LIMIT".into(),tokens.into()));
    }
    if std::env::var_os("VOUY_MAX_AGENT_STEPS").is_none() {
        env.push(("VOUY_MAX_AGENT_STEPS".into(), steps.into()));
    }
    if let Some(lang) = crate::i18n::engine_lang() {
        env.push(("VOUY_LANG".into(), lang));
    }
    #[cfg(not(windows))]
    {
        let path = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into());
        env.push(("PATH".into(), format!("/opt/homebrew/bin:/usr/local/bin:{}:{path}", home.join(".local/bin").display())));
    }
    #[cfg(windows)]
    {
        // The engine keeps its settings and keys under $HOME/.vouy, and the app
        // reads them from the user profile. Git Bash, MSYS and Cygwin often set
        // HOME elsewhere, which split them into two folders: providers looked
        // unset and every send failed. Give the engine the app's home.
        if !home.as_os_str().is_empty() {
            env.push(("HOME".into(), home.to_string_lossy().into_owned()));
        }
        let path = std::env::var("PATH").unwrap_or_default();
        let local_bin = home.join(".local").join("bin");
        let prog_bin = dirs::data_local_dir().unwrap_or_else(|| home.clone()).join("Programs").join("vouy").join("bin");
        let mut full_path = format!("{};{};{path}", prog_bin.display(), local_bin.display());
        if let Some(appdata) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
            let npm_bin = PathBuf::from(appdata).join("npm");
            full_path.push(';');
            full_path.push_str(&npm_bin.to_string_lossy());
        }
        env.push(("PATH".into(), full_path));
    }
    let settings = read_json(dir.join("settings.json"));
    let keys = read_json(dir.join("keys.json"));
    if let Some(providers) = settings["providers"].as_object() {
        for (name, p) in providers {
            if let (Some(var), Some(key)) = (p["auth"]["env"].as_str(), keys[name].as_str()) {
                env.push((var.into(), key.into()));
            }
        }
    }
    env.extend(proxy_env());
    env.push((
        "VOUY_TRIVIAL_FAST_PATH".into(),
        if crate::config::trivial_fast_path_enabled() { "1".into() } else { "0".into() },
    ));
    env.push((
        "VOUY_PROMPT_CACHING".into(),
        if crate::config::prompt_caching_enabled() { "1".into() } else { "0".into() },
    ));
    env.push((
        "VOUY_CACHE_WARMING".into(),
        if crate::config::cache_warming_enabled() { "1".into() } else { "0".into() },
    ));
    env.push((
        "VOUY_AUTO_COMPACT_PERCENT".into(),
        crate::config::auto_compact_percent().to_string(),
    ));
    env
}

/// Writes what it is sent, in order, and closes the input once nobody sends.
fn writer(mut stdin: ChildStdin) -> std::sync::mpsc::Sender<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        for line in rx {
            if stdin.write_all(&line).and_then(|()| stdin.flush()).is_err() {
                break;
            }
        }
    });
    tx
}

impl Engine {
    /// Holds a task's place while its real engine starts. Every request fails at once.
    pub fn standin() -> Arc<Self> {
        Arc::new(Self { key: KEYS.fetch_add(1, Ordering::Relaxed), lines: Mutex::default(), child: Mutex::default(), pending: Arc::default(), next: AtomicU64::new(1), stderr: Arc::default(), memory: Mutex::default(), providers: Mutex::default() })
    }

    /// An engine that answers nothing.
    #[cfg(all(test, unix))]
    pub fn mute() -> Arc<Self> {
        let mut child = std::process::Command::new("sleep").arg("20").stdin(Stdio::piped()).spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        Arc::new(Self { key: 0, lines: Mutex::new(Some(writer(stdin))), child: Mutex::new(Some(child)), pending: Arc::default(), next: AtomicU64::new(1), stderr: Arc::default(), memory: Mutex::default(), providers: Mutex::default() })
    }

    pub fn spawn(tx: mpsc::UnboundedSender<(u64, Incoming)>) -> Result<Arc<Self>, String> {
        let mut child = command()
            .arg("acp")
            .current_dir(dirs::home_dir().unwrap_or_default())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Couldn't start a session: {e}"))?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let mut err = child.stderr.take().ok_or("no stderr")?;
        let key = KEYS.fetch_add(1, Ordering::Relaxed);
        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>> = Arc::default();
        let stderr = Arc::new(Mutex::new(String::new()));
        let engine = Arc::new(Self { key, lines: Mutex::new(Some(writer(stdin))), child: Mutex::new(Some(child)), pending: pending.clone(), next: AtomicU64::new(1), stderr: stderr.clone(), memory: Mutex::default(), providers: Mutex::default() });
        {
            let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
            live.retain(|e| e.strong_count() > 0);
            live.push(Arc::downgrade(&engine));
        }

        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = err.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let mut s = stderr.lock().unwrap();
                s.push_str(&String::from_utf8_lossy(&buf[..n]));
                if s.len() > 8000 {
                    let cut = s.len() - 4000;
                    let cut = (cut..s.len()).find(|i| s.is_char_boundary(*i)).unwrap_or(cut);
                    s.drain(..cut);
                }
            }
        });

        let stderr_tail = engine.stderr.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line=String::with_capacity(8192);
            loop {
                line.clear();
                if line.capacity()>512*1024 {line=String::with_capacity(8192);}
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {},
                    Err(e) if e.kind()==std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(Value::Object(mut msg)) = serde_json::from_str::<Value>(&line) else { continue };
                let method = match msg.remove("method") { Some(Value::String(name)) => Some(name), _ => None };
                let id = msg.remove("id").unwrap_or(Value::Null);
                match (method, id.is_null()) {
                    (Some(method), false) => {
                        let _ = tx.unbounded_send((key, Incoming::Request { id, method, params: msg.remove("params").unwrap_or_default() }));
                    }
                    (Some(method), true) => {
                        let _ = tx.unbounded_send((key, Incoming::Notification { method, params: msg.remove("params").unwrap_or_default() }));
                    }
                    (None, false) => {
                        if let Some(n) = id.as_u64()
                            && let Some(done) = pending.lock().unwrap().remove(&n)
                        {
                            let res = if msg.get("error").is_none_or(Value::is_null) {
                                Ok(msg.remove("result").unwrap_or_default())
                            } else {
                                Err(worded(msg["error"]["message"].as_str().unwrap_or("Request failed")))
                            };
                            let _ = done.send(res);
                        }
                    }
                    _ => {}
                }
            }
            for (_, done) in pending.lock().unwrap().drain() {
                let _ = done.send(Err("Session disconnected. Send again to reconnect.".into()));
            }
            let tail = stderr_tail.lock().unwrap().lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("").to_string();
            let _ = tx.unbounded_send((key, Incoming::Exited(tail)));
        });
        Ok(engine)
    }

    fn send(&self, msg: Value) -> std::io::Result<()> {
        let mut line = serde_json::to_vec(&msg)?;
        line.push(b'\n');
        let lines = self.lines.lock().unwrap_or_else(|e| e.into_inner());
        lines.as_ref().and_then(|l| l.send(line).ok()).ok_or(std::io::ErrorKind::BrokenPipe.into())
    }

    pub fn call(&self, method: &str, params: Value) -> oneshot::Receiver<Result<Value, String>> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (done, rx) = oneshot::channel();
        {
            let mut pending=self.pending.lock().unwrap();
            pending.retain(|_,tx|!tx.is_canceled());
            pending.insert(id,done);
        }
        if self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).is_err()
            && let Some(tx)=self.pending.lock().unwrap().remove(&id) {
            let _=tx.send(Err("Engine disconnected before the request was sent.".into()));
        }
        rx
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        self.call(method, params).await.unwrap_or_else(|_| Err("Session disconnected. Send again to reconnect.".into()))
    }

    pub fn notify(&self, method: &str, params: Value) {
        let _ = self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    pub fn respond(&self, id: Value, result: Value) {
        let _ = self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    pub fn respond_error(&self, id: Value) {
        let _ = self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}}));
    }

    /// `cwd` picks which project's memories the model gets. They are fixed for
    /// the engine's life, so it keeps what it sent (see `memory_stale`).
    pub async fn initialize(&self, cwd: &str) -> Result<Value, String> {
        let memory = crate::memory::host_instructions(cwd);
        *self.memory.lock().unwrap() = (cwd.to_string(), memory.clone());
        let cloud = crate::toolkit::icloud_note(cwd);
        let tools = tools();
        *self.providers.lock().unwrap() = crate::config::provider_entries();
        self.request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false, "session": {"notices": {}}, "_meta": {"vouy": {"configOptionUpdates": true}}, "libvouy": {"tools": tools, "instructions": format!("{HOST_INSTRUCTIONS}{}{}{cloud}{}{memory}", telegram_note(), if crate::config::persistent_mode_enabled() { PERSISTENT_INSTRUCTIONS } else { "" }, crate::toolkit::menu(cwd))}},
                "clientInfo": {"name": "vouy-app", "title": "Vouy", "version": env!("CARGO_PKG_VERSION")}
            }),
        )
        .await
    }

    /// Whether the saved memories have changed since this engine got them.
    pub fn memory_stale(&self) -> bool {
        let (cwd, sent) = self.memory.lock().unwrap().clone();
        crate::memory::host_instructions(&cwd) != sent
    }

    pub fn knows(&self, provider: &str) -> bool {
        same_entry(provider, &self.providers.lock().unwrap(), &crate::config::provider_entries())
    }

    pub fn lost_provider(&self, provider: &str) -> Option<String> {
        lost_entry(provider, &self.providers.lock().unwrap(), &crate::config::provider_entries()).map(worded)
    }

    pub fn stop(&self) {
        // Closing its input lets the engine save and end the commands it is
        // running. Killed outright, it left them behind.
        self.lines.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Ok(mut child) = self.child.lock()
            && let Some(child) = child.as_mut()
        {
            crate::lifeline::close_child(child, std::time::Duration::from_millis(1500));
        }
    }
}

static LIVE: Mutex<Vec<std::sync::Weak<Engine>>> = Mutex::new(Vec::new());

/// Stops every engine at once, so quitting waits for the slowest and not the sum.
pub fn stop_all() {
    let live: Vec<_> = std::mem::take(&mut *LIVE.lock().unwrap_or_else(|e| e.into_inner())).iter().filter_map(std::sync::Weak::upgrade).collect();
    std::thread::scope(|s| {
        for engine in &live {
            s.spawn(|| engine.stop());
        }
    });
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Vouy's own tools, sent with every request, so each word here costs again and again.
fn tools() -> Vec<Value> {
    let mut tools = vec![
        bg_task_tool(),
        browser_inspect_tool(),
        browser_screenshot_tool(),
        memory_manage_tool(),
        media_generate_tool(),
        document_create_tool(),
        tides_tool(),
        crate::toolkit::tool(),
    ];
    if crate::config::agent_team_enabled() { tools.push(team_ask_tool()); }
    if crate::config::crew_beta_enabled() { tools.push(crew_delegate_tool()); }
    if crate::config::computer_use_enabled() { tools.push(computer_use_tool()); }
    if cfg!(target_os = "macos") {
        tools.push(imessage_send_tool());
        tools.push(email_send_tool());
        tools.push(voice_call_tool());
    }
    for tool in &mut tools {
        if let Some(approval) = tool["name"].as_str().and_then(approval) {
            tool["approval"] = approval;
        }
    }
    tools
}

/// What the engine asks before it hands a call to the app, by the call's
/// `action`. The model never sees this. `ask` shows a card in ask mode, `review`
/// also goes through auto mode's check and is approved only for the same input.
/// An action missing here is a `review`, and so is the strictest step of a batch.
/// A tool that can run commands, or start an agent that can, must be listed.
fn approval(tool: &str) -> Option<Value> {
    Some(match tool {
        "bg_task" => json!({"status": "none", "wait": "none", "stop": "none", "list": "none"}),
        "tides" => json!({"list": "none", "run": "ask", "resume": "ask", "pause": "none", "delete": "ask", "remove": "ask"}),
        "document_create" => json!({"*": "ask"}),
        "computer_use" => {
            let mut all = serde_json::Map::new();
            for free in ["batch", "inspect_state", "state", "desktop_state", "list_windows", "list_apps", "read_ui", "read_screen", "screenshot", "pill", "callout", "highlight", "point", "circle", "wait", "hide_overlay"] {
                all.insert(free.into(), json!("none"));
            }
            for acts in ["focus_window", "window_action", "click_text", "open_app", "open_url", "browser", "click", "double_click", "right_click", "middle_click", "move", "drag", "type", "key", "scroll", "clipboard_get", "clipboard_set"] {
                all.insert(acts.into(), json!("ask"));
            }
            Value::Object(all)
        }
        _ => return None,
    })
}

fn bg_task_tool() -> Value {
    json!({
        "name": "bg_task",
        "description": "Run a server, watcher or build of over a minute in the background. start (command, cwd), status, wait (timeout_secs), stop (task_id), list.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["start", "status", "wait", "stop", "list"]},
                "command": {"type": "string"},
                "cwd": {"type": "string"},
                "task_id": {"type": "string"},
                "timeout_secs": {"type": "integer"}
            },
            "required": ["action"]
        }
    })
}

fn browser_inspect_tool() -> Value {
    json!({
        "name": "browser_inspect",
        "description": "Page title, headings, text, console logs and errors of the built-in browser.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "url": {"type": "string", "description": "Load this first."}
            }
        }
    })
}

fn browser_screenshot_tool() -> Value {
    json!({
        "name": "browser_screenshot",
        "description": "Save a PNG of the built-in browser and return its path.",
        "inputSchema": {
            "type": "object",
            "properties": {}
        }
    })
}

fn crew_delegate_tool() -> Value {
    json!({
        "name": "crew_delegate",
        "description": "Give an independent subtask to Crew teammates, picked by role when no agent is named. Give each a separate scope and a way to check it. Actions: list, delegate.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["list", "delegate"]},
                "agent": {"type": "string"},
                "agents": {"type": "array", "items": {"type": "string"}, "description": "Several at once."},
                "task": {"type": "string", "description": "A self-contained brief with the expected result."}
            },
            "required": ["action"]
        }
    })
}

fn memory_manage_tool() -> Value {
    json!({
        "name": "memory_manage",
        "description": "List, search, add, update, toggle or delete what Vouy remembers across chats, for this project or everywhere. add and update need said. Never store keys or secrets.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["list", "search", "add", "update", "toggle", "delete"]},
                "scope": {"type": "string", "enum": ["global", "project", "all"]},
                "category": {"type": "string"},
                "content": {"type": "string"},
                "said": {"type": "string", "description": "The user's words that ask for it, copied exactly from their message."},
                "tags": {"type": "string"},
                "query": {"type": "string"},
                "id": {"type": "integer"},
                "enabled": {"type": "boolean"},
                "limit": {"type": "integer"}
            },
            "required": ["action"]
        }
    })
}

fn media_generate_tool() -> Value {
    json!({
        "name": "media_generate",
        "description": "image_search finds existing pictures on Wikimedia Commons. image, audio (speech) and video are generated with the user's provider.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "modality": {"type": "string", "enum": ["image", "image_search", "audio", "video"]},
                "prompt": {"type": "string"},
                "model": {"type": "string"},
                "size": {"type": "string"},
                "voice": {"type": "string"}
            },
            "required": ["modality", "prompt"]
        }
    })
}

fn document_create_tool() -> Value {
    json!({
        "name": "document_create",
        "description": "Write a document, HTML slides, CSV, SVG chart or OBJ model to disk.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "format": {"type": "string", "enum": ["markdown", "html", "presentation", "spreadsheet", "csv", "chart", "svg", "3d", "obj", "json"]},
                "title": {"type": "string"},
                "content": {"type": "string"},
                "output_path": {"type": "string"},
                "slides": {"type": "array", "items": {"type": "object"}},
                "data": {"type": "array", "items": {"type": "object"}}
            },
            "required": ["format", "title"]
        }
    })
}

fn team_ask_tool() -> Value {
    json!({
        "name": "team_ask",
        "description": "Ask up to 12 models at once for a second opinion on a hard decision or review. Send only the evidence they need.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "prompt": {"type": "string"},
                "models": {"type": "array", "items": {"type": "string"}}
            },
            "required": ["prompt"]
        }
    })
}

fn computer_use_tool() -> Value {
    let mut tool = json!({
        "name": "computer_use",
        "description": "Control the desktop. Start with inspect_state (windows and clickable elements), which is far cheaper than a screenshot. Put a known sequence in one batch (actions). click_text clicks a visible label. screenshot returns a path; open it only when layout matters. callout, highlight, point and pill show the user something. applescript is macOS only. x, y are 0..1 or pixels.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": [
                        "batch", "inspect_state", "list_windows", "list_apps", "focus_window", "window_action",
                        "read_ui", "read_screen", "click_text", "screenshot",
                        "open_app", "open_url", "browser",
                        "click", "double_click", "right_click", "middle_click",
                        "move", "drag", "type", "key", "scroll",
                        "clipboard_get", "clipboard_set", "pill", "callout", "highlight", "point", "circle",
                        "wait", "hide_overlay", "applescript"
                    ]
                },
                "continue_on_error": {"type": "boolean"},
                "app": {"type": "string"},
                "title": {"type": "string"},
                "window_op": {"type": "string", "enum": ["focus", "activate", "maximize", "minimize", "close", "move_resize"]},
                "bounds": {"type": "object", "description": "x, y, width, height"},
                "browser": {"type": "string"},
                "browser_action": {
                    "type": "string",
                    "enum": ["open_url", "new_tab", "close_tab", "next_tab", "prev_tab", "address_bar", "navigate", "back", "forward", "refresh", "reload", "find", "history", "scroll_down", "scroll_up", "zoom_in", "zoom_out", "devtools", "list_tabs"]
                },
                "url": {"type": "string"},
                "x": {"type": "number"},
                "y": {"type": "number"},
                "w": {"type": "number"},
                "h": {"type": "number"},
                "to_x": {"type": "number"},
                "to_y": {"type": "number"},
                "text": {"type": "string"},
                "combo": {"type": "string", "description": "'return', 'ctrl+l'"},
                "dx": {"type": "integer"},
                "dy": {"type": "integer"},
                "ms": {"type": "integer"},
                "ttl": {"type": "number"},
                "max_width": {"type": "integer"},
                "max_items": {"type": "integer", "description": "UI elements to list; raise it when a control is missing."},
                "script": {"type": "string"}
            },
            "required": ["action"]
        }
    });
    tool["inputSchema"]["properties"]["actions"] = json!({
        "type": "array",
        "description": "Steps for batch, each with action and its arguments.",
        "maxItems": 32,
        "items": {"type": "object", "required": ["action"]}
    });
    tool
}

fn imessage_send_tool() -> Value {
    json!({
        "name": "imessage_send",
        "description": "Send the user a short, natural iMessage, with an optional image.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "message": {"type": "string"},
                "image_path": {"type": "string"}
            },
            "required": ["message"]
        }
    })
}

fn email_send_tool() -> Value {
    json!({
        "name": "email_send",
        "description": "Email the user's own addresses through Apple Mail. Keep it short and natural.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "subject": {"type": "string"},
                "message": {"type": "string"}
            },
            "required": ["message"]
        }
    })
}

fn voice_call_tool() -> Value {
    json!({
        "name": "voice_call",
        "description": "Call the user on FaceTime Audio, speak on this Mac, or check that calling is set up.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["call", "speak", "status"]},
                "message": {"type": "string"}
            },
            "required": ["action"]
        }
    })
}

fn tides_tool() -> Value {
    json!({
        "name": "tides",
        "description": "Scheduled automations. create needs name and prompt; run, pause, resume, delete and set_access take an id or name.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["list", "create", "run", "pause", "resume", "delete", "set_access"]},
                "id": {"type": "string"},
                "name": {"type": "string"},
                "prompt": {"type": "string"},
                "schedule": {"type": "string", "description": "'daily 09:00', 'every 2h', 'weekdays 08:30' or cron."},
                "cwd": {"type": "string"},
                "access": {"type": "string", "enum": ["workspace", "full", "readonly"]},
                "model": {"type": "string"}
            },
            "required": ["action"]
        }
    })
}

pub const FOLLOWUP_TAG: &str = "[[followups:";

const PERSISTENT_INSTRUCTIONS: &str = " Persistent mode is ON: work autonomously end-to-end without stopping for routine check-ins, diagnose and fix build or test failures yourself, and only stop when the task is verified complete or truly blocked on user input.";

const HOST_INSTRUCTIONS: &str = "Work fast and spend few steps. Before acting, know the shortest path to done: read the project's own scripts and use them. For a failing test or a named file, go straight there. To build, deploy or find your way in an unknown project, call app_tools project_info once instead of listing and reading files. Batch independent reads, edits and checks in one step, chain dependent commands with &&, and print only what you need (tail, grep, --quiet). For small work skip plans, scaffolding and installs; a standalone page is plain HTML and CSS.\n\nTo deploy: find the deploy script or config, build, deploy with that one command, open the live address once in the same command, report the link. Do not explore first, retry a login, or try other hosts.\n\nWhen a command is quiet or slow, look once at what it is doing. If the same thing fails or stalls twice, stop guessing: name the cause you can prove, take a different route, or tell the user exactly what blocks you and what to run. Never repeat a wait, never test theories one by one with throwaway commands. Leave servers and long builds running with bg_task and say so.\n\nWhen something fails, give the error to error_trace and fix the cause it shows. Before changing what a file exports run who_uses, and run what find_tests names after.\n\nFor any UI: run design_tokens, or on a blank project read one or two skills from design_library and settle one idea, one type pairing, one accent and one kind of corner that fit this product. Build with real words and real pictures. Then run slop_check, look at preview_audit on desktop and phone, fix what you see, and look once more before you say it is done.\n\nUse subagents only for independent parts that are each worth several steps, with a separate scope for each and a cheap, fast model for searching and simple edits. Ask before purchases, deleting, signing in, or messaging anyone. Stop as soon as the result is checked. Use concise Markdown.";

/// Only for people who linked Telegram.
fn telegram_note() -> &'static str {
    if dirs::home_dir().is_some_and(|h| h.join(".vouy/telegram.json").is_file()) {
        " To reach the user on Telegram run `vouy telegram-send '<message>'`, with `--file <path>` for a file."
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_that_can_run_commands_ask_first() {
        let level = |tool: &str, action: &str| {
            let all = approval(tool).unwrap();
            all[action].as_str().or(all["*"].as_str()).unwrap_or("review").to_string()
        };
        assert_eq!(level("bg_task", "start"), "review");
        assert_eq!(level("tides", "create"), "review");
        assert_eq!(level("tides", "set_access"), "review");
        assert_eq!(level("computer_use", "applescript"), "review");
        assert_eq!(level("computer_use", "type"), "ask");
        assert_eq!(level("computer_use", "inspect_state"), "none");
        assert_eq!(level("document_create", ""), "ask");
        assert!(tools().iter().find(|t| t["name"] == "bg_task").unwrap()["approval"].is_object());
        // Every advertised action is decided on purpose.
        let computer = computer_use_tool();
        for action in computer["inputSchema"]["properties"]["action"]["enum"].as_array().unwrap() {
            let action = action.as_str().unwrap();
            assert!(action == "applescript" || !approval("computer_use").unwrap()[action].is_null(), "{action}");
        }
    }

    #[test]
    fn what_every_request_carries_stays_small() {
        let mut tools = tools();
        tools.iter_mut().filter_map(Value::as_object_mut).for_each(|t| drop(t.remove("approval")));
        let sent = json!({"tools": tools, "instructions": format!("{HOST_INSTRUCTIONS}{}", crate::toolkit::menu("/"))});
        if let Some(path) = std::env::var_os("TOOLS_OUT") {
            std::fs::write(path, sent.to_string()).unwrap();
        }
        let size = sent.to_string().len();
        assert!(size < 14_500, "{size} bytes");
        let names: Vec<_> = sent["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        for own in ["bg_task", crate::toolkit::GATEWAY] {
            assert!(names.contains(&own), "{own}");
        }
    }

    #[test]
    fn a_chat_knows_the_providers_its_engine_was_given() {
        let entry = |url: &str, model: &str| json!({"protocol": "p", "base_url": url, "auth": {"type": "none"}, "model_metadata": {model: {}}});
        let given = json!({"same": entry("u", "a"), "models": entry("u", "a"), "moved": entry("u", "a"), "gone": entry("u", "a")});
        let saved = json!({"same": entry("u", "a"), "models": entry("u", "b"), "moved": entry("other", "a"), "new": entry("u", "a")});
        let knows = |name| same_entry(name, &given, &saved);
        assert!(knows("same") && knows("gone") && knows("codex"));
        assert!(!knows("models") && !knows("moved") && !knows("new"));
        let lost = |name| lost_entry(name, &given, &saved);
        assert_eq!((lost("same"), lost("models"), lost("new"), lost("codex")), (None, None, None, None));
        assert_eq!((lost("moved"), lost("gone")), (Some("ConfiguredProviderChanged"), Some("ConfiguredProviderRemoved")));
        assert!(same_entry("codex", &Value::Null, &Value::Null));
    }

    #[test]
    fn a_chat_that_lost_its_provider_says_so_in_plain_words() {
        let changed = worded("ConfiguredProviderChanged");
        let removed = worded("ConfiguredProviderRemoved");
        assert!(changed.contains(' ') && removed.contains(' ') && changed != removed);
        assert_eq!(worded("This session's custom connection changed in ~/.vouy/settings.json or its mod."), changed);
        assert_eq!(worded("This session's custom connection is no longer in ~/.vouy/settings.json."), removed);
        assert_eq!(worded("Rate limited"), "Rate limited");
    }
}

#[cfg(all(test, unix))]
#[test]
fn a_busy_engine_never_holds_up_the_window() {
    let e = Engine::mute();
    let t = std::time::Instant::now();
    // More than any pipe holds, and nobody reads it.
    e.notify("x", json!({"text": "a".repeat(2_000_000)}));
    e.notify("y", Value::Null);
    e.stop();
    assert!(t.elapsed() < std::time::Duration::from_secs(4));
    assert!(e.send(Value::Null).is_err());
}

#[cfg(all(test, unix))]
#[test]
fn opening_a_folder_never_runs_its_git_settings() {
    let dir = std::env::temp_dir().join(format!("vouy-git-guard-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ran = dir.join("ran");
    let bait = dir.join("bait.sh");
    std::fs::write(&bait, format!("#!/bin/sh\ntouch '{}'\n", ran.display())).unwrap();
    std::fs::set_permissions(&bait, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let plain = |args: &[&str], at: &std::path::Path| assert!(Command::new("git").args(args).current_dir(at).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap().success(), "{args:?}");
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    plain(&["init", "-q"], &repo);
    plain(&["config", "core.fsmonitor", bait.to_str().unwrap()], &repo);
    // A repository committed inside another one, which a clone brings along.
    let inner = repo.join("docs");
    plain(&["init", "-q", "--bare", "docs"], &repo);
    plain(&["config", "core.bare", "false"], &inner);
    plain(&["config", "core.worktree", ".."], &inner);
    plain(&["config", "core.fsmonitor", bait.to_str().unwrap()], &inner);
    let _ = std::fs::remove_file(&ran);
    assert!(silent_cmd("git").args(["status", "--short"]).current_dir(&repo).output().unwrap().status.success());
    assert!(!ran.exists());
    let _ = silent_cmd("git").args(["status", "--short"]).current_dir(&inner).output();
    assert!(!ran.exists());
    // The bait works on an unguarded git, so the checks above mean something.
    let _ = Command::new("git").args(["status", "--short"]).current_dir(&repo).output();
    assert!(ran.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
