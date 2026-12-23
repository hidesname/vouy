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

fn cache_path() -> std::path::PathBuf {
    crate::config::dir().join("copilot-token.json")
}

fn print_json(token: &str, expires_at: Option<u64>) {
    let mut out = serde_json::json!({"token": token});
    if let Some(exp) = expires_at.filter(|&e| e > 0) {
        out["expires_at"] = serde_json::json!(exp);
    }
    println!("{out}");
}

pub fn print_token() -> i32 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Ok(text) = std::fs::read_to_string(cache_path())
        && let Ok(v) = serde_json::from_str::<Value>(&text)
        && v["expires_at"].as_u64().unwrap_or(0) > now + 120
        && let Some(t) = v["token"].as_str()
    {
        print_json(t, v["expires_at"].as_u64());
        return 0;
    }
    let keys = crate::config::keys();
    let Some(gh) = keys.get(NAME).and_then(|v| v.as_str()).map(str::to_string) else {
        eprintln!("Not signed in to GitHub Copilot");
        return 1;
    };
    match curl(&["-H", "@-", "https://api.github.com/copilot_internal/v2/token"], &format!("Authorization: token {gh}\n")) {
        Ok(v) if v["token"].is_string() => {
            let _ = crate::config::write_private(&cache_path(), &serde_json::json!({"token": v["token"], "expires_at": v["expires_at"]}));
            print_json(v["token"].as_str().unwrap_or_default(), v["expires_at"].as_u64());
            0
        }
        Ok(v) => {
            eprintln!("{}", v["message"].as_str().unwrap_or("This GitHub account has no Copilot access"));
            1
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

pub fn settings_entry() -> Value {
    let exe = crate::config::auth_helper_executable();
    serde_json::json!({
        "protocol": "openai-chat-completions",
        "base_url": "https://api.githubcopilot.com",
        "auth": {"type": "command", "command": [exe, "copilot-token"]},
        "tool_choice_mode": "send",
        "model_metadata": {"gpt-4.1": {"context_window": 128000, "max_output_tokens": 16384, "supports_tool_use": true, "supports_vision": true}},
    })
}
