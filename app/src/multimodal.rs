use std::path::{Path, PathBuf};
use std::process::Command;

use base64::Engine as _;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelCapabilities {
    pub vision_input: bool,
    pub native_image_gen: bool,
    pub native_audio_output: bool,
    pub native_video_gen: bool,
    pub context_window: u64,
}

pub fn detect_capabilities(model_id: &str) -> ModelCapabilities {
    let m = model_id.to_ascii_lowercase();
    let vision_input = m.contains("claude")
        || m.contains("gpt-4")
        || m.contains("gpt-5")
        || m.contains("gpt-6")
        || m.contains("o3")
        || m.contains("o4")
        || m.contains("gemini")
        || m.contains("grok-2-vision")
        || m.contains("grok-3")
        || m.contains("grok-4")
        || m.contains("vl")
        || m.contains("vision")
        || m.contains("llava")
        || m.contains("pixtral")
        || m.contains("qwen2.5-vl")
        || m.contains("kimi");

    let native_image_gen = m.contains("gpt-image")
        || m.contains("dall-e")
        || m.contains("imagen")
        || m.contains("flux")
        || m.contains("gemini-2.0-flash-exp-image")
        || m.contains("gemini-2.5-flash-image")
        || m.contains("ideogram");

    let native_audio_output = m.contains("audio") || m.contains("tts") || m.contains("gpt-4o-realtime");
    let native_video_gen = m.contains("veo") || m.contains("sora") || m.contains("runway") || m.contains("kling");

    let context_window = if m.contains("gemini-2") || m.contains("gemini-3") || m.contains("gemini-4") || m.contains("gemini-1.5-pro") {
        1_000_000
    } else if m.contains("gpt-6") || m.contains("gpt-5") || m.contains("gpt-4.1") {
        1_000_000
    } else if m.contains("claude-opus-4") || m.contains("claude-sonnet-4") || m.contains("claude-sonnet-5") || m.contains("claude-3") {
        200_000
    } else if m.contains("grok-4") || m.contains("grok-3") {
        256_000
    } else if m.contains("deepseek") || m.contains("kimi") || m.contains("qwen3") {
        128_000
    } else if m.contains("o3") || m.contains("o4") || m.contains("codex") {
        200_000
    } else if m.contains("apple") {
        8_192
    } else if m.contains("gpt-4o") || m.contains("grok") {
        128_000
    } else {
        128_000
    };

    ModelCapabilities {
        vision_input,
        native_image_gen,
        native_audio_output,
        native_video_gen,
        context_window,
    }
}

pub fn format_context_window(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        let m = tokens as f64 / 1_000_000.0;
        if (m - m.round()).abs() < 0.05 {
            format!("{}M", m.round() as u64)
        } else {
            format!("{m:.1}M")
        }
    } else if tokens >= 1_000 {
        format!("{}K", tokens / 1_000)
    } else {
        tokens.to_string()
    }
}

pub fn configured_image_model() -> String {
    crate::db::pref("image_model")
        .and_then(|v| v.as_str().map(str::to_string))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "openai/gpt-image-1".into())
}

pub fn configured_video_model() -> String {
    crate::db::pref("video_model")
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

pub fn configured_audio_model() -> String {
    crate::db::pref("audio_model")
        .and_then(|v| v.as_str().map(str::to_string))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "local/kokoro".into())
}

fn provider_api_key(provider: &str) -> Option<String> {
    let dir = crate::config::dir();
    let keys: Value = std::fs::read_to_string(dir.join("keys.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null);
    let vendor = match provider {
        "openai" => Some("api.openai.com"),
        "openrouter" => Some("openrouter.ai"),
        "xai" => Some("api.x.ai"),
        _ => None,
    };
    let for_vendor = vendor.is_none_or(|host| crate::config::at_vendor(provider, host));
    if let Some(k) = keys[provider].as_str().filter(|s| for_vendor && !s.trim().is_empty()) {
        return Some(k.to_string());
    }
    let env_name = match provider {
        "openai" => "OPENAI_API_KEY",
        "openrouter" => "OPENROUTER_API_KEY",
        "gemini" | "google" => "GEMINI_API_KEY",
        "xai" | "grok" => "XAI_API_KEY",
        "anthropic" => "ANTHROPIC_API_KEY",
        _ => return None,
    };
    std::env::var(env_name).ok().filter(|s| !s.trim().is_empty())
}

fn safe_filename(raw: &str, ext: &str) -> String {
    let slug: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();
    let slug = slug.trim_matches('-');
    let base = if slug.is_empty() { "artifact" } else { &slug[..slug.len().min(40)] };
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{base}-{ts}.{ext}")
}

fn media_out_dir(cwd: &str) -> PathBuf {
    let base = if cwd.trim().is_empty() {
        crate::config::dir().join("media")
    } else {
        PathBuf::from(cwd).join(".vouy-media")
    };
    let _ = std::fs::create_dir_all(&base);
    base
}

pub fn run_media_tool(args: &Value, cwd: &str) -> Result<String, String> {
    let modality = args["modality"].as_str().unwrap_or("image");
    let prompt = args["prompt"].as_str().unwrap_or("").trim();
    if prompt.is_empty() {
        return Err("Provide a non-empty prompt for media_generate.".into());
    }
    match modality {
        "image_search" => search_images(prompt),
        "image" => generate_image(prompt, args, cwd),
        "audio" => generate_audio(prompt, args, cwd),
        "video" => generate_video(prompt, args),
        other => Err(format!("Unsupported media modality '{other}'. Supported: image_search, image, audio, video.")),
    }
}

fn search_images(query: &str) -> Result<String, String> {
    let output = crate::engine::silent_cmd("curl")
        .args(["-q", "-fsSG", "--max-time", "12", "--max-filesize", "262144",
            "-A", concat!("Vouy/", env!("CARGO_PKG_VERSION"), " (https://github.com/mohameodo/vouywoo)"),
            "--data-urlencode", &format!("gsrsearch={}", query.chars().take(250).collect::<String>()),
            "https://commons.wikimedia.org/w/api.php?action=query&format=json&generator=search&gsrnamespace=6&gsrlimit=6&prop=imageinfo&iiprop=url%7Cmime&iiurlwidth=600"])
        .output().map_err(|e| e.to_string())?;
    if !output.status.success() { return Err("Could not reach Wikimedia Commons.".into()); }
    let data: Value = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    let results: Vec<Value> = data["query"]["pages"].as_object().into_iter().flat_map(|p| p.values())
        .filter_map(|page| {
            let info = &page["imageinfo"][0];
            if !info["mime"].as_str()?.starts_with("image/") { return None; }
            Some(json!({"title":page["title"], "preview":info["thumburl"].as_str()?,
                "source_and_license":info["descriptionurl"], "original":info["url"]}))
        }).collect();
    Ok(json!({"images":results}).to_string())
}

fn generate_image(prompt: &str, args: &Value, cwd: &str) -> Result<String, String> {
    let model_spec = args["model"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(configured_image_model);
    let (provider, model) = model_spec.split_once('/').unwrap_or(("openai", model_spec.as_str()));
    let Some(api_key) = provider_api_key(provider) else {
        return Err(format!(
            "No connected image generator for {model_spec}. Use image_search for existing images if appropriate."
        ));
    };

    let size = args["size"].as_str().unwrap_or("1024x1024");
    let (url, body) = match provider {
        "openai" => (
            "https://api.openai.com/v1/images/generations".to_string(),
            if model.starts_with("gpt-image") {
                json!({"model": model, "prompt": prompt, "size": size, "n": 1})
            } else {
                json!({"model": model, "prompt": prompt, "size": size, "n": 1, "response_format": "b64_json"})
            },
        ),
        "xai" | "grok" => (
            "https://api.x.ai/v1/images/generations".to_string(),
            json!({"model": model, "prompt": prompt, "n": 1, "response_format": "b64_json"}),
        ),
        "openrouter" => (
            "https://openrouter.ai/api/v1/chat/completions".to_string(),
            json!({"model": model, "messages": [{"role": "user", "content": prompt}], "modalities": ["image", "text"]}),
        ),
        _ => {
            return Err(format!(
                "Image generation provider '{provider}' is not supported natively yet. Configure an OpenAI, xAI, or OpenRouter image model in Settings -> Models & Media."
            ));
        }
    };

    let mut child = crate::engine::silent_cmd("curl")
        .args(["-sS", "--max-time", "90", "--config", "-", "-H", "Content-Type: application/json", "-d", &body.to_string(), &url])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to invoke curl for image generation: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        let escaped = api_key.replace('\\', "\\\\").replace('"', "\\\"");
        let _ = writeln!(stdin, "header = \"Authorization: Bearer {escaped}\"");
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("Failed to wait for image generation curl: {e}"))?;

    let raw = String::from_utf8_lossy(&out.stdout);
    let resp: Value = serde_json::from_str(&raw).map_err(|_| format!("Invalid image API response: {}", raw.chars().take(240).collect::<String>()))?;
    if let Some(err) = resp["error"]["message"].as_str() {
        return Err(format!("Image provider error ({provider}/{model}): {err}"));
    }

    let b64 = resp["data"][0]["b64_json"]
        .as_str()
        .or_else(|| {
            resp["choices"][0]["message"]["images"][0]["image_url"]["url"]
                .as_str()
                .and_then(|u| u.split_once("base64,").map(|(_, b)| b))
        });

    let Some(b64) = b64 else {
        if let Some(img_url) = resp["data"][0]["url"].as_str() {
            return Ok(json!({"status": "ok", "provider": provider, "model": model, "url": img_url}).to_string());
        }
        return Err(format!("Provider '{provider}/{model}' returned no image payload."));
    };

    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|e| format!("Failed to decode image bytes: {e}"))?;
    let path = media_out_dir(cwd).join(safe_filename(prompt, "png"));
    std::fs::write(&path, &bytes).map_err(|e| format!("Failed to write image: {e}"))?;
    Ok(json!({
        "status": "ok",
        "provider": provider,
        "model": model,
        "path": path.display().to_string(),
        "bytes": bytes.len()
    })
    .to_string())
}

fn generate_audio(prompt: &str, args: &Value, cwd: &str) -> Result<String, String> {
    let model_spec = args["model"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(configured_audio_model);
    let voice = args["voice"].as_str().unwrap_or("alloy");

    if model_spec.starts_with("openai/") {
        let model = model_spec.trim_start_matches("openai/");
        let Some(api_key) = provider_api_key("openai") else {
            return Err("OpenAI audio generation requires an OpenAI API key in Settings -> Providers.".into());
        };
        let path = media_out_dir(cwd).join(safe_filename(prompt, "mp3"));
        let body = json!({"model": model, "input": prompt, "voice": voice});
        let mut child = crate::engine::silent_cmd("curl")
            .args([
                "-sS", "--fail", "--max-time", "60",
                "--config", "-",
                "-H", "Content-Type: application/json",
                "-d", &body.to_string(),
                "-o", &path.to_string_lossy(),
                "https://api.openai.com/v1/audio/speech",
            ])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("Audio synthesis request failed: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            let escaped = api_key.replace('\\', "\\\\").replace('"', "\\\"");
            let _ = writeln!(stdin, "header = \"Authorization: Bearer {escaped}\"");
        }
        let status = child
            .wait()
            .map_err(|e| format!("Audio synthesis wait failed: {e}"))?;
        if !status.success() {
            let _ = std::fs::remove_file(&path);
            return Err("OpenAI TTS request returned an error status.".into());
        }
        return Ok(json!({"status": "ok", "provider": "openai", "model": model, "path": path.display().to_string()}).to_string());
    }

    #[cfg(target_os = "macos")]
    {
        let path = media_out_dir(cwd).join(safe_filename(prompt, "aiff"));
        let status = Command::new("say")
            .args(["-o", &path.to_string_lossy(), "--", prompt])
            .status()
            .map_err(|e| format!("macOS speech synthesis failed: {e}"))?;
        if status.success() {
            return Ok(json!({"status": "ok", "provider": "macos-say", "path": path.display().to_string()}).to_string());
        }
    }

    #[cfg(target_os = "linux")]
    {
        if crate::linux_voice::models_installed() {
            let _ = crate::linux_voice::speak(prompt);
            return Ok(json!({"status": "ok", "provider": "local-kokoro", "played": true}).to_string());
        }
        if Command::new("espeak-ng").arg("--version").output().is_ok() {
            let path = media_out_dir(cwd).join(safe_filename(prompt, "wav"));
            let status = Command::new("espeak-ng")
                .args(["-w", &path.to_string_lossy(), "--", prompt])
                .status()
                .map_err(|e| format!("espeak-ng failed: {e}"))?;
            if status.success() {
                return Ok(json!({"status": "ok", "provider": "espeak-ng", "path": path.display().to_string()}).to_string());
            }
        }
    }

    #[cfg(windows)]
    {
        let path = media_out_dir(cwd).join(safe_filename(prompt, "wav"));
        let script = r#"
            Add-Type -AssemblyName System.Speech
            $s = New-Object System.Speech.Synthesis.SpeechSynthesizer
            try {
                $s.SetOutputToWaveFile($env:VOUY_TTS_OUT)
                $s.Speak($env:VOUY_TTS_TEXT)
            } finally {
                $s.Dispose()
            }
        "#;
        let status = crate::engine::silent_cmd("powershell.exe")
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script])
            .env("VOUY_TTS_OUT", &path)
            .env("VOUY_TTS_TEXT", prompt)
            .status()
            .map_err(|e| format!("Windows speech synthesis failed: {e}"))?;
        if status.success() && path.is_file() {
            return Ok(json!({"status": "ok", "provider": "windows-speech", "path": path.display().to_string()}).to_string());
        }
    }

    Err("No audio/TTS engine configured. Set an OpenAI audio model in Settings -> Models & Media or install local Glide neural voice.".into())
}

fn generate_video(_prompt: &str, args: &Value) -> Result<String, String> {
    let model_spec = args["model"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(configured_video_model);
    if model_spec.trim().is_empty() {
        return Err(
            "No video generation model is configured. Configure a video provider & model (e.g. Gemini Veo or OpenAI Sora) in Settings -> Models & Media."
                .into(),
        );
    }
    let (provider, _model) = model_spec.split_once('/').unwrap_or(("unknown", model_spec.as_str()));
    if provider_api_key(provider).is_none() {
        return Err(format!(
            "Video generation model '{model_spec}' requires an API key for '{provider}'. Add it in Settings -> Providers."
        ));
    }
    Err(format!(
        "Direct async video job polling for '{model_spec}' is not enabled on this endpoint yet; configure an MCP video connector in Extensions -> MCP Servers."
    ))
}

pub fn run_document_tool(args: &Value, cwd: &str) -> Result<String, String> {
    let format = args["format"].as_str().unwrap_or("markdown").to_ascii_lowercase();
    let title = args["title"].as_str().unwrap_or("Untitled").trim();
    let content = args["content"].as_str().unwrap_or("");
    let base_dir = if !cwd.trim().is_empty() {
        PathBuf::from(cwd)
    } else {
        crate::config::dir().join("documents")
    };
    let _ = std::fs::create_dir_all(&base_dir);
    let canon_base = std::fs::canonicalize(&base_dir).unwrap_or_else(|_| base_dir.clone());
    if let Some(p) = args["output_path"].as_str().filter(|s| !s.trim().is_empty()) {
        let raw = PathBuf::from(p.trim());
        if raw.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            return Err("output_path cannot contain parent directory ('..') traversal".into());
        }
        let candidate = if raw.is_absolute() { raw } else { canon_base.join(raw) };
        let parent = candidate.parent().ok_or("Invalid output_path")?;
        if let Ok(canon_parent) = std::fs::canonicalize(parent) {
            if !canon_parent.starts_with(&canon_base) {
                return Err(format!("output_path must stay inside workspace '{}'", canon_base.display()));
            }
        } else if !candidate.starts_with(&canon_base) {
            return Err(format!("output_path must stay inside workspace '{}'", canon_base.display()));
        }
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let verified_parent = std::fs::canonicalize(parent).map_err(|e| e.to_string())?;
        if !verified_parent.starts_with(&canon_base) {
            return Err(format!("output_path escaped workspace '{}'", canon_base.display()));
        }
        let target = verified_parent.join(candidate.file_name().ok_or("Invalid output filename")?);
        // A link would be followed out of the workspace, and git runs what is in `.git`.
        if std::fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err("output_path is a link to another file".into());
        }
        if target.strip_prefix(&canon_base).is_ok_and(|p| p.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".git"))) {
            return Err("output_path cannot be inside .git".into());
        }
        return write_formatted_document(&target, &format, title, content, args);
    }
    let out_dir = canon_base;
    let ext = match format.as_str() {
        "markdown" | "md" => "md",
        "html" | "presentation" | "slides" => "html",
        "csv" | "spreadsheet" => "csv",
        "svg" | "chart" => "svg",
        "3d" | "obj" => "obj",
        "json" => "json",
        _ => "txt",
    };
    let target = out_dir.join(safe_filename(title, ext));
    write_formatted_document(&target, &format, title, content, args)
}

fn write_formatted_document(target: &Path, format: &str, title: &str, content: &str, args: &Value) -> Result<String, String> {
    let rendered = match format {
        "presentation" | "slides" => build_html_presentation(title, content, args),
        "chart" | "svg" if !content.trim_start().starts_with("<svg") => build_svg_bar_chart(title, args),
        "3d" | "obj" if content.trim().is_empty() => default_cube_obj(title),
        _ => content.to_string(),
    };
    std::fs::write(target, &rendered).map_err(|e| format!("Could not write {}: {e}", target.display()))?;
    Ok(json!({
        "status": "ok",
        "format": format,
        "title": title,
        "path": target.display().to_string(),
        "bytes": rendered.len()
    })
    .to_string())
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn build_html_presentation(title: &str, markdown_slides: &str, args: &Value) -> String {
    let mut slides: Vec<String> = Vec::new();
    if let Some(arr) = args["slides"].as_array() {
        for s in arr {
            let st = html_escape(s["title"].as_str().unwrap_or(""));
            let body = html_escape(s["body"].as_str().unwrap_or("")).replace('\n', "<br/>");
            slides.push(format!("<section class=\"slide\"><h1>{st}</h1><p>{body}</p></section>"));
        }
    }
    if slides.is_empty() {
        for chunk in markdown_slides.split("\n---") {
            let clean = chunk.trim();
            if clean.is_empty() {
                continue;
            }
            let mut lines = clean.lines();
            let heading = lines.next().unwrap_or("").trim_start_matches('#').trim();
            let rest: Vec<String> = lines.map(|l| format!("<p>{}</p>", html_escape(l.trim()))).collect();
            slides.push(format!("<section class=\"slide\"><h1>{}</h1>{}</section>", html_escape(heading), rest.join("")));
        }
    }
    if slides.is_empty() {
        slides.push(format!("<section class=\"slide\"><h1>{}</h1></section>", html_escape(title)));
    }
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"/><title>{}</title>\
<style>body{{margin:0;font-family:system-ui,-apple-system,sans-serif;background:#0e0f12;color:#f4f4f5;display:grid;place-items:center;min-height:100vh}}\
.slide{{display:none;max-width:860px;width:90vw;padding:48px;border-radius:16px;background:#17191f;border:1px solid #2a2d36}}\
.slide.active{{display:block}}h1{{font-size:2.2rem;margin:0 0 1rem}}p{{font-size:1.15rem;line-height:1.65;color:#d4d4d8}}\
.hud{{position:fixed;bottom:20px;right:24px;font-size:13px;color:#a1a1aa}}</style></head><body>\
{}<div class=\"hud\" id=\"hud\"></div>\
<script>const s=[...document.querySelectorAll('.slide')];let i=0;\
function show(n){{i=(n+s.length)%s.length;s.forEach((e,k)=>e.classList.toggle('active',k===i));document.getElementById('hud').textContent=`${{i+1}} / ${{s.length}} (←/→)`;}}\
document.addEventListener('keydown',e=>{{if(e.key==='ArrowRight'||e.key===' ')show(i+1);if(e.key==='ArrowLeft')show(i-1);}});show(0);</script></body></html>",
        html_escape(title),
        slides.join("\n")
    )
}

fn build_svg_bar_chart(title: &str, args: &Value) -> String {
    let data = args["data"].as_array().cloned().unwrap_or_default();
    let max_val = data
        .iter()
        .filter_map(|d| d["value"].as_f64())
        .fold(1.0_f64, f64::max);
    let width = 640usize;
    let height = 340usize;
    let count = data.len().max(1);
    let bar_w = ((width - 100) / count).clamp(24, 90);
    let mut bars = String::new();
    for (idx, item) in data.iter().enumerate() {
        let label = html_escape(item["label"].as_str().unwrap_or(""));
        let val = item["value"].as_f64().unwrap_or(0.0).max(0.0);
        let bh = ((val / max_val) * 200.0) as usize;
        let x = 60 + idx * (bar_w + 16);
        let y = 260usize.saturating_sub(bh);
        bars.push_str(&format!(
            "<rect x=\"{x}\" y=\"{y}\" width=\"{bar_w}\" height=\"{bh}\" rx=\"6\" fill=\"#3b82f6\"/>\
             <text x=\"{}\" y=\"{}\" text-anchor=\"middle\" fill=\"#e4e4e7\" font-size=\"12\">{val:.1}</text>\
             <text x=\"{}\" y=\"284\" text-anchor=\"middle\" fill=\"#a1a1aa\" font-size=\"12\">{label}</text>",
            x + bar_w / 2,
            y.saturating_sub(6),
            x + bar_w / 2
        ));
    }
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {width} {height}\" width=\"{width}\" height=\"{height}\">\
         <rect width=\"100%\" height=\"100%\" fill=\"#111216\" rx=\"12\"/>\
         <text x=\"32\" y=\"36\" fill=\"#f4f4f5\" font-family=\"system-ui\" font-size=\"18\" font-weight=\"600\">{}</text>\
         {bars}</svg>",
        html_escape(title)
    )
}

fn default_cube_obj(title: &str) -> String {
    format!(
        "# {title}\no Mesh\nv -1 -1 1\nv 1 -1 1\nv 1 1 1\nv -1 1 1\nv -1 -1 -1\nv 1 -1 -1\nv 1 1 -1\nv -1 1 -1\n\
         f 1 2 3 4\nf 5 8 7 6\nf 1 5 6 2\nf 2 6 7 3\nf 3 7 8 4\nf 5 1 4 8\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_model_capabilities_and_context_windows() {
        let claude = detect_capabilities("anthropic/claude-sonnet-4-5");
        assert!(claude.vision_input);
        assert!(!claude.native_image_gen);
        assert_eq!(claude.context_window, 200_000);
        assert_eq!(format_context_window(claude.context_window), "200K");

        let gemini = detect_capabilities("google/gemini-3-pro");
        assert!(gemini.vision_input);
        assert_eq!(gemini.context_window, 1_000_000);
        assert_eq!(format_context_window(gemini.context_window), "1M");
    }

    #[test]
    fn creates_real_presentation_and_svg_chart_documents() {
        let dir = std::env::temp_dir().join(format!("vouy-doc-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let pres_out = run_document_tool(
            &json!({"format": "presentation", "title": "Q4 Roadmap", "content": "# Slide 1\nShip Vouy\n---\n# Slide 2\nBenchmarks"}),
            dir.to_str().unwrap(),
        )
        .unwrap();
        let v: Value = serde_json::from_str(&pres_out).unwrap();
        let path = PathBuf::from(v["path"].as_str().unwrap());
        let html = std::fs::read_to_string(&path).unwrap();
        assert!(html.contains("Q4 Roadmap"));
        assert!(html.contains("Slide 2"));

        let chart_out = run_document_tool(
            &json!({"format": "chart", "title": "Tokens", "data": [{"label": "Before", "value": 6500}, {"label": "After", "value": 120}]}),
            dir.to_str().unwrap(),
        )
        .unwrap();
        let cv: Value = serde_json::from_str(&chart_out).unwrap();
        let svg = std::fs::read_to_string(cv["path"].as_str().unwrap()).unwrap();
        assert!(svg.starts_with("<svg"));
        assert!(svg.contains("6500.0"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_fake_video_generation_honestly_when_unconfigured() {
        let err = run_media_tool(&json!({"modality": "video", "prompt": "a cat flying", "model": ""}), "").unwrap_err();
        assert!(err.contains("No video generation model is configured"));
    }

    #[cfg(unix)]
    #[test]
    fn a_document_never_leaves_the_workspace_or_enters_git() {
        let dir = std::env::temp_dir().join(format!("vouy-doc-escape-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work/.git/hooks")).unwrap();
        std::fs::write(dir.join("outside"), "safe").unwrap();
        std::os::unix::fs::symlink(dir.join("outside"), dir.join("work/link.md")).unwrap();
        let cwd = dir.join("work").display().to_string();
        for path in ["link.md", ".git/hooks/post-commit", ".GIT/config", "../outside"] {
            assert!(run_document_tool(&json!({"format": "markdown", "title": "t", "content": "bad", "output_path": path}), &cwd).is_err(), "{path}");
        }
        assert_eq!(std::fs::read_to_string(dir.join("outside")).unwrap(), "safe");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
