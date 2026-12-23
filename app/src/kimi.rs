use serde_json::{Value, json};
use std::io::Write;
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CLIENT_ID: &str = "17e5f671-d194-4dfb-9706-5516cb48c098";
const HOST: &str = "https://auth.kimi.com";
pub const NAME: &str = "kimi-code";

pub struct Device {
    pub device_code: String,
    pub user_code: String,
    pub uri: String,
    pub interval: u64,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn device_id() -> String {
    let path = crate::config::dir().join("kimi-device-id");
    if let Ok(id) = std::fs::read_to_string(&path)
        && !id.trim().is_empty()
    {
        return id.trim().to_string();
    }
    let mut bytes = [0u8; 16];
    let _ = getrandom::fill(&mut bytes);
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let _ = std::fs::create_dir_all(crate::config::dir());
    let _ = std::fs::write(&path, &id);
    id
}

pub fn headers() -> Vec<(String, String)> {
    let os = if cfg!(target_os = "macos") { "macOS" } else if cfg!(windows) { "Windows" } else { "Linux" };
    vec![
        ("X-Msh-Platform".into(), "kimi_cli".into()),
        ("X-Msh-Version".into(), "1.0.0".into()),
        ("X-Msh-Device-Name".into(), "vouy".into()),
        ("X-Msh-Device-Model".into(), format!("{os} {}", std::env::consts::ARCH)),
        ("X-Msh-Os-Version".into(), os.into()),
        ("X-Msh-Device-Id".into(), device_id()),
    ]
}

fn post_form(path: &str, body: &str) -> Result<(Value, bool), String> {
    let mut args: Vec<String> = vec!["-sS".into(), "--max-time".into(), "30".into(), "-w".into(), "\n%{http_code}".into(), "-X".into(), "POST".into(), "-H".into(), "Accept: application/json".into()];
    for (k, v) in headers() {
        args.push("-H".into());
        args.push(format!("{k}: {v}"));
    }
    args.extend(["--data-binary".into(), "@-".into(), format!("{HOST}{path}")]);
    let mut child = crate::engine::silent_cmd("curl").args(&args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_| "Could not reach Kimi".to_string())?;
    child.stdin.take().ok_or("Could not reach Kimi")?.write_all(body.as_bytes()).map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, code) = text.rsplit_once('\n').unwrap_or((&text, "0"));
    let ok = code.trim().starts_with('2');
    Ok((serde_json::from_str(body).unwrap_or(Value::Null), ok))
}

pub fn start() -> Result<Device, String> {
    let (v, ok) = post_form("/api/oauth/device_authorization", &format!("client_id={CLIENT_ID}"))?;
    if !ok {
        return Err("Kimi did not start the sign-in".into());
    }
    Ok(Device {
        device_code: v["device_code"].as_str().ok_or("Kimi did not start the sign-in")?.into(),
        user_code: v["user_code"].as_str().unwrap_or_default().into(),
        uri: v["verification_uri_complete"].as_str().or(v["verification_uri"].as_str()).unwrap_or("https://www.kimi.com").into(),
        interval: v["interval"].as_u64().unwrap_or(5).max(2),
    })
}

fn store(v: &Value) -> Result<(), String> {
    let access = v["access_token"].as_str().ok_or("Kimi sent no token")?;
    let saved = json!({
        "access_token": access,
        "refresh_token": v["refresh_token"],
        "expires_at": now() + v["expires_in"].as_u64().unwrap_or(3600),
    });
    crate::config::write_private(&path(), &saved)
}

fn path() -> std::path::PathBuf {
    crate::config::dir().join("kimi-oauth.json")
}

pub fn finish(d: &Device) -> Result<(), String> {
    let body = format!("client_id={CLIENT_ID}&device_code={}&grant_type=urn:ietf:params:oauth:grant-type:device_code", d.device_code);
    let mut wait = d.interval;
    for _ in 0..180 {
        std::thread::sleep(Duration::from_secs(wait));
        let (v, _) = post_form("/api/oauth/token", &body)?;
        if v["access_token"].is_string() {
            return store(&v);
        }
        match v["error"].as_str() {
            Some("slow_down") => wait += 5,
            Some("expired_token") => return Err("The code expired. Try again.".into()),
            Some("access_denied") => return Err("Sign-in was cancelled".into()),
            _ => {}
        }
    }
    Err("Sign-in timed out".into())
}

fn print_json(token: &str, expires_at: Option<u64>) {
    let hdrs: serde_json::Map<String, Value> = headers().into_iter().map(|(k, v)| (k, json!(v))).collect();
    let mut out = json!({"token": token, "headers": hdrs});
    if let Some(exp) = expires_at.filter(|&e| e > 0) {
        out["expires_at"] = json!(exp);
    }
    println!("{out}");
}

pub fn print_token() -> i32 {
    let saved: Value = std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    if saved["expires_at"].as_u64().unwrap_or(0) > now() + 300
        && let Some(t) = saved["access_token"].as_str()
    {
        print_json(t, saved["expires_at"].as_u64());
        return 0;
    }
    let Some(refresh) = saved["refresh_token"].as_str() else {
        eprintln!("Not signed in to Kimi Code");
        return 1;
    };
    match post_form("/api/oauth/token", &format!("client_id={CLIENT_ID}&grant_type=refresh_token&refresh_token={refresh}")) {
        Ok((v, true)) if v["access_token"].is_string() => {
            let mut v = v;
            if !v["refresh_token"].is_string() {
                v["refresh_token"] = json!(refresh);
            }
            let expires_at = now() + v["expires_in"].as_u64().unwrap_or(3600);
            let _ = store(&v);
            print_json(v["access_token"].as_str().unwrap_or_default(), Some(expires_at));
            0
        }
        _ => {
            eprintln!("Kimi Code connection expired. Connect again in Settings.");
            1
        }
    }
}

pub fn settings_entry() -> Value {
    let exe = crate::config::auth_helper_executable();
    json!({
        "protocol": "openai-chat-completions",
        "base_url": "https://api.kimi.com/coding/v1",
        "auth": {"type": "command", "command": [exe, "kimi-token"]},
        "tool_choice_mode": "send",
        "model_metadata": {"kimi-for-coding": {"context_window": 262144, "max_output_tokens": 32768, "supports_tool_use": true, "supports_vision": false}},
    })
}

