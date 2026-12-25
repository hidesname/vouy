//! A subagent's own chat: its live state in the main chat and the Tasks tab,
//! and the view that reads it, writes to it and stops it.
//!
//! The engine sends a subagent's running turn as `session/update`s under the
//! subagent's id once `_vouy/subagent` was first asked. Saved turns are read
//! when the chat opens and again after each turn, so a closed chat keeps only
//! the turn that runs.
use crate::app::VouyApp;
use crate::engine::Engine;
use crate::i18n::tr;
use crate::session::{Item, Session, ToolCall};
use crate::view_steps::{Act, Step, act_of, clock, detail_text, pulse, span};
use crate::theme::Theme;
use crate::ui::smooth_scroll::SmoothScroll;
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::icon;
use gpui::{AnyElement, Context, Entity, ScrollHandle, SharedString, Subscription, div, prelude::*, px};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Default, PartialEq, Debug)]
pub(crate) struct Agent {
    pub id: String,
    pub name: String,
    pub purpose: String,
    activity: String,
    approval: String,
    state: String,
    outcome: String,
}

impl Agent {
    fn parse(v: &Value) -> Self {
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        Self { id: s("id"), name: s("name"), purpose: s("purpose"), activity: s("activity"), approval: s("approval"), state: s("state"), outcome: s("lastOutcome") }
    }

    pub fn working(&self) -> bool {
        matches!(self.state.as_str(), "working" | "awaiting_approval" | "awaiting_answer")
    }

    fn failed(&self) -> bool {
        !self.working() && matches!(self.outcome.as_str(), "failed" | "lost")
    }

    fn status(&self) -> &'static str {
        match (self.state.as_str(), self.outcome.as_str()) {
            ("working", _) => "Working",
            ("awaiting_approval", _) => "Needs your OK",
            ("awaiting_answer", _) => "Waiting for an answer",
            ("refusing", _) => "Reopen Vouy to continue",
            (_, "failed" | "lost") => "Failed",
            (_, "cancelled" | "interrupted") => "Stopped",
            ("interrupted", _) => "Stopped",
            _ => "Done",
        }
    }
}

struct Chat {
    key: u64,
    parent: String,
    session: Session,
    /// How many of the session's items come from saved turns. The rest are
    /// the running turn's.
    saved: usize,
    /// The newest history request; an older one's answer is dropped.
    asked: u64,
    earlier: bool,
    closed: bool,
    /// Sent, and not yet read by the subagent.
    pending: Vec<String>,
    /// How long its last turn took.
    took: Option<f32>,
}

impl Chat {
    fn turn_started(&mut self) {
        self.saved = self.session.items.len();
        self.session.running = true;
        self.session.started = Some(std::time::Instant::now());
    }

    fn turn_ended(&mut self, open: bool) {
        self.session.running = false;
        self.took = self.session.started.take().map(|at| at.elapsed().as_secs_f32()).or(self.took);
        self.session.close_thoughts();
        if open { self.saved = self.session.items.len() } else { self.drop_all() }
    }

    fn drop_all(&mut self) {
        self.session.items = vec![];
        self.saved = 0;
    }

    /// Keeps only the running turn once nobody reads the chat.
    fn shut(&mut self) {
        self.session.items.drain(..self.saved.min(self.session.items.len()));
        self.saved = 0;
        self.session.loaded = false;
        // An answer still on its way is for the closed view.
        self.asked += 1;
    }

    fn apply(&mut self, update: &Value) {
        // A repeat of the last message is a new message here, never an echo.
        let running = std::mem::take(&mut self.session.running);
        self.session.apply(update);
        self.session.running = running;
        // Its steps still get their times.
        self.session.note(update);
        if update["sessionUpdate"] == "user_message_chunk" {
            let text = update["content"]["text"].as_str().unwrap_or_default();
            if let Some(i) = self.pending.iter().position(|p| p == text) { self.pending.remove(i); }
        }
    }

    fn take_history(&mut self, reply: &Value, blank: Session) {
        let mut past = blank;
        for u in reply["updates"].as_array().into_iter().flatten() {
            past.apply(&u["update"]);
        }
        past.close_thoughts();
        let live = self.session.items.split_off(self.saved.min(self.session.items.len()));
        self.saved = past.items.len();
        self.session.items = past.items;
        self.session.items.extend(live);
        self.session.loaded = true;
        self.earlier = reply["earlier"].as_bool().unwrap_or(false);
        self.closed = reply["agent"].is_null();
    }

    /// The call the running turn works on now.
    fn doing(&self) -> Option<&ToolCall> {
        self.session.items[self.saved.min(self.session.items.len())..].iter().rev().find_map(|i| match i {
            Item::Tool(c) if c.running() => Some(c),
            _ => None,
        })
    }
}

pub struct SubChats {
    chats: HashMap<String, Chat>,
    /// Each open task's subagents, in the order they started.
    agents: HashMap<String, Vec<Agent>>,
    watched: HashSet<u64>,
    open: Option<String>,
    main_scroll: Option<(ScrollHandle, SmoothScroll)>,
    /// A child picked in the sidebar, with its task, until the task's
    /// subagents are known.
    wanted: Option<(String, crate::threads::Thread)>,
    pub input: Entity<TextInput>,
    _sub: Subscription,
}

impl SubChats {
    pub fn new(cx: &mut Context<VouyApp>) -> Self {
        let input = cx.new(|cx| TextInput::new("Message this subagent", cx).translated().multiline());
        let _sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit(text) => this.sub_send(text.clone(), cx),
            _ => cx.notify(),
        });
        Self { chats: HashMap::new(), agents: HashMap::new(), watched: HashSet::new(), open: None, main_scroll: None, wanted: None, input, _sub }
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn shows(&self, child: &str) -> bool {
        self.open.as_deref() == Some(child)
    }

    pub fn works(&self, child: &str) -> bool {
        self.agents.values().flatten().any(|a| a.id == child && a.working())
    }
}

/// The subagent id a report names, for a call whose subagent is closed by now.
fn reported_id(output: &str) -> Option<&str> {
    let rest = output.split("\"child_id\":\"").nth(1)?;
    rest.split('"').next().filter(|id| !id.is_empty())
}

/// The name the engine gives the title a model wrote: "Hero Section" is
/// "hero-section". `agentSlug` in `src/tools/agent/subagent.zig` does the same.
fn slug(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            if out.is_empty() && c == '_' { continue; }
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(64);
    let name = out.trim_end_matches('-');
    if !name.is_empty() || raw.is_ascii() { return name.to_string(); }
    let hash = raw.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    format!("agent-{:x}", hash as u32)
}

/// A subagent's name as a title: "hero-section" reads "Hero section".
fn title(name: &str) -> String {
    let words = name.split(['-', '_', ' ']).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    let mut chars = words.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

fn starts_agent(call: &ToolCall) -> Option<&str> {
    let of = |k: &str| call.input[k].as_str().or_else(|| call.input["request"][k].as_str());
    if call.name == "team_ask" || of("action").is_some_and(|a| a != "message") { return None; }
    of("agent").filter(|n| !n.is_empty())
}

const FURS: [&str; 12] = ["pink", "gold", "blue", "mint", "violet", "orange", "teal", "red", "lime", "cocoa", "snow", "ink"];

/// The head of a Vouy with this fur. "vouy" is Vouy itself.
pub(crate) fn face(fur: &str, size: f32) -> crate::crew::faces::Face {
    crate::crew::faces::face(look(fur), size)
}

fn look(fur: &str) -> String {
    if fur == "vouy" { fur.to_string() } else { format!("fur-{fur}") }
}

/// "Haiku 5 5" is "Haiku 5.5".
fn model_label(id: &str) -> String {
    let mut out = String::new();
    let mut number = false;
    for w in crate::brand::model_name(id).split(' ') {
        let digits = w.len() < 3 && w.chars().all(|c| c.is_ascii_digit());
        if !out.is_empty() { out.push(if digits && number { '.' } else { ' ' }); }
        out.push_str(w);
        number = digits;
    }
    out
}

/// The model a call asked for, or the one its subagent reported.
fn model_of(s: &Session, c: &ToolCall) -> Option<String> {
    s.details.get(&c.id).and_then(|d| d.model.clone()).or_else(|| c.input["model"].as_str().or(c.input["request"]["model"].as_str()).map(str::to_string)).filter(|m| !m.is_empty())
}

#[allow(clippy::too_many_arguments)]
fn agent_row(key: &str, fur: &str, name: String, doing: String, live: bool, tools: Vec<&'static str>, right: Vec<String>, word: Option<(String, gpui::Hsla)>, model: Option<String>, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let mark = model.as_ref().and_then(|m| crate::brand::provider_icon("", m));
    div()
        .id(SharedString::from(key.to_string()))
        .w_full()
        .min_w_0()
        .h(px(40.))
        .pl(px(6.))
        .pr(px(8.))
        .flex()
        .items_center()
        .gap(px(9.))
        .rounded(px(12.))
        .cursor_pointer()
        .hover(|s| s.bg(t.hover))
        .child(face(fur, 24.))
        .child(div().flex_none().text_size(px(13.5)).font_weight(gpui::FontWeight::MEDIUM).text_color(t.text).child(name))
        .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).text_color(t.muted).when(live, |d| d.opacity(0.55 + 0.45 * pulse())).child(doing))
        .when(!tools.is_empty(), |d| d.child(div().flex().flex_none().items_center().gap(px(4.)).children(tools.into_iter().take(5).map(|ic| icon(ic, 13., t.soft)))))
        .children(right.into_iter().map(|r| detail_text(r, t)))
        .children(word.map(|(w, color)| detail_text(w, t).text_color(color)))
        .children(model.map(|m| {
            div().h(px(22.)).px(px(8.)).flex().flex_none().items_center().gap(px(5.)).rounded_full().bg(t.hover).text_size(px(12.)).text_color(t.soft).children(mark.map(|i| icon(&crate::brand::icon_path(i), 13., t.text))).child(model_label(&m))
        }))
}

impl VouyApp {
    /// Asks for a task's subagents, which also turns on their live turns.
    pub(crate) fn sub_watch(&mut self, parent: &str, cx: &mut Context<Self>) {
        if let Some(s) = self.sessions.get(parent) && self.sub.watched.insert(s.engine.key) {
            self.sub_refresh(parent.to_string(), cx);
        }
    }

    fn sub_request(&self, parent: &str, action: &str, child: &str, extra: Value) -> Option<(Arc<Engine>, Value)> {
        let engine = self.sessions.get(parent)?.engine.clone();
        let mut params = json!({"sessionId": parent, "action": action, "childId": child});
        if let (Some(p), Value::Object(more)) = (params.as_object_mut(), extra) { p.extend(more); }
        Some((engine, params))
    }

    fn sub_refresh(&mut self, parent: String, cx: &mut Context<Self>) {
        let Some((engine, params)) = self.sub_request(&parent, "list", "", json!({})) else { return };
        cx.spawn(async move |this, cx| {
            let res = engine.request("_vouy/subagent", params).await;
            let _ = this.update(cx, |app, cx| {
                if app.sessions.get(&parent).is_none_or(|s| s.engine.key != engine.key) { return; }
                if let Ok(v) = res {
                    let agents: Vec<Agent> = v["agents"].as_array().into_iter().flatten().map(Agent::parse).collect();
                    app.sub.agents.insert(parent.clone(), agents);
                }
                if let Some((_, child)) = app.sub.wanted.take_if(|(p, _)| *p == parent)
                    && app.active.as_ref() == Some(&parent)
                {
                    // A closed subagent, or another kind of task, opens on its own.
                    if app.sub_agent(&parent, &child.id).is_some() { app.sub_open(child.id, cx) } else { app.open(&child, cx) }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens a child listed under its task in the sidebar, inside that task.
    pub(crate) fn sub_open_listed(&mut self, parent: &crate::threads::Thread, child: &crate::threads::Thread, cx: &mut Context<Self>) {
        if self.sub.open.as_ref() == Some(&child.id) && !self.settings_open { return; }
        self.sub.wanted = None;
        self.open(parent, cx);
        self.sub.wanted = Some((parent.id.clone(), child.clone()));
        // A task still loading asks for its subagents when it is ready.
        if self.sessions.get(&parent.id).is_some_and(|s| s.loaded) {
            self.sub_refresh(parent.id.clone(), cx);
        }
    }

    /// Drops the chats of tasks that are gone. A chat holds its engine, which
    /// would otherwise outlive its task.
    pub(crate) fn sub_prune(&mut self) {
        if self.sub.watched.is_empty() { return; }
        let live: HashMap<&str, u64> = self.sessions.iter().map(|(id, s)| (id.as_str(), s.engine.key)).collect();
        self.sub.watched.retain(|k| live.values().any(|v| v == k));
        self.sub.agents.retain(|p, _| live.contains_key(p.as_str()));
        self.sub.chats.retain(|_, c| live.get(c.parent.as_str()) == Some(&c.key));
        let open = self.sub.open.as_ref().and_then(|id| self.sub.chats.get(id));
        if self.sub.open.is_some() && open.is_none_or(|c| self.active.as_ref() != Some(&c.parent)) {
            self.sub_forget_open();
        }
    }

    /// Leaves the open chat without touching the main one's scroll.
    pub(crate) fn sub_forget_open(&mut self) {
        if let Some(c) = self.sub.open.take().and_then(|id| self.sub.chats.get_mut(&id)) { c.shut(); }
        self.sub.main_scroll = None;
    }

    pub(crate) fn sub_session(&self) -> Option<&Session> {
        self.sub.open.as_ref().and_then(|id| self.sub.chats.get(id)).map(|c| &c.session)
    }

    fn sub_open_chat(&self) -> Option<(&Chat, Option<&Agent>)> {
        let id = self.sub.open.as_ref()?;
        let chat = self.sub.chats.get(id)?;
        Some((chat, self.sub_agent(&chat.parent, id)))
    }

    fn sub_agent(&self, parent: &str, child: &str) -> Option<&Agent> {
        self.sub.agents.get(parent)?.iter().find(|a| a.id == child)
    }

    fn sub_chat(&mut self, parent: &str, child: &str) -> Option<&mut Chat> {
        let s = self.sessions.get(parent)?;
        if !self.sub.chats.contains_key(child) {
            let chat = Chat {
                key: s.engine.key,
                parent: parent.to_string(),
                session: Session::new(child.to_string(), s.cwd.clone(), None, s.engine.clone()),
                saved: 0, asked: 0, earlier: false, closed: false, pending: vec![], took: None,
            };
            self.sub.chats.insert(child.to_string(), chat);
        }
        self.sub.chats.get_mut(child)
    }

    /// Takes a notification about a subagent; false when it is not about one.
    pub(crate) fn sub_incoming(&mut self, key: u64, method: &str, params: &Value, cx: &mut Context<Self>) -> bool {
        let Some(parent) = self.owners.get(&key).cloned() else { return false };
        if method == "_vouy/subagent/changed" {
            let Some(child) = params["childId"].as_str().map(str::to_string) else { return true };
            let open = self.sub.open.as_ref() == Some(&child);
            let turn = params["turn"].as_str().unwrap_or_default();
            if let Some(chat) = self.sub_chat(&parent, &child) {
                match turn {
                    "started" => chat.turn_started(),
                    "ended" => chat.turn_ended(open),
                    _ => {}
                }
            }
            if turn == "ended" && open { self.sub_history(child, cx); }
            self.sub_refresh(parent, cx);
            cx.notify();
            return true;
        }
        if method != "session/update" { return false; }
        let Some(child) = params["sessionId"].as_str().filter(|id| *id != parent && self.sessions.get(*id).is_none_or(|s| s.engine.key != key)).map(str::to_string) else { return false };
        let Some(chat) = self.sub_chat(&parent, &child) else { return true };
        chat.apply(&params["update"]);
        if self.sub.open.as_ref() == Some(&child) {
            if !crate::view_chat::above_latest(self.scroll.max_offset().y, self.scroll.offset().y) { self.scroll.scroll_to_bottom(); }
            cx.notify();
        } else if params["update"]["sessionUpdate"].as_str().is_some_and(|k| k.starts_with("tool_call")) {
            cx.notify();
        }
        true
    }

    pub(crate) fn sub_open(&mut self, child: String, cx: &mut Context<Self>) {
        let Some(parent) = self.active.clone() else { return };
        if self.sub.open.as_ref() == Some(&child) { return; }
        let main = self.sub.main_scroll.take().unwrap_or_else(|| (self.scroll.clone(), self.smooth_scroll.clone()));
        self.sub_forget_open();
        let working = self.sub_agent(&parent, &child).is_some_and(Agent::working);
        let Some(chat) = self.sub_chat(&parent, &child) else { return };
        chat.session.running = working;
        self.sub.main_scroll = Some(main);
        self.finish_dictation(false, cx);
        self.menu = None;
        self.settings_open = false;
        self.scroll = ScrollHandle::new();
        self.smooth_scroll = SmoothScroll::new(self.scroll.clone());
        self.scroll.scroll_to_bottom();
        self.sub.input.update(cx, |i, cx| i.clear(cx));
        self.sub.open = Some(child.clone());
        self.pending_composer_focus = true;
        self.sub_history(child, cx);
        cx.notify();
    }

    /// Back to the main chat, where it was left. False when none is open.
    pub(crate) fn sub_back(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.sub.is_open() { return false; }
        let main = self.sub.main_scroll.take();
        self.sub_forget_open();
        if let Some((scroll, smooth)) = main {
            self.scroll = scroll;
            self.smooth_scroll = smooth;
        }
        self.pending_composer_focus = true;
        cx.notify();
        true
    }

    fn sub_history(&mut self, child: String, cx: &mut Context<Self>) {
        let Some(chat) = self.sub.chats.get_mut(&child) else { return };
        chat.asked += 1;
        let (asked, parent) = (chat.asked, chat.parent.clone());
        let Some((engine, params)) = self.sub_request(&parent, "history", &child, json!({})) else { return };
        cx.spawn(async move |this, cx| {
            let res = engine.request("_vouy/subagent", params).await;
            let _ = this.update(cx, |app, cx| {
                let Some(chat) = app.sub.chats.get_mut(&child).filter(|c| c.asked == asked) else { return };
                match res {
                    Ok(v) => {
                        let blank = Session::new(child.clone(), chat.session.cwd.clone(), None, engine.clone());
                        chat.take_history(&v, blank);
                    }
                    Err(_) => {
                        chat.session.loaded = true;
                        app.engine_error = Some("This subagent's chat cannot be read".into());
                    }
                }
                if !crate::view_chat::above_latest(app.scroll.max_offset().y, app.scroll.offset().y) { app.scroll.scroll_to_bottom(); }
                cx.notify();
            });
        })
        .detach();
    }

    fn sub_act(&mut self, action: &'static str, extra: Value, cx: &mut Context<Self>) {
        let Some(child) = self.sub.open.clone() else { return };
        let Some(parent) = self.sub.chats.get(&child).map(|c| c.parent.clone()) else { return };
        let sent = extra["message"].as_str().map(str::to_string);
        let Some((engine, params)) = self.sub_request(&parent, action, &child, extra) else { return };
        cx.spawn(async move |this, cx| {
            let res = engine.request("_vouy/subagent", params).await;
            let _ = this.update(cx, |app, cx| {
                // A stop that found nothing running needs no word.
                let failed = match &res {
                    Err(_) if sent.is_none() => Some("Could not reach this subagent"),
                    Err(_) => Some("The message was not sent"),
                    Ok(v) if sent.is_some() && v["taken"] != true => Some("The message was not sent"),
                    Ok(_) => None,
                };
                if let (Some(e), Some(chat)) = (failed, app.sub.chats.get_mut(&child)) {
                    if let Some(text) = sent {
                        if let Some(i) = chat.pending.iter().rposition(|p| *p == text) { chat.pending.remove(i); }
                        // The words go back where they were typed.
                        if app.sub.open.as_ref() == Some(&child) && app.sub.input.read(cx).is_empty() {
                            app.sub.input.update(cx, |i, cx| i.set_text(text, cx));
                        }
                    }
                    app.engine_error = Some(e.into());
                }
                app.sub_refresh(parent, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn sub_send(&mut self, text: String, cx: &mut Context<Self>) {
        let text = text.trim().to_string();
        let Some(chat) = self.sub.open.as_ref().and_then(|id| self.sub.chats.get_mut(id)) else { return };
        if text.is_empty() { return; }
        chat.pending.push(text.clone());
        self.sub.input.update(cx, |i, cx| i.clear(cx));
        self.scroll.scroll_to_bottom();
        self.sub_act("send", json!({"message": text}), cx);
        cx.notify();
    }

    pub(crate) fn sub_stop(&mut self, cx: &mut Context<Self>) {
        if let Some(chat) = self.sub.open.as_ref().and_then(|id| self.sub.chats.get_mut(id)) { chat.pending.clear(); }
        self.sub_act("stop", json!({}), cx);
    }

    /// Answers the approval the open subagent waits on. The main chat may ask
    /// the same thing, and one answer there settles both.
    fn sub_answer(&mut self, allow: bool, cx: &mut Context<Self>) {
        let Some(chat) = self.sub.open.as_ref().and_then(|id| self.sub.chats.get(id)) else { return };
        let asked = self.sub_agent(&chat.parent, &chat.session.id).map(|a| a.approval.as_str()).unwrap_or_default();
        let kind = if allow { "allow_once" } else { "reject_once" };
        let same = self.sessions.get(&chat.parent).and_then(|s| s.permission.as_ref())
            .filter(|p| !p.question && !p.subject.is_empty() && asked.contains(p.subject.as_str()))
            .and_then(|p| p.options.iter().find(|o| o.2 == kind).map(|o| o.0.clone()));
        match same {
            Some(option) => {
                let parent = chat.parent.clone();
                self.answer(Some(option), cx);
                self.sub_refresh(parent, cx);
            }
            None => self.sub_act("answer", json!({"allow": allow}), cx),
        }
    }

    pub(crate) fn sub_open_name(&self) -> Option<String> {
        let id = self.sub.open.as_ref()?;
        let chat = self.sub.chats.get(id)?;
        Some(self.sub_agent(&chat.parent, id).map(|a| title(&a.name)).filter(|n| !n.is_empty()).unwrap_or_else(|| tr("Subagent")))
    }

    fn sub_now(&self, agent: &Agent) -> String {
        if !agent.approval.is_empty() { return agent.approval.clone(); }
        if agent.working() {
            return self.sub.chats.get(&agent.id).and_then(|c| Some(self.step_words(&c.session, c.doing()?))).unwrap_or_else(|| if agent.activity.is_empty() { tr("Thinking") } else { agent.activity.clone() });
        }
        agent.purpose.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().to_string()
    }

    /// The subagent `call` wrote to, or none when the engine doesn't know it.
    fn sub_called(&self, call: &ToolCall) -> Option<Agent> {
        if self.sub.is_open() || call.status == "failed" { return None; }
        let name = starts_agent(call)?;
        let list = self.active.as_ref().and_then(|p| self.sub.agents.get(p))?;
        match reported_id(&call.output) {
            Some(id) => Some(list.iter().find(|a| a.id == id).cloned().unwrap_or_else(|| Agent { id: id.into(), name: name.into(), ..Default::default() })),
            None => {
                let name = slug(name);
                list.iter().rev().find(|a| a.name == name).cloned()
            }
        }
    }

    /// Whether the subagent `call` wrote to still works.
    pub(crate) fn sub_busy(&self, call: &ToolCall) -> bool {
        self.sub_called(call).is_some_and(|a| a.working())
    }

    /// Each subagent of a task keeps its own fur, in the order they started.
    fn sub_fur(&self, id: &str) -> &'static str {
        let at = self.active.as_ref().and_then(|p| self.sub.agents.get(p)).and_then(|l| l.iter().position(|a| a.id == id));
        FURS[at.unwrap_or_else(|| id.bytes().fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize))) % FURS.len()]
    }

    /// The face and name of the open subagent.
    pub(crate) fn sub_open_face(&self) -> Option<(&'static str, String)> {
        Some((self.sub_fur(self.sub.open.as_ref()?), self.sub_open_name()?))
    }

    /// Subagents started or written to in a row, each on a branch of the rail.
    pub(crate) fn render_agents(&self, s: &Session, calls: &[&ToolCall], rail: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let key = format!("shut-ag-{}", calls[0].id);
        let open = !self.open_tools.contains(&key);
        let first = s.items.iter().position(|i| matches!(i, Item::Tool(c) if c.id == calls[0].id)).unwrap_or(0);
        // A second message to the same subagent starts nothing.
        let again = |c: &ToolCall| starts_agent(c).is_some_and(|n| s.items[..first].iter().any(|i| matches!(i, Item::Tool(b) if starts_agent(b).is_some_and(|b| slug(b) == slug(n)))));
        let n = calls.len();
        let (verb, object) = if calls.iter().all(|c| c.name == "team_ask") {
            (tr("Asked"), tr("the team"))
        } else if calls.iter().all(|c| again(c)) {
            (tr("Messaged"), if n == 1 { title(starts_agent(calls[0]).unwrap_or_default()) } else { crate::tf!("{n} subagents", n = n) })
        } else if n == 1 {
            (tr("Started"), tr("a subagent"))
        } else {
            (tr("Started"), crate::tf!("{n} subagents", n = n))
        };
        let live = calls.iter().any(|c| (c.running() && s.running) || self.sub_called(c).is_some_and(|a| a.working()));
        if live { self.keep_ticking(cx); }
        let toggle = key.clone();
        let head = Step::new(format!("st-{key}"), Act::Agent, &t).words(verb, object).opens(open).draw(open || rail, t, cx.listener(move |this, _, _, cx| {
            if !this.open_tools.remove(&toggle) { this.open_tools.insert(toggle.clone()); }
            cx.notify();
        }));
        let mut col = div().w_full().flex().flex_col().child(head);
        if open {
            for (i, c) in calls.iter().enumerate() {
                let last = i + 1 == n;
                let row = match self.sub_called(c) {
                    Some(a) => self.render_sub_row(&format!("sr-{}", c.id), &a, model_of(s, c), cx),
                    None => self.render_loose_agent(s, c, cx),
                };
                col = col.child(
                    div()
                        .w_full()
                        .flex()
                        .child(
                            div()
                                .relative()
                                .w(px(27.))
                                .flex_none()
                                // The branch bends into the middle of the row.
                                .child(div().absolute().left(px(7.5)).top_0().w(px(17.)).h(px(20.5)).border_l_1().border_b_1().border_color(t.line_strong).rounded_bl(px(10.)))
                                .when(!last || rail, |d| d.child(div().absolute().left(px(7.5)).top_0().bottom_0().w(px(1.)).bg(t.line_strong))),
                        )
                        .child(div().flex_1().min_w_0().when(last && rail, |d| d.pb(px(6.))).child(row)),
                );
            }
        }
        col.into_any_element()
    }

    /// A subagent nobody can write to, such as one of Claude Code: it opens to
    /// its own steps and its answer.
    fn render_loose_agent(&self, s: &Session, c: &ToolCall, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let detail = s.details.get(&c.id);
        let field = |k: &str| c.input[k].as_str().or(c.input["request"][k].as_str()).filter(|v| !v.trim().is_empty());
        let task = ["description", "message", "prompt", "task", "instructions"].iter().find_map(|k| field(k)).unwrap_or_default();
        let name = field("agent").or(field("subagent_type")).or(field("name")).map(title).unwrap_or_else(|| if c.name == "team_ask" { tr("Team") } else { tr("Subagent") });
        let steps: Vec<&ToolCall> = s.items.iter().filter_map(|i| match i {
            Item::Tool(b) if s.details.get(&b.id).is_some_and(|d| d.parent.as_deref() == Some(c.id.as_str())) => Some(b),
            _ => None,
        }).collect();
        let live = c.running() && s.running;
        let failed = c.status == "failed";
        let f = crate::view_steps::facts(c, Act::Agent);
        let now = steps.iter().rev().find(|b| live && b.running()).or(steps.last().filter(|_| live)).map(|b| self.step_words(s, b));
        let doing = now.unwrap_or_else(|| task.lines().next().unwrap_or_default().to_string());
        let mut right = vec![];
        let used = detail.and_then(|d| d.tools).map_or(steps.len(), |n| n as usize);
        if used > 0 { right.push(if used == 1 { tr("1 step") } else { crate::tf!("{n} steps", n = used) }); }
        if let Some(time) = detail.and_then(|d| d.secs.map(span).or(d.started.filter(|_| live).map(clock))) { right.push(time); }
        let open = self.open_tools.contains(&c.id);
        let id = c.id.clone();
        let fur = FURS[s.items.iter().filter_map(|i| match i { Item::Tool(b) if act_of(b, None) == Act::Agent => Some(&b.id), _ => None }).position(|b| *b == c.id).unwrap_or(0) % FURS.len()];
        let mut tools = vec![];
        for b in &steps {
            let ic = act_of(b, s.details.get(&b.id)).icon();
            if !tools.contains(&ic) { tools.push(ic); }
        }
        let row = agent_row(&format!("sr-{}", c.id), fur, name, doing, live, tools, right, if failed { Some((tr("Failed"), t.danger)) } else { None }, model_of(s, c), &t)
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.open_tools.remove(&id) { this.open_tools.insert(id.clone()); }
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .child(row)
            .when(open, |d| {
                let n = steps.len();
                let inner = div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .when(task.lines().count() > 1 || steps.is_empty(), |d| d.child(crate::markdown::render_quiet(&task.chars().take(1500).collect::<String>(), &t, 13.)))
                    .when(n > 0, |d| d.child(div().flex().flex_col().children(steps.iter().enumerate().map(|(i, b)| self.render_steps(s, &[b], i + 1 < n, cx)))))
                    .when(!f.out().is_empty(), |d| d.child(crate::markdown::render(&f.out().chars().take(4000).collect::<String>(), &t, 13.)));
                d.child(crate::view_steps::card(&t).mb(px(6.)).px(px(14.)).py(px(12.)).child(inner))
            })
            .into_any_element()
    }

    fn render_sub_row(&self, key: &str, agent: &Agent, model: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let id = agent.id.clone();
        let name = if agent.name.is_empty() { crate::greet::short_title(&agent.purpose) } else { title(&agent.name) };
        let name = if name.is_empty() { tr("Subagent") } else { name };
        let chat = self.sub.chats.get(&agent.id);
        let time = chat.and_then(|c| c.session.started.filter(|_| agent.working()).map(clock).or(c.took.filter(|_| !agent.working()).map(span)));
        // Working shows by itself. Anything else is said.
        let word = (agent.state != "working" && !(agent.state.is_empty() && agent.outcome.is_empty())).then(|| {
            let color = if agent.failed() { t.danger } else if agent.working() { t.info } else { t.faint };
            (tr(agent.status()), color)
        });
        let mut tools = vec![];
        if let Some(chat) = chat {
            for item in &chat.session.items {
                if let Item::Tool(b) = item {
                    let ic = act_of(b, chat.session.details.get(&b.id)).icon();
                    if !tools.contains(&ic) { tools.push(ic); }
                }
            }
        }
        agent_row(key, self.sub_fur(&agent.id), name, self.sub_now(agent), agent.state == "working", tools, time.into_iter().collect(), word, model, &t)
            .on_click(cx.listener(move |this, _, _, cx| this.sub_open(id.clone(), cx)))
            .into_any_element()
    }

    /// A subagent's chat before anything happened in it.
    pub(crate) fn render_sub_empty(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *Theme::get(cx);
        let (fur, name) = self.sub_open_face()?;
        let (_, agent) = self.sub_open_chat()?;
        let purpose = agent.map(|a| a.purpose.clone()).unwrap_or_default();
        Some(div().pt(px(70.)).flex().flex_col().items_center().gap(px(10.)).child(face(fur, 64.)).child(div().text_size(px(17.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(t.text).child(name)).child(div().max_w(px(420.)).text_center().text_size(px(13.5)).line_height(px(21.)).text_color(t.muted).child(purpose)).into_any_element())
    }

    /// Where the reader is: folder, task and, inside one, the subagent. Only
    /// the last one is where they are, the others lead back.
    pub(crate) fn render_crumbs(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let sub = self.sub_open_face();
        let cwd = self.cwd.clone();
        let title = self.title();
        let link = |id: &'static str| div().id(id).when(cfg!(windows), |d| d.occlude()).h(px(28.)).px(px(7.)).flex().items_center().rounded(px(8.)).cursor_pointer().text_color(t.muted).hover(|s| s.bg(t.hover).text_color(t.text));
        let slash = || div().flex_none().text_color(t.faint).child("/");
        let shown = sub.as_ref().map_or(title.clone(), |s| s.1.clone());
        let row = div()
            .pl(px(4.))
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(3.))
            .text_size(px(14.))
            .child(link("hdr-project").flex_none().max_w(px(200.)).child(div().min_w_0().truncate().child(self.project_name())).on_click(cx.listener(move |this, _, _, cx| this.new_thread_in(cwd.clone(), cx))))
            .child(slash());
        let row = match sub {
            None => row.child(div().flex_1().min_w_0().pl(px(7.)).truncate().font_weight(gpui::FontWeight::MEDIUM).text_color(t.text).map(crate::ui::titlebar_space).child(title)),
            Some((fur, name)) => row
                .child(link("hdr-main").min_w_0().max_w(px(280.)).child(div().min_w_0().truncate().child(title)).on_click(cx.listener(|this, _, _, cx| { this.sub_back(cx); })))
                .child(slash())
                .child(div().flex_none().pl(px(7.)).child(face(fur, 20.)))
                .child(div().flex_1().min_w_0().pl(px(4.)).truncate().font_weight(gpui::FontWeight::MEDIUM).text_color(crate::crew::faces::ink(&look(fur), t.is_dark())).map(crate::ui::titlebar_space).child(name)),
        };
        div().flex_1().min_w_0().overflow_hidden().pr(px(8.)).child(crate::ui::appear(SharedString::from(format!("hdr-{shown}")), row, 4.)).into_any_element()
    }

    /// The task's subagents for the Tasks tab, or none when the engine names
    /// none.
    pub(crate) fn render_sub_list(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let list = self.active.as_ref().and_then(|p| self.sub.agents.get(p)).filter(|l| !l.is_empty())?;
        let rows: Vec<AnyElement> = list.iter().map(|a| self.render_sub_row(&format!("st-{}", a.id), a, None, cx)).collect();
        Some(div().flex().flex_col().gap(px(6.)).children(rows).into_any_element())
    }

    pub(crate) fn sub_working(&self) -> Option<usize> {
        self.active.as_ref().and_then(|p| self.sub.agents.get(p)).map(|l| l.iter().filter(|a| a.working()).count())
    }

    pub(crate) fn sub_running(&self) -> bool {
        self.sub_open_chat().is_some_and(|(chat, agent)| agent.map_or(chat.session.running, Agent::working))
    }

    pub(crate) fn sub_earlier(&self) -> bool {
        self.sub_open_chat().is_some_and(|(chat, _)| chat.earlier)
    }

    /// The first message the open subagent has not read yet, and how many
    /// wait.
    pub(crate) fn sub_queued(&self) -> Option<(String, usize)> {
        let (chat, _) = self.sub_open_chat()?;
        Some((chat.pending.first()?.clone(), chat.pending.len()))
    }

    /// Why the open subagent takes no messages, if it doesn't.
    pub(crate) fn sub_read_only(&self) -> Option<&'static str> {
        let (chat, agent) = self.sub_open_chat()?;
        if chat.closed {
            Some("This subagent is closed. Its chat is read only.")
        } else if agent.is_some_and(|a| a.name.is_empty()) {
            Some("This subagent ran one task and takes no messages")
        } else {
            None
        }
    }

    /// The send button of the shared message box: sends, or stops with
    /// nothing typed.
    pub(crate) fn sub_submit(&mut self, cx: &mut Context<Self>) {
        let text = self.sub.input.read(cx).text().to_string();
        if !text.trim().is_empty() {
            self.sub_send(text, cx);
        } else if self.sub_running() {
            self.sub_stop(cx);
        }
    }

    /// The main chat's card for the approval the open subagent waits on.
    pub(crate) fn render_sub_permission(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (chat, agent) = self.sub_open_chat()?;
        let agent = agent.filter(|a| a.state == "awaiting_approval")?;
        let call = chat.session.items.iter().rev().find_map(|i| match i {
            Item::Tool(c) if c.running() => Some(c),
            _ => None,
        });
        let subject = call.map(|c| c.subject()).filter(|s| !s.is_empty()).unwrap_or_else(|| agent.approval.clone());
        if subject.is_empty() { return None; }
        let options = vec![("allow".to_string(), tr("Allow once")), ("reject".to_string(), tr("Reject"))];
        Some(self.permission_card(call.map_or("", |c| &c.kind), &subject, options, |this, id, cx| this.sub_answer(id == "allow", cx), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agents_state_says_what_it_does_or_how_it_ended() {
        let of = |state: &str, outcome: &str| Agent::parse(&json!({"id": "a", "name": "n", "state": state, "lastOutcome": outcome}));
        assert_eq!(of("working", "failed").status(), "Working");
        assert!(!of("working", "failed").failed());
        assert_eq!(of("idle", "completed").status(), "Done");
        assert_eq!(of("idle", "cancelled").status(), "Stopped");
        assert!(of("idle", "failed").failed());
        assert!(of("awaiting_approval", "").working());
    }

    #[test]
    fn a_call_names_its_subagent_only_when_it_wrote_to_one() {
        let call = |input: Value| ToolCall { id: "1".into(), name: "subagent".into(), title: String::new(), kind: String::new(), status: String::new(), input, output: String::new(), diffs: vec![], locations: vec![] };
        assert_eq!(starts_agent(&call(json!({"action": "message", "agent": "reviewer"}))), Some("reviewer"));
        assert_eq!(starts_agent(&call(json!({"action": "stop", "agent": "reviewer"}))), None);
        assert_eq!(reported_id("{\"agent\":\"reviewer\",\"child_id\":\"uN-6\",\"x\":1}"), Some("uN-6"));
        assert_eq!(reported_id("Sent to reviewer"), None);
        assert_eq!((model_label("claude-haiku-5-5"), model_label("gpt-5.5")), ("Claude Haiku 5.5".into(), "GPT-5.5".into()));
    }

    #[test]
    fn slug_normalizes_ascii_and_hashes_non_ascii_names() {
        assert_eq!(slug("Hero Section"), "hero-section");
        assert_eq!(slug("___Lead_Name"), "lead_name");
        assert_eq!(slug("  foo---bar!! "), "foo-bar");
        assert_eq!(slug(""), "");
        assert_eq!(slug("---"), "");
        assert_eq!(slug(&"a".repeat(80)), "a".repeat(64));
        assert_eq!(slug(&format!("{}-b", "a".repeat(63))), "a".repeat(63));
        let jp = slug("日本語");
        assert!(jp.starts_with("agent-"));
        assert_eq!(jp, slug("日本語"));
        assert_ne!(jp, slug("한국어"));
    }

    #[test]
    fn title_formats_subagent_names() {
        assert_eq!(title("hero-section"), "Hero section");
        assert_eq!(title("code_review--pass  1"), "Code review pass 1");
        assert_eq!(title(""), "");
        assert_eq!(title("---"), "");
        assert_eq!(title("a"), "A");
    }
}
