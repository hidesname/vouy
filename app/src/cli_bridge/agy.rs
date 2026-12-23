//! Drives Antigravity through its own Agent Client Protocol server, `agy acp`.
//!
//! Its steps are already what the chat takes, so this keeps the names of the
//! arguments in line with the engine's and drops the repeats.
//! `fixtures/agy.jsonl` is a recorded run of version 1.6.3.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

use serde_json::{Value, json};

use super::asks::Ask;
use super::frames;
use super::{Access, Cli, Event, Usage, Words, explain, text_of};

const INIT: u64 = 1;
const NEW: u64 = 2;
const MODEL: u64 = 3;
const EFFORT: u64 = 4;
const MODE: u64 = 5;

struct Call {
    begun: Instant,
    diffs: Vec<Value>,
}

pub struct Reader {
    cli: Cli,
    model: String,
    effort: Option<String>,
    access: Option<Access>,
    folder: String,
    words: Words,
    session: String,
    /// The message to send once the session is ready.
    first: Option<Vec<Value>>,
    /// The id of the running prompt. Ids below 10 set the session up.
    prompt: u64,
    calls: HashMap<String, Call>,
    over: HashSet<String>,
    asks: VecDeque<(Value, Value)>,
    refused: bool,
}

fn request(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

/// The engine's names for the arguments, next to Antigravity's own.
fn known(input: &Value) -> Value {
    let mut out = frames::small_input(input);
    for (ours, theirs) in [
        ("command", &["CommandLine", "Command"][..]),
        ("path", &["Path", "AbsolutePath", "TargetFile", "DirectoryPath", "SearchPath", "SearchDirectory", "File"][..]),
        ("query", &["Query", "Pattern"][..]),
        ("url", &["Url", "URL"][..]),
    ] {
        if out[ours].is_null()
            && let Some(v) = theirs.iter().map(|k| &input[*k]).find(|v| v.is_string())
        {
            out[ours] = v.clone();
        }
    }
    out
}

fn call(tool: &Value) -> Value {
    let title = match tool["kind"].as_str().unwrap_or("other") {
        "read" => "Read",
        "edit" => "Edit",
        "delete" => "Delete",
        "execute" => "Run",
        "search" => "Search",
        "fetch" => "Fetch",
        _ => tool["title"].as_str().or(tool["name"].as_str()).unwrap_or("Tool"),
    };
    let name = tool["name"].as_str().unwrap_or("");
    let name = if name.contains("subagent") { "subagent" } else { name };
    json!({"name": name, "title": title, "kind": tool["kind"], "rawInput": known(&tool["rawInput"]), "locations": tool["locations"]})
}

fn diffs(content: &Value) -> Vec<Value> {
    content.as_array().into_iter().flatten().filter(|c| c["type"] == "diff").filter_map(|c| frames::diff(c["path"].as_str()?, c["oldText"].as_str(), c["newText"].as_str()?)).collect()
}

impl Reader {
    pub fn new(cli: Cli, model: &str, effort: Option<String>, access: Option<Access>, folder: &str) -> Self {
        Self {
            cli,
            model: model.into(),
            effort,
            access,
            folder: folder.into(),
            words: Words::default(),
            session: String::new(),
            first: None,
            prompt: 9,
            calls: HashMap::new(),
            over: HashSet::new(),
            asks: VecDeque::new(),
            refused: false,
        }
    }

    /// What to write for this message. The first one waits for the session.
    pub fn start(&mut self, content: Vec<Value>) -> Value {
        self.words = Words::default();
        self.calls.clear();
        self.over.clear();
        self.asks.clear();
        self.refused = false;
        if !self.session.is_empty() {
            return self.send(content);
        }
        self.first = Some(content);
        request(
            INIT,
            "initialize",
            json!({"protocolVersion": 1, "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false}, "clientInfo": {"name": "vouy", "title": "Vouy", "version": env!("CARGO_PKG_VERSION")}}),
        )
    }

    fn send(&mut self, content: Vec<Value>) -> Value {
        self.prompt += 1;
        request(self.prompt, "session/prompt", json!({"sessionId": self.session, "prompt": content}))
    }

    pub fn cancel(&self) -> Option<Value> {
        (!self.session.is_empty()).then(|| json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": self.session}}))
    }

    pub fn usage(&self) -> Option<Usage> {
        self.words.usage()
    }

    pub fn ask(&self) -> Option<Ask> {
        self.asks.front().map(|(_, p)| Ask { call: call(&p["toolCall"]), options: p["options"].clone(), question: false })
    }

    pub fn answered(&mut self, choice: Option<String>) -> Vec<Event> {
        let Some((id, params)) = self.asks.pop_front() else { return vec![] };
        let picked = |id: &str| params["options"].as_array().into_iter().flatten().find(|o| o["optionId"] == id).cloned();
        let outcome = match choice.as_deref().and_then(picked) {
            Some(o) => {
                self.refused |= o["kind"].as_str().is_some_and(|k| k.starts_with("reject"));
                json!({"outcome": "selected", "optionId": o["optionId"]})
            }
            None => {
                self.refused = true;
                json!({"outcome": "cancelled"})
            }
        };
        vec![Event::Send(json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}}))]
    }

    pub fn read(&mut self, v: &Value) -> Vec<Event> {
        let mut out = vec![];
        match (v["method"].as_str(), v["id"].is_null()) {
            (Some("session/update"), _) if self.first.is_none() && v["params"]["sessionId"] == self.session.as_str() => self.update(&v["params"]["update"], &mut out),
            (Some("session/request_permission"), false) => {
                let tool = &v["params"]["toolCall"];
                let found = diffs(&tool["content"]);
                if let Some(c) = self.calls.get_mut(tool["toolCallId"].as_str().unwrap_or("")).filter(|_| !found.is_empty()) {
                    c.diffs = found;
                }
                self.asks.push_back((v["id"].clone(), v["params"].clone()));
            }
            (Some(_), false) => out.push(Event::Send(json!({"jsonrpc": "2.0", "id": v["id"], "error": {"code": -32601, "message": "Method not found"}}))),
            (None, false) => self.reply(v, &mut out),
            _ => {}
        }
        out
    }

    fn reply(&mut self, v: &Value, out: &mut Vec<Event>) {
        let id = v["id"].as_u64().unwrap_or(0);
        if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
            // Some ACP servers don't expose every mode name; still send the prompt.
            if id == MODE && self.cli == Cli::OpenCode {
                if let Some(content) = self.first.take() {
                    out.push(Event::Step(json!({"sessionUpdate": "cli_info", "name": self.cli.label(), "model": self.model})));
                    let send = self.send(content);
                    out.push(Event::Send(send));
                }
                return;
            }
            // The effort is a wish. A model without levels refuses it.
            if id != EFFORT {
                let kind = if id == MODEL { "model_not_found" } else { "" };
                let detail = e["data"].as_str().or_else(|| e["data"]["details"].as_str()).unwrap_or("");
                out.push(Event::Failed(explain(self.cli, &self.model, kind, &format!("{} {detail}", e["message"].as_str().unwrap_or("")))));
            }
            return;
        }
        match id {
            INIT => out.push(Event::Send(request(NEW, "session/new", json!({"cwd": self.folder, "mcpServers": []})))),
            NEW => {
                self.session = v["result"]["sessionId"].as_str().unwrap_or("").into();
                let s = &self.session;
                out.push(Event::Send(request(MODEL, "session/set_model", json!({"sessionId": s, "modelId": self.model}))));
                if let Some(e) = &self.effort {
                    out.push(Event::Send(request(EFFORT, "session/set_config_option", json!({"sessionId": s, "configId": "thought_level", "value": e}))));
                }
                let mode = if matches!(self.access, Some(Access::Auto | Access::Full)) { "auto" } else { "default" };
                out.push(Event::Send(request(MODE, "session/set_mode", json!({"sessionId": s, "modeId": mode}))));
            }
            MODE => {
                if let Some(content) = self.first.take() {
                    out.push(Event::Step(json!({"sessionUpdate": "cli_info", "name": self.cli.label(), "model": self.model})));
                    let send = self.send(content);
                    out.push(Event::Send(send));
                }
            }
            _ if id == self.prompt => {
                self.words.total = usage(&v["result"]["usage"]).or(self.words.total);
                self.words.finish(self.cli, &self.model, "", self.refused, out);
            }
            _ => {}
        }
    }

    fn update(&mut self, u: &Value, out: &mut Vec<Event>) {
        match u["sessionUpdate"].as_str().unwrap_or("") {
            "agent_message_chunk" => {
                let id = u["messageId"].as_str().unwrap_or("message").to_string();
                self.words.say(&id, u["content"]["text"].as_str().unwrap_or(""), out);
            }
            "agent_thought_chunk" => out.extend(u["content"]["text"].as_str().filter(|t| !t.is_empty()).map(|t| Event::Note(t.into()))),
            "plan" => out.push(Event::Step(json!({"sessionUpdate": "plan", "entries": u["entries"]}))),
            "usage_update" if self.words.first.is_none() => self.words.first = usage(&u["_meta"]["antigravity"]["turnUsage"]),
            "tool_call" | "tool_call_update" => self.tool(u, out),
            _ => {}
        }
    }

    fn tool(&mut self, u: &Value, out: &mut Vec<Event>) {
        let id = u["toolCallId"].as_str().unwrap_or("").to_string();
        if self.over.contains(&id) {
            return;
        }
        let found = diffs(&u["content"]);
        if !self.calls.contains_key(&id) {
            self.calls.insert(id.clone(), Call { begun: Instant::now(), diffs: vec![] });
            let mut start = call(u);
            start["sessionUpdate"] = json!("tool_call");
            start["toolCallId"] = json!(id);
            start["status"] = json!("in_progress");
            out.push(Event::Step(start));
        }
        let Some(c) = self.calls.get_mut(&id) else { return };
        if !found.is_empty() {
            c.diffs = found;
        }
        let status = u["status"].as_str().unwrap_or("");
        if !matches!(status, "completed" | "failed") {
            return;
        }
        self.over.insert(id.clone());
        let text = text_of(&json!(u["content"].as_array().into_iter().flatten().filter(|c| c["type"] == "content").map(|c| c["content"].clone()).collect::<Vec<_>>()));
        let text = text.strip_prefix("Command exited with code 0.\n\nCommand output:\n").unwrap_or(&text);
        let mut content = vec![frames::text_content(text)];
        if status == "completed" {
            if c.diffs.is_empty() && u["kind"] == "edit"
                && let (Some(path), Some(new)) = (u["rawInput"]["Path"].as_str(), u["rawInput"]["Content"].as_str())
            {
                c.diffs.extend(frames::diff(path, None, new));
            }
            content.append(&mut c.diffs);
        }
        out.push(Event::Step(json!({"sessionUpdate": "tool_call_update", "command_result": {"exit_code": u["rawOutput"]["exit_code"]}, "toolCallId": id, "status": status, "content": content, "_meta": {"vouy": {"ms": c.begun.elapsed().as_millis() as u64}}})));
    }
}

/// `inputTokens` leaves the cached part out.
fn usage(u: &Value) -> Option<Usage> {
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let cached = n("cachedReadTokens");
    let usage = Usage { prompt: n("inputTokens") + cached, cached, output: n("outputTokens") };
    (usage.prompt > 0).then_some(usage)
}
