//! Small features that can each be switched off in Settings > Extras.
//!
//! To remove one for good, delete its file and its line in `ALL`, and the
//! compiler points at the few places that call it.

pub mod blanks;
pub mod export;
pub mod find;
pub mod messages;
pub mod palette;
pub mod prompts;
pub mod retry;
pub mod search_all;
pub mod today;
pub mod waiting;

use std::time::Duration;

use gpui::{AnyElement, Context, Focusable, IntoElement, KeyBinding, ParentElement, SharedString, Styled, Subscription, Window, actions, div, prelude::*, px};

use crate::app::VouyApp;
use crate::i18n::tr;
use crate::theme::Theme;
use crate::ui::{button, menu_item, toggle};

actions!(vouy_extras, [CommandPalette, FindInTask, SavedPrompts, SearchAll, GoToMessage, ShowToday, ShowWaiting]);

pub struct Extra {
    pub key: &'static str,
    pub title: &'static str,
    pub sub: &'static str,
    pub shortcut: Option<(&'static str, &'static str)>,
}

pub const PALETTE: &str = "palette";
pub const FIND: &str = "find";
pub const PROMPTS: &str = "prompts";
pub const RETRY: &str = "retry";
pub const EXPORT: &str = "export";
pub const SEARCH: &str = "search";
pub const MESSAGES: &str = "messages";
pub const TODAY: &str = "today";
pub const WAITING: &str = "waiting";

pub const ALL: [Extra; 9] = [
    Extra { key: PALETTE, title: "Command palette", sub: "Jump to any task, action or setting by typing its name", shortcut: Some(("⇧⌘P", "Ctrl+Shift+P")) },
    Extra { key: FIND, title: "Find in conversation", sub: "Search the open task and step through the matches", shortcut: Some(("⌘F", "Ctrl+F")) },
    Extra { key: PROMPTS, title: "Saved prompts", sub: "Keep messages you send often and insert them again. Write {{name}} for a part to fill in each time", shortcut: Some(("⇧⌘S", "Ctrl+Shift+S")) },
    Extra { key: RETRY, title: "Try again with another model", sub: "Send your last message to a different model, in the same task", shortcut: None },
    Extra { key: EXPORT, title: "Export to Markdown", sub: "Save a task as a file you can share. Command output is left out", shortcut: None },
    Extra { key: SEARCH, title: "Search in all tasks", sub: "Find what was said in any task and go right to it", shortcut: Some(("⇧⌘F", "Ctrl+Shift+F")) },
    Extra { key: MESSAGES, title: "Go to a message", sub: "List what you asked in the open task and jump back to it", shortcut: Some(("⇧⌘G", "Ctrl+Shift+G")) },
    Extra { key: TODAY, title: "What you did today", sub: "See the day's tasks and changed files, and copy them for a report", shortcut: Some(("⇧⌘Y", "Ctrl+Shift+Y")) },
    Extra { key: WAITING, title: "Waiting messages", sub: "Reorder, change or remove messages you sent while Vouy was working", shortcut: Some(("⇧⌘M", "Ctrl+Shift+M")) },
];

pub fn on(key: &str) -> bool {
    crate::db::pref(&format!("extra_{key}")).and_then(|v| v.as_bool()).unwrap_or(true)
}

fn keys(e: &Extra) -> Option<&'static str> {
    e.shortcut.map(|(mac, other)| if cfg!(target_os = "macos") { mac } else { other })
}

/// For the list of shortcuts in Settings.
pub fn shortcuts() -> impl Iterator<Item = (&'static str, String)> {
    ALL.iter().filter(|e| on(e.key)).filter_map(|e| Some((e.title, keys(e)?.to_string())))
}

pub fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([
        KeyBinding::new(key!("shift-p"), CommandPalette, None),
        KeyBinding::new(key!("f"), FindInTask, None),
        KeyBinding::new(key!("shift-s"), SavedPrompts, None),
        KeyBinding::new(key!("shift-f"), SearchAll, None),
        KeyBinding::new(key!("shift-g"), GoToMessage, None),
        KeyBinding::new(key!("shift-y"), ShowToday, None),
        KeyBinding::new(key!("shift-m"), ShowWaiting, None),
    ]);
}

pub struct Extras {
    pub(crate) palette: palette::Palette,
    pub(crate) find: find::Find,
    pub(crate) found: search_all::Found,
    pub(crate) day: today::Day,
    form: Option<blanks::Form>,
    notice: Option<String>,
    /// The answer to a `$` command, above the message box.
    pub(crate) quick: Option<crate::commands::Quick>,
    pub(crate) menu_scroll: gpui::ScrollHandle,
}

impl Extras {
    pub fn new(cx: &mut Context<VouyApp>) -> (Self, Vec<Subscription>) {
        let (palette, mut subs) = palette::Palette::new(cx);
        let (find, more) = find::Find::new(cx);
        subs.extend(more);
        (Self { palette, find, found: Default::default(), day: Default::default(), form: None, notice: None, quick: None, menu_scroll: Default::default() }, subs)
    }

    /// Whether the palette covers the window, so nothing native draws over it.
    pub fn covers(&self) -> bool {
        self.palette.open.is_some() || self.form.is_some()
    }

    /// Whether a field that has since closed still holds the keyboard.
    pub fn had_focus(&self, window: &Window, cx: &gpui::App) -> bool {
        self.palette.focused(window, cx) || self.form.as_ref().is_some_and(|f| f.focused(window, cx)) || self.find.input.focus_handle(cx).is_focused(window)
    }

    /// Whether one of these fields has the keyboard.
    pub fn focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.covers() || (self.find.open && self.find.input.focus_handle(cx).is_focused(window))
    }
}

impl VouyApp {
    /// Says something briefly at the top of the window.
    pub(crate) fn extras_notice(&mut self, text: String, cx: &mut Context<Self>) {
        self.extras.notice = Some(text.clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |app, cx| {
                if app.extras.notice.as_deref() == Some(text.as_str()) {
                    app.extras.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub fn extras_actions(&self, d: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        d.on_action(cx.listener(|this, _: &CommandPalette, window, cx| {
            if on(PALETTE) {
                this.toggle_palette(palette::Mode::Commands, window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &SavedPrompts, window, cx| {
            if on(PROMPTS) {
                this.toggle_palette(palette::Mode::Prompts, window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &FindInTask, window, cx| {
            if on(FIND) {
                this.open_find(window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &SearchAll, window, cx| this.run_if_on(SEARCH, window, cx)))
        .on_action(cx.listener(|this, _: &GoToMessage, window, cx| this.run_if_on(MESSAGES, window, cx)))
        .on_action(cx.listener(|this, _: &ShowToday, window, cx| this.run_if_on(TODAY, window, cx)))
        .on_action(cx.listener(|this, _: &ShowWaiting, window, cx| this.run_if_on(WAITING, window, cx)))
    }

    fn run_if_on(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if on(key) {
            self.run_extra(key, window, cx);
        }
    }

    /// The "more" button in a task's top bar.
    pub fn extras_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *Theme::get(cx);
        let open = self.menu.as_deref() == Some("extras");
        let mut items: Vec<AnyElement> = vec![];
        for e in ALL.iter().filter(|e| !matches!(e.key, PALETTE | SEARCH | TODAY) && on(e.key)) {
            let key = e.key;
            items.push(
                menu_item(SharedString::from(format!("ex-{key}")), tr(e.title), false, cx)
                    .children(keys(e).map(|k| div().flex_none().text_size(px(12.)).text_color(t.muted).child(k)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.menu = None;
                        this.run_extra(key, window, cx);
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        if items.is_empty() {
            return None;
        }
        let list = open.then(|| {
            let list = div()
                .id("extras-menu")
                .w(px(270.))
                .p(px(5.))
                .rounded(px(15.))
                .bg(t.menu)
                .occlude()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    cx.notify();
                }))
                .children(items);
            gpui::deferred(gpui::anchored().anchor(gpui::Anchor::TopRight).snap_to_window_with_margin(px(8.)).child(div().pt(px(32.)).child(crate::ui::appear("extras-pop", list, -4.)))).priority(1)
        });
        Some(
            div()
                .relative()
                .child(crate::ui::title_button("tb-more", "more", 16.5, cx, cx.listener(|this, _, _, cx| {
                    this.menu = if this.menu.as_deref() == Some("extras") { None } else { Some("extras".into()) };
                    cx.notify();
                })))
                .child(div().absolute().top_0().right_0().children(list))
                .into_any_element(),
        )
    }

    pub(crate) fn run_extra(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            FIND => self.open_find(window, cx),
            PROMPTS => self.toggle_palette(palette::Mode::Prompts, window, cx),
            RETRY => self.toggle_palette(palette::Mode::Models, window, cx),
            EXPORT => self.export_task(cx),
            SEARCH => self.search_all("", window, cx),
            TODAY => self.open_today(window, cx),
            MESSAGES | WAITING if self.is_empty_thread() => self.extras_notice(tr("Open a task first."), cx),
            MESSAGES if self.settings_open || self.attention_open || self.tides.open || self.crew.open || self.glide.open => {}
            MESSAGES => self.toggle_palette(palette::Mode::Messages, window, cx),
            WAITING => self.toggle_palette(palette::Mode::Waiting, window, cx),
            _ => {}
        }
    }

    /// Everything that floats over the window.
    pub fn render_extras(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *Theme::get(cx);
        let mut out = vec![];
        out.extend(self.render_palette(cx));
        out.extend(self.render_form(cx));
        if let Some(text) = &self.extras.notice {
            out.push(
                div()
                    .absolute()
                    .top(px(58.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(crate::ui::appear(SharedString::from(format!("exn-{text}")), div().max_w(px(520.)).px(px(14.)).py(px(9.)).rounded(px(14.)).bg(t.menu).text_size(px(12.5)).text_color(t.text).child(text.clone()), -6.))
                    .into_any_element(),
            );
        }
        out
    }

    pub fn page_extras(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *Theme::get(cx);
        let rows = ALL
            .iter()
            .map(|e| {
                let (key, enabled) = (e.key, on(e.key));
                let right = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(12.))
                    .children(keys(e).map(|k| div().text_size(px(12.5)).text_color(t.muted).child(k)))
                    .child(toggle(SharedString::from(format!("extra-{key}")), enabled, cx).on_click(cx.listener(move |this, _, _, cx| {
                        let _ = crate::db::set_pref(&format!("extra_{key}"), serde_json::json!(!enabled));
                        if key == FIND {
                            this.extras.find.open = false;
                        }
                        cx.notify();
                    })));
                self.row(tr(e.title), Some(tr(e.sub)), right.into_any_element(), cx).into_any_element()
            })
            .collect();
        let mut out = vec![self.heading("Extras", "Turn off what you don't use.", cx), self.group("Extras", rows, cx)];
        let saved = prompts::load();
        if on(PROMPTS) && !saved.is_empty() {
            let rows = saved
                .into_iter()
                .enumerate()
                .map(|(i, p)| {
                    let title = p.title();
                    self.row(title, None, button(("prompt-del", i), tr("Delete"), false, cx).on_click(cx.listener(move |_, _, _, cx| {
                        prompts::remove(&p);
                        cx.notify();
                    })).into_any_element(), cx).into_any_element()
                })
                .collect();
            out.push(self.group("Saved prompts", rows, cx));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_extra_has_its_own_switch() {
        let mut seen: Vec<_> = super::ALL.iter().map(|e| e.key).collect();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), super::ALL.len());
    }
}
