//! A list to pick from by typing. It opens as the command palette, the saved
//! prompts, or the models to try again with.

use gpui::{AnyElement, AppContext, Context, Entity, Focusable, FontWeight, IntoElement, ParentElement, ScrollHandle, Styled, Subscription, Window, div, prelude::*, px};

use super::{EXPORT, FIND, PROMPTS, RETRY, on, prompts};
use crate::app::{RightTab, VouyApp};
use crate::i18n::tr;
use crate::theme::Theme;
use crate::ui::icon;
use crate::ui::text_input::{InputEvent, PickDown, PickEnter, PickUp, TextInput};
use crate::view_settings::Section;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Commands,
    Prompts,
    Models,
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
                cx.notify();
            }
        });
        (Self { open: None, input, at: 0, scroll: ScrollHandle::new() }, vec![sub])
    }

    pub(super) fn focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.input.focus_handle(cx).is_focused(window)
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
}

#[derive(Clone, Debug)]
struct Entry {
    icon: &'static str,
    label: String,
    detail: String,
    act: Act,
}

fn entry(icon: &'static str, label: impl Into<String>, detail: impl Into<String>, act: Act) -> Entry {
    Entry { icon, label: label.into(), detail: detail.into(), act }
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
        self.extras.palette.open = None;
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
        let mut rows = search(
            match mode {
                Mode::Commands => self.command_entries(!query.trim().is_empty()),
                Mode::Prompts => prompts::load().into_iter().map(|p| entry("chat", p.title(), "", Act::Prompt(p.0))).collect(),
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

    fn command_entries(&self, searching: bool) -> Vec<Entry> {
        let in_task = !self.is_empty_thread();
        let running = self.session().is_some_and(|s| s.running);
        let act = String::new();
        let mut out = vec![entry("compose", tr("New task"), act.clone(), Act::New)];
        if running {
            out.push(entry("stop", tr("Stop task"), act.clone(), Act::Stop));
        }
        if in_task {
            for (key, ic, label) in [(FIND, "search", "Find in conversation"), (RETRY, "retry", "Try again with another model"), (EXPORT, "download", "Export to Markdown")] {
                if on(key) {
                    out.push(entry(ic, tr(label), act.clone(), Act::Extra(key)));
                }
            }
            out.push(entry("fork", tr("Fork task"), act.clone(), Act::Fork));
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
            Act::Prompt(text) => {
                let now = self.input.read(cx).text().trim_end().to_string();
                let next = if now.is_empty() { text } else { format!("{now}\n{text}") };
                self.input.update(cx, |i, cx| i.set_text(next, cx));
            }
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
        };
        let empty = match (mode, p.input.read(cx).text().trim().is_empty()) {
            (Mode::Prompts, true) => tr("No saved prompts yet. Write a message, then open this list to save it."),
            (Mode::Models, true) => tr("No other models are connected. Add one in Settings, under Providers."),
            _ => tr("No matches"),
        };
        let none = rows.is_empty();
        let list = rows.into_iter().enumerate().map(|(i, e)| {
            let act = e.act.clone();
            div()
                .id(("pal", i))
                .h(px(36.))
                .flex_none()
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(12.))
                .cursor_pointer()
                .when(i == at, |d| d.bg(t.selected))
                .when(i != at, |d| d.hover(|s| s.bg(t.hover)))
                .child(icon(e.icon, 15., if i == at { t.text } else { t.muted }))
                .child(div().flex_1().min_w_0().truncate().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(t.text).child(e.label))
                .child(div().flex_none().max_w(px(180.)).truncate().text_size(px(12.)).text_color(t.muted).child(e.detail))
                .on_click(cx.listener(move |this, _, window, cx| this.run_palette(act.clone(), window, cx)))
        });
        let card = div()
            .id("palette")
            .occlude()
            .w(px(600.))
            .max_w_full()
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
                if ev.keystroke.key == "escape" {
                    this.close_palette(cx);
                    cx.stop_propagation();
                }
            }))
            .children(title.map(|s| div().px(px(12.)).pt(px(6.)).text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(t.muted).child(s)))
            .child(div().h(px(44.)).px(px(12.)).flex().items_center().gap(px(10.)).child(icon("search", 15., t.muted)).child(p.input.clone()))
            .child(if none {
                div().px(px(12.)).pt(px(4.)).pb(px(14.)).text_size(px(13.)).text_color(t.muted).child(empty).into_any_element()
            } else {
                div().id("palette-list").max_h(px(396.)).overflow_y_scroll().track_scroll(&p.scroll).flex().flex_col().children(list).into_any_element()
            });
        let mut veil = t.canvas;
        veil.a = 0.5;
        Some(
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
                .child(crate::ui::appear("palette-in", card, -6.))
                .into_any_element(),
        )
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
