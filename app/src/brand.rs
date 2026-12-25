pub fn provider_icon(provider: &str, model: &str) -> Option<&'static str> {
    let p = provider.to_lowercase();
    let m = model.to_lowercase();
    let pick = |s: &str| -> Option<&'static str> {
        Some(match s {
            // Not Meta's, and it has no logo here.
            x if x.contains("llama-cpp") || x.contains("llama.cpp") => return None,
            x if x.contains("volcengine") => "volcengine",
            x if x.contains("byteplus") => "bytedance",
            x if x.contains("tencent") => "tencent",
            x if x.contains("baidu") => "baidu",
            x if x.contains("hyperbolic") => "hyperbolic",
            x if x.contains("upstage") => "upstage",
            x if x.contains("replicate") => "replicate",
            x if x.contains("cloudflare") => "cloudflare",
            x if x.contains("bytedance") => "bytedance",
            x if x.contains("alibaba") => "alibaba",
            x if x.contains("ai21") => "ai21",
            x if x.contains("siliconflow") => "siliconcloud",
            x if x.contains("baseten") => "baseten",
            x if x.contains("chutes") => "chutes",
            x if x.contains("novita") => "novita",
            x if x.contains("venice") => "venice",
            x if x.contains("inception") => "inception",
            x if x.contains("codex") || x.contains("chatgpt") || x.contains("openai") || x.starts_with("gpt") || x.starts_with("o3") || x.starts_with("o4") => "openai",
            x if x.contains("grok") || x.contains("xai") => "grok",
            x if x.contains("claude") || x.contains("anthropic") => "claude",
            x if x.contains("gemini") || x.contains("google") => "gemini",
            x if x.contains("deepseek") => "deepseek",
            x if x.contains("ollama") => "ollama",
            x if x.contains("openrouter") => "openrouter",
            x if x.contains("qwen") => "qwen",
            x if x.contains("llama") || x.contains("meta") => "meta",
            x if x.contains("mistral") || x.contains("codestral") => "mistral",
            x if x.contains("groq") => "groq",
            x if x.contains("opencode") => "opencode",
            x if x.contains("kimi") || x.contains("moonshot") => "kimi",
            x if x.contains("glm") || x.contains("zai") || x.contains("zhipu") => "zai",
            x if x.contains("cerebras") => "cerebras",
            x if x.contains("together") => "together",
            x if x.contains("fireworks") => "fireworks",
            x if x.contains("copilot") => "githubcopilot",
            x if x.contains("github") => "github",
            x if x.contains("lmstudio") || x.contains("lm-studio") => "lmstudio",
            x if x.contains("minimax") => "minimax",
            x if x.contains("perplexity") || x.contains("sonar") => "perplexity",
            x if x.contains("cohere") || x.contains("command-") => "cohere",
            x if x.contains("huggingface") => "huggingface",
            x if x.contains("apple") => "apple",
            x if x.contains("mimo") || x.contains("xiaomi") => "xiaomimimo",
            x if x.contains("nebius") => "nebius",
            x if x.contains("sambanova") => "sambanova",
            x if x.contains("deepinfra") => "deepinfra",
            x if x.contains("nvidia") || x.contains("nemotron") => "nvidia",
            _ => return None,
        })
    };
    let generic = ["gateway", "requesty", "kilo", "poe", "nano-gpt", "wandb", "digitalocean", "scaleway", "ovhcloud", "friendli", "featherless", "parasail", "nvidia", "hyperbolic", "vllm", "llama-cpp", "jan", "ollama", "openrouter", "together", "fireworks", "groq", "cerebras", "lmstudio", "github", "huggingface", "deepseek-proxy"];
    if generic.iter().any(|g| p.contains(g)) {
        return pick(&m).or_else(|| pick(&p));
    }
    pick(&p).or_else(|| pick(&m))
}

/// The icon of a provider's own row: its logo, or a plain server when it has none here.
pub fn provider_mark(provider: &str, model: &str) -> String {
    let own = match provider {
        "requesty" | "jan" | "llama-cpp" | "nano-gpt" | "scaleway" | "ovhcloud" | "llm7" | "writer" | "sarvam" | "vultr" | "synthetic" | "near-ai" => return "server".into(),
        "kilo" => "kilocode",
        "poe" => "poe",
        "wandb" => "wandb",
        "digitalocean" => "digitalocean",
        "friendli" => "friendli",
        "featherless" => "featherless",
        "parasail" => "parasail",
        "arcee" => "arcee",
        "stepfun" | "stepfun-intl" => "stepfun",
        "vllm" => "vllm",
        "vercel-ai-gateway" => "vercel",
        "huggingface" => "huggingface",
        "together" => "together",
        "fireworks" => "fireworks",
        "groq" => "groq",
        "cerebras" => "cerebras",
        "nvidia" => "nvidia",
        "hyperbolic" => "hyperbolic",
        "openrouter" => "openrouter",
        "lmstudio" => "lmstudio",
        "ollama-local" | "ollama-cloud" => "ollama",
        "pollinations" => "pollinations",
        "modelscope" => "modelscope",
        "io-net" => "ionet",
        "bedrock" => "bedrock",
        "opencode-go" => "opencode",
        "llmgateway" => "llmgateway",
        "zenmux" => "zenmux",
        "aihubmix" => "aihubmix",
        "aimlapi" => "aimlapi",
        "poolside" => "poolside",
        "reka" => "reka",
        "longcat" => "longcat",
        "morph" => "morph",
        "inference-net" => "inference",
        "gmicloud" => "gmicloud",
        "atlascloud" => "atlascloud",
        "crusoe" => "crusoe",
        "phala" => "phala",
        _ => return provider_icon(provider, model).map(icon_path).unwrap_or_else(|| "server".into()),
    };
    icon_path(own)
}

pub fn icon_path(name: &str) -> String {
    format!("providers/{name}")
}

pub fn last_part(id: &str) -> &str {
    id.rsplit('/').next().unwrap_or(id)
}

pub fn model_name(id: &str) -> String {
    let id = last_part(id);
    let words: Vec<String> = id
        .split(['-', '_', ':', ' '])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let l = w.to_lowercase();
            match l.as_str() {
                "gpt" => "GPT".into(),
                "apple" => "Apple".into(),
                "device" => "Device".into(),
                "deepseek" => "DeepSeek".into(),
                "openai" => "OpenAI".into(),
                "glm" => "GLM".into(),
                "ai" => "AI".into(),
                "r1" | "v3" | "o3" | "o4" => l.to_uppercase(),
                "mini" | "pro" | "flash" | "turbo" | "chat" | "coder" | "reasoner" | "instruct" | "preview" | "luna" | "sonnet" | "opus" | "haiku" | "lite" | "max" | "nano" | "fast" => capitalize(&l),
                _ if l.len() > 1 && l.ends_with('b') && l[..l.len() - 1].chars().all(|c| c.is_ascii_digit() || c == '.') => l.to_uppercase(),
                _ if l.chars().next().is_some_and(|c| c.is_ascii_digit()) => l,
                _ => capitalize(&l),
            }
        })
        .collect();
    let mut out = String::new();
    for (i, w) in words.iter().enumerate() {
        if i > 0 {
            let prev = &words[i - 1];
            let join_dash = prev == "GPT" && w.chars().next().is_some_and(|c| c.is_ascii_digit());
            out.push(if join_dash { '-' } else { ' ' });
        }
        out.push_str(w);
    }
    out
}

pub fn label(s: &str) -> String {
    let s = s.replace(" subscription", "");
    if s.chars().any(|c| c.is_uppercase()) {
        return s;
    }
    s.split(['-', '_']).filter(|w| !w.is_empty()).map(|w| match w {
        "ai" | "api" | "llm" => w.to_uppercase(),
        "xhigh" => "Extra high".into(),
        "deepseek" => "DeepSeek".into(),
        "openrouter" => "OpenRouter".into(),
        "lmstudio" => "LM Studio".into(),
        "apple" => "Apple Intelligence".into(),
        _ => capitalize(w),
    }).collect::<Vec<_>>().join(" ")
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(model_name("codex/gpt-6-luna"), "GPT-6 Luna");
        assert_eq!(model_name("grok-4.7"), "Grok 4.7");
        assert_eq!(model_name("qwen2.5-coder:32b"), "Qwen2.5 Coder 32B");
        assert_eq!(model_name("deepseek-reasoner"), "DeepSeek Reasoner");
        assert_eq!(model_name("claude-sonnet-4"), "Claude Sonnet 4");
        assert_eq!(model_name("llama3.3:70b"), "Llama3.3 70B");
    }

    #[test]
    fn every_preset_has_an_icon_file() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons");
        for p in crate::config::PRESETS.iter() {
            let mark = provider_mark(p.name, p.model);
            assert!(dir.join(format!("{mark}.svg")).is_file(), "{}: {mark}", p.name);
        }
    }

    #[test]
    fn icons() {
        assert_eq!(provider_icon("codex", "gpt-6-luna"), Some("openai"));
        assert_eq!(provider_icon("ollama", "qwen2.5-coder:32b"), Some("qwen"));
        assert_eq!(provider_icon("deepseek-proxy", "deepseek-chat"), Some("deepseek"));
        assert_eq!(provider_icon("grok", "grok-4.7"), Some("grok"));
    }
}
