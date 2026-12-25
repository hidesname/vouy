use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};

use crate::engine;
use crate::i18n::tr;
use crate::tf;

const LABEL: &str = "uy.vo.vouy.tides";
const TIDE_MAX_AGENT_STEPS: &str = "20";
const RATE_LIMIT_THRESHOLD: u32 = 3;
const RATE_LIMIT_BASE_BACKOFF_MS: u64 = 5 * 60 * 1000;
const RATE_LIMIT_MAX_BACKOFF_MS: u64 = 60 * 60 * 1000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct BackoffState {
    consecutive_rate_limits: u32,
    skip_until_ms: u64,
}

#[derive(Default)]
struct RateLimitBreaker {
    by_tide: HashMap<String, BackoffState>,
}

impl RateLimitBreaker {
    fn should_skip(&self, tide_id: &str, now_ms: u64) -> bool {
        self.by_tide.get(tide_id).is_some_and(|s| now_ms < s.skip_until_ms)
    }

    fn record_success(&mut self, tide_id: &str) {
        self.by_tide.remove(tide_id);
    }

    fn record_error(&mut self, tide_id: &str, err: &str, now_ms: u64) -> bool {
        if !is_rate_limit_error(err) {
            if let Some(state) = self.by_tide.get_mut(tide_id) {
                state.consecutive_rate_limits = 0;
            }
            return false;
        }
        let state = self.by_tide.entry(tide_id.to_string()).or_default();
        state.consecutive_rate_limits = state.consecutive_rate_limits.saturating_add(1);
        if state.consecutive_rate_limits >= RATE_LIMIT_THRESHOLD {
            let exp = (state.consecutive_rate_limits - RATE_LIMIT_THRESHOLD).min(4);
            let backoff = RATE_LIMIT_BASE_BACKOFF_MS.saturating_mul(1u64 << exp).min(RATE_LIMIT_MAX_BACKOFF_MS);
            state.skip_until_ms = now_ms.saturating_add(backoff);
            return true;
        }
        false
    }
}

fn is_rate_limit_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("rate_limited")
        || lower.contains("rate limit")
        || lower.contains("too many requests")
        || lower.contains("429")
}

fn rate_limit_breaker() -> &'static Mutex<RateLimitBreaker> {
    static BREAKER: OnceLock<Mutex<RateLimitBreaker>> = OnceLock::new();
    BREAKER.get_or_init(|| Mutex::new(RateLimitBreaker::default()))
}

fn breaker_should_skip(tide_id: &str, now: u64) -> bool {
    rate_limit_breaker().lock().map(|b| b.should_skip(tide_id, now)).unwrap_or(false)
}

fn breaker_record_success(tide_id: &str) {
    if let Ok(mut b) = rate_limit_breaker().lock() {
        b.record_success(tide_id);
    }
}

fn breaker_record_error(tide_id: &str, err: &str, now: u64) -> bool {
    rate_limit_breaker().lock().map(|mut b| b.record_error(tide_id, err, now)).unwrap_or(false)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tide {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub workspace: String,
    pub model: Option<String>,
    pub access: String,
    pub schedule: String,
    pub paused: bool,
    pub next_run_ms: Option<u64>,
    pub last_run_ms: Option<u64>,
    pub last_session: Option<String>,
    pub last_status: Option<String>,
}

impl Tide {
    fn parse(v: &Value) -> Option<Self> {
        let text = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        Some(Self {
            id: text("id")?,
            name: text("name").unwrap_or_default(),
            prompt: text("prompt").unwrap_or_default(),
            workspace: text("workspace").unwrap_or_default(),
            model: text("model"),
            access: text("access").unwrap_or_else(|| "read".into()),
            schedule: text("schedule").unwrap_or_default(),
            paused: v["paused"].as_bool().unwrap_or(false),
            next_run_ms: v["nextRunMs"].as_u64(),
            last_run_ms: v["lastRunMs"].as_u64(),
            last_session: text("lastSession"),
            last_status: text("lastStatus"),
        })
    }

    pub fn running(&self) -> bool {
        self.last_status.as_deref() == Some("running")
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn cli(args: &[&str]) -> Result<Value, String> {
    let out = engine::command().arg("tides").args(args).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = err.trim().trim_start_matches("vouy tides:").trim();
        return Err(if msg.is_empty() { tr("The Tide could not be saved") } else { msg.to_string() });
    }
    serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
}

pub fn list() -> Vec<Tide> {
    let Ok(v) = cli(&["list", "--json"]) else { return vec![] };
    v["tides"].as_array().into_iter().flatten().filter_map(Tide::parse).collect()
}

pub fn create(name: &str, prompt: &str, folder: &str, model: Option<&str>, access: &str, schedule: &str) -> Result<(), String> {
    let prompt = prompt.trim().trim_start_matches('-').trim();
    if prompt.is_empty() {
        return Err(tr("A prompt is required"));
    }
    let mut args = vec!["add", prompt, "--name", name, "--folder", folder, "--access", access, "--every", schedule];
    if let Some(m) = model.filter(|m| !m.is_empty()) {
        args.extend(["--model", m]);
    }
    cli(&args).map(|_| ())
}

pub fn set_access(id: &str, access: &str) -> Result<(), String> {
    cli(&["access", id, access]).map(|_| ())
}

pub fn remove(id: &str) -> Result<(), String> {
    cli(&["rm", id]).map(|_| ())
}

pub fn set_paused(id: &str, paused: bool) -> Result<(), String> {
    cli(&[if paused { "pause" } else { "resume" }, id]).map(|_| ())
}

pub fn run_now(id: &str) -> Result<(), String> {
    let status = engine::command().args(["tides", "run", id]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map_err(|e| e.to_string())?;
    if status.success() { Ok(()) } else { Err(tr("The Tide could not run")) }
}

pub fn describe(schedule: &str) -> String {
    if let Some(time) = schedule.strip_prefix("daily ") {
        return tf!("Every day at {time}", time = time);
    }
    let Some(unit) = schedule.chars().last() else {
        return schedule.to_string();
    };
    let digits = &schedule[..schedule.len() - unit.len_utf8()];
    let Ok(n) = digits.parse::<u64>() else {
        return schedule.to_string();
    };
    if n == 0 {
        return schedule.to_string();
    }
    match (unit, n) {
        ('s', _) => tf!("Every {n} seconds", n = n),
        ('m', 1) => tr("Every minute"),
        ('m', _) => tf!("Every {n} minutes", n = n),
        ('h', 1) => tr("Every hour"),
        ('h', _) => tf!("Every {n} hours", n = n),
        ('d', 1) => tr("Every day"),
        ('d', _) => tf!("Every {n} days", n = n),
        _ => schedule.to_string(),
    }
}

fn span(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..60 => tr("now"),
        60..3600 => tf!("{n}m", n = s / 60),
        3600..86400 => tf!("{n}h", n = s / 3600),
        _ => tf!("{n}d", n = s / 86400),
    }
}

pub fn next_text(t: &Tide) -> String {
    if t.paused {
        return tr("Paused");
    }
    if t.running() {
        return tr("Running now");
    }
    match t.next_run_ms {
        Some(ms) if ms > now_ms() + 60_000 => tf!("Next run in {time}", time = span(ms - now_ms())),
        Some(_) => tr("Next run soon"),
        None => String::new(),
    }
}

pub fn last_text(t: &Tide) -> Option<String> {
    let at = t.last_run_ms?;
    let time = span(now_ms().saturating_sub(at));
    match t.last_status.as_deref() {
        Some("running") => None,
        Some("failed") => Some(tf!("Last run failed {time} ago", time = time)),
        _ => Some(tf!("Last run {time} ago", time = time)),
    }
}

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_default()
}

struct Rpc {
    stdin: std::process::ChildStdin,
    lines: std::io::Lines<BufReader<std::process::ChildStdout>>,
    next: u64,
    access: String,
}

impl Rpc {
    fn send(&mut self, msg: Value) {
        let mut line = serde_json::to_vec(&msg).unwrap_or_default();
        line.push(b'\n');
        let _ = self.stdin.write_all(&line);
        let _ = self.stdin.flush();
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next;
        self.next += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        while let Some(line) = self.lines.next() {
            let Ok(line) = line else { break };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
            if let Some(m) = msg["method"].as_str() {
                if !msg["id"].is_null() {
                    self.answer(msg["id"].clone(), m, &msg["params"]);
                }
                continue;
            }
            if msg["id"].as_u64() == Some(id) {
                return if msg["error"].is_null() { Ok(msg["result"].clone()) } else { Err(msg["error"]["message"].as_str().unwrap_or("Request failed").to_string()) };
            }
        }
        Err(tr("Session ended unexpectedly."))
    }

    fn answer(&mut self, id: Value, method: &str, params: &Value) {
        if method != "session/request_permission" {
            self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}}));
            return;
        }
        let safe = allowed(&self.access, params["toolCall"]["kind"].as_str());
        let pick = params["options"].as_array().into_iter().flatten().find(|o| o["kind"].as_str() == Some(if safe { "allow_once" } else { "reject_once" }));
        let outcome = match pick.and_then(|o| o["optionId"].as_str()) {
            Some(option) => json!({"outcome": "selected", "optionId": option}),
            None => json!({"outcome": "cancelled"}),
        };
        self.send(json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}}));
    }
}

pub fn allowed(access: &str, kind: Option<&str>) -> bool {
    match access {
        "full" => true,
        "edit" => matches!(kind, Some("read" | "search" | "fetch" | "think" | "edit" | "delete" | "move")),
        _ => matches!(kind, Some("read" | "search" | "fetch" | "think")),
    }
}

pub fn access_label(access: &str) -> String {
    tr(match access {
        "full" => "Full access",
        "edit" => "Can edit files",
        _ => "Read only",
    })
}

fn run_turn(t: &Tide, session: &mut String) -> Result<(), String> {
    let mut cmd = engine::command();
    cmd.arg("acp").current_dir(home()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    if std::env::var_os("VOUY_MAX_AGENT_STEPS").is_none() {
        cmd.env("VOUY_MAX_AGENT_STEPS", TIDE_MAX_AGENT_STEPS);
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let mut rpc = Rpc { stdin, lines: BufReader::new(stdout).lines(), next: 1, access: t.access.clone() };
    let result = (|| {
        rpc.call(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
                "clientInfo": {"name": "vouy-tides", "title": "Vouy Tides", "version": env!("CARGO_PKG_VERSION")}
            }),
        )?;
        let created = rpc.call("session/new", json!({"cwd": t.workspace, "mcpServers": [], "_meta": {"vouy": {"profileMcpServers": true}}}))?;
        let sid = created["sessionId"].as_str().ok_or("no session")?.to_string();
        *session = sid.clone();
        let model = t.model.as_deref().filter(|m| !m.is_empty());
        let option = created["configOptions"].as_array().into_iter().flatten().find(|c| c["category"].as_str() == Some("model"));
        if let (Some(model), Some(option)) = (model, option.and_then(|c| c["id"].as_str())) {
            let _ = rpc.call("session/set_config_option", json!({"sessionId": sid, "configId": option, "value": model}));
        }
        let _ = rpc.call("_vouy/session/rename", json!({"sessionId": sid, "title": t.name}));
        rpc.call("session/prompt", json!({"sessionId": sid, "prompt": [{"type": "text", "text": t.prompt}]}))
    })();
    let _ = child.kill();
    let _ = child.wait();
    result.map(|_| ())
}

fn parse_notifications_pref(val: Option<&Value>) -> bool {
    match val {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            !(trimmed.eq_ignore_ascii_case("false")
                || trimmed == "0"
                || trimmed.eq_ignore_ascii_case("off")
                || trimmed.eq_ignore_ascii_case("no"))
        }
        Some(Value::Number(n)) => n.as_i64() != Some(0),
        _ => true,
    }
}

fn notifications_enabled() -> bool {
    let val = crate::db::pref("notifications");
    parse_notifications_pref(val.as_ref())
}

fn last_event_path() -> PathBuf {
    home().join(".vouy/monitors/last_event.json")
}

fn write_last_event(id: &str, name: &str, ok: bool, ts: u64) {
    let path = last_event_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let payload = json!({
        "id": id,
        "name": name,
        "ok": ok,
        "ts": ts,
    });
    if let Ok(text) = serde_json::to_string(&payload) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, &text).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
            return;
        }
        let _ = std::fs::write(path, text);
    }
}

#[cfg(test)]
fn parse_recent_event(raw: &str) -> Option<(String, String, bool, u64)> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let id = v["id"].as_str().map(str::trim).filter(|s| !s.is_empty())?.to_string();
    let name = v["name"].as_str()?.to_string();
    let ok = v["ok"].as_bool()?;
    let ts = v["ts"].as_u64()?;
    Some((id, name, ok, ts))
}

fn tide_to_json(t: &Tide) -> Value {
    json!({
        "id": t.id,
        "name": t.name,
        "prompt": t.prompt,
        "workspace": t.workspace,
        "model": t.model,
        "access": t.access,
        "schedule": t.schedule,
        "paused": t.paused,
        "nextRunMs": t.next_run_ms,
        "lastRunMs": t.last_run_ms,
        "lastSession": t.last_session,
        "lastStatus": t.last_status,
    })
}

pub fn handle_agent_tool(args: &Value) -> Value {
    let action = args["action"].as_str().unwrap_or("").trim().to_ascii_lowercase();
    match action.as_str() {
        "list" => {
            let items: Vec<Value> = list().iter().map(tide_to_json).collect();
            json!({ "ok": true, "tides": items })
        }
        "create" => {
            let Some(prompt) = args["prompt"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                return json!({ "ok": false, "error": "Missing required field: prompt" });
            };
            let name = args["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| prompt.chars().take(50).collect());
            let folder = args["folder"]
                .as_str()
                .or_else(|| args["workspace"].as_str())
                .or_else(|| args["cwd"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| home().to_string_lossy().to_string());
            let model = args["model"].as_str().map(str::trim).filter(|s| !s.is_empty());
            let access_raw = args["access"]
                .as_str()
                .map(|s| s.trim().to_ascii_lowercase());
            let access = match access_raw.as_deref() {
                Some("edit") => "edit",
                Some("full") => "full",
                _ => "read",
            };
            let schedule = args["schedule"]
                .as_str()
                .or_else(|| args["every"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("1d");
            match create(&name, prompt, &folder, model, access, schedule) {
                Ok(()) => {
                    ensure_runner();
                    json!({
                        "ok": true,
                        "name": name,
                        "folder": folder,
                        "access": access,
                        "schedule": schedule,
                    })
                }
                Err(e) => json!({ "ok": false, "error": e }),
            }
        }
        "run" => {
            let Some(id) = args["id"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                return json!({ "ok": false, "error": "Missing required field: id" });
            };
            match run_now(id) {
                Ok(()) => json!({ "ok": true, "id": id }),
                Err(e) => json!({ "ok": false, "error": e }),
            }
        }
        "pause" => {
            let Some(id) = args["id"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                return json!({ "ok": false, "error": "Missing required field: id" });
            };
            match set_paused(id, true) {
                Ok(()) => json!({ "ok": true, "id": id, "paused": true }),
                Err(e) => json!({ "ok": false, "error": e }),
            }
        }
        "resume" => {
            let Some(id) = args["id"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                return json!({ "ok": false, "error": "Missing required field: id" });
            };
            match set_paused(id, false) {
                Ok(()) => json!({ "ok": true, "id": id, "paused": false }),
                Err(e) => json!({ "ok": false, "error": e }),
            }
        }
        "delete" | "remove" => {
            let Some(id) = args["id"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                return json!({ "ok": false, "error": "Missing required field: id" });
            };
            match remove(id) {
                Ok(()) => json!({ "ok": true, "id": id, "deleted": true }),
                Err(e) => json!({ "ok": false, "error": e }),
            }
        }
        "set_access" => {
            let Some(id) = args["id"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                return json!({ "ok": false, "error": "Missing required field: id" });
            };
            let mode_raw = args["access"]
                .as_str()
                .or_else(|| args["mode"].as_str())
                .map(|s| s.trim().to_ascii_lowercase());
            let mode = match mode_raw.as_deref() {
                Some("read") => "read",
                Some("edit") => "edit",
                Some("full") => "full",
                _ => {
                    return json!({ "ok": false, "error": "Invalid or missing access mode (expected read, edit, or full)" });
                }
            };
            match set_access(id, mode) {
                Ok(()) => json!({ "ok": true, "id": id, "access": mode }),
                Err(e) => json!({ "ok": false, "error": e }),
            }
        }
        other => json!({ "ok": false, "error": format!("Unknown tides action: {other}") }),
    }
}

fn execute(t: &Tide) {
    let _ = cli(&["start", &t.id]);
    let mut session = String::new();
    let result = run_turn(t, &mut session);
    let ok = result.is_ok();
    let ts = now_ms();
    match &result {
        Ok(()) => breaker_record_success(&t.id),
        Err(err) => {
            breaker_record_error(&t.id, err, ts);
        }
    }
    let status = if ok { "ok" } else { "failed" };
    let _ = cli(&["finish", &t.id, "--session", &session, "--status", status]);
    write_last_event(&t.id, &t.name, ok, ts);
    if notifications_enabled() {
        crate::notices::tide_ran(&t.name, ok, &session);
    }
}

fn settle(id: &str) -> Result<Value, String> {
    cli(&["finish", id, "--session", "", "--status", "failed"])
}

fn lock_file() -> Option<std::fs::File> {
    let dir = home().join(".vouy");
    let _ = std::fs::create_dir_all(&dir);
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("tides.lock")).ok()?;
    file.try_lock().ok()?;
    Some(file)
}

#[cfg(unix)]
fn parent() -> u32 {
    std::os::unix::process::parent_id()
}

#[cfg(not(unix))]
fn parent() -> u32 {
    0
}

fn serve(with_app: bool, background: bool) -> i32 {
    // After a quick restart the previous runner can hold the lock for a moment.
    let tries = if with_app { 12 } else { 1 };
    let Some(_lock) = (0..tries).find_map(|n| {
        if n > 0 {
            std::thread::sleep(Duration::from_millis(500));
        }
        lock_file()
    }) else {
        return 0;
    };
    let first = parent();
    for t in list().iter().filter(|t| t.running()) {
        let _ = settle(&t.id);
    }
    let mut ticks: u64 = 0;
    loop {
        if with_app && parent() != first {
            return 0;
        }
        let bridge_on = cfg!(target_os = "macos") && crate::imessage_bridge::enabled();
        if !bridge_on || ticks % 4 == 0 {
            if let Ok(v) = cli(&["due"]) {
                let now = now_ms();
                for t in v["tides"].as_array().into_iter().flatten().filter_map(Tide::parse) {
                    if breaker_should_skip(&t.id, now) {
                        let _ = settle(&t.id);
                        continue;
                    }
                    std::thread::spawn(move || execute(&t));
                }
            }
        }
        if bridge_on {
            crate::imessage_bridge::poll_once();
        }
        ticks = ticks.wrapping_add(1);
        for _ in 0..if bridge_on { 5 } else { 20 } {
            // Turned off. Nothing else stops a runner that Windows started at sign-in.
            if background && !marker_path().exists() {
                return 0;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

pub fn run_if_requested(args: &[String]) -> Option<i32> {
    if args.get(1).map(String::as_str) != Some("tides") {
        return None;
    }
    match args.get(2).map(String::as_str) {
        Some("serve") => Some(serve(args.iter().any(|a| a == "--with-app"), args.iter().any(|a| a == "--background"))),
        Some("run") => {
            let id = args.get(3)?;
            let Some(t) = list().into_iter().find(|t| &t.id == id) else {
                eprintln!("vouy tides: {}", tr("No Tide has that id"));
                return Some(1);
            };
            execute(&t);
            Some(0)
        }
        _ => None,
    }
}

pub fn ensure_runner() {
    if list().is_empty() && !(cfg!(target_os = "macos") && crate::imessage_bridge::enabled()) {
        return;
    }
    let mut slot = RUNNER.lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_mut().is_some_and(|child| matches!(child.try_wait(), Ok(None))) {
        return;
    }
    let mut cmd = engine::command();
    cmd.args(["tides", "serve", "--with-app"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    *slot = cmd.spawn().ok();
}

static RUNNER: std::sync::Mutex<Option<std::process::Child>> = std::sync::Mutex::new(None);

/// Stops the runner this app started. A background one belongs to the system
/// and keeps going.
pub fn stop_runner() {
    if let Some(mut child) = RUNNER.lock().unwrap_or_else(|e| e.into_inner()).take() {
        crate::lifeline::stop_child(&mut child, true, Duration::from_millis(1500));
    }
}

pub fn background_supported() -> bool {
    cfg!(any(target_os = "macos", target_os = "linux", windows))
}

fn plist_path() -> PathBuf {
    home().join("Library/LaunchAgents").join(format!("{LABEL}.plist"))
}

fn unit_path() -> PathBuf {
    home().join(".config/systemd/user").join(format!("{LABEL}.service"))
}

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

fn marker_path() -> PathBuf {
    home().join(".vouy/tides-background")
}

pub fn background_enabled() -> bool {
    if cfg!(target_os = "macos") {
        plist_path().exists()
    } else if cfg!(target_os = "linux") {
        unit_path().exists()
    } else {
        background_supported() && marker_path().exists()
    }
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn plist() -> String {
    let bin = xml(&engine::binary().to_string_lossy());
    let log = xml(&home().join(".vouy/tides.log").to_string_lossy());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n<key>Label</key><string>{LABEL}</string>\n<key>ProgramArguments</key><array><string>{bin}</string><string>tides</string><string>serve</string></array>\n<key>RunAtLoad</key><true/>\n<key>KeepAlive</key><true/>\n<key>ProcessType</key><string>Background</string>\n<key>StandardOutPath</key><string>{log}</string>\n<key>StandardErrorPath</key><string>{log}</string>\n</dict>\n</plist>\n"
    )
}

fn unit() -> String {
    let bin = std::env::var("APPIMAGE")
        .ok()
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| engine::binary().to_string_lossy().into_owned())
        .replace('"', "\\\"");
    format!("[Unit]\nDescription=Vouy Tides\nAfter=network-online.target\n\n[Service]\nExecStart=\"{bin}\" tides serve\nRestart=always\nRestartSec=10\n\n[Install]\nWantedBy=default.target\n")
}

fn quiet(cmd: &str, args: &[&str]) -> bool {
    crate::engine::silent_cmd(cmd).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

fn launchctl(args: &[&str]) {
    quiet("launchctl", args);
}

fn domain() -> String {
    let uid = std::process::Command::new("id").arg("-u").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    format!("gui/{uid}")
}

fn remove_file(path: &std::path::Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

pub fn set_background(on: bool) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        let path = plist_path();
        let target = format!("{}/{LABEL}", domain());
        if on {
            std::fs::create_dir_all(path.parent().ok_or("no folder")?).map_err(|e| e.to_string())?;
            std::fs::write(&path, plist()).map_err(|e| e.to_string())?;
            launchctl(&["bootstrap", &domain(), &path.to_string_lossy()]);
        } else {
            launchctl(&["bootout", &target]);
            remove_file(&path)?;
        }
    } else if cfg!(target_os = "linux") {
        let path = unit_path();
        let name = format!("{LABEL}.service");
        if on {
            std::fs::create_dir_all(path.parent().ok_or("no folder")?).map_err(|e| e.to_string())?;
            std::fs::write(&path, unit()).map_err(|e| e.to_string())?;
            quiet("systemctl", &["--user", "daemon-reload"]);
            if !quiet("systemctl", &["--user", "enable", "--now", &name]) {
                return Err("Could not start the background runner with systemd".into());
            }
        } else {
            quiet("systemctl", &["--user", "disable", "--now", &name]);
            remove_file(&path)?;
            quiet("systemctl", &["--user", "daemon-reload"]);
        }
    } else if cfg!(windows) {
        let task = "Vouy Tides";
        if on {
            let run = format!("\"{}\" tides serve", engine::binary().to_string_lossy());
            std::fs::write(marker_path(), "1").map_err(|e| e.to_string())?;
            // The two share a lock, and the background one gives up when it is taken.
            stop_runner();
            if quiet("schtasks", &["/Create", "/F", "/SC", "ONLOGON", "/RL", "LIMITED", "/TN", task, "/TR", &run]) {
                quiet("schtasks", &["/Run", "/TN", task]);
            } else {
                // Only an administrator may add a sign-in task. Anyone may add a
                // program to their own sign-in list.
                let run = format!("{run} --background");
                if !quiet("reg", &["add", RUN_KEY, "/v", task, "/t", "REG_SZ", "/d", &run, "/f"]) {
                    let _ = remove_file(&marker_path());
                    return Err("Could not add the background runner to Task Scheduler".into());
                }
                let _ = engine::silent_cmd(engine::binary()).args(["tides", "serve", "--background"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
            }
        } else {
            quiet("reg", &["delete", RUN_KEY, "/v", task, "/f"]);
            quiet("schtasks", &["/End", "/TN", task]);
            quiet("schtasks", &["/Delete", "/F", "/TN", task]);
            remove_file(&marker_path())?;
            ensure_runner();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_schedules_in_words() {
        assert_eq!(describe("daily 08:00"), "Every day at 08:00");
        assert_eq!(describe("1h"), "Every hour");
        assert_eq!(describe("30m"), "Every 30 minutes");
        assert_eq!(describe("2d"), "Every 2 days");
        assert_eq!(describe("10分"), "10分");
        assert_eq!(describe("0m"), "0m");
        assert_eq!(describe(""), "");
    }

    #[test]
    fn parses_notifications_pref_variants() {
        assert!(parse_notifications_pref(None));
        assert!(parse_notifications_pref(Some(&json!(true))));
        assert!(!parse_notifications_pref(Some(&json!(false))));
        assert!(!parse_notifications_pref(Some(&json!("false"))));
        assert!(!parse_notifications_pref(Some(&json!(" FALSE "))));
        assert!(!parse_notifications_pref(Some(&json!("0"))));
        assert!(!parse_notifications_pref(Some(&json!("off"))));
        assert!(parse_notifications_pref(Some(&json!("true"))));
    }

    #[test]
    fn parses_recent_event_gracefully() {
        assert!(parse_recent_event("").is_none());
        assert!(parse_recent_event("{corrupt").is_none());
        assert!(parse_recent_event(r#"{"id":"","name":"x","ok":true,"ts":1}"#).is_none());
        assert_eq!(
            parse_recent_event(r#"{"id":"t1","name":"Daily","ok":true,"ts":123}"#),
            Some(("t1".into(), "Daily".into(), true, 123))
        );
    }

    #[test]
    fn parses_a_tide() {
        let v = json!({"id": "tide-1", "name": "Mail", "prompt": "p", "workspace": "/w", "model": null, "schedule": "1h", "paused": true, "nextRunMs": 5, "lastRunMs": null, "lastSession": "s", "lastStatus": "ok"});
        let t = Tide::parse(&v).unwrap();
        assert!(t.paused && t.model.is_none() && t.last_session.as_deref() == Some("s") && t.next_run_ms == Some(5));
    }

    #[test]
    fn unit_runs_the_serve_subcommand() {
        let u = unit();
        assert!(u.contains("tides serve") && u.contains("WantedBy=default.target"));
    }

    #[test]
    fn plist_runs_the_serve_subcommand() {
        let p = plist();
        assert!(p.contains("<string>tides</string><string>serve</string>") && p.contains(LABEL));
    }

    #[test]
    fn agent_tool_validates_inputs() {
        let bad_action = handle_agent_tool(&json!({"action": "noop"}));
        assert_eq!(bad_action["ok"], false);
        let missing_prompt = handle_agent_tool(&json!({"action": "create"}));
        assert_eq!(missing_prompt["ok"], false);
        let missing_id = handle_agent_tool(&json!({"action": "pause"}));
        assert_eq!(missing_id["ok"], false);
        let bad_access = handle_agent_tool(&json!({"action": "set_access", "id": "t1", "access": "admin"}));
        assert_eq!(bad_access["ok"], false);
    }

    #[test]
    fn rate_limit_breaker_backs_off_and_resets() {
        assert!(is_rate_limit_error("provider returned rate_limited"));
        assert!(is_rate_limit_error("HTTP 429 Too Many Requests"));
        assert!(is_rate_limit_error("Rate limit exceeded"));
        assert!(!is_rate_limit_error("connection reset by peer"));

        let mut breaker = RateLimitBreaker::default();
        let t0 = 1_000_000u64;
        // Non-rate-limit errors do not trip the breaker.
        assert!(!breaker.record_error("t1", "timeout", t0));
        assert!(!breaker.should_skip("t1", t0));

        // First two rate_limited errors stay below threshold.
        assert!(!breaker.record_error("t1", "rate_limited", t0));
        assert!(!breaker.record_error("t1", "rate_limited", t0 + 1000));
        assert!(!breaker.should_skip("t1", t0 + 1000));

        // Third consecutive rate_limited opens circuit for 5 minutes.
        assert!(breaker.record_error("t1", "429 rate limit", t0 + 2000));
        assert!(breaker.should_skip("t1", t0 + 2000 + RATE_LIMIT_BASE_BACKOFF_MS - 1));
        assert!(!breaker.should_skip("t1", t0 + 2000 + RATE_LIMIT_BASE_BACKOFF_MS));

        // Fourth consecutive hit doubles backoff to 10 minutes.
        assert!(breaker.record_error("t1", "rate_limited", t0 + 10_000));
        assert!(breaker.should_skip("t1", t0 + 10_000 + RATE_LIMIT_BASE_BACKOFF_MS * 2 - 1));
        assert!(!breaker.should_skip("t1", t0 + 10_000 + RATE_LIMIT_BASE_BACKOFF_MS * 2));

        // Success clears backoff state completely.
        breaker.record_success("t1");
        assert!(!breaker.should_skip("t1", t0 + 10_000));
    }
}

#[cfg(test)]
mod access_tests {
    use super::allowed;

    #[test]
    fn levels() {
        assert!(allowed("read", Some("read")));
        assert!(!allowed("read", Some("edit")));
        assert!(!allowed("read", Some("execute")));
        assert!(allowed("edit", Some("edit")));
        assert!(!allowed("edit", Some("execute")));
        assert!(allowed("full", Some("execute")));
        assert!(!allowed("bogus", Some("edit")));
        assert!(!allowed("read", None));
    }
}
