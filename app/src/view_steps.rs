//! How an agent's work looks in a chat: each step on a thin rail with its
//! icon, a quiet verb and the thing it worked on, opening into one soft card.
//! Every engine and CLI ends up here, so a step looks the same whoever ran it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{AnyElement, Context, FontWeight, Hsla, SharedString, StyledText, div, prelude::*, px};
use serde_json::Value;

use crate::app::VouyApp;
use crate::i18n::tr;
use crate::session::{Detail, Item, PlanEntry, Session, ToolCall, diff_hunks};
use crate::theme::Theme;
use crate::ui::icon;

/// What a step does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Act {
    Read,
    Find,
    Edit,
    New,
    Delete,
    Move,
    Run,
    Web,
    Page,
    Memory,
    Image,
    Computer,
    Agent,
    Ask,
    Skill,
    Server,
    Think,
    Plan,
    Other,
}

impl Act {
    pub fn icon(self) -> &'static str {
        match self {
            Act::Read => "file-read",
            Act::Find => "search",
            Act::Edit => "file-edit",
            Act::New => "file-new",
            Act::Delete => "trash",
            Act::Move => "file",
            Act::Run => "terminal",
            Act::Web => "search",
            Act::Page => "browser-window",
            Act::Memory => "memory",
            Act::Image => "image",
            Act::Computer => "cursor",
            Act::Agent => "subagents",
            Act::Ask => "chat",
            Act::Skill => "book",
            Act::Server => "server",
            Act::Think => "thought",
            Act::Plan => "plan",
            Act::Other => "tool",
        }
    }

    pub fn tint(self, t: &Theme) -> Hsla {
        if self == Act::Delete { t.danger } else { t.soft }
    }
}

pub(crate) fn act_of(c: &ToolCall, detail: Option<&Detail>) -> Act {
    let name = c.name.to_lowercase();
    let is = |list: &[&str]| list.contains(&name.as_str());
    if name == "computer_use" || name.starts_with("computer") {
        return Act::Computer;
    }
    if detail.is_some_and(|d| d.server.is_some()) || name.starts_with("mcp__") {
        return Act::Server;
    }
    if crate::view_chat::is_agent(c) {
        return Act::Agent;
    }
    if is(&["web_search", "websearch", "search_web", "google_search"]) {
        return Act::Web;
    }
    if name.starts_with("browser") || is(&["web_fetch", "webfetch", "read_url_content", "open_page", "preview_audit", "site_check", "link_check", "wait_for_url"]) || c.kind == "fetch" {
        return Act::Page;
    }
    if name.contains("memory") {
        return Act::Memory;
    }
    if is(&["media_generate", "generate_image", "generate_icon_svg", "image_convert", "favicon_set"]) {
        return Act::Image;
    }
    if name.contains("skill") {
        return Act::Skill;
    }
    if name.contains("ask_user") || name == "askuserquestion" {
        return Act::Ask;
    }
    if is(&["glob_files", "glob", "grep", "ls", "folder_tree", "list_dir"]) {
        return Act::Find;
    }
    match c.kind.as_str() {
        "read" => Act::Read,
        "search" if subject_of(c).starts_with("http") => Act::Page,
        "search" => Act::Find,
        "edit" if is(&["write_file", "write", "create_file"]) && c.diffs.iter().all(|d| d.old.is_none()) => Act::New,
        "edit" => Act::Edit,
        "delete" => Act::Delete,
        "move" => Act::Move,
        "execute" => Act::Run,
        "think" => Act::Think,
        _ if !c.diffs.is_empty() => Act::Edit,
        _ => Act::Other,
    }
}

/// The file, words, page or command a call is about.
pub(crate) fn subject_of(c: &ToolCall) -> String {
    let known = c.subject();
    if !known.trim().is_empty() {
        return known;
    }
    const KEYS: [&str; 14] = ["notebook_path", "targetfile", "absolutepath", "commandline", "directorypath", "searchpath", "query", "pattern", "url", "urls", "skill", "target", "description", "prompt"];
    let Some(map) = c.input.as_object() else { return String::new() };
    KEYS.iter()
        .find_map(|k| {
            let v = map.iter().find(|(name, _)| name.to_lowercase() == *k)?.1;
            v.as_str().or_else(|| v.as_array()?.first()?.as_str()).filter(|v| !v.trim().is_empty())
        })
        .unwrap_or_default()
        .to_string()
}

pub(crate) fn base(path: &str) -> String {
    let seps: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };
    let p = path.trim_end_matches(seps);
    if p.contains('*') {
        return p.to_string();
    }
    p.rsplit(seps).next().filter(|s| !s.is_empty()).unwrap_or(p).to_string()
}

/// The folder of `path`, short: inside the project, or from the home folder.
fn folder(path: &str, cwd: &str) -> String {
    let p = std::path::Path::new(path);
    let p = p.strip_prefix(cwd).unwrap_or(p);
    let dir = p.parent().map(|d| d.to_string_lossy().to_string()).unwrap_or_default();
    match dirs::home_dir().and_then(|h| std::path::Path::new(&dir).strip_prefix(h).ok().map(|r| r.to_string_lossy().to_string())) {
        Some(rest) => format!("~/{rest}"),
        None => dir,
    }
}

fn host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |u| u.1);
    rest.split(['/', '?', '#']).next().unwrap_or(rest).trim_start_matches("www.").to_string()
}

fn one_line(s: &str, max: usize) -> String {
    let joined = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = joined.chars();
    let head: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() { format!("{}...", head.trim_end()) } else { head }
}

pub(crate) fn span(secs: f32) -> String {
    let whole = secs.round() as u64;
    match whole {
        _ if secs < 9.95 => format!("{secs:.1}s"),
        0..=59 => format!("{whole}s"),
        60..=3599 if whole % 60 == 0 => format!("{}m", whole / 60),
        60..=3599 => format!("{}m {}s", whole / 60, whole % 60),
        _ => format!("{}h {}m", whole / 3600, whole % 3600 / 60),
    }
}

pub(crate) fn whole_span(secs: u64) -> String {
    if secs < 10 { format!("{secs}s") } else { span(secs as f32) }
}

/// Calls of one family in a row share a line. An empty family stands alone.
pub(crate) fn family(c: &ToolCall, detail: Option<&Detail>) -> String {
    match act_of(c, detail) {
        Act::Read | Act::Find => "read".into(),
        Act::Edit | Act::New => "edit".into(),
        Act::Run => "run".into(),
        Act::Web => "web".into(),
        Act::Page => "page".into(),
        Act::Computer => "computer".into(),
        Act::Agent => "agent".into(),
        Act::Server => format!("mcp-{}", server_of(c, detail)),
        _ => String::new(),
    }
}

pub(crate) fn clock(from: Instant) -> String {
    let s = from.elapsed().as_secs();
    if s < 60 { format!("{s}s") } else { format!("{}m {:02}s", s / 60, s % 60) }
}

// What a call returned, read once.

#[derive(Debug, PartialEq, Clone)]
pub(crate) struct Link {
    title: String,
    url: String,
    age: String,
}

#[derive(Debug, PartialEq, Clone)]
struct Hit {
    path: String,
    line: Option<usize>,
    text: String,
}

#[derive(Default)]
pub(crate) struct Facts {
    lines: Vec<(char, String)>,
    pub adds: usize,
    pub dels: usize,
    out: String,
    links: Vec<Link>,
    hits: Vec<Hit>,
    found: usize,
    shot: Option<PathBuf>,
    reason: String,
}

impl Facts {
    pub fn out(&self) -> &str {
        &self.out
    }
}

/// Reads a call's result, and keeps what it read until the call changes.
pub(crate) fn facts(c: &ToolCall, act: Act) -> Rc<Facts> {
    thread_local!(static KEPT: RefCell<HashMap<String, ((usize, usize, bool), Rc<Facts>)>> = RefCell::default());
    let stamp = (c.output.len(), c.diffs.iter().map(|d| d.new.len() + d.old.as_ref().map_or(0, String::len) + 1).sum(), c.running());
    KEPT.with_borrow_mut(|kept| {
        if let Some((at, f)) = kept.get(&c.id)
            && *at == stamp
        {
            return f.clone();
        }
        if kept.len() > 600 {
            kept.clear();
        }
        let f = Rc::new(read_facts(c, act));
        kept.insert(c.id.clone(), (stamp, f.clone()));
        f
    })
}

fn read_facts(c: &ToolCall, act: Act) -> Facts {
    let mut f = Facts::default();
    for d in &c.diffs {
        if !f.lines.is_empty() {
            f.lines.push(('~', String::new()));
        }
        f.lines.extend(diff_hunks(d, 2));
    }
    f.adds = f.lines.iter().filter(|l| l.0 == '+').count();
    f.dels = f.lines.iter().filter(|l| l.0 == '-').count();
    f.out = readable(&c.output);
    match act {
        Act::Web => f.links = links_in(&c.output),
        Act::Find => (f.hits, f.found) = hits_in(&f.out),
        Act::Page | Act::Computer | Act::Image => f.shot = picture_in(&c.output),
        _ => {}
    }
    if c.status == "failed" {
        f.reason = reason(&f.out, act == Act::Run);
    }
    f
}

/// The words of a result, without the wrapping a model needs.
fn readable(raw: &str) -> String {
    let text = raw.trim();
    if let Ok(v @ (Value::Object(_) | Value::Array(_))) = serde_json::from_str::<Value>(text) {
        let inner = ["output_delta", "output", "result", "message", "text", "content"].iter().find_map(|k| v[*k].as_str());
        let error = v["error"]["message"].as_str().or(v["error"].as_str());
        return match error.or(inner) {
            Some(s) => readable(s),
            None => serde_json::to_string_pretty(&v).unwrap_or_default(),
        };
    }
    // A result cut in the middle is no JSON any more.
    if text.starts_with('{')
        && let Some(rest) = ["\"output_delta\":\"", "\"result\":\""].iter().find_map(|k| text.split_once(*k)).map(|p| p.1)
    {
        let end = rest.rfind("\",\"").unwrap_or(rest.len());
        return rest[..end].trim_end_matches(['\\', '"', ',', '}']).replace("\\n", "\n").replace("\\\"", "\"").replace("\\t", "\t");
    }
    let text = match text.strip_prefix("<path>").and_then(|r| r.split_once("<content>")) {
        Some((_, body)) => body.trim_end().trim_end_matches("</content>"),
        None => text,
    };
    text.trim_matches('\n').trim_end().to_string()
}

fn reason(out: &str, command: bool) -> String {
    let lines = || out.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("... output"));
    let telling = lines().find(|l| {
        let l = l.to_lowercase();
        ["error", "not found", "no such", "denied", "failed", "cannot", "panicked"].iter().any(|w| l.contains(w))
    });
    let line = if command { telling.or(lines().next_back()) } else { lines().next() };
    one_line(line.unwrap_or_default(), 150)
}

/// The pages a web search found.
fn links_in(raw: &str) -> Vec<Link> {
    fn walk(v: &Value, out: &mut Vec<Link>) {
        match v {
            Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
            Value::Object(o) => {
                let get = |keys: &[&str]| keys.iter().find_map(|k| o.get(*k)?.as_str()).unwrap_or_default().to_string();
                let url = get(&["url", "link", "href", "uri"]);
                if url.starts_with("http") {
                    out.push(Link { title: get(&["title", "name"]), url, age: get(&["age", "page_age", "date", "published"]) });
                } else {
                    o.values().for_each(|v| walk(v, out));
                }
            }
            _ => {}
        }
    }
    let mut found = vec![];
    let json = serde_json::from_str::<Value>(raw.trim()).ok();
    if let Some(v) = &json {
        walk(v, &mut found);
    }
    if found.is_empty() {
        let text = readable(raw);
        let mut before = "";
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let Some(at) = line.find("http://").or_else(|| line.find("https://")) else {
                before = line;
                continue;
            };
            let url: String = line[at..].chars().take_while(|c| !c.is_whitespace() && !matches!(c, ')' | ']' | '>' | '"' | '<')).collect();
            let own = line[..at].trim_end_matches(['(', '[', '<', ' ']);
            let own = own.trim_end_matches("URL:").trim_end_matches("Link:").trim_end_matches("](").trim_end_matches([']', '-', ':', '|', ' ']);
            let title = if own.trim_start_matches(|c: char| c.is_ascii_digit() || " .-*[)(".contains(c)).is_empty() { before } else { own };
            let title = title.trim_start_matches(|c: char| c.is_ascii_digit() || " .-*[)(#".contains(c)).trim_start_matches("Title:").trim_matches(['*', ' ']);
            found.push(Link { title: title.to_string(), url, age: String::new() });
            before = "";
        }
    }
    let mut seen = std::collections::HashSet::new();
    found.retain(|l| seen.insert(l.url.clone()));
    for l in &mut found {
        if l.title.is_empty() {
            l.title = crate::markdown::short_url(&l.url);
        }
        l.title = one_line(&l.title, 120);
    }
    found
}

/// The files or lines a project search found, and how many there are in all.
fn hits_in(out: &str) -> (Vec<Hit>, usize) {
    let mut hits: Vec<Hit> = vec![];
    let mut total = None;
    for line in out.lines() {
        let l = line.trim().trim_start_matches("- ");
        if let Some(head) = l.strip_prefix('[').and_then(|r| r.split_once("] ")).filter(|_| total.is_none() && hits.is_empty()) {
            total = Some(head.1.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(0));
            continue;
        }
        let mut parts = l.splitn(3, ':');
        let (path, at, text) = (parts.next().unwrap_or_default(), parts.next(), parts.next());
        let file = !path.is_empty() && path.len() < 260 && !path.contains(['(', '{', '"', '<', '=']) && (path.contains('/') || path.contains('.')) && !path.ends_with('.') && path.matches(' ').count() < 3;
        match at.and_then(|n| n.trim().parse().ok()) {
            Some(n) if file => hits.push(Hit { path: path.into(), line: Some(n), text: text.unwrap_or_default().trim().to_string() }),
            None if file && at.is_none() => hits.push(Hit { path: path.into(), line: None, text: String::new() }),
            _ => {}
        }
    }
    let n = total.unwrap_or(hits.len()).max(hits.len());
    (hits, n)
}

/// A picture the result names, if it is on this computer.
fn picture_in(out: &str) -> Option<PathBuf> {
    out.split(|c: char| c == '"' || c == '\n' || c == '`' || c == '(' || c == ')')
        .map(str::trim)
        .filter(|p| [".png", ".jpg", ".jpeg", ".webp"].iter().any(|e| p.to_lowercase().ends_with(e)))
        .filter_map(|p| p.find('/').map(|i| PathBuf::from(&p[if p.as_bytes().get(1) == Some(&b':') { 0 } else { i }..])))
        .find(|p| p.is_absolute() && p.is_file())
}

// Small drawings.

/// A quiet pulse from 0 to 1. The chat redraws at a calm pace while it runs,
/// so nothing here asks for frames of its own.
pub(crate) fn pulse() -> f32 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let s = START.get_or_init(Instant::now).elapsed().as_secs_f32();
    (s / 1.6 * std::f32::consts::TAU).sin() * 0.5 + 0.5
}

/// The official language icon and color for a file path, if recognized.
pub(crate) fn lang_icon(path: &str, t: &Theme) -> Option<(&'static str, Hsla)> {
    let name = base(path).to_lowercase();
    let rgb = |d: u32, l: u32| -> Hsla { gpui::rgb(if t.is_dark() { d } else { l }).into() };
    if name == "dockerfile" || name.starts_with("dockerfile.") {
        return Some(("langs/docker", rgb(0x52b7ff, 0x1d63ed)));
    }
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    let pair = match ext {
        "tsx" | "jsx" => ("langs/react", rgb(0x61dafb, 0x087ea4)),
        "ts" | "mts" | "cts" => ("langs/ts", rgb(0x6cb2ff, 0x3178c6)),
        "js" | "mjs" | "cjs" => ("langs/js", rgb(0xf0d264, 0x9a7b00)),
        "rs" => ("langs/rs", rgb(0xf0986a, 0xb04a16)),
        "py" | "pyi" => ("langs/py", rgb(0x7fb8e8, 0x306998)),
        "go" => ("langs/go", rgb(0x6fd3e3, 0x007d9c)),
        "zig" | "zon" => ("langs/zig", rgb(0xf2b25c, 0xa86400)),
        "swift" => ("langs/swift", rgb(0xff9470, 0xd0441c)),
        "html" | "htm" => ("langs/html", rgb(0xf59a7a, 0xc84b20)),
        "css" | "scss" | "less" => ("langs/css", rgb(0x8fb4ff, 0x3558c8)),
        "vue" => ("langs/vue", rgb(0x6ad69e, 0x2c8a5b)),
        "svelte" => ("langs/svelte", rgb(0xff7e57, 0xcc3800)),
        "json" | "jsonc" => ("langs/json", rgb(0xd5c08a, 0x7a5c10)),
        "yaml" | "yml" => ("langs/yaml", rgb(0xe58a8a, 0xa63a3a)),
        "toml" => ("langs/toml", rgb(0xc8a484, 0x7c5534)),
        "md" | "mdx" => ("langs/md", rgb(0xb6bcc6, 0x59616e)),
        "sh" | "bash" | "zsh" | "fish" | "ps1" => ("langs/sh", rgb(0x86cfa0, 0x257547)),
        "sql" | "db" | "sqlite" => ("langs/sql", rgb(0x9ad0c2, 0x23705d)),
        "c" | "h" => ("langs/c", rgb(0x8cb4e8, 0x2b5797)),
        "cpp" | "cc" | "cxx" | "hpp" | "hh" => ("langs/cpp", rgb(0x7aa4e8, 0x00599c)),
        "kt" | "kts" => ("langs/kt", rgb(0xb08cf5, 0x6b3fd8)),
        "rb" => ("langs/rb", rgb(0xee7b7b, 0xb02222)),
        "php" => ("langs/php", rgb(0xa3a8df, 0x59609e)),
        "dart" => ("langs/dart", rgb(0x5ec8f2, 0x0175c2)),
        "lua" => ("langs/lua", rgb(0x7c9cf2, 0x1a3a9c)),
        _ => return None,
    };
    Some(pair)
}

/// The mark of a kind of file: its language icon in its own color, with no box behind it.
pub(crate) fn file_mark(path: &str, size: f32, t: &Theme) -> AnyElement {
    if let Some((svg_name, color)) = lang_icon(path, t) {
        return icon(svg_name, size, color).into_any_element();
    }
    let name = base(path).to_lowercase();
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "csv" | "xlsx" | "tsv" => icon("st-sheet", size, t.soft).into_any_element(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "ico" => icon("image", size, t.soft).into_any_element(),
        "pdf" | "docx" | "pptx" => icon("st-doc", size, t.soft).into_any_element(),
        _ => icon("file", size, t.muted).into_any_element(),
    }
}

/// A site's own icon. Many are drawn for a white page, so they get one.
fn site_icon(path: PathBuf, t: &Theme) -> AnyElement {
    div()
        .size(px(16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.5))
        .overflow_hidden()
        .when(t.is_dark(), |d| d.bg(gpui::white().opacity(0.92)))
        .child(gpui::img(path).size(px(if t.is_dark() { 13. } else { 16. })).rounded(px(3.)))
        .into_any_element()
}

/// How a server writes its own name.
fn server_name(server: &str) -> String {
    match server.to_lowercase().as_str() {
        "github" => "GitHub".into(),
        "gitlab" => "GitLab".into(),
        _ => crate::brand::label(server),
    }
}

fn brand_mark(server: &str) -> Option<String> {
    let key: String = server.to_lowercase().chars().filter(char::is_ascii_alphanumeric).collect();
    let has = |n: &str| crate::assets::Assets::get(&format!("icons/brands/{n}.svg")).is_some();
    let words: Vec<String> = server.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).map(str::to_string).collect();
    let name = std::iter::once(key).chain(words).filter(|w| w.len() > 1).find(|w| has(w))?;
    Some(format!("brands/{name}"))
}

pub(crate) fn card(t: &Theme) -> gpui::Div {
    div().w_full().min_w_0().rounded(px(14.)).bg(t.composer).overflow_hidden().flex().flex_col()
}

pub(crate) fn detail_text(s: impl Into<SharedString>, t: &Theme) -> gpui::Div {
    div().flex_none().text_size(px(12.)).text_color(t.faint).child(s.into())
}

pub(crate) fn counts(adds: usize, dels: usize, t: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .gap(px(5.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .when(adds > 0 || dels == 0, |d| d.child(div().text_color(t.good).child(format!("+{adds}"))))
        .when(dels > 0, |d| d.child(div().text_color(t.danger).child(format!("-{dels}"))))
}

enum Mark {
    Icon(SharedString, Hsla),
    Site(PathBuf),
}

/// One line of the rail.
pub(crate) struct Step {
    key: String,
    mark: Mark,
    verb: String,
    object: String,
    /// Links, commands and searches are blue, files and names are text.
    blue: bool,
    mono: bool,
    live: bool,
    failed: bool,
    note: String,
    right: Vec<AnyElement>,
    body: Option<AnyElement>,
    opens: bool,
    open: bool,
}

impl Step {
    pub fn new(key: impl Into<String>, act: Act, t: &Theme) -> Self {
        Self { key: key.into(), mark: Mark::Icon(act.icon().into(), act.tint(t)), verb: String::new(), object: String::new(), blue: false, mono: false, live: false, failed: false, note: String::new(), right: vec![], body: None, opens: false, open: false }
    }

    pub fn words(mut self, verb: impl Into<String>, object: impl Into<String>) -> Self {
        self.verb = verb.into();
        self.object = object.into();
        self
    }

    pub fn live(mut self, live: bool) -> Self {
        self.live = live;
        self
    }

    pub fn right(mut self, el: impl IntoElement) -> Self {
        self.right.push(el.into_any_element());
        self
    }

    pub fn opens(mut self, open: bool) -> Self {
        (self.opens, self.open) = (true, open);
        self
    }

    pub fn body(mut self, el: impl IntoElement) -> Self {
        self.body = Some(el.into_any_element());
        self
    }

    pub fn draw(self, rail: bool, t: Theme, click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static) -> AnyElement {
        let group = SharedString::from(format!("g-{}", self.key));
        let glow = if self.live { 0.4 + 0.6 * pulse() } else { 1. };
        let mark = match self.mark {
            Mark::Icon(name, color) => icon(&name, 16., if self.failed { t.danger } else { color }).into_any_element(),
            Mark::Site(path) => site_icon(path, &t),
        };
        let text = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(13.5))
            .line_height(px(22.))
            .when(self.live, |d| d.opacity(0.55 + 0.45 * pulse()))
            .when(!self.verb.is_empty(), |d| d.child(div().when(!self.object.is_empty(), |d| d.flex_none()).min_w_0().truncate().text_color(t.muted).group_hover(group.clone(), |s| s.text_color(t.soft)).child(self.verb)))
            .when(!self.object.is_empty(), |d| {
                d.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(if self.blue { t.info } else { t.text })
                        .when(!self.mono, |d| d.font_weight(FontWeight::MEDIUM))
                        .when(self.mono, |d| d.font_family("Geist Mono").text_size(px(12.5)))
                        .child(self.object),
                )
            });
        let opens = self.opens;
        div()
            .w_full()
            .flex()
            .gap(px(11.))
            .child(
                div()
                    .w(px(16.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(div().h(px(26.)).flex().items_center().opacity(glow).child(mark))
                    .when(rail, |d| d.child(div().flex_1().min_h(px(6.)).w(px(1.)).bg(t.line_strong))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(rail, |d| d.pb(px(6.)))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id(SharedString::from(self.key))
                            .group(group.clone())
                            .h(px(26.))
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when(opens, |d| d.cursor_pointer().on_click(click))
                            .child(text)
                            .children(self.right)
                            .when(opens, |d| d.child(div().flex_none().when(!self.open, |d| d.invisible().group_hover(group, |s| s.visible())).child(icon(if self.open { "chevron-up" } else { "chevron-down" }, 13., t.muted)))),
                    )
                    .when(!self.note.is_empty(), |d| d.child(div().pb(px(2.)).text_size(px(12.5)).line_height(px(18.)).text_color(t.danger).child(self.note)))
                    .children(self.body.map(|b| div().pt(px(4.)).pb(px(6.)).child(b))),
            )
            .into_any_element()
    }
}

/// A line of a card: something small in front, a name, a detail, and what is
/// useful at the right.
fn line(id: String, mark: AnyElement, name: String, detail: String, mono: bool, t: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(id))
        .h(px(30.))
        .px(px(9.))
        .flex()
        .items_center()
        .gap(px(9.))
        .rounded(px(10.))
        .text_size(px(13.))
        .child(mark)
        .child(div().flex_none().max_w(gpui::relative(0.62)).truncate().text_color(t.text).child(name))
        .child(div().min_w_0().truncate().text_size(px(12.5)).when(mono, |d| d.font_family("Geist Mono").text_size(px(12.))).text_color(t.muted).child(detail))
}

impl VouyApp {
    /// Redraws a running chat about sixteen times a second. That is enough for
    /// its marks and clocks, and far less work than a frame for each of them.
    pub(crate) fn keep_ticking(&self, cx: &mut Context<Self>) {
        use std::sync::atomic::{AtomicBool, Ordering};
        static WAITING: AtomicBool = AtomicBool::new(false);
        if WAITING.swap(true, Ordering::Relaxed) {
            return;
        }
        let gap = if cx.active_window().is_some() { 60 } else { 500 };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(gap)).await;
            WAITING.store(false, Ordering::Relaxed);
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    fn flip(&self, key: String, cx: &mut Context<Self>) -> impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static {
        cx.listener(move |this, _, _, cx| {
            if !this.open_tools.remove(&key) {
                this.open_tools.insert(key.clone());
            }
            cx.notify();
        })
    }

    fn more(&self, key: String, n: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let id = SharedString::from(key.clone());
        div()
            .id(id)
            .h(px(28.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .text_size(px(12.))
            .text_color(t.muted)
            .hover(|s| s.text_color(t.text))
            .child(crate::tf!("Show {n} more", n = n))
            .child(icon("chevron-down", 11., t.muted))
            .on_click(self.flip(key, cx))
            .into_any_element()
    }

    /// The steps that belong together, as one line of the rail.
    pub(crate) fn render_steps(&self, s: &Session, calls: &[&ToolCall], rail: bool, cx: &mut Context<Self>) -> AnyElement {
        let [call] = calls else { return self.render_many(s, calls, rail, cx) };
        let t = *Theme::get(cx);
        let detail = s.details.get(&call.id);
        let act = act_of(call, detail);
        let f = facts(call, act);
        let (verb, object, blue) = self.words(s, call, act);
        let failed = call.status == "failed";
        // A turn that ended leaves nothing running.
        let live = call.running() && s.running;
        let shot = f.shot.is_some() || detail.is_some_and(|d| d.image.is_some());
        let live_stream = live && matches!(act, Act::Edit | Act::New | Act::Run);
        let auto_open = shot || live_stream;
        let key = if auto_open { format!("shut-{}", call.id) } else { call.id.clone() };
        let open = self.open_tools.contains(&key) != auto_open;
        let has_body = match act {
            Act::Read => failed && f.out.lines().count() > 1,
            Act::Run => true,
            Act::Edit | Act::New => !f.lines.is_empty(),
            _ => shot || !f.out.is_empty() || call.input["actions"].is_array(),
        };
        let mut step = Step::new(format!("st-{}", call.id), act, &t).words(verb, object).live(live);
        (step.blue, step.mono, step.failed) = (blue, act == Act::Run, failed);
        if let Some(mark) = self.site_mark(call, act, detail, &t) {
            step.mark = mark;
        }
        step = self.ends(step, act, detail, &f, live, failed, &t);
        if failed && !open {
            step.note = f.reason.clone();
        }
        if has_body {
            step = step.opens(open);
            if open {
                let body = self.render_body(s, call, act, &f, cx);
                step = step.body(body);
            }
        } else if act == Act::Read {
            let path = subject_of(call);
            step.opens = !path.is_empty();
            return step.draw(rail, t, cx.listener(move |this, _, _, cx| this.open_link(format!("vouy-file:{path}"), cx)));
        }
        step.draw(rail, t, self.flip(key, cx))
    }

    /// Counts, how it ended and how long it took, at the right of a step.
    fn ends(&self, mut step: Step, act: Act, detail: Option<&Detail>, f: &Facts, live: bool, failed: bool, t: &Theme) -> Step {
        if f.adds + f.dels > 0 {
            step = step.right(counts(f.adds, f.dels, t));
        }
        let found = match act {
            Act::Web => f.links.len(),
            Act::Find => f.found,
            _ => 0,
        };
        if found > 0 {
            step = step.right(detail_text(if found == 1 { tr("1 result") } else { crate::tf!("{n} results", n = found) }, t));
        }
        if failed {
            let label = match detail.and_then(|d| d.exit).filter(|c| *c != 0) {
                Some(code) => crate::tf!("Exit {code}", code = code),
                None => tr("Failed"),
            };
            step = step.right(div().flex_none().h(px(20.)).px(px(7.)).flex().items_center().rounded_full().bg(t.danger.opacity(0.13)).text_size(px(12.)).text_color(t.danger).child(label));
        }
        let _ = live;
        step
    }

    fn site_mark(&self, call: &ToolCall, act: Act, detail: Option<&Detail>, t: &Theme) -> Option<Mark> {
        match act {
            Act::Page => crate::markdown::favicon(&host(&subject_of(call))).map(Mark::Site),
            Act::Server => brand_mark(&server_of(call, detail)).map(|b| Mark::Icon(b.into(), t.text)),
            _ => None,
        }
    }

    /// The verb, the thing it is about, and whether that is blue.
    fn words(&self, s: &Session, c: &ToolCall, act: Act) -> (String, String, bool) {
        let live = c.running() && s.running;
        let subject = subject_of(c);
        let say = |now: &str, then: &str| tr(if live { now } else { then });
        let name = || {
            let path = c.diffs.first().map(|d| d.path.clone()).filter(|p| !p.is_empty()).unwrap_or(subject.clone());
            one_line(&base(&path), 70)
        };
        let quiet = subject.trim().is_empty();
        match act {
            Act::Read => (say("Reading", "Read"), name(), false),
            Act::Edit => (say("Editing", "Edited"), name(), false),
            Act::New => (say("Writing", "Wrote"), name(), false),
            Act::Delete => (say("Deleting", "Deleted"), name(), false),
            Act::Move => (say("Moving", "Moved"), name(), false),
            Act::Find if quiet => (say("Looking through the project", "Looked through the project"), String::new(), false),
            Act::Find => (say("Searching for", "Searched for"), one_line(&subject, 70), true),
            Act::Run if quiet => (say("Running a command", "Ran a command"), String::new(), false),
            Act::Run => (say("Running", "Ran"), one_line(&subject, 110), false),
            Act::Web => (say("Searching the web for", "Searched the web for"), one_line(&subject, 80), true),
            Act::Page if quiet => (say("Looking at the page", "Looked at the page"), String::new(), false),
            Act::Page => (say("Opening", "Opened"), crate::markdown::short_url(&one_line(&subject, 120)), true),
            Act::Memory => match c.input["action"].as_str().unwrap_or("search") {
                "search" | "list" | "read" | "get" => (say("Checking memory", "Checked memory"), one_line(&subject, 70), true),
                _ => (say("Updating memory", "Updated memory"), String::new(), false),
            },
            Act::Image => (say("Creating an image", "Created an image"), String::new(), false),
            Act::Skill => (say("Using the skill", "Used the skill"), one_line(c.input["skill"].as_str().or(c.input["name"].as_str()).unwrap_or(&subject), 60), false),
            Act::Ask => (say("Asking you", "Asked you"), one_line(c.input["question"].as_str().unwrap_or_default(), 90), false),
            Act::Computer => (crate::view_chat::desktop_title(c).unwrap_or_else(|| c.title.clone()), String::new(), false),
            Act::Server => {
                let server = server_of(c, s.details.get(&c.id));
                let tool = c.name.rsplit("__").next().unwrap_or(&c.title).replace(['_', '-'], " ");
                (say("Using", "Used"), format!("{} {}", server_name(&server), one_line(&tool, 60)).trim().to_string(), false)
            }
            _ => {
                let title = c.title.strip_prefix("Running ").unwrap_or(&c.title);
                let title = if title.is_empty() || title == "Running" || title == "Tool" { c.name.as_str() } else { title };
                (say("Using", "Used"), one_line(&title.replace('_', " "), 90), false)
            }
        }
    }

    /// A step in a few words, for a row that names it.
    pub(crate) fn step_words(&self, s: &Session, c: &ToolCall) -> String {
        let (verb, object, _) = self.words(s, c, act_of(c, s.details.get(&c.id)));
        format!("{verb} {object}").trim().to_string()
    }

    fn render_many(&self, s: &Session, calls: &[&ToolCall], rail: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let acts: Vec<Act> = calls.iter().map(|c| act_of(c, s.details.get(&c.id))).collect();
        let key = format!("grp-{}", calls[0].id);
        let open = self.open_tools.contains(&key);
        let now = calls.iter().rposition(|c| c.running() && s.running);
        let n = calls.len();
        let reads = acts.iter().filter(|a| **a == Act::Read).count();
        let lead = if reads == n { Act::Read } else if acts[0] == Act::Read { Act::Find } else { acts[0] };
        let mut step = Step::new(format!("st-{key}"), lead, &t).live(now.is_some());
        if let Some(i) = now {
            // While it runs, the line names what is worked on right now.
            let (verb, object, blue) = self.words(s, calls[i], acts[i]);
            step = Step::new(format!("st-{key}"), acts[i], &t).live(true).words(verb, object);
            (step.blue, step.mono) = (blue, acts[i] == Act::Run);
        } else {
            let (verb, object) = match lead {
                Act::Read => (tr("Read"), crate::tf!("{n} files", n = n)),
                Act::Find if reads > 0 => (tr("Read"), format!("{}, {}", if reads == 1 { tr("1 file") } else { crate::tf!("{n} files", n = reads) }, if n - reads == 1 { tr("1 search") } else { crate::tf!("{n} searches", n = n - reads) })),
                Act::Find => (tr("Searched the project"), crate::tf!("{n} times", n = n)),
                Act::Edit | Act::New => {
                    let mut files: Vec<String> = calls.iter().map(|c| c.diffs.first().map(|d| d.path.clone()).unwrap_or_else(|| subject_of(c))).collect();
                    files.sort();
                    files.dedup();
                    (tr("Edited"), if files.len() == 1 { base(&files[0]) } else { crate::tf!("{n} files", n = files.len()) })
                }
                Act::Run => (tr("Ran"), crate::tf!("{n} commands", n = n)),
                Act::Web => (tr("Searched the web"), crate::tf!("{n} times", n = n)),
                Act::Page => (tr("Opened"), crate::tf!("{n} pages", n = n)),
                Act::Computer => (tr("Used your computer"), crate::tf!("{n} actions", n = n)),
                Act::Server => (tr("Used"), format!("{} {}", server_name(&server_of(calls[0], s.details.get(&calls[0].id))), crate::tf!("{n} times", n = n))),
                _ => (tr("Used tools"), crate::tf!("{n} times", n = n)),
            };
            step = step.words(verb, object);
        }
        if let Some(mark) = (lead == Act::Server).then(|| self.site_mark(calls[0], lead, s.details.get(&calls[0].id), &t)).flatten() {
            step.mark = mark;
        }
        let all: Vec<Rc<Facts>> = calls.iter().zip(&acts).map(|(c, a)| facts(c, *a)).collect();
        let (adds, dels) = all.iter().fold((0, 0), |s, f| (s.0 + f.adds, s.1 + f.dels));
        if adds + dels > 0 {
            step = step.right(counts(adds, dels, &t));
        }
        let failed = calls.iter().filter(|c| c.status == "failed").count();
        if failed > 0 {
            step = step.right(div().flex_none().text_size(px(12.)).text_color(t.danger).child(crate::tf!("{n} failed", n = failed)));
        }
        step = step.opens(open);
        if open {
            let every = format!("all-{key}");
            let shown = if self.open_tools.contains(&every) { n } else { 12 };
            let mut list = div().w_full().min_w_0().flex().flex_col();
            for ((c, act), f) in calls.iter().zip(&acts).zip(&all).take(shown) {
                list = list.child(self.render_line(s, c, *act, f, cx));
            }
            if n > shown {
                list = list.child(self.more(every, n - shown, cx));
            }
            step = step.body(list);
        }
        step.draw(rail, t, self.flip(key, cx))
    }

    /// One call inside the card of a group. Its own details open under it.
    fn render_line(&self, s: &Session, c: &ToolCall, act: Act, f: &Rc<Facts>, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let detail = s.details.get(&c.id);
        let failed = c.status == "failed";
        let subject = subject_of(c);
        let path = c.diffs.first().map(|d| d.path.clone()).filter(|p| !p.is_empty()).unwrap_or(subject.clone());
        let open = self.open_tools.contains(&c.id);
        let id = format!("ln-{}", c.id);
        let file = matches!(act, Act::Read | Act::Edit | Act::New | Act::Delete | Act::Move);
        let mark = if file {
            file_mark(&path, 16., &t)
        } else if act == Act::Find && !failed {
            let trimmed = subject.trim();
            let is_pattern = trimmed.is_empty() || trimmed.contains('*') || trimmed.contains('?') || trimmed.contains(' ');
            if c.name == "list_dir" || c.name == "ls" || (!is_pattern && !base(trimmed).contains('.')) {
                icon("folder", 15., t.soft).into_any_element()
            } else if !is_pattern && base(trimmed).contains('.') {
                file_mark(trimmed, 16., &t)
            } else {
                icon("search", 15., t.soft).into_any_element()
            }
        } else {
            icon(act.icon(), 15., if failed { t.danger } else { act.tint(&t) }).into_any_element()
        };
        let mut row = if file {
            line(id, mark, base(&path), folder(&path, &s.cwd), false, &t)
        } else {
            let (verb, object, blue) = self.words(s, c, act);
            let lead = if object.is_empty() { verb } else { object };
            div()
                .id(SharedString::from(id))
                .h(px(30.))
                .px(px(9.))
                .flex()
                .items_center()
                .gap(px(9.))
                .rounded(px(10.))
                .text_size(px(13.))
                .child(mark)
                .child(div().min_w_0().truncate().text_color(if blue && act != Act::Find { t.info } else { t.text }).when(act == Act::Run, |d| d.font_family("Geist Mono").text_size(px(12.))).child(lead))
        };
        if f.adds + f.dels > 0 {
            row = row.child(counts(f.adds, f.dels, &t));
        }
        let from = c.input["offset"].as_u64().or(c.input["start_line"].as_u64());
        let note = match (act, from) {
            _ if failed => detail.and_then(|d| d.exit).filter(|c| *c != 0).map_or_else(|| tr("Failed"), |code| crate::tf!("Exit {code}", code = code)),
            (Act::Read, Some(from)) => crate::tf!("line {n}", n = from),
            (Act::Find, _) if f.found > 0 => f.found.to_string(),
            _ => String::new(),
        };
        if !note.is_empty() {
            row = row.child(detail_text(note, &t).when(failed, |d| d.text_color(t.danger)));
        }
        let body = (act != Act::Read || failed) && (!f.out.is_empty() || !f.lines.is_empty() || act == Act::Run);
        let click = c.id.clone();
        let row = row.when(body || file, |d| d.cursor_pointer().hover(|s| s.bg(t.hover))).on_click(cx.listener(move |this, _, _, cx| {
            if !body {
                if file {
                    this.open_link(format!("vouy-file:{path}"), cx);
                }
                return;
            }
            if !this.open_tools.remove(&click) {
                this.open_tools.insert(click.clone());
            }
            cx.notify();
        }));
        div().flex().flex_col().child(row).when(open && body, |d| d.child(self.render_inside(s, c, act, f, true, cx))).into_any_element()
    }

    fn render_body(&self, s: &Session, c: &ToolCall, act: Act, f: &Rc<Facts>, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let image = s.details.get(&c.id).and_then(|d| d.image.clone());
        if image.is_some() || f.shot.is_some() {
            let el = match (&image, &f.shot) {
                (Some(i), _) => gpui::img(i.clone()),
                (_, Some(p)) => gpui::img(p.clone()),
                _ => unreachable!(),
            };
            let path = f.shot.clone();
            return div()
                .flex()
                .child(
                    div()
                        .id(SharedString::from(format!("shot-{}", c.id)))
                        .rounded(px(16.))
                        .overflow_hidden()
                        .bg(t.composer)
                        .when(path.is_some(), |d| d.cursor_pointer())
                        .child(el.max_w(px(420.)).max_h(px(270.)).rounded(px(16.)).object_fit(gpui::ObjectFit::Contain))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(p) = &path {
                                this.open_link(format!("vouy-file:{}", p.display()), cx);
                            }
                        })),
                )
                .into_any_element();
        }
        div().w_full().min_w_0().flex().flex_col().child(self.render_inside(s, c, act, f, false, cx)).into_any_element()
    }

    /// What a call did, without a surface of its own.
    fn render_inside(&self, s: &Session, c: &ToolCall, act: Act, f: &Rc<Facts>, in_group: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let every = format!("all-{}", c.id);
        let all = self.open_tools.contains(&every);
        let failed = c.status == "failed";
        if matches!(act, Act::Edit | Act::New) && !f.lines.is_empty() {
            let path = c.diffs.first().map(|d| d.path.clone()).filter(|p| !p.is_empty()).unwrap_or_default();
            let shown = if all { 500 } else { 16 };
            let n = f.lines.len();
            let link = path.clone();
            return div()
                .flex()
                .flex_col()
                .pb(px(6.))
                .when(!in_group, |d| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("df-{}", c.id)))
                            .h(px(34.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .cursor_pointer()
                            .text_size(px(12.5))
                            .text_color(t.muted)
                            .hover(|s| s.text_color(t.text))
                            .child(file_mark(&path, 16., &t))
                            .child(div().flex_1().min_w_0().truncate().child(std::path::Path::new(&path).strip_prefix(&s.cwd).map_or(path.clone(), |p| p.display().to_string())))
                            .child(icon("external", 13., t.faint))
                            .on_click(cx.listener(move |this, _, _, cx| this.open_link(format!("vouy-file:{link}"), cx))),
                    )
                })
                .child(diff_rows(&f.lines[..n.min(shown)], &path, &t))
                .when(n > shown && !all, |d| d.child(self.more(every, n - shown, cx)))
                .into_any_element();
        }
        if act == Act::Web && !f.links.is_empty() {
            let shown = if all { f.links.len() } else { 6 };
            return div()
                .flex()
                .flex_col()
                .p(px(4.))
                .children(f.links.iter().take(shown).enumerate().map(|(i, l)| {
                    let mark = match crate::markdown::favicon(&host(&l.url)) {
                        Some(p) => site_icon(p, &t),
                        None => icon("globe", 15., t.step_web).into_any_element(),
                    };
                    let url = l.url.clone();
                    line(format!("lk-{}-{i}", c.id), mark, l.title.clone(), host(&l.url), false, &t)
                        .cursor_pointer()
                        .hover(|s| s.bg(t.hover))
                        .when(!l.age.is_empty(), |d| d.child(detail_text(l.age.clone(), &t)))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_link(url.clone(), cx)))
                }))
                .when(f.links.len() > shown, |d| d.child(self.more(every, f.links.len() - shown, cx)))
                .into_any_element();
        }
        if act == Act::Find && !f.hits.is_empty() && !failed {
            let shown = if all { 200 } else { 7 };
            return div()
                .flex()
                .flex_col()
                .p(px(4.))
                .children(f.hits.iter().take(shown).enumerate().map(|(i, h)| {
                    let path = h.path.clone();
                    let words = if h.text.is_empty() { folder(&h.path, &s.cwd) } else { h.text.clone() };
                    line(format!("ht-{}-{i}", c.id), file_mark(&h.path, 16., &t), base(&h.path), words, !h.text.is_empty(), &t)
                        .cursor_pointer()
                        .hover(|s| s.bg(t.hover))
                        .children(h.line.map(|n| detail_text(crate::tf!("line {n}", n = n), &t)))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_link(format!("vouy-file:{path}"), cx)))
                }))
                .when(f.hits.len() > shown, |d| d.child(self.more(every, f.hits.len() - shown, cx)))
                .into_any_element();
        }
        let mono = |color: Hsla| div().px(px(13.)).font_family("Geist Mono").text_size(px(12.)).line_height(px(19.)).text_color(color);
        let mut col = div().flex().flex_col().py(px(10.)).gap(px(8.));
        if act == Act::Run {
            let command = subject_of(c);
            let copy = command.clone();
            let shown_cmd = {
                let mut lines: Vec<&str> = command.lines().take(3).collect();
                let mut s_cmd = lines.join("\n");
                let clipped = command.lines().count() > 3 || s_cmd.chars().count() > 180;
                if s_cmd.chars().count() > 180 {
                    s_cmd = s_cmd.chars().take(180).collect();
                }
                if clipped {
                    s_cmd.push_str("...");
                }
                let _ = &mut lines;
                s_cmd
            };
            let exit = s.details.get(&c.id).and_then(|d| d.exit);
            let footer = match exit {
                Some(code) if code != 0 => Some(("x-circle", t.danger, crate::tf!("Exit code {code}", code = code))),
                None if failed => Some(("x-circle", t.danger, tr("Failed"))),
                None if c.running() && s.running => Some(("clock", t.muted, tr("Running"))),
                None if c.running() => Some(("clock", t.muted, tr("Stopped"))),
                _ => None,
            };
            col = col.child(
                mono(t.text)
                    .pr(px(8.))
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(div().flex_none().text_color(t.muted).child("$"))
                    .child(div().flex_1().min_w_0().text_color(t.text).child(shown_cmd))
                    .child(crate::ui::icon_button(SharedString::from(format!("cc-{}", c.id)), "copy", 13., cx, move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()))).size(px(22.)).mt(px(-2.))),
            );
            if !f.out.is_empty() {
                col = col.child(self.output(&f.out, &every, all, failed, cx));
            }
            return col.children(footer.map(|(sign, color, words)| div().px(px(13.)).flex().items_center().gap(px(6.)).text_size(px(12.)).text_color(t.muted).child(icon(sign, 13., color)).child(words))).into_any_element();
        }
        if let Some(list) = c.input["actions"].as_array() {
            col = col.child(div().px(px(13.)).flex().flex_col().gap(px(4.)).children(list.iter().take(12).enumerate().map(|(i, a)| {
                let detail = ["text", "app", "combo", "label", "url"].iter().find_map(|k| a[*k].as_str()).unwrap_or_default();
                div().flex().gap(px(9.)).text_size(px(12.5)).child(div().w(px(14.)).flex_none().text_color(t.faint).child(format!("{}", i + 1))).child(div().flex_none().text_color(t.soft).child(a["action"].as_str().unwrap_or_default().replace('_', " "))).child(div().min_w_0().truncate().text_color(t.muted).child(one_line(detail, 80)))
            })));
        } else if matches!(act, Act::Server | Act::Other)
            && let Some(map) = c.input.as_object().filter(|m| !m.is_empty())
        {
            col = col.child(div().px(px(13.)).flex().flex_col().gap(px(3.)).children(map.iter().take(6).map(|(k, v)| {
                let value = v.as_str().map_or_else(|| v.to_string(), str::to_string);
                div().flex().gap(px(10.)).text_size(px(12.5)).line_height(px(19.)).child(div().w(px(92.)).flex_none().truncate().text_color(t.muted).child(k.replace('_', " "))).child(div().flex_1().min_w_0().truncate().text_color(t.text).child(one_line(&value, 160)))
            })));
        }
        if !f.out.is_empty() {
            col = col.child(self.output(&f.out, &every, all, failed, cx));
        }
        col.into_any_element()
    }

    /// Printed output, cut until it is asked for. A failure ends with what
    /// went wrong, so its end is shown and not its start.
    fn output(&self, out: &str, every: &str, all: bool, failed: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let n = out.lines().count();
        let shown = if all { 400 } else { 12 };
        let skip = if failed { n.saturating_sub(shown) } else { 0 };
        let text = out.lines().skip(skip).take(shown).map(|l| if l.len() > 600 { one_line(l, 600) } else { l.replace('\t', "    ") }).collect::<Vec<_>>().join("\n");
        div()
            .flex()
            .flex_col()
            .child(div().px(px(13.)).font_family("Geist Mono").text_size(px(12.)).line_height(px(19.)).text_color(t.muted).child(text))
            .when(n > shown && !all, |d| d.child(self.more(every.to_string(), n - shown, cx)))
            .into_any_element()
    }

    /// The line a finished turn's work folds into.
    pub(crate) fn render_worked(&self, s: &Session, key: String, open: bool, secs: u64, calls: &[&ToolCall], cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let mut acts: Vec<Act> = vec![];
        for c in calls {
            let act = act_of(c, s.details.get(&c.id));
            let act = if act == Act::New { Act::Edit } else { act };
            if !acts.contains(&act) {
                acts.push(act);
            }
        }
        let _ = acts;
        div()
            .id(SharedString::from(key.clone()))
            .h(px(28.))
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .text_size(px(13.5))
            .text_color(t.muted)
            .hover(|d| d.text_color(t.text))
            .child(if secs > 0 { crate::tf!("Worked for {n}", n = whole_span(secs)) } else { tr("Worked") })
            .child(icon(if open { "chevron-up" } else { "chevron-down" }, 13., t.faint))
            .on_click(self.flip(key, cx))
            .into_any_element()
    }

    /// Who works right now, and what it is doing.
    pub(crate) fn render_status(&self, s: &Session, cx: &mut Context<Self>) -> AnyElement {
        let actor = self.sub_open_face().map(|(_, name)| name).unwrap_or_else(|| "Vouy".into());
        let turn_items = s.items.iter().rev().take_while(|i| !matches!(i, Item::User { .. }));
        let mut live_tool: Option<(String, String)> = None;
        let mut steps = 0usize;
        for item in turn_items {
            if let Item::Tool(c) = item {
                steps += 1;
                if live_tool.is_none() && c.running() {
                    live_tool = Some((c.name.clone(), subject_of(c)));
                }
            }
        }
        let words = crate::ui::creative_status(
            &actor,
            live_tool.as_ref().map(|(n, d)| (n.as_str(), d.as_str())),
            None,
            steps,
        );
        div()
            .flex()
            .items_center()
            .child(crate::ui::working_indicator("chat-working", words, cx))
            .into_any_element()
    }

    /// A plan that stopped halfway, with a way to go on.
    pub(crate) fn render_continue(&self, s: &Session, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.sub_session().is_some() || !s.loaded {
            return None;
        }
        // Only the newest turn's plan can be continued.
        let entries = s.items.iter().rev().take_while(|i| !matches!(i, Item::User { .. })).find_map(|i| if let Item::Plan(e) = i { Some(e) } else { None })?;
        let next = entries.iter().find(|e| e.status != "completed")?;
        let done = entries.iter().filter(|e| e.status == "completed").count();
        let t = *Theme::get(cx);
        Some(
            div()
                .pt(px(14.))
                .child(
                    card(&t)
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .pl(px(14.))
                        .pr(px(10.))
                        .py(px(10.))
                        .child(icon("plan", 16., t.step_agent))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(t.text).child(crate::tf!("{done} of {total} steps done", done = done, total = entries.len())))
                                .child(div().truncate().text_size(px(12.5)).text_color(t.muted).child(crate::tf!("Next: {step}", step = next.content))),
                        )
                        .child(crate::ui::button("plan-continue", tr("Continue"), true, cx).on_click(cx.listener(|this, _, _, cx| this.send("Continue the plan".into(), cx)))),
                )
                .into_any_element(),
        )
    }

    pub(crate) fn render_thought(&self, s: &Session, idx: usize, text: &str, done: bool, secs: u64, started: Instant, rail: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let key = format!("th-{}-{idx}", s.id);
        let open = self.open_tools.contains(&key);
        let body = text.trim();
        let live = !done && s.running;
        let (verb, object) = if live {
            let last = body.rsplit(['\n', '.']).map(str::trim).find(|l| l.chars().count() > 12).unwrap_or_default();
            (tr("Thinking"), one_line(last.trim_start_matches(['*', '#', '-', ' ']), 80).replace("**", ""))
        } else if secs > 0 {
            (crate::tf!("Thought for {n}", n = whole_span(secs)), String::new())
        } else {
            (tr("Thought for a moment"), String::new())
        };
        let mut step = Step::new(format!("st-{key}"), Act::Think, &t).words(verb, String::new()).live(live);
        let _ = started;
        if live {
            if !object.is_empty() && !open {
                step = step.right(div().max_w(px(360.)).min_w_0().truncate().text_size(px(12.5)).text_color(t.faint).child(object));
            }
        }
        if !body.is_empty() {
            step = step.opens(open);
            if open {
                let every = format!("all-{key}");
                let long = body.chars().count() > 1200 && !self.open_tools.contains(&every);
                let shown: String = if long { body.chars().take(1200).collect() } else { body.to_string() };
                step = step.body(
                    div()
                        .w_full()
                        .min_w_0()
                        .pl(px(12.))
                        .border_l_2()
                        .border_color(t.hover)
                        .flex()
                        .flex_col()
                        .child(crate::markdown::render_quiet(&shown, &t, 13.))
                        .when(long, |d| d.child(self.more(every, body[shown.len()..].lines().count().max(1), cx))),
                );
            }
        }
        step.draw(rail, t, self.flip(key, cx))
    }

    pub(crate) fn render_plan(&self, s: &Session, idx: usize, entries: &[PlanEntry], rail: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let key = format!("shut-plan-{}-{idx}", s.id);
        let open = !self.open_tools.contains(&key);
        let done = entries.iter().filter(|e| e.status == "completed").count();
        let step = Step::new(format!("st-{key}"), Act::Plan, &t)
            .words(tr("Plan"), String::new())
            .right(detail_text(crate::tf!("{done} of {total}", done = done, total = entries.len()), &t))
            .opens(open);
        let step = if !open {
            step
        } else {
            step.body(card(&t).px(px(13.)).py(px(9.)).children(entries.iter().map(|e| {
                let (mark, color, words) = match e.status.as_str() {
                    "completed" => ("check-circle", t.muted, t.muted),
                    "in_progress" => ("run-node", t.text, t.text),
                    _ => ("circle", t.faint, t.soft),
                };
                let live = e.status == "in_progress" && s.running;
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .py(px(3.))
                    .child(div().h(px(20.)).flex().items_center().when(live, |d| d.opacity(0.4 + 0.6 * pulse())).child(icon(mark, 15., color)))
                    .child(div().flex_1().min_w_0().text_size(px(13.)).line_height(px(20.)).text_color(words).when(e.status == "in_progress", |d| d.font_weight(FontWeight::MEDIUM)).child(e.content.clone()))
            })))
        };
        step.draw(rail, t, self.flip(key, cx))
    }

    /// The end of a turn that changed files: what changed, with a way to look
    /// at it and to take it back. `list` holds the files with what happened to
    /// them, `undo` the button of the checkpoint, if there is one.
    pub(crate) fn render_changes(&self, s: &Session, items: &[Item], key: &str, list: &[(String, &'static str)], undone: bool, last: bool, undo: Option<AnyElement>, notes: Vec<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let edits = edited(items);
        let count = |path: &str| edits.iter().find(|(p, ..)| p == path || p.ends_with(&format!("/{path}")) || path.ends_with(&format!("/{p}"))).map(|e| (e.1, e.2));
        let (adds, dels) = list.iter().filter_map(|f| count(&f.0)).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        let n = list.len();
        // The newest turn shows its files. Older ones show them when asked.
        let fold = if last { format!("shut-{key}") } else { key.to_string() };
        let open = self.open_tools.contains(&fold) != last;
        let every = format!("all-{key}");
        let shown = if self.open_tools.contains(&every) { n.min(100) } else { 4 };
        let title = match (undone, n) {
            (true, _) => tr("Undone"),
            (_, 1) => tr("1 file changed"),
            _ => crate::tf!("{n} files changed", n = n),
        };
        let toggle = fold.clone();
        card(&t)
            .rounded(px(16.))
            .child(
                div()
                    .h(px(46.))
                    .pl(px(14.))
                    .pr(px(9.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .id(SharedString::from(fold.clone()))
                            .flex_1()
                            .min_w_0()
                            .h(px(30.))
                            .flex()
                            .items_center()
                            .gap(px(9.))
                            .cursor_pointer()
                            .rounded(px(8.))
                            .tab_index(0)
                            .focus_visible(|s| s.bg(t.hover))
                            .child(icon("diff", 16., t.step_edit))
                            .child(div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(t.text).child(title))
                            .when(adds + dels > 0 && !undone, |d| d.child(counts(adds, dels, &t)))
                            .child(icon(if open { "chevron-up" } else { "chevron-down" }, 12., t.faint))
                            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                                this.pending_composer_focus |= !matches!(ev, gpui::ClickEvent::Keyboard(_));
                                if !this.open_tools.remove(&toggle) {
                                    this.open_tools.insert(toggle.clone());
                                }
                                cx.notify();
                            })),
                    )
                    .children(undo)
                    .when(!undone, |d| d.child(crate::ui::button(SharedString::from(format!("rv-{key}")), tr("Review"), false, cx).h(px(28.)).on_click(cx.listener(|this, _, _, cx| this.open_review(cx))))),
            )
            .when(open, |d| {
                d.child(
                    div().flex().flex_col().px(px(5.)).pb(px(5.)).children(list.iter().take(shown).enumerate().map(|(i, (path, what))| {
                        let link = path.clone();
                        line(format!("fc-{key}-{i}"), file_mark(path, 16., &t), base(path), folder(path, &s.cwd), false, &t)
                            .cursor_pointer()
                            .hover(|s| s.bg(t.hover))
                            .child(match count(path) {
                                Some((a, r)) if a + r > 0 && *what != "Deleted" => counts(a, r, &t).into_any_element(),
                                _ => detail_text(tr(what), &t).into_any_element(),
                            })
                            .on_click(cx.listener(move |this, _, _, cx| this.open_link(format!("vouy-file:{link}"), cx)))
                    }))
                    .when(n > shown, |d| d.child(self.more(every, n - shown, cx))),
                )
            })
            .when(!notes.is_empty(), |d| d.child(div().px(px(14.)).pb(px(12.)).flex().flex_col().gap(px(6.)).children(notes)))
            .into_any_element()
    }

    pub(crate) fn open_review(&mut self, cx: &mut Context<Self>) {
        self.right_tab = crate::app::RightTab::Review;
        if !self.right_panel {
            self.toggle_right_panel(cx);
        } else {
            self.refresh_git(cx);
            cx.notify();
        }
    }
}

/// The files a turn's edit calls touched, with the lines added and removed.
pub(crate) fn edited(items: &[Item]) -> Vec<(String, usize, usize, bool)> {
    let mut out: Vec<(String, usize, usize, bool)> = vec![];
    for i in items {
        let Item::Tool(c) = i else { continue };
        if c.status == "failed" || !(matches!(c.kind.as_str(), "edit" | "delete" | "move") || !c.diffs.is_empty()) {
            continue;
        }
        let path = c.diffs.first().map(|d| d.path.clone()).filter(|p| !p.is_empty()).unwrap_or_else(|| subject_of(c));
        if path.is_empty() {
            continue;
        }
        let f = facts(c, Act::Edit);
        match out.iter_mut().find(|e| e.0 == path) {
            Some(e) => (e.1, e.2, e.3) = (e.1 + f.adds, e.2 + f.dels, c.kind == "delete"),
            None => out.push((path, f.adds, f.dels, c.kind == "delete")),
        }
    }
    out
}

fn server_of(c: &ToolCall, detail: Option<&Detail>) -> String {
    detail.and_then(|d| d.server.clone()).or_else(|| c.name.strip_prefix("mcp__")?.split("__").next().map(str::to_string)).unwrap_or_else(|| c.title.clone())
}

#[allow(dead_code)]
fn shell_text(command: &str, t: &Theme) -> StyledText {
    code_line(command, crate::syntax::Lang::Sh, t)
}

fn code_line(text: &str, lang: crate::syntax::Lang, t: &Theme) -> StyledText {
    let mut st = crate::syntax::State::default();
    let mut runs = vec![];
    for (i, l) in text.split('\n').enumerate() {
        if i > 0 {
            runs.push(gpui::TextRun { len: 1, font: gpui::font("Geist Mono"), color: t.soft, background_color: None, underline: None, strikethrough: None });
        }
        if !l.is_empty() {
            runs.extend(crate::syntax::runs(l, lang, &mut st, t));
        }
    }
    StyledText::new(SharedString::from(text.to_string())).with_runs(runs)
}

fn diff_rows(lines: &[(char, String)], path: &str, t: &Theme) -> gpui::Div {
    let lang = crate::syntax::Lang::from_path(path);
    div().flex().flex_col().font_family("Geist Mono").text_size(px(12.)).line_height(px(20.)).children(lines.iter().map(|(sign, l)| {
        let color = match sign {
            '+' => t.good,
            '-' => t.danger,
            ' ' => gpui::transparent_black(),
            _ => return div().h(px(20.)).px(px(13.)).text_color(t.faint).child("..."),
        };
        let mut text = l.replace('\t', "    ");
        if let Some((i, _)) = text.char_indices().nth(300) {
            text.truncate(i);
        }
        div()
            .h(px(20.))
            .px(px(13.))
            .flex()
            .gap(px(9.))
            .when(*sign != ' ', |d| d.bg(color.opacity(if t.is_dark() { 0.1 } else { 0.09 })))
            .child(div().w(px(8.)).flex_none().text_color(color).child(sign.to_string().trim().to_string()))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(code_line(&text, lang, t)))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(name: &str, kind: &str, input: Value) -> ToolCall {
        ToolCall { id: name.into(), name: name.into(), title: String::new(), kind: kind.into(), status: "completed".into(), input, output: String::new(), diffs: vec![], locations: vec![] }
    }

    #[test]
    fn every_engine_ends_up_with_the_same_steps() {
        let of = |n: &str, k: &str, i: Value| act_of(&call(n, k, i), None);
        assert_eq!(of("read_file", "read", json!({})), Act::Read);
        assert_eq!(of("Read", "read", json!({})), Act::Read);
        assert_eq!(of("Bash", "execute", json!({"command": "ls"})), Act::Run);
        assert_eq!(of("glob_files", "read", json!({})), Act::Find);
        assert_eq!(of("WebSearch", "search", json!({"query": "a"})), Act::Web);
        assert_eq!(of("mcp__github__create_issue", "other", json!({})), Act::Server);
        assert_eq!(of("computer_use", "other", json!({"action": "key"})), Act::Computer);
        assert_eq!(subject_of(&call("x", "read", json!({"AbsolutePath": "/a/b.rs"}))), "/a/b.rs");
        assert_eq!(brand_mark("claude_ai_GitHub").as_deref(), Some("brands/github"));
    }

    #[test]
    fn reads_what_tools_return() {
        assert_eq!(readable(r#"{"state":"completed","exit_code":0,"output_delta":"a\nb\n"}"#), "a\nb");
        assert_eq!(readable(r#"{"ok":true,"result":"Sent to reader, which"#), "Sent to reader, which");
        assert_eq!(readable("<path>a</path>\n<content>\n1\tx\n</content>"), "1\tx");
        assert_eq!(reason("compiling\nerror: no such crate\ndone", true), "error: no such crate");
        let (hits, n) = hits_in("[grep] 100 files with matches for x (showing 1-2)\n - CHANGELOG.md\n - app/src/main.rs");
        assert_eq!((hits.len(), n, hits[1].path.as_str()), (2, 100, "app/src/main.rs"));
        let (hits, _) = hits_in("src/a.rs:12: let x = 1;");
        assert_eq!(hits, [Hit { path: "src/a.rs".into(), line: Some(12), text: "let x = 1;".into() }]);
    }

    #[test]
    fn finds_the_pages_of_a_search() {
        let l = links_in("1. Rust book\n   https://doc.rust-lang.org/book\n2. [Zig](https://ziglang.org)");
        assert_eq!(l.iter().map(|l| l.title.as_str()).collect::<Vec<_>>(), ["Rust book", "Zig"]);
        let l = links_in(r#"{"results":[{"title":"A","url":"https://a.com/x","age":"3d"}]}"#);
        assert_eq!((l[0].title.as_str(), l[0].age.as_str()), ("A", "3d"));
    }

    #[test]
    fn times_read_well() {
        assert_eq!([span(1.24), span(12.), span(60.), span(75.)], ["1.2s", "12s", "1m", "1m 15s"]);
    }
}
