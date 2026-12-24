use serde_json::Value;
use std::io::Write;
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CLIENT_ID: &str = "Iv1.b507a08c87ecfe98";
pub const NAME: &str = "copilot";

pub struct Device {
    pub device_code: String,
    pub user_code: String,
    pub uri: String,
    pub interval: u64,
}

fn curl(args: &[&str], stdin: &str) -> Result<Value, String> {
    let mut child = crate::engine::silent_cmd("curl")
        .args(["-sS", "--max-time", "30", "-H", "Accept: application/json", "-H", "User-Agent: Vouy"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Could not reach GitHub".to_string())?;
    child.stdin.take().ok_or("Could not reach GitHub")?.write_all(stdin.as_bytes()).map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    serde_json::from_slice(&out.stdout).map_err(|_| "GitHub sent an unexpected reply".to_string())
}

pub fn start() -> Result<Device, String> {
    let v = curl(&["-X", "POST", "--data-binary", "@-", "https://github.com/login/device/code"], &format!("client_id={CLIENT_ID}&scope=read:user"))?;
    Ok(Device {
        device_code: v["device_code"].as_str().ok_or("GitHub did not start the sign-in")?.into(),
        user_code: v["user_code"].as_str().unwrap_or_default().into(),
        uri: v["verification_uri"].as_str().unwrap_or("https://github.com/login/device").into(),
        interval: v["interval"].as_u64().unwrap_or(5).max(2),
    })
}

pub fn finish(d: &Device) -> Result<String, String> {
    let body = format!("client_id={CLIENT_ID}&device_code={}&grant_type=urn:ietf:params:oauth:grant-type:device_code", d.device_code);
    let mut wait = d.interval;
    for _ in 0..180 {
        std::thread::sleep(Duration::from_secs(wait));
        let v = curl(&["-X", "POST", "--data-binary", "@-", "https://github.com/login/oauth/access_token"], &body)?;
        if let Some(t) = v["access_token"].as_str() {
            return Ok(t.to_string());
        }
        match v["error"].as_str() {
            Some("authorization_pending") => {}
            Some("slow_down") => wait += 5,
            Some("expired_token") => return Err("The code expired. Try again.".into()),
            Some("access_denied") => return Err("Sign-in was cancelled".into()),
            _ => {}
        }
    }
    Err("Sign-in timed out".into())
}

/// GitHub turns away a Copilot request that does not name the editor it came from.
pub fn headers() -> [(&'static str, String); 5] {
    let version = env!("CARGO_PKG_VERSION");
    [
        ("Editor-Version", format!("Vouy/{version}")),
        ("Editor-Plugin-Version", format!("vouy/{version}")),
        ("Copilot-Integration-Id", "vscode-chat".into()),
        ("Openai-Intent", "conversation-agent".into()),
        ("X-GitHub-Api-Version", "2026-08-01".into()),
    ]
}

const API: &str = "https://api.githubcopilot.com";

struct Session {
    token: String,
    expires_at: u64,
    api: String,
}

/// The address GitHub gave for this account, only when it is really GitHub's.
fn api_host(v: &Value) -> String {
    let url = v["endpoints"]["api"].as_str().unwrap_or(API).trim_end_matches('/');
    let host = url.strip_prefix("https://").unwrap_or_default();
    let plain = !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    if plain && (host == "githubcopilot.com" || host.ends_with(".githubcopilot.com")) { url.into() } else { API.into() }
}

fn session_of(v: &Value) -> Option<Session> {
    Some(Session { token: v["token"].as_str()?.into(), expires_at: v["expires_at"].as_u64().unwrap_or(0), api: api_host(v) })
}

fn cache_path() -> std::path::PathBuf {
    crate::config::dir().join("copilot-token.json")
}

/// A signed Copilot token, from the cache or GitHub.
fn session() -> Result<Session, String> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // A cache without `endpoints` is from before the account's own address was kept.
    if let Ok(text) = std::fs::read_to_string(cache_path())
        && let Ok(v) = serde_json::from_str::<Value>(&text)
        && v["endpoints"].is_object()
        && let Some(s) = session_of(&v)
        && s.expires_at > now + 120
    {
        return Ok(s);
    }
    let keys = crate::config::keys();
    let gh = keys.get(NAME).and_then(|v| v.as_str()).ok_or("Not signed in to GitHub Copilot")?;
    let mut lines = format!("Authorization: token {gh}\n");
    for (k, v) in headers() {
        lines.push_str(&format!("{k}: {v}\n"));
    }
    let v = curl(&["-H", "@-", "https://api.github.com/copilot_internal/v2/token"], &lines)?;
    let Some(s) = session_of(&v) else {
        return Err(v["error_details"]["message"].as_str().or(v["message"].as_str()).unwrap_or("This GitHub account has no Copilot access").into());
    };
    let _ = crate::config::write_private(&cache_path(), &serde_json::json!({"token": s.token, "expires_at": s.expires_at, "endpoints": {"api": s.api}}));
    Ok(s)
}

fn helper_output(s: &Session) -> Value {
    let headers: serde_json::Map<String, Value> = headers().into_iter().map(|(k, v)| (k.to_string(), v.into())).collect();
    let mut out = serde_json::json!({"token": s.token, "headers": headers});
    if s.expires_at > 0 {
        out["expires_at"] = s.expires_at.into();
    }
    out
}

pub fn print_token() -> i32 {
    match session() {
        Ok(s) => {
            println!("{}", helper_output(&s));
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// Copilot picks the model itself, and it is the only choice on some plans.
pub const AUTO: &str = "auto";

pub fn settings_entry() -> Value {
    let exe = crate::config::auth_helper_executable();
    serde_json::json!({
        "protocol": "openai-chat-completions",
        "base_url": API,
        "auth": {"type": "command", "command": [exe, "copilot-token"]},
        "tool_choice_mode": "send",
        "fetch_models": true,
        "model_defaults": {"context_window": 128000, "max_output_tokens": 16384, "supports_tool_use": true, "supports_vision": true},
        "model_metadata": {AUTO: auto_meta()},
    })
}

fn auto_meta() -> Value {
    serde_json::json!({"context_window": 128000, "max_output_tokens": 16384, "supports_tool_use": true, "supports_vision": true, "reasoning_efforts": {}})
}

/// What this account may choose, by id, with what the engine needs to know of each.
fn choices(v: &Value) -> Vec<(String, Value)> {
    let mut out = vec![];
    for m in v["data"].as_array().into_iter().flatten() {
        let caps = &m["capabilities"];
        let allowed = m["policy"]["state"].as_str().is_none_or(|s| s == "enabled");
        let reachable = m["supported_endpoints"].as_array().is_none_or(|e| e.iter().filter_map(Value::as_str).any(|e| ["/chat/completions", "/responses", "/v1/messages"].contains(&e)));
        let shown = m["model_picker_enabled"].as_bool().unwrap_or(false) && caps["type"].as_str() == Some("chat");
        let Some(id) = m["id"].as_str().filter(|id| !id.is_empty() && *id != AUTO && id.trim() == *id && !id.chars().any(char::is_control)) else { continue };
        if !(allowed && reachable && shown) || out.iter().any(|(seen, _)| seen == id) || out.len() == 100 {
            continue;
        }
        let limits = &caps["limits"];
        let context = limits["max_prompt_tokens"].as_u64().or(limits["max_context_window_tokens"].as_u64()).unwrap_or(128000).clamp(8192, 4_000_000);
        let output = limits["max_output_tokens"].as_u64().unwrap_or(16384).clamp(1, context / 2);
        let efforts: serde_json::Map<String, Value> = caps["supports"]["reasoning_effort"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|l| ["minimal", "low", "medium", "high", "xhigh", "max"].contains(l))
            .map(|l| (l.to_string(), serde_json::json!({"reasoning_effort": l})))
            .collect();
        out.push((
            id.to_string(),
            serde_json::json!({
                "context_window": context,
                "max_output_tokens": output,
                "supports_tool_use": caps["supports"]["tool_calls"].as_bool().unwrap_or(false),
                "supports_vision": caps["supports"]["vision"].as_bool().unwrap_or(false),
                "reasoning_efforts": efforts,
            }),
        ));
    }
    out
}

/// Brings a saved Copilot entry up to date and returns whether it changed.
/// `live` is the account's address and choices, when GitHub gave them.
pub fn heal(s: &mut Value, live: Option<(&str, &[(String, Value)])>) -> bool {
    if !s["providers"][NAME].is_object() {
        return false;
    }
    let before = (s["providers"][NAME].clone(), s["models"].clone(), s["model"].clone());
    let fresh = settings_entry();
    let entry = &mut s["providers"][NAME];
    let old = !entry["model_metadata"][AUTO].is_object();
    for key in ["protocol", "tool_choice_mode", "fetch_models", "model_defaults"] {
        entry[key] = fresh[key].clone();
    }
    if entry["auth"]["command"][1].as_str() != Some("copilot-token") {
        entry["auth"] = fresh["auth"].clone();
    }
    let saved = entry["base_url"].as_str().unwrap_or_default();
    let api = live.map(|l| l.0).unwrap_or(saved);
    entry["base_url"] = api_host(&serde_json::json!({"endpoints": {"api": api}})).into();
    if !entry["model_metadata"].is_object() {
        entry["model_metadata"] = serde_json::json!({});
    }
    if let Some((_, choices)) = live {
        entry["model_metadata"] = choices.iter().cloned().collect::<serde_json::Map<_, _>>().into();
    }
    entry["model_metadata"][AUTO] = auto_meta();
    // `gpt-4.1` was the old default. Another model stays while the account can still choose it.
    let chosen = s["models"][NAME].as_str().unwrap_or_default();
    let gone = chosen.is_empty() || (old && chosen == "gpt-4.1") || live.is_some_and(|(_, c)| chosen != AUTO && !c.iter().any(|(id, _)| id == chosen));
    if gone {
        if !s["models"].is_object() {
            s["models"] = serde_json::json!({});
        }
        s["models"][NAME] = AUTO.into();
        if s["provider"].as_str() == Some(NAME) {
            s["model"] = AUTO.into();
        }
    }
    before != (s["providers"][NAME].clone(), s["models"].clone(), s["model"].clone())
}

/// The account's models, Auto first. Also keeps the saved entry current.
pub fn models() -> Vec<String> {
    let Ok(s) = session() else { return vec![] };
    let mut lines = format!("Authorization: Bearer {}\n", s.token);
    for (k, v) in headers() {
        lines.push_str(&format!("{k}: {v}\n"));
    }
    let mut ids = vec![AUTO.to_string()];
    let Ok(v) = curl(&["-H", "@-", &format!("{}/models", s.api)], &lines) else { return ids };
    if v["data"].is_array() {
        let choices = choices(&v);
        crate::config::heal_copilot(Some((&s.api, &choices)));
        ids.extend(choices.into_iter().map(|(id, _)| id));
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_token_names_the_editor() {
        let s = session_of(&serde_json::json!({"token": "t", "expires_at": 9})).unwrap();
        let out = helper_output(&s);
        for name in ["Editor-Version", "Editor-Plugin-Version", "Copilot-Integration-Id"] {
            assert!(out["headers"][name].as_str().is_some_and(|v| !v.is_empty()), "{name}");
        }
        assert_eq!(out["expires_at"], 9);
    }

    #[test]
    fn only_githubs_own_address_is_used() {
        let host = |u: &str| api_host(&serde_json::json!({"endpoints": {"api": u}}));
        assert_eq!(host("https://api.individual.githubcopilot.com/"), "https://api.individual.githubcopilot.com");
        for bad in ["http://api.githubcopilot.com", "https://githubcopilot.com.evil.org", "https://evilgithubcopilot.com", "https://evil.org/.githubcopilot.com", "https://a@evil.org", ""] {
            assert_eq!(host(bad), API, "{bad}");
        }
        assert_eq!(api_host(&Value::Null), API);
    }

    #[test]
    fn a_plan_with_nothing_to_choose_gets_auto() {
        let student = serde_json::json!({"data": [
            {"id": "paid", "model_picker_enabled": false, "policy": {"state": "disabled"}, "capabilities": {"type": "chat"}},
            {"id": "microsoft-decision-1-1", "model_picker_enabled": false, "capabilities": {"type": "decisions"}}
        ]});
        assert!(choices(&student).is_empty());
        let mut s = serde_json::json!({
            "provider": NAME, "model": "microsoft-decision-1-1", "models": {NAME: "microsoft-decision-1-1", "zai": "glm"},
            "providers": {NAME: {"protocol": "openai-chat-completions", "base_url": API, "auth": {"type": "command", "command": ["/old/Vouy", "copilot-token"]}}}
        });
        assert!(heal(&mut s, Some(("https://api.individual.githubcopilot.com", &[]))));
        assert_eq!((s["model"].as_str(), s["models"][NAME].as_str(), s["models"]["zai"].as_str()), (Some(AUTO), Some(AUTO), Some("glm")));
        assert_eq!(s["providers"][NAME]["base_url"], "https://api.individual.githubcopilot.com");
        assert_eq!(s["providers"][NAME]["auth"]["command"][0], "/old/Vouy");
        assert!(!heal(&mut s, None), "a second pass changes nothing");
    }

    #[test]
    fn a_choice_the_account_has_stays() {
        let list = serde_json::json!({"data": [
            {"id": "gpt-x", "model_picker_enabled": true, "policy": {"state": "enabled"}, "supported_endpoints": ["/responses"],
             "capabilities": {"type": "chat", "limits": {"max_prompt_tokens": 100000, "max_output_tokens": 128000}, "supports": {"tool_calls": true, "reasoning_effort": ["none", "low", "high"]}}},
            {"id": "off", "model_picker_enabled": true, "policy": {"state": "unconfigured"}, "capabilities": {"type": "chat"}}
        ]});
        let got = choices(&list);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1["max_output_tokens"], 50000);
        assert_eq!(got[0].1["reasoning_efforts"].as_object().unwrap().len(), 2);
        let mut s = serde_json::json!({"models": {NAME: "gpt-x"}, "providers": {NAME: settings_entry()}});
        heal(&mut s, Some((API, &got)));
        assert_eq!(s["models"][NAME], "gpt-x");
    }

    /// Asks GitHub with the saved sign-in. Prints ids only.
    #[test]
    #[ignore]
    fn live() {
        println!("{:?}", models());
    }
}
