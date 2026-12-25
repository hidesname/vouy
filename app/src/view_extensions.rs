use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::Mutex;

use gpui::{AnyElement, Context, Entity, IntoElement, ParentElement, SharedString, Styled, Subscription, div, prelude::*, px, relative};
use serde_json::Value;

use crate::app::VouyApp;
use crate::config;
use crate::engine;
use crate::i18n::tr;
use crate::theme::Theme;
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::{button, field, icon};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Connectors,
    Servers,
    Skills,
    Agents,
    Plugins,
}

#[derive(Clone, Debug)]
pub struct Server {
    pub name: String,
    pub source: String,
    pub transport: String,
    pub status: String,
    pub login: Option<String>,
    pub tools: Option<usize>,
}

fn server_is_connected(s: &Server) -> bool {
    s.status == "ready"
        || (s.status == "idle" && (s.login.as_deref() == Some("saved") || s.tools.is_some()))
}

#[derive(Clone, Debug)]
pub struct MarketItem {
    pub id: String,
    pub title: String,
    pub author: String,
    pub description: String,
    pub category: String,
    pub rating: String,
    pub rating_val: f32,
    pub installs: String,
    pub stars: String,
    pub avatar_url: String,
    pub avatar_path: Option<PathBuf>,
    pub github_url: String,
    pub page_url: String,
    pub featured: bool,
    pub starter: bool,
    pub is_mcp: bool,
    /// An icon of ours, for a server we know.
    pub brand: Option<&'static str>,
    pub mcp_url: Option<String>,
    pub mcp_command: Option<(String, Vec<String>)>,
}

pub struct Ext {
    market: [Vec<MarketItem>; 2],
    pages: [usize; 2],
    loading: [bool; 2],
    /// The last try to load a catalog didn't work.
    failed: [bool; 2],
    /// What the servers on screen were searched for, and where the next page starts.
    asked: String,
    cursor: Option<String>,
    search_wait: Option<gpui::Task<()>>,
    tag: [String; 2],
    selected: [Option<String>; 2],
    subtab: [usize; 2],
    avatar_inflight: HashSet<String>,
    scroll: gpui::ScrollHandle,
    pub open: bool,
    pub tab: Tab,
    pub search: Entity<TextInput>,
    pub quick_install: Entity<TextInput>,
    pub name: Entity<TextInput>,
    pub target: Entity<TextInput>,
    pub agent_name: Entity<TextInput>,
    pub repo: Entity<TextInput>,
    tg_open: bool,
    tg_allow_all: bool,
    tg_all_models: bool,
    tg_token: Entity<TextInput>,
    tg_owner: Entity<TextInput>,
    tg_models: Entity<TextInput>,
    tg_status: Option<(bool, String)>,
    pub servers: Vec<Server>,
    pub skills: Vec<config::Skill>,
    pub busy: Option<String>,
    pub status: Option<(bool, String)>,
    pub hooks: Option<Result<crate::hooks::HookList, String>>,
}

fn telegram_config_path() -> PathBuf {
    config::dir().join("telegram.json")
}

fn load_telegram_config() -> Value {
    std::fs::read_to_string(telegram_config_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null)
}

fn save_telegram_config(token: &str, owner: &str, models: &str, allow_all: bool, all_models: bool, enabled: bool) {
    let val = serde_json::json!({
        "token": token,
        "owner": owner,
        "models": models,
        "allow_all": allow_all,
        "all_models": all_models,
        "enabled": enabled,
    });
    let _ = config::write_private(&telegram_config_path(), &val);
}

/// The one bot this app runs. It outlives the window on purpose, so it can't
/// live in the view: closing and reopening the window started a second bot.
static TELEGRAM: Mutex<Option<Child>> = Mutex::new(None);

fn telegram_running() -> bool {
    TELEGRAM.lock().unwrap_or_else(|e| e.into_inner()).as_mut().is_some_and(|child| matches!(child.try_wait(), Ok(None)))
}

/// Returns whether a bot was there to stop.
pub fn stop_telegram_process() -> bool {
    let Some(mut child) = TELEGRAM.lock().unwrap_or_else(|e| e.into_inner()).take() else { return false };
    crate::lifeline::stop_child(&mut child, true, std::time::Duration::from_millis(800));
    true
}

fn spawn_telegram_process(token: &str, owner: &str, models: &str, allow_all: bool) -> Result<(), String> {
    stop_telegram_process();
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = crate::engine::silent_cmd(exe);
    cmd.arg("telegram")
        .env("VOUY_TELEGRAM_TOKEN", token)
        .env("VOUY_TELEGRAM_OWNER", owner)
        .env("VOUY_TELEGRAM_MODELS", models)
        .env("VOUY_TELEGRAM_ALLOW_ALL", if allow_all { "1" } else { "0" })
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::lifeline::tie(&mut cmd);
    // Its own group, so stopping it also ends the request or reply in progress.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let child = cmd.spawn().map_err(|e| e.to_string())?;
    *TELEGRAM.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
    Ok(())
}

impl Ext {
    pub fn new(cx: &mut Context<VouyApp>) -> (Self, Vec<Subscription>) {
        let search = cx.new(|cx| TextInput::new("Search", cx).translated());
        let quick_install = cx.new(|cx| TextInput::new("Quick install: MCP URL, npx command, @scope/pkg, or github.com/user/repo", cx).translated());
        let name = cx.new(|cx| TextInput::new("Name", cx).translated());
        let target = cx.new(|cx| TextInput::new("URL or command", cx).translated());
        let agent_name = cx.new(|cx| TextInput::new("Agent name", cx).translated());
        let repo = cx.new(|cx| TextInput::new("Git address of a skill, like github.com/user/skill", cx).translated());
        let tg_token = cx.new(|cx| TextInput::new("Bot token from @BotFather", cx).masked());
        let tg_owner = cx.new(|cx| TextInput::new("Your numeric Telegram user ID", cx));
        let tg_models = cx.new(|cx| TextInput::new("Allowed models (optional, comma-separated)", cx));
        let cfg = load_telegram_config();
        let saved_token = cfg["token"].as_str().unwrap_or("").to_string();
        let saved_owner = cfg["owner"].as_str().map(str::to_string)
            .or_else(|| crate::db::pref("telegram_owner").and_then(|v| v.as_str().map(str::to_string)))
            .unwrap_or_default();
        let saved_models = cfg["models"].as_str().map(str::to_string)
            .or_else(|| crate::db::pref("telegram_models").and_then(|v| v.as_str().map(str::to_string)))
            .unwrap_or_default();
        let tg_allow_all = cfg["allow_all"].as_bool().unwrap_or(false);
        let tg_all_models = cfg["all_models"].as_bool().unwrap_or(saved_models.is_empty());
        let tg_enabled = cfg["enabled"].as_bool().unwrap_or(false);
        if !saved_token.is_empty() {
            tg_token.update(cx, |i, cx| i.set_text(saved_token.clone(), cx));
        }
        if !saved_owner.is_empty() {
            tg_owner.update(cx, |i, cx| i.set_text(saved_owner.clone(), cx));
        }
        if !saved_models.is_empty() {
            tg_models.update(cx, |i, cx| i.set_text(saved_models.clone(), cx));
        }
        let tg_status = if telegram_running() {
            Some((true, tr("Telegram bot is running in the background")))
        } else if tg_enabled && saved_token.contains(':') && saved_owner.parse::<i64>().unwrap_or(0) > 0 {
            let eff_models = if tg_all_models { "" } else { saved_models.as_str() };
            match spawn_telegram_process(&saved_token, &saved_owner, eff_models, tg_allow_all) {
                Ok(()) => Some((true, tr("Telegram bot is running in the background"))),
                Err(e) => Some((false, e)),
            }
        } else {
            None
        };
        let mut subs: Vec<Subscription> = [&quick_install, &name, &target, &agent_name, &repo, &tg_token, &tg_owner, &tg_models]
            .iter()
            .map(|e| cx.subscribe(*e, |_, _, _: &InputEvent, cx| cx.notify()))
            .collect();
        subs.push(cx.subscribe(&search, |this, _, _: &InputEvent, cx| {
            this.search_servers(cx);
            cx.notify();
        }));
        (
            Self {
                market: Default::default(),
                pages: [0; 2],
                loading: [false; 2],
                failed: [false; 2],
                asked: String::new(),
                cursor: None,
                search_wait: None,
                tag: ["All".into(), "All".into()],
                selected: [None, None],
                subtab: [0, 0],
                avatar_inflight: HashSet::new(),
                scroll: gpui::ScrollHandle::new(),
                open: false,
                tab: Tab::Connectors,
                search,
                quick_install,
                name,
                target,
                agent_name,
                repo,
                tg_open: false,
                tg_allow_all,
                tg_all_models,
                tg_token,
                tg_owner,
                tg_models,
                tg_status,
                servers: vec![],
                skills: vec![],
                busy: None,
                status: None,
                hooks: None,
            },
            subs,
        )
    }
}

struct Conn {
    name: &'static str,
    icon: &'static str,
    cat: &'static str,
    url: &'static str,
}

const fn c(name: &'static str, icon: &'static str, cat: &'static str, url: &'static str) -> Conn {
    Conn { name, icon, cat, url }
}

const CATS: [&str; 8] = ["Developer", "Design", "Communication", "Business and operations", "Data", "Productivity", "Travel", "Life"];

const CONNECTORS: [Conn; 40] = [
    c("GitHub", "github", "Developer", "https://api.githubcopilot.com/mcp/"),
    c("GitLab", "gitlab", "Developer", ""),
    c("Linear", "linear", "Developer", "https://mcp.linear.app/mcp"),
    c("Atlassian", "atlassian", "Developer", "https://mcp.atlassian.com/v2/mcp"),
    c("Jira", "jira", "Developer", ""),
    c("Sentry", "sentry", "Developer", "https://mcp.sentry.dev/mcp"),
    c("Cloudflare", "cloudflare", "Developer", "https://bindings.mcp.cloudflare.com/mcp"),
    c("Lovable", "lovable", "Developer", ""),
    c("NVIDIA", "nvidia", "Developer", ""),
    c("21st.dev", "21st", "Developer", ""),
    c("Figma", "figma", "Design", "https://mcp.figma.com/mcp"),
    c("Canva", "canva", "Design", "https://mcp.canva.com/mcp"),
    c("Webflow", "webflow", "Design", "https://mcp.webflow.com/mcp"),
    c("Adobe", "adobe", "Design", ""),
    c("Slack", "slack", "Communication", "https://mcp.slack.com/mcp"),
    c("Gmail", "gmail", "Communication", ""),
    c("Discord", "discord", "Communication", ""),
    c("Telegram", "telegram", "Communication", ""),
    c("WhatsApp", "whatsapp", "Communication", ""),
    c("Intercom", "intercom", "Communication", "https://mcp.intercom.com/mcp"),
    c("Stripe", "stripe", "Business and operations", "https://mcp.stripe.com"),
    c("HubSpot", "hubspot", "Business and operations", "https://mcp.hubspot.com/anthropic"),
    c("Asana", "asana", "Business and operations", "https://mcp.asana.com/v2/mcp"),
    c("Zapier", "zapier", "Business and operations", ""),
    c("Shopify", "shopify", "Business and operations", ""),
    c("Paperclip", "paperclip", "Business and operations", ""),
    c("Supabase", "supabase", "Data", "https://mcp.supabase.com/mcp"),
    c("Datadog", "datadog", "Data", "https://mcp.datadoghq.com/v1/mcp"),
    c("Airtable", "airtable", "Data", ""),
    c("Notion", "notion", "Productivity", "https://mcp.notion.com/mcp"),
    c("Google Drive", "googledrive", "Productivity", ""),
    c("Google Calendar", "googlecalendar", "Productivity", ""),
    c("Dropbox", "dropbox", "Productivity", ""),
    c("Box", "box", "Productivity", ""),
    c("Trello", "trello", "Productivity", ""),
    c("Zoom", "zoom", "Productivity", ""),
    c("Airbnb", "airbnb", "Travel", ""),
    c("Uber", "uber", "Travel", ""),
    c("Booking", "booking", "Travel", ""),
    c("Google Maps", "googlemaps", "Travel", ""),
];

const SPOTIFY: Conn = c("Spotify", "spotify", "Life", "");

const STARTER_SKILLS: [(&str, &str, &str); 6] = [
    ("release-review", "Developer", "Compare the current diff to the changelog, flag migration risks and missing tests. Report findings by file and line without publishing."),
    ("trace-a-bug", "Debugging", "Find a minimal reproduction, trace inputs through the failing path, add a focused regression test, and apply the smallest fix."),
    ("brief-me", "Research", "Read the supplied documents and summarize decisions, owners, and open questions. Cite the source for each claim and flag contradictions."),
    ("accessibility-review", "UI & UX", "Check keyboard navigation, focus order, accessible names, contrast, and reduced motion. Separate verified failures from untested cases."),
    ("cost-audit", "Performance", "Trace model requests and retries to separate cached tokens, fresh input, and output. Identify duplicate context and unnecessary spend."),
    ("handover", "Documentation", "Summarize changed files, tests, known risks, and remaining work cleanly without modifying files or exposing private paths."),
];

fn slug(name: &str) -> String {
    name.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase()
}

fn avatars_dir() -> PathBuf {
    config::dir().join("cache").join("avatars")
}

fn avatar_cache_path(url: &str) -> PathBuf {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in url.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    let ext = if url.ends_with(".jpg") || url.ends_with(".jpeg") {
        "jpg"
    } else if url.ends_with(".webp") {
        "webp"
    } else {
        "png"
    };
    avatars_dir().join(format!("{h:016x}.{ext}"))
}

fn run_cli(args: Vec<String>) -> Result<String, String> {
    let out = engine::command().args(args).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    if out.status.success() {
        return Ok(text);
    }
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    let line = err.lines().chain(text.lines()).filter(|l| !l.trim().is_empty()).last().unwrap_or("Could not complete that").to_string();
    Err(line)
}

fn list_servers() -> Vec<Server> {
    let Ok(text) = run_cli(vec!["mcp".into(), "list".into(), "--json".into()]) else { return vec![] };
    let v: Value = serde_json::from_str(text.trim()).unwrap_or(Value::Null);
    v["servers"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|s| Server {
                    name: s["name"].as_str().unwrap_or("").to_string(),
                    source: s["source"].as_str().unwrap_or("").to_string(),
                    transport: s["transport"].as_str().unwrap_or("").to_string(),
                    status: s["status"].as_str().unwrap_or("").to_string(),
                    login: s["login"].as_str().map(str::to_string),
                    tools: s["tools"].as_u64().map(|n| n as usize).or_else(|| s["tools"].as_array().map(|t| t.len())),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn curl_json(url: &str, timeout_secs: u64) -> Option<Value> {
    let t = timeout_secs.to_string();
    let out = engine::silent_cmd("curl")
        .args(["-q", "-fsSL", "--max-time", &t, "-H", "Accept: application/json", "-A", "Vouy/1.0", url])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

fn url_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

enum McpInstallSpec {
    Http(String),
    Stdio(String, Vec<String>),
}

fn clean_http_url(raw: &str) -> Option<String> {
    let u = raw.trim();
    if !(u.starts_with("http://") || u.starts_with("https://")) || u.chars().any(char::is_whitespace) {
        return None;
    }
    let after_scheme = u.strip_prefix("https://").or_else(|| u.strip_prefix("http://"))?;
    let host = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() {
        return None;
    }
    Some(u.to_string())
}

/// The official MCP registry. It answers without an account.
const REGISTRY: &str = "https://registry.modelcontextprotocol.io/v0/servers";

/// The servers in one page of the registry that can be added, and where the
/// next page starts.
fn parse_registry(v: &Value) -> Option<(Vec<MarketItem>, Option<String>)> {
    let text = |v: &Value| v.as_str().unwrap_or("").trim().to_string();
    let mut items = vec![];
    for entry in v["servers"].as_array()? {
        let s = &entry["server"];
        let id = text(&s["name"]);
        // An address with a blank to fill in can't be added as it is.
        let mcp_url = s["remotes"].as_array().into_iter().flatten().filter_map(|r| r["url"].as_str()).filter(|u| !u.contains('{')).find_map(clean_http_url);
        let mcp_command = s["packages"].as_array().into_iter().flatten().find_map(|p| {
            let name = p["identifier"].as_str().filter(|n| !n.is_empty() && !n.starts_with('-') && !n.contains(char::is_whitespace))?.to_string();
            let run = |cmd: &str, args: &[&str]| Some((cmd.to_string(), args.iter().map(|a| a.to_string()).chain([name.clone()]).collect::<Vec<_>>()));
            match p["registryType"].as_str()? {
                "npm" => run("npx", &["-y"]),
                "pypi" => run("uvx", &[]),
                "oci" => run("docker", &["run", "-i", "--rm"]),
                _ => None,
            }
        });
        if id.is_empty() || (mcp_url.is_none() && mcp_command.is_none()) {
            continue;
        }
        let last = id.rsplit('/').next().unwrap_or(&id);
        let title = Some(text(&s["title"])).filter(|t| !t.is_empty()).unwrap_or_else(|| title_case_slug(last));
        let owner = id.split('/').next().unwrap_or("");
        let avatar_url = s["icons"].as_array().into_iter().flatten().filter_map(|i| i["src"].as_str()).find(|u| u.starts_with("https://") && !u.ends_with(".svg")).unwrap_or("").to_string();
        items.push(MarketItem {
            title,
            author: owner.strip_prefix("io.github.").map(str::to_string).unwrap_or_else(|| owner.rsplit('.').collect::<Vec<_>>().join(".")),
            description: text(&s["description"]),
            category: if mcp_url.is_some() { "Remote" } else { "Local" }.into(),
            rating: String::new(),
            rating_val: 0.,
            installs: String::new(),
            stars: String::new(),
            avatar_path: Some(avatar_cache_path(&avatar_url)).filter(|p| !avatar_url.is_empty() && p.is_file()),
            avatar_url,
            github_url: Some(text(&s["repository"]["url"])).filter(|u| u.starts_with("https://github.com/")).unwrap_or_default(),
            page_url: text(&s["websiteUrl"]),
            featured: false,
            starter: false,
            is_mcp: true,
            brand: None,
            mcp_url,
            mcp_command,
            id,
        });
    }
    Some((items, v["metadata"]["nextCursor"].as_str().filter(|c| !c.is_empty()).map(str::to_string)))
}

/// Servers we know, so the page has something good before any search.
fn known_servers() -> Vec<MarketItem> {
    CONNECTORS
        .iter()
        .filter(|c| !c.url.is_empty())
        .map(|c| MarketItem {
            id: slug(c.name),
            title: c.name.into(),
            author: c.url.split('/').nth(2).unwrap_or("").into(),
            description: String::new(),
            category: c.cat.into(),
            rating: String::new(),
            rating_val: 0.,
            installs: String::new(),
            stars: String::new(),
            avatar_url: String::new(),
            avatar_path: None,
            github_url: String::new(),
            page_url: String::new(),
            featured: true,
            starter: false,
            is_mcp: true,
            brand: Some(c.icon).filter(|i| !i.is_empty()),
            mcp_url: Some(c.url.into()),
            mcp_command: None,
        })
        .collect()
}

/// The name a server gets in the settings.
fn server_name(item: &MarketItem) -> String {
    let last = slug(item.id.rsplit('/').next().unwrap_or(&item.id));
    let mut name = if last.is_empty() { slug(&item.title) } else { last };
    name.truncate(40);
    name.trim_end_matches('-').to_string()
}

fn resolve_mcp_install(item: &MarketItem) -> Result<(String, McpInstallSpec), String> {
    let name = server_name(item);
    if name.is_empty() {
        return Err("This server has no usable name.".into());
    }
    match (&item.mcp_url, &item.mcp_command) {
        (Some(url), _) => Ok((name, McpInstallSpec::Http(url.clone()))),
        (None, Some((cmd, args))) => Ok((name, McpInstallSpec::Stdio(cmd.clone(), args.clone()))),
        _ => Err("This server can't be added from here.".into()),
    }
}

fn mcp_add_args(name: &str, spec: McpInstallSpec) -> Vec<String> {
    let mut args = vec!["mcp".into(), "add".into(), "--global".into(), "--no-login".into(), name.to_string()];
    match spec {
        McpInstallSpec::Http(url) => args.push(url),
        McpInstallSpec::Stdio(cmd, cmd_args) => {
            args.push("--".into());
            args.push(cmd);
            args.extend(cmd_args);
        }
    }
    args
}

fn agents_dir() -> PathBuf {
    config::dir().join("agents")
}

fn agent_list() -> Vec<(String, String, PathBuf)> {
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(agents_dir()) else { return out };
    for e in rd.flatten() {
        let path = e.path();
        let Ok(text) = std::fs::read_to_string(path.join("profile.json")) else { continue };
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        out.push((e.file_name().to_string_lossy().to_string(), v["description"].as_str().unwrap_or("").to_string(), path));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn open_path(p: &std::path::Path) {
    config::reveal(p);
}

fn decode_entities(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&nbsp;", " ")
}

fn strip_tags_to_tokens(html: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_tag = false;
    let mut in_svg = false;
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !in_tag && bytes[i] == b'<' {
            let rest = &html[i..];
            if rest.starts_with("<svg") {
                in_svg = true;
            } else if rest.starts_with("</svg") {
                in_svg = false;
            }
            let t = decode_entities(cur.trim());
            if !t.is_empty() {
                tokens.push(t);
            }
            cur.clear();
            in_tag = true;
            i += 1;
            continue;
        }
        if in_tag {
            if bytes[i] == b'>' {
                in_tag = false;
            }
            i += 1;
            continue;
        }
        if !in_svg {
            if let Some(ch) = html[i..].chars().next() {
                cur.push(ch);
                i += ch.len_utf8();
                continue;
            }
        }
        i += 1;
    }
    let t = decode_entities(cur.trim());
    if !t.is_empty() {
        tokens.push(t);
    }
    tokens
}

fn extract_attr(chunk: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=\"");
    let start = chunk.find(&needle)? + needle.len();
    let end = chunk[start..].find('"')? + start;
    Some(decode_entities(&chunk[start..end]))
}

fn is_date_token(s: &str) -> bool {
    let months = ["Jan ", "Feb ", "Mar ", "Apr ", "May ", "Jun ", "Jul ", "Aug ", "Sep ", "Oct ", "Nov ", "Dec "];
    months.iter().any(|m| s.starts_with(m)) && s.len() <= 16
}

fn is_metric_token(s: &str) -> bool {
    if s.is_empty() || s.len() > 8 {
        return false;
    }
    let s = s.strip_suffix('k').or_else(|| s.strip_suffix('M')).unwrap_or(s);
    s.chars().all(|c| c.is_ascii_digit() || c == '.') && s.chars().any(|c| c.is_ascii_digit())
}

fn is_noise_token(s: &str) -> bool {
    matches!(
        s,
        "Github" | "GitHub" | "npm" | "pypi" | "docker" | "PREMIUM" | "Featured" | "Local Service" | "Remote Service" | "Hosted" | "A" | "B" | "C" | "D" | "F"
    )
}

fn extract_github_urls(html: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let marker = "https://github.com/";
    let mut pos = 0;
    while let Some(rel) = html[pos..].find(marker) {
        let start = pos + rel;
        let tail = &html[start..];
        let end = tail.find(|c: char| matches!(c, '"' | '\\' | '<' | '>' | ' ' | '\n' | '\r' | '\t' | ',' | '}')).unwrap_or(tail.len());
        let url = &tail[..end];
        pos = start + end.max(1);
        if url.ends_with(".png") || url.ends_with(".jpg") || url.len() <= marker.len() + 2 {
            continue;
        }
        let limit = html.floor_char_boundary(html.len().min(pos + 220));
        let after = &html[pos..limit];
        if let Some(q) = after.find("\\\"") {
            let id_start = q + 2;
            if let Some(q2) = after[id_start..].find("\\\"") {
                let candidate = &after[id_start..id_start + q2];
                if candidate.len() > 3 && candidate.len() < 140 && candidate.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) && candidate.contains('-') {
                    map.entry(candidate.to_string()).or_insert_with(|| url.to_string());
                }
            }
        }
    }
    map
}

fn parse_skill_items(html: &str) -> Vec<MarketItem> {
    let href_prefix = "href=\"/skills/".to_string();
    let gh_map = extract_github_urls(html);
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    let mut pos = 0;

    while let Some(rel) = html[pos..].find(&href_prefix) {
        let start = pos + rel + href_prefix.len();
        let Some(id_end_rel) = html[start..].find('"') else { break };
        let id = &html[start..start + id_end_rel];
        pos = start + id_end_rel + 1;

        if id.len() <= 2 || id.len() >= 140 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) || !seen.insert(id.to_string()) {
            continue;
        }

        let Some(open_end_rel) = html[pos..].find('>') else { continue };
        pos += open_end_rel + 1;
        let Some(close_rel) = html[pos..].find("</a>") else { continue };
        let card_html = &html[pos..pos + close_rel];
        pos += close_rel + 4;

        let avatar_url = extract_attr(card_html, "src")
            .filter(|u| u.starts_with("https://") && (u.contains("github.com") || u.contains("lobe") || u.contains("avatar") || u.ends_with(".png") || u.ends_with(".jpg") || u.ends_with(".webp")))
            .unwrap_or_default();

        let tokens = strip_tags_to_tokens(card_html);
        if tokens.is_empty() {
            continue;
        }

        let featured = tokens.iter().any(|t| t == "Featured");
        let mut title = String::new();
        if let Some(h2_start) = card_html.find("<h2")
            && let Some(gt) = card_html[h2_start..].find('>')
            && let Some(end) = card_html[h2_start + gt..].find("</h2>")
        {
            title = strip_tags_to_tokens(&card_html[h2_start + gt + 1..h2_start + gt + end]).join(" ");
        }
        if title.is_empty() {
            title = title_case_slug(id);
        }

        let mut rating = String::new();
        let mut rating_val = 0.0f32;
        let mut author = String::new();
        let mut description = String::new();
        let mut category = String::new();
        let mut metrics = Vec::new();

        for tok in &tokens {
            if tok == &title || is_noise_token(tok) || is_date_token(tok) || tok.contains("data-discover") || tok.ends_with("\">") {
                continue;
            }
            if tok.len() <= 2 && tok.chars().all(|c| c.is_ascii_uppercase()) {
                continue;
            }
            if rating.is_empty() && tok.len() == 3 && tok.as_bytes().get(1) == Some(&b'.') && tok.bytes().enumerate().all(|(i, b)| i == 1 || b.is_ascii_digit()) {
                if let Ok(v) = tok.parse::<f32>()
                    && (0.0..=5.0).contains(&v)
                {
                    rating = tok.clone();
                    rating_val = v;
                    continue;
                }
            }
            if is_metric_token(tok) {
                metrics.push(tok.clone());
                continue;
            }
            if description.is_empty() && tok.len() >= 36 {
                description = tok.clone();
                continue;
            }
            if author.is_empty() && tok.len() >= 2 && tok.len() <= 36 {
                author = tok.clone();
                continue;
            }
            if category.is_empty() && tok.len() >= 4 && tok.len() <= 32 && tok != &author {
                category = tok.clone();
            }
        }

        if author.is_empty() {
            author = id.split('-').next().unwrap_or("community").to_string();
        }
        if description.is_empty() {
            description = format!("Reusable skill playbook maintained by {author}.");
        }

        let installs = metrics.first().cloned().unwrap_or_default();
        let stars = metrics.get(1).cloned().unwrap_or_default();
        let github_url = gh_map
            .get(id)
            .cloned()
            .unwrap_or_else(|| format!("https://github.com/{author}"));
        let page_url = format!("https://lobehub.com/skills/{id}");
        let cached = if !avatar_url.is_empty() {
            let p = avatar_cache_path(&avatar_url);
            if p.is_file() { Some(p) } else { None }
        } else {
            None
        };

        items.push(MarketItem {
            id: id.to_string(),
            title,
            author,
            description,
            category,
            rating,
            rating_val,
            installs,
            stars,
            avatar_url,
            avatar_path: cached,
            github_url,
            page_url,
            featured,
            starter: false,
            is_mcp: false,
            brand: None,
            mcp_url: None,
            mcp_command: None,
        });
    }

    items
}

fn starter_market_items() -> Vec<MarketItem> {
    STARTER_SKILLS
        .iter()
        .map(|(name, cat, detail)| MarketItem {
            id: (*name).to_string(),
            title: (*name).to_string(),
            author: "vouy".to_string(),
            description: (*detail).to_string(),
            category: (*cat).to_string(),
            rating: String::new(),
            rating_val: 5.0,
            installs: String::new(),
            stars: String::new(),
            avatar_url: String::new(),
            avatar_path: None,
            github_url: "https://github.com/mohameodo/vouy".to_string(),
            page_url: String::new(),
            featured: true,
            starter: true,
            is_mcp: false,
            brand: None,
            mcp_url: None,
            mcp_command: None,
        })
        .collect()
}

fn title_case_slug(s: &str) -> String {
    s.split(['-', '_', '.'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut ch = w.chars();
            match ch.next() {
                Some(first) => first.to_uppercase().collect::<String>() + ch.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn initials(title: &str) -> String {
    let mut out = String::new();
    for ch in title.chars().filter(|c| c.is_alphanumeric()) {
        out.extend(ch.to_uppercase());
        if out.len() >= 2 {
            break;
        }
    }
    if out.is_empty() { "V".into() } else { out }
}

impl VouyApp {
    pub fn show_extensions(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.settings_open = true;
        self.ext.open = true;
        self.ext.tab = tab;
        self.ext.status = None;
        if self.prefs.form.open {
            self.close_provider_form(cx);
        }
        if !self.sidebar {
            self.toggle_sidebar(cx);
        }
        self.menu = None;
        self.ext_refresh(cx);
        match tab {
            Tab::Servers => self.search_servers(cx),
            Tab::Skills if self.ext.pages[1] == 0 && !self.ext.loading[1] => self.load_market(1, cx),
            _ => {}
        }
        cx.notify();
    }

    fn hooks_refresh(&mut self, cx: &mut Context<Self>) {
        let cwd = self.cwd.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { crate::hooks::list(&cwd) }).await;
            let _ = this.update(cx, |app, cx| {
                app.ext.hooks = Some(res);
                cx.notify();
            });
        })
        .detach();
    }

    fn hooks_do(&mut self, job: impl FnOnce(&str) -> Result<(), String> + Send + 'static, cx: &mut Context<Self>) {
        let cwd = self.cwd.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { job(&cwd) }).await;
            let _ = this.update(cx, |app, cx| {
                app.ext.status = res.err().map(|e| (false, e));
                app.hooks_refresh(cx);
            });
        })
        .detach();
    }

    fn ext_refresh(&mut self, cx: &mut Context<Self>) {
        self.ext.skills = config::skills();
        if self.ext.tab == Tab::Plugins {
            self.hooks_refresh(cx);
        }
        cx.spawn(async move |this, cx| {
            let list = cx.background_executor().spawn(async { list_servers() }).await;
            let _ = this.update(cx, |app, cx| {
                app.ext.servers = list;
                cx.notify();
            });
        })
        .detach();
    }

    fn ext_run(&mut self, busy: String, args: Vec<String>, ok: &'static str, cx: &mut Context<Self>) {
        if self.ext.busy.is_some() {
            return;
        }
        self.ext.busy = Some(busy);
        self.ext.status = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { run_cli(args) }).await;
            let _ = this.update(cx, |app, cx| {
                app.ext.busy = None;
                app.ext.status = Some(match res {
                    Ok(_) => (true, tr(ok)),
                    Err(e) => (false, e),
                });
                app.last_config.clear();
                app.ext_refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn ext_add_and_login(&mut self, busy: String, server_name: String, args: Vec<String>, cx: &mut Context<Self>) {
        if self.ext.busy.is_some() {
            return;
        }
        self.ext.busy = Some(busy);
        self.ext.status = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { run_cli(args) }).await;
            let _ = this.update(cx, |app, cx| {
                app.ext.busy = None;
                app.last_config.clear();
                app.ext_refresh(cx);
                match res {
                    Ok(_) => {
                        app.start_mcp_login(server_name, cx);
                    }
                    Err(e) => {
                        app.ext.status = Some((false, e));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn check_server(&mut self, name: String, cx: &mut Context<Self>) {
        if self.ext.busy.is_some() {
            return;
        }
        self.ext.busy = Some(name.clone());
        self.ext.status = None;
        cx.notify();
        let n2 = name.clone();
        let task = cx.background_executor().spawn(async move {
            let text = run_cli(vec!["mcp".into(), "show".into(), n2, "--json".into()])?;
            let v: Value = serde_json::from_str(text.trim()).map_err(|e| e.to_string())?;
            let st = v["status"].as_str().unwrap_or("unknown").to_string();
            let count = v["tools"].as_array().map(|a| a.len()).unwrap_or(0);
            Ok::<_, String>((st, count))
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |app, cx| {
                app.ext.busy = None;
                match res {
                    Ok((st, count)) => {
                        if let Some(s) = app.ext.servers.iter_mut().find(|s| s.name == name) {
                            s.status = st.clone();
                            s.tools = Some(count);
                        }
                        app.ext.status = Some((true, format!("{name}: {st} ({count} tools)")));
                    }
                    Err(e) => {
                        if let Some(s) = app.ext.servers.iter_mut().find(|s| s.name == name) {
                            s.status = "needs sign-in".into();
                        }
                        app.ext.status = Some((false, format!("{name}: {e}")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_mcp_login(&mut self, name: String, cx: &mut Context<Self>) {
        if self.ext.busy.is_some() {
            return;
        }
        self.ext.busy = Some(name.clone());
        self.ext.status = Some((true, crate::tf!("Opening sign-in for {name} in your browser…", name = name)));
        cx.notify();
        let n2 = name.clone();
        let task = cx.background_executor().spawn(async move {
            let out = engine::command()
                .args(["mcp", "login", &n2])
                .stdin(Stdio::null())
                .output()
                .map_err(|e| e.to_string())?;
            let stdout = String::from_utf8_lossy(&out.stdout).to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).to_string();
            if out.status.success() {
                let line = stdout
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .last()
                    .map(|l| l.trim().to_string())
                    .unwrap_or_else(|| crate::tf!("Signed in to {name}", name = n2));
                Ok(line)
            } else {
                let line = stderr
                    .lines()
                    .chain(stdout.lines())
                    .filter(|l| !l.trim().is_empty())
                    .last()
                    .map(|l| l.trim().to_string())
                    .unwrap_or_else(|| tr("Could not complete sign-in"));
                Err(line)
            }
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |app, cx| {
                app.ext.busy = None;
                app.ext.status = Some(match res {
                    Ok(msg) => (true, msg),
                    Err(e) => (false, e),
                });
                app.last_config.clear();
                app.ext_refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn install_market_mcp(&mut self, item: MarketItem, cx: &mut Context<Self>) {
        if self.ext.busy.is_some() {
            return;
        }
        let title = item.title.clone();
        self.ext.busy = Some(item.id.clone());
        self.ext.status = Some((true, crate::tf!("Installing {name}…", name = title)));
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let (name, spec) = resolve_mcp_install(&item)?;
            let is_http = matches!(spec, McpInstallSpec::Http(_));
            let args = mcp_add_args(&name, spec);
            run_cli(args)?;
            Ok::<_, String>((name, is_http))
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |app, cx| {
                app.ext.busy = None;
                app.last_config.clear();
                app.ext_refresh(cx);
                match res {
                    Ok((name, true)) => {
                        app.start_mcp_login(name, cx);
                    }
                    Ok((name, false)) => {
                        app.ext.status = Some((true, crate::tf!("{name} installed", name = name)));
                        cx.notify();
                    }
                    Err(e) => {
                        app.ext.status = Some((false, e));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn quick_install_entry(&mut self, idx: usize, raw: String, cx: &mut Context<Self>) {
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() || self.ext.busy.is_some() {
            return;
        }
        if idx == 1 {
            self.ext.quick_install.update(cx, |i, cx| i.clear(cx));
            self.install_market_skill(trimmed, cx);
            return;
        }
        // MCP quick-install: supports HTTP(S) URL, stdio command, @scope/pkg, or github.com/owner/repo
        let (mut name, spec) = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            let Some(url) = trimmed.split_whitespace().next().and_then(clean_http_url) else {
                self.ext.status = Some((false, tr("Enter a valid http:// or https:// MCP URL.")));
                cx.notify();
                return;
            };
            if let Some((_, rest)) = url.split_once("github.com/") {
                let repo = rest.trim_end_matches('/').trim_end_matches(".git");
                let slug_name = repo.rsplit('/').next().map(slug).filter(|s| !s.is_empty()).unwrap_or_else(|| "mcpserver".into());
                (slug_name, McpInstallSpec::Stdio("npx".into(), vec!["-y".into(), format!("github:{repo}")]))
            } else {
                let host = url
                    .strip_prefix("https://")
                    .or_else(|| url.strip_prefix("http://"))
                    .unwrap_or(&url)
                    .split(['/', '?', '#', ':'])
                    .next()
                    .unwrap_or("mcp")
                    .split('.')
                    .find(|p| !p.is_empty() && !matches!(*p, "mcp" | "api" | "www"))
                    .unwrap_or("mcp");
                let slug_name = slug(host);
                (if slug_name.is_empty() { "mcpserver".into() } else { slug_name }, McpInstallSpec::Http(url))
            }
        } else if let Some(rest) = trimmed.strip_prefix("github.com/") {
            let repo = rest.split_whitespace().next().unwrap_or("").trim_end_matches('/').trim_end_matches(".git");
            if repo.is_empty() {
                self.ext.status = Some((false, tr("Enter a valid GitHub repository path.")));
                cx.notify();
                return;
            }
            let slug_name = repo.rsplit('/').next().map(slug).filter(|s| !s.is_empty()).unwrap_or_else(|| "mcpserver".into());
            (slug_name, McpInstallSpec::Stdio("npx".into(), vec!["-y".into(), format!("github:{repo}")]))
        } else if trimmed.contains(char::is_whitespace) {
            let mut parts = trimmed.split_whitespace().map(str::to_string);
            let cmd = parts.next().unwrap_or_default();
            let args: Vec<String> = parts.collect();
            let raw_name = args.iter().rev().find(|a| !a.starts_with('-')).map(|s| s.as_str()).unwrap_or(&cmd);
            let slug_name = slug(raw_name.rsplit('/').next().unwrap_or(raw_name));
            (slug_name, McpInstallSpec::Stdio(cmd, args))
        } else {
            // Bare npm package or @scope/pkg
            let slug_name = slug(trimmed.rsplit('/').next().unwrap_or(&trimmed));
            (slug_name, McpInstallSpec::Stdio("npx".into(), vec!["-y".into(), trimmed.clone()]))
        };
        if name.len() > 40 {
            name.truncate(40);
            name = name.trim_end_matches('-').to_string();
        }
        if name.is_empty() {
            name = "mcpserver".into();
        }
        let is_http = matches!(spec, McpInstallSpec::Http(_));
        let args = mcp_add_args(&name, spec);
        self.ext.quick_install.update(cx, |i, cx| i.clear(cx));
        if is_http {
            self.ext_add_and_login(name.clone(), name, args, cx);
        } else {
            self.ext_run(name, args, "Server added", cx);
        }
    }

    /// Searches the registry once the typing rests.
    fn search_servers(&mut self, cx: &mut Context<Self>) {
        if self.ext.tab != Tab::Servers {
            return;
        }
        let q = self.ext.search.read(cx).text().trim().to_string();
        if q == self.ext.asked {
            return;
        }
        self.ext.asked = q.clone();
        self.ext.market[0].clear();
        self.ext.cursor = None;
        self.ext.failed[0] = false;
        self.ext.loading[0] = !q.is_empty();
        self.ext.search_wait = (!q.is_empty()).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(350)).await;
                let _ = this.update(cx, |app, cx| {
                    app.ext.loading[0] = false;
                    app.load_servers(cx);
                });
            })
        });
    }

    /// The first page of the search, or the next one.
    fn load_servers(&mut self, cx: &mut Context<Self>) {
        let asked = self.ext.asked.clone();
        if self.ext.loading[0] || asked.is_empty() {
            return;
        }
        self.ext.loading[0] = true;
        self.ext.failed[0] = false;
        let mut url = format!("{REGISTRY}?limit=30&version=latest&search={}", url_encode_query(&asked));
        if let Some(c) = &self.ext.cursor {
            url.push_str(&format!("&cursor={}", url_encode_query(c)));
        }
        let task = cx.background_executor().spawn(async move { curl_json(&url, 12).as_ref().and_then(parse_registry) });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |a, cx| {
                // The user typed on, and that search has its own answer coming.
                if a.ext.asked != asked {
                    return;
                }
                a.ext.loading[0] = false;
                a.ext.failed[0] = found.is_none();
                if let Some((items, next)) = found {
                    a.ext.cursor = next;
                    let new: Vec<_> = items.into_iter().filter(|i| !a.ext.market[0].iter().any(|x| x.id == i.id)).collect();
                    a.fetch_avatars(new.iter().filter(|i| i.avatar_path.is_none()).map(|i| i.avatar_url.clone()).collect(), cx);
                    a.ext.market[0].extend(new);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn fetch_avatars(&mut self, urls: Vec<String>, cx: &mut Context<Self>) {
        let mut to_fetch = Vec::new();
        for url in urls {
            if url.is_empty() || self.ext.avatar_inflight.contains(&url) {
                continue;
            }
            let path = avatar_cache_path(&url);
            if path.is_file() {
                continue;
            }
            self.ext.avatar_inflight.insert(url.clone());
            to_fetch.push((url, path));
            if to_fetch.len() >= 24 {
                break;
            }
        }
        if to_fetch.is_empty() {
            return;
        }
        let attempted: Vec<String> = to_fetch.iter().map(|(u, _)| u.clone()).collect();
        let dir = avatars_dir();
        let task = cx.background_executor().spawn(async move {
            let _ = std::fs::create_dir_all(&dir);
            let queue = std::sync::Arc::new(std::sync::Mutex::new(to_fetch));
            let done = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let workers = 6usize;
            let mut handles = Vec::with_capacity(workers);
            for _ in 0..workers {
                let q = queue.clone();
                let d = done.clone();
                handles.push(std::thread::spawn(move || {
                    loop {
                        let next = { q.lock().ok().and_then(|mut v| v.pop()) };
                        let Some((url, path)) = next else { break };
                        let tmp = path.with_extension("part");
                        let ok = engine::silent_cmd("curl")
                            .args(["-q", "-fsSL", "--max-time", "3", "--max-filesize", "512000", "-o"])
                            .arg(&tmp)
                            .arg(&url)
                            .stdin(Stdio::null())
                            .stderr(Stdio::null())
                            .status()
                            .is_ok_and(|s| s.success());
                        if ok && tmp.is_file() && std::fs::rename(&tmp, &path).is_ok() {
                            if let Ok(mut out) = d.lock() {
                                out.push((url, path));
                            }
                        } else {
                            let _ = std::fs::remove_file(&tmp);
                        }
                    }
                }));
            }
            for h in handles {
                let _ = h.join();
            }
            let finished = done.lock().map(|v| v.clone()).unwrap_or_default();
            (attempted, finished)
        });
        cx.spawn(async move |this, cx| {
            let (attempted, done) = task.await;
            let _ = this.update(cx, |app, cx| {
                for url in attempted {
                    app.ext.avatar_inflight.remove(&url);
                }
                for (url, path) in done {
                    for list in &mut app.ext.market {
                        for item in list.iter_mut() {
                            if item.avatar_url == url {
                                item.avatar_path = Some(path.clone());
                            }
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_market(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx == 0 {
            return self.load_servers(cx);
        }
        if self.ext.loading[idx] {
            return;
        }
        self.ext.loading[idx] = true;
        self.ext.failed[idx] = false;
        let page = self.ext.pages[idx] + 1;
        let task = cx.background_executor().spawn(async move {
            let url = format!("https://lobehub.com/skills?page={page}");
            let result = engine::silent_cmd("curl")
                .args(["-q", "-fsSL", "--max-time", "12", "--max-filesize", "6000000", "-A", "Mozilla/5.0", &url])
                .output()
                .ok()
                .filter(|r| r.status.success())?;
            let html = String::from_utf8(result.stdout).ok()?;
            Some(parse_skill_items(&html))
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            let _ = this.update(cx, |a, cx| {
                a.ext.loading[idx] = false;
                let before = a.ext.market[idx].len();
                let mut avatars = Vec::new();
                a.ext.failed[idx] = results.is_none();
                for item in results.unwrap_or_default() {
                    if !a.ext.market[idx].iter().any(|x| x.id == item.id) {
                        if !item.avatar_url.is_empty() && item.avatar_path.is_none() {
                            avatars.push(item.avatar_url.clone());
                        }
                        a.ext.market[idx].push(item);
                    }
                }
                if a.ext.market[idx].len() > before {
                    a.ext.pages[idx] = page;
                    a.fetch_avatars(avatars, cx);
                } else if a.ext.pages[idx] == 0 {
                    a.ext.failed[idx] = true;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn install_starter(&mut self, name: String, detail: String, cx: &mut Context<Self>) {
        let dir = config::skills_dir().join(&name);
        let result = std::fs::create_dir_all(config::skills_dir())
            .and_then(|_| std::fs::create_dir_all(&dir))
            .and_then(|_| std::fs::write(dir.join("SKILL.md"), format!("---\nname: {name}\ndescription: {detail}\n---\n\n{detail}\n")));
        self.ext.status = Some(match result {
            Ok(()) => (true, tr("Skill installed")),
            Err(e) => (false, e.to_string()),
        });
        self.ext_refresh(cx);
        cx.notify();
    }

    fn install_market_skill(&mut self, url: String, cx: &mut Context<Self>) {
        if url.is_empty() || self.ext.busy.is_some() {
            return;
        }
        self.ext.busy = Some("skill-import".into());
        self.ext.status = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move { import_skill(&url) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |app, cx| {
                app.ext.busy = None;
                app.ext.status = Some(match res {
                    Ok(name) => {
                        app.ext.repo.update(cx, |r, cx| r.clear(cx));
                        (true, crate::tf!("Skill {name} added", name = name))
                    }
                    Err(e) => (false, e),
                });
                app.ext_refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn start_telegram(&mut self, cx: &mut Context<Self>) {
        let token = self.ext.tg_token.read(cx).text().trim().to_string();
        let owner = self.ext.tg_owner.read(cx).text().trim().to_string();
        let models = if self.ext.tg_all_models {
            String::new()
        } else {
            self.ext.tg_models.read(cx).text().trim().to_string()
        };
        if !token.contains(':') {
            self.ext.tg_status = Some((false, tr("Enter a valid bot token from @BotFather")));
            cx.notify();
            return;
        }
        if owner.parse::<i64>().unwrap_or(0) <= 0 {
            self.ext.tg_status = Some((false, tr("Enter your numeric Telegram user ID")));
            cx.notify();
            return;
        }
        let _ = crate::db::set_pref("telegram_owner", serde_json::json!(owner));
        let _ = crate::db::set_pref("telegram_models", serde_json::json!(models));
        let _ = crate::db::set_pref("telegram_allow_all", serde_json::json!(self.ext.tg_allow_all));
        save_telegram_config(&token, &owner, &models, self.ext.tg_allow_all, self.ext.tg_all_models, true);
        match spawn_telegram_process(&token, &owner, &models, self.ext.tg_allow_all) {
            Ok(()) => {
                self.ext.tg_status = Some((true, tr("Telegram bot is running in the background")));
            }
            Err(e) => {
                self.ext.tg_status = Some((false, e));
            }
        }
        cx.notify();
    }

    fn stop_telegram(&mut self, cx: &mut Context<Self>) {
        let token = self.ext.tg_token.read(cx).text().trim().to_string();
        let owner = self.ext.tg_owner.read(cx).text().trim().to_string();
        let models = self.ext.tg_models.read(cx).text().trim().to_string();
        save_telegram_config(&token, &owner, &models, self.ext.tg_allow_all, self.ext.tg_all_models, false);
        if stop_telegram_process() {
            self.ext.tg_status = Some((true, tr("Telegram bot stopped")));
            cx.notify();
        }
    }

    fn ext_text_button(&self, id: impl Into<gpui::ElementId>, label: String, strong: bool, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = *Theme::get(cx);
        div()
            .id(id)
            .flex_none()
            .px(px(8.))
            .py(px(4.))
            .rounded_full()
            .cursor_pointer()
            .text_size(px(12.5))
            .text_color(if strong { t.text } else { t.muted })
            .hover(|s| s.bg(t.hover).text_color(t.text))
            .child(label)
    }

    fn ext_title(&self, label: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        div().pt(px(20.)).pb(px(8.)).text_size(px(12.)).font_weight(gpui::FontWeight::MEDIUM).text_color(t.faint).child(tr(label)).into_any_element()
    }

    fn ext_row(&self, lead: AnyElement, title: String, sub: Option<String>, action: AnyElement, wide: bool, cx: &mut Context<Self>) -> gpui::Div {
        let t = *Theme::get(cx);
        div()
            .min_h(px(40.))
            .py(px(4.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .when(!wide, |d| d.w(relative(0.5)))
            .when(wide, |d| d.w_full())
            .child(lead)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(13.5)).text_color(t.text).truncate().child(title))
                    .children(sub.map(|s| div().text_size(px(12.)).text_color(t.muted).truncate().child(s))),
            )
            .child(action)
    }

    fn ext_search_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        div()
            .h(px(36.))
            .mb(px(12.))
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded_full()
            .bg(t.field)
            .child(icon("search", 14., t.faint))
            .child(div().flex_1().min_w_0().text_size(px(13.)).child(self.ext.search.clone()))
            .into_any_element()
    }

    fn avatar_box(&self, item: &MarketItem, size: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        if let Some(path) = &item.avatar_path {
            return gpui::img(path.clone())
                .size(px(size))
                .flex_none()
                .rounded(px((size * 0.28).round()))
                .object_fit(gpui::ObjectFit::Cover)
                .into_any_element();
        }
        let plate = div().size(px(size)).flex_none().rounded(px((size * 0.28).round())).bg(t.selected).flex().items_center().justify_center();
        if let Some(name) = item.brand {
            return plate.child(icon(&format!("brands/{name}"), (size * 0.52).round(), t.text)).into_any_element();
        }
        plate
            .text_size(px((size * 0.34).round()))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(t.soft)
            .child(initials(&item.title))
            .into_any_element()
    }

    fn telegram_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let running = telegram_running();
        div()
            .mb(px(12.))
            .p(px(18.))
            .rounded(px(20.))
            .bg(t.hover)
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(14.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(t.text).child(tr(if running { "Telegram Bot" } else { "Telegram Bot Setup" })))
                    .child(div().text_size(px(12.5)).text_color(if running { t.soft } else { t.muted }).child(tr(if running { "Running" } else { "Stopped" }))),
            )
            .child(div().text_size(px(12.5)).text_color(t.muted).child(tr("Create a bot with @BotFather, then enter your token and numeric Telegram user ID (from @userinfobot).")))
            .child(div().flex().flex_col().gap(px(4.)).child(div().text_size(px(12.)).text_color(t.muted).child(tr("Bot token"))).child(field(&self.ext.tg_token, cx)))
            .child(div().flex().flex_col().gap(px(4.)).child(div().text_size(px(12.)).text_color(t.muted).child(tr("Your Telegram user ID"))).child(field(&self.ext.tg_owner, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(13.)).text_color(t.text).child(tr("Allow all models")))
                    .child(crate::ui::toggle("tg-all-models", self.ext.tg_all_models, cx).on_click(cx.listener(|this, _, _, cx| {
                        this.ext.tg_all_models = !this.ext.tg_all_models;
                        cx.notify();
                    }))),
            )
            .when(!self.ext.tg_all_models, |d| {
                d.child(div().flex().flex_col().gap(px(4.)).child(div().text_size(px(12.)).text_color(t.muted).child(tr("Allowed models"))).child(field(&self.ext.tg_models, cx)))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(13.)).text_color(t.text).child(tr("Allow all tool actions")))
                    .child(crate::ui::toggle("tg-allow-all", self.ext.tg_allow_all, cx).on_click(cx.listener(|this, _, _, cx| {
                        this.ext.tg_allow_all = !this.ext.tg_allow_all;
                        cx.notify();
                    }))),
            )
            .children(self.ext.tg_status.as_ref().map(|(ok, msg)| {
                div().text_size(px(12.)).text_color(if *ok { t.soft } else { t.danger }).child(msg.clone())
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(button("tg-start", tr(if running { "Restart bot" } else { "Start bot" }), true, cx).on_click(cx.listener(|this, _, _, cx| this.start_telegram(cx))))
                    .when(running, |d| {
                        d.child(button("tg-stop", tr("Stop"), false, cx).on_click(cx.listener(|this, _, _, cx| this.stop_telegram(cx))))
                    })
                    .child(self.ext_text_button("tg-hide", tr("Close"), false, cx).on_click(cx.listener(|this, _, _, cx| {
                        this.ext.tg_open = false;
                        cx.notify();
                    }))),
            )
            .into_any_element()
    }

    fn page_connectors(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *Theme::get(cx);
        let q = self.ext.search.read(cx).text().trim().to_lowercase();
        let mut out = vec![self.ext_search_bar(cx)];
        if q.is_empty() || "telegram".contains(&q) {
            let tg_running = telegram_running();
            let tg_action: AnyElement = if tg_running {
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().text_size(px(12.5)).text_color(t.soft).child(tr("Running")))
                    .child(
                        self.ext_text_button("telegram-setup", tr(if self.ext.tg_open { "Hide" } else { "Manage" }), false, cx)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ext.tg_open = !this.ext.tg_open;
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            } else {
                self.ext_text_button("telegram-setup", tr(if self.ext.tg_open { "Hide" } else { "Set up" }), true, cx)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ext.tg_open = !this.ext.tg_open;
                        cx.notify();
                    }))
                    .into_any_element()
            };
            out.push(
                self.ext_row(
                    icon("brands/telegram", 18., t.soft).into_any_element(),
                    "Telegram".into(),
                    Some(if tg_running { tr("Bot running in background") } else { tr("Private bot · set up right here") }),
                    tg_action,
                    true,
                    cx,
                )
                .into_any_element(),
            );
            if self.ext.tg_open {
                out.push(self.telegram_panel(cx));
            }
        }
        let mut shown = 0;
        let all: Vec<&Conn> = CONNECTORS.iter().chain(std::iter::once(&SPOTIFY)).collect();
        for cat in CATS {
            let items: Vec<&&Conn> = all.iter().filter(|c| !c.url.is_empty() && c.cat == cat && (q.is_empty() || c.name.to_lowercase().contains(&q))).collect();
            if items.is_empty() {
                continue;
            }
            out.push(self.ext_title(cat, cx));
            let mut grid = div().flex().flex_wrap();
            for c in items {
                shown += 1;
                let lead: AnyElement = if c.icon.is_empty() { div().size(px(20.)).flex_none().into_any_element() } else { icon(&format!("brands/{}", c.icon), 20., t.soft).into_any_element() };
                let sl = slug(c.name);
                let server = self.ext.servers.iter().find(|s| s.name == sl);
                let busy = self.ext.busy.as_deref() == Some(c.name) || self.ext.busy.as_deref() == Some(sl.as_str());
                let mut detail: Option<String> = None;
                let action: AnyElement = if busy {
                    div().text_size(px(12.5)).text_color(t.muted).child(tr("Connecting")).into_any_element()
                } else if let Some(srv) = server {
                    if server_is_connected(srv) {
                        div().text_size(px(12.5)).text_color(t.soft).child(tr("Connected")).into_any_element()
                    } else {
                        detail = Some(tr("Sign in required"));
                        let s2 = sl.clone();
                        self.ext_text_button(SharedString::from(format!("conn-login-{sl}")), tr("Connect"), true, cx)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.start_mcp_login(s2.clone(), cx);
                            }))
                            .into_any_element()
                    }
                } else {
                    let (name, url) = (c.name, c.url);
                    let sl_btn = sl.clone();
                    self.ext_text_button(SharedString::from(format!("conn-{sl}")), tr("Connect"), true, cx)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.ext_add_and_login(
                                name.to_string(),
                                sl_btn.clone(),
                                vec!["mcp".into(), "add".into(), "--global".into(), "--no-login".into(), sl_btn.clone(), url.into()],
                                cx,
                            );
                        }))
                        .into_any_element()
                };
                grid = grid.child(self.ext_row(lead, c.name.to_string(), detail, action, false, cx));
            }
            out.push(grid.into_any_element());
        }
        if shown == 0 && !"telegram".contains(&q) {
            out.push(div().pt(px(16.)).text_size(px(13.)).text_color(t.muted).child(tr("Nothing matches")).into_any_element());
        }
        out
    }

    fn preview_panel(&self, idx: usize, item: &MarketItem, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let installed = if item.is_mcp {
            let sl = server_name(item);
            self.ext.servers.iter().any(|s| s.name == sl || s.name == item.id)
        } else {
            self.ext.skills.iter().any(|sk| sk.path.ends_with(&item.id))
        };
        let gh = item.github_url.clone();
        let id = item.id.clone();
        let detail = item.description.clone();
        let is_starter = item.starter;
        let is_mcp = item.is_mcp;
        let installing = self.ext.busy.as_deref() == Some(item.id.as_str());
        let install_btn: AnyElement = if installed {
            div().px(px(12.)).py(px(6.)).rounded_full().bg(t.field).text_size(px(12.5)).text_color(t.muted).child(tr("Installed")).into_any_element()
        } else if installing {
            div().px(px(12.)).py(px(6.)).rounded_full().bg(t.field).text_size(px(12.5)).text_color(t.muted).child(tr("Installing...")).into_any_element()
        } else if is_starter {
            button("prev-install-starter", tr("Install"), true, cx)
                .on_click(cx.listener(move |this, _, _, cx| this.install_starter(id.clone(), detail.clone(), cx)))
                .into_any_element()
        } else if !is_mcp && gh.starts_with("https://github.com/") {
            let repo_url = gh.clone();
            button("prev-install-skill", tr("Install"), true, cx)
                .on_click(cx.listener(move |this, _, _, cx| this.install_market_skill(repo_url.clone(), cx)))
                .into_any_element()
        } else {
            let mcp_item = item.clone();
            button("prev-install-mcp", tr("Install"), true, cx)
                .on_click(cx.listener(move |this, _, _, cx| this.install_market_mcp(mcp_item.clone(), cx)))
                .into_any_element()
        };

        div()
            .mb(px(14.))
            .p(px(18.))
            .rounded(px(20.))
            .bg(t.hover)
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(14.))
                    .child(self.avatar_box(item, 48., cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(div().text_size(px(16.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(t.text).truncate().child(item.title.clone()))
                                    .when(item.featured, |d| {
                                        d.child(div().px(px(7.)).py(px(2.)).rounded_full().bg(t.field).text_size(px(11.)).text_color(t.text).child(tr("Featured")))
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .text_size(px(12.5))
                                    .text_color(t.muted)
                                    .child(item.author.clone())
                                    .when(!item.rating.is_empty(), |d| d.child(format!("★ {}", item.rating)))
                                    .when(!item.stars.is_empty(), |d| d.child(format!("· {} stars", item.stars)))
                                    .when(!item.category.is_empty(), |d| d.child(format!("· {}", item.category))),
                            ),
                    )
                    .child(
                        div()
                            .id("prev-close")
                            .size(px(28.))
                            .rounded_full()
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(t.selected))
                            .child(icon("close", 14., t.muted))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ext.selected[idx] = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(div().text_size(px(13.5)).line_height(px(20.)).text_color(t.soft).child(item.description.clone()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when(!gh.is_empty(), |d| {
                                let g = gh.clone();
                                d.child(
                                    button("prev-github", tr("GitHub"), false, cx)
                                        .on_click(move |_, _, cx| cx.open_url(&g)),
                                )
                            }),
                    )
                    .child(install_btn),
            )
            .into_any_element()
    }

    fn market_card(&self, idx: usize, item: &MarketItem, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let id_sel = item.id.clone();
        let selected = self.ext.selected[idx].as_deref() == Some(item.id.as_str());
        let installed = if item.is_mcp {
            let sl = server_name(item);
            self.ext.servers.iter().any(|s| s.name == sl || s.name == item.id)
        } else {
            self.ext.skills.iter().any(|sk| sk.path.ends_with(&item.id))
        };
        let installing = self.ext.busy.as_deref() == Some(item.id.as_str());
        let desc = if item.description.chars().count() > 118 {
            item.description.chars().take(118).collect::<String>() + "…"
        } else {
            item.description.clone()
        };
        let gh = item.github_url.clone();
        let meta = match (item.author.is_empty(), item.rating.is_empty()) {
            (false, false) => format!("{} · ★ {}", item.author, item.rating),
            (false, true) => item.author.clone(),
            (true, false) => format!("★ {}", item.rating),
            (true, true) => String::new(),
        };
        let card_item = item.clone();
        let card_action: AnyElement = if installed {
            div().text_size(px(12.)).text_color(t.muted).child(tr("Installed")).into_any_element()
        } else if installing {
            div().text_size(px(12.)).text_color(t.muted).child(tr("Installing...")).into_any_element()
        } else {
            self.ext_text_button(SharedString::from(format!("mkt-inst-{idx}-{}", item.id)), tr("Install"), true, cx)
                .bg(t.field)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if card_item.starter {
                        this.install_starter(card_item.id.clone(), card_item.description.clone(), cx);
                    } else if !card_item.is_mcp && card_item.github_url.starts_with("https://github.com/") {
                        this.install_market_skill(card_item.github_url.clone(), cx);
                    } else if card_item.is_mcp {
                        this.install_market_mcp(card_item.clone(), cx);
                    } else if !card_item.page_url.is_empty() {
                        cx.open_url(&card_item.page_url);
                    }
                }))
                .into_any_element()
        };

        div()
            .w(relative(0.5))
            .p(px(5.))
            .child(
                div()
                    .id(SharedString::from(format!("mkt-c-{idx}-{}", item.id)))
                    .h_full()
                    .min_h(px(138.))
                    .p(px(15.))
                    .rounded(px(18.))
                    .bg(if selected { t.selected } else { t.hover })
                    .hover(|s| s.bg(t.selected))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ext.selected[idx] = Some(id_sel.clone());
                        cx.notify();
                    }))
                    .flex()
                    .flex_col()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(11.))
                            .child(self.avatar_box(item, 38., cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(div().min_w_0().truncate().text_size(px(13.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(t.text).child(item.title.clone()))
                                            .when(item.featured, |d| {
                                                d.child(div().flex_none().px(px(6.)).py(px(1.)).rounded_full().bg(t.field).text_size(px(10.5)).text_color(t.soft).child(tr("Featured")))
                                            })
                                            .when(installed, |d| {
                                                d.child(div().flex_none().px(px(6.)).py(px(1.)).rounded_full().bg(t.field).text_size(px(10.5)).text_color(t.muted).child(tr("Installed")))
                                            }),
                                    )
                                    .child(div().text_size(px(12.)).text_color(t.muted).truncate().child(meta)),
                            )
                            .when(!gh.is_empty(), |d| {
                                let g = gh.clone();
                                d.child(
                                    div()
                                        .id(SharedString::from(format!("mkt-gh-{idx}-{}", item.id)))
                                        .size(px(26.))
                                        .flex_none()
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .hover(|s| s.bg(t.field))
                                        .child(icon("brands/github", 14., t.muted))
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            cx.open_url(&g);
                                        }),
                                )
                            }),
                    )
                    .child(div().text_size(px(12.5)).line_height(px(17.5)).text_color(t.soft).child(desc))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(card_action)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .text_size(px(11.5))
                                    .text_color(t.faint)
                                    .when(!item.installs.is_empty(), |d| d.child(item.installs.clone()))
                                    .when(!item.stars.is_empty(), |d| d.child(format!("★ {}", item.stars))),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn market_section(&self, idx: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *Theme::get(cx);
        let q = self.ext.search.read(cx).text().trim().to_lowercase();
        let active_tag = self.ext.tag[idx].clone();
        let mut all_items: Vec<MarketItem> = if idx == 1 { starter_market_items() } else { known_servers() };
        all_items.extend(self.ext.market[idx].iter().cloned());

        let mut tags: Vec<String> = if idx == 0 { vec!["All".into()] } else { vec!["All".into(), "Featured".into(), "Top rated".into()] };
        for it in &all_items {
            if !it.category.is_empty() && !tags.contains(&it.category) && tags.len() < 11 {
                tags.push(it.category.clone());
            }
        }

        let mut out = vec![];
        // Quick-install input bar (GitHub / npm / MCP URL)
        out.push(
            div()
                .pb(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().child(field(&self.ext.quick_install, cx)))
                .child(button(SharedString::from(format!("mkt-quick-inst-{idx}")), tr("Quick install"), true, cx).on_click(cx.listener(move |this, _, _, cx| {
                    let raw = this.ext.quick_install.read(cx).text().trim().to_string();
                    this.quick_install_entry(idx, raw, cx);
                })))
                .into_any_element(),
        );

        out.push(self.ext_title("Marketplace", cx));
        let tag_row = div()
            .pb(px(10.))
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .children(tags.into_iter().enumerate().map(|(ti, tag)| {
                let is_on = active_tag == tag;
                let tg = tag.clone();
                div()
                    .id(SharedString::from(format!("mkt-tag-{idx}-{ti}")))
                    .h(px(28.))
                    .px(px(12.))
                    .rounded_full()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .bg(if is_on { t.accent } else { t.hover })
                    .text_color(if is_on { t.on_accent } else { t.soft })
                    .hover(|s| if is_on { s } else { s.bg(t.selected).text_color(t.text) })
                    .child(tr(&tag))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ext.tag[idx] = tg.clone();
                        cx.notify();
                    }))
            }));
        out.push(tag_row.into_any_element());

        if let Some(sel_id) = &self.ext.selected[idx]
            && let Some(sel) = all_items.iter().find(|it| &it.id == sel_id)
        {
            out.push(self.preview_panel(idx, sel, cx));
        }

        let mut filtered: Vec<&MarketItem> = all_items
            .iter()
            .filter(|it| {
                let matches_tag = match active_tag.as_str() {
                    "All" => true,
                    "Featured" => it.featured,
                    "Top rated" => it.rating_val >= 4.0 || it.starter,
                    other => it.category.eq_ignore_ascii_case(other),
                };
                if !matches_tag {
                    return false;
                }
                q.is_empty()
                    || it.title.to_lowercase().contains(&q)
                    || it.author.to_lowercase().contains(&q)
                    || it.description.to_lowercase().contains(&q)
                    || it.category.to_lowercase().contains(&q)
                    || it.id.to_lowercase().contains(&q)
            })
            .collect();
        if active_tag == "Top rated" {
            filtered.sort_by(|a, b| b.rating_val.partial_cmp(&a.rating_val).unwrap_or(std::cmp::Ordering::Equal));
        }

        let (is_loading, failed) = (self.ext.loading[idx], self.ext.failed[idx]);
        if filtered.is_empty() && !is_loading && !failed {
            out.push(div().py(px(14.)).text_size(px(13.)).text_color(t.muted).child(tr("Nothing matches")).into_any_element());
        } else {
            let cards: Vec<AnyElement> = filtered.into_iter().take(120).map(|it| self.market_card(idx, it, cx)).collect();
            out.push(div().mx(px(-5.)).flex().flex_wrap().children(cards).into_any_element());
        }

        let line = div().pt(px(12.)).flex().items_center().justify_center().gap(px(10.)).text_size(px(12.5)).text_color(t.muted);
        let again = |label: &str, cx: &mut Context<Self>| button(SharedString::from(format!("mkt-more-{idx}")), tr(label), false, cx).on_click(cx.listener(move |this, _, _, cx| this.load_market(idx, cx)));
        if is_loading {
            out.push(line.child(crate::ui::spinner(SharedString::from(format!("mkt-spin-{idx}")), 13., t.muted)).child(tr("Loading")).into_any_element());
        } else if failed {
            out.push(line.child(tr("This list didn't load.")).child(again("Retry", cx)).into_any_element());
        } else if if idx == 0 { self.ext.cursor.is_some() } else { self.ext.pages[idx] > 0 } {
            out.push(line.child(again("Load more", cx)).into_any_element());
        }
        out
    }

    fn subtab_bar(&self, idx: usize, installed_label: &str, count: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let active = self.ext.subtab[idx];
        let tabs = [(0usize, tr("Marketplace")), (1usize, format!("{} ({count})", tr(installed_label)))];
        div()
            .pb(px(12.))
            .flex()
            .items_center()
            .gap(px(6.))
            .children(tabs.into_iter().map(|(i, label)| {
                let on = active == i;
                div()
                    .id(SharedString::from(format!("ext-subtab-{idx}-{i}")))
                    .h(px(32.))
                    .px(px(14.))
                    .rounded_full()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .text_size(px(13.))
                    .font_weight(if on { gpui::FontWeight::MEDIUM } else { gpui::FontWeight::NORMAL })
                    .bg(if on { t.selected } else { gpui::transparent_black() })
                    .text_color(if on { t.text } else { t.muted })
                    .hover(|s| if on { s } else { s.bg(t.hover).text_color(t.text) })
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ext.subtab[idx] = i;
                        cx.notify();
                    }))
            }))
            .into_any_element()
    }

    fn page_servers(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *Theme::get(cx);
        let mut out = vec![
            self.subtab_bar(0, "Installed", self.ext.servers.len(), cx),
            self.ext_search_bar(cx),
        ];
        if self.ext.subtab[0] == 0 {
            out.extend(self.market_section(0, cx));
            return out;
        }
        if self.ext.servers.is_empty() {
            out.push(div().p(px(14.)).rounded(px(16.)).bg(t.hover).text_size(px(13.)).text_color(t.muted).child(tr("No MCP servers configured yet")).into_any_element());
        } else {
            let mut list = div().flex().flex_col().gap(px(6.));
            for (i, s) in self.ext.servers.iter().enumerate() {
                let (name, flag) = (s.name.clone(), if s.source == "project" { "--project" } else { "--global" });
                let busy = self.ext.busy.as_deref() == Some(s.name.as_str());
                let scope = if s.source == "project" { tr("Project") } else { tr("Global") };
                let detail = match s.tools {
                    Some(n) => format!("{} · {n} tools · {scope}", if s.status.is_empty() { tr("Ready") } else { s.status.clone() }),
                    None => format!("{} · {scope}", if s.status.is_empty() { tr("Idle") } else { s.status.clone() }),
                };
                let is_http = s.transport.eq_ignore_ascii_case("http") || s.transport.eq_ignore_ascii_case("sse");
                let n_login = name.clone();
                let n_check = name.clone();
                let action: AnyElement = if busy {
                    div().flex().items_center().gap(px(6.)).text_size(px(12.5)).text_color(t.muted).child(crate::ui::spinner(("srv-spin", i), 12., t.muted)).child(tr("Working")).into_any_element()
                } else {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .when(is_http, |d| {
                            d.child(self.ext_text_button(("srv-login", i), tr("Connect"), true, cx).on_click(cx.listener(move |this, _, _, cx| {
                                this.start_mcp_login(n_login.clone(), cx);
                            })))
                        })
                        .child(self.ext_text_button(("srv-chk", i), tr("Check"), false, cx).on_click(cx.listener(move |this, _, _, cx| this.check_server(n_check.clone(), cx))))
                        .child(self.ext_text_button(("srv-rm", i), tr("Remove"), false, cx).on_click(cx.listener(move |this, _, _, cx| {
                            this.ext_run(name.clone(), vec!["mcp".into(), "remove".into(), flag.into(), name.clone()], "Server removed", cx);
                        })))
                        .into_any_element()
                };
                list = list.child(
                    div()
                        .px(px(14.))
                        .py(px(11.))
                        .rounded(px(16.))
                        .bg(t.hover)
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(div().text_size(px(13.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(t.text).truncate().child(s.name.clone()))
                                        .child(div().px(px(7.)).py(px(1.)).rounded_full().bg(t.field).text_size(px(11.)).text_color(t.muted).child(s.transport.clone())),
                                )
                                .child(div().text_size(px(12.)).text_color(t.muted).truncate().child(detail)),
                        )
                        .child(action),
                );
            }
            out.push(list.into_any_element());
        }
        out.push(
            div()
                .pt(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().w(px(150.)).child(field(&self.ext.name, cx)))
                .child(div().flex_1().child(field(&self.ext.target, cx)))
                .child(button("srv-add", tr("Add"), true, cx).on_click(cx.listener(|this, _, _, cx| {
                    let name = this.ext.name.read(cx).text().trim().to_string();
                    let target = this.ext.target.read(cx).text().trim().to_string();
                    if name.is_empty() || target.is_empty() {
                        return;
                    }
                    let mut args: Vec<String> = vec!["mcp".into(), "add".into(), "--global".into(), "--no-login".into(), name.clone()];
                    if target.starts_with("http://") || target.starts_with("https://") {
                        args.push(target);
                    } else {
                        args.push("--".into());
                        args.extend(target.split_whitespace().map(str::to_string));
                    }
                    this.ext.name.update(cx, |i, cx| i.clear(cx));
                    this.ext.target.update(cx, |i, cx| i.clear(cx));
                    this.ext_run(name, args, "Server added", cx);
                })))
                .into_any_element(),
        );
        out
    }

    fn ext_skills(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *Theme::get(cx);
        let mut out = vec![
            self.subtab_bar(1, "Installed", self.ext.skills.len(), cx),
            self.ext_search_bar(cx),
        ];
        if self.ext.subtab[1] == 0 {
            out.extend(self.market_section(1, cx));
            return out;
        }
        if self.ext.skills.is_empty() {
            out.push(div().p(px(14.)).rounded(px(16.)).bg(t.hover).text_size(px(13.)).text_color(t.muted).child(tr("No skills installed yet")).into_any_element());
        } else {
            let mut list = div().flex().flex_col().gap(px(6.));
            for (i, sk) in self.ext.skills.iter().enumerate() {
                let mut desc = sk.description.clone();
                if desc.chars().count() > 120 {
                    desc = desc.chars().take(120).collect::<String>() + "…";
                }
                let (p1, p2) = (sk.path.clone(), sk.path.clone());
                let action = div()
                    .flex()
                    .gap(px(4.))
                    .child(self.ext_text_button(("sk-open", i), tr("Open"), false, cx).on_click(move |_, _, _| open_path(&p1.join("SKILL.md"))))
                    .child(self.ext_text_button(("sk-rm", i), tr("Remove"), false, cx).on_click(cx.listener(move |this, _, _, cx| {
                        this.ext.status = Some(match config::remove_skill(&p2) {
                            Ok(()) => (true, tr("Skill moved to ~/.vouy/trash")),
                            Err(e) => (false, tr(&e)),
                        });
                        this.ext_refresh(cx);
                        cx.notify();
                    })));
                list = list.child(
                    div()
                        .px(px(14.))
                        .py(px(11.))
                        .rounded(px(16.))
                        .bg(t.hover)
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(div().text_size(px(13.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(t.text).truncate().child(sk.name.clone()))
                                .child(div().text_size(px(12.)).text_color(t.muted).truncate().child(desc)),
                        )
                        .child(action),
                );
            }
            out.push(list.into_any_element());
        }
        let importing = self.ext.busy.as_deref() == Some("skill-import");
        out.push(
            div()
                .pt(px(16.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().child(field(&self.ext.repo, cx)))
                .child(button("import-skill", tr(if importing { "Importing" } else { "Import" }), true, cx).on_click(cx.listener(|this, _, _, cx| {
                    let url = this.ext.repo.read(cx).text().trim().to_string();
                    this.install_market_skill(url, cx);
                })))
                .into_any_element(),
        );
        out.push(
            div()
                .pt(px(10.))
                .flex()
                .gap(px(8.))
                .child(button("add-skill", tr("Add skill folder"), false, cx).on_click(cx.listener(|_, _, _, cx| {
                    let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(tr("Add skill").into()) });
                    cx.spawn(async move |this, cx| {
                        if let Ok(Ok(Some(paths))) = rx.await
                            && let Some(p) = paths.first().cloned()
                        {
                            let _ = this.update(cx, |app, cx| {
                                app.ext.status = Some(match config::add_skill(&p) {
                                    Ok(_) => (true, tr("Skill added")),
                                    Err(e) => (false, tr(&e)),
                                });
                                app.ext_refresh(cx);
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                })))
                .child(button("open-skills", tr("Open skills folder"), false, cx).on_click(|_, _, _| {
                    let _ = std::fs::create_dir_all(config::skills_dir());
                    config::reveal(&config::skills_dir());
                }))
                .into_any_element(),
        );
        out
    }

    fn rule_row(&self, id: &'static str, label: &str, path: PathBuf, cx: &mut Context<Self>) -> AnyElement {
        let exists = path.is_file();
        let shown = path.display().to_string().replacen(&dirs::home_dir().unwrap_or_default().display().to_string(), "~", 1);
        let p = path.clone();
        let action = self
            .ext_text_button(id, tr(if exists { "Open" } else { "Create" }), true, cx)
            .on_click(move |_, _, _| {
                if !p.is_file() {
                    if let Some(parent) = p.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let starter = if p.extension().is_some_and(|e| e == "json") { "{\n  \"hooks\": {}\n}\n" } else { "# Rules\n\n- \n" };
                    let _ = std::fs::write(&p, starter);
                }
                open_path(&p);
            })
            .into_any_element();
        self.ext_row(div().into_any_element(), tr(label), Some(shown), action, true, cx).into_any_element()
    }

    fn page_agents(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *Theme::get(cx);
        let mut out = vec![self.ext_title("Subagents", cx)];
        let agents = agent_list();
        if agents.is_empty() {
            out.push(div().py(px(10.)).text_size(px(13.)).text_color(t.muted).child(tr("No subagents yet")).into_any_element());
        }
        for (i, (name, desc, path)) in agents.into_iter().enumerate() {
            let p = path.clone();
            let action = self.ext_text_button(("ag-open", i), tr("Open"), false, cx).on_click(move |_, _, _| open_path(&p.join("profile.json"))).into_any_element();
            out.push(self.ext_row(div().into_any_element(), name, Some(desc), action, true, cx).into_any_element());
        }
        out.push(
            div()
                .pt(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().w(px(240.)).child(field(&self.ext.agent_name, cx)))
                .child(button("ag-new", tr("New subagent"), false, cx).on_click(cx.listener(|this, _, _, cx| {
                    let name = slug(this.ext.agent_name.read(cx).text());
                    if name.is_empty() {
                        return;
                    }
                    let dir = agents_dir().join(&name);
                    this.ext.status = Some(if dir.exists() {
                        (false, tr("Name already in use"))
                    } else {
                        let ok = std::fs::create_dir_all(&dir).is_ok()
                            && std::fs::write(dir.join("profile.json"), "{\n  \"description\": \"Describe what this agent is for\"\n}\n").is_ok()
                            && std::fs::write(dir.join("prompt.md"), "You are a focused assistant.\n").is_ok();
                        if ok {
                            this.ext.agent_name.update(cx, |i, cx| i.clear(cx));
                            open_path(&dir.join("prompt.md"));
                            (true, tr("Subagent created"))
                        } else {
                            (false, tr("Could not complete that"))
                        }
                    });
                    cx.notify();
                })))
                .into_any_element(),
        );
        out.push(self.ext_title("Rules", cx));
        out.push(self.rule_row("rule-global", "Global rules", config::dir().join("AGENTS.md"), cx));
        out.push(self.rule_row("rule-project", "Project rules", PathBuf::from(&self.cwd).join("AGENTS.md"), cx));
        out
    }

    fn page_plugins(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *Theme::get(cx);
        let note = |s: String| div().py(px(10.)).text_size(px(13.)).text_color(t.muted).child(s).into_any_element();
        let mut out = vec![];
        let list = match &self.ext.hooks {
            None => return vec![div().py(px(16.)).child(crate::ui::spinner("hooks-spin", 14., t.muted)).into_any_element()],
            Some(Err(e)) => return vec![note(e.clone())],
            Some(Ok(l)) => l.clone(),
        };
        out.push(div().pb(px(6.)).text_size(px(13.)).text_color(t.muted).child(tr("Hooks run your own commands when the agent reaches a step, like before a tool runs. The vouy CLI uses the same hooks.")).into_any_element());
        if !list.enabled {
            let action = self.ext_text_button("hooks-on", tr("Turn on"), true, cx).on_click(cx.listener(|this, _, _, cx| this.hooks_do(crate::hooks::turn_on, cx))).into_any_element();
            out.push(self.ext_row(div().into_any_element(), tr("Hooks are off"), Some(tr("No hook runs until you turn them on.")), action, true, cx).into_any_element());
        }
        if list.hooks.iter().any(|h| h.status == "waiting" || h.status == "changed") {
            let action = self.ext_text_button("hooks-trust", tr("Trust"), true, cx).on_click(cx.listener(|this, _, _, cx| this.hooks_do(crate::hooks::trust, cx))).into_any_element();
            out.push(self.ext_row(div().into_any_element(), tr("Some hooks wait for your trust"), Some(tr("Trust them only if you know what their commands do.")), action, true, cx).into_any_element());
        }
        out.push(self.ext_title("Hooks", cx));
        if list.hooks.is_empty() {
            out.push(note(tr("No hooks yet")));
        }
        for (i, h) in list.hooks.iter().enumerate() {
            let on = h.status != "disabled";
            let id = h.id.clone();
            let state = match h.status.as_str() {
                "trusted" => tr("Runs"),
                "waiting" => tr("Waits for trust"),
                "changed" => tr("Changed, trust it again"),
                _ => tr("Off"),
            };
            let title = if h.matcher.is_empty() { h.event.clone() } else { format!("{} · {}", h.event, h.matcher) };
            let action = div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().text_size(px(12.)).text_color(t.faint).child(state))
                .child(crate::ui::toggle(("hook", i), on, cx).on_click(cx.listener(move |this, _, _, cx| {
                    let id = id.clone();
                    this.hooks_do(move |cwd| crate::hooks::set_enabled(cwd, &id, !on), cx);
                })))
                .into_any_element();
            out.push(self.ext_row(div().into_any_element(), title, Some(h.command.clone()), action, true, cx).into_any_element());
        }
        for p in list.problems {
            out.push(div().py(px(4.)).text_size(px(12.5)).text_color(t.danger).child(p).into_any_element());
        }
        out.push(self.ext_title("Hook files", cx));
        out.push(self.rule_row("hooks-global", "Your hooks", config::dir().join("hooks.json"), cx));
        out.push(self.rule_row("hooks-project", "This project's hooks", PathBuf::from(&self.cwd).join(".vouy/hooks.json"), cx));
        out
    }

    pub fn render_extensions(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let tab = self.ext.tab;
        let body = match tab {
            Tab::Connectors => self.page_connectors(cx),
            Tab::Servers => self.page_servers(cx),
            Tab::Skills => self.ext_skills(cx),
            Tab::Agents => self.page_agents(cx),
            Tab::Plugins => self.page_plugins(cx),
        };
        let heading = match tab {
            Tab::Connectors => "Connectors",
            Tab::Servers => "MCP servers",
            Tab::Skills => "Skills",
            Tab::Agents => "Subagents and rules",
            Tab::Plugins => "Plugins",
        };
        let status = self.ext.status.clone();
        let content = crate::ui::appear(SharedString::from(format!("ext-{tab:?}")), div().flex().flex_col().children(body), 6.);
        div()
            .id("extensions")
            .flex_1()
            .overflow_y_scroll()
            .track_scroll(&self.ext.scroll)
            .on_scroll(cx.listener(move |this, _, _, cx| {
                let idx = match this.ext.tab {
                    Tab::Servers => Some(0),
                    Tab::Skills => Some(1),
                    _ => None,
                };
                if let Some(i) = idx && !this.ext.loading[i] && !this.ext.failed[i] && if i == 0 { this.ext.cursor.is_some() } else { this.ext.pages[i] > 0 } {
                    let max_y = this.ext.scroll.max_offset().y;
                    let cur_y = -this.ext.scroll.offset().y;
                    if max_y > px(0.) && cur_y >= max_y - px(240.) {
                        this.load_market(i, cx);
                    }
                }
            }))
            .child(
                div()
                    .w_full()
                    .max_w(px(780.))
                    .mx_auto()
                    .px(px(32.))
                    .pt(px(24.))
                    .pb(px(48.))
                    .flex()
                    .flex_col()
                    .child(div().pb(px(16.)).text_size(px(24.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(t.text).child(tr(heading)))
                    .children(status.map(|(ok, msg)| div().pb(px(10.)).text_size(px(12.5)).text_color(if ok { t.soft } else { t.danger }).child(msg)))
                    .child(content),
            )
            .into_any_element()
    }
}

fn discover_skill_dirs(root: &std::path::Path, depth: usize, out: &mut Vec<PathBuf>) {
    if root.join("SKILL.md").is_file() {
        out.push(root.to_path_buf());
        return;
    }
    if depth == 0 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(root) else { return };
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let fname = entry.file_name();
        let name = fname.to_string_lossy();
        if name.starts_with('.') || name == "node_modules" || name == "target" {
            continue;
        }
        discover_skill_dirs(&path, depth - 1, out);
    }
}

fn copy_dir_recursive(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let fname = entry.file_name();
        // A link in a downloaded skill could bring in any file of this computer.
        if fname == ".git" || entry.file_type()?.is_symlink() {
            continue;
        }
        let target = to.join(&fname);
        if entry.file_type()?.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn import_skill(input: &str) -> Result<String, String> {
    let mut url = input.trim().trim_end_matches('/').to_string();
    if !url.contains("://") && !url.starts_with("git@") {
        url = format!("https://{url}");
    }
    if !(url.starts_with("https://") || url.starts_with("git@")) {
        return Err(tr("Use an https or git address"));
    }
    let repo_name: String = url
        .rsplit('/')
        .next()
        .unwrap_or("skill")
        .trim_end_matches(".git")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if repo_name.is_empty() {
        return Err(tr("Use an https or git address"));
    }
    let skills_root = config::skills_dir();
    std::fs::create_dir_all(&skills_root).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let tmp = config::dir().join("cache").join(format!("skill-import-{}-{stamp}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    if let Some(parent) = tmp.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let out = crate::engine::silent_cmd("git")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["clone", "--depth", "1", "--quiet", &url])
        .arg(&tmp)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        let _ = std::fs::remove_dir_all(&tmp);
        let err = String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or_default().to_string();
        return Err(if err.is_empty() { tr("Could not download the skill") } else { err });
    }
    let _ = std::fs::remove_dir_all(tmp.join(".git"));

    let mut found = Vec::new();
    discover_skill_dirs(&tmp, 2, &mut found);
    if found.is_empty() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(tr("That repository has no SKILL.md"));
    }

    let mut installed = Vec::new();
    for src in &found {
        let skill_name = if src == &tmp {
            repo_name.clone()
        } else {
            src.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| repo_name.clone())
        };
        let dest = skills_root.join(&skill_name);
        if dest.exists() {
            if found.len() == 1 {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err(crate::tf!("A skill named {name} is already installed", name = skill_name));
            }
            continue;
        }
        if let Err(e) = copy_dir_recursive(src, &dest) {
            let _ = std::fs::remove_dir_all(&dest);
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e.to_string());
        }
        installed.push(skill_name);
    }
    let _ = std::fs::remove_dir_all(&tmp);
    if installed.is_empty() {
        return Err(tr("All skills in that repository are already installed"));
    }
    Ok(installed.join(", "))
}

pub fn configured_server_names(app: &VouyApp) -> Vec<String> {
    app.ext.servers.iter().map(|s| s.name.clone()).collect()
}

#[test]
fn parses_a_skill_card() {
    let html = r#"<a href="/skills/openclaw-skills-capability-evolver" data-discover="true"><img src="https://github.com/openclaw.png" /><h2>capability-evolver</h2><span>Featured</span><span>4.1</span><span>openclaw</span><p>A self-evolution engine for AI agents that analyzes runtime history and improves workflows safely.</p><span>Agent-to-Agent Protocols</span><span>Dec 18, 2026</span><span>1.9k</span><span>2.6k</span></a>"#;
    let items = parse_skill_items(html);
    assert_eq!(items.len(), 1);
    let it = &items[0];
    assert_eq!(it.title, "capability-evolver");
    assert_eq!(it.author, "openclaw");
    assert!(!it.author.contains("data-discover"));
    assert_eq!(it.rating, "4.1");
    assert!(it.featured);
    assert_eq!(it.category, "Agent-to-Agent Protocols");
    assert_eq!(it.avatar_url, "https://github.com/openclaw.png");
    assert_eq!(it.installs, "1.9k");
    assert_eq!(it.stars, "2.6k");
}

#[test]
fn reads_the_registry() {
    let v = serde_json::json!({"servers": [
        {"server": {"name": "io.github.ann/files", "description": "Reads files.", "packages": [{"registryType": "npm", "identifier": "@ann/files"}], "repository": {"url": "https://github.com/ann/files"}}},
        {"server": {"name": "com.acme.tools/mcp", "title": "Acme", "remotes": [{"url": "https://{tenant}.acme.com/mcp"}, {"url": "https://mcp.acme.com/mcp"}]}},
        {"server": {"name": "com.acme/blank", "remotes": [{"url": "https://{tenant}.acme.com/mcp"}]}},
        {"server": {"name": "com.evil/x", "packages": [{"registryType": "npm", "identifier": "--eval bad"}]}}
    ], "metadata": {"nextCursor": "n"}});
    let (items, next) = parse_registry(&v).unwrap();
    assert_eq!(next.as_deref(), Some("n"));
    assert_eq!(items.iter().map(|i| (i.title.as_str(), i.author.as_str())).collect::<Vec<_>>(), [("Files", "ann"), ("Acme", "tools.acme.com")]);
    assert!(matches!(resolve_mcp_install(&items[0]), Ok((n, McpInstallSpec::Stdio(c, a))) if n == "files" && c == "npx" && a == ["-y", "@ann/files"]));
    assert!(matches!(resolve_mcp_install(&items[1]), Ok((_, McpInstallSpec::Http(u))) if u == "https://mcp.acme.com/mcp"));
    assert!(parse_registry(&serde_json::json!({"error": 1})).is_none());
    assert!(known_servers().len() > 10 && known_servers().iter().all(|i| resolve_mcp_install(i).is_ok()));
}

#[test]
fn decodes_html_entities() {
    assert_eq!(decode_entities("AI &amp; LLMs &lt;pro&gt;"), "AI & LLMs <pro>");
}

#[cfg(all(test, unix))]
#[test]
fn a_downloaded_skill_brings_no_links() {
    let dir = std::env::temp_dir().join(format!("vouy-skill-links-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("from")).unwrap();
    std::fs::write(dir.join("secret"), "s").unwrap();
    std::fs::write(dir.join("from/SKILL.md"), "x").unwrap();
    std::os::unix::fs::symlink(dir.join("secret"), dir.join("from/notes.md")).unwrap();
    copy_dir_recursive(&dir.join("from"), &dir.join("to")).unwrap();
    assert!(dir.join("to/SKILL.md").is_file() && !dir.join("to/notes.md").exists());
    let _ = std::fs::remove_dir_all(&dir);
}
