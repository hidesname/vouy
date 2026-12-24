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

fn read(path: &std::path::Path) -> Value {
    std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null)
}

fn is_local(url: &str) -> bool {
    url.contains("://localhost") || url.contains("://127.0.0.1") || url.contains("://[::1]") || url.contains("://0.0.0.0")
}

fn is_anthropic(protocol: &str, url: &str) -> bool {
    protocol == "anthropic-messages" || url.contains("api.anthropic.com")
}

fn get(url: &str, key: Option<&str>, anthropic: bool) -> Option<Value> {
    let mut child = crate::engine::silent_cmd("curl")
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
    let jobs: Vec<_> = providers
        .iter()
        .filter(|(name, _)| name.as_str() != "apple")
        .filter_map(|(name, p)| {
            let base = p["base_url"].as_str()?.trim_end_matches('/').to_string();
            let protocol = p["protocol"].as_str().unwrap_or("").to_string();
            let env = p["auth"]["env"].as_str();
            let key = keys[name].as_str().map(str::to_string).or_else(|| env.and_then(|e| std::env::var(e).ok())).filter(|k| !k.trim().is_empty());
            let needs_key = p["auth"]["type"].as_str() == Some("bearer");
            if needs_key && key.is_none() {
                return None;
            }
            Some((name.clone(), base, protocol, key))
        })
        .collect();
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

#[cfg(test)]
mod tests {
    use super::parse_ids;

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
}
