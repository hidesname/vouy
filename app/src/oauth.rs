use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const OPENROUTER: &str = "openrouter";
const AUTH_URL: &str = "https://openrouter.ai/auth";
const KEYS_URL: &str = "https://openrouter.ai/api/v1/auth/keys";
pub const POLLINATIONS: &str = "pollinations";
const POLLINATIONS_URL: &str = "https://enter.pollinations.ai/";
const TIMEOUT: Duration = Duration::from_secs(300);

pub fn supports(name: &str) -> bool {
    name == OPENROUTER || name == POLLINATIONS || name == crate::copilot::NAME || name == crate::kimi::NAME || name == crate::ollama_cloud::NAME || name == crate::mimo::NAME
}

fn b64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..=c.len() {
            out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

pub fn challenge(verifier: &str) -> String {
    b64url(&Sha256::digest(verifier.as_bytes()))
}

fn random_token() -> Result<String, String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    Ok(b64url(&b))
}

pub fn auth_url(port: u16, challenge: &str, state: &str) -> String {
    format!("{AUTH_URL}?callback_url=http%3A%2F%2Flocalhost%3A{port}%2Fcallback&code_challenge={challenge}&code_challenge_method=S256&state={state}")
}

pub fn exchange_body(code: &str, verifier: &str) -> String {
    json!({"code": code, "code_verifier": verifier, "code_challenge_method": "S256"}).to_string()
}

pub fn parse_key(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    v["key"].as_str().filter(|k| !k.is_empty()).map(str::to_string)
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && let Some(Ok(v)) = s.get(i + 1..i + 3).map(|h| u8::from_str_radix(h, 16)) {
            out.push(v);
            i += 3;
        } else {
            out.push(if b[i] == b'+' { b' ' } else { b[i] });
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub enum Callback {
    Code(String),
    Denied,
    Unrelated,
}

pub fn parse_callback(request: &str, state: &str) -> Callback {
    let line = request.lines().next().unwrap_or("");
    let mut parts = line.split_whitespace();
    if parts.next() != Some("GET") {
        return Callback::Unrelated;
    }
    let target = parts.next().unwrap_or("");
    let Some((path, query)) = target.split_once('?') else { return Callback::Unrelated };
    if path != "/callback" {
        return Callback::Unrelated;
    }
    let mut code = None;
    let mut got_state = None;
    let mut error = false;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k {
            "code" => code = Some(decode(v)),
            "state" => got_state = Some(decode(v)),
            "error" => error = true,
            _ => {}
        }
    }
    if error || got_state.as_deref() != Some(state) {
        return Callback::Denied;
    }
    match code.filter(|c| !c.is_empty()) {
        Some(c) => Callback::Code(c),
        None => Callback::Denied,
    }
}

fn page(ok: bool) -> String {
    let msg = if ok { "You are signed in. You can close this tab." } else { "Sign-in did not finish. You can close this tab." };
    let body = format!("<!doctype html><meta charset=utf-8><title>Vouy</title><body style=\"font:600 18px system-ui;display:grid;place-items:center;height:100vh;margin:0;background:#101112;color:#eee\"><p>{msg}</p>");
    format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}

fn open_browser(url: &str) -> Result<(), String> {
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg(url);
        c
    } else if cfg!(target_os = "windows") {
        let mut c = crate::engine::silent_cmd("rundll32");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(|_| ()).map_err(|_| "Could not open the browser".to_string())
}

fn wait_for_code(listener: &TcpListener, state: &str) -> Result<String, String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let start = Instant::now();
    loop {
        if start.elapsed() > TIMEOUT {
            return Err("Sign-in timed out".into());
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                if let Some(result) = handle(&mut stream, state) {
                    return result;
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

fn handle(stream: &mut TcpStream, state: &str) -> Option<Result<String, String>> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut buf = [0u8; 4096];
    let n = stream.read(&mut buf).ok()?;
    let request = String::from_utf8_lossy(&buf[..n]);
    match parse_callback(&request, state) {
        Callback::Code(c) => {
            let _ = stream.write_all(page(true).as_bytes());
            Some(Ok(c))
        }
        Callback::Denied => {
            let _ = stream.write_all(page(false).as_bytes());
            Some(Err("Sign-in was cancelled".into()))
        }
        Callback::Unrelated => {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            None
        }
    }
}

fn post_json(url: &str, body: &str) -> Result<String, String> {
    let mut child = crate::engine::silent_cmd("curl")
        .args(["-sS", "--max-time", "30", "-X", "POST", "-H", "Content-Type: application/json", "--data-binary", "@-", url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Could not reach OpenRouter".to_string())?;
    child.stdin.take().ok_or("Could not reach OpenRouter")?.write_all(body.as_bytes()).map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Pollinations' own device sign-in for other apps. It needs no client id.
pub fn pollinations_login() -> Result<String, String> {
    let failed = || "Could not sign in".to_string();
    let v: Value = serde_json::from_str(&post_json(&format!("{POLLINATIONS_URL}api/device/code"), &json!({"scope": "generate"}).to_string())?).map_err(|_| failed())?;
    let device = v["device_code"].as_str().ok_or_else(failed)?;
    let page = v["verification_uri_complete"].as_str().filter(|u| u.starts_with(POLLINATIONS_URL)).ok_or_else(failed)?;
    open_browser(page)?;
    let mut wait = v["interval"].as_u64().unwrap_or(5).clamp(2, 30);
    let body = json!({"device_code": device}).to_string();
    let start = Instant::now();
    while start.elapsed() < TIMEOUT {
        std::thread::sleep(Duration::from_secs(wait));
        let Ok(v) = serde_json::from_str::<Value>(&post_json(&format!("{POLLINATIONS_URL}api/device/token"), &body)?) else { continue };
        if let Some(key) = v["access_token"].as_str().filter(|k| !k.is_empty()) {
            return Ok(key.into());
        }
        match v["error"].as_str() {
            Some("authorization_pending") => {}
            Some("slow_down") => wait += 5,
            Some("access_denied") => return Err("Sign-in was cancelled".into()),
            Some("expired_token") => return Err("Sign-in timed out".into()),
            _ => return Err(failed()),
        }
    }
    Err("Sign-in timed out".into())
}

pub fn openrouter_login() -> Result<String, String> {
    let verifier = random_token()?;
    let state = random_token()?;
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    open_browser(&auth_url(port, &challenge(&verifier), &state))?;
    let code = wait_for_code(&listener, &state)?;
    let reply = post_json(KEYS_URL, &exchange_body(&code, &verifier))?;
    parse_key(&reply).ok_or_else(|| "OpenRouter did not return a key".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_matches_rfc7636_example() {
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn verifier_is_url_safe_and_long_enough() {
        let v = random_token().unwrap();
        assert!(v.len() >= 43 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        assert_ne!(v, random_token().unwrap());
    }

    #[test]
    fn auth_url_has_callback_and_pkce() {
        let u = auth_url(51423, "abc", "st");
        assert!(u.starts_with("https://openrouter.ai/auth?callback_url=http%3A%2F%2Flocalhost%3A51423%2Fcallback"));
        assert!(u.contains("code_challenge=abc&code_challenge_method=S256&state=st"));
    }

    #[test]
    fn a_broken_escape_is_kept_as_written() {
        assert_eq!(decode("%aé"), "%aé");
        assert_eq!(decode("a%2B%2"), "a+%2");
    }

    #[test]
    fn callback_parsing() {
        let ok = "GET /callback?code=abc%2B1&state=st HTTP/1.1\r\nHost: x\r\n\r\n";
        assert!(matches!(parse_callback(ok, "st"), Callback::Code(c) if c == "abc+1"));
        assert!(matches!(parse_callback("GET /callback?code=abc&state=bad HTTP/1.1", "st"), Callback::Denied));
        assert!(matches!(parse_callback("GET /callback?error=access_denied&state=st HTTP/1.1", "st"), Callback::Denied));
        assert!(matches!(parse_callback("GET /favicon.ico HTTP/1.1", "st"), Callback::Unrelated));
        assert!(matches!(parse_callback("POST /callback?code=a&state=st HTTP/1.1", "st"), Callback::Unrelated));
    }

    #[test]
    fn exchange_body_and_key() {
        let v: Value = serde_json::from_str(&exchange_body("c", "v")).unwrap();
        assert_eq!(v, json!({"code": "c", "code_verifier": "v", "code_challenge_method": "S256"}));
        assert_eq!(parse_key("{\"key\":\"sk-or-v1-x\"}").as_deref(), Some("sk-or-v1-x"));
        assert_eq!(parse_key("{\"error\":\"bad\"}"), None);
    }
}
