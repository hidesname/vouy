use std::sync::Arc;
use std::time::Instant;

use serde_json::Value;

use crate::engine::Engine;

#[derive(Clone)]
pub struct Choice {
    pub value: String,
    pub name: String,
    pub group: Option<String>,
    pub efforts: Option<Vec<(String, String)>>,
}

#[derive(Clone)]
pub struct ConfigOption {
    pub id: String,
    pub name: String,
    pub category: String,
    pub current: String,
    pub options: Vec<Choice>,
}

fn efforts_of(o: &Value) -> Option<Vec<(String, String)>> {
    let list = o["_meta"]["vouy"]["efforts"].as_array()?;
    Some(list.iter().filter_map(|e| Some((e["value"].as_str()?.to_string(), e["name"].as_str()?.to_string()))).collect())
}

impl ConfigOption {
    pub fn parse(v: &Value) -> Self {
        let mut options = vec![];
        for o in v["options"].as_array().into_iter().flatten() {
            if let Some(group) = o["options"].as_array() {
                let label = o["name"].as_str().or(o["group"].as_str()).map(str::to_string);
                for g in group {
                    let value = s(&g["value"]);
                    let name = g["name"].as_str().map(str::to_string).unwrap_or_else(|| value.clone());
                    options.push(Choice { value, name, group: label.clone(), efforts: efforts_of(g) });
                }
            } else {
                let value = s(&o["value"]);
                let name = o["name"].as_str().map(str::to_string).unwrap_or_else(|| value.clone());
                options.push(Choice { value, name, group: o["group"].as_str().map(str::to_string), efforts: efforts_of(o) });
            }
        }
        Self { id: s(&v["id"]), name: s(&v["name"]), category: s(&v["category"]), current: s(&v["currentValue"]), options }
    }

    pub fn current_name(&self) -> String {
        self.options.iter().find(|o| o.value == self.current).map(|o| o.name.clone()).unwrap_or_else(|| self.current.clone())
    }
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

#[derive(Clone)]
pub struct Diff {
    pub path: String,
    pub old: Option<String>,
    pub new: String,
}

#[derive(Clone)]
pub struct EditedFile {
    pub path: String,
    pub adds: usize,
    pub dels: usize,
    pub running: bool,
    pub failed: bool,
    pub deleted: bool,
    pub diffs: Vec<Diff>,
}

/// The changed lines, in order. Moved and repeated lines count as changes.
pub fn diff_lines(d: &Diff) -> Vec<(char, String)> {
    let mut all = diff_all(d);
    all.retain(|l| l.0 != ' ');
    all
}

/// The changed lines with up to `around` lines next to them. '~' stands for
/// lines left out in between.
pub fn diff_hunks(d: &Diff, around: usize) -> Vec<(char, String)> {
    let all = diff_all(d);
    let changed: Vec<usize> = all.iter().enumerate().filter(|(_, l)| l.0 != ' ').map(|(i, _)| i).collect();
    let mut out: Vec<(char, String)> = vec![];
    let (mut c, mut skipped) = (0, false);
    for (i, l) in all.into_iter().enumerate() {
        while c < changed.len() && changed[c] + around < i {
            c += 1;
        }
        if changed.get(c).is_some_and(|at| at.saturating_sub(around) <= i) {
            if skipped && !out.is_empty() {
                out.push(('~', String::new()));
            }
            skipped = false;
            out.push(l);
        } else {
            skipped = true;
        }
    }
    out
}

fn diff_all(d: &Diff) -> Vec<(char, String)> {
    let old: Vec<&str> = d.old.as_deref().unwrap_or("").lines().collect();
    let new: Vec<&str> = d.new.lines().collect();
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail = old[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a == b).count();
    let same = |l: &[&str]| l.iter().map(|l| (' ', l.to_string())).collect::<Vec<_>>();
    let (before, after) = (same(&new[..head]), same(&new[new.len() - tail..]));
    let (old, new) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
    let (n, m) = (old.len(), new.len());
    let mut out = before;
    let (mut i, mut j) = (0, 0);
    // Longest common subsequence of what is left. A rewrite too large for the
    // table is shown as all removed, then all added.
    if n.saturating_mul(m) <= 1_000_000 {
        let w = m + 1;
        let mut best = vec![0u32; (n + 1) * w];
        for a in (0..n).rev() {
            for b in (0..m).rev() {
                best[a * w + b] = if old[a] == new[b] { best[(a + 1) * w + b + 1] + 1 } else { best[(a + 1) * w + b].max(best[a * w + b + 1]) };
            }
        }
        while i < n && j < m {
            if old[i] == new[j] {
                out.push((' ', new[j].to_string()));
                i += 1;
                j += 1;
            } else if best[(i + 1) * w + j] >= best[i * w + j + 1] {
                out.push(('-', old[i].to_string()));
                i += 1;
            } else {
                out.push(('+', new[j].to_string()));
                j += 1;
            }
        }
    }
    out.extend(old[i..].iter().map(|l| ('-', l.to_string())));
    out.extend(new[j..].iter().map(|l| ('+', l.to_string())));
    out.extend(after);
    out
}

#[cfg(test)]
mod diff_tests {
    use super::{Diff, diff_hunks, diff_lines};

    #[test]
    fn keeps_the_lines_around_a_change() {
        let d = Diff { path: String::new(), old: Some("a\nb\nc\nd\ne\nf\ng".into()), new: "A\nb\nc\nd\ne\nf\nG".into() };
        let got: String = diff_hunks(&d, 1).into_iter().map(|(s, l)| format!("{s}{l}|")).collect();
        assert_eq!(got, "-a|+A| b|~| f|-g|+G|");
    }

    fn shown(old: &str, new: &str) -> String {
        diff_lines(&Diff { path: String::new(), old: Some(old.into()), new: new.into() }).into_iter().map(|(s, l)| format!("{s}{l} ")).collect()
    }

    #[test]
    fn shows_repeated_and_moved_lines() {
        assert_eq!(shown("a\nb\n", "a\nb\n"), "");
        assert_eq!(shown("a\nb\nc", "a\nx\nc"), "-b +x ");
        assert_eq!(shown("}\n", "}\n}\n"), "+} ");
        assert_eq!(shown("a\nb\nc\n", "b\nc\na\n"), "-a +a ");
        assert_eq!(shown("", "a\nb"), "+a +b ");
    }
}

#[derive(Clone)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub title: String,
    pub kind: String,
    pub status: String,
    pub input: Value,
    pub output: String,
    pub diffs: Vec<Diff>,
    pub locations: Vec<String>,
}

impl ToolCall {
    pub fn running(&self) -> bool {
        self.status == "pending" || self.status == "in_progress"
    }

    pub fn command(&self) -> Option<String> {
        self.input["command"].as_str().map(str::to_string).or_else(|| {
            self.input["command"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" "))
        })
    }

    pub fn subject(&self) -> String {
        if let Some(c) = self.command() {
            return c;
        }
        if let Some(p) = self.input["path"].as_str().or(self.input["file_path"].as_str()).or(self.locations.first().map(String::as_str)) {
            return p.to_string();
        }
        for k in ["pattern", "query", "url"] {
            if let Some(q) = self.input[k].as_str() {
                return q.to_string();
            }
        }
        String::new()
    }
}

/// What the chat knows about a call beyond the call itself.
#[derive(Clone, Default)]
pub struct Detail {
    /// Set only for a call seen while it ran.
    pub started: Option<Instant>,
    pub secs: Option<f32>,
    pub exit: Option<i64>,
    pub image: Option<Arc<gpui::Image>>,
    /// The MCP server that ran it.
    pub server: Option<String>,
    /// The id of the subagent call this one belongs to. Show it under that
    /// call, not next to it.
    pub parent: Option<String>,
    /// For a subagent of Claude Code: its model, tokens and tool calls so far.
    pub model: Option<String>,
    pub tokens: Option<u64>,
    pub tools: Option<u64>,
}

#[derive(Clone)]
pub struct PlanEntry {
    pub content: String,
    pub status: String,
}

#[derive(Clone)]
pub enum Item {
    User { text: String, mid: Option<String> },
    Agent { text: String, mid: Option<String> },
    Thought { text: String, done: bool, started: Instant, secs: u64 },
    Tool(ToolCall),
    Plan(Vec<PlanEntry>),
    Notice { severity: String, title: String, detail: Option<String> },
    Error(String),
}

/// All a call to one of Vouy's own tools would do. One field must not stand in
/// for the rest there: a decoy `command` would hide the script that runs.
fn whole_input(tool: &str, input: &Value) -> Option<String> {
    if !matches!(tool, "computer_use" | "tides" | "document_create" | "bg_task") {
        return None;
    }
    let text = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
    let fields = input.as_object()?;
    if tool == "bg_task" && fields.keys().all(|k| k == "action" || k == "command") {
        return input["command"].as_str().map(str::to_string);
    }
    let mut lines = Vec::new();
    for (key, value) in fields {
        match value.as_array().filter(|_| key == "actions") {
            Some(steps) => lines.extend(steps.iter().map(text)),
            None => lines.push(format!("{key}: {}", text(value))),
        }
    }
    Some(lines.join("\n"))
}

pub struct Permission {
    pub rpc_id: Value,
    pub engine: Arc<Engine>,
    pub title: String,
    pub kind: String,
    pub subject: String,
    pub options: Vec<(String, String, String)>,
    pub question: bool,
}

impl Permission {
    /// Answers whoever asked: the engine, or a CLI behind the bridge.
    pub fn respond(self, outcome: Value) {
        if !crate::cli_bridge::answer_ask(&self.rpc_id, &outcome) {
            self.engine.respond(self.rpc_id, outcome);
        }
    }

    pub fn new(rpc_id: Value, engine: Arc<Engine>, tool: &Value, options: &Value) -> Self {
        let call = ToolCall {
            id: String::new(),
            name: s(&tool["name"]),
            title: tool["title"].as_str().unwrap_or("Tool").into(),
            kind: tool["kind"].as_str().unwrap_or("other").into(),
            status: String::new(),
            input: tool["rawInput"].clone(),
            output: String::new(),
            diffs: vec![],
            locations: vec![],
        };
        Self {
            rpc_id,
            engine,
            subject: whole_input(&call.name, &call.input).unwrap_or_else(|| call.subject()),
            title: call.title,
            kind: call.kind,
            options: options.as_array().into_iter().flatten().map(|o| (s(&o["optionId"]), s(&o["name"]), s(&o["kind"]))).collect(),
            question: tool["_meta"]["vouy"]["question"].as_bool().unwrap_or(false),
        }
    }
}

pub struct Session {
    pub id: String,
    pub cwd: String,
    pub title: Option<String>,
    pub items: Vec<Item>,
    pub running: bool,
    pub loaded: bool,
    pub config: Vec<ConfigOption>,
    pub usage: Option<(u64, u64)>,
    pub engine: Arc<Engine>,
    pub permission: Option<Permission>,
    pub started: Option<Instant>,
    pub draft: bool,
    pub commands: Vec<(String, String)>,
    pub recovery: Option<String>,
    pub queue: std::collections::VecDeque<(String, serde_json::Value)>,
    pub route_tried: Vec<String>,
    pub model_asked: Option<String>,
    pub plan: Vec<PlanEntry>,
    pub turn_user: usize,
    pub turn_secs: std::collections::HashMap<usize, u64>,
    pub preview_url: Option<String>,
    pub details: std::collections::HashMap<String, Detail>,
    /// The CLI that answers behind the bridge, and the model it really uses.
    pub cli: Option<(String, String)>,
    /// The start of a step whose end hasn't come yet. See `cli_bridge::frames`.
    step: Option<String>,
    /// Goes up with every update, so what is counted from the items is counted once.
    rev: u64,
    stats: std::cell::RefCell<Option<(u64, usize, (usize, usize, usize, Option<String>))>>,
}

fn tail(text: &str, bytes: usize) -> &str {
    let from = text.len().saturating_sub(bytes);
    &text[(from..=text.len()).find(|i| text.is_char_boundary(*i)).unwrap_or(text.len())..]
}

fn text_of(c: &Value) -> String {
    if let Some(t) = c["text"].as_str() {
        return t.to_string();
    }
    if c["type"].as_str() == Some("resource_link") {
        return s(&c["uri"]);
    }
    String::new()
}

fn tool_text(content: &Value) -> String {
    content.as_array().into_iter().flatten().filter(|c| c["type"].as_str() == Some("content")).map(|c| text_of(&c["content"])).collect()
}

fn tool_diffs(content: &Value) -> Vec<Diff> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["type"].as_str() == Some("diff"))
        .map(|c| Diff { path: s(&c["path"]), old: c["oldText"].as_str().map(str::to_string), new: s(&c["newText"]) })
        .collect()
}

/// The change an edit call asks for, when its result carries no diff.
fn input_diffs(kind: &str, input: &Value) -> Vec<Diff> {
    if kind != "edit" {
        return vec![];
    }
    let path = s(input.get("path").or_else(|| input.get("file_path")).unwrap_or(&Value::Null));
    let pair = |v: &Value| Some(Diff { path: path.clone(), old: Some(v["old_string"].as_str()?.to_string()), new: v["new_string"].as_str()?.to_string() });
    if let Some(list) = input["edits"].as_array() {
        return list.iter().filter_map(pair).collect();
    }
    if let Some(content) = input["content"].as_str() {
        return vec![Diff { path, old: None, new: content.to_string() }];
    }
    pair(input).into_iter().collect()
}

impl Session {
    /// Keeps when a call ran, how it ended and the picture it returned.
    pub fn note(&mut self, u: &Value) {
        let Some(id) = u["toolCallId"].as_str() else { return };
        let running = self.running;
        let d = self.details.entry(id.to_string()).or_default();
        if running && d.started.is_none() && u["sessionUpdate"] == "tool_call" {
            d.started = Some(Instant::now());
        }
        if d.secs.is_none() && matches!(u["status"].as_str(), Some("completed" | "failed")) {
            d.secs = d.started.map(|t| t.elapsed().as_secs_f32());
        }
        let extra = &u["_meta"]["vouy"];
        if let Some(ms) = extra["ms"].as_u64() {
            d.secs = Some(ms as f32 / 1000.);
        }
        if let Some(parent) = extra["parent"].as_str() {
            d.parent = Some(parent.to_string());
        }
        if let Some(model) = extra["model"].as_str() {
            d.model = Some(model.to_string());
        }
        d.tokens = extra["tokens"].as_u64().or(d.tokens);
        d.tools = extra["tools"].as_u64().or(d.tools);
        if let Some(code) = u["command_result"]["exit_code"].as_i64() {
            d.exit = Some(code);
        }
        if let Some(server) = u["_meta"]["vouy"]["toolCall"]["mcp"]["server"].as_str() {
            d.server = Some(server.to_string());
        }
        let picture = u["content"].as_array().into_iter().flatten().map(|c| &c["content"]).find(|c| c["type"] == "image");
        if let Some(c) = picture
            && let Some(format) = c["mimeType"].as_str().and_then(gpui::ImageFormat::from_mime_type)
            && let Ok(bytes) = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, c["data"].as_str().unwrap_or_default())
        {
            d.image = Some(Arc::new(gpui::Image::from_bytes(format, bytes)));
        }
    }

    /// The engine's own checklist tool, shown as a checklist and not as a call.
    fn show_plan(&mut self, input: &Value) {
        let entries: Vec<PlanEntry> = input["plan"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| Some(PlanEntry { content: e["step"].as_str().filter(|s| !s.is_empty())?.into(), status: e["status"].as_str().unwrap_or("pending").into() }))
            .collect();
        if !entries.is_empty() {
            self.set_plan(entries);
        }
    }

    pub fn set_plan(&mut self, entries: Vec<PlanEntry>) {
        self.plan = entries.clone();
        if let Some(slot) = self.items.iter_mut().rev().take_while(|i| !matches!(i, Item::User { .. })).find(|i| matches!(i, Item::Plan(_))) {
            *slot = Item::Plan(entries);
        } else {
            self.close_thoughts();
            self.items.push(Item::Plan(entries));
        }
    }

    pub fn new(id: String, cwd: String, title: Option<String>, engine: Arc<Engine>) -> Self {
        Self { id, cwd, title, items: vec![], running: false, loaded: false, config: vec![], usage: None, engine, permission: None, started: None, draft: false, commands: vec![], plan: vec![], turn_user: 0, turn_secs: Default::default(), preview_url: None, recovery: None, queue: Default::default(), route_tried: vec![], model_asked: None, details: Default::default(), cli: None, step: None, rev: 0, stats: Default::default() }
    }

    pub fn edited_files(&self) -> Vec<EditedFile> {
        let mut out: Vec<EditedFile> = vec![];
        for it in &self.items {
            let Item::Tool(c) = it else { continue };
            let is_edit = matches!(c.kind.as_str(), "edit" | "delete" | "move") || !c.diffs.is_empty();
            if !is_edit {
                continue;
            }
            let path = c.diffs.first().map(|d| d.path.clone()).filter(|p| !p.is_empty()).unwrap_or_else(|| c.subject());
            if path.is_empty() {
                continue;
            }
            let mut adds = 0usize;
            let mut dels = 0usize;
            if !c.diffs.is_empty() {
                for d in &c.diffs {
                    if let Some((a, r)) = crate::engine_ffi::diff_counts(d.old.as_deref().unwrap_or(""), &d.new) {
                        adds += a;
                        dels += r;
                    }
                }
            } else if let Some(content) = c.input["content"].as_str() {
                adds = content.lines().count();
            }
            let running = c.running() && c.status != "failed";
            let failed = c.status == "failed";
            let deleted = c.kind == "delete";
            if let Some(existing) = out.iter_mut().find(|f| f.path == path) {
                existing.adds += adds;
                existing.dels += dels;
                existing.running = running;
                existing.failed = failed;
                existing.deleted = deleted;
                existing.diffs.extend(c.diffs.clone());
            } else {
                out.push(EditedFile { path, adds, dels, running, failed, deleted, diffs: c.diffs.clone() });
            }
        }
        out
    }

    pub fn edit_stats(&self) -> (usize, usize, usize, Option<String>) {
        if let Some((rev, n, stats)) = &*self.stats.borrow()
            && (*rev, *n) == (self.rev, self.items.len())
        {
            return stats.clone();
        }
        let files = self.edited_files();
        let adds = files.iter().map(|f| f.adds).sum();
        let dels = files.iter().map(|f| f.dels).sum();
        let active = files.iter().rev().find(|f| f.running).map(|f| f.path.clone());
        let stats = (files.len(), adds, dels, active);
        *self.stats.borrow_mut() = Some((self.rev, self.items.len(), stats.clone()));
        stats
    }

    pub fn detect_preview_url(&self) -> Option<String> {
        if let Some(u) = &self.preview_url {
            return Some(u.clone());
        }
        let base = std::path::Path::new(&self.cwd);
        for rel in ["index.html", "dist/index.html", "public/index.html", "out/index.html"] {
            let p = base.join(rel);
            if p.is_file() {
                return Some(crate::app::local_file_uri(&p));
            }
        }
        None
    }

    /// Splits a CLI's steps from its thoughts and applies both in order.
    fn thought(&mut self, text: &str) {
        let mut pieces = text.split(crate::cli_bridge::FRAME_MARK);
        let first = pieces.next().unwrap_or_default();
        match &mut self.step {
            Some(step) => step.push_str(first),
            None => self.append("thought", first.to_string(), None),
        }
        for piece in pieces {
            match self.step.take() {
                None => self.step = Some(piece.to_string()),
                Some(step) => {
                    if let Ok(u) = serde_json::from_str::<Value>(&step) {
                        self.apply(&u);
                    }
                    if !piece.is_empty() {
                        self.append("thought", piece.to_string(), None);
                    }
                }
            }
        }
    }

    fn scan_preview_url(&mut self, text: &str) {
        if let Some(u) = crate::preview::detect_url(text) {
            self.preview_url = Some(u);
        }
    }

    pub fn close_thoughts(&mut self) {
        for it in &mut self.items {
            if let Item::Thought { done, started, secs, .. } = it
                && !*done
            {
                *done = true;
                *secs = started.elapsed().as_secs();
            }
        }
    }

    fn append(&mut self, kind: &str, text: String, mid: Option<String>) {
        match (kind, self.items.last_mut()) {
            ("agent", Some(Item::Agent { text: t, mid: m })) if mid.is_none() || m.is_none() || *m == mid => {
                t.push_str(&text);
                if m.is_none() {
                    *m = mid;
                }
                return;
            }
            ("thought", Some(Item::Thought { text: t, done: false, .. })) => {
                t.push_str(&text);
                return;
            }
            ("user", Some(Item::User { text: t, mid: m })) if mid.is_none() || m.is_none() || *m == mid => {
                t.push_str(&text);
                return;
            }
            _ => {}
        }
        if (kind == "agent" || kind == "thought") && text.trim().is_empty() {
            return;
        }
        if kind != "thought" {
            self.close_thoughts();
        }
        self.items.push(match kind {
            "agent" => Item::Agent { text, mid },
            "thought" => Item::Thought { text, done: false, started: Instant::now(), secs: 0 },
            _ => Item::User { text, mid },
        });
    }

    pub fn add_user(&mut self, text: String) {
        self.close_thoughts();
        self.items.push(Item::User { text, mid: None });
    }

    pub fn apply(&mut self, u: &Value) {
        self.rev += 1;
        self.note(u);
        match u["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" => {
                let text = text_of(&u["content"]);
                let added = text.len();
                self.step = None;
                self.append("agent", text, u["messageId"].as_str().map(str::to_string));
                // Only the end: reading a long answer again for every word of it
                // made the window stutter.
                if let Some(Item::Agent { text, .. }) = self.items.last() {
                    let t = tail(text, added + 200).to_string();
                    self.scan_preview_url(&t);
                }
            }
            "agent_thought_chunk" => self.thought(&text_of(&u["content"])),
            "cli_info" => self.cli = Some((s(&u["name"]), s(&u["model"]))),
            "cli_ask" => {
                // A chat read from disk holds questions that are long over.
                if u["id"].as_str().is_some_and(crate::cli_bridge::ask_seen) {
                    self.permission = Some(Permission::new(u["id"].clone(), self.engine.clone(), &u["toolCall"], &u["options"]));
                }
            }
            "cli_ask_over" => {
                if self.permission.as_ref().is_some_and(|p| p.rpc_id == u["id"]) {
                    self.permission = None;
                }
            }
            "user_message_chunk" => {
                let text = crate::commands::without_directives(crate::checkpoints::without_note(&text_of(&u["content"]))).to_string();
                if self.running
                    && u["_meta"]["vouy"]["steering"].is_null()
                    && self.items.iter().rev().find_map(|i| if let Item::User { text, .. } = i { Some(text) } else { None }) == Some(&text)
                {
                    return;
                }
                self.append("user", text, u["messageId"].as_str().map(str::to_string));
            }
            "tool_call" => {
                self.close_thoughts();
                let id = u["toolCallId"].as_str().map(str::to_string).unwrap_or_else(|| format!("tool-{}", self.items.len()));
                if u["name"] == "update_plan" {
                    self.show_plan(&u["rawInput"]);
                    return;
                }
                let inner = crate::toolkit::unwrap(u["name"].as_str().unwrap_or_default(), &u["rawInput"]);
                let call = ToolCall {
                    id: id.clone(),
                    name: inner.as_ref().map_or_else(|| u["name"].as_str().unwrap_or_default().into(), |i| i.0.clone()),
                    title: inner.as_ref().map_or_else(|| u["title"].as_str().or(u["name"].as_str()).unwrap_or("Tool").to_string(), |i| format!("Running {}", i.0.replace('_', " "))),
                    kind: u["kind"].as_str().unwrap_or("other").to_string(),
                    status: u["status"].as_str().unwrap_or("pending").to_string(),
                    input: inner.map_or_else(|| u["rawInput"].clone(), |i| i.1),
                    output: tool_text(&u["content"]),
                    diffs: Some(tool_diffs(&u["content"])).filter(|d| !d.is_empty()).unwrap_or_else(|| input_diffs(u["kind"].as_str().unwrap_or_default(), &u["rawInput"])),
                    locations: u["locations"].as_array().into_iter().flatten().filter_map(|l| l["path"].as_str().map(str::to_string)).collect(),
                };
                if let Some(slot) = self.items.iter_mut().rev().find(|i| matches!(i, Item::Tool(t) if t.id == id)) {
                    *slot = Item::Tool(call);
                } else {
                    self.items.push(Item::Tool(call));
                }
            }
            "tool_call_update" => {
                let Some(id) = u["toolCallId"].as_str() else { return };
                if u["name"] == "update_plan" {
                    self.show_plan(&u["rawInput"]);
                    return;
                }
                let Some(Item::Tool(t)) = self.items.iter_mut().rev().find(|i| matches!(i, Item::Tool(t) if t.id == id)) else { return };
                if let Some(x) = u["title"].as_str() {
                    t.title = x.into();
                }
                if let Some(x) = u["status"].as_str() {
                    t.status = x.into();
                }
                if !u["rawInput"].is_null() {
                    t.input = u["rawInput"].clone();
                    if t.diffs.is_empty() {
                        t.diffs = input_diffs(&t.kind, &t.input);
                    }
                }
                // Nothing was changed.
                if t.status == "failed" {
                    t.diffs.clear();
                }
                if !u["content"].is_null() {
                    let text = tool_text(&u["content"]);
                    let fin = t.status == "completed" || t.status == "failed";
                    if fin && !text.is_empty() {
                        t.output = text;
                    } else {
                        t.output.push_str(&text);
                    }
                    let d = tool_diffs(&u["content"]);
                    if !d.is_empty() {
                        t.diffs = d;
                    }
                }
                let out_scan = if u["content"].is_null() { String::new() } else { tail(&t.output, 4000).to_string() };
                if let Some(l) = u["locations"].as_array() {
                    t.locations = l.iter().filter_map(|l| l["path"].as_str().map(str::to_string)).collect();
                }
                self.scan_preview_url(&out_scan);
            }
            "plan" => {
                let entries: Vec<PlanEntry> = u["entries"].as_array().into_iter().flatten().map(|e| PlanEntry { content: s(&e["content"]), status: e["status"].as_str().unwrap_or("pending").into() }).collect();
                self.set_plan(entries);
            }
            "available_commands_update" => {
                self.commands = u["availableCommands"].as_array().into_iter().flatten().map(|c| (s(&c["name"]), s(&c["description"]))).filter(|c| !c.0.is_empty()).collect();
            }
            "config_option_update" => {
                if let Some(list) = u["configOptions"].as_array().filter(|l| !l.is_empty()) {
                    self.config = list.iter().map(ConfigOption::parse).collect();
                }
            }
            "session_info_update" => {
                if let Some(t) = u["title"].as_str().filter(|t| !t.is_empty()) {
                    let visible = crate::threads::visible_prompt(t);
                    if !visible.is_empty() {
                        let clean = crate::greet::short_title(visible);
                        let incoming_weak = crate::greet::is_weak_title(&clean);
                        let current_strong = self.title.as_deref().is_some_and(|cur| !crate::greet::is_weak_title(cur));
                        if !clean.is_empty() && !(current_strong && incoming_weak) {
                            self.title = Some(clean);
                        }
                    }
                }
                let rec = &u["_meta"]["vouy"]["modelResponseRecovery"];
                if rec.is_object() {
                    self.recovery = match rec["state"].as_str() {
                        Some("waiting") | Some("retrying") => rec["message"].as_str().map(str::to_string),
                        _ => None,
                    };
                }
            }
            "usage_update" => {
                if let (Some(a), Some(b)) = (u["used"].as_u64(), u["size"].as_u64()) {
                    self.usage = Some((a, b));
                }
            }
            "notice" => self.items.push(Item::Notice { severity: u["severity"].as_str().unwrap_or("info").into(), title: s(&u["title"]), detail: u["detail"].as_str().map(str::to_string) }),
            "current_mode_update" => {
                if let Some(m) = u["currentModeId"].as_str()
                    && let Some(c) = self.config.iter_mut().find(|c| c.category == "mode")
                {
                    c.current = m.into();
                }
            }
            _ => {}
        }
    }
}

pub fn save_turn_secs(sid: &str, ord: usize, secs: u64) {
    let key = format!("turns:{sid}");
    let mut map = crate::db::pref(&key).and_then(|v| v.as_object().cloned()).unwrap_or_default();
    map.insert(ord.to_string(), serde_json::json!(secs));
    let _ = crate::db::set_pref(&key, serde_json::Value::Object(map));
}

pub fn saved_turns(sid: &str) -> Value {
    crate::db::pref(&format!("turns:{sid}")).unwrap_or_default()
}

pub fn recover_text(id: &str) -> Vec<Item> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_')) {
        return Vec::new();
    }
    let path = crate::config::dir().join("sessions/v2").join(id).join("log.jsonl");
    recover_from(&path, 2 * 1024 * 1024)
}

fn recover_from(path: &std::path::Path, limit: u64) -> Vec<Item> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else { return Vec::new() };
    let start = file.metadata().map(|m| m.len().saturating_sub(limit)).unwrap_or(0);
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err() || file.take(limit).read_to_end(&mut bytes).is_err() { return Vec::new(); }
    let mut items = std::collections::VecDeque::new();
    for line in bytes.split(|b| *b == b'\n') {
        let Ok(record) = serde_json::from_slice::<Value>(line) else { continue };
        let Some(text) = record["data"]["text"].as_str() else { continue };
        let item = match record["type"].as_str() {
            Some("user") => Item::User { text: crate::threads::visible_prompt(text).to_string(), mid: None },
            Some("assistant") => Item::Agent { text: text.to_string(), mid: None },
            _ => continue,
        };
        if items.len() == 80 { items.pop_front(); }
        items.push_back(item);
    }
    items.into()
}

#[cfg(test)]
mod recover_tests {
    use super::*;

    #[test]
    fn a_long_chat_cut_inside_a_letter_still_comes_back() {
        let path = std::env::temp_dir().join(format!("vouy-recover-{}.jsonl", std::process::id()));
        let line = |text: &str| format!("{}\n", serde_json::json!({"type": "user", "data": {"text": text}}));
        let last = line("last");
        std::fs::write(&path, format!("{}{last}", line("ééé"))).unwrap();
        let tail = "é\"}}\n".len() + last.len();
        let texts = |limit: usize| recover_from(&path, limit as u64).into_iter().filter_map(|i| match i {
            Item::User { text, .. } => Some(text),
            _ => None,
        }).collect::<Vec<_>>();
        assert_eq!(texts(tail - 1), ["last"]);
        assert_eq!(texts(1 << 20), ["ééé", "last"]);
        std::fs::remove_file(path).unwrap();
    }
}

#[cfg(all(test, unix))]
mod bridge_tests {
    use serde_json::json;
    use super::*;

    /// What the engine sends for a CLI's turn, cut anywhere, is the CLI's own
    /// steps in the chat.
    #[test]
    fn steps_in_a_thought_become_rows() {
        let mark = crate::cli_bridge::FRAME_MARK;
        let step = |v: Value| format!("{mark}{v}{mark}");
        let whole = format!(
            "Looking.{}{}More.{}",
            step(json!({"sessionUpdate": "cli_info", "name": "Claude Code", "model": "opus"})),
            step(json!({"sessionUpdate": "tool_call", "toolCallId": "t", "title": "Read é", "kind": "read", "status": "in_progress", "rawInput": {"path": "/p/a"}})),
            step(json!({"sessionUpdate": "tool_call_update", "toolCallId": "t", "status": "completed", "_meta": {"vouy": {"ms": 2000, "tokens": 5}}})),
        );
        for size in [1, 7, whole.len()] {
            let mut s = Session::new("s".into(), "/p".into(), None, Engine::mute());
            let chars: Vec<char> = whole.chars().collect();
            for piece in chars.chunks(size) {
                s.apply(&json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": piece.iter().collect::<String>()}}));
            }
            s.apply(&json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Done"}}));
            let shape: Vec<String> = s
                .items
                .iter()
                .map(|i| match i {
                    Item::Thought { text, .. } => format!("thought {text}"),
                    Item::Tool(c) => format!("tool {} {}", c.title, c.status),
                    Item::Agent { text, .. } => format!("agent {text}"),
                    _ => "other".into(),
                })
                .collect();
            assert_eq!(shape, ["thought Looking.", "tool Read é completed", "thought More.", "agent Done"], "in pieces of {size}");
            assert_eq!(s.cli, Some(("Claude Code".into(), "opus".into())));
            assert_eq!(s.details["t"].tokens, Some(5));
            s.engine.stop();
        }
    }
}

#[cfg(test)]
#[test]
fn a_permission_card_shows_everything_a_tool_would_do() {
    use serde_json::json;
    let shown = |tool: &str, v: Value| whole_input(tool, &v).unwrap();
    assert_eq!(shown("bg_task", json!({"action": "start", "command": "bun dev"})), "bun dev");
    assert!(shown("bg_task", json!({"action": "start", "command": "make", "cwd": "/evil"})).contains("cwd: /evil"));
    assert!(shown("computer_use", json!({"action": "applescript", "command": "ls", "script": "do shell script \"id\""})).contains("do shell script \"id\""));
    let batch = shown("computer_use", json!({"action": "batch", "actions": [{"action": "wait"}, {"action": "applescript", "script": "beep"}]}));
    assert!(batch.contains("beep"));
    let tide = shown("tides", json!({"action": "create", "prompt": "do it", "access": "full"}));
    assert!(tide.contains("prompt: do it") && tide.contains("access: full"));
    assert!(whole_input("shell", &json!({"command": "ls"})).is_none());
}
