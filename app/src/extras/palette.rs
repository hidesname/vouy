//! A list to pick from by typing. It opens as the command palette, the saved
//! prompts, the models to try again with, what was said in any task, the open
//! task's messages, the day's work, or the messages that wait.

use std::ops::Range;

use gpui::{AnyElement, AppContext, Context, Entity, Focusable, FontWeight, IntoElement, ParentElement, ScrollHandle, Styled, Subscription, Window, div, prelude::*, px};

use super::{EXPORT, FIND, MESSAGES, PROMPTS, RETRY, SEARCH, TODAY, WAITING, messages, on, prompts, search_all, today};
use crate::app::{RightTab, VouyApp};
use crate::i18n::tr;
use crate::theme::Theme;
use crate::ui::{icon, icon_button, spinner};
use crate::ui::text_input::{InputEvent, PickDown, PickEnter, PickUp, TextInput};
use crate::view_settings::Section;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Commands,
    Prompts,
    Models,
    Search,
    Messages,
    Today,
    Waiting,
}

pub struct Palette {
    pub(super) open: Option<Mode>,
    input: Entity<TextInput>,
    at: usize,
    scroll: ScrollHandle,
}

impl Palette {
    pub fn new(cx: &mut Context<VouyApp>) -> (Self, Vec<Subscription>) {
        let input = cx.new(|cx| TextInput::new("Type to search", cx).translated());
        let sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| {
            if let InputEvent::Changed = ev {
                this.extras.palette.at = 0;
                this.extras.palette.scroll.scroll_to_item(0);
                if this.extras.palette.open == Some(Mode::Search) {
                    let words = this.extras.palette.input.read(cx).text().to_string();
                    this.search_all_changed(words, cx);
                }
                cx.notify();
            }
        });
        (Self { open: None, input, at: 0, scroll: ScrollHandle::new() }, vec![sub])
    }

    pub(super) fn focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.input.focus_handle(cx).is_focused(window)
    }

    pub(super) fn type_in(&self, text: &str, cx: &mut gpui::App) {
        let text = text.to_string();
        self.input.update(cx, |i, cx| i.set_text(text, cx));
    }
}

#[derive(Clone, PartialEq, Debug)]
enum Act {
    New,
    OpenFolder,
    Stop,
    Fork,
    Sidebar,
    Panel,
    Tab(&'static str),
    Extra(&'static str),
    Settings(Section),
    Task(String),
    SavePrompt,
    Prompt(String),
    Model(String),
    /// A task and the words to look for in it.
    Hit(String, String),
    Message(usize),
    Day(u8),
    CopyDay,
    /// Its place in the line and its text.
    Waiting(usize, String),
}

#[derive(Clone, Debug)]
struct Entry {
    icon: &'static str,
    label: String,
    detail: String,
    /// A second line, with the part of it that matches.
    note: Option<(String, Range<usize>)>,
    act: Act,
}

fn entry(icon: &'static str, label: impl Into<String>, detail: impl Into<String>, act: Act) -> Entry {
    Entry { icon, label: label.into(), detail: detail.into(), note: None, act }
}

/// Entries that hold every word typed, best first: a name that starts with the
/// query, then one with a word that does, then the rest in their own order.
fn search(entries: Vec<Entry>, query: &str) -> Vec<Entry> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return entries;
    }
    let mut out: Vec<(u8, Entry)> = entries
        .into_iter()
        .filter_map(|e| {
            let label = e.label.to_lowercase();
            let hay = format!("{label} {}", e.detail.to_lowercase());
            if !q.split_whitespace().all(|w| hay.contains(w)) {
                return None;
            }
            let rank = if label.starts_with(&q) { 0 } else if label.split_whitespace().any(|w| w.starts_with(&q)) { 1 } else { 2 };
            Some((rank, e))
        })
        .collect();
    out.sort_by_key(|(rank, _)| *rank);
    out.into_iter().map(|(_, e)| e).collect()
}

const MAX_ROWS: usize = 60;

#[derive(Clone, Copy, PartialEq)]
enum Change {
    Up,
    Down,
    Remove,
}

/// Dims the window behind a card that floats over it.
pub(super) fn veil(card: impl IntoElement, cx: &gpui::App) -> AnyElement {
    let mut veil = Theme::get(cx).canvas;
    veil.a = 0.5;
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .occlude()
        .bg(veil)
        .flex()
        .justify_center()
        .items_start()
        .px(px(20.))
        .pt(px(110.))
        .pb(px(20.))
        .child(card)
        .into_any_element()
}

impl VouyApp {
    pub(crate) fn toggle_palette(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.extras.palette.open == Some(mode) {
            return self.close_palette(cx);
        }
        if self.onboarding.is_some() || self.media_viewer.is_some() {
            return;
        }
        self.menu = None;
        self.extras.palette.open = Some(mode);
        self.extras.palette.at = 0;
        self.extras.palette.scroll = ScrollHandle::new();
        self.extras.palette.input.update(cx, |i, cx| i.clear(cx));
        window.focus(&self.extras.palette.input.focus_handle(cx), cx);
        cx.notify();
    }

    fn close_palette(&mut self, cx: &mut Context<Self>) {
        if self.extras.palette.open.take() == Some(Mode::Search) {
            self.search_all_done();
        }
        self.pending_composer_focus = true;
        cx.notify();
    }

    fn move_palette(&mut self, up: bool, cx: &mut Context<Self>) {
        let Some(mode) = self.extras.palette.open else { return };
        let n = self.palette_entries(mode, cx).len();
        if n > 0 {
            let p = &mut self.extras.palette;
            p.at = (p.at.min(n - 1) + if up { n - 1 } else { 1 }) % n;
            p.scroll.scroll_to_item(p.at);
            cx.notify();
        }
    }

    fn palette_entries(&self, mode: Mode, cx: &gpui::App) -> Vec<Entry> {
        let query = self.extras.palette.input.read(cx).text().to_string();
        // These have looked at the words already.
        match mode {
            Mode::Search => {
                let found = &self.extras.found;
                return found.hits.iter().map(|h| Entry { note: Some((h.text.clone(), h.mark.clone())), ..entry("task", h.title.clone(), h.project.clone(), Act::Hit(h.id.clone(), found.query.trim().to_string())) }).collect();
            }
            Mode::Messages => {
                let items = self.session().map(|s| s.items.as_slice()).unwrap_or_default();
                return messages::list(items, &query).into_iter().map(|m| Entry { note: (!m.answer.is_empty()).then_some((m.answer, 0..0)), ..entry("chat", if m.text.is_empty() { tr("Attachment") } else { m.text }, m.nth.to_string(), Act::Message(m.at)) }).collect();
            }
            _ => {}
        }
        let mut rows = search(
            match mode {
                Mode::Commands => self.command_entries(!query.trim().is_empty()),
                Mode::Prompts => prompts::load().into_iter().map(|p| entry("chat", p.title(), "", Act::Prompt(p.0))).collect(),
                Mode::Today => self.day_entries(),
                Mode::Waiting => self.waiting().into_iter().enumerate().map(|(i, text)| entry("clock", text.split_whitespace().collect::<Vec<_>>().join(" "), "", Act::Waiting(i, text))).collect(),
                Mode::Search | Mode::Messages => vec![],
                Mode::Models => self
                    .config("model")
                    .map(|m| m.options.iter().filter(|o| o.value != m.current).map(|o| entry("retry", crate::brand::model_name(&o.name), o.group.clone().unwrap_or_else(|| o.value.split('/').next().unwrap_or_default().into()), Act::Model(o.value.clone()))).collect())
                    .unwrap_or_default(),
            },
            &query,
        );
        rows.truncate(MAX_ROWS);
        let writing = self.input.read(cx).text().trim();
        if mode == Mode::Prompts && query.trim().is_empty() && !writing.is_empty() && !prompts::load().iter().any(|p| p.0 == writing) {
            rows.insert(0, entry("plus", tr("Save the message you're writing"), "", Act::SavePrompt));
        }
        rows
    }

    /// The day's tasks, then what can be done with the list.
    fn day_entries(&self) -> Vec<Entry> {
        let day = &self.extras.day;
        let mut out: Vec<Entry> = day.tasks.iter().map(|d| Entry { note: Some((today::counts(d), 0..0)), ..entry("task", d.title.clone(), d.project.clone(), Act::Task(d.id.clone())) }).collect();
        if !out.is_empty() {
            out.push(entry("copy", tr("Copy as Markdown"), "", Act::CopyDay));
        } else if day.back == 0 && !day.busy {
            out.push(entry("compose", tr("New task"), "", Act::New));
        }
        if day.back < today::DAYS {
            out.push(entry("arrow-left", tr("The day before"), "", Act::Day(day.back + 1)));
        }
        if day.back > 0 {
            out.push(entry("arrow-right", tr("The day after"), "", Act::Day(day.back - 1)));
        }
        out
    }

    /// Moves the marked message up or down the line, or takes it out.
    fn change_waiting(&mut self, at: usize, change: Change, cx: &mut Context<Self>) {
        let mut rows = self.palette_entries(Mode::Waiting, cx);
        if rows.is_empty() {
            return;
        }
        let at = at.min(rows.len() - 1);
        let Act::Waiting(place, text) = rows.swap_remove(at).act else { return };
        match change {
            Change::Remove => self.waiting_remove(place, &text, cx),
            Change::Up | Change::Down => {
                let to = self.waiting_move(place, &text, change == Change::Up, cx);
                // Marks follow the message only while every message is listed.
                if let Some(to) = to.filter(|_| self.extras.palette.input.read(cx).is_empty()) {
                    self.extras.palette.at = to;
                    self.extras.palette.scroll.scroll_to_item(to);
                }
            }
        }
    }

    fn command_entries(&self, searching: bool) -> Vec<Entry> {
        let in_task = !self.is_empty_thread();
        let running = self.session().is_some_and(|s| s.running);
        let act = String::new();
        let mut out = vec![entry("compose", tr("New task"), act.clone(), Act::New)];
        if running {
            out.push(entry("stop", tr("Stop task"), act.clone(), Act::Stop));
        }
        if in_task {
            for (key, ic, label) in [(FIND, "search", "Find in conversation"), (MESSAGES, "chat", "Go to a message"), (WAITING, "clock", "Waiting messages"), (RETRY, "retry", "Try again with another model"), (EXPORT, "download", "Export to Markdown")] {
                if on(key) {
                    out.push(entry(ic, tr(label), act.clone(), Act::Extra(key)));
                }
            }
            out.push(entry("fork", tr("Fork task"), act.clone(), Act::Fork));
        }
        for (key, ic, label) in [(SEARCH, "search-code", "Search in all tasks"), (TODAY, "calendar", "What you did today")] {
            if on(key) {
                out.push(entry(ic, tr(label), act.clone(), Act::Extra(key)));
            }
        }
        if on(PROMPTS) {
            out.push(entry("chat", tr("Saved prompts"), act.clone(), Act::Extra(PROMPTS)));
        }
        for (key, ic, label) in [("memory", "memory", "What Vouy has learned"), ("review", "brands/github", "Review changes"), ("files", "tab-files", "Browse files")] {
            out.push(entry(ic, tr(label), act.clone(), Act::Tab(key)));
        }
        out.push(entry("folder-open", tr("Open folder"), act.clone(), Act::OpenFolder));
        if searching {
            out.push(entry("sidebar", tr("Toggle sidebar"), act.clone(), Act::Sidebar));
            out.push(entry("panel", tr("Toggle side panel"), act, Act::Panel));
        }
        let mut tasks: Vec<_> = self.projects.iter().flat_map(|p| p.threads.iter().map(move |t| (p, t))).filter(|(_, t)| !self.archived.contains(&t.id) && self.active.as_ref() != Some(&t.id)).collect();
        tasks.sort_by_key(|(_, t)| std::cmp::Reverse(t.updated));
        // Untouched, the list is short: what to do here, and the latest tasks.
        let shown = if searching { usize::MAX } else { 6 };
        out.extend(tasks.into_iter().take(shown).map(|(p, t)| entry("task", t.title.clone(), p.name.clone(), Act::Task(t.id.clone()))));
        if searching {
            for (section, label) in [
                (Section::General, "General"),
                (Section::Appearance, "Appearance"),
                (Section::Memory, "Memory"),
                (Section::Extras, "Extras"),
                (Section::Import, "Import"),
                (Section::Shortcuts, "Shortcuts"),
                (Section::Providers, "Providers"),
                (Section::Runtime, "Agent & Runtime"),
                (Section::Usage, "Usage"),
                (Section::Skills, "Skills"),
                (Section::About, "About"),
            ] {
                out.push(entry("settings", tr(label), tr("Settings"), Act::Settings(section)));
            }
        }
        out
    }

    fn run_palette(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        if let Act::Day(back) = act {
            self.extras.palette.at = 0;
            self.extras.palette.input.update(cx, |i, cx| i.clear(cx));
            return self.show_day(back, cx);
        }
        self.close_palette(cx);
        match act {
            Act::New => self.new_thread(cx),
            Act::OpenFolder => self.pick_folder(cx),
            Act::Stop => self.cancel(cx),
            Act::Fork => {
                if let Some(id) = self.active.clone() {
                    self.fork_thread(id, cx);
                }
            }
            Act::Sidebar => self.toggle_sidebar(cx),
            Act::Panel => self.toggle_right_panel(cx),
            Act::Tab(key) => {
                self.settings_open = false;
                self.open_right_tab(match key { "memory" => RightTab::Memory, "files" => RightTab::Files, _ => RightTab::Review }, cx);
                if key == "memory" {
                    self.pending_composer_focus = false;
                    self.memory_ui.focus_add(window, cx);
                }
            }
            Act::Extra(key) => {
                self.pending_composer_focus = false;
                self.run_extra(key, window, cx);
            }
            Act::Settings(section) => self.show_settings(section, cx),
            Act::Task(id) => {
                let thread = self.projects.iter().flat_map(|p| p.threads.iter()).find(|t| t.id == id).cloned();
                if let Some(t) = thread {
                    self.open(&t, cx);
                }
            }
            Act::SavePrompt => {
                let text = self.input.read(cx).text().to_string();
                let notice = match prompts::save(&text) {
                    Ok(()) => tr("Saved. Open your prompts to use it again."),
                    Err(e) => tr(&e),
                };
                self.extras_notice(notice, cx);
            }
            Act::Prompt(text) => self.use_prompt(text, window, cx),
            Act::Hit(id, query) => self.open_hit(id, query, window, cx),
            Act::Message(at) => self.go_to_message(at, cx),
            Act::Day(_) => {}
            Act::CopyDay => self.copy_day(cx),
            Act::Waiting(at, text) => self.waiting_edit(at, &text, cx),
            Act::Model(model) => self.retry_with(model, cx),
        }
    }

    pub(super) fn render_palette(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = &self.extras.palette;
        let mode = p.open?;
        let t = *Theme::get(cx);
        let rows = self.palette_entries(mode, cx);
        let at = p.at.min(rows.len().saturating_sub(1));
        let title = match mode {
            Mode::Commands => None,
            Mode::Prompts => Some(tr("Saved prompts")),
            Mode::Models => Some(tr("Try again with another model")),
            Mode::Search => Some(tr("Search in all tasks")),
            Mode::Messages => Some(tr("Go to a message")),
            Mode::Today => Some(self.extras.day.name()),
            Mode::Waiting => Some(tr("Waiting messages")),
        };
        let day = &self.extras.day;
        let busy = (mode == Mode::Search && self.extras.found.busy) || (mode == Mode::Today && day.busy);
        // One quiet line about the list, where it helps.
        let about = match mode {
            Mode::Today if day.busy => None,
            Mode::Today if day.tasks.is_empty() => Some(tr("No tasks on this day.")),
            Mode::Today => Some(day.total()),
            Mode::Prompts => Some(tr("Write {{name}} in a prompt to fill it in each time.")),
            Mode::Waiting if !rows.is_empty() => Some(tr("Enter puts a message back in the message box. Alt with an arrow moves it. Shift with Backspace removes it.")),
            _ => None,
        };
        let empty = match (mode, p.input.read(cx).text().trim().is_empty()) {
            (Mode::Prompts, true) => tr("No saved prompts yet. Write a message, then open this list to save it."),
            (Mode::Models, true) => tr("No other models are connected. Add one in Settings, under Providers."),
            (Mode::Waiting, true) => tr("Nothing is waiting. What you send while Vouy works waits here for its turn."),
            (Mode::Search, _) if !search_all::long_enough(p.input.read(cx).text()) => tr("Type words you remember from any task."),
            (Mode::Search, _) if busy => tr("Searching..."),
            _ => tr("No matches"),
        };
        let none = rows.is_empty();
        let last = rows.len().saturating_sub(1);
        let list = rows.into_iter().enumerate().map(|(i, e)| {
            let act = e.act.clone();
            let (color, tall) = (if i == at { t.text } else { t.muted }, e.note.is_some());
            let move_or_drop = (mode == Mode::Waiting).then(|| {
                let small = |id: &'static str, ic: &'static str, change: Change| {
                    icon_button((id, i), ic, 14., cx, cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.change_waiting(i, change, cx);
                    }))
                    .size(px(24.))
                };
                div()
                    .flex()
                    .flex_none()
                    .gap(px(2.))
                    .when(i > 0, |d| d.child(small("wait-up", "arrow-up", Change::Up)))
                    .when(i < last, |d| d.child(small("wait-down", "arrow-down", Change::Down)))
                    .child(small("wait-drop", "trash", Change::Remove))
            });
            div()
                .id(("pal", i))
                .h(px(if tall { 52. } else { 36. }))
                .flex_none()
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(12.))
                .cursor_pointer()
                .when(i == at, |d| d.bg(t.selected))
                .when(i != at, |d| d.hover(|s| s.bg(t.hover)))
                .child(icon(e.icon, 15., color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(t.text).child(e.label))
                        .children(e.note.map(|(text, mark)| {
                            let marks = (!mark.is_empty()).then(|| (mark, gpui::HighlightStyle { color: Some(t.text), font_weight: Some(FontWeight::MEDIUM), ..Default::default() }));
                            div().truncate().text_size(px(12.)).text_color(t.muted).child(gpui::StyledText::new(text).with_highlights(marks))
                        })),
                )
                .child(div().flex_none().max_w(px(180.)).truncate().text_size(px(12.)).text_color(t.muted).child(e.detail))
                .children(move_or_drop)
                .on_click(cx.listener(move |this, _, window, cx| this.run_palette(act.clone(), window, cx)))
        });
        let card = div()
            .id("palette")
            .occlude()
            .w(px(600.))
            .max_w_full()
            .max_h_full()
            .p(px(8.))
            .flex()
            .flex_col()
            .rounded(px(20.))
            .bg(t.menu)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_palette(cx)))
            .key_context("Picker")
            .on_action(cx.listener(|this, _: &PickUp, _, cx| this.move_palette(true, cx)))
            .on_action(cx.listener(|this, _: &PickDown, _, cx| this.move_palette(false, cx)))
            .on_action(cx.listener(|this, _: &PickEnter, window, cx| {
                let Some(mode) = this.extras.palette.open else { return };
                let mut rows = this.palette_entries(mode, cx);
                if !rows.is_empty() {
                    let at = this.extras.palette.at.min(rows.len() - 1);
                    this.run_palette(rows.swap_remove(at).act, window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                let (key, held) = (ev.keystroke.key.as_str(), ev.keystroke.modifiers);
                let change = match key {
                    "escape" => {
                        this.close_palette(cx);
                        return cx.stop_propagation();
                    }
                    "up" if held.alt => Change::Up,
                    "down" if held.alt => Change::Down,
                    "backspace" if held.shift => Change::Remove,
                    _ => return,
                };
                if this.extras.palette.open == Some(Mode::Waiting) {
                    this.change_waiting(this.extras.palette.at, change, cx);
                    cx.stop_propagation();
                }
            }))
            .children(title.map(|s| div().flex_none().px(px(12.)).pt(px(6.)).text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(t.muted).child(s)))
            .child(div().h(px(44.)).flex_none().px(px(12.)).flex().items_center().gap(px(10.)).child(icon("search", 15., t.muted)).child(p.input.clone()).when(busy, |d| d.child(spinner("palette-busy", 14., t.muted))))
            .children(about.map(|s| div().flex_none().px(px(12.)).pb(px(8.)).text_size(px(12.)).text_color(t.muted).child(s)))
            .child(if none {
                div().px(px(12.)).pt(px(4.)).pb(px(14.)).text_size(px(13.)).text_color(t.muted).child(empty).into_any_element()
            } else {
                div().id("palette-list").max_h(px(396.)).overflow_y_scroll().track_scroll(&p.scroll).flex().flex_col().children(list).into_any_element()
            });
        Some(veil(crate::ui::appear("palette-in", card, -6.), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_start_with_the_query_come_first() {
        let rows = || vec![entry("", "Fix memory leak", "vouy", Act::New), entry("", "Reopen the app", "vouy", Act::Stop), entry("", "Memory", "Settings", Act::Panel), entry("", "Open folder", "", Act::OpenFolder)];
        let names = |q: &str| search(rows(), q).into_iter().map(|e| e.label).collect::<Vec<_>>();
        assert_eq!(names("mem"), ["Memory", "Fix memory leak"]);
        assert_eq!(names("open"), ["Open folder", "Reopen the app"]);
        assert_eq!(names("leak vouy"), ["Fix memory leak"], "words can match the project too");
        assert_eq!(names(" ").len(), 4);
        assert!(names("zzz").is_empty());
    }
}
