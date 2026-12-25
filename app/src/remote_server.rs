#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};

const PASSWORD_ROUNDS: usize = 100_000;
const SESSION_TTL_SECS: u64 = 86_400;
const RATE_LIMIT_MAX_FAILURES: usize = 8;
const RATE_LIMIT_WINDOW_SECS: u64 = 300;
const DEFAULT_PORT: u16 = 7331;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteInstance {
    pub id: String,
    pub name: String,
    pub url: String,
    pub token: String,
    pub active: bool,
}

struct TunnelState {
    child: Option<Child>,
    guard: Option<crate::lifeline::Guard>,
    url: Option<String>,
}

struct ServerState {
    stop: Option<Arc<AtomicBool>>,
    running: bool,
    /// Whether other devices on the network can reach it, or only this one.
    lan: bool,
    thread: Option<std::thread::JoinHandle<()>>,
}

pub struct RateLimiter {
    failures: Mutex<HashMap<String, Vec<Instant>>>,
}

impl RateLimiter {
    pub fn new() -> Self {
        Self { failures: Mutex::new(HashMap::new()) }
    }

    pub fn is_locked(&self, ip: &str) -> bool {
        let mut map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let window = Duration::from_secs(RATE_LIMIT_WINDOW_SECS);
        let Some(times) = map.get_mut(ip) else { return false };
        times.retain(|t| now.saturating_duration_since(*t) < window);
        times.len() >= RATE_LIMIT_MAX_FAILURES
    }

    pub fn record_failure(&self, ip: &str) {
        let mut map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let window = Duration::from_secs(RATE_LIMIT_WINDOW_SECS);
        if map.len()>=512 && !map.contains_key(ip) {
            map.retain(|_,v|v.last().is_some_and(|t|now.saturating_duration_since(*t)<window));
        }
        let times = map.entry(ip.to_string()).or_default();
        times.retain(|t| now.saturating_duration_since(*t) < window);
        if times.len()<RATE_LIMIT_MAX_FAILURES {times.push(now);}
    }

    pub fn clear(&self, ip: &str) {
        let mut map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(ip);
    }
}

static FILE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static RATE_LIMITER: OnceLock<Arc<RateLimiter>> = OnceLock::new();
static SERVER_STATE: OnceLock<Mutex<ServerState>> = OnceLock::new();
static TUNNEL_STATE: OnceLock<(Mutex<TunnelState>, Condvar)> = OnceLock::new();

#[cfg(test)]
static TEST_CONFIG_PATH: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
#[cfg(test)]
static TEST_REMOTE_CONTROL: OnceLock<Mutex<Option<bool>>> = OnceLock::new();
#[cfg(test)]
static TEST_TIDES_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
#[cfg(test)]
static TEST_ENGINE_REPLY: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn file_lock() -> &'static Mutex<()> {
    FILE_LOCK.get_or_init(|| Mutex::new(()))
}

fn global_rate_limiter() -> Arc<RateLimiter> {
    RATE_LIMITER.get_or_init(|| Arc::new(RateLimiter::new())).clone()
}

fn server_state() -> &'static Mutex<ServerState> {
    SERVER_STATE.get_or_init(|| Mutex::new(ServerState { stop: None, running: false, lan: false, thread: None }))
}

fn tunnel_state() -> &'static (Mutex<TunnelState>, Condvar) {
    TUNNEL_STATE.get_or_init(|| (Mutex::new(TunnelState { child: None, guard: None, url: None }), Condvar::new()))
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn sandbox_dir() -> PathBuf {
    crate::config::dir().join("sandbox")
}

fn tides_dir() -> PathBuf {
    #[cfg(test)]
    {
        if let Some(p) = TEST_TIDES_DIR.get_or_init(|| Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return p;
        }
    }
    crate::config::dir().join("tides")
}

fn parse_markdown_tide(raw: &str) -> (Option<String>, Option<PathBuf>, String) {
    let trimmed = raw.trim_start();
    if let Some(rest) = trimmed.strip_prefix("---")
        && let Some(end) = rest.find("\n---")
    {
        let front = &rest[..end];
        let body = rest[end + 4..].trim().to_string();
        let mut name = None;
        let mut workspace = None;
        for line in front.lines() {
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim().trim_matches('"').trim_matches('\'').trim();
                if val.is_empty() {
                    continue;
                }
                if key == "name" {
                    name = Some(val.to_string());
                } else if (key == "workspace" || key == "folder") && Path::new(val).is_dir() {
                    workspace = Some(PathBuf::from(val));
                }
            }
        }
        return (name, workspace, body);
    }
    (None, None, raw.trim().to_string())
}

fn find_tide_in_dir(dir: &Path, name: &str) -> Option<(String, Option<PathBuf>)> {
    let needle = name.trim().to_ascii_lowercase();
    if needle.is_empty() || !dir.is_dir() {
        return None;
    }
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
        let Ok(raw) = std::fs::read_to_string(&path) else { continue };
        if ext == "json" {
            let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue };
            let jname = v["name"].as_str().unwrap_or_default().trim().to_ascii_lowercase();
            let jid = v["id"].as_str().unwrap_or_default().trim().to_ascii_lowercase();
            if stem == needle || jname == needle || jid == needle {
                let prompt = v["prompt"].as_str().unwrap_or_default().trim().to_string();
                let ws = v["workspace"]
                    .as_str()
                    .or_else(|| v["folder"].as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && Path::new(s).is_dir())
                    .map(PathBuf::from);
                if !prompt.is_empty() {
                    return Some((prompt, ws));
                }
            }
        } else {
            let (fm_name, ws, body) = parse_markdown_tide(&raw);
            let matched = stem == needle || fm_name.as_deref().is_some_and(|n| n.to_ascii_lowercase() == needle);
            if matched && !body.is_empty() {
                return Some((body, ws));
            }
        }
    }
    None
}

fn run_engine_print(prompt: &str, cwd: &Path) -> Result<String, String> {
    #[cfg(test)]
    {
        if let Some(reply) = TEST_ENGINE_REPLY.get_or_init(|| Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return Ok(reply);
        }
    }
    let out = crate::engine::command()
        .args(["ask", "--", prompt])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Failed to run task: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { format!("Engine exited with status {}", out.status) } else { err })
    }
}

fn remote_json_path() -> PathBuf {
    #[cfg(test)]
    {
        if let Some(p) = TEST_CONFIG_PATH.get_or_init(|| Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return p;
        }
    }
    crate::config::dir().join("remote.json")
}

fn read_remote_json_unlocked(path: &Path) -> Value {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).filter(|v| v.is_object()).unwrap_or_else(|| json!({}))
}

fn write_remote_json_unlocked(path: &Path, value: &Value) -> Result<(), String> {
    let parent = path.parent().ok_or("Invalid remote config path")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut nonce = [0u8; 6];
    let _ = getrandom::fill(&mut nonce);
    let tmp = path.with_extension(format!("{}.{}.tmp", std::process::id(), URL_SAFE_NO_PAD.encode(nonce)));
    let payload = serde_json::to_string_pretty(value).unwrap_or_default() + "\n";
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp).map_err(|e| e.to_string())?;
    if let Err(e) = f.write_all(payload.as_bytes()).and_then(|_| f.sync_all()) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    drop(f);
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

fn update_remote_json<T, F: FnOnce(&mut Value) -> Result<T, String>>(f: F) -> Result<T, String> {
    let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
    let path = remote_json_path();
    let mut doc = read_remote_json_unlocked(&path);
    let out = f(&mut doc)?;
    write_remote_json_unlocked(&path, &doc)?;
    Ok(out)
}

/// Ends every session and forgets every paired device.
pub fn sign_out_all() -> Result<(), String> {
    update_remote_json(|d| {
        d["passkey_hashes"] = json!([]);
        d["session_secret"] = Value::Null;
        d["lan"] = json!(false);
        Ok(())
    })
}

pub fn has_paired_devices() -> bool {
    read_remote_json()["passkey_hashes"].as_array().is_some_and(|a| !a.is_empty())
}

fn read_remote_json() -> Value {
    let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
    read_remote_json_unlocked(&remote_json_path())
}

fn random_bytes<const N: usize>() -> Result<[u8; N], String> {
    let mut buf = [0u8; N];
    getrandom::fill(&mut buf).map_err(|e| format!("Random generation failed: {e}"))?;
    Ok(buf)
}

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let mut out = [0u8; 32];
    out.copy_from_slice(&hasher.finalize());
    out
}

fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        let digest = sha256_bytes(key);
        block[..32].copy_from_slice(&digest);
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= block[i];
        opad[i] ^= block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(msg);
    let mut inner_hash = [0u8; 32];
    inner_hash.copy_from_slice(&inner.finalize());

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let mut out = [0u8; 32];
    out.copy_from_slice(&outer.finalize());
    out
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn hash_password(salt: &[u8], password: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(salt);
    hasher.update(password);
    let mut out = [0u8; 32];
    out.copy_from_slice(&hasher.finalize());
    for _ in 1..PASSWORD_ROUNDS {
        let mut h = Sha256::new();
        h.update(out);
        h.update(salt);
        out.copy_from_slice(&h.finalize());
    }
    out
}

fn ensure_session_secret(doc: &mut Value) -> Result<[u8; 32], String> {
    if let Some(s) = doc["session_secret"].as_str()
        && let Ok(bytes) = URL_SAFE_NO_PAD.decode(s)
        && bytes.len() == 32
    {
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes);
        return Ok(key);
    }
    let key: [u8; 32] = random_bytes()?;
    doc["session_secret"] = json!(URL_SAFE_NO_PAD.encode(key));
    Ok(key)
}

fn session_secret() -> Result<[u8; 32], String> {
    let doc = read_remote_json();
    if let Some(s) = doc["session_secret"].as_str()
        && let Ok(bytes) = URL_SAFE_NO_PAD.decode(s)
        && bytes.len() == 32
    {
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes);
        return Ok(key);
    }
    update_remote_json(ensure_session_secret)
}

fn issue_session_token() -> Result<String, String> {
    let key = session_secret()?;
    let exp = now_secs().saturating_add(SESSION_TTL_SECS);
    let nonce: [u8; 16] = random_bytes()?;
    let payload = format!("{exp}.{}", URL_SAFE_NO_PAD.encode(nonce));
    let mac = hmac_sha256(&key, payload.as_bytes());
    Ok(format!("{payload}.{}", URL_SAFE_NO_PAD.encode(mac)))
}

fn verify_session_token(token: &str) -> bool {
    let mut parts = token.split('.');
    let (Some(exp_s), Some(nonce_s), Some(mac_s), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let Ok(exp) = exp_s.parse::<u64>() else { return false };
    if exp <= now_secs() {
        return false;
    }
    let Ok(provided_mac) = URL_SAFE_NO_PAD.decode(mac_s) else { return false };
    let doc = read_remote_json();
    let Some(secret_s) = doc["session_secret"].as_str() else { return false };
    let Ok(secret) = URL_SAFE_NO_PAD.decode(secret_s) else { return false };
    if secret.len() != 32 {
        return false;
    }
    let payload = format!("{exp_s}.{nonce_s}");
    let expected_mac = hmac_sha256(&secret, payload.as_bytes());
    ct_eq(&provided_mac, &expected_mac)
}

fn verify_passkey(token: &str) -> bool {
    if token.is_empty() {
        return false;
    }
    let digest = sha256_bytes(token.as_bytes());
    let doc = read_remote_json();
    let Some(list) = doc["passkey_hashes"].as_array() else { return false };
    let mut matched = false;
    for entry in list {
        if let Some(s) = entry.as_str()
            && let Ok(stored) = URL_SAFE_NO_PAD.decode(s)
            && ct_eq(&digest, &stored)
        {
            matched = true;
        }
    }
    matched
}

pub fn set_password(password: &str) -> Result<(), String> {
    // Anyone who can reach the server may guess at it.
    if password.chars().count() < 8 {
        return Err(crate::i18n::tr("Use at least 8 characters").to_string());
    }
    let salt: [u8; 16] = random_bytes()?;
    let hash = hash_password(&salt, password.as_bytes());
    update_remote_json(|doc| {
        doc["password_salt"] = json!(URL_SAFE_NO_PAD.encode(salt));
        doc["password_hash"] = json!(URL_SAFE_NO_PAD.encode(hash));
        // A new password signs out whoever signed in with the old one.
        doc["session_secret"] = Value::Null;
        let _ = ensure_session_secret(doc)?;
        Ok(())
    })
}

pub fn verify_password(password: &str) -> bool {
    let doc = read_remote_json();
    let (Some(salt_s), Some(hash_s)) = (doc["password_salt"].as_str(), doc["password_hash"].as_str()) else {
        return false;
    };
    let (Ok(salt), Ok(expected)) = (URL_SAFE_NO_PAD.decode(salt_s), URL_SAFE_NO_PAD.decode(hash_s)) else {
        return false;
    };
    if salt.len() != 16 || expected.len() != 32 {
        return false;
    }
    let actual = hash_password(&salt, password.as_bytes());
    ct_eq(&actual, &expected)
}

pub fn has_password() -> bool {
    let doc = read_remote_json();
    doc["password_salt"].as_str().is_some_and(|s| !s.is_empty()) && doc["password_hash"].as_str().is_some_and(|s| !s.is_empty())
}

/// A new device's token. Empty, which no server accepts, if the system gives no
/// random bytes.
pub fn generate_passkey_token() -> String {
    let Ok(raw) = random_bytes::<32>() else { return String::new() };
    let lan = tunnel_url().is_none();
    let token = URL_SAFE_NO_PAD.encode(raw);
    let digest = URL_SAFE_NO_PAD.encode(sha256_bytes(token.as_bytes()));
    let _ = update_remote_json(|doc| {
        if !doc["passkey_hashes"].is_array() {
            doc["passkey_hashes"] = json!([]);
        }
        if let Some(arr) = doc["passkey_hashes"].as_array_mut() {
            arr.push(json!(digest));
        }
        // Without a tunnel the device comes over the local network.
        if lan {
            doc["lan"] = json!(true);
        }
        let _ = ensure_session_secret(doc)?;
        Ok(())
    });
    if lan {
        open_to_lan();
    }
    token
}

pub fn verify_bearer(token: &str) -> bool {
    if token.is_empty() {
        return false;
    }
    verify_session_token(token) || verify_passkey(token)
}

pub fn derive_shared_key(secret_bytes: &[u8; 32], peer_public_bytes: &[u8; 32]) -> [u8; 32] {
    let secret = StaticSecret::from(*secret_bytes);
    let peer = PublicKey::from(*peer_public_bytes);
    let shared = secret.diffie_hellman(&peer);
    sha256_bytes(shared.as_bytes())
}

pub fn encrypt_envelope(key: &[u8; 32], plaintext: &[u8]) -> Result<String, String> {
    let nonce_bytes: [u8; 12] = random_bytes()?;
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| "Invalid encryption key")?;
    let ciphertext = cipher.encrypt(Nonce::from_slice(&nonce_bytes), plaintext).map_err(|_| "Encryption failed")?;
    let mut out = Vec::with_capacity(12 + ciphertext.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(URL_SAFE_NO_PAD.encode(out))
}

pub fn decrypt_envelope(key: &[u8; 32], b64: &str) -> Result<Vec<u8>, String> {
    let bytes = URL_SAFE_NO_PAD.decode(b64).map_err(|_| "Invalid envelope encoding")?;
    if bytes.len() < 28 {
        return Err("Envelope payload too short".into());
    }
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| "Invalid decryption key")?;
    cipher.decrypt(Nonce::from_slice(&bytes[..12]), &bytes[12..]).map_err(|_| "Envelope authentication failed".into())
}

fn parse_instances(doc: &Value) -> Vec<RemoteInstance> {
    let Some(arr) = doc["instances"].as_array() else { return vec![] };
    arr.iter()
        .filter_map(|v| {
            let id = v["id"].as_str()?.to_string();
            if id.is_empty() {
                return None;
            }
            Some(RemoteInstance {
                id,
                name: v["name"].as_str().unwrap_or_default().to_string(),
                url: v["url"].as_str().unwrap_or_default().to_string(),
                token: v["token"].as_str().unwrap_or_default().to_string(),
                active: v["active"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

fn write_instances(doc: &mut Value, list: &[RemoteInstance]) {
    doc["instances"] = Value::Array(
        list.iter()
            .map(|i| {
                json!({
                    "id": i.id,
                    "name": i.name,
                    "url": i.url,
                    "token": i.token,
                    "active": i.active,
                })
            })
            .collect(),
    );
}

pub fn instances() -> Vec<RemoteInstance> {
    parse_instances(&read_remote_json())
}

pub fn save_instance(mut inst: RemoteInstance) -> Result<(), String> {
    if inst.id.trim().is_empty() {
        let id_bytes: [u8; 12] = random_bytes()?;
        inst.id = URL_SAFE_NO_PAD.encode(id_bytes);
    }
    update_remote_json(|doc| {
        let mut list = parse_instances(doc);
        if inst.active {
            for item in &mut list {
                item.active = false;
            }
        }
        if let Some(existing) = list.iter_mut().find(|item| item.id == inst.id) {
            *existing = inst;
        } else {
            list.push(inst);
        }
        write_instances(doc, &list);
        Ok(())
    })
}

pub fn remove_instance(id: &str) -> Result<(), String> {
    update_remote_json(|doc| {
        let mut list = parse_instances(doc);
        list.retain(|item| item.id != id);
        write_instances(doc, &list);
        Ok(())
    })
}

pub fn set_active_instance(id: Option<&str>) -> Result<(), String> {
    update_remote_json(|doc| {
        let mut list = parse_instances(doc);
        for item in &mut list {
            item.active = id.is_some_and(|target| item.id == target);
        }
        write_instances(doc, &list);
        Ok(())
    })
}

pub fn active_instance() -> Option<RemoteInstance> {
    instances().into_iter().find(|i| i.active)
}

pub fn remote_control_enabled() -> bool {
    #[cfg(test)]
    {
        if let Some(v) = *TEST_REMOTE_CONTROL.get_or_init(|| Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner()) {
            return v;
        }
    }
    crate::db::pref("remote_control").and_then(|v| v.as_bool()).unwrap_or(false)
}

pub fn set_remote_control_enabled(on: bool) {
    #[cfg(test)]
    {
        *TEST_REMOTE_CONTROL.get_or_init(|| Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner()) = Some(on);
        return;
    }
    #[cfg(not(test))]
    {
        let _ = crate::db::set_pref("remote_control", json!(on));
    }
}

pub fn server_port() -> u16 {
    crate::db::pref("remote_server_port").and_then(|v| v.as_u64()).and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0).unwrap_or(DEFAULT_PORT)
}

pub fn set_server_port(p: u16) {
    let port = if p == 0 { DEFAULT_PORT } else { p };
    let _ = crate::db::set_pref("remote_server_port", json!(port));
}

fn tool_in_path(name: &str) -> Option<PathBuf> {
    let mut dirs_to_check: Vec<PathBuf> = vec![PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")];
    if let Some(home) = dirs::home_dir() {
        dirs_to_check.push(home.join(".local/bin"));
    }
    if let Ok(path_var) = std::env::var("PATH") {
        dirs_to_check.extend(std::env::split_paths(&path_var));
    }
    let bin_name = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    for dir in dirs_to_check {
        let candidate = dir.join(&bin_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn detect_tunnel_tools() -> Vec<String> {
    ["cloudflared", "tailscale", "ngrok"].into_iter().filter(|t| tool_in_path(t).is_some()).map(str::to_string).collect()
}

fn extract_tunnel_url(line: &str) -> Option<String> {
    for token in line.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '<' | '>'));
        let candidate = cleaned.strip_prefix("url=").unwrap_or(cleaned);
        if let Some(rest) = candidate.strip_prefix("https://") {
            let host = rest.split('/').next().unwrap_or_default().to_ascii_lowercase();
            if host.ends_with(".trycloudflare.com")
                || host.ends_with(".ts.net")
                || host.contains(".ngrok")
                || host.ends_with(".ngrok.io")
                || host.ends_with(".ngrok-free.app")
            {
                return Some(candidate.trim_end_matches('/').to_string());
            }
        }
    }
    None
}

fn spawn_tunnel_reader<R: Read + Send + 'static>(reader: R) {
    std::thread::spawn(move || {
        let buf = BufReader::new(reader);
        for line in buf.lines().map_while(Result::ok) {
            if let Some(url) = extract_tunnel_url(&line) {
                let (lock, cv) = tunnel_state();
                let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                if state.url.is_none() {
                    state.url = Some(url);
                    cv.notify_all();
                }
            }
        }
    });
}

pub fn start_tunnel(tool: &str, port: u16) -> Result<String, String> {
    stop_tunnel();
    let bin = tool_in_path(tool).ok_or_else(|| format!("Tunnel tool '{tool}' was not found on PATH"))?;
    let mut cmd = crate::engine::silent_cmd(bin);
    match tool {
        "cloudflared" => {
            cmd.args(["tunnel", "--url", &format!("http://127.0.0.1:{port}")]);
        }
        "tailscale" => {
            cmd.args(["funnel", &port.to_string()]);
        }
        "ngrok" => {
            cmd.args(["http", &port.to_string(), "--log=stdout", "--log-format=logfmt"]);
        }
        _ => return Err(format!("Unsupported tunnel tool: {tool}")),
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().map_err(|e| format!("Failed to start {tool}: {e}"))?;
    if let Some(stdout) = child.stdout.take() {
        spawn_tunnel_reader(stdout);
    }
    if let Some(stderr) = child.stderr.take() {
        spawn_tunnel_reader(stderr);
    }
    let (lock, cv) = tunnel_state();
    {
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        state.guard = crate::lifeline::guard(&child);
        state.child = Some(child);
        state.url = None;
    }
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if let Some(url) = state.url.clone() {
            return Ok(url);
        }
        if let Some(child) = state.child.as_mut()
            && let Ok(Some(status)) = child.try_wait()
        {
            state.child = None;
            return Err(format!("Tunnel process exited early with status {status}"));
        }
        let now = Instant::now();
        if now >= deadline {
            return Err("Timed out waiting for tunnel URL".into());
        }
        let wait = (deadline - now).min(Duration::from_millis(200));
        let (next_state, _) = cv.wait_timeout(state, wait).unwrap_or_else(|e| e.into_inner());
        state = next_state;
    }
}

pub fn stop_tunnel() {
    let (lock, cv) = tunnel_state();
    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(mut child) = state.child.take() {
        crate::lifeline::stop_child(&mut child, true, Duration::from_millis(1500));
    }
    state.guard = None;
    state.url = None;
    cv.notify_all();
}

pub fn tunnel_url() -> Option<String> {
    let (lock, _) = tunnel_state();
    lock.lock().unwrap_or_else(|e| e.into_inner()).url.clone()
}

struct HttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn read_http_request(stream: &mut TcpStream) -> Result<HttpRequest, (u16, &'static str)> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let deadline=Instant::now()+Duration::from_secs(15);
    let mut raw = Vec::with_capacity(1024);
    let mut buf = [0u8; 2048];
    let header_end;
    loop {
        if Instant::now()>=deadline {return Err((408,"Request Timeout"));}
        let n = stream.read(&mut buf).map_err(|_| (400, "Bad Request"))?;
        if n == 0 {
            return Err((400, "Bad Request"));
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            if pos+4>MAX_HEADER_BYTES{return Err((431,"Request Header Fields Too Large"));}
            header_end = pos + 4;
            break;
        }
        if raw.len() > MAX_HEADER_BYTES {
            return Err((431, "Request Header Fields Too Large"));
        }
    }
    let header_text = String::from_utf8_lossy(&raw[..header_end - 4]);
    let mut lines = header_text.split("\r\n");
    let request_line = lines.next().ok_or((400, "Bad Request"))?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().ok_or((400, "Bad Request"))?.to_ascii_uppercase();
    let raw_target = parts.next().ok_or((400, "Bad Request"))?;
    let path = raw_target.split('?').next().unwrap_or(raw_target).to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let content_len = headers.get("content-length").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
    if content_len > MAX_BODY_BYTES {
        return Err((413, "Payload Too Large"));
    }
    let mut body = raw[header_end..].to_vec();
    while body.len() < content_len {
        let remaining = content_len - body.len();
        let to_read = remaining.min(buf.len());
        if Instant::now()>=deadline {return Err((408,"Request Timeout"));}
        let n = stream.read(&mut buf[..to_read]).map_err(|_| (400, "Bad Request"))?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
    }
    if body.len()<content_len {return Err((400,"Incomplete request"));}
    body.truncate(content_len);
    Ok(HttpRequest { method, path, headers, body })
}

fn allowed_cors_origin(origin: Option<&str>) -> Option<&str> {
    let o = origin?;
    if o.contains('\r') || o.contains('\n') {
        return None;
    }
    let allowed = o.starts_with("http://localhost:")
        || o == "http://localhost"
        || o.starts_with("http://127.0.0.1:")
        || o == "http://127.0.0.1"
        || o.starts_with("http://[::1]:")
        || o.starts_with("https://localhost:")
        || o == "https://agents.vo.uy"
        || o == "https://vo.uy"
        || o.starts_with("capacitor://")
        || o.starts_with("app://");
    allowed.then_some(o)
}

fn status_reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        500 => "Internal Server Error",
        _ => "Error",
    }
}

fn write_http_response(stream: &mut TcpStream, status: u16, origin: Option<&str>, body: Option<&Value>) {
    let payload = body.map(|v| serde_json::to_string(v).unwrap_or_else(|_| "{}".into())).unwrap_or_default();
    let mut header = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Authorization, Content-Type\r\nAccess-Control-Max-Age: 600\r\nVary: Origin\r\n",
        status_reason(status),
        payload.len()
    );
    if let Some(o) = allowed_cors_origin(origin) {
        header.push_str(&format!("Access-Control-Allow-Origin: {o}\r\n"));
    }
    header.push_str("\r\n");
    let _ = stream.write_all(header.as_bytes());
    if !payload.is_empty() {
        let _ = stream.write_all(payload.as_bytes());
    }
    let _ = stream.flush();
}

fn projects_json() -> Value {
    let projects = crate::threads::load();
    Value::Array(
        projects
            .into_iter()
            .map(|p| {
                json!({
                    "path": p.path,
                    "name": p.name,
                    "threads": p.threads.into_iter().map(|t| json!({
                        "id": t.id,
                        "title": t.title,
                        "workspace": t.workspace,
                        "updated": t.updated,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect(),
    )
}

fn bearer_token(headers: &HashMap<String, String>) -> Option<&str> {
    let auth = headers.get("authorization")?;
    let mut parts = auth.splitn(2, ' ');
    let scheme = parts.next()?;
    let token = parts.next()?.trim();
    if scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() { Some(token) } else { None }
}

/// Whether a real path is in the sandbox or a project the person opened.
fn in_reach(path: &Path) -> bool {
    std::fs::canonicalize(sandbox_dir()).is_ok_and(|s| path.starts_with(s))
        || crate::threads::load().iter().any(|p| std::fs::canonicalize(&p.path).is_ok_and(|cp| path.starts_with(&cp)))
}

/// An address on this computer or its local network, never the internet. The
/// app's server speaks plain HTTP, so anything further goes through a tunnel.
fn is_near(ip: std::net::IpAddr) -> bool {
    match ip.to_canonical() {
        std::net::IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            // 100.64/10 is what Tailscale gives its devices.
            v4.is_loopback() || v4.is_private() || v4.is_link_local() || (a == 100 && (64..128).contains(&b))
        }
        std::net::IpAddr::V6(v6) => v6.is_loopback() || (v6.segments()[0] & 0xfe00) == 0xfc00 || (v6.segments()[0] & 0xffc0) == 0xfe80,
    }
}

fn handle_client(mut stream: TcpStream, peer_ip: String, rate_limiter: Arc<RateLimiter>) {
    let req = match read_http_request(&mut stream) {
        Ok(r) => r,
        Err((code, msg)) => {
            write_http_response(&mut stream, code, None, Some(&json!({"ok": false, "error": msg})));
            return;
        }
    };
    let origin = req.headers.get("origin").map(String::as_str);
    if req.method == "OPTIONS" {
        write_http_response(&mut stream, 204, origin, None);
        return;
    }

    if req.method == "GET" && req.path == "/health" {
        let body = json!({
            "ok": true,
            "version": env!("CARGO_PKG_VERSION"),
            "remote_control": remote_control_enabled(),
        });
        write_http_response(&mut stream, 200, origin, Some(&body));
        return;
    }

    if req.method == "POST" && req.path == "/auth/login" {
        if rate_limiter.is_locked(&peer_ip) {
            write_http_response(&mut stream, 429, origin, Some(&json!({"ok": false, "error": "Too many failed login attempts"})));
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&req.body) else {
            rate_limiter.record_failure(&peer_ip);
            write_http_response(&mut stream, 400, origin, Some(&json!({"ok": false, "error": "Invalid JSON body"})));
            return;
        };
        let authed = if let Some(pw) = v["password"].as_str() {
            verify_password(pw)
        } else if let Some(pk) = v["passkey"].as_str() {
            verify_passkey(pk)
        } else {
            false
        };
        if !authed {
            rate_limiter.record_failure(&peer_ip);
            write_http_response(&mut stream, 401, origin, Some(&json!({"ok": false, "error": "Invalid credentials"})));
            return;
        }
        rate_limiter.clear(&peer_ip);
        match issue_session_token() {
            Ok(token) => write_http_response(&mut stream, 200, origin, Some(&json!({"token": token, "expires_in": SESSION_TTL_SECS}))),
            Err(e) => write_http_response(&mut stream, 500, origin, Some(&json!({"ok": false, "error": e}))),
        }
        return;
    }

    if req.path.starts_with("/api/") {
        let Some(token) = bearer_token(&req.headers) else {
            write_http_response(&mut stream, 401, origin, Some(&json!({"ok": false, "error": "Unauthorized"})));
            return;
        };
        if !verify_bearer(token) {
            write_http_response(&mut stream, 401, origin, Some(&json!({"ok": false, "error": "Unauthorized"})));
            return;
        }
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/api/projects") => {
                write_http_response(&mut stream, 200, origin, Some(&json!({"ok": true, "projects": projects_json()})));
            }
            ("GET", "/api/crew") => {
                let bots: Vec<Value> = crate::crew::load_bots()
                    .into_iter()
                    .map(|b| json!({
                        "id": b.id,
                        "name": b.name,
                        "role": b.role,
                        "accent_hex": b.accent_hex,
                        "avatar_idx": b.avatar_idx,
                        "model": b.model,
                        "status": b.status,
                        "mood": b.mood,
                    }))
                    .collect();
                write_http_response(&mut stream, 200, origin, Some(&json!({"ok": true, "crew": bots})));
            }
            ("GET", "/api/models") => {
                let (default_model, items) = collect_remote_models();
                write_http_response(&mut stream, 200, origin, Some(&json!({
                    "ok": true,
                    "default": default_model,
                    "models": items,
                })));
            }
            ("GET", "/api/status") => {
                let (default_model, items) = collect_remote_models();
                let model_ids: Vec<String> = items
                    .iter()
                    .filter_map(|v| v["id"].as_str().map(String::from))
                    .collect();
                let body = json!({
                    "ok": true,
                    "os": std::env::consts::OS,
                    "arch": std::env::consts::ARCH,
                    "sandbox": sandbox_dir().display().to_string(),
                    "remote_control": remote_control_enabled(),
                    "tunnel_tools": detect_tunnel_tools(),
                    "tunnel_url": tunnel_url(),
                    "language": crate::i18n::code(),
                    "model": default_model,
                    "models": model_ids,
                    "model_items": items,
                });
                write_http_response(&mut stream, 200, origin, Some(&body));
            }
            ("POST", "/api/task") => {
                if !remote_control_enabled() {
                    write_http_response(&mut stream, 403, origin, Some(&json!({"ok": false, "error": "Remote control is disabled"})));
                    return;
                }
                let Ok(v) = serde_json::from_slice::<Value>(&req.body) else {
                    write_http_response(&mut stream, 400, origin, Some(&json!({"ok": false, "error": "Invalid JSON body"})));
                    return;
                };
                let prompt = v["prompt"].as_str().unwrap_or_default().trim();
                if prompt.is_empty() {
                    write_http_response(&mut stream, 400, origin, Some(&json!({"ok": false, "error": "Prompt is required"})));
                    return;
                }
                let sb = sandbox_dir();
                let _ = std::fs::create_dir_all(&sb);
                let canon_sb = std::fs::canonicalize(&sb).unwrap_or_else(|_| sb.clone());
                let cwd = match v["cwd"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(custom) => {
                        let Ok(canon) = std::fs::canonicalize(custom) else {
                            write_http_response(&mut stream, 400, origin, Some(&json!({"ok": false, "error": "Working directory does not exist"})));
                            return;
                        };
                        if !in_reach(&canon) {
                            write_http_response(&mut stream, 403, origin, Some(&json!({"ok": false, "error": "Working directory must be inside sandbox or a registered project"})));
                            return;
                        }
                        canon
                    }
                    None => canon_sb,
                };
                match run_engine_print(prompt, &cwd) {
                    Ok(reply) => write_http_response(&mut stream, 200, origin, Some(&json!({"ok": true, "reply": reply}))),
                    Err(e) => write_http_response(&mut stream, 500, origin, Some(&json!({"ok": false, "error": e}))),
                }
            }
            ("POST", "/api/notify") => {
                let body_json: Value = serde_json::from_slice(&req.body).unwrap_or_else(|_| json!({}));
                let text = body_json.get("text").and_then(|v| v.as_str());
                let file = body_json.get("file").and_then(|v| v.as_str()).map(std::path::PathBuf::from);
                // Sending a file takes it off this computer, so it follows the rules of a task.
                if let Some(file) = &file
                    && !(remote_control_enabled() && std::fs::canonicalize(file).is_ok_and(|f| in_reach(&f)))
                {
                    write_http_response(&mut stream, 403, origin, Some(&json!({"ok": false, "error": "File must be inside sandbox or a registered project, with remote control on"})));
                    return;
                }
                match crate::integrations::send_telegram_proactive(text, file.as_deref()) {
                    Ok(()) => write_http_response(&mut stream, 200, origin, Some(&json!({"ok": true}))),
                    Err(e) => write_http_response(&mut stream, 400, origin, Some(&json!({"ok": false, "error": e}))),
                }
            }
            ("POST", "/api/tides/trigger") => {
                if !remote_control_enabled() {
                    write_http_response(&mut stream, 403, origin, Some(&json!({"ok": false, "error": "Remote control is disabled"})));
                    return;
                }
                let Ok(v) = serde_json::from_slice::<Value>(&req.body) else {
                    write_http_response(&mut stream, 400, origin, Some(&json!({"ok": false, "error": "Invalid JSON body"})));
                    return;
                };
                let name = v["name"].as_str().unwrap_or_default().trim();
                let extra = v["prompt"].as_str().unwrap_or_default().trim();
                if name.is_empty() && extra.is_empty() {
                    write_http_response(&mut stream, 400, origin, Some(&json!({"ok": false, "error": "Tide name or prompt is required"})));
                    return;
                }
                let matched = find_tide_in_dir(&tides_dir(), name);
                let (effective_prompt, cwd) = match matched {
                    Some((tide_prompt, tide_ws)) => {
                        let combined = if extra.is_empty() {
                            tide_prompt
                        } else {
                            format!("{tide_prompt}\n\n{extra}")
                        };
                        let dir = match tide_ws {
                            Some(ws) => ws,
                            None => {
                                let sb = sandbox_dir();
                                let _ = std::fs::create_dir_all(&sb);
                                sb
                            }
                        };
                        (combined, dir)
                    }
                    None => {
                        if extra.is_empty() {
                            write_http_response(&mut stream, 404, origin, Some(&json!({"ok": false, "error": "Tide not found"})));
                            return;
                        }
                        let sb = sandbox_dir();
                        let _ = std::fs::create_dir_all(&sb);
                        (extra.to_string(), sb)
                    }
                };
                let triggered = if name.is_empty() { "webhook" } else { name };
                match run_engine_print(&effective_prompt, &cwd) {
                    Ok(reply) => write_http_response(&mut stream, 200, origin, Some(&json!({"ok": true, "triggered": triggered, "reply": reply}))),
                    Err(e) => write_http_response(&mut stream, 500, origin, Some(&json!({"ok": false, "error": e}))),
                }
            }
            ("POST", "/api/remote-control") => {
                if !remote_control_enabled() {
                    write_http_response(&mut stream, 403, origin, Some(&json!({"ok": false, "error": "Remote control is disabled"})));
                    return;
                }
                let Ok(v) = serde_json::from_slice::<Value>(&req.body) else {
                    write_http_response(&mut stream, 400, origin, Some(&json!({"ok": false, "error": "Invalid JSON body"})));
                    return;
                };
                match v["action"].as_str().unwrap_or_default() {
                    "ping" => write_http_response(&mut stream, 200, origin, Some(&json!({"ok": true, "action": "ping", "pong": true}))),
                    "list_projects" => write_http_response(&mut stream, 200, origin, Some(&json!({"ok": true, "action": "list_projects", "projects": projects_json()}))),
                    _ => write_http_response(&mut stream, 400, origin, Some(&json!({"ok": false, "error": "Unsupported remote action"}))),
                }
            }
            _ => write_http_response(&mut stream, 404, origin, Some(&json!({"ok": false, "error": "Not found"}))),
        }
        return;
    }

    write_http_response(&mut stream, 404, origin, Some(&json!({"ok": false, "error": "Not found"})));
}

fn serve_listener(listener: TcpListener, stop: Arc<AtomicBool>, rate_limiter: Arc<RateLimiter>, near_only: bool) {
    let clients=Arc::new(());
    let _ = listener.set_nonblocking(true);
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((_, addr)) if near_only && !is_near(addr.ip()) => {}
            Ok((mut stream, addr)) => {
                if Arc::strong_count(&clients)>16 {
                    let _=stream.set_write_timeout(Some(Duration::from_millis(150)));
                    write_http_response(&mut stream,503,None,None);
                    continue;
                }
                let permit=clients.clone();
                let _=stream.set_write_timeout(Some(Duration::from_secs(10)));
                let _ = stream.set_nonblocking(false);
                let rl = rate_limiter.clone();
                let ip = addr.ip().to_string();
                let _=std::thread::Builder::new().name("vouy-client".into()).spawn(move || {
                    let _permit=permit;
                    handle_client(stream,ip,rl);
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

pub fn serve(host: &str, port: u16) -> Result<(), String> {
    let listener = TcpListener::bind((host, port)).map_err(|e| format!("Failed to bind {host}:{port}: {e}"))?;
    let stop = Arc::new(AtomicBool::new(false));
    serve_listener(listener, stop, global_rate_limiter(), false);
    Ok(())
}

/// Whether a device was paired over the local network. Older versions did not
/// record it, so a paired device from then keeps its way in.
fn lan_wanted() -> bool {
    let doc = read_remote_json();
    doc["lan"].as_bool().unwrap_or_else(|| doc["passkey_hashes"].as_array().is_some_and(|a| !a.is_empty()))
}

/// Serves this computer, and its local network once a device was paired there.
pub fn start_local_background(port: u16) -> Result<(), String> {
    start_background(port, lan_wanted())
}

fn start_background(port: u16, lan: bool) -> Result<(), String> {
    let mut state = server_state().lock().unwrap_or_else(|e| e.into_inner());
    if state.running {
        return Ok(());
    }
    let host = if lan { "0.0.0.0" } else { "127.0.0.1" };
    let listener = TcpListener::bind((host, port)).map_err(|e| format!("Failed to bind {host}:{port}: {e}"))?;
    let stop = Arc::new(AtomicBool::new(false));
    state.stop = Some(stop.clone());
    state.running = true;
    state.lan = lan;
    let rl = global_rate_limiter();
    state.thread = Some(std::thread::spawn(move || serve_listener(listener, stop, rl, true)));
    Ok(())
}

/// Lets a device that was just paired over the network in, when the server
/// runs for this computer alone.
fn open_to_lan() {
    let local_only = {
        let state = server_state().lock().unwrap_or_else(|e| e.into_inner());
        state.running && !state.lan
    };
    if local_only {
        stop_local_background();
        let _ = start_background(server_port(), true);
    }
}

fn collect_remote_models() -> (Option<String>, Vec<Value>) {
    let (default_model, providers) = crate::config::providers();
    let mut ids: Vec<String> = Vec::new();
    let mut push_unique = |id: String| {
        if !id.is_empty() && !ids.contains(&id) {
            ids.push(id);
        }
    };
    if let Some(m) = default_model.as_ref() {
        push_unique(m.clone());
    }
    for p in providers.iter().filter(|p| p.connected) {
        if let Some(m) = p.model.as_ref().filter(|s| !s.is_empty()) {
            let full = if m.contains('/') && !p.models.contains(m) { m.clone() } else { format!("{}/{m}", p.name) };
            push_unique(full);
        }
        for m in &p.models {
            push_unique(format!("{}/{m}", p.name));
        }
    }
    let settings_path = crate::config::dir().join("settings.json");
    if let Ok(raw) = std::fs::read_to_string(settings_path)
        && let Ok(val) = serde_json::from_str::<Value>(&raw)
    {
        if let Some(obj) = val.get("models").and_then(|v| v.as_object()) {
            for key in obj.keys() {
                push_unique(key.clone());
            }
        }
        if let Some(provs) = val.get("providers").and_then(|v| v.as_object()) {
            for (pname, pval) in provs {
                if let Some(m) = pval.get("model").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                    let full = if m.contains('/') { m.to_string() } else { format!("{pname}/{m}") };
                    push_unique(full);
                }
            }
        }
    }
    let items: Vec<Value> = ids
        .into_iter()
        .map(|id| {
            let (provider, model_part) = id.split_once('/').unwrap_or(("", id.as_str()));
            let name = crate::brand::model_name(model_part);
            let icon = crate::brand::provider_icon(provider, model_part).unwrap_or("");
            json!({
                "id": id,
                "name": name,
                "provider": provider,
                "icon": icon,
            })
        })
        .collect();
    (default_model, items)
}

pub fn auto_start_if_paired() {
    let doc = read_remote_json();
    let has_passkeys = doc["passkey_hashes"].as_array().is_some_and(|a| !a.is_empty());
    if has_passkeys || has_password() || remote_control_enabled() {
        let _ = start_local_background(server_port());
    }
}

pub fn stop_local_background() {
    let mut state = server_state().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(stop) = state.stop.take() {
        stop.store(true, Ordering::Relaxed);
    }
    state.running = false;
    // It looks at `stop` every few milliseconds. The port is free once it ended.
    if let Some(thread) = state.thread.take() {
        let _ = thread.join();
    }
}

pub fn is_running() -> bool {
    server_state().lock().unwrap_or_else(|e| e.into_inner()).running
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    static TEST_GUARD: OnceLock<StdMutex<()>> = OnceLock::new();

    struct TestEnv {
        dir: PathBuf,
    }

    impl TestEnv {
        fn new(name: &str) -> Self {
            let mut nonce = [0u8; 4];
            let _ = getrandom::fill(&mut nonce);
            let dir = std::env::temp_dir().join(format!("vouy-remote-test-{}-{name}-{}", std::process::id(), URL_SAFE_NO_PAD.encode(nonce)));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            *TEST_CONFIG_PATH.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(dir.join("remote.json"));
            *TEST_REMOTE_CONTROL.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(false);
            Self { dir }
        }
    }

    impl Drop for TestEnv {
        fn drop(&mut self) {
            *TEST_CONFIG_PATH.get_or_init(|| Mutex::new(None)).lock().unwrap() = None;
            *TEST_REMOTE_CONTROL.get_or_init(|| Mutex::new(None)).lock().unwrap() = None;
            *TEST_TIDES_DIR.get_or_init(|| Mutex::new(None)).lock().unwrap() = None;
            *TEST_ENGINE_REPLY.get_or_init(|| Mutex::new(None)).lock().unwrap() = None;
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn http_request(addr: std::net::SocketAddr, req: &str) -> (u16, String, Value) {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream.write_all(req.as_bytes()).unwrap();
        stream.flush().unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        let status = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse::<u16>().unwrap();
        let json_body = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
        (status, head.to_string(), json_body)
    }

    #[test]
    fn password_hash_and_constant_time_verify() {
        let _lock = TEST_GUARD.get_or_init(|| StdMutex::new(())).lock().unwrap();
        let env = TestEnv::new("pw");
        assert!(!has_password());
        set_password("correct-horse-battery-staple").unwrap();
        assert!(has_password());
        assert!(verify_password("correct-horse-battery-staple"));
        assert!(!verify_password("wrong-password"));
        assert!(!verify_password(""));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(env.dir.join("remote.json")).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn passkey_and_instance_registry() {
        let _lock = TEST_GUARD.get_or_init(|| StdMutex::new(())).lock().unwrap();
        let _env = TestEnv::new("reg");
        let pk = generate_passkey_token();
        assert!(verify_bearer(&pk));
        assert!(!verify_bearer("invalid-token"));

        save_instance(RemoteInstance {
            id: "home".into(),
            name: "Home Mac".into(),
            url: "https://home.trycloudflare.com".into(),
            token: pk.clone(),
            active: true,
        })
        .unwrap();
        save_instance(RemoteInstance {
            id: "office".into(),
            name: "Office".into(),
            url: "https://office.ts.net".into(),
            token: "tok2".into(),
            active: false,
        })
        .unwrap();
        assert_eq!(instances().len(), 2);
        assert_eq!(active_instance().map(|i| i.id), Some("home".into()));
        set_active_instance(Some("office")).unwrap();
        assert_eq!(active_instance().map(|i| i.id), Some("office".into()));
        remove_instance("office").unwrap();
        assert_eq!(active_instance(), None);
        assert_eq!(instances().len(), 1);
    }

    #[test]
    fn aes_gcm_envelope_roundtrip_and_tamper_rejection() {
        let key: [u8; 32] = random_bytes().unwrap();
        let wrong_key: [u8; 32] = random_bytes().unwrap();
        let plaintext = b"secret remote payload";
        let sealed = encrypt_envelope(&key, plaintext).unwrap();
        let opened = decrypt_envelope(&key, &sealed).unwrap();
        assert_eq!(opened, plaintext);
        assert!(decrypt_envelope(&wrong_key, &sealed).is_err());

        let mut bytes = URL_SAFE_NO_PAD.decode(&sealed).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0x01;
        let tampered = URL_SAFE_NO_PAD.encode(bytes);
        assert!(decrypt_envelope(&key, &tampered).is_err());
    }

    #[test]
    fn rate_limiter_lockout() {
        let rl = RateLimiter::new();
        for _ in 0..7 {
            rl.record_failure("10.0.0.1");
            assert!(!rl.is_locked("10.0.0.1"));
        }
        rl.record_failure("10.0.0.1");
        assert!(rl.is_locked("10.0.0.1"));
        assert!(!rl.is_locked("10.0.0.2"));
        rl.clear("10.0.0.1");
        assert!(!rl.is_locked("10.0.0.1"));
    }

    #[test]
    fn tunnel_url_parsing() {
        assert_eq!(
            extract_tunnel_url("2026-01-01 INF | https://smooth-ocean-1234.trycloudflare.com |"),
            Some("https://smooth-ocean-1234.trycloudflare.com".into())
        );
        assert_eq!(
            extract_tunnel_url("Available on the internet: https://macbook.tail123.ts.net/"),
            Some("https://macbook.tail123.ts.net".into())
        );
        assert_eq!(
            extract_tunnel_url("t=2026 lvl=info msg=\"started tunnel\" url=https://abcd-1234.ngrok-free.app"),
            Some("https://abcd-1234.ngrok-free.app".into())
        );
        assert_eq!(extract_tunnel_url("see https://developers.cloudflare.com/docs"), None);
    }

    #[test]
    fn live_http_server_auth_and_remote_control() {
        let _lock = TEST_GUARD.get_or_init(|| StdMutex::new(())).lock().unwrap();
        let _env = TestEnv::new("http");
        set_password("super-secret-pass").unwrap();
        set_remote_control_enabled(false);

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let rl = Arc::new(RateLimiter::new());
        let stop_bg = stop.clone();
        let rl_bg = rl.clone();
        let handle = std::thread::spawn(move || serve_listener(listener, stop_bg, rl_bg, true));

        let (code, head, health) = http_request(addr, "GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert_eq!(code, 200);
        assert_eq!(health["ok"], json!(true));
        assert_eq!(health["remote_control"], json!(false));
        assert!(head.contains("X-Content-Type-Options: nosniff"));
        assert!(head.contains("Cache-Control: no-store"));

        let (code, _, _) = http_request(addr, "GET /api/status HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert_eq!(code, 401);

        let login_body = r#"{"password":"super-secret-pass"}"#;
        let login_req = format!(
            "POST /auth/login HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            login_body.len(),
            login_body
        );
        let (code, _, login_res) = http_request(addr, &login_req);
        assert_eq!(code, 200);
        assert_eq!(login_res["expires_in"], json!(86400));
        let token = login_res["token"].as_str().unwrap().to_string();
        assert!(!token.is_empty());

        let status_req = format!("GET /api/status HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\n\r\n");
        let (code, _, status_res) = http_request(addr, &status_req);
        assert_eq!(code, 200);
        assert_eq!(status_res["ok"], json!(true));
        assert_eq!(status_res["remote_control"], json!(false));

        let rc_body = r#"{"action":"ping"}"#;
        let rc_req = format!(
            "POST /api/remote-control HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            rc_body.len(),
            rc_body
        );
        let (code, _, _) = http_request(addr, &rc_req);
        assert_eq!(code, 403);

        set_remote_control_enabled(true);
        let (code, _, rc_res) = http_request(addr, &rc_req);
        assert_eq!(code, 200);
        assert_eq!(rc_res["pong"], json!(true));

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }

    #[test]
    fn tides_trigger_webhook_requires_auth_and_executes() {
        let _lock = TEST_GUARD.get_or_init(|| StdMutex::new(())).lock().unwrap();
        let env = TestEnv::new("tides");
        let tides_path = env.dir.join("tides");
        std::fs::create_dir_all(&tides_path).unwrap();
        std::fs::write(
            tides_path.join("daily-brief.md"),
            "---\nname: daily-brief\nschedule: 24h\n---\n\nSummarize recent repository activity.\n",
        )
        .unwrap();
        *TEST_TIDES_DIR.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(tides_path);
        *TEST_ENGINE_REPLY.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some("brief ready".into());
        let token = generate_passkey_token();

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let rl = Arc::new(RateLimiter::new());
        let stop_bg = stop.clone();
        let rl_bg = rl.clone();
        let handle = std::thread::spawn(move || serve_listener(listener, stop_bg, rl_bg, true));

        let body = r#"{"name":"daily-brief","prompt":"include test status"}"#;
        let unauth_req = format!(
            "POST /api/tides/trigger HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let (code, _, _) = http_request(addr, &unauth_req);
        assert_eq!(code, 401);

        let auth_req = format!(
            "POST /api/tides/trigger HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let (code, _, _) = http_request(addr, &auth_req);
        assert_eq!(code, 403);

        set_remote_control_enabled(true);
        let (code, _, res) = http_request(addr, &auth_req);
        assert_eq!(code, 200);
        assert_eq!(res["ok"], json!(true));
        assert_eq!(res["triggered"], json!("daily-brief"));
        assert_eq!(res["reply"], json!("brief ready"));

        let fallback_body = r#"{"name":"missing-tide","prompt":"run ad-hoc check"}"#;
        let fallback_req = format!(
            "POST /api/tides/trigger HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            fallback_body.len(),
            fallback_body
        );
        let (code, _, res) = http_request(addr, &fallback_req);
        assert_eq!(code, 200);
        assert_eq!(res["ok"], json!(true));
        assert_eq!(res["triggered"], json!("missing-tide"));
        assert_eq!(res["reply"], json!("brief ready"));

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }

    #[test]
    fn only_this_network_reaches_the_app_and_only_once_paired() {
        for near in ["127.0.0.1", "192.168.1.9", "10.0.0.2", "172.16.0.1", "169.254.1.1", "100.100.1.1", "::1", "fe80::1", "fd00::1", "::ffff:192.168.1.9"] {
            assert!(is_near(near.parse().unwrap()), "{near}");
        }
        for far in ["8.8.8.8", "100.128.0.1", "172.32.0.1", "2606:4700::1", "::ffff:8.8.8.8"] {
            assert!(!is_near(far.parse().unwrap()), "{far}");
        }
        let _g = TEST_GUARD.get_or_init(|| StdMutex::new(())).lock().unwrap_or_else(|e| e.into_inner());
        let _env = TestEnv::new("lan");
        set_password("long-enough-password").unwrap();
        assert!(!lan_wanted(), "a password alone keeps the server on this computer");
        generate_passkey_token();
        assert!(lan_wanted());
        // Devices paired before this was recorded keep their way in.
        update_remote_json(|d| { d.as_object_mut().unwrap().remove("lan"); Ok(()) }).unwrap();
        assert!(lan_wanted());
    }

    #[test]
    fn a_new_password_signs_out_old_sessions() {
        let _g = TEST_GUARD.get_or_init(|| StdMutex::new(())).lock().unwrap_or_else(|e| e.into_inner());
        let _env = TestEnv::new("rotate");
        assert!(set_password("short").is_err());
        set_password("first-password").unwrap();
        let old = issue_session_token().unwrap();
        assert!(verify_bearer(&old));
        set_password("second-password").unwrap();
        assert!(!verify_bearer(&old));
        assert!(verify_bearer(&issue_session_token().unwrap()));
        assert!(!verify_bearer(""));
    }

    #[test]
    fn a_paired_device_cannot_take_any_file() {
        let _g = TEST_GUARD.get_or_init(|| StdMutex::new(())).lock().unwrap_or_else(|e| e.into_inner());
        let env = TestEnv::new("notify");
        let token = generate_passkey_token();
        let secret = env.dir.join("secret.txt");
        std::fs::write(&secret, "x").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let handle = { let stop = stop.clone(); std::thread::spawn(move || serve_listener(listener, stop, Arc::new(RateLimiter::new()), true)) };
        let body = json!({"file": secret}).to_string();
        let ask = || http_request(addr, &format!("POST /api/notify HTTP/1.1\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}", body.len())).0;
        assert_eq!(ask(), 403);
        set_remote_control_enabled(true);
        assert_eq!(ask(), 403);
        let (_, _, health) = http_request(addr, "GET /health HTTP/1.1\r\n\r\n");
        assert!(health.get("sandbox").is_none());
        stop.store(true, Ordering::Relaxed);
        handle.join().unwrap();
    }
}
