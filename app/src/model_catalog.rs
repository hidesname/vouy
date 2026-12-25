use crate::config::{NEW_LIMIT, OLD_LIMIT};
use serde_json::Value;
use std::collections::HashMap;
use std::io::Write;
use std::process::Stdio;

#[derive(Default, Clone)]
pub struct Live {
    pub models: HashMap<String, Vec<String>>,
    pub offline: Vec<String>,
}

impl gpui::Global for Live {}

impl Live {
    pub fn replace(&mut self, name: &str, models: Vec<String>) {
        self.offline.retain(|n| n != name);
        if models.is_empty() {
            self.models.remove(name);
        } else {
            self.models.insert(name.to_string(), models);
        }
    }
}

fn read(path: &std::path::Path) -> Value {
    std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null)
}

fn is_local(url: &str) -> bool {
    url.contains("://localhost") || url.contains("://127.0.0.1") || url.contains("://[::1]") || url.contains("://0.0.0.0")
}

fn is_anthropic(protocol: &str, url: &str) -> bool {
    protocol == "anthropic-messages" || url.contains("api.anthropic.com")
}

fn curl() -> std::process::Command {
    let mut cmd = crate::engine::silent_cmd("curl");
    cmd.envs(crate::engine::proxy_env());
    let own = ["no_proxy", "NO_PROXY"].iter().find_map(|name| {
        let set = cmd.get_envs().find(|(key, _)| *key == std::ffi::OsStr::new(name)).and_then(|(_, value)| value.map(|v| v.to_string_lossy().into_owned()));
        set.or_else(|| std::env::var(name).ok()).filter(|list| !list.trim().is_empty())
    });
    let list = own.into_iter().chain(["localhost,127.0.0.1,::1".to_string()]).collect::<Vec<_>>().join(",");
    cmd.env("no_proxy", &list).env("NO_PROXY", &list);
    cmd
}

fn get(url: &str, key: Option<&str>, anthropic: bool) -> Option<Value> {
    let mut child = curl()
        .args(["-s", "-f", "-m", "6", "-H", "@-", url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let header = if anthropic {
        match key {
            Some(k) => format!("x-api-key: {k}\nanthropic-version: 2023-06-01\nAccept: application/json\n"),
            None => "anthropic-version: 2023-06-01\nAccept: application/json\n".into(),
        }
    } else {
        match key {
            Some(k) => format!("Authorization: Bearer {k}\nAccept: application/json\n"),
            None => "Accept: application/json\n".into(),
        }
    };
    child.stdin.take()?.write_all(header.as_bytes()).ok()?;
    let out = child.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

fn is_non_chat_model(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    const EXCLUDED: [&str; 12] = [
        "embed",
        "-tts",
        "tts-",
        "-image",
        "whisper",
        "dall-e",
        "moderation",
        "realtime",
        "audio",
        "transcribe",
        "imagen",
        "veo",
    ];
    EXCLUDED.iter().any(|needle| lower.contains(needle))
}

pub fn parse_ids(v: &Value) -> Vec<String> {
    let list = v["data"].as_array().or_else(|| v["models"].as_array());
    let mut ids: Vec<String> = list
        .into_iter()
        .flatten()
        .filter(|m| m["architecture"]["output_modalities"].as_array().is_none_or(|o| o.iter().any(|x| x == "text")))
        .filter_map(|m| m["id"].as_str().or_else(|| m["name"].as_str()).or_else(|| m["model"].as_str()))
        .map(|raw| raw.strip_prefix("models/").unwrap_or(raw).to_string())
        .filter(|id| !id.is_empty() && !is_non_chat_model(id))
        .collect();
    ids.dedup();
    ids
}

/// The local servers that are really here, with the address each answers on:
/// one that lists models on its port, or an app or command that is installed.
pub fn local_servers() -> Vec<(&'static str, String)> {
    let jobs: Vec<_> = crate::config::PRESETS
        .iter()
        .filter(|p| p.url.starts_with("http://localhost:") && p.name != crate::ollama_cloud::NAME)
        .map(|p| {
            std::thread::spawn(move || {
                let mut urls = vec![p.url];
                if p.name == "llama-cpp" {
                    // The port llama.cpp used before 9931.
                    urls.push("http://localhost:8080/v1");
                }
                let answering = urls.into_iter().find(|u| get_local(&format!("{u}/models")).is_some_and(|v| serves(p.name, &v)));
                match answering {
                    Some(u) => Some((p.name, u.to_string())),
                    None => installed(p.name).then(|| (p.name, p.url.to_string())),
                }
            })
        })
        .collect();
    jobs.into_iter().filter_map(|j| j.join().ok().flatten()).collect()
}

fn get_local(url: &str) -> Option<Value> {
    let out = crate::engine::silent_cmd("curl").args(["-s", "--noproxy", "*", "--max-time", "1", url]).stdin(std::process::Stdio::null()).output().ok()?;
    serde_json::from_slice(&out.stdout).ok()
}

/// Other programs use these ports too, so the two servers that sign their list must have signed it.
fn serves(name: &str, list: &Value) -> bool {
    let Some(models) = list["data"].as_array() else { return false };
    let owner = match name {
        "llama-cpp" => "llamacpp",
        "vllm" => "vllm",
        _ => return true,
    };
    models.iter().any(|m| m["owned_by"].as_str() == Some(owner))
}

fn installed(name: &str) -> bool {
    let (app, binary) = match name {
        "lmstudio" => ("LM Studio", ""),
        "ollama-local" => ("Ollama", "ollama"),
        "llama-cpp" => ("", "llama-server"),
        "vllm" => ("", "vllm"),
        "jan" => ("Jan", ""),
        _ => return false,
    };
    if !binary.is_empty() && crate::integrations::is_installed(binary) {
        return true;
    }
    if app.is_empty() {
        return false;
    }
    let home = dirs::home_dir().unwrap_or_default();
    if cfg!(target_os = "macos") {
        let bundle = format!("{app}.app");
        return std::path::Path::new("/Applications").join(&bundle).is_dir() || home.join("Applications").join(&bundle).is_dir();
    }
    cfg!(windows) && dirs::data_local_dir().is_some_and(|d| d.join("Programs").join(app).is_dir())
}

pub fn fetch() -> Live {
    let dir = dirs::home_dir().unwrap_or_default().join(".vouy");
    let settings = read(&dir.join("settings.json"));
    let keys = read(&dir.join("keys.json"));
    let mut live = Live::default();
    let Some(providers) = settings["providers"].as_object() else { return live };
    let mut jobs = vec![];
    for (name, p) in providers.iter().filter(|(name, _)| name.as_str() != "apple") {
        let Some(base) = p["base_url"].as_str().map(|url| url.trim_end_matches('/').to_string()) else { continue };
        let protocol = p["protocol"].as_str().unwrap_or("").to_string();
        let env = p["auth"]["env"].as_str();
        let auth = p["auth"]["type"].as_str();
        let key = keys[name].as_str().map(str::to_string).or_else(|| env.and_then(|e| std::env::var(e).ok())).filter(|k| !k.trim().is_empty() && auth != Some("none"));
        let needs_key = auth == Some("bearer");
        if needs_key && key.is_none() {
            continue;
        }
        match crate::config::picked_models(p) {
            Some(picked) if picked.is_empty() => {}
            Some(picked) => {
                live.models.insert(name.clone(), picked);
            }
            None => jobs.push((name.clone(), base, protocol, key)),
        }
    }
    let handles: Vec<_> = jobs
        .into_iter()
        .map(|(name, base, protocol, key)| {
            std::thread::spawn(move || {
                if name == crate::ollama_cloud::NAME {
                    return (name, false, crate::ollama_cloud::models());
                }
                if name == crate::copilot::NAME {
                    return (name, false, crate::copilot::models());
                }
                let anthropic = is_anthropic(&protocol, &base);
                let mut ids = get(&format!("{base}/models"), key.as_deref(), anthropic).map(|v| parse_ids(&v)).unwrap_or_default();
                if ids.is_empty() && is_local(&base) {
                    let root = base.trim_end_matches("/v1");
                    ids = get(&format!("{root}/api/tags"), None, false).map(|v| parse_ids(&v)).unwrap_or_default();
                }
                (name, is_local(&base), ids)
            })
        })
        .collect();
    for h in handles {
        if let Ok((name, local, ids)) = h.join() {
            if ids.is_empty() {
                if local {
                    live.offline.push(name);
                }
            } else {
                let mut ids = ids;
                ids.sort_by_key(|id| !id.ends_with(":free"));
                live.models.insert(name, ids);
            }
        }
    }
    live
}

const MESSAGE_CHARS: usize = 130;
const SECONDS_TO_CONNECT: &str = "10";
const SECONDS_TO_ANSWER: u64 = 120;

struct Reply {
    status: u16,
    body: String,
}

fn send(method: &str, url: &str, protocol: &str, key: Option<&str>, body: Option<&str>, timeout: u64) -> Result<Reply, String> {
    let unreachable = || "Could not reach the server.".to_string();
    let mut cmd = curl();
    cmd.args(["-s", "-S", "-m", &timeout.to_string(), "--connect-timeout", SECONDS_TO_CONNECT, "-w", "\n%{http_code}", "-X", method, "-H", "@-"]);
    if let Some(body) = body {
        cmd.arg("--data-binary").arg(body);
    }
    let mut child = cmd.arg(url).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_| unreachable())?;
    let headers = headers(protocol, key, body.is_some());
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(headers.as_bytes());
    }
    let out = child.wait_with_output().map_err(|_| unreachable())?;
    if !out.status.success() {
        return Err(match out.status.code().unwrap_or(0) {
            6 => "Could not find the server. Check the base URL.".into(),
            7 => "Could not connect to the server.".into(),
            28 => "The server took too long to respond.".into(),
            35 | 51 | 58 | 60 => "The secure connection failed. Check the URL or certificate.".into(),
            _ => unreachable(),
        });
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let (body, code) = stdout.rsplit_once('\n').unwrap_or(("", stdout.as_ref()));
    match code.trim().parse::<u16>() {
        Ok(status) if status > 0 => Ok(Reply { status, body: body.to_string() }),
        _ => Err(unreachable()),
    }
}

fn headers(protocol: &str, key: Option<&str>, json: bool) -> String {
    let mut lines = String::from("Accept: application/json\n");
    if json {
        lines.push_str("Content-Type: application/json\n");
    }
    if let Some(key) = key.map(str::trim).filter(|k| !k.is_empty()) {
        lines.push_str(&format!("Authorization: Bearer {key}\n"));
    }
    if protocol == "anthropic-messages" {
        lines.push_str("anthropic-version: 2023-06-01\n");
    }
    lines
}

fn server_message(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let msg = v["error"]["message"].as_str().or_else(|| v["message"].as_str()).or_else(|| v["error"].as_str())?;
    Some(shortened(msg)).filter(|msg| !msg.is_empty())
}

fn shortened(text: &str) -> String {
    let mut out = String::new();
    for word in text.split_whitespace() {
        let size = out.chars().count() + word.chars().count();
        if size >= MESSAGE_CHARS {
            if out.is_empty() {
                out = word.chars().take(MESSAGE_CHARS).collect();
            }
            return out + "\u{2026}";
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

fn failure(status: u16, body: &str) -> String {
    match status {
        401 => "The API key was rejected. Check the key.".into(),
        403 => "The server refused this key.".into(),
        404 => "Not found. Check the base URL.".into(),
        429 => "Too many requests. Try again in a moment.".into(),
        500..=599 => crate::tf!("The provider had a server error ({status}).", status = status),
        _ => server_message(body).unwrap_or_else(|| crate::tf!("The provider returned an error ({status}).", status = status)),
    }
}

fn chat_url(base: &str, protocol: &str) -> String {
    let end = match protocol {
        "anthropic-messages" => "messages",
        "openai-responses" => "responses",
        _ => "chat/completions",
    };
    format!("{}/{end}", base.trim_end_matches('/'))
}

fn chat_body(protocol: &str, model: &str, token_field: &str) -> String {
    let hi = serde_json::json!([{"role": "user", "content": "hi"}]);
    match protocol {
        "anthropic-messages" => serde_json::json!({"model": model, "max_tokens": 1, "messages": hi}),
        "openai-responses" => serde_json::json!({"model": model, "max_output_tokens": 16, "stream": false, "input": "hi"}),
        _ => serde_json::json!({"model": model, token_field: 16, "stream": false, "messages": hi}),
    }
    .to_string()
}

fn answered(protocol: &str, body: &str) -> bool {
    let text = body.trim_start();
    if text.starts_with("data:") || text.starts_with("event:") {
        return true;
    }
    let answer = match protocol {
        "anthropic-messages" => "content",
        "openai-responses" => "output",
        _ => "choices",
    };
    serde_json::from_str::<Value>(text).is_ok_and(|v| v[answer].is_array())
}

fn ran_out_of_room(reply: &Reply) -> bool {
    reply.status == 400 && reply.body.contains("output limit was reached")
}

pub fn try_model(base: &str, protocol: &str, key: Option<&str>, model: &str, limit: &'static str) -> Result<&'static str, String> {
    let ask = |field| send("POST", &chat_url(base, protocol), protocol, key, Some(&chat_body(protocol, model, field)), SECONDS_TO_ANSWER);
    let mut limit = limit;
    let mut reply = ask(limit)?;
    let other = if limit == OLD_LIMIT { NEW_LIMIT } else { OLD_LIMIT };
    let about_the_limit = !ran_out_of_room(&reply) && [limit, other].iter().any(|field| reply.body.contains(field));
    if matches!(reply.status, 400 | 422) && protocol == "openai-chat-completions" && about_the_limit {
        let second = ask(other)?;
        if (200..=299).contains(&second.status) || ran_out_of_room(&second) || reply.body.contains(other) {
            (limit, reply) = (other, second);
        }
    }
    match reply.status {
        _ if ran_out_of_room(&reply) => Ok(limit),
        200..=299 if answered(protocol, &reply.body) => Ok(limit),
        200..=299 => Err(server_message(&reply.body).unwrap_or_else(|| "The server answered, but not like a chat model. Check the base URL.".into())),
        404 => Err(server_message(&reply.body).unwrap_or_else(|| "The provider did not find that model. Check the model and base URL.".into())),
        status => Err(failure(status, &reply.body)),
    }
}

pub fn find_models(base: &str, protocol: &str, key: Option<&str>) -> Result<Vec<String>, String> {
    let base = base.trim_end_matches('/');
    let reply = send("GET", &format!("{base}/models"), protocol, key, None, 8)?;
    match reply.status {
        200..=299 => {
            let no_list = || "The server did not return a model list. Check the base URL.".to_string();
            let parsed: Value = serde_json::from_str(&reply.body).map_err(|_| no_list())?;
            let mut ids = parse_ids(&parsed);
            if ids.is_empty() && is_local(base) {
                let tags = send("GET", &format!("{}/api/tags", base.trim_end_matches("/v1")), "", None, None, 6);
                ids = tags.ok().and_then(|t| serde_json::from_str(&t.body).ok()).map(|v| parse_ids(&v)).unwrap_or_default();
            } else if ids.is_empty() && !parsed["data"].is_array() && !parsed["models"].is_array() {
                return Err(no_list());
            }
            let mut seen = std::collections::HashSet::new();
            ids.retain(|id| crate::config::valid_model_id(id) && seen.insert(id.clone()));
            Ok(ids)
        }
        404 | 405 => Err("This server does not list models at that URL. Check the base URL.".into()),
        status => Err(failure(status, &reply.body)),
    }
}

#[cfg(test)]
mod tests {
    use super::{NEW_LIMIT, OLD_LIMIT, parse_ids};

    #[test]
    fn another_program_on_the_port_is_not_a_model_server() {
        let list = |owner: &str| serde_json::json!({"data": [{"id": "m", "owned_by": owner}]});
        assert!(super::serves("llama-cpp", &list("llamacpp")));
        assert!(!super::serves("vllm", &list("someone")));
        assert!(super::serves("jan", &list("any")));
        assert!(!super::serves("jan", &serde_json::json!({"error": "not found"})));
    }

    #[test]
    fn reads_openai_and_ollama_lists() {
        let openai = serde_json::json!({"data": [{"id": "anthropic/claude-x", "architecture": {"output_modalities": ["text"]}}, {"id": "img/gen", "architecture": {"output_modalities": ["image"]}}, {"id": "nomic-embed-text"}]});
        assert_eq!(parse_ids(&openai), vec!["anthropic/claude-x"]);
        let ollama = serde_json::json!({"models": [{"name": "qwen3:8b"}, {"name": "llama3.2:3b"}]});
        assert_eq!(parse_ids(&ollama), vec!["qwen3:8b", "llama3.2:3b"]);
    }

    #[test]
    fn strips_gemini_prefix_and_filters_non_chat() {
        let gemini = serde_json::json!({
            "data": [
                {"id": "models/gemini-2.5-pro"},
                {"id": "models/gemini-2.5-flash-tts"},
                {"id": "models/imagen-3.0-generate-002"},
                {"id": "models/veo-2.0-generate-001"},
                {"id": "whisper-1"},
                {"id": "dall-e-3"},
                {"id": "omni-moderation-latest"},
                {"id": "gpt-4o-realtime-preview"},
                {"id": "gpt-4o-audio-preview"},
                {"id": "gpt-4o-transcribe"},
                {"id": "gpt-image-1"},
                {"id": "gpt-5"}
            ]
        });
        assert_eq!(parse_ids(&gemini), vec!["gemini-2.5-pro", "gpt-5"]);
    }

    #[test]
    fn asks_where_the_engine_asks() {
        assert_eq!(super::chat_url("https://api.openai.com/v1", "openai-chat-completions"), "https://api.openai.com/v1/chat/completions");
        assert_eq!(super::chat_url("https://api.anthropic.com/v1", "anthropic-messages"), "https://api.anthropic.com/v1/messages");
        assert_eq!(super::chat_url("https://api.openai.com/v1", "openai-responses"), "https://api.openai.com/v1/responses");
    }

    #[test]
    fn sends_the_key_the_way_the_engine_does() {
        let openai = super::headers("openai-chat-completions", Some(" sk-test "), false);
        assert_eq!(openai, "Accept: application/json\nAuthorization: Bearer sk-test\n");
        let anthropic = super::headers("anthropic-messages", Some("sk-ant"), true);
        assert!(anthropic.contains("Authorization: Bearer sk-ant\n") && anthropic.contains("anthropic-version: 2023-06-01\n") && anthropic.contains("Content-Type: application/json\n"));
        assert!(!super::headers("openai-chat-completions", Some("  "), false).contains("Authorization"));
    }

    #[test]
    fn builds_a_small_question_per_format() {
        let body = |protocol, field| serde_json::from_str::<serde_json::Value>(&super::chat_body(protocol, "org/\"m\"", field)).unwrap();
        let chat = body("openai-chat-completions", "max_completion_tokens");
        assert_eq!((&chat["model"], &chat["max_completion_tokens"], &chat["stream"]), (&"org/\"m\"".into(), &16.into(), &false.into()));
        assert!(chat.get("max_tokens").is_none());
        assert_eq!(body("anthropic-messages", "max_tokens")["max_tokens"], 1);
        assert_eq!(body("openai-responses", "max_tokens")["input"], "hi");
    }

    fn mock(answers: usize) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}/v1", listener.local_addr().unwrap().port());
        let server = std::thread::spawn(move || {
            let mut seen = vec![];
            for _ in 0..answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut req = String::new();
                let mut buf = [0u8; 4096];
                while !req.contains("\r\n\r\n") || (req.starts_with("POST") && !req.ends_with('}')) {
                    let n = stream.read(&mut buf).unwrap();
                    req.push_str(&String::from_utf8_lossy(&buf[..n]));
                }
                let good = req.to_ascii_lowercase().contains("authorization: bearer sk-good");
                let (status, body) = match req.split_whitespace().take(2).collect::<Vec<_>>()[..] {
                    _ if !good => ("401 Unauthorized", r#"{"error":{"message":"bad key"}}"#),
                    ["GET", "/v1/models"] => ("200 OK", r#"{"data":[{"id":"m-one"},{"id":"m-two"},{"id":"text-embed"},{"id":"m-one"},{"id":" m-bad"}]}"#),
                    ["POST", "/v1/chat/completions"] if req.contains("m-new") && req.contains("\"max_tokens\"") => ("400 Bad Request", r#"{"error":{"message":"Use max_completion_tokens instead"}}"#),
                    ["POST", "/v1/chat/completions"] if req.contains("m-new-thinks") => ("400 Bad Request", r#"{"error":{"message":"Could not finish the message because max_tokens or model output limit was reached."}}"#),
                    ["POST", "/v1/chat/completions"] if req.contains("m-gone") => ("404 Not Found", r#"{"error":{"message":"no such model"}}"#),
                    ["POST", "/v1/chat/completions"] if req.contains("m-old") && req.contains("max_completion_tokens") => ("422 Unprocessable Entity", r#"{"message":"Extra inputs are not permitted: max_completion_tokens"}"#),
                    ["POST", "/v1/chat/completions"] if req.contains("m-broke") => ("200 OK", r#"{"error":{"message":"no credit left"}}"#),
                    ["POST", "/v1/chat/completions"] if req.contains("m-page") => ("200 OK", "<html>hello</html>"),
                    ["POST", "/v1/chat/completions"] => ("200 OK", r#"{"choices":[]}"#),
                    ["POST", "/v1/messages"] => ("200 OK", r#"{"content":[]}"#),
                    ["POST", "/v1/responses"] => ("200 OK", r#"{"output":[]}"#),
                    _ => ("404 Not Found", "{}"),
                };
                let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
                seen.push(req);
            }
            seen
        });
        (base, server)
    }

    #[test]
    fn a_long_answer_is_cut_between_words() {
        assert_eq!(super::shortened(" too   many\nwords "), "too many words");
        let long = super::shortened(&"word ".repeat(60));
        assert!(long.ends_with("word\u{2026}") && long.chars().count() <= super::MESSAGE_CHARS + 1, "{long}");
        assert_eq!(super::shortened(&"x".repeat(500)).chars().count(), super::MESSAGE_CHARS + 1);
        assert_eq!(super::server_message(r#"{"error":{"message":"  "}}"#), None);
    }

    #[test]
    fn a_streamed_answer_counts_too() {
        let chat = "openai-chat-completions";
        assert!(super::answered(chat, "data: {\"choices\":[]}\n") && super::answered("anthropic-messages", "event: message_start\n"));
        assert!(!super::answered(chat, "{\"content\":[]}") && !super::answered(chat, "<html>") && !super::answered(chat, ""));
    }

    #[test]
    fn finds_and_tries_models_on_a_local_server() {
        let (base, server) = mock(16);
        let chat = "openai-chat-completions";
        let test = |protocol, model, limit| super::try_model(&base, protocol, Some("sk-good"), model, limit);
        assert_eq!(super::find_models(&base, chat, Some("sk-good")).unwrap(), ["m-one", "m-two"]);
        assert!(super::find_models(&base, chat, Some("sk-bad")).unwrap_err().contains("rejected"));
        assert!(super::find_models(&base, chat, None).unwrap_err().contains("rejected"));
        assert_eq!(test(chat, "m-one", OLD_LIMIT), Ok(OLD_LIMIT));
        assert_eq!(test(chat, "m-new", OLD_LIMIT), Ok(NEW_LIMIT));
        assert_eq!(test(chat, "m-new-thinks", OLD_LIMIT), Ok(NEW_LIMIT));
        assert_eq!(test(chat, "m-gone", OLD_LIMIT).unwrap_err(), "no such model");
        assert_eq!(test("anthropic-messages", "m-one", OLD_LIMIT), Ok(OLD_LIMIT));
        assert_eq!(test("openai-responses", "m-one", NEW_LIMIT), Ok(NEW_LIMIT));
        assert_eq!(test(chat, "m-old", NEW_LIMIT), Ok(OLD_LIMIT));
        assert_eq!(test(chat, "m-broke", OLD_LIMIT).unwrap_err(), "no credit left");
        assert!(test(chat, "m-page", OLD_LIMIT).unwrap_err().contains("not like a chat model"));
        assert_eq!(test(chat, "m-new-thinks", NEW_LIMIT), Ok(NEW_LIMIT));
        let seen = server.join().unwrap();
        assert!(seen[5].contains("max_completion_tokens"));
        assert!(seen[9].starts_with("POST /v1/messages") && seen[9].contains("anthropic-version: 2023-06-01"));
    }
}
