//! Crew: a group chat with the teammates, and the team tasks they work on one
//! after another. The code calls a team task a relay. Everything said here about
//! one comes from `crew::relay`; the view adds no progress of its own.

#[path = "crew/chat_view.rs"]
mod chat_view;
#[path = "crew/details.rs"]
mod details;
#[path = "crew/task_view.rs"]
mod task_view;

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{AnyElement, AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, SharedString, Styled, Subscription, Window, anchored, deferred, div, prelude::*, px};
use serde_json::json;

use crate::app::VouyApp;
use crate::crew::relay::{self, GOAL_CAP, Kind, Leg, LegEvent, LegState, Mate, Pass, Relay, Settings, State};
use crate::crew::faces::{self, face};
use crate::crew::{self, BotProfile, CrewMessage, RunEvent};
use crate::i18n::tr;
use crate::markdown;
use crate::theme::Theme;
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::{button, field, icon, icon_button, menu_item};

/// A relay in progress, with only what the engine has reported.
struct LiveRun {
    relay: Relay,
    cancel: Arc<AtomicBool>,
    tools: Vec<(String, String, String, Option<bool>)>,
    waiting: bool,
    started: Instant,
}

struct Past {
    id: String,
    title: String,
    created_ms: u64,
    state: State,
    /// Who worked on it, by id.
    who: Vec<String>,
}

impl Past {
    fn of(r: &Relay) -> Self {
        Self { id: r.id.clone(), title: r.heading(), created_ms: r.created_ms, state: r.state.clone(), who: r.mates.iter().map(|m| m.id.clone()).collect() }
    }
}

/// The picture, word and color for how a team task stands.
fn state_look(s: &State, t: &Theme) -> (&'static str, String, gpui::Hsla) {
    match s {
        State::Running => ("loading", tr("Running"), t.soft),
        State::Done => ("plan", tr("Done"), t.muted),
        State::Stopped(_) => ("alert", tr("Stopped"), t.danger),
    }
}

const BLUE: u32 = 0x2F7BF0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Chat,
    Task,
}

pub struct CrewState {
    pub open: bool,
    page: Page,
    chat: chat_view::Chat,
    /// The small panel for one teammate's name, model and instructions.
    pub inspector_open: bool,
    /// Everyone who can run a leg, in stage order.
    pub bots: Vec<BotProfile>,
    /// What each of them looks like, by id.
    looks: std::collections::HashMap<String, String>,
    /// Whose panel is open. The model menu edits this teammate.
    pub selected: Option<String>,
    pub attachments: Vec<String>,
    input: Entity<TextInput>,
    edit_name: Entity<TextInput>,
    edit_role: Entity<TextInput>,
    edit_extra: Entity<TextInput>,
    /// The name of a team task that is being written, and what it is about.
    task_title: Entity<TextInput>,
    task_goal: Entity<TextInput>,
    draft: Option<task_view::Draft>,
    /// The details of the chat, beside it.
    details: bool,
    /// What people changed about the teammates, also about those who left.
    saved: Settings,
    lineup: Vec<String>,
    project: Option<String>,
    run: Option<LiveRun>,
    /// A past relay being looked at.
    view: Option<Relay>,
    past: Vec<Past>,
    unfolded: HashSet<usize>,
    show_all_tools: bool,
    confirm_remove: bool,
    /// Whether the panel shows the looks. They load slowly the first time.
    looks_open: bool,
    problem: Option<String>,
    remembered: HashSet<usize>,
}

impl CrewState {
    pub fn new(cx: &mut Context<VouyApp>) -> (Self, Vec<Subscription>) {
        let input = cx.new(|cx| TextInput::new("Message your crew", cx).translated().multiline());
        let edit_name = cx.new(|cx| TextInput::new("Name", cx).translated());
        let edit_role = cx.new(|cx| TextInput::new("Role (e.g. Frontend, Research, QA)", cx).translated());
        let edit_extra = cx.new(|cx| TextInput::new("Always use pnpm. Keep functions short.", cx).translated().multiline());
        let task_title = cx.new(|cx| TextInput::new("Title", cx).translated());
        let task_goal = cx.new(|cx| TextInput::new("What should they do?", cx).translated().multiline());
        let mut subs = vec![cx.subscribe(&input, |this, _, ev: &InputEvent, cx| {
            match ev {
                InputEvent::Submit(_) => this.send_crew_message(cx),
                InputEvent::PastedImage(path) => this.crew.attachments.push(path.to_string_lossy().into_owned()),
                InputEvent::Changed => this.draft_changed(cx),
            }
            cx.notify();
        })];
        for e in [&edit_name, &edit_role, &edit_extra] {
            subs.push(cx.subscribe(e, |_, _, _: &InputEvent, cx| cx.notify()));
        }
        for e in [&task_title, &task_goal] {
            subs.push(cx.subscribe(e, |this, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Submit(_)) {
                    this.start_team_task(cx);
                }
                cx.notify();
            }));
        }
        let chat = chat_view::Chat::new(cx);
        let state = Self {
            open: false,
            page: Page::Chat,
            chat,
            inspector_open: false,
            bots: vec![],
            looks: Default::default(),
            selected: None,
            attachments: vec![],
            input,
            edit_name,
            edit_role,
            edit_extra,
            task_title,
            task_goal,
            draft: None,
            details: false,
            saved: Settings::load(),
            lineup: vec![],
            project: None,
            run: None,
            view: None,
            past: vec![],
            unfolded: HashSet::new(),
            show_all_tools: false,
            confirm_remove: false,
            looks_open: false,
            problem: None,
            remembered: HashSet::new(),
        };
        (state, subs)
    }

    fn shown(&self) -> Option<&Relay> {
        self.view.as_ref().or(self.run.as_ref().map(|r| &r.relay))
    }

    /// The run on screen, if the relay on screen is the one running.
    fn live(&self) -> Option<&LiveRun> {
        self.run.as_ref().filter(|_| self.view.is_none())
    }

    fn refresh_cast(&mut self) {
        let mut bots = crew::cast();
        bots.sort_by_key(|b| Mate::of(b).kind);
        let saved = Settings::load();
        self.looks = bots.iter().map(|b| (b.id.clone(), saved.look(&b.id, Mate::of(b).kind))).collect();
        self.bots = bots;
        self.saved = saved;
        self.lineup = self.saved.lineup(&self.bots);
    }

    fn look(&self, bot: &BotProfile) -> String {
        self.looks.get(&bot.id).cloned().unwrap_or_else(|| Mate::of(bot).kind.key().to_string())
    }

    /// The look of somebody by id, also of one who left.
    fn look_of(&self, id: &str) -> String {
        self.looks.get(id).cloned().unwrap_or_else(|| self.saved.look(id, Kind::from_id(id).unwrap_or(Kind::Maker)))
    }

    fn name_of(&self, id: &str) -> String {
        self.bots.iter().find(|b| b.id == id).map(|b| b.name.clone()).or_else(|| self.saved.known_name(id)).unwrap_or_else(|| tr("Former teammate"))
    }
}

pub(crate) fn crew_pets_enabled() -> bool {
    crate::db::pref("crew_pets").and_then(|v| v.as_bool()).unwrap_or(true)
}

fn duration(ms: u64) -> String {
    let s = ms / 1000;
    if s < 60 { format!("{s}s") } else { format!("{}m {:02}s", s / 60, s % 60) }
}

fn count(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        1000..1_000_000 => format!("{:.1}k", n as f64 / 1000.),
        _ => format!("{:.1}M", n as f64 / 1_000_000.),
    }
}

/// What a tool does, as an icon, a verb and what it works on.
fn tool_words(name: &str, target: &str, cwd: &str) -> (&'static str, String, String) {
    let target = target.strip_prefix(cwd).filter(|_| !cwd.is_empty()).map(|t| t.trim_start_matches('/')).unwrap_or(target);
    let x = relay::clip(&target.split_whitespace().collect::<Vec<_>>().join(" "), 90);
    let (picture, verb) = match name {
        "read_file" | "file_outline" | "read_tool_result" => ("read", tr("Reading")),
        "grep_files" | "regex_search" | "find_symbol" | "glob_files" => ("search", tr("Searching")),
        "edit_file" | "write_file" => ("file-edit", tr("Editing")),
        "shell" => ("terminal", tr("Running")),
        "diff_files" => ("diff", tr("Comparing")),
        "web_fetch" | "web_search" => ("globe", tr("Looking up")),
        _ => ("tool", name.replace('_', " ")),
    };
    (picture, verb, x)
}

fn doing(mate: &Mate, relay: &Relay) -> String {
    let name = mate.name.clone();
    if relay.step.is_some_and(|s| s.pass == Pass::Fix) {
        let from = relay.handoff.as_ref().map(|h| h.from.clone()).unwrap_or_default();
        return crate::tf!("{name} is fixing what {from} found", name = name, from = from);
    }
    match mate.kind {
        Kind::Scout => crate::tf!("{name} is finding the code", name = name),
        Kind::Maker => crate::tf!("{name} is making the change", name = name),
        Kind::Critic => crate::tf!("{name} is reviewing the diff", name = name),
        Kind::Tester => crate::tf!("{name} is running the check", name = name),
        Kind::Writer => crate::tf!("{name} is updating the docs", name = name),
        Kind::Keeper => crate::tf!("{name} is checking the scope", name = name),
    }
}

fn state_word(s: LegState) -> String {
    match s {
        LegState::Passed => tr("Passed"),
        LegState::NoVerdict => tr("No verdict"),
        LegState::Blocked => tr("Found a problem"),
        LegState::Failed => tr("Failed"),
        LegState::Stopped => tr("Stopped"),
    }
}

impl VouyApp {
    pub fn open_crew(&mut self, cx: &mut Context<Self>) {
        self.settings_open = false;
        self.tides.open = false;
        self.ext.open = false;
        self.glide.open = false;
        self.menu = None;
        self.crew.open = true;
        self.crew.inspector_open = false;
        self.crew.problem = None;
        self.crew.refresh_cast();
        if self.crew.project.is_none() {
            // With no project open the app sits in the home folder, which is no place for a relay.
            let home = dirs::home_dir().unwrap_or_default();
            let here = Some(self.active_cwd()).filter(|p| !p.is_empty() && std::path::Path::new(p) != home && std::path::Path::new(p).is_dir());
            self.crew.project = here.or_else(|| self.crew.saved.project());
        }
        self.open_chat(cx);
        cx.spawn(async move |this, cx| {
            let past = cx.background_executor().spawn(async { relay::load_all_in(&relay::relays_dir()).iter().take(200).map(Past::of).collect::<Vec<_>>() }).await;
            let _ = this.update(cx, |app, cx| {
                app.crew.past = past;
                // Read from disk, a relay that is running looks stopped.
                if let Some(run) = &app.crew.run {
                    let entry = Past::of(&run.relay);
                    app.crew.past.retain(|p| p.id != entry.id);
                    app.crew.past.insert(0, entry);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Shows a team task: the one with this id, or the one that is running.
    fn open_relay(&mut self, id: String, cx: &mut Context<Self>) {
        self.close_mate_panel(cx);
        self.crew.page = Page::Task;
        self.crew.details = false;
        self.crew.view = None;
        self.crew.problem = None;
        self.crew.unfolded.clear();
        self.crew.remembered.clear();
        cx.notify();
        if self.crew.run.as_ref().is_some_and(|r| r.relay.id == id) {
            return;
        }
        let path = relay::relays_dir().join(format!("{id}.json"));
        self.crew.view = std::fs::read_to_string(path).ok().and_then(|t| Relay::from_value(&serde_json::from_str(&t).ok()?));
        if self.crew.view.is_none() {
            self.crew.problem = Some(tr("This team task can't be opened. Its file is missing or damaged."));
            self.open_chat(cx);
        }
    }

    /// Enter and the round button.
    fn send_crew_message(&mut self, cx: &mut Context<Self>) {
        let empty = self.crew.input.read(cx).text().trim().is_empty() && self.crew.attachments.is_empty();
        if empty { self.stop_answers(cx) } else { self.say(cx) }
    }

    /// Points the model menu at whoever the input goes to. An open menu or
    /// panel keeps the teammate it was opened for.
    fn aim(&mut self, cx: &mut Context<Self>) {
        if self.crew.inspector_open || self.menu.as_deref() == Some("model") {
            return;
        }
        self.crew.selected = self.answers_draft(cx);
    }

    /// Starts a relay without leaving the page. False when it can't, and
    /// `problem` says why.
    fn begin_relay(&mut self, title: String, goal: String, attached: Vec<String>, about: Option<String>, cx: &mut Context<Self>) -> bool {
        let over = goal.chars().count().saturating_sub(GOAL_CAP);
        if over > 0 {
            self.crew.problem = Some(crate::tf!("The goal is {n} characters too long. Put the details in a file and attach it.", n = over));
            cx.notify();
            return false;
        }
        let Some(cwd) = self.crew.project.clone().filter(|p| std::path::Path::new(p).is_dir()) else {
            self.crew.problem = Some(tr("Choose the project folder first."));
            cx.notify();
            return false;
        };
        self.close_mate_panel(cx);
        let Some(relay) = Relay::new(goal, cwd, attached, relay::runners(&self.crew.bots, &self.crew.lineup)) else { return false };
        let relay = relay.titled(&title);
        self.crew.view = None;
        self.crew.unfolded.clear();
        self.crew.remembered.clear();
        self.chat_relay_started(&relay, about);
        self.run_leg(relay, cx);
        true
    }

    fn retry_leg(&mut self, cx: &mut Context<Self>) {
        if self.crew.run.is_some() {
            return;
        }
        if let Some(mut relay) = self.crew.view.take() {
            if relay.retry() {
                self.run_leg(relay, cx);
            } else {
                self.crew.view = Some(relay);
            }
        }
    }

    pub fn cancel_crew(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = &self.crew.run {
            run.cancel.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    fn remember_relay(&mut self, relay: &Relay) {
        if let Err(e) = relay::save_in(&relay::relays_dir(), relay) {
            self.crew.problem = Some(crate::tf!("This team task could not be saved: {error}", error = e));
        }
        let entry = Past::of(relay);
        match self.crew.past.iter_mut().find(|p| p.id == relay.id) {
            Some(p) => *p = entry,
            None => self.crew.past.insert(0, entry),
        }
    }

    /// Runs the relay's current leg, then the next one, until it ends.
    fn run_leg(&mut self, relay: Relay, cx: &mut Context<Self>) {
        self.remember_relay(&relay);
        let cancel = Arc::new(AtomicBool::new(false));
        let model = self.config("model").map(|m| m.current.clone()).filter(|m| !m.is_empty());
        self.crew.run = Some(LiveRun { relay: relay.clone(), cancel: cancel.clone(), tools: vec![], waiting: false, started: Instant::now() });
        self.crew.show_all_tools = false;
        cx.notify();

        // Keeps the clock honest between engine events.
        let clock = cancel.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let going = this.update(cx, |app, cx| {
                    let going = app.crew.run.as_ref().is_some_and(|r| Arc::ptr_eq(&r.cancel, &clock));
                    if going && app.crew.open {
                        cx.notify();
                    }
                    going
                });
                if !going.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();

        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Result<LegEvent, Option<Leg>>>();
        let flag = cancel.clone();
        std::thread::spawn(move || {
            let events = tx.clone();
            let leg = relay::run_leg(&relay, model, flag, move |e| {
                let _ = events.unbounded_send(Ok(e));
            });
            let _ = tx.unbounded_send(Err(leg));
        });
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(message) = rx.next().await {
                let _ = this.update(cx, |app, cx| {
                    let Some(run) = app.crew.run.as_mut().filter(|r| Arc::ptr_eq(&r.cancel, &cancel)) else { return };
                    match message {
                        Ok(LegEvent::Waiting) => run.waiting = true,
                        Ok(LegEvent::Started) => run.waiting = false,
                        Ok(LegEvent::Run(RunEvent::ToolStart { id, name, target })) => run.tools.push((id, name, target, None)),
                        Ok(LegEvent::Run(RunEvent::ToolDone { id, ok })) => {
                            if let Some(t) = run.tools.iter_mut().rev().find(|t| t.0 == id && t.3.is_none()) {
                                t.3 = Some(ok);
                            }
                        }
                        Err(leg) => app.leg_done(leg, cx),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn leg_done(&mut self, leg: Option<Leg>, cx: &mut Context<Self>) {
        let Some(LiveRun { mut relay, cancel, .. }) = self.crew.run.take() else { return };
        let mate = relay.step.map(|s| s.mate).unwrap_or(0);
        let kind = relay.mates[mate].kind;
        let lost = || Leg::from_run(mate, kind, Pass::Forward, crew::Run { error: Some(tr("This leg ended unexpectedly.")), ..Default::default() }, vec![], 0);
        let mut leg = leg.unwrap_or_else(lost);
        // Stop was pressed as the leg ended, so nobody else starts.
        if cancel.load(Ordering::Relaxed) {
            leg.state = LegState::Stopped;
        }
        relay.finish(leg);
        self.chat_leg_done(&relay);
        if relay.running() {
            return self.run_leg(relay, cx);
        }
        self.remember_relay(&relay);
        if relay.state == State::Done {
            crate::config::play_done_sound();
        }
        self.chat_relay_ended(&relay, cx);
        if self.crew.view.is_none() {
            self.crew.view = Some(relay);
        }
    }

    fn open_mate_panel(&mut self, id: &str, cx: &mut Context<Self>) {
        self.close_mate_panel(cx);
        let Some(bot) = self.crew.bots.iter().find(|b| b.id == id).cloned() else { return };
        self.crew.edit_name.update(cx, |i, cx| i.set_text(bot.name, cx));
        self.crew.edit_role.update(cx, |i, cx| i.set_text(bot.role, cx));
        self.crew.edit_extra.update(cx, |i, cx| i.set_text(bot.personality, cx));
        self.crew.selected = Some(bot.id);
        self.crew.inspector_open = true;
        self.crew.confirm_remove = false;
        self.crew.looks_open = false;
        cx.notify();
    }

    /// Closing the panel keeps what was typed.
    fn close_mate_panel(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.crew.inspector_open) {
            return;
        }
        let text = |e: &Entity<TextInput>| e.read(cx).text().trim().to_string();
        let (name, role, extra) = (text(&self.crew.edit_name), text(&self.crew.edit_role), text(&self.crew.edit_extra));
        let Some(bot) = self.crew.selected.take().and_then(|id| self.crew.bots.iter().find(|b| b.id == id).cloned()) else { return };
        let name = if name.is_empty() { bot.name.clone() } else { relay::clip(&name, 40) };
        if (&name, &role, &extra) != (&bot.name, &bot.role, &bot.personality) {
            let saved = match Kind::from_id(&bot.id) {
                Some(kind) => Settings::edit(|s| {
                    s.set(&bot.id, "name", if name == kind.name() { "" } else { &name });
                    s.set(&bot.id, "extra", &extra);
                }),
                None => crew::patch_bot(&bot.id, json!({"name": name, "role": role, "personality": extra})).map(|_| ()),
            };
            self.crew.problem = saved.err();
            self.crew.refresh_cast();
        }
        self.aim(cx);
        cx.notify();
    }

    /// The model menu, for the one teammate it was opened for.
    pub fn set_crew_model(&mut self, model: Option<String>, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.crew.selected.iter().cloned().collect();
        self.crew.problem = None;
        for id in ids {
            if let Err(e) = crew::set_model(&id, model.as_deref()) {
                self.crew.problem = Some(e);
                break;
            }
            if let Some(bot) = self.crew.bots.iter_mut().find(|b| b.id == id) {
                bot.model = model.clone();
            }
        }
        cx.notify();
    }

    fn dress_mate(&mut self, look: String, cx: &mut Context<Self>) {
        if let Some(id) = self.crew.selected.clone() {
            self.crew.problem = Settings::edit(|s| s.set(&id, "look", &look)).err();
            self.crew.looks.insert(id, look);
        }
        cx.notify();
    }

    fn set_mate_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        if let Some(id) = self.crew.selected.clone() {
            self.crew.problem = crew::patch_bot(&id, json!({"avatar_idx": kind as usize})).err();
            self.crew.refresh_cast();
        }
        cx.notify();
    }

    fn add_mate(&mut self, cx: &mut Context<Self>) {
        self.close_mate_panel(cx);
        let mut bot = Settings::load().character(Kind::Maker);
        bot.id = format!("mate-{}", crew::now_ms());
        bot.name = tr("New teammate");
        bot.role = tr("Teammate");
        bot.personality = String::new();
        bot.model = None;
        bot.pinned = false;
        let look = crate::wardrobe::surprise(crew::now_ms());
        self.crew.problem = crew::add_bot(&bot).and_then(|_| Settings::edit(|s| s.set(&bot.id, "look", &look))).err();
        self.crew.refresh_cast();
        self.open_chat(cx);
        self.crew.details = true;
        self.open_mate_panel(&bot.id, cx);
    }

    /// Takes the teammate in the panel out of the crew. The panel asks first.
    fn remove_mate(&mut self, cx: &mut Context<Self>) {
        self.crew.confirm_remove = false;
        if self.crew.bots.len() < 2 {
            self.crew.problem = Some(tr("Keep at least one teammate."));
            return cx.notify();
        }
        self.crew.inspector_open = false;
        if let Some(bot) = self.crew.selected.take().and_then(|id| self.crew.bots.iter().find(|b| b.id == id).cloned()) {
            self.crew.problem = crew::remove_mate(&bot).err();
            self.forget_asks(&bot.id, cx);
            self.crew.refresh_cast();
        }
        self.aim(cx);
        cx.notify();
    }

    fn bring_back(&mut self, kind: Kind, cx: &mut Context<Self>) {
        self.crew.problem = crew::bring_back(kind).err();
        self.crew.refresh_cast();
        self.aim(cx);
        cx.notify();
    }

    fn choose_crew_folder(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(tr("Open").into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.first().map(|p| p.to_string_lossy().into_owned())
            {
                let _ = this.update(cx, |app, cx| app.set_crew_project(path, cx));
            }
        })
        .detach();
        cx.notify();
    }

    fn set_crew_project(&mut self, path: String, cx: &mut Context<Self>) {
        self.menu = None;
        self.crew.problem = Settings::edit(|s| s.set_project(&path)).err();
        self.crew.project = Some(path);
        cx.notify();
    }

    /// Somebody's round face, by id.
    fn head(&self, id: &str, size: f32, cx: &Context<Self>) -> AnyElement {
        self.head_doing(id, size, None, cx)
    }

    /// The same, moving when `doing` gives a key and a motion.
    fn head_doing(&self, id: &str, size: f32, doing: Option<(SharedString, &'static str)>, cx: &Context<Self>) -> AnyElement {
        let look = self.crew.look_of(id);
        if !crew_pets_enabled() {
            let ink = faces::ink(&look, Theme::get(cx).is_dark());
            let letter: String = self.crew.name_of(id).chars().take(1).flat_map(char::to_uppercase).collect();
            return div().size(px(size)).flex_none().flex().items_center().justify_center().rounded_full().bg(ink.opacity(0.2)).text_size(px(size * 0.44)).font_weight(FontWeight::SEMIBOLD).text_color(ink).child(letter).into_any_element();
        }
        match doing {
            Some((key, motion)) => face(look, size).moving(key, motion).into_any_element(),
            None => face(look, size).into_any_element(),
        }
    }

    /// Faces that overlap a little, each with a rim in the color behind it.
    fn heads(&self, ids: &[String], size: f32, behind: gpui::Hsla, cx: &Context<Self>) -> gpui::Div {
        let rim = (size * 0.08).max(1.5);
        div().flex().flex_none().items_center().children(ids.iter().enumerate().map(|(i, id)| div().when(i > 0, |d| d.ml(px(-size * 0.34))).p(px(rim)).rounded_full().bg(behind).child(self.head(id, size, cx))))
    }

    /// What the title bar shows while Crew is open.
    pub fn crew_topbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let c = &self.crew;
        let words = |s: String| div().min_w_0().truncate().text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(t.text).child(s);
        let row = div().flex_1().min_w_0().h_full().flex().items_center().gap(px(8.)).pl(px(8.));
        if c.page == Page::Task {
            return row
                .child(crate::ui::title_button("crew-back-chat", "arrow-left", 16.5, cx, cx.listener(|this, _, _, cx| this.open_chat(cx))))
                .child(words(tr("Crew chat")))
                .child(div().flex_1().h_full().map(crate::ui::titlebar_space))
                .into_any_element();
        }
        let ids: Vec<String> = c.bots.iter().take(3).map(|b| b.id.clone()).collect();
        row.child(self.heads(&ids, 24., t.canvas, cx))
            .child(words(tr("Crew")))
            .child(div().flex_1().h_full().map(crate::ui::titlebar_space))
            .child(self.render_project_chip("crew-project", cx))
            .child(crate::ui::title_button("crew-top-task", "todo", 17., cx, cx.listener(|this, _, _, cx| this.new_draft(String::new(), vec![], None, cx))).tooltip(crate::studio::ui::tip(tr("New team task"))))
            .child(
                crate::ui::title_button("crew-info", "info", 17.5, cx, cx.listener(|this, _, _, cx| {
                    this.close_mate_panel(cx);
                    this.crew.details = !this.crew.details;
                    cx.notify();
                }))
                .when(c.details, |d| d.bg(t.selected))
                .tooltip(crate::studio::ui::tip(tr("Chat details"))),
            )
            .into_any_element()
    }

    pub fn render_crew_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = crate::theme::sidebar_palette(cx);
        let c = &self.crew;
        let chat = c.page == Page::Chat;
        let shown = c.shown().map(|r| r.id.clone()).filter(|_| !chat);
        let rows: Vec<AnyElement> = c
            .past
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let id = p.id.clone();
                let on = shown.as_deref() == Some(p.id.as_str());
                let (picture, word, ink) = state_look(&p.state, &t);
                div()
                    .id(("crew-past", i))
                    .px(px(8.))
                    .py(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.selected))
                    .when(!on, |d| d.hover(|s| s.bg(t.hover)))
                    .child(icon(picture, 15., ink))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_size(px(13.)).line_height(px(18.)).text_color(if on { t.text } else { t.soft }).child(p.title.clone()))
                            .child(div().text_size(px(11.5)).line_height(px(15.)).text_color(t.muted).child(format!("{word}  ·  {}", crate::threads::ago(p.created_ms)))),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.open_relay(id.clone(), cx)))
                    .into_any_element()
            })
            .collect();
        let none = rows.is_empty();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .px(px(8.))
            .gap(px(2.))
            .child(self.nav_row("crew-chat", "chat", tr("Crew chat"), None, chat, cx).on_click(cx.listener(|this, _, _, cx| {
                this.close_mate_panel(cx);
                this.open_chat(cx);
            })))
            .child(self.nav_row("crew-new", "todo", tr("New team task"), None, false, cx).on_click(cx.listener(|this, _, _, cx| this.new_draft(String::new(), vec![], None, cx))))
            .child(self.nav_row("crew-add", "plus", tr("New teammate"), None, false, cx).on_click(cx.listener(|this, _, _, cx| this.add_mate(cx))))
            .child(div().px(px(8.)).pt(px(16.)).pb(px(4.)).text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(t.muted).child(tr("Team tasks")))
            .when(none, |d| d.child(div().px(px(8.)).text_size(px(12.5)).line_height(px(18.)).text_color(t.muted).child(tr("Teammates work on one goal, one after another."))))
            .child(div().id("crew-past").flex_1().min_h_0().overflow_y_scroll().pb(px(16.)).children(rows))
            .into_any_element()
    }

    /// The project folder, and a menu to change it. `id` tells the places apart.
    fn render_project_chip(&self, id: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let open = self.menu.as_deref() == Some(id);
        let current = self.crew.project.clone();
        let label = current.as_deref().map(crate::threads::display_name).unwrap_or_else(|| tr("Choose folder"));
        let menu = open.then(|| {
            let rows: Vec<_> = self
                .projects
                .iter()
                .filter(|p| !p.path.is_empty())
                .take(12)
                .enumerate()
                .map(|(i, p)| {
                    let path = p.path.clone();
                    menu_item(("crew-pr", i), p.name.clone(), current.as_deref() == Some(p.path.as_str()), cx).on_click(cx.listener(move |this, _, _, cx| this.set_crew_project(path.clone(), cx)))
                })
                .collect();
            let list = div()
                .w(px(230.))
                .p(px(5.))
                .rounded(px(16.))
                .bg(t.menu)
                .occlude()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    cx.notify();
                }))
                .children(rows)
                .child(menu_item("crew-pr-other", tr("Choose folder"), false, cx).on_click(cx.listener(|this, _, _, cx| this.choose_crew_folder(cx))));
            let in_header = id == "crew-project";
            let anchor = if in_header { gpui::Anchor::TopRight } else { gpui::Anchor::BottomLeft };
            deferred(anchored().anchor(anchor).snap_to_window_with_margin(px(8.)).child(div().when(in_header, |d| d.pt(px(6.))).when(!in_header, |d| d.pb(px(6.))).child(list))).priority(2)
        });
        div()
            .flex_none()
            .when(id == "crew-project", |d| d.occlude())
            .children(menu)
            .child(
                div()
                    .id(id)
                    .h(px(26.))
                    .px(px(9.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded_full()
                    .cursor_pointer()
                    .when(open, |d| d.bg(t.hover))
                    .hover(|s| s.bg(t.hover))
                    .text_size(px(12.5))
                    .text_color(t.muted)
                    .child(icon("folder", 13.5, t.muted))
                    .child(div().max_w(px(160.)).truncate().child(label))
                    .child(icon("chevron-down", 10., t.faint))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.menu = (!open).then(|| id.to_string());
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    /// The message box. `above` sits on top of it.
    fn crew_input(&self, above: Vec<AnyElement>, busy: bool, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        self.take_crew_focus(window, cx);
        let t = *Theme::get(cx);
        // An open panel shows the same menu for its teammate.
        let model_pick = if self.crew.inspector_open { None } else { self.model_selector(cx) };
        let text = self.crew.input.read(cx);
        let expanded = text.text().contains('\n');
        let empty = text.text().trim().is_empty() && self.crew.attachments.is_empty();
        let stop = busy && empty;
        let on = stop || !empty;
        div().flex_none().w_full().pt(px(6.)).pb(px(8.)).child(
            div()
                .w_full()
                .max_w(px(720.))
                .mx_auto()
                .px(px(28.))
                .children(self.crew.problem.clone().map(|p| {
                    div().pb(px(8.)).px(px(8.)).flex().items_center().gap(px(8.)).text_size(px(13.)).line_height(px(18.)).text_color(t.danger).child(icon("alert", 14., t.danger)).child(div().flex_1().min_w_0().child(p)).child(icon_button("crew-problem-close", "close", 12., cx, cx.listener(|this, _, _, cx| {
                        this.crew.problem = None;
                        cx.notify();
                    })))
                }))
                .children(above)
                .child(
                    div()
                        .w_full()
                        .pl(px(8.))
                        .pr(px(9.))
                        .py(px(8.))
                        .rounded(px(24.))
                        .bg(t.composer)
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .when(!self.crew.attachments.is_empty(), |d| {
                            d.child(div().px(px(4.)).flex().flex_wrap().gap(px(6.)).children(self.crew.attachments.iter().enumerate().map(|(i, f)| {
                                self.file_pill(f, cx).pr(px(3.)).child(icon_button(("crew-file-off", i), "close", 10., cx, cx.listener(move |this, _, _, cx| {
                                    if i < this.crew.attachments.len() {
                                        this.crew.attachments.remove(i);
                                    }
                                    cx.notify();
                                })).size(px(20.)))
                            }).collect::<Vec<_>>()))
                        })
                        .child(
                            div()
                                .flex()
                                .map(|d| if expanded { d.items_end() } else { d.items_center() })
                                .gap(px(6.))
                                .child(icon_button("cr-attach", "plus", 17., cx, cx.listener(|this, _, _, cx| this.pick_files(cx))))
                                .child(div().flex_1().min_w_0().when(expanded, |d| d.py(px(3.))).child(self.crew.input.clone()))
                                .children(model_pick)
                                .child(
                                    div()
                                        .id("cr-send")
                                        .size(px(30.))
                                        .rounded_full()
                                        .bg(if on { t.accent } else { t.selected })
                                        .when(on, |d| d.cursor_pointer().hover(|s| s.opacity(0.88)))
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .justify_center()
                                        .child(if stop { div().size(px(11.)).rounded(px(3.)).bg(t.on_accent).into_any_element() } else { icon("send", 16., if on { t.on_accent } else { t.faint }).into_any_element() })
                                        .on_click(cx.listener(|this, _, _, cx| this.send_crew_message(cx))),
                                ),
                        ),
                ),
        )
    }

    fn file_pill(&self, path: &str, cx: &Context<Self>) -> gpui::Div {
        let t = *Theme::get(cx);
        let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string());
        div().h(px(26.)).max_w(px(220.)).px(px(10.)).flex().items_center().gap(px(6.)).rounded_full().bg(t.hover).text_size(px(12.)).text_color(t.soft).child(crate::file_icons::mark(path, 14., &t)).child(div().min_w_0().truncate().child(name))
    }

    fn fold_button(&self, id: impl Into<gpui::ElementId>, label: String, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = *Theme::get(cx);
        div().id(id).flex_none().py(px(3.)).cursor_pointer().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(t.muted).hover(|s| s.text_color(t.text)).child(label)
    }

    /// Lets a list fade out under the title bar, once it is scrolled, and above
    /// what is below it. The same steps as in the main chat.
    fn fades(&self, scrolled: gpui::Pixels, below: bool, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = *Theme::get(cx);
        let (mut mid, mut clear) = (t.canvas, t.canvas);
        mid.a = 0.72;
        clear.a = 0.;
        let band = |angle, from, to| gpui::linear_gradient(angle, gpui::linear_color_stop(from, 0.), gpui::linear_color_stop(to, 1.));
        let side = || div().absolute().left_0().right(px(10.)).flex().flex_col();
        let mut out = vec![];
        if scrolled < px(-2.) {
            out.push(side().top_0().opacity((-f32::from(scrolled) / 40.).clamp(0., 1.)).child(div().h(px(18.)).bg(band(180., t.canvas, mid))).child(div().h(px(38.)).bg(band(180., mid, clear))).into_any_element());
        }
        if below {
            out.push(side().bottom_0().child(div().h(px(52.)).bg(band(0., mid, clear))).child(div().h(px(28.)).bg(band(0., t.canvas, mid))).into_any_element());
        }
        out
    }

    /// Escape closes what opened last. False when nothing was open.
    fn close_top(&mut self, cx: &mut Context<Self>) -> bool {
        let c = &mut self.crew;
        let closed = c.chat.stop_picking()
            || self.menu.take().is_some()
            || c.draft.take().is_some()
            || std::mem::take(&mut c.confirm_remove)
            || if c.inspector_open {
                self.close_mate_panel(cx);
                true
            } else {
                std::mem::take(&mut c.details)
            };
        if closed {
            self.focus_crew_input();
            cx.notify();
        }
        closed
    }

    /// `w` and `h` are the room the main area has.
    pub fn render_crew(&self, w: f32, h: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = &self.crew;
        // Beside the chat when there is room for both, else over it.
        let beside = c.details && w >= 860.;
        let room = if beside { w - 324. } else { w };
        let page = if c.page == Page::Chat { self.render_chat(room, h, window, cx) } else { self.render_task(cx) };
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && this.close_top(cx) {
                    cx.stop_propagation();
                }
            }))
            .child(div().relative().flex_1().min_w_0().h_full().flex().flex_col().child(page))
            .when(c.details, |d| {
                let panel = div().h_full().w(px(324.)).max_w_full().pl(px(4.)).pr(px(12.)).pb(px(12.)).child(self.render_details(cx));
                d.child(if beside { panel.flex_none() } else { panel.absolute().top_0().right_0() })
            })
            .when(c.draft.is_some(), |d| d.child(self.render_draft(cx)))
            .into_any_element()
    }
}
