use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::engine;

#[derive(Clone, PartialEq)]
pub enum Kind {
    Account,
    Key,
    Local,
}

#[derive(Clone)]
pub struct Provider {
    pub name: String,
    pub label: String,
    pub builtin: bool,
    pub kind: Kind,
    pub connected: bool,
    pub key_hint: Option<String>,
    pub base_url: Option<String>,
    pub protocol: Option<String>,
    pub model: Option<String>,
    pub models: Vec<String>,
    pub login: Option<&'static str>,
    pub oauth: bool,
}

const BUILTIN: [(&str, &str, &str, &str); 2] = [
    ("grok", "Grok Build", "grok", "grok"),
    ("codex", "ChatGPT", "codex", "chatgpt"),
];

const CHAT: &str = "openai-chat-completions";
const MESSAGES: &str = "anthropic-messages";
const RESPONSES: &str = "openai-responses";

pub const PROTOCOLS: [(&str, &str); 3] = [(CHAT, "OpenAI compatible"), (MESSAGES, "Anthropic"), (RESPONSES, "OpenAI Responses")];

pub fn dir() -> PathBuf {
    dirs::home_dir().unwrap_or_default().join(".vouy")
}

fn read(path: &Path) -> Value {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)
}

#[cfg(windows)]
unsafe extern "C" {
    fn vouy_set_private_acl(handle: *mut std::ffi::c_void) -> i32;
}

fn write(path: &Path, value: &Value, private: bool) -> Result<(), String> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;
    static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

    let parent = path.parent().ok_or("bad path")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}.{}.tmp", std::process::id(), seq));
    let payload = serde_json::to_string_pretty(value).unwrap_or_default() + "\n";

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(if private { 0o600 } else { 0o644 });
    }

    let mut file = opts.open(&tmp).map_err(|e| e.to_string())?;
    if let Err(e) = file.write_all(payload.as_bytes()).and_then(|_| file.sync_all()) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    #[cfg(windows)]
    if private {
        use std::os::windows::io::AsRawHandle;
        if unsafe { vouy_set_private_acl(file.as_raw_handle()) } == 0 {
            eprintln!("vouy: could not tighten private ACL on {}; continuing", path.display());
        }
    }
    #[cfg(not(any(unix, windows)))]
    let _ = private;
    drop(file);

    let mut last_err = None;
    for attempt in 0..5 {
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if attempt < 4 {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }

    #[cfg(windows)]
    {
        let mut fallback_err = None;
        for attempt in 0..3 {
            let res = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(path)
                .and_then(|mut f| {
                    f.write_all(payload.as_bytes())?;
                    f.sync_all()?;
                    if private {
                        use std::os::windows::io::AsRawHandle;
                        if unsafe { vouy_set_private_acl(f.as_raw_handle()) } == 0 {
                            eprintln!("vouy: could not tighten private ACL on {}; continuing", path.display());
                        }
                    }
                    Ok(())
                });
            match res {
                Ok(()) => {
                    let _ = std::fs::remove_file(&tmp);
                    return Ok(());
                }
                Err(e) => {
                    fallback_err = Some(e);
                    if attempt < 2 {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        }
        let _ = std::fs::remove_file(&tmp);
        if let Some(e) = fallback_err {
            return Err(e.to_string());
        }
    }

    let _ = std::fs::remove_file(&tmp);
    Err(last_err.map(|e| e.to_string()).unwrap_or_else(|| "write failed".into()))
}

pub fn write_private(path: &Path, value: &Value) -> Result<(), String> {
    write(path, value, true)
}

pub fn add_mimo(g: crate::mimo::Granted) -> Result<(), String> {
    if !providers().1.iter().any(|p| p.name == crate::mimo::NAME) {
        add_preset(crate::mimo::NAME)?;
    }
    if let Some(url) = g.base_url {
        let mut s = settings();
        if let Some(p) = s["providers"].get_mut(crate::mimo::NAME) {
            p["base_url"] = json!(url);
            save_settings(&s)?;
        }
    }
    save_key(crate::mimo::NAME, &g.key)
}

pub fn add_ollama_cloud() -> Result<(), String> {
    add_account(crate::ollama_cloud::NAME, crate::ollama_cloud::settings_entry(), None)?;
    save_key(crate::ollama_cloud::NAME, "signed-in")
}

pub fn add_kimi() -> Result<(), String> {
    add_account(crate::kimi::NAME, crate::kimi::settings_entry(), None)?;
    save_key(crate::kimi::NAME, "signed-in")
}

/// See `copilot::heal`.
pub fn heal_copilot(live: Option<(&str, &[(String, Value)])>) {
    let mut s = settings();
    if crate::copilot::heal(&mut s, live) {
        let _ = save_settings(&s);
    }
}

pub fn add_copilot(token: &str) -> Result<(), String> {
    add_account(crate::copilot::NAME, crate::copilot::settings_entry(), Some(crate::copilot::AUTO))?;
    let _ = std::fs::remove_file(dir().join("copilot-token.json"));
    save_key(crate::copilot::NAME, token)
}

fn add_account(name: &str, entry: Value, model: Option<&str>) -> Result<(), String> {
    let mut s = settings_to_change()?;
    check_room(&s, name)?;
    obj(&mut s, "providers").insert(name.into(), entry);
    if let Some(model) = model {
        obj(&mut s, "models").insert(name.into(), json!(model));
    }
    check_size(&s)?;
    save_settings(&s)
}

fn settings() -> Value {
    let v = read(&dir().join("settings.json"));
    if v.is_object() { v } else { json!({"models": {}, "providers": {}}) }
}

pub fn provider_entries() -> Value {
    settings()["providers"].clone()
}

fn settings_to_change() -> Result<Value, String> {
    match std::fs::read_to_string(dir().join("settings.json")) {
        Ok(text) => settings_from(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => settings_from(""),
        Err(e) => Err(e.to_string()),
    }
}

fn settings_from(text: &str) -> Result<Value, String> {
    if text.trim().is_empty() {
        return Ok(json!({"models": {}, "providers": {}}));
    }
    serde_json::from_str(text).ok().filter(Value::is_object).ok_or_else(|| "The file settings.json has a mistake in it. Fix it, then try again.".into())
}

fn save_settings(v: &Value) -> Result<(), String> {
    let path = dir().join("settings.json");
    if path.is_file() {
        let backups = dir().join("backups");
        let _ = std::fs::create_dir_all(&backups);
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let _ = std::fs::copy(&path, backups.join(format!("settings.{stamp}.json")));
    }
    write(&path, v, false)
}

pub fn keys() -> Map<String, Value> {
    read(&dir().join("keys.json")).as_object().cloned().unwrap_or_default()
}

fn save_keys(k: Map<String, Value>) -> Result<(), String> {
    write(&dir().join("keys.json"), &Value::Object(k), true)
}

fn obj<'a>(v: &'a mut Value, key: &str) -> &'a mut Map<String, Value> {
    if !v[key].is_object() {
        v[key] = json!({});
    }
    v[key].as_object_mut().unwrap()
}

pub fn providers() -> (Option<String>, Vec<Provider>) {
    let s = settings();
    let k = keys();
    let model = |n: &str| s["models"][n].as_str().map(str::to_string);
    let mut out = vec![];
    for (name, label, login, file) in BUILTIN {
        out.push(Provider {
            name: name.into(),
            label: label.into(),
            builtin: true,
            kind: Kind::Account,
            connected: dir().join(format!("{file}-auth.json")).is_file(),
            key_hint: None,
            base_url: None,
            protocol: None,
            model: model(name),
            models: vec![],
            login: Some(login),
            oauth: false,
        });
    }
    if let Some(custom) = s["providers"].as_object() {
        for (name, p) in custom {
            let auth = p["auth"]["type"].as_str().unwrap_or("none");
            let env_set = p["auth"]["env"].as_str().is_some_and(|e| std::env::var(e).is_ok());
            let key = k.get(name).and_then(Value::as_str);
            let oauth = crate::oauth::supports(name);
            out.push(Provider {
                name: name.clone(),
                label: if name == "apple" { "Apple Intelligence".into() } else { name.clone() },
                builtin: false,
                kind: if oauth { Kind::Account } else if auth == "none" { Kind::Local } else { Kind::Key },
                connected: if oauth { key.is_some() } else { auth == "none" || key.is_some() || env_set },
                key_hint: key.map(|k| {
                    let tail: String = k.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
                    format!("…{tail}")
                }),
                base_url: p["base_url"].as_str().map(str::to_string),
                protocol: p["protocol"].as_str().map(str::to_string),
                model: model(name),
                models: picked_models(p).unwrap_or_default(),
                login: None,
                oauth,
            });
        }
    }
    (s["provider"].as_str().map(str::to_string), out)
}

pub fn check_key(key: &str) -> Result<(), String> {
    let sendable = key.trim().bytes().all(|b| b.is_ascii_graphic());
    if sendable { Ok(()) } else { Err("The API key has a space or special character in it. Copy it again.".into()) }
}

pub fn save_key(name: &str, key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("The key is empty".into());
    }
    check_key(key)?;
    let mut k = keys();
    k.insert(name.into(), json!(key));
    save_keys(k)?;
    share_key_with_cli(name);
    Ok(())
}

pub fn shared_auth(name: &str) -> Value {
    let exe = auth_helper_executable();
    json!({"type": "command", "command": [exe, "provider-key", name]})
}

pub fn auth_helper_executable() -> String {
    std::env::var("APPIMAGE")
        .ok()
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "vouy".into()))
}

fn helper_is_gone(command: &Value, exe: &str) -> bool {
    command[0].as_str() != Some(exe) && !command[0].as_str().is_some_and(|old| Path::new(old).is_file())
}

pub fn share_saved_keys() {
    let exe = auth_helper_executable();
    if cfg!(target_os = "macos") && !exe.contains(".app/Contents/MacOS/") {
        return;
    }
    let names: Vec<String> = keys().keys().cloned().collect();
    let mut s = settings();
    let Some(providers) = s["providers"].as_object_mut() else { return };
    let mut changed = false;
    for name in names {
        if let Some(p) = providers.get_mut(&name) {
            let stale = p["auth"]["type"].as_str() == Some("command") && p["auth"]["command"].get(1).and_then(|v| v.as_str()) == Some("provider-key") && helper_is_gone(&p["auth"]["command"], &exe);
            if p["auth"]["type"].as_str() == Some("bearer") || stale {
                p["auth"] = shared_auth(&name);
                changed = true;
            }
        }
    }
    for p in providers.values_mut() {
        let helper = p["auth"]["command"].get(1).and_then(|v| v.as_str());
        if p["auth"]["type"].as_str() == Some("command")
            && matches!(helper, Some("copilot-token" | "kimi-token"))
            && helper_is_gone(&p["auth"]["command"], &exe)
        {
            p["auth"]["command"][0] = json!(exe);
            changed = true;
        }
    }
    if changed {
        let _ = save_settings(&s);
    }
}

fn share_key_with_cli(name: &str) {
    let mut s = settings();
    let Some(p) = s["providers"].get_mut(name) else { return };
    if p["auth"]["type"].as_str() == Some("bearer") {
        p["auth"] = shared_auth(name);
        let _ = save_settings(&s);
    }
}

pub fn print_provider_key(name: &str) -> i32 {
    match keys().get(name).and_then(|v| v.as_str()).filter(|k| !k.trim().is_empty() && *k != "signed-in") {
        Some(k) => {
            println!("{}", json!({"token": k}));
            0
        }
        None => {
            eprintln!("No key saved for {name}. Add one in Vouy, Settings, Providers.");
            1
        }
    }
}

pub fn remove_key(name: &str) -> Result<(), String> {
    if name == crate::kimi::NAME {
        let _ = std::fs::remove_file(dir().join("kimi-oauth.json"));
    }
    if name == crate::copilot::NAME {
        let _ = std::fs::remove_file(dir().join("copilot-token.json"));
    }
    let mut k = keys();
    k.remove(name);
    save_keys(k)
}

fn openai_reasoning_efforts(include_xhigh: bool) -> Value {
    if include_xhigh {
        json!({
            "low": {"reasoning_effort": "low"},
            "medium": {"reasoning_effort": "medium"},
            "high": {"reasoning_effort": "high"},
            "xhigh": {"reasoning_effort": "xhigh"}
        })
    } else {
        json!({
            "low": {"reasoning_effort": "low"},
            "medium": {"reasoning_effort": "medium"},
            "high": {"reasoning_effort": "high"}
        })
    }
}

fn thinking_budgets(reply_limit: u64) -> Value {
    let level = |tokens: u64| json!({"thinking": {"type": "enabled", "budget_tokens": tokens}});
    let budgets = if reply_limit > 32768 { vec![("low", 2048), ("medium", 8192), ("high", 16384), ("max", 32768)] } else { vec![("low", 2048), ("medium", 6144), ("high", 12288)] };
    let fitting = budgets.into_iter().filter(|(_, tokens)| *tokens < reply_limit).map(|(name, tokens)| (name.to_string(), level(tokens)));
    let levels: Map<_, _> = std::iter::once(("none".to_string(), json!({}))).chain(fitting).collect();
    if levels.len() > 1 { levels.into() } else { json!({}) }
}

fn budgets_we_wrote(levels: &Value) -> bool {
    [16384, 64000].into_iter().map(thinking_budgets).any(|ours| {
        let mut older = ours.clone();
        if let Some(older) = older.as_object_mut() {
            older.remove("none");
        }
        *levels == ours || *levels == older
    })
}

/// Claude 4.6 and later choose how much to think, and refuse a token budget.
fn claude_reasoning_efforts(levels: &[&str]) -> Value {
    levels.iter().map(|l| (l.to_string(), json!({"thinking": {"type": "adaptive", "display": "summarized"}, "output_config": {"effort": l}}))).collect::<Map<_, _>>().into()
}

fn has_thinking_budget(model: &Value) -> bool {
    model["reasoning_efforts"].as_object().is_some_and(|e| e.values().any(|v| v["thinking"].get("budget_tokens").is_some()))
}

fn deepseek_reasoning_efforts() -> Value {
    json!({
        "low": {"thinking": {"type": "enabled"}},
        "medium": {"thinking": {"type": "enabled"}},
        "high": {"thinking": {"type": "enabled"}}
    })
}

fn provider_model_profile(name: &str, protocol: &str) -> (Value, Map<String, Value>) {
    let mut meta = Map::new();
    let usual_protocol = if name == "anthropic" { MESSAGES } else { CHAT };
    match if protocol == usual_protocol { name } else { "" } {
        "deepseek" => {
            let efforts = deepseek_reasoning_efforts();
            let defaults = json!({
                "context_window": 131072,
                "max_output_tokens": 8192,
                "supports_tool_use": true,
                "supports_vision": false,
                "reasoning_efforts": efforts
            });
            for m in ["deepseek-flash", "deepseek-v4-pro"] {
                meta.insert(
                    m.into(),
                    json!({
                        "context_window": 1000000,
                        "max_output_tokens": 65536,
                        "supports_tool_use": true,
                        "supports_vision": false,
                        "reasoning_efforts": deepseek_reasoning_efforts()
                    }),
                );
            }
            meta.insert(
                "deepseek-chat".into(),
                json!({
                    "context_window": 131072,
                    "max_output_tokens": 8192,
                    "supports_tool_use": true,
                    "supports_vision": false,
                    "reasoning_efforts": deepseek_reasoning_efforts()
                }),
            );
            meta.insert(
                "deepseek-reasoner".into(),
                json!({
                    "context_window": 131072,
                    "max_output_tokens": 65536,
                    "supports_tool_use": true,
                    "supports_vision": false,
                    "reasoning_efforts": deepseek_reasoning_efforts()
                }),
            );
            (defaults, meta)
        }
        "anthropic" => {
            let model = |context: u32, efforts: Value| {
                json!({
                    "context_window": context,
                    "max_output_tokens": 64000,
                    "supports_tool_use": true,
                    "supports_vision": true,
                    "reasoning_efforts": efforts
                })
            };
            let all = ["low", "medium", "high", "xhigh", "max"];
            for m in [
                "claude-fable-5-2",
                "claude-opus-5-6",
                "claude-opus-5-5",
                "claude-opus-5",
                "claude-opus-4-8",
                "claude-opus-4-7",
                "claude-sonnet-5-6",
                "claude-sonnet-5-5",
                "claude-sonnet-5",
                "claude-haiku-5-5",
            ] {
                meta.insert(m.into(), model(1_000_000, claude_reasoning_efforts(&all)));
            }
            for m in ["claude-opus-4-6", "claude-sonnet-4-6"] {
                meta.insert(m.into(), model(1_000_000, claude_reasoning_efforts(&["low", "medium", "high", "max"])));
            }
            // The last one that needs a budget.
            for m in ["claude-haiku-4-5", "claude-haiku-4-5-20251001"] {
                meta.insert(m.into(), model(200_000, thinking_budgets(64000)));
            }
            (model(200_000, claude_reasoning_efforts(&all)), meta)
        }
        "openai" | "openrouter" => {
            let defaults = json!({
                "context_window": 128000,
                "max_output_tokens": 16384,
                "supports_tool_use": true,
                "supports_vision": true,
                "reasoning_efforts": openai_reasoning_efforts(true)
            });
            (defaults, meta)
        }
        "xai" => {
            let defaults = json!({
                "context_window": 256000,
                "max_output_tokens": 16384,
                "supports_tool_use": true,
                "supports_vision": true,
                "reasoning_efforts": openai_reasoning_efforts(false)
            });
            (defaults, meta)
        }
        "gemini" => {
            let defaults = json!({
                "context_window": 1000000,
                "max_output_tokens": 65536,
                "supports_tool_use": true,
                "supports_vision": true,
                "reasoning_efforts": openai_reasoning_efforts(false)
            });
            (defaults, meta)
        }
        "qwen" | "moonshot" | "kimi-code" => {
            let defaults = json!({
                "context_window": 131072,
                "max_output_tokens": 16384,
                "supports_tool_use": true,
                "supports_vision": true,
                "reasoning_efforts": openai_reasoning_efforts(false)
            });
            (defaults, meta)
        }
        "ollama-local" | "ollama-cloud" | "lmstudio" => {
            let defaults = json!({
                "context_window": 131072,
                "max_output_tokens": 8192,
                "supports_tool_use": true,
                "supports_vision": true,
                "reasoning_efforts": openai_reasoning_efforts(false)
            });
            (defaults, meta)
        }
        _ if protocol == "anthropic-messages" => {
            let defaults = json!({
                "context_window": 200000,
                "max_output_tokens": 16384,
                "supports_tool_use": true,
                "supports_vision": true,
                "reasoning_efforts": thinking_budgets(16384)
            });
            (defaults, meta)
        }
        "claude-code" | "antigravity" => {
            let defaults = json!({
                "context_window": 200000,
                "max_output_tokens": 16384,
                "supports_tool_use": true,
                "supports_vision": true,
                "reasoning_efforts": openai_reasoning_efforts(true)
            });
            (defaults, meta)
        }
        _ => {
            let defaults = json!({
                "context_window": 128000,
                "max_output_tokens": 8192,
                "supports_tool_use": true,
                "supports_vision": false
            });
            (defaults, meta)
        }
    }
}

const MAX_PROVIDERS: usize = 32;
const MAX_MODELS: usize = 256;
const MAX_MODEL_ID: usize = 1024;
const MAX_BASE_URL: usize = 2048;
const MAX_SETTINGS: usize = 64 * 1024;
const SPARE_SETTINGS: usize = 1024;
const TOO_MANY_MODELS: &str = "That is too many models. Remove some and try again.";

fn check_provider_name(name: &str) -> Result<(), String> {
    let plain = name.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c));
    if !plain || name.len() > 40 || !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return Err("Start the name with a letter. Use only A to Z, numbers, dashes and underscores.".into());
    }
    if BUILTIN.iter().map(|b| b.0).chain(["gateway", "google"]).any(|taken| taken.eq_ignore_ascii_case(name)) {
        return Err("That name is taken by a built-in provider".into());
    }
    Ok(())
}

fn check_room(s: &Value, name: &str) -> Result<(), String> {
    let full = s["providers"].as_object().is_some_and(|list| list.len() >= MAX_PROVIDERS && !list.contains_key(name));
    if full { Err(crate::tf!("You can have up to {n} providers. Remove one first.", n = MAX_PROVIDERS)) } else { Ok(()) }
}

fn settings_size(s: &Value) -> usize {
    serde_json::to_string_pretty(s).map_or(0, |text| text.len())
}

fn check_size(s: &Value) -> Result<(), String> {
    if settings_size(s) + SPARE_SETTINGS < MAX_SETTINGS { Ok(()) } else { Err(TOO_MANY_MODELS.into()) }
}

fn provider_key_env(name: &str) -> String {
    format!("{}_API_KEY", name.to_uppercase().replace(|c: char| !c.is_ascii_alphanumeric(), "_"))
}

fn has_its_own_page(name: &str) -> bool {
    use crate::cli_bridge::{AGY_PROVIDER, CLAUDE_PROVIDER, OPENCODE_PROVIDER};
    crate::oauth::supports(name) || ["apple", CLAUDE_PROVIDER, AGY_PROVIDER, OPENCODE_PROVIDER].contains(&name)
}

pub fn check_custom_name(name: &str) -> Result<(), String> {
    check_provider_name(name)?;
    if has_its_own_page(&name.to_ascii_lowercase()) {
        return Err("That name is taken by a built-in provider".into());
    }
    if settings()["providers"].get(name).is_some() {
        return Err("A provider with that name already exists".into());
    }
    Ok(())
}

pub fn is_custom(p: &Provider) -> bool {
    let preset = PRESETS.iter().find(|x| x.name == p.name);
    let elsewhere = |x: &Preset| p.base_url.as_deref().is_some_and(|url| url != x.url);
    !p.builtin && !has_its_own_page(&p.name) && (!p.models.is_empty() || preset.is_none_or(elsewhere))
}

pub fn declared_models(name: &str) -> Vec<String> {
    settings()["providers"][name]["model_metadata"].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default()
}

pub fn picked_models(provider: &Value) -> Option<Vec<String>> {
    (provider["fetch_models"].as_bool() == Some(false)).then(|| provider["model_metadata"].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default())
}

pub fn saved_key(name: &str) -> Option<String> {
    let env = settings()["providers"][name]["auth"]["env"].as_str().map(str::to_string).unwrap_or_else(|| provider_key_env(name));
    keys().get(name).and_then(Value::as_str).map(str::to_string).or_else(|| std::env::var(env).ok()).filter(|k| !k.trim().is_empty())
}

fn valid_base_url(url: &str) -> bool {
    if url.len() > MAX_BASE_URL || !url.bytes().all(|b| b.is_ascii_graphic() && b != b'\\') {
        return false;
    }
    let Some((_, rest)) = url.split_once("://") else { return false };
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let port = match authority.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((ip, port)) if ip.parse::<std::net::Ipv6Addr>().is_ok() => port,
            _ => return false,
        },
        None => {
            let (host, port) = authority.split_at(authority.find(':').unwrap_or(authority.len()));
            let label = |l: &str| (1..=63).contains(&l.len()) && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
            if host.len() > 253 || !host.split('.').all(label) {
                return false;
            }
            port
        }
    };
    let digits = port.strip_prefix(':').unwrap_or_default();
    if !port.is_empty() && !(digits.bytes().all(|b| b.is_ascii_digit()) && digits.len() < 6 && digits.parse::<u16>().is_ok_and(|n| n > 0)) {
        return false;
    }
    let mut left = path;
    while let Some(c) = left.chars().next() {
        if c == '%' {
            let byte = left.get(1..3).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit())).and_then(|h| u8::from_str_radix(h, 16).ok());
            if !byte.is_some_and(|b| b >= 0x20 && b != 0x7f) {
                return false;
            }
            left = &left[3..];
        } else if c.is_ascii_alphanumeric() || "/-._~!$&'()*+,;=:@".contains(c) {
            left = &left[1..];
        } else {
            return false;
        }
    }
    true
}

pub fn clean_base_url(url: &str, protocol: &str) -> Result<String, String> {
    let url = url.trim().trim_end_matches('/');
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("The base URL must start with http:// or https://".into());
    }
    let url = ["/chat/completions", "/responses", "/messages"].iter().find_map(|end| url.strip_suffix(end)).unwrap_or(url).trim_end_matches('/');
    let path = url.splitn(4, '/').nth(3).unwrap_or_default();
    let versioned = path.rsplit('/').next().and_then(|last| last.strip_prefix('v')).is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()));
    let url = if protocol == "anthropic-messages" && !versioned { format!("{url}/v1") } else { url.to_string() };
    if valid_base_url(&url) { Ok(url) } else { Err("That base URL is not valid".into()) }
}

fn kept_or_clean_url(saved: &Value, url: &str, protocol: &str) -> Result<String, String> {
    let url = url.trim();
    let kept = saved["protocol"].as_str() == Some(protocol) && saved["base_url"].as_str() == Some(url);
    if kept { Ok(url.to_string()) } else { clean_base_url(url, protocol) }
}

pub fn custom_base_url(saved_as: Option<&str>, url: &str, protocol: &str) -> Result<String, String> {
    let saved = saved_as.map(|name| settings()["providers"][name].clone()).unwrap_or_default();
    kept_or_clean_url(&saved, url, protocol)
}

pub fn valid_model_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_MODEL_ID && id.trim() == id && !id.chars().any(char::is_control)
}

pub fn add_provider(name: &str, base_url: &str, protocol: &str, model: &str, needs_key: bool) -> Result<(), String> {
    let name = name.trim();
    check_provider_name(name)?;
    let base_url = base_url.trim().trim_end_matches('/');
    if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
        return Err("The base URL must start with http:// or https://".into());
    }
    let mut s = settings_to_change()?;
    check_room(&s, name)?;
    let (defaults, mut meta) = provider_model_profile(name, protocol);
    let model = model.trim();
    if !model.is_empty() && !meta.contains_key(model) {
        meta.insert(model.into(), defaults.clone());
    }
    let mut entry = json!({
        "protocol": protocol,
        "base_url": base_url,
        "auth": if needs_key { json!({"type": "bearer", "env": provider_key_env(name)}) } else { json!({"type": "none"}) },
        "fetch_models": true,
        "model_defaults": defaults,
        "model_metadata": meta,
    });
    if protocol == CHAT {
        entry["tool_choice_mode"] = json!("send");
    }
    let saved = obj(&mut s, "providers");
    // The engine turns away the whole settings file above this many.
    if saved.len() >= 32 && !saved.contains_key(name) {
        return Err("Vouy keeps up to 32 providers. Remove one first.".into());
    }
    saved.insert(name.into(), entry);
    if !model.is_empty() {
        obj(&mut s, "models").insert(name.into(), json!(model));
    }
    check_size(&s)?;
    save_settings(&s)
}

fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', ':']).next().unwrap_or_default().to_ascii_lowercase()
}

pub fn at_vendor(name: &str, vendor_host: &str) -> bool {
    settings()["providers"][name]["base_url"].as_str().is_none_or(|url| host_of(url) == vendor_host)
}

fn is_openai_host(base_url: &str) -> bool {
    host_of(base_url) == "api.openai.com"
}

fn is_openai_reasoner(id: &str) -> bool {
    let id = crate::brand::last_part(id).to_ascii_lowercase();
    let number = |rest: &str| rest.split(|c: char| !c.is_ascii_digit()).next().and_then(|n| n.parse::<u32>().ok());
    let gpt = id.strip_prefix("gpt-").and_then(number).is_some_and(|n| (5..30).contains(&n));
    gpt || id.strip_prefix('o').and_then(number).is_some_and(|n| (1..10).contains(&n))
}

fn openai_levels(protocol: &str) -> Value {
    if protocol != RESPONSES {
        return openai_reasoning_efforts(false);
    }
    ["low", "medium", "high"].iter().map(|l| (l.to_string(), json!({"reasoning": {"effort": l}}))).collect::<Map<_, _>>().into()
}

fn claude_version(id: &str) -> Option<(u32, u32)> {
    let id = id.to_ascii_lowercase();
    let (_, tail) = id.rsplit_once("claude-")?;
    let mut numbers = tail.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse::<u32>().ok()).filter(|n| *n < 100);
    Some((numbers.next()?, numbers.next().unwrap_or(0)))
}

fn claude_levels(id: &str) -> Option<Value> {
    match claude_version(id)? {
        v if v >= (4, 7) => Some(claude_reasoning_efforts(&["low", "medium", "high", "xhigh", "max"])),
        v if v >= (4, 6) => Some(claude_reasoning_efforts(&["low", "medium", "high", "max"])),
        v if v < (3, 7) => Some(json!({})),
        _ => None,
    }
}

struct CustomProfile {
    openai: bool,
    protocol: String,
    defaults: Value,
    known: Map<String, Value>,
}

impl CustomProfile {
    fn new(name: &str, base_url: &str, protocol: &str) -> Self {
        let openai = protocol != MESSAGES && (name == "openai" || is_openai_host(base_url));
        let vendor = name != "anthropic" && PRESETS.iter().any(|x| x.name == name && host_of(x.url) == host_of(base_url));
        let (mut defaults, mut known) = if openai { provider_model_profile("openai", CHAT) } else { provider_model_profile(if vendor { name } else { "" }, protocol) };
        if openai && let Some(defaults) = defaults.as_object_mut() {
            defaults.remove("reasoning_efforts");
        }
        if protocol == MESSAGES {
            known.extend(provider_model_profile("anthropic", protocol).1);
        }
        Self { openai, protocol: protocol.into(), defaults, known }
    }

    fn model(&self, id: &str) -> Value {
        if let Some(known) = self.known.get(id) {
            return known.clone();
        }
        let levels = if self.protocol == MESSAGES {
            claude_levels(id)
        } else {
            (self.openai && is_openai_reasoner(id) && !crate::brand::last_part(id).to_ascii_lowercase().contains("chat")).then(|| openai_levels(&self.protocol))
        };
        levels.map_or_else(|| json!({}), |levels| json!({"reasoning_efforts": levels}))
    }
}

const LIMIT_FIELD: &str = "output_limit_field";
pub const OLD_LIMIT: &str = "max_tokens";
pub const NEW_LIMIT: &str = "max_completion_tokens";

fn saved_limit(entry: &Value, model: &str) -> Option<&'static str> {
    let saved = entry["model_metadata"][model][LIMIT_FIELD].as_str().or_else(|| entry["model_defaults"][LIMIT_FIELD].as_str())?;
    [OLD_LIMIT, NEW_LIMIT].into_iter().find(|field| *field == saved)
}

pub fn limit_field(saved_as: Option<&str>, base_url: &str, protocol: &str, model: &str) -> &'static str {
    let saved = saved_as.map(|name| settings()["providers"][name].clone()).unwrap_or_default();
    let same_server = saved["protocol"].as_str() == Some(protocol) && saved["base_url"].as_str() == Some(base_url);
    let usual = if is_openai_host(base_url) || is_openai_reasoner(model) { NEW_LIMIT } else { OLD_LIMIT };
    saved_limit(&saved, model).filter(|_| same_server).unwrap_or(usual)
}

fn forget_limits(entry: &mut Value) {
    if let Some(defaults) = entry.get_mut("model_defaults").and_then(Value::as_object_mut) {
        defaults.remove(LIMIT_FIELD);
    }
    for model in entry.get_mut("model_metadata").and_then(Value::as_object_mut).into_iter().flat_map(|m| m.values_mut()).filter_map(Value::as_object_mut) {
        model.remove(LIMIT_FIELD);
    }
}

fn set_limits(entry: &mut Value) -> bool {
    if entry["protocol"].as_str() != Some(CHAT) || entry["model_defaults"].get(LIMIT_FIELD).is_some() {
        return false;
    }
    if entry["base_url"].as_str().is_some_and(is_openai_host) {
        obj(entry, "model_defaults").insert(LIMIT_FIELD.into(), json!(NEW_LIMIT));
        return true;
    }
    let mut changed = false;
    for (id, model) in entry.get_mut("model_metadata").and_then(Value::as_object_mut).into_iter().flatten() {
        if is_openai_reasoner(id) && let Some(model) = model.as_object_mut().filter(|m| !m.contains_key(LIMIT_FIELD)) {
            model.insert(LIMIT_FIELD.into(), json!(NEW_LIMIT));
            changed = true;
        }
    }
    changed
}

fn keep_tested_limit(entry: &mut Value, model: &str, limit: &str) {
    let listed = entry["model_metadata"].get(model).is_some();
    let full = entry["model_metadata"].as_object().is_some_and(|m| m.len() >= MAX_MODELS);
    let usual = (!listed && !is_openai_reasoner(model)).then_some(OLD_LIMIT);
    if entry["protocol"].as_str() != Some(CHAT) || (full && !listed) || saved_limit(entry, model).or(usual) == Some(limit) {
        return;
    }
    let for_all = limit == NEW_LIMIT && !is_openai_reasoner(model);
    if for_all {
        obj(entry, "model_defaults").insert(LIMIT_FIELD.into(), json!(limit));
    }
    if !for_all || entry["model_metadata"][model].get(LIMIT_FIELD).is_some() {
        entry["model_metadata"][model][LIMIT_FIELD] = json!(limit);
    }
}

pub struct CustomProvider<'a> {
    pub name: &'a str,
    pub base_url: &'a str,
    pub protocol: &'a str,
    pub models: Option<&'a [String]>,
    pub needs_key: bool,
    pub limits: &'a [(&'a str, &'a str)],
}

pub fn add_custom_provider(p: &CustomProvider) -> Result<(), String> {
    check_custom_name(p.name)?;
    let mut s = settings_to_change()?;
    check_room(&s, p.name)?;
    write_custom_provider(&mut s, p)?;
    save_settings(&s)
}

pub fn edit_custom_provider(p: &CustomProvider) -> Result<(), String> {
    let mut s = settings_to_change()?;
    check_room(&s, p.name)?;
    write_custom_provider(&mut s, p)?;
    save_settings(&s)?;
    if p.needs_key && keys().contains_key(p.name) {
        share_key_with_cli(p.name);
    }
    Ok(())
}

fn write_custom_provider(s: &mut Value, p: &CustomProvider) -> Result<(), String> {
    let picked: Option<Vec<String>> = p.models.map(|ids| ids.iter().filter(|id| valid_model_id(id)).cloned().collect());
    if picked.as_ref().is_some_and(Vec::is_empty) {
        return Err("Add at least one model".into());
    }
    if picked.as_ref().is_some_and(|ids| ids.len() > MAX_MODELS) {
        return Err(TOO_MANY_MODELS.into());
    }
    let mut entry = s["providers"].get(p.name).cloned().unwrap_or_else(|| json!({}));
    let same_protocol = entry["protocol"].as_str() == Some(p.protocol);
    let base_url = kept_or_clean_url(&entry, p.base_url, p.protocol)?;
    let same_address = entry["base_url"].as_str() == Some(base_url.as_str());
    let profile = CustomProfile::new(p.name, &base_url, p.protocol);
    if !same_protocol {
        entry["model_defaults"] = profile.defaults.clone();
        if p.protocol == CHAT {
            entry["tool_choice_mode"] = json!("send");
        } else if let Some(entry) = entry.as_object_mut() {
            entry.remove("tool_choice_mode");
        }
    }
    let has_defaults = entry["model_defaults"].as_object().is_some_and(|defaults| defaults.keys().any(|field| field != LIMIT_FIELD));
    let fresh = |id: &str| {
        let own = profile.model(id);
        if has_defaults {
            return own;
        }
        let mut all = profile.defaults.clone();
        for (field, value) in own.as_object().into_iter().flatten() {
            all[field.as_str()] = value.clone();
        }
        all
    };
    let saved = entry["model_metadata"].as_object().cloned().unwrap_or_default();
    let ids = picked.clone().unwrap_or_else(|| saved.keys().cloned().collect());
    let meta: Map<String, Value> = ids.into_iter().map(|id| (id.clone(), saved.get(&id).filter(|_| same_protocol).cloned().unwrap_or_else(|| fresh(&id)))).collect();
    if picked.is_some() {
        entry["fetch_models"] = json!(false);
    }
    if picked.is_some() || !same_protocol {
        entry["model_metadata"] = Value::Object(meta);
    }
    entry["protocol"] = json!(p.protocol);
    entry["base_url"] = json!(base_url);
    if !same_address {
        forget_limits(&mut entry);
    }
    set_limits(&mut entry);
    repair_thinking(&mut entry);
    for found in [NEW_LIMIT, OLD_LIMIT] {
        for (model, _) in p.limits.iter().filter(|(_, limit)| *limit == found) {
            keep_tested_limit(&mut entry, model, found);
        }
    }
    let has_auth = matches!(entry["auth"]["type"].as_str(), Some("bearer" | "command"));
    if !p.needs_key {
        entry["auth"] = json!({"type": "none"});
    } else if !has_auth {
        entry["auth"] = json!({"type": "bearer", "env": provider_key_env(p.name)});
    }
    obj(s, "providers").insert(p.name.into(), entry);
    if let Some(ids) = picked {
        let listed = |id: &Value| id.as_str().is_some_and(|id| ids.iter().any(|m| m == id));
        if !listed(&s["models"][p.name]) {
            obj(s, "models").insert(p.name.into(), json!(ids[0]));
        }
        if s["provider"].as_str() == Some(p.name) && !listed(&s["model"]) {
            s["model"] = json!(ids[0]);
        }
    }
    check_size(s)
}

/// Points the CLI bridge's providers at the address it has in this run. One that
/// `answers` at its saved address belongs to another running copy and stays.
pub fn refresh_bridge_urls(names: &[&str], url_for: impl Fn(&str) -> Option<String>, answers: impl Fn(&str) -> bool) {
    let mut s = settings();
    let mut changed = false;
    for name in names {
        let Some(url) = url_for(name) else { continue };
        let Some(p) = s["providers"].get_mut(*name) else { continue };
        let saved = p["base_url"].as_str().unwrap_or("");
        if saved != url && !answers(saved) {
            p["base_url"] = json!(url);
            changed = true;
        }
    }
    if changed {
        let _ = save_settings(&s);
    }
}

pub fn leave_apple_default() {
    if settings()["provider"].as_str() != Some("apple") {
        return;
    }
    if let Some(last) = crate::db::pref("last_model").and_then(|v| v.as_str().map(str::to_string)).filter(|m| !m.starts_with("apple/")) {
        set_default_model(&last);
    }
}

fn repair_thinking(cfg: &mut Value) -> bool {
    if cfg["protocol"].as_str() != Some(MESSAGES) {
        return false;
    }
    let usual = cfg["model_defaults"]["max_output_tokens"].as_u64().unwrap_or(16384);
    let mut repaired = false;
    let mut repair = |model: &mut Value| {
        let limit = model["max_output_tokens"].as_u64().unwrap_or(usual);
        let levels = &model["reasoning_efforts"];
        let fits = levels.as_object().is_some_and(|levels| levels.values().all(|l| l["thinking"]["budget_tokens"].as_u64().is_none_or(|tokens| tokens < limit)));
        if !budgets_we_wrote(levels) || (fits && levels.get("none").is_some()) {
            return;
        }
        model["reasoning_efforts"] = thinking_budgets(limit);
        repaired = true;
    };
    if let Some(defaults) = cfg.get_mut("model_defaults") {
        repair(defaults);
    }
    for model in cfg.get_mut("model_metadata").and_then(Value::as_object_mut).into_iter().flat_map(|m| m.values_mut()) {
        repair(model);
    }
    repaired
}

pub fn migrate_legacy_model() {
    let mut s = settings();
    let mut repaired = false;
    if let Some(providers) = s["providers"].as_object_mut() {
        for (name, cfg) in providers.iter_mut() {
            if cfg["protocol"].as_str() == Some("openai-compatible") {
                cfg["protocol"] = json!("openai-chat-completions");
                repaired = true;
            }
            if (name == "antigravity" || name == "claude-code" || name == "opencode")
                && let Some(u) = cfg["base_url"].as_str().map(str::to_string)
                && u.starts_with("http://127.0.0.1:")
                && u.ends_with("/v1")
                && !u.contains(&format!("/{name}/v1"))
            {
                let next = u.replacen("/v1", &format!("/{name}/v1"), 1);
                cfg["base_url"] = json!(next);
                repaired = true;
            }
            if name != "apple" && cfg.get("fetch_models").is_none() {
                cfg["fetch_models"] = json!(true);
                repaired = true;
            }
            if let Some(hdrs) = cfg.get_mut("headers").and_then(Value::as_object_mut) {
                let before = hdrs.len();
                hdrs.retain(|_, v| v.is_object() && v.get("env").and_then(Value::as_str).is_some());
                if hdrs.len() != before {
                    repaired = true;
                }
                if hdrs.is_empty()
                    && let Some(obj) = cfg.as_object_mut()
                {
                    obj.remove("headers");
                    repaired = true;
                }
            }
            let protocol = cfg["protocol"].as_str().unwrap_or("openai-chat-completions").to_string();
            let (defaults, preset_meta) = provider_model_profile(name, &protocol);
            let picked = picked_models(cfg).is_some();
            // Saved before Claude refused a thinking budget. Every turn would fail.
            if name == "anthropic" && !picked {
                if has_thinking_budget(&cfg["model_defaults"]) {
                    cfg["model_defaults"] = defaults.clone();
                    repaired = true;
                }
                for (id, fresh) in &preset_meta {
                    if has_thinking_budget(&cfg["model_metadata"][id.as_str()]) && !has_thinking_budget(fresh) {
                        cfg["model_metadata"][id.as_str()] = fresh.clone();
                        repaired = true;
                    }
                }
            }
            if (picked || cfg["base_url"].as_str().is_some_and(is_openai_host)) && set_limits(cfg) {
                repaired = true;
            }
            if !picked && defaults.get("reasoning_efforts").is_some() {
                if !cfg["model_defaults"].is_object() {
                    cfg["model_defaults"] = defaults.clone();
                    repaired = true;
                } else if cfg["model_defaults"].get("reasoning_efforts").is_none() {
                    cfg["model_defaults"]["reasoning_efforts"] = defaults["reasoning_efforts"].clone();
                    repaired = true;
                }
            }
            if !preset_meta.is_empty() && !picked {
                if !cfg["model_metadata"].is_object() {
                    cfg["model_metadata"] = json!({});
                }
                if let Some(meta) = cfg["model_metadata"].as_object_mut() {
                    for (mid, mval) in preset_meta {
                        match meta.get_mut(&mid) {
                            None => {
                                meta.insert(mid, mval);
                                repaired = true;
                            }
                            Some(existing) if existing.is_object() && existing.get("reasoning_efforts").is_none() => {
                                if let Some(efforts) = mval.get("reasoning_efforts") {
                                    existing["reasoning_efforts"] = efforts.clone();
                                    repaired = true;
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            if repair_thinking(cfg) {
                repaired = true;
            }
        }
    }
    if let Some(provider) = s["provider"].as_str().map(str::to_string)
        && !s["models"][provider.as_str()].as_str().is_some_and(|model| !model.trim().is_empty())
        && let Some(model) = s["model"].as_str().map(str::to_string).filter(|model| !model.trim().is_empty())
        && (s["providers"].get(&provider).is_some() || PRESETS.iter().any(|p| p.name == provider) || BUILTIN.iter().any(|b| b.0 == provider))
    {
        let prefix = format!("{provider}/");
        let model = model.strip_prefix(&prefix).unwrap_or(&model).to_string();
        obj(&mut s, "models").insert(provider, json!(model));
        repaired = true;
    }
    repaired |= crate::copilot::heal(&mut s, None);
    if repaired && settings_size(&s) < MAX_SETTINGS {
        let _ = save_settings(&s);
    }
}

pub fn set_default_model(value: &str) {
    let Some((provider, model)) = value.split_once('/') else { return };
    let Ok(mut s) = settings_to_change() else { return };
    if !s["providers"].get(provider).is_some() && !BUILTIN.iter().any(|b| b.0 == provider) {
        return;
    }
    s["provider"] = json!(provider);
    s["model"] = json!(model);
    obj(&mut s, "models").insert(provider.to_string(), json!(model));
    let _ = save_settings(&s);
}

/// The first connected provider with a model, when no default was ever chosen.
fn unchosen_default(s: &Value, list: &[Provider]) -> Option<String> {
    if s["provider"].as_str().is_some_and(|p| !p.is_empty()) {
        return None;
    }
    list.iter().filter(|p| p.connected && p.name != "apple").find_map(|p| {
        let model = p.model.as_deref().map(str::trim).filter(|m| !m.is_empty())?;
        Some(format!("{}/{model}", p.name))
    })
}

/// Without a default the engine asks for its own gateway, even with a provider connected.
/// True only when a default was saved, so a caller that retries cannot loop.
pub fn use_connected_default() -> bool {
    let Some(value) = unchosen_default(&settings(), &providers().1) else { return false };
    set_default_model(&value);
    settings()["provider"].as_str().is_some_and(|p| !p.is_empty())
}

fn needs_a_saved_key(auth: &Value) -> bool {
    let helper = auth["command"].get(1).and_then(Value::as_str);
    let from_env = auth["env"].as_str().is_some_and(|name| std::env::var(name).is_ok());
    (auth["type"].as_str() == Some("bearer") && !from_env) || matches!(helper, Some("provider-key" | "copilot-token" | "kimi-token"))
}

fn default_instead(s: &Value, gateway_refused: bool, list: &[Provider], name: &str) -> Option<String> {
    let chosen = s["provider"].as_str().unwrap_or_default();
    let works = match (list.iter().find(|p| p.name == chosen), chosen) {
        (Some(p), _) => p.connected || !(p.builtin || needs_a_saved_key(&s["providers"][chosen]["auth"])),
        (None, "" | "gateway") => !gateway_refused,
        (None, other) => other == "google" || s["experimental"]["mods"] == json!(true),
    };
    let model = list.iter().find(|p| p.name == name && p.connected)?.model.as_deref().map(str::trim).filter(|m| !m.is_empty())?;
    (!works).then(|| format!("{name}/{model}"))
}

pub fn use_if_default_cannot_start(name: &str, gateway_refused: bool) {
    if let Some(value) = default_instead(&settings(), gateway_refused, &providers().1, name) {
        set_default_model(&value);
        let _ = crate::db::set_pref("last_model", json!(value));
    }
}

pub fn set_model_meta(provider: &str, model: &str, context_window: u64, max_output: u64) -> Result<(), String> {
    let mut s = settings();
    let entry = obj(&mut s, "providers").get_mut(provider).ok_or("unknown provider")?;
    if !entry["model_metadata"].is_object() {
        entry["model_metadata"] = json!({});
    }
    let meta = entry["model_metadata"].as_object_mut().unwrap();
    let slot = meta.entry(model.to_string()).or_insert_with(|| json!({"supports_tool_use": true, "supports_vision": false}));
    if slot["context_window"].as_u64() == Some(context_window) && slot["max_output_tokens"].as_u64() == Some(max_output) {
        return Ok(());
    }
    slot["context_window"] = json!(context_window);
    slot["max_output_tokens"] = json!(max_output);
    save_settings(&s)
}

pub fn remove_provider(name: &str) -> Result<(), String> {
    let mut s = settings_to_change()?;
    obj(&mut s, "providers").remove(name);
    obj(&mut s, "models").remove(name);
    let was_default = s["provider"].as_str() == Some(name);
    if was_default && let Some(root) = s.as_object_mut() {
        root.remove("provider");
        root.remove("model");
    }
    save_settings(&s)?;
    remove_key(name)?;
    if was_default {
        use_connected_default();
    }
    Ok(())
}

pub fn has_connected_provider() -> bool {
    let (_, list) = providers();
    list.iter().any(|p| p.connected)
}

pub fn compact_composer() -> bool {
    crate::db::pref("compact_composer").and_then(|v| v.as_bool()).unwrap_or(true)
}

pub fn login(login: &str) -> std::io::Result<std::process::Child> {
    engine::command().args(["login", login]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).spawn()
}

pub fn oauth_placeholder(i: usize) -> Provider {
    let p = &PRESETS[i];
    Provider { name: p.name.into(), label: p.label.into(), builtin: false, kind: Kind::Account, connected: false, key_hint: None, base_url: Some(p.url.into()), protocol: None, model: None, models: vec![], login: None, oauth: true }
}

pub fn oauth_sign_in(name: &str) -> Result<(), String> {
    if !crate::oauth::supports(name) {
        return Err("Could not sign in".into());
    }
    let key = if name == crate::oauth::POLLINATIONS { crate::oauth::pollinations_login()? } else { crate::oauth::openrouter_login()? };
    if !providers().1.iter().any(|p| p.name == name) {
        add_preset(name)?;
    }
    save_key(name, &key)
}

pub fn add_preset(name: &str) -> Result<(), String> {
    let p = PRESETS.iter().find(|p| p.name == name).ok_or("unknown provider")?;
    add_provider(p.name, p.url, PROTOCOLS[p.protocol].0, p.model, p.key)
}

/// Adds a local server at the address it answers on.
pub fn add_local(name: &str, url: &str) -> Result<(), String> {
    let p = PRESETS.iter().find(|p| p.name == name).ok_or("unknown provider")?;
    add_provider(p.name, url, PROTOCOLS[p.protocol].0, p.model, p.key)
}

pub fn google_unavailable(stderr: &str) -> bool {
    stderr.contains("no Google client secret")
}

pub fn logout(login: &str) -> Result<(), String> {
    let out = engine::command().args(["logout", login]).output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

pub fn proxy() -> (String, String) {
    let d = read(&dir().join("desktop.json"));
    (d["proxy"]["url"].as_str().unwrap_or_default().into(), d["proxy"]["noProxy"].as_str().unwrap_or_default().into())
}

pub fn set_proxy(url: &str, no_proxy: &str) -> Result<(), String> {
    let path = dir().join("desktop.json");
    let mut d = read(&path);
    if !d.is_object() {
        d = json!({});
    }
    let url = url.trim();
    if !url.is_empty() && !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("socks5://")) {
        return Err("The proxy must start with http://, https:// or socks5://".into());
    }
    d["proxy"] = json!({"url": url, "noProxy": no_proxy.trim()});
    write(&path, &d, true)
}

fn app_pref(key: &str) -> Value {
    crate::db::pref(key).unwrap_or(Value::Null)
}

fn set_app_pref(key: &str, value: Value) -> Result<(), String> {
    crate::db::set_pref(key, value)
}

pub fn onboarded() -> bool {
    app_pref("onboarded").as_bool().unwrap_or(false)
}

pub fn set_onboarded() -> Result<(), String> {
    set_app_pref("onboarded", json!(true))
}

pub fn language() -> Option<String> {
    app_pref("language").as_str().filter(|l| *l != "system").map(str::to_string)
}

pub fn set_language(code: Option<&str>) -> Result<(), String> {
    set_app_pref("language", json!(code.unwrap_or("system")))
}

pub fn notifications() -> bool {
    app_pref("notifications").as_bool().unwrap_or(true)
}

pub fn set_notifications(on: bool) -> Result<(), String> {
    set_app_pref("notifications", json!(on))
}

/// Waits on a fire-and-forget child off the UI thread, so it never lingers
/// as a zombie process. Returns whether it started.
#[allow(dead_code)]
pub(crate) fn reap(child: std::io::Result<std::process::Child>) -> bool {
    match child {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

pub fn play_attention_sound() {
    #[cfg(target_os = "macos")]
    {
        reap(std::process::Command::new("afplay").args(["-v", "0.5", "/System/Library/Sounds/Ping.aiff"]).spawn());
    }
    #[cfg(target_os = "linux")]
    {
        reap(std::process::Command::new("canberra-gtk-play").args(["-i", "dialog-question"]).spawn());
    }
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn MessageBeep(kind: u32) -> i32;
        }
        const MB_ICONASTERISK: u32 = 0x40;
        unsafe { MessageBeep(MB_ICONASTERISK) };
    }
}

/// `s` for use between single quotes in PowerShell, which also ends such a
/// string at a curly quote.
#[cfg(any(windows, test))]
pub fn ps_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
            out.push(c);
        }
        out.push(c);
    }
    out
}

/// For the model's own notifications. The app's are in `notices.rs`.
pub fn notify(title: &str, body: &str) {
    crate::notices::show(title, body, None, false);
}

#[derive(Clone)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
}

pub fn skills_dir() -> PathBuf {
    dir().join("skills")
}

pub fn skills() -> Vec<Skill> {
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(skills_dir()) else { return out };
    for e in rd.flatten() {
        let path = e.path();
        if path.join(".vouy-bundled").exists() {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path.join("SKILL.md")) else { continue };
        let field = |k: &str| text.lines().take(30).find_map(|l| l.strip_prefix(&format!("{k}:")).map(|v| v.trim().trim_matches('"').to_string()));
        out.push(Skill { name: field("name").unwrap_or_else(|| e.file_name().to_string_lossy().to_string()), description: field("description").unwrap_or_default(), path });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let target = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &target)?;
        } else {
            std::fs::copy(e.path(), target)?;
        }
    }
    Ok(())
}

pub fn add_skill(from: &Path) -> Result<String, String> {
    if !from.join("SKILL.md").is_file() {
        return Err("That folder has no SKILL.md".into());
    }
    let name = from.file_name().map(|n| n.to_string_lossy().to_string()).ok_or("Bad folder")?;
    let target = skills_dir().join(&name);
    if target.exists() {
        return Err(format!("A skill named {name} is already installed"));
    }
    copy_dir(from, &target).map_err(|e| e.to_string())?;
    Ok(name)
}

pub fn remove_skill(path: &Path) -> Result<(), String> {
    let trash = dir().join("trash");
    std::fs::create_dir_all(&trash).map_err(|e| e.to_string())?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    std::fs::rename(path, trash.join(format!("{name}.{stamp}"))).map_err(|e| e.to_string())
}

pub fn reveal(path: &Path) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    // explorer.exe mangles URLs with query strings and opens the wrong app
    // for some files; rundll32 hands both to their registered handler.
    #[cfg(windows)]
    {
        if path.is_dir() {
            // Explorer opens Documents for a path with forward slashes.
            let _ = std::process::Command::new("explorer").arg(path.to_string_lossy().replace('/', "\\")).spawn();
        } else {
            let _ = crate::engine::silent_cmd("rundll32").arg("url.dll,FileProtocolHandler").arg(path).spawn();
        }
    }
}

/// An icon starting with this is a picture on disk, not one of these.
pub const PROJECT_IMAGE: &str = "image:";
pub const PROJECT_ICONS: [&str; 40] = [
    "folder", "code", "terminal", "globe", "cube", "database", "server", "cloud", "laptop", "phone", "rocket", "bolt", "flask", "bug", "puzzle", "layers", "chart", "dollar", "cart", "briefcase", "book", "graduation", "file", "calendar", "chat",
    "users", "user", "heart", "star", "flag", "gamepad", "music", "film", "camera", "image", "palette", "leaf", "coffee", "home", "lock",
];
pub const PROJECT_COLORS: [u32; 10] = [0, 0x5aa9e6, 0x3fb8af, 0x5cb870, 0xe0b23c, 0xf28a3c, 0xf0604d, 0xf07ab8, 0xb38cf0, 0xa58a75];

pub fn project_style(path: &str) -> (Option<String>, u32) {
    crate::db::project_style(path)
}

pub fn set_project_style(path: &str, icon: Option<&str>, color: Option<u32>) -> Result<(), String> {
    crate::db::set_project_style(path, icon, color)
}

pub struct Preset {
    pub name: &'static str,
    pub label: &'static str,
    pub url: &'static str,
    pub protocol: usize,
    pub model: &'static str,
    pub key: bool,
}

pub fn provider_console(name: &str) -> Option<&'static str> {
    match name {
        "meta-muse" => Some("https://dev.meta.ai/"),
        "anthropic" => Some("https://platform.claude.com/settings/keys"),
        "gemini" => Some("https://aistudio.google.com/apikey"),
        "opencode-zen" => Some("https://opencode.ai/zen"),
        "poe" => Some("https://poe.com/api/keys"),
        "siliconflow-cn" => Some("https://cloud.siliconflow.cn/account/ak"),
        "nano-gpt" => Some("https://nano-gpt.com/api"),
        "openai" => Some("https://platform.openai.com/api-keys"),
        "groq" => Some("https://console.groq.com/keys"),
        "cerebras" => Some("https://cloud.cerebras.ai"),
        "nvidia" => Some("https://build.nvidia.com/settings/api-keys"),
        "mistral" => Some("https://console.mistral.ai/api-keys"),
        "cohere" => Some("https://dashboard.cohere.com/api-keys"),
        "huggingface" => Some("https://huggingface.co/settings/tokens"),
        "modelscope" => Some("https://modelscope.cn/my/myaccesstoken"),
        "llm7" => Some("https://token.llm7.io"),
        "io-net" => Some("https://ai.io.net/ai/api-keys"),
        "llmgateway" => Some("https://llmgateway.io/dashboard"),
        "zenmux" => Some("https://zenmux.ai"),
        "poolside" => Some("https://platform.poolside.ai"),
        "reka" => Some("https://platform.reka.ai"),
        "longcat" => Some("https://longcat.chat/platform/api_keys"),
        "near-ai" => Some("https://cloud.near.ai"),
        "bedrock" => Some("https://console.aws.amazon.com/bedrock/home"),
        _ => None,
    }
}

pub const PRESETS: [Preset; 88] = [
    Preset { name: "copilot", label: "GitHub Copilot", url: "https://api.githubcopilot.com", protocol: 0, model: crate::copilot::AUTO, key: false },
    Preset { name: "openrouter", label: "OpenRouter", url: "https://openrouter.ai/api/v1", protocol: 0, model: "openrouter/auto", key: true },
    Preset { name: "pollinations", label: "Pollinations", url: "https://gen.pollinations.ai/v1", protocol: 0, model: "", key: true },
    Preset { name: "modelscope", label: "ModelScope", url: "https://api-inference.modelscope.cn/v1", protocol: 0, model: "", key: true },
    Preset { name: "llm7", label: "LLM7", url: "https://api.llm7.io/v1", protocol: 0, model: "", key: true },
    Preset { name: "io-net", label: "io.net Intelligence", url: "https://api.intelligence.io.solutions/api/v1", protocol: 0, model: "", key: true },
    Preset { name: "openai", label: "OpenAI", url: "https://api.openai.com/v1", protocol: 0, model: "", key: true },
    Preset { name: "meta-muse", label: "Meta Muse", url: "https://api.meta.ai/v1", protocol: 0, model: "muse-spark-1.3", key: true },
    Preset { name: "anthropic", label: "Anthropic (Claude Sonnet, Opus)", url: "https://api.anthropic.com/v1", protocol: 1, model: "claude-sonnet-5-6", key: true },
    Preset { name: "deepseek", label: "DeepSeek", url: "https://api.deepseek.com/v1", protocol: 0, model: "deepseek-flash", key: true },
    Preset { name: "xai", label: "xAI", url: "https://api.x.ai/v1", protocol: 0, model: "", key: true },
    Preset { name: "gemini", label: "Google AI Studio", url: "https://generativelanguage.googleapis.com/v1beta/openai", protocol: 0, model: "gemini-3.8-flash", key: true },
    Preset { name: "mistral", label: "Mistral", url: "https://api.mistral.ai/v1", protocol: 0, model: "mistral-large-latest", key: true },
    Preset { name: "groq", label: "Groq", url: "https://api.groq.com/openai/v1", protocol: 0, model: "", key: true },
    Preset { name: "cerebras", label: "Cerebras", url: "https://api.cerebras.ai/v1", protocol: 0, model: "", key: true },
    Preset { name: "together", label: "Together", url: "https://api.together.xyz/v1", protocol: 0, model: "", key: true },
    Preset { name: "fireworks", label: "Fireworks", url: "https://api.fireworks.ai/inference/v1", protocol: 0, model: "", key: true },
    Preset { name: "deepinfra", label: "DeepInfra", url: "https://api.deepinfra.com/v1/openai", protocol: 0, model: "", key: true },
    Preset { name: "huggingface", label: "Hugging Face", url: "https://router.huggingface.co/v1", protocol: 0, model: "", key: true },
    Preset { name: "nebius", label: "Nebius", url: "https://api.tokenfactory.nebius.com/v1", protocol: 0, model: "", key: true },
    Preset { name: "sambanova", label: "SambaNova", url: "https://api.sambanova.ai/v1", protocol: 0, model: "", key: true },
    Preset { name: "cohere", label: "Cohere", url: "https://api.cohere.ai/compatibility/v1", protocol: 0, model: "command-a-plus-05-2026", key: true },
    Preset { name: "perplexity", label: "Perplexity", url: "https://api.perplexity.ai", protocol: 0, model: "sonar-pro", key: true },
    Preset { name: "requesty", label: "Requesty", url: "https://router.requesty.ai/v1", protocol: 0, model: "", key: true },
    Preset { name: "moonshot", label: "Moonshot Kimi", url: "https://api.moonshot.ai/v1", protocol: 0, model: "", key: true },
    Preset { name: "kimi-code", label: "Kimi Code", url: "https://api.kimi.com/coding/v1", protocol: 0, model: "kimi-for-coding", key: true },
    Preset { name: "zai", label: "Z.ai GLM", url: "https://api.z.ai/api/paas/v4", protocol: 0, model: "glm-5.4", key: true },
    Preset { name: "zai-coding", label: "Z.ai Coding Plan", url: "https://api.z.ai/api/coding/paas/v4", protocol: 0, model: "glm-5.4", key: true },
    Preset { name: "qwen", label: "Alibaba Qwen", url: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1", protocol: 0, model: "qwen4-max", key: true },
    Preset { name: "minimax", label: "MiniMax", url: "https://api.minimax.io/v1", protocol: 0, model: "MiniMax-M4", key: true },
    Preset { name: "mimo", label: "Xiaomi MiMo", url: "https://api.xiaomimimo.com/v1", protocol: 0, model: "", key: true },
    Preset { name: "opencode-zen", label: "OpenCode Zen", url: "https://opencode.ai/zen/v1", protocol: 0, model: "", key: true },
    Preset { name: "inception", label: "Inception", url: "https://api.inceptionlabs.ai/v1", protocol: 0, model: "", key: true },
    Preset { name: "venice", label: "Venice", url: "https://api.venice.ai/api/v1", protocol: 0, model: "", key: true },
    Preset { name: "novita", label: "Novita AI", url: "https://api.novita.ai/openai", protocol: 0, model: "", key: true },
    Preset { name: "chutes", label: "Chutes", url: "https://llm.chutes.ai/v1", protocol: 0, model: "", key: true },
    Preset { name: "baseten", label: "Baseten", url: "https://inference.baseten.co/v1", protocol: 0, model: "", key: true },
    Preset { name: "siliconflow", label: "SiliconFlow", url: "https://api.siliconflow.com/v1", protocol: 0, model: "", key: true },
    Preset { name: "vercel-ai-gateway", label: "Vercel AI Gateway", url: "https://ai-gateway.vercel.sh/v1", protocol: 0, model: "", key: true },
    Preset { name: "nvidia", label: "NVIDIA NIM", url: "https://integrate.api.nvidia.com/v1", protocol: 0, model: "", key: true },
    Preset { name: "hyperbolic", label: "Hyperbolic", url: "https://api.hyperbolic.ai/inference/v1", protocol: 0, model: "glm-5.3-flash", key: true },
    Preset { name: "kilo", label: "Kilo Gateway", url: "https://ai-gateway.kilo.ai/api/v1", protocol: 0, model: "", key: true },
    Preset { name: "poe", label: "Poe", url: "https://api.poe.com/v1", protocol: 0, model: "", key: true },
    Preset { name: "nano-gpt", label: "NanoGPT", url: "https://api.nano-gpt.com/api/v1", protocol: 0, model: "z-ai/glm-5.3", key: true },
    Preset { name: "wandb", label: "CoreWeave Inference (W&B)", url: "https://api.inference.wandb.ai/v1", protocol: 0, model: "zai-org/GLM-5.3", key: true },
    Preset { name: "digitalocean", label: "DigitalOcean", url: "https://inference.do-ai.run/v1", protocol: 0, model: "deepseek-v4.1-flash", key: true },
    Preset { name: "scaleway", label: "Scaleway", url: "https://api.scaleway.ai/v1", protocol: 0, model: "", key: true },
    Preset { name: "ovhcloud", label: "OVHcloud", url: "https://oai.endpoints.kepler.ai.cloud.ovh.net/v1", protocol: 0, model: "", key: true },
    Preset { name: "friendli", label: "Friendli", url: "https://api.friendli.ai/serverless/v1", protocol: 0, model: "zai-org/GLM-5.4", key: true },
    Preset { name: "featherless", label: "Featherless", url: "https://api.featherless.ai/v1", protocol: 0, model: "Qwen/Qwen3.8-27B", key: true },
    Preset { name: "parasail", label: "Parasail", url: "https://api.parasail.io/v1", protocol: 0, model: "", key: true },
    Preset { name: "upstage", label: "Upstage Solar", url: "https://api.upstage.ai/v1", protocol: 0, model: "solar-pro-4", key: true },
    Preset { name: "arcee", label: "Arcee", url: "https://api.arcee.ai/api/v1", protocol: 0, model: "", key: true },
    Preset { name: "stepfun", label: "StepFun", url: "https://api.stepfun.com/v1", protocol: 0, model: "step-5", key: true },
    Preset { name: "byteplus", label: "BytePlus ModelArk", url: "https://ark.ap-southeast.bytepluses.com/api/v3", protocol: 0, model: "dola-seed-2-1-turbo-260628", key: true },
    Preset { name: "volcengine", label: "Volcengine Ark (China)", url: "https://ark.cn-beijing.volces.com/api/v3", protocol: 0, model: "doubao-seed-2-2-turbo-261215", key: true },
    Preset { name: "zhipu", label: "Zhipu GLM (China)", url: "https://open.bigmodel.cn/api/paas/v4", protocol: 0, model: "glm-5.4", key: true },
    Preset { name: "moonshot-cn", label: "Moonshot Kimi (China)", url: "https://api.moonshot.cn/v1", protocol: 0, model: "kimi-k3.1-pro", key: true },
    Preset { name: "minimax-cn", label: "MiniMax (China)", url: "https://api.minimax.cn/v1", protocol: 0, model: "MiniMax-M4", key: true },
    Preset { name: "siliconflow-cn", label: "SiliconFlow (China)", url: "https://api.siliconflow.cn/v1", protocol: 0, model: "", key: true },
    Preset { name: "bedrock", label: "Amazon Bedrock", url: "https://bedrock-mantle.us-east-1.api.aws/v1", protocol: 0, model: "", key: true },
    Preset { name: "opencode-go", label: "OpenCode Go", url: "https://opencode.ai/inference/go/openai/v1", protocol: 0, model: "", key: true },
    Preset { name: "llmgateway", label: "LLM Gateway", url: "https://api.llmgateway.io/v1", protocol: 0, model: "", key: true },
    Preset { name: "zenmux", label: "ZenMux", url: "https://zenmux.ai/api/v1", protocol: 0, model: "", key: true },
    Preset { name: "aihubmix", label: "AiHubMix", url: "https://aihubmix.com/v1", protocol: 0, model: "", key: true },
    Preset { name: "aimlapi", label: "AI/ML API", url: "https://api.aimlapi.com/v1", protocol: 0, model: "", key: true },
    Preset { name: "poolside", label: "Poolside", url: "https://inference.poolside.ai/v1", protocol: 0, model: "", key: true },
    Preset { name: "reka", label: "Reka", url: "https://api.reka.ai/v1", protocol: 0, model: "", key: true },
    Preset { name: "writer", label: "Writer", url: "https://api.writer.com/v1", protocol: 0, model: "", key: true },
    Preset { name: "longcat", label: "LongCat", url: "https://api.longcat.chat/openai/v1", protocol: 0, model: "", key: true },
    Preset { name: "sarvam", label: "Sarvam", url: "https://api.sarvam.ai/v1", protocol: 0, model: "", key: true },
    Preset { name: "morph", label: "Morph", url: "https://api.morphllm.com/v1", protocol: 0, model: "", key: true },
    Preset { name: "inference-net", label: "Inference.net", url: "https://api.inference.net/v1", protocol: 0, model: "", key: true },
    Preset { name: "gmicloud", label: "GMI Cloud", url: "https://api.gmi-serving.com/v1", protocol: 0, model: "", key: true },
    Preset { name: "atlascloud", label: "Atlas Cloud", url: "https://api.atlascloud.ai/v1", protocol: 0, model: "", key: true },
    Preset { name: "crusoe", label: "Crusoe", url: "https://api.inference.crusoecloud.com/v1", protocol: 0, model: "", key: true },
    Preset { name: "vultr", label: "Vultr", url: "https://api.vultrinference.com/v1", protocol: 0, model: "", key: true },
    Preset { name: "synthetic", label: "Synthetic", url: "https://api.synthetic.new/openai/v1", protocol: 0, model: "", key: true },
    Preset { name: "near-ai", label: "NEAR AI", url: "https://cloud-api.near.ai/v1", protocol: 0, model: "", key: true },
    Preset { name: "phala", label: "Phala", url: "https://inference.phala.com/v1", protocol: 0, model: "", key: true },
    Preset { name: "stepfun-intl", label: "StepFun (Global)", url: "https://api.stepfun.ai/v1", protocol: 0, model: "", key: true },
    Preset { name: "zhipu-coding", label: "Zhipu Coding Plan (China)", url: "https://open.bigmodel.cn/api/coding/paas/v4", protocol: 0, model: "", key: true },
    Preset { name: "lmstudio", label: "LM Studio", url: "http://localhost:1234/v1", protocol: 0, model: "", key: false },
    Preset { name: "ollama-local", label: "Ollama", url: "http://localhost:11434/v1", protocol: 0, model: "", key: false },
    Preset { name: "ollama-cloud", label: "Ollama Cloud", url: "http://localhost:11434/v1", protocol: 0, model: "gpt-oss:120b-cloud", key: false },
    Preset { name: "llama-cpp", label: "llama.cpp", url: "http://localhost:9931/v1", protocol: 0, model: "", key: false },
    Preset { name: "vllm", label: "vLLM", url: "http://localhost:8000/v1", protocol: 0, model: "", key: false },
    Preset { name: "jan", label: "Jan", url: "http://localhost:1337/v1", protocol: 0, model: "", key: false },
];

pub fn imessage_to() -> Option<String> {
    crate::db::pref("imessage_to").and_then(|v| v.as_str().map(str::to_string)).filter(|s| !s.trim().is_empty())
}

pub fn valid_handle(to: &str) -> bool {
    let digits = to.chars().filter(|c| c.is_ascii_digit()).count();
    let phone = digits >= 7 && to.chars().all(|c| c.is_ascii_digit() || " +-().".contains(c));
    let email = to.split_once('@').is_some_and(|(a, b)| !a.is_empty() && b.contains('.') && !to.contains(' '));
    phone || email
}

pub fn set_imessage_to(to: &str) -> Result<(), String> {
    if !to.is_empty() && !valid_handle(to) {
        return Err("Enter a phone number or an email".into());
    }
    crate::db::set_pref("imessage_to", serde_json::json!(to)).map_err(|e| e.to_string())
}

static SENT_TEXTS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn remember_sent(text: &str) {
    if let Ok(mut v) = SENT_TEXTS.lock() {
        v.push(text.trim().to_string());
        if v.len() > 40 {
            v.remove(0);
        }
    }
}

pub fn was_sent(text: &str) -> bool {
    SENT_TEXTS.lock().map(|v| v.iter().any(|s| s == text.trim())).unwrap_or(false)
}

pub fn human_status(title: &str, ok: bool) -> String {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos() as usize).unwrap_or(0);
    let done = [
        format!("Hey, I finished {title}. Take a look when you get a sec."),
        format!("All done with {title}. Let me know if you want anything changed."),
        format!("{title} is ready for you. Nothing scary happened."),
    ];
    let stuck = [
        format!("Heads up, I stopped partway through {title}. Want me to try again?"),
        format!("I hit a snag on {title}. Check in when you can."),
    ];
    if ok { done[n % done.len()].clone() } else { stuck[n % stuck.len()].clone() }
}

pub fn send_imessage(to: &str, text: &str) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("iMessage works only on a Mac".into());
    }
    remember_sent(text);
    let out = std::process::Command::new("osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "tell application \"Messages\" to send (item 2 of argv) to participant (item 1 of argv) of (1st account whose service type = iMessage)",
            "-e",
            "end run",
            to,
            text,
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err("Messages could not send it. Open Messages and sign in to iMessage.".into()) }
}

pub fn email_to() -> Vec<String> {
    crate::db::pref("email_to")
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn email_from() -> Option<String> {
    crate::db::pref("email_from").and_then(|v| v.as_str().map(str::to_string)).filter(|s| !s.trim().is_empty())
}

pub fn set_email(to: &str, from: &str) -> Result<(), String> {
    let list: Vec<&str> = to.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    if list.iter().any(|a| !valid_handle(a) || !a.contains('@')) {
        return Err("Enter valid email addresses separated by commas".into());
    }
    let from = from.trim();
    if !from.is_empty() && !from.contains('@') {
        return Err("Enter the email address of an account set up in Mail".into());
    }
    crate::db::set_pref("email_to", serde_json::json!(list.join(", "))).map_err(|e| e.to_string())?;
    crate::db::set_pref("email_from", serde_json::json!(from)).map_err(|e| e.to_string())
}

pub fn send_email(to: &str, from: Option<&str>, subject: &str, body: &str) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("Mail sending works only on a Mac".into());
    }
    if !to.contains('@') {
        return Err("Enter a valid email address".into());
    }
    let out = std::process::Command::new("osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "tell application \"Mail\"",
            "-e",
            "set m to make new outgoing message with properties {subject:(item 2 of argv), content:(item 3 of argv), visible:false}",
            "-e",
            "tell m to make new to recipient at end of to recipients with properties {address:(item 1 of argv)}",
            "-e",
            "if (item 4 of argv) is not \"\" then set sender of m to (item 4 of argv)",
            "-e",
            "send m",
            "-e",
            "end tell",
            "-e",
            "end run",
            to,
            subject,
            body,
            from.unwrap_or(""),
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err("Mail could not send it. Open Mail, add the account, and allow automation.".into()) }
}

pub fn email_all(subject: &str, body: &str) -> Result<usize, String> {
    let from = email_from();
    let list = email_to();
    if list.is_empty() {
        return Err("Add an email address first".into());
    }
    let mut sent = 0;
    let mut last = String::new();
    for to in &list {
        match send_email(to, from.as_deref(), subject, body) {
            Ok(()) => sent += 1,
            Err(e) => last = e,
        }
    }
    if sent == 0 { Err(last) } else { Ok(sent) }
}

fn bundled_done_sound() -> Option<PathBuf> {
    let custom_aiff = dir().join("sounds/done.aiff");
    if custom_aiff.exists() {
        return Some(custom_aiff);
    }
    let custom_wav = dir().join("sounds/done.wav");
    if custom_wav.exists() {
        return Some(custom_wav);
    }
    let cached = dir().join("cache/done.wav");
    if !cached.exists() {
        let _ = std::fs::create_dir_all(cached.parent()?);
        std::fs::write(&cached, include_bytes!("../assets/sounds/done.wav")).ok()?;
    }
    Some(cached)
}

pub fn auto_compact_percent() -> u8 {
    let v = read(&dir().join("settings.json"));
    v["auto_compact_percent"].as_u64().map(|n| n.clamp(10, 80) as u8).unwrap_or(65)
}

pub fn set_auto_compact_percent(pct: u8) -> Result<(), String> {
    let path = dir().join("settings.json");
    let mut v = read(&path);
    if !v.is_object() {
        v = json!({});
    }
    v["auto_compact_percent"] = json!(pct.clamp(10, 80));
    write(&path, &v, false)
}

pub fn computer_use_enabled() -> bool {
    crate::db::pref("computer_use").and_then(|v| v.as_bool()).unwrap_or(true)
}

pub fn agent_team_enabled() -> bool {
    crate::db::pref("agent_team").and_then(|v| v.as_bool()).unwrap_or(true)
}

pub fn persistent_mode_enabled() -> bool {
    crate::db::pref("persistent_mode").and_then(|v| v.as_bool()).unwrap_or(false)
}

pub fn crew_beta_enabled() -> bool {
    crate::db::pref("beta_crew").and_then(|v| v.as_bool()).unwrap_or(true)
}

pub fn set_crew_beta_enabled(v: bool) {
    let _ = crate::db::set_pref("beta_crew", json!(v));
}

pub fn glide_beta_enabled() -> bool {
    crate::db::pref("beta_glide").and_then(|v| v.as_bool()).unwrap_or(true)
}

pub fn set_glide_beta_enabled(v: bool) {
    let _ = crate::db::set_pref("beta_glide", json!(v));
}

pub fn trivial_fast_path_enabled() -> bool {
    crate::db::pref("trivial_fast_path").and_then(|v| v.as_bool()).unwrap_or(true)
}

pub fn set_trivial_fast_path_enabled(v: bool) {
    let _ = crate::db::set_pref("trivial_fast_path", json!(v));
}

pub fn prompt_caching_enabled() -> bool {
    crate::db::pref("prompt_caching").and_then(|v| v.as_bool()).unwrap_or(true)
}

pub fn set_prompt_caching_enabled(v: bool) {
    let _ = crate::db::set_pref("prompt_caching", json!(v));
}

pub fn cache_warming_enabled() -> bool {
    crate::db::pref("cache_warming").and_then(|v| v.as_bool()).unwrap_or(false)
}

pub fn set_cache_warming_enabled(v: bool) {
    let _ = crate::db::set_pref("cache_warming", json!(v));
}

pub fn reduced_motion_enabled() -> bool {
    crate::db::pref("reduced_motion").and_then(|v| v.as_bool()).unwrap_or(false)
}

pub fn set_reduced_motion_enabled(v: bool) {
    let _ = crate::db::set_pref("reduced_motion", json!(v));
}

pub fn play_done_sound() {
    let Some(path) = bundled_done_sound() else { return };
    #[cfg(target_os = "macos")]
    {
        reap(std::process::Command::new("afplay").args(["-v", "0.65"]).arg(&path).spawn());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if !reap(std::process::Command::new("paplay").arg(&path).spawn()) {
            reap(std::process::Command::new("aplay").args(["-q"]).arg(&path).spawn());
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let p = ps_quoted(&path.to_string_lossy());
        let _ = std::process::Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &format!("(New-Object Media.SoundPlayer '{p}').PlaySync()")])
            .creation_flags(0x0800_0000)
            .spawn();
    }
}

/// Keeps the computer awake until `kill`.
#[cfg(not(windows))]
pub type Awake = std::process::Child;

/// Windows ties the request to the thread that made it, so `keep_awake` and
/// `kill` both run on the main thread. It also ends with the app.
#[cfg(windows)]
pub struct Awake;

#[cfg(windows)]
impl Awake {
    const CONTINUOUS: u32 = 0x8000_0000;
    const SYSTEM_REQUIRED: u32 = 0x1;

    fn set(flags: u32) -> bool {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetThreadExecutionState(flags: u32) -> u32;
        }
        unsafe { SetThreadExecutionState(flags) != 0 }
    }

    pub fn kill(&mut self) -> std::io::Result<()> {
        Self::set(Self::CONTINUOUS);
        Ok(())
    }

    pub fn wait(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub fn keep_awake() -> Option<Awake> {
    #[cfg(target_os = "macos")]
    return std::process::Command::new("caffeinate").args(["-i", "-w", &std::process::id().to_string()]).spawn().ok();
    #[cfg(all(unix, not(target_os = "macos")))]
    return std::process::Command::new("systemd-inhibit").args(["--what=idle:sleep", "--why=Vouy task running", "sh", "-c", "while kill -0 $1 2>/dev/null; do sleep 2; done", "sh", &std::process::id().to_string()]).spawn().ok();
    #[cfg(windows)]
    return Awake::set(Awake::CONTINUOUS | Awake::SYSTEM_REQUIRED).then_some(Awake);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powershell_strings_survive_every_single_quote() {
        assert_eq!(ps_quoted("it's don\u{2019}t"), "it''s don\u{2019}\u{2019}t");
        assert_eq!(ps_quoted("plain"), "plain");
    }

    #[test]
    fn google_secret_error_is_detected() {
        assert!(google_unavailable("vouy login google: this build has no Google client secret, so it cannot sign in with Google."));
        assert!(!google_unavailable("Sign-in was canceled."));
    }

    #[test]
    fn presets_are_unique_and_valid() {
        let mut seen = std::collections::HashSet::new();
        for p in PRESETS.iter() {
            assert!(seen.insert(p.name), "{}", p.name);
            assert!(p.url.starts_with("http"));
            assert!(p.protocol < PROTOCOLS.len());
            assert!(!BUILTIN.iter().any(|b| b.0 == p.name));
        }
    }

    #[test]
    fn every_remote_preset_is_https_and_every_local_one_needs_no_key() {
        for p in PRESETS.iter() {
            let local = p.url.starts_with("http://localhost:");
            assert!(local || p.url.starts_with("https://"), "{}", p.name);
            assert!(!local || !p.key, "{}", p.name);
            assert!(!p.url.ends_with('/') && !p.url.contains(['{', '<']), "{}", p.name);
        }
    }

    #[test]
    fn a_connected_provider_becomes_the_default_only_when_none_was_chosen() {
        let provider = |name: &str, connected: bool, model: Option<&str>| Provider {
            name: name.into(),
            label: name.into(),
            builtin: false,
            kind: Kind::Key,
            connected,
            key_hint: None,
            base_url: None,
            protocol: None,
            model: model.map(str::to_string),
            models: vec![],
            login: None,
            oauth: false,
        };
        let list = [provider("no-key", false, Some("a")), provider("no-model", true, None), provider("blank", true, Some(" ")), provider("mine", true, Some("org/model"))];
        assert_eq!(unchosen_default(&json!({}), &list).as_deref(), Some("mine/org/model"));
        assert_eq!(unchosen_default(&json!({"provider": "other"}), &list), None);
        assert_eq!(unchosen_default(&json!({}), &list[..3]), None);
    }

    #[test]
    fn a_provider_name_is_one_the_engine_takes() {
        for good in ["my-provider", "a", "Acme_2"] {
            assert!(check_provider_name(good).is_ok(), "{good}");
        }
        for bad in ["", "2fast", "-a", "a.b", "a b", "caf\u{e9}", "gateway", "Google", "CODEX", &"a".repeat(41)] {
            assert!(check_provider_name(bad).is_err(), "{bad}");
        }
        assert!(has_its_own_page("openrouter") && has_its_own_page("apple") && !has_its_own_page("my-provider"));
    }

    #[test]
    fn a_base_url_is_cleaned_and_checked() {
        let chat = "openai-chat-completions";
        let good = [
            (" https://api.example.com/v1/ ", chat, "https://api.example.com/v1"),
            ("https://api.example.com/v1/chat/completions", chat, "https://api.example.com/v1"),
            ("https://api.example.com/v1/responses/", "openai-responses", "https://api.example.com/v1"),
            ("https://api.anthropic.com", "anthropic-messages", "https://api.anthropic.com/v1"),
            ("https://api.anthropic.com/v1/messages", "anthropic-messages", "https://api.anthropic.com/v1"),
            ("https://proxy.example.com/anthropic/v2beta", "anthropic-messages", "https://proxy.example.com/anthropic/v2beta"),
            ("http://localhost:11434", chat, "http://localhost:11434"),
            ("http://[::1]:8080/v1", chat, "http://[::1]:8080/v1"),
        ];
        for (typed, protocol, url) in good {
            assert_eq!(clean_base_url(typed, protocol).as_deref(), Ok(url));
        }
        for bad in ["", "api.example.com", "ftp://a.b", "https://", "https://a b", "https://user@host", "https://a.b/?q=1", "https://a.b/#x", "https://-a.b", "https://a..b", "https://a.b:0", "https://a.b:99999", "https://a.b:", "https://a.b/%zz", "https://a.b/%0a", "https://[nope]"] {
            assert!(clean_base_url(bad, chat).is_err(), "{bad}");
        }
        let saved = json!({"protocol": "anthropic-messages", "base_url": "https://odd.example.com"});
        assert_eq!(kept_or_clean_url(&saved, "https://odd.example.com ", "anthropic-messages").as_deref(), Ok("https://odd.example.com"));
        assert_eq!(kept_or_clean_url(&saved, "https://new.example.com", "anthropic-messages").as_deref(), Ok("https://new.example.com/v1"));
    }

    fn custom<'a>(models: &'a [String], protocol: &'a str, needs_key: bool) -> CustomProvider<'a> {
        CustomProvider { name: "acme", base_url: "https://api.acme.test/v1", protocol, models: Some(models), needs_key, limits: &[] }
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| id.to_string()).collect()
    }

    #[test]
    fn a_custom_provider_keeps_every_chosen_model() {
        let mut s = json!({"provider": "other", "model": "o1", "theme": "dark"});
        write_custom_provider(&mut s, &custom(&ids(&["b", "org/a", "c"]), "openai-chat-completions", true)).unwrap();
        let p = &s["providers"]["acme"];
        assert_eq!(picked_models(p), Some(ids(&["b", "org/a", "c"])));
        assert_eq!((&p["fetch_models"], &p["tool_choice_mode"]), (&json!(false), &json!("send")));
        assert_eq!(p["auth"], json!({"type": "bearer", "env": "ACME_API_KEY"}));
        assert!(p["model_defaults"].is_object());
        assert_eq!(p["model_metadata"]["org/a"], json!({}));
        assert_eq!(s["models"]["acme"], "b");
        assert_eq!((&s["provider"], &s["model"], &s["theme"]), (&json!("other"), &json!("o1"), &json!("dark")));
    }

    #[test]
    fn editing_changes_only_what_was_edited() {
        let mut s = json!({
            "provider": "acme", "model": "old",
            "models": {"acme": "old"},
            "providers": {"acme": {
                "protocol": "openai-chat-completions", "base_url": "https://api.acme.test/v1",
                "auth": {"type": "command", "command": ["vouy", "provider-key", "acme"]},
                "headers": {"X-Team": "a"}, "fetch_models": false,
                "model_defaults": {"context_window": 1000},
                "model_metadata": {"old": {}, "kept": {"context_window": 5}}
            }}
        });
        let chat = "openai-chat-completions";
        write_custom_provider(&mut s, &custom(&ids(&["new", "kept"]), chat, true)).unwrap();
        let p = s["providers"]["acme"].clone();
        assert_eq!(p["model_metadata"], json!({"new": {}, "kept": {"context_window": 5}}));
        assert_eq!((&p["headers"], &p["auth"]["type"], &p["model_defaults"]), (&json!({"X-Team": "a"}), &json!("command"), &json!({"context_window": 1000})));
        assert_eq!((&s["models"]["acme"], &s["model"]), (&json!("new"), &json!("new")));

        write_custom_provider(&mut s, &custom(&ids(&["kept", "new"]), chat, false)).unwrap();
        assert_eq!(s["providers"]["acme"]["auth"], json!({"type": "none"}));
        assert_eq!(s["model"], "new");

        write_custom_provider(&mut s, &custom(&ids(&["kept"]), "anthropic-messages", true)).unwrap();
        let p = &s["providers"]["acme"];
        assert_eq!((&p["protocol"], &p["headers"], &p["auth"]["type"]), (&json!("anthropic-messages"), &json!({"X-Team": "a"}), &json!("bearer")));
        assert!(p.get("tool_choice_mode").is_none());
        assert_eq!(p["model_metadata"], json!({"kept": {}}));
    }

    #[test]
    fn a_provider_that_lists_its_own_models_does_so_until_they_are_picked() {
        let old = json!({"providers": {"acme": {"protocol": "openai-responses", "base_url": "https://api.acme.test/v1", "auth": {"type": "none"}, "fetch_models": true, "model_metadata": {"a": {"context_window": 9}}}}});
        let mut s = old.clone();
        s["models"] = json!({"acme": "from-the-server"});
        write_custom_provider(&mut s, &CustomProvider { models: None, ..custom(&[], "openai-responses", false) }).unwrap();
        assert_eq!(s["providers"], old["providers"]);
        assert_eq!(s["models"]["acme"], "from-the-server");
        assert_eq!(picked_models(&s["providers"]["acme"]), None);
        write_custom_provider(&mut s, &custom(&ids(&["a", "b"]), "openai-responses", false)).unwrap();
        assert_eq!(picked_models(&s["providers"]["acme"]), Some(ids(&["a", "b"])));
        assert_eq!(s["providers"]["acme"]["model_metadata"]["a"], json!({"context_window": 9}));
        assert!(s["providers"]["acme"]["model_metadata"]["b"]["context_window"].is_number());
    }

    #[test]
    fn a_picked_list_that_was_not_changed_keeps_the_default_model() {
        let mut s = json!({
            "models": {"acme": "b"},
            "providers": {"acme": {"protocol": CHAT, "base_url": "https://api.acme.test/v1", "auth": {"type": "none"}, "fetch_models": false, "model_defaults": {}, "model_metadata": {"a": {}, "b": {}}}}
        });
        let kept = s["providers"]["acme"].clone();
        write_custom_provider(&mut s, &CustomProvider { models: None, ..custom(&[], CHAT, false) }).unwrap();
        assert_eq!((&s["providers"]["acme"], &s["models"]["acme"]), (&kept, &json!("b")));

        write_custom_provider(&mut s, &CustomProvider { models: None, ..custom(&[], MESSAGES, false) }).unwrap();
        assert_eq!(picked_models(&s["providers"]["acme"]), Some(ids(&["a", "b"])));
        assert_eq!(s["models"]["acme"], "b");
    }

    fn written(name: &str, base_url: &str, protocol: &str, models: &[&str], limits: &[(&str, &str)]) -> Value {
        let mut s = json!({});
        let models = ids(models);
        write_custom_provider(&mut s, &CustomProvider { name, base_url, protocol, models: Some(&models), needs_key: true, limits }).unwrap();
        s["providers"][name].clone()
    }

    #[test]
    fn openai_models_get_the_reply_limit_and_levels_they_accept() {
        let p = written("mine", "https://api.openai.com/v1", CHAT, &["gpt-5.4", "gpt-4o", "gpt-5-chat-latest"], &[]);
        assert_eq!(p["model_defaults"][LIMIT_FIELD], NEW_LIMIT);
        assert!(p["model_defaults"].get("reasoning_efforts").is_none());
        assert_eq!(p["model_metadata"]["gpt-5.4"]["reasoning_efforts"]["low"], json!({"reasoning_effort": "low"}));
        assert_eq!((&p["model_metadata"]["gpt-4o"], &p["model_metadata"]["gpt-5-chat-latest"]), (&json!({}), &json!({})));

        let p = written("openai", "https://api.openai.com/v1", RESPONSES, &["o4-mini", "gpt-4.1"], &[]);
        assert_eq!(p["model_metadata"]["o4-mini"]["reasoning_efforts"]["high"], json!({"reasoning": {"effort": "high"}}));
        assert_eq!(p["model_metadata"]["gpt-4.1"], json!({}));
        assert_eq!(p["model_defaults"]["supports_vision"], true);
        assert!(!p.to_string().contains(LIMIT_FIELD));

        let p = written("gate", "https://gate.example.com/v1", CHAT, &["openai/gpt-5-mini", "llama3"], &[]);
        assert_eq!(p["model_metadata"], json!({"openai/gpt-5-mini": {LIMIT_FIELD: NEW_LIMIT}, "llama3": {}}));
        assert!(p["model_defaults"].get(LIMIT_FIELD).is_none());
    }

    #[test]
    fn openai_reasoners_are_told_apart_by_name() {
        for id in ["gpt-5", "gpt-5.4-mini", "openai/gpt-6", "o1", "o3-mini", "azure/O4-mini"] {
            assert!(is_openai_reasoner(id), "{id}");
        }
        for id in ["gpt-4o", "gpt-4.1", "gpt-3.5-turbo", "gpt-35-turbo", "gpt-oss:20b", "olmo-2", "o1000", "openai/", "qwen3", ""] {
            assert!(!is_openai_reasoner(id), "{id}");
        }
    }

    #[test]
    fn what_the_test_found_about_the_reply_limit_is_kept() {
        let url = "https://gate.example.com/v1";
        let p = written("gate", url, CHAT, &["smart", "fast"], &[("smart", NEW_LIMIT)]);
        assert_eq!((saved_limit(&p, "smart"), saved_limit(&p, "fast")), (Some(NEW_LIMIT), Some(NEW_LIMIT)));
        let p = written("gate", url, CHAT, &["gpt-5", "gpt-6"], &[("gpt-5", OLD_LIMIT)]);
        assert_eq!((saved_limit(&p, "gpt-5"), saved_limit(&p, "gpt-6")), (Some(OLD_LIMIT), Some(NEW_LIMIT)));
        let p = written("gate", url, CHAT, &["fast", "other"], &[("fast", OLD_LIMIT)]);
        assert_eq!((saved_limit(&p, "fast"), saved_limit(&p, "other")), (Some(OLD_LIMIT), None));

        let mut s = json!({"providers": {"acme": written("acme", "https://api.openai.com/v1", CHAT, &["a", "gpt-5"], &[])}});
        write_custom_provider(&mut s, &CustomProvider { models: None, ..custom(&[], CHAT, true) }).unwrap();
        let p = &s["providers"]["acme"];
        assert_eq!((saved_limit(p, "a"), saved_limit(p, "gpt-5")), (None, Some(NEW_LIMIT)));
        write_custom_provider(&mut s, &CustomProvider { models: None, ..custom(&[], MESSAGES, true) }).unwrap();
        assert!(!s.to_string().contains(LIMIT_FIELD));
    }

    fn tested_unlisted(defaults: Value, model: &str, limit: &str) -> Value {
        let address = custom(&[], CHAT, true).base_url;
        let mut s = json!({"providers": {"acme": {"protocol": CHAT, "base_url": address, "fetch_models": true, "model_defaults": defaults, "model_metadata": {"a": {}}}}});
        write_custom_provider(&mut s, &CustomProvider { models: None, limits: &[(model, limit)], ..custom(&[], CHAT, true) }).unwrap();
        s["providers"]["acme"].clone()
    }

    #[test]
    fn a_reply_limit_found_with_an_unlisted_model_is_kept() {
        let plain = json!({"max_output_tokens": 4096});
        let new_for_all = json!({"max_output_tokens": 4096, LIMIT_FIELD: NEW_LIMIT});
        for (defaults, model, limit, all, own) in [
            (&plain, "smart", NEW_LIMIT, Some(NEW_LIMIT), None),
            (&plain, "smart", OLD_LIMIT, None, None),
            (&plain, "gpt-5", OLD_LIMIT, None, Some(OLD_LIMIT)),
            (&plain, "openai/gpt-5-mini", NEW_LIMIT, None, Some(NEW_LIMIT)),
            (&new_for_all, "mistral-large", OLD_LIMIT, Some(NEW_LIMIT), Some(OLD_LIMIT)),
        ] {
            let p = tested_unlisted(defaults.clone(), model, limit);
            assert_eq!(saved_limit(&p, "a"), all, "{model}");
            assert_eq!(p["model_metadata"][model][LIMIT_FIELD].as_str(), own, "{model}");
            assert_eq!(p["model_metadata"].as_object().unwrap().contains_key(model), own.is_some(), "{model}");
        }
    }

    #[test]
    fn every_model_tested_before_saving_keeps_its_result() {
        let url = "https://gate.example.com/v1";
        for (first, second) in [
            (("mistral-large", OLD_LIMIT), ("smart", NEW_LIMIT)),
            (("my-deploy", NEW_LIMIT), ("gpt-5-mini", NEW_LIMIT)),
            (("gpt-5", OLD_LIMIT), ("llama", OLD_LIMIT)),
        ] {
            let p = written("gate", url, CHAT, &[first.0, second.0], &[first, second]);
            assert_eq!((saved_limit(&p, first.0), saved_limit(&p, second.0)), (Some(first.1), Some(second.1)), "{first:?} {second:?}");
        }
        for protocol in [MESSAGES, RESPONSES] {
            let p = written("gate", url, protocol, &["a", "gpt-5"], &[("a", OLD_LIMIT), ("gpt-5", NEW_LIMIT)]);
            assert!(!p.to_string().contains(LIMIT_FIELD), "{protocol}");
        }
    }

    #[test]
    fn a_later_test_leaves_an_earlier_tested_model_alone() {
        let models = ids(&["mistral-large", "smart"]);
        let mut s = json!({});
        for limit in [("mistral-large", OLD_LIMIT), ("smart", NEW_LIMIT)] {
            write_custom_provider(&mut s, &CustomProvider { limits: &[limit], ..custom(&models, CHAT, true) }).unwrap();
        }
        let p = &s["providers"]["acme"];
        assert_eq!((saved_limit(p, "mistral-large"), saved_limit(p, "smart")), (Some(OLD_LIMIT), Some(NEW_LIMIT)));
    }

    #[test]
    fn a_tested_model_never_fills_the_list_past_its_end() {
        let full: Map<String, Value> = (0..MAX_MODELS).map(|n| (format!("m{n}"), json!({}))).collect();
        let mut entry = json!({"protocol": CHAT, "model_defaults": {}, "model_metadata": full});
        keep_tested_limit(&mut entry, "gpt-5", NEW_LIMIT);
        assert_eq!(entry["model_metadata"].as_object().unwrap().len(), MAX_MODELS);
        keep_tested_limit(&mut entry, "m0", NEW_LIMIT);
        assert_eq!(saved_limit(&entry, "m1"), Some(NEW_LIMIT));
    }

    #[test]
    fn claude_models_think_the_way_their_version_does() {
        let versions = [
            ("claude-opus-4-7", (4, 7)),
            ("anthropic/claude-opus-4.6", (4, 6)),
            ("claude-sonnet-4-20250514", (4, 0)),
            ("us.anthropic.claude-haiku-4-5-20251001-v1:0", (4, 5)),
            ("claude-3-5-sonnet-latest", (3, 5)),
            ("claude-sonnet-5", (5, 0)),
        ];
        for (id, version) in versions {
            assert_eq!(claude_version(id), Some(version), "{id}");
        }
        assert_eq!((claude_version("glm-5"), claude_version("claude-instant")), (None, None));

        let p = written("proxy", "https://proxy.example.com", MESSAGES, &["claude-opus-5-9", "anthropic/claude-sonnet-4-6", "claude-sonnet-4-5", "claude-3-haiku-20240307", "glm-5"], &[]);
        let models = &p["model_metadata"];
        assert_eq!(models["claude-opus-5-9"]["reasoning_efforts"]["xhigh"]["thinking"]["type"], "adaptive");
        assert!(models["anthropic/claude-sonnet-4-6"]["reasoning_efforts"].get("xhigh").is_none() && !has_thinking_budget(&models["anthropic/claude-sonnet-4-6"]));
        assert_eq!((&models["claude-sonnet-4-5"], &models["claude-3-haiku-20240307"], &models["glm-5"]), (&json!({}), &json!({"reasoning_efforts": {}}), &json!({})));
        assert!(has_thinking_budget(&p["model_defaults"]));
    }

    #[test]
    fn a_thinking_budget_leaves_room_for_the_answer() {
        for (limit, names) in [(64000, 5), (16384, 4), (8192, 3), (4096, 2), (2048, 0)] {
            let levels = thinking_budgets(limit);
            let levels = levels.as_object().unwrap();
            assert_eq!((levels.len(), levels.keys().next().is_some_and(|first| first == "none")), (names, names > 0), "{limit}");
            assert!(levels.values().filter_map(|l| l["thinking"]["budget_tokens"].as_u64()).all(|tokens| (1024..limit).contains(&tokens)));
        }
    }

    #[test]
    fn only_thinking_budgets_the_app_wrote_are_repaired() {
        let level = |tokens: u64| json!({"thinking": {"type": "enabled", "budget_tokens": tokens}});
        let old = json!({"low": level(2048), "medium": level(8192), "high": level(16384), "max": level(32768)});
        let own = json!({"low": level(3000), "huge": level(50000)});
        let entry = json!({"protocol": MESSAGES,
            "model_defaults": {"max_output_tokens": 16384, "reasoning_efforts": old},
            "model_metadata": {"big": {"max_output_tokens": 64000, "reasoning_efforts": old}, "small": {"max_output_tokens": 4096, "reasoning_efforts": old}, "own": {"reasoning_efforts": own}, "plain": {}}});
        let mut cfg = entry.clone();
        assert!(repair_thinking(&mut cfg));
        assert_eq!(cfg["model_defaults"]["reasoning_efforts"], thinking_budgets(16384));
        assert_eq!(cfg["model_metadata"]["big"]["reasoning_efforts"], thinking_budgets(64000));
        assert_eq!(cfg["model_metadata"]["small"]["reasoning_efforts"], thinking_budgets(4096));
        assert_eq!((&cfg["model_metadata"]["own"], &cfg["model_metadata"]["plain"]), (&entry["model_metadata"]["own"], &json!({})));
        assert!(!repair_thinking(&mut cfg));
        let mut chat = entry;
        chat["protocol"] = json!(CHAT);
        assert!(!repair_thinking(&mut chat));
    }

    #[test]
    fn a_vendor_name_means_the_vendor_only_at_its_own_address() {
        let there = written("deepseek", "https://api.deepseek.com/v1", CHAT, &["x"], &[]);
        assert!(there["model_defaults"].get("reasoning_efforts").is_some());
        for (url, protocol) in [("https://proxy.example.com/v1", CHAT), ("https://api.deepseek.com/anthropic/v1", MESSAGES)] {
            let p = written("deepseek", url, protocol, &["x"], &[]);
            assert_eq!(p["model_defaults"], provider_model_profile("", protocol).0);
        }
    }

    #[test]
    fn a_vendor_profile_goes_with_the_format_the_vendor_uses() {
        for (name, protocol) in [("openai", RESPONSES), ("openai", MESSAGES), ("deepseek", MESSAGES), ("anthropic", CHAT)] {
            assert_eq!(provider_model_profile(name, protocol), provider_model_profile("", protocol), "{name} {protocol}");
        }
        let claude = written("anthropic", "https://api.anthropic.com/v1", MESSAGES, &["claude-sonnet-4-5", "claude-opus-5-9"], &[]);
        assert_eq!(claude["model_defaults"]["reasoning_efforts"], thinking_budgets(16384));
        assert!(claude["model_metadata"]["claude-sonnet-4-5"].get("reasoning_efforts").is_none());
        assert_eq!(claude["model_metadata"]["claude-opus-5-9"]["reasoning_efforts"]["high"]["thinking"]["type"], "adaptive");
    }

    #[test]
    fn a_model_added_to_an_entry_without_defaults_gets_them() {
        let entry = |defaults: Value| json!({"providers": {"acme": {"protocol": CHAT, "base_url": "https://api.acme.test/v1", "auth": {"type": "none"}, "fetch_models": false, "model_defaults": defaults, "model_metadata": {"old": {}}}}});
        for (defaults, known) in [(json!({LIMIT_FIELD: NEW_LIMIT}), true), (json!(null), true), (json!({"context_window": 9000}), false)] {
            let mut s = entry(defaults.clone());
            write_custom_provider(&mut s, &custom(&ids(&["old", "new"]), CHAT, false)).unwrap();
            let models = &s["providers"]["acme"]["model_metadata"];
            assert_eq!((models["new"]["context_window"].is_number(), &models["old"]), (known, &json!({})), "{defaults}");
        }
    }

    #[test]
    fn a_new_provider_replaces_a_default_that_cannot_start() {
        let provider = |name: &str, builtin: bool, connected: bool, model: Option<&str>| Provider {
            name: name.into(),
            label: name.into(),
            builtin,
            kind: Kind::Key,
            connected,
            key_hint: None,
            base_url: None,
            protocol: None,
            model: model.map(str::to_string),
            models: vec![],
            login: None,
            oauth: false,
        };
        let list = [provider("codex", true, true, None), provider("grok", true, false, Some("g")), provider("no-key", false, false, Some("a")), provider("corp", false, false, Some("c")), provider("good", false, true, Some("b")), provider("new", false, true, Some("org/m"))];
        let next = |chosen: &str, gateway_refused: bool, name: &str| {
            let s = json!({"provider": chosen, "providers": {
                "no-key": {"auth": {"type": "command", "command": ["vouy", "provider-key", "no-key"]}},
                "corp": {"auth": {"type": "command", "command": ["corp-login", "token"]}},
            }});
            default_instead(&s, gateway_refused, &list, name)
        };
        for chosen in ["no-key", "grok", "removed"] {
            assert_eq!(next(chosen, false, "new").as_deref(), Some("new/org/m"), "{chosen}");
        }
        for chosen in ["good", "codex", "corp", "google"] {
            assert_eq!(next(chosen, true, "new"), None, "{chosen}");
        }
        for chosen in ["", "gateway"] {
            assert_eq!((next(chosen, false, "new"), next(chosen, true, "new").as_deref()), (None, Some("new/org/m")), "{chosen}");
        }
        assert_eq!((next("removed", false, "no-key"), next("removed", false, "codex")), (None, None));
    }

    #[test]
    fn only_a_key_the_app_keeps_can_be_missing() {
        for ours in [json!({"type": "bearer"}), json!({"type": "bearer", "env": "VOUY_TEST_NEVER_SET"}), json!({"type": "command", "command": ["vouy", "copilot-token"]})] {
            assert!(needs_a_saved_key(&ours), "{ours}");
        }
        for other in [json!({"type": "none"}), json!({"type": "bearer", "env": "PATH"}), json!({"type": "command", "command": ["corp-login"]}), json!(null)] {
            assert!(!needs_a_saved_key(&other), "{other}");
        }
    }

    #[test]
    fn a_key_the_engine_cannot_send_is_refused() {
        assert!(check_key(" sk-abc_123+/=~ ").is_ok());
        for bad in ["sk abc", "sk-\u{e9}", "sk-\nabc", "\u{201c}sk\u{201d}"] {
            assert!(check_key(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_settings_file_with_a_mistake_is_refused() {
        assert_eq!(settings_from(" \n"), Ok(json!({"models": {}, "providers": {}})));
        assert_eq!(settings_from("{\"theme\": 1}"), Ok(json!({"theme": 1})));
        for bad in ["{\"providers\": {},}", "[]", "null"] {
            assert!(settings_from(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_list_the_engine_would_refuse_is_not_saved() {
        let chat = "openai-chat-completions";
        assert!(write_custom_provider(&mut json!({}), &custom(&[], chat, true)).is_err());
        assert!(write_custom_provider(&mut json!({}), &custom(&ids(&[" ", "a\nb"]), chat, true)).is_err());
        let many: Vec<String> = (0..MAX_MODELS + 1).map(|n| format!("m{n}")).collect();
        assert_eq!(write_custom_provider(&mut json!({}), &custom(&many, chat, true)).unwrap_err(), TOO_MANY_MODELS);
        assert!(write_custom_provider(&mut json!({}), &custom(&many[1..], chat, true)).is_ok());
        let long: Vec<String> = (0..70).map(|n| format!("{n}{}", "x".repeat(1000))).collect();
        assert_eq!(write_custom_provider(&mut json!({}), &custom(&long, chat, true)).unwrap_err(), TOO_MANY_MODELS);
        let full: Map<String, Value> = (0..MAX_PROVIDERS).map(|n| (format!("p{n}"), json!({}))).collect();
        assert!(check_room(&json!({"providers": full}), "acme").is_err());
        assert!(check_room(&json!({"providers": full}), "p1").is_ok());
        assert!(check_room(&json!({}), "acme").is_ok());
    }

    #[test]
    fn only_a_custom_provider_can_be_edited() {
        let provider = |name: &str, builtin: bool, models: &[&str]| Provider {
            name: name.into(),
            label: name.into(),
            builtin,
            kind: Kind::Key,
            connected: true,
            key_hint: None,
            base_url: None,
            protocol: None,
            model: None,
            models: ids(models),
            login: None,
            oauth: false,
        };
        assert!(is_custom(&provider("acme", false, &[])) && is_custom(&provider("deepseek", false, &["mine"])));
        let at = |url: &str| is_custom(&Provider { base_url: Some(url.into()), ..provider("deepseek", false, &[]) });
        assert!(at("https://proxy.example.com/v1") && !at("https://api.deepseek.com/v1"));
        for other in [provider("deepseek", false, &[]), provider("codex", true, &[]), provider("openrouter", false, &["a"]), provider("claude-code", false, &[])] {
            assert!(!is_custom(&other), "{}", other.name);
        }
    }

    #[test]
    fn current_claude_models_get_no_thinking_budget() {
        let (defaults, meta) = provider_model_profile("anthropic", "anthropic-messages");
        let preset = PRESETS.iter().find(|p| p.name == "anthropic").unwrap();
        assert!(!has_thinking_budget(&defaults) && !has_thinking_budget(&meta[preset.model]));
        assert!(has_thinking_budget(&meta["claude-haiku-4-5"]));
        assert_eq!(meta["claude-opus-5-6"]["reasoning_efforts"]["max"]["output_config"]["effort"], "max");
    }
}

#[cfg(test)]
mod imessage_tests {
    #[test]
    fn accepts_phones_and_emails_only() {
        assert!(super::valid_handle("+1 (555) 010-2000"));
        assert!(super::valid_handle("me@icloud.com"));
        assert!(!super::valid_handle("hello"));
        assert!(!super::valid_handle("12"));
        assert!(!super::valid_handle("a b@c.com"));
    }
}
