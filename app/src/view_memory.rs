//! What Vouy has learned: one list, shown in the side panel and in Settings.

use std::collections::HashSet;
use std::time::Duration;

use gpui::{AnyElement, AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, SharedString, Styled, Subscription, Window, div, prelude::*, px};

use crate::app::VouyApp;
use crate::i18n::tr;
use crate::memory::{self, MemoryRow};
use crate::theme::Theme;
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::{button, field, icon, icon_button, toggle};

/// A list longer than this gets a search field.
const SEARCH_FROM: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Scope {
    #[default]
    Project,
    Everywhere,
    Others,
}

pub struct MemoryUi {
    scope: Scope,
    search: Entity<TextInput>,
    add: Entity<TextInput>,
    edit: Entity<TextInput>,
    editing: Option<i64>,
    deleted: Option<MemoryRow>,
    error: Option<String>,
    /// Counts deletions, so an old undo bar's timer can't close a newer one.
    undo_seq: u64,
    edit_seq: u64,
    /// Open tasks whose engine started before the person changed a memory.
    outdated: HashSet<String>,
}

impl MemoryUi {
    pub fn new(cx: &mut Context<VouyApp>) -> (Self, Vec<Subscription>) {
        let search = cx.new(|cx| TextInput::new("Search memories", cx).translated());
        let add = cx.new(|cx| TextInput::new("Add something to remember", cx).translated());
        let edit = cx.new(|cx| TextInput::new("What should Vouy remember?", cx).translated().multiline());
        let subs = vec![
            cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&add, |this, _, ev: &InputEvent, cx| match ev {
                InputEvent::Submit(_) => this.memory_add(cx),
                _ => cx.notify(),
            }),
            cx.subscribe(&edit, |this, _, ev: &InputEvent, cx| match ev {
                InputEvent::Submit(_) => this.memory_save_edit(cx),
                _ => cx.notify(),
            }),
        ];
        (Self { scope: Scope::default(), search, add, edit, editing: None, deleted: None, error: None, undo_seq: 0, edit_seq: 0, outdated: HashSet::new() }, subs)
    }

    pub(crate) fn focus_add(&self, window: &mut Window, cx: &mut gpui::App) {
        use gpui::Focusable;
        window.focus(&self.add.focus_handle(cx), cx);
    }

    /// Whether one of the panel's fields has the keyboard, so the composer doesn't take it back.
    pub fn focused(&self, window: &Window, cx: &gpui::App) -> bool {
        use gpui::Focusable;
        [&self.search, &self.add, &self.edit].iter().any(|i| i.focus_handle(cx).is_focused(window))
    }
}

/// Newest first, by when it was learned: turning one off must not move it.
fn visible(rows: &[MemoryRow], scope: Scope, project: &str, query: &str) -> Vec<MemoryRow> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut out: Vec<MemoryRow> = rows
        .iter()
        .filter(|r| match scope {
            Scope::Project => r.is_for(project),
            Scope::Everywhere => r.scope == "global",
            Scope::Others => r.scope == "project" && !r.is_for(project),
        })
        .filter(|r| {
            let hay = format!("{} {} {}", r.content, r.category, r.tags).to_lowercase();
            words.iter().all(|w| hay.contains(w))
        })
        .cloned()
        .collect();
    out.sort_by_key(|r| std::cmp::Reverse((r.created_ms, r.id)));
    out
}

fn learned(ms: u64) -> String {
    let ago = crate::threads::ago(ms);
    if ago.is_empty() || ago == tr("now") { tr("Learned just now") } else { crate::tf!("Learned {when} ago", when = ago) }
}

impl VouyApp {
    fn memory_project(&self) -> String {
        memory::project_of(&self.active_cwd())
    }

    fn memory_add(&mut self, cx: &mut Context<Self>) {
        let text = self.memory_ui.add.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let scope = if self.memory_ui.scope == Scope::Everywhere { "global" } else { "project" };
        let project = self.memory_project();
        let res = memory::add(scope, &project, "note", &text, "").map(|_| ());
        if res.is_ok() {
            self.memory_ui.add.update(cx, |i, cx| i.clear(cx));
            // Without a project open it was saved for everywhere, so show it there.
            self.memory_ui.scope = if scope == "project" && !project.is_empty() { Scope::Project } else { Scope::Everywhere };
        }
        self.memory_done(res, cx);
    }

    fn memory_save_edit(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.memory_ui.editing else { return };
        let text = self.memory_ui.edit.read(cx).text().to_string();
        let res = memory::update(id, &text, None, None);
        if res.is_ok() {
            self.memory_ui.editing = None;
        }
        self.memory_done(res, cx);
    }

    fn memory_delete(&mut self, row: MemoryRow, cx: &mut Context<Self>) {
        let res = memory::remove(row.id);
        if res.is_ok() {
            self.memory_ui.deleted = Some(row);
            self.memory_ui.undo_seq += 1;
            let seq = self.memory_ui.undo_seq;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(12)).await;
                let _ = this.update(cx, |app, cx| {
                    if app.memory_ui.undo_seq == seq {
                        app.memory_ui.deleted = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.memory_done(res, cx);
    }

    fn memory_undo(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.memory_ui.deleted.take() else { return };
        let res = memory::restore(&row);
        self.memory_done(res, cx);
    }

    fn memory_done(&mut self, res: Result<(), String>, cx: &mut Context<Self>) {
        self.memory_ui.error = res.err();
        if self.memory_ui.error.is_none() {
            self.memory_changed(cx);
        }
        cx.notify();
    }

    /// An engine gets the memories once, when it starts. After an edit, the
    /// waiting empty task restarts now, and a task with messages restarts when
    /// the next one is sent.
    pub fn memory_changed(&mut self, cx: &mut Context<Self>) {
        self.memory_ui.outdated = self.sessions.keys().cloned().collect();
        self.memory_ui.edit_seq += 1;
        let seq = self.memory_ui.edit_seq;
        cx.spawn(async move |this, cx| {
            // One restart for a run of quick edits.
            cx.background_executor().timer(Duration::from_millis(700)).await;
            let _ = this.update(cx, |app, cx| {
                if app.memory_ui.edit_seq == seq && app.sessions.values().any(|s| s.draft && s.items.is_empty() && s.engine.memory_stale()) {
                    app.reset_draft(cx);
                }
            });
        })
        .detach();
    }

    /// Returns whether it took the message over, to send once the task is ready again.
    pub fn send_with_new_memory(&mut self, id: &str, text: &str, cx: &mut Context<Self>) -> bool {
        let (text, composer) = (text.to_string(), self.input.read(cx).text().to_string());
        self.after_new_memory(id, cx, move |app, cx| {
            // Changed meanwhile: it stays in the composer for the person to send.
            if app.input.read(cx).text() == composer {
                app.send(text, cx);
            }
        })
    }

    /// If a memory this task was given has since changed, restarts its engine,
    /// runs `then` when it is ready, and returns true.
    pub(crate) fn after_new_memory(&mut self, id: &str, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static) -> bool {
        if !self.sessions.get(id).is_some_and(|s| !s.running) || !self.memory_ui.outdated.remove(id) {
            return false;
        }
        self.sessions.get(id).is_some_and(|s| s.engine.memory_stale()) && self.on_fresh_engine(id, cx, then)
    }

    pub fn render_memory_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        div().id("memory-tab").flex_1().min_h_0().overflow_y_scroll().px(px(16.)).pt(px(4.)).pb(px(24.)).child(self.render_memories(false, cx)).into_any_element()
    }

    pub fn render_memories(&self, in_settings: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let ui = &self.memory_ui;
        let all = memory::list_all();
        let project = self.memory_project();
        let query = ui.search.read(cx).text().trim().to_string();
        let count = |scope| visible(&all, scope, &project, "").len();
        let others = count(Scope::Others);
        // Other projects are for Settings: beside a task they'd only be noise.
        let mut scope = if ui.scope == Scope::Others && (!in_settings || others == 0) { Scope::Project } else { ui.scope };
        if project.is_empty() && scope == Scope::Project {
            scope = Scope::Everywhere;
        }
        let total = count(scope);
        let rows = visible(&all, scope, &project, if total > SEARCH_FROM { &query } else { "" });

        let name = crate::threads::display_name(&project);
        let mut tabs = vec![];
        if !project.is_empty() {
            tabs.push((Scope::Project, if name.is_empty() { tr("This project") } else { name }));
        }
        tabs.push((Scope::Everywhere, tr("All projects")));
        if in_settings && others > 0 {
            tabs.push((Scope::Others, tr("Other projects")));
        }
        let tabs = div().flex().gap(px(2.)).children(tabs.into_iter().enumerate().map(|(i, (s, label))| {
            let on = s == scope;
            div()
                .id(("mem-scope", i))
                .min_w_0()
                .h(px(28.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded_full()
                .cursor_pointer()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if on { t.text } else { t.muted })
                .when(on, |d| d.bg(t.selected))
                .when(!on, |d| d.hover(|s| s.bg(t.hover).text_color(t.text)))
                .child(div().truncate().child(label))
                .child(div().flex_none().text_color(t.muted).child(count(s).to_string()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.memory_ui.scope = s;
                    this.memory_ui.editing = None;
                    this.memory_ui.error = None;
                    cx.notify();
                }))
        }));

        let mut out = div().flex().flex_col().gap(px(10.)).child(tabs);
        if !memory::enabled() {
            out = out.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().flex_1().min_w_0().text_size(px(12.5)).text_color(t.soft).child(tr("Memory is off, so tasks don't get these.")))
                    .child(button("mem-turn-on", tr("Turn on"), false, cx).on_click(cx.listener(|this, _, _, cx| {
                        memory::set_enabled(true);
                        this.memory_changed(cx);
                        cx.notify();
                    }))),
            );
        }
        if scope != Scope::Others {
            out = out.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().child(field(&ui.add, cx)))
                    .child(button("mem-add", tr("Add"), !ui.add.read(cx).text().trim().is_empty(), cx).on_click(cx.listener(|this, _, _, cx| this.memory_add(cx)))),
            );
        }
        if let Some(e) = &ui.error {
            out = out.child(div().text_size(px(12.5)).text_color(t.danger).child(tr(e)));
        }
        if let Some(row) = &ui.deleted {
            out = out.child(crate::ui::appear(
                SharedString::from(format!("mem-undo-{}", ui.undo_seq)),
                div()
                    .h(px(36.))
                    .pl(px(14.))
                    .pr(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(14.))
                    .bg(t.hover)
                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.5)).text_color(t.soft).child(crate::tf!("Deleted “{text}”", text = row.content.lines().next().unwrap_or_default())))
                    .child(button("mem-undo", tr("Undo"), false, cx).h(px(28.)).on_click(cx.listener(|this, _, _, cx| this.memory_undo(cx)))),
                4.,
            ));
        }
        if total > SEARCH_FROM {
            out = out.child(field(&ui.search, cx).gap(px(8.)).child(icon("search", 13., t.muted)));
        }
        if rows.is_empty() {
            let text = match (total > 0, scope) {
                (true, _) => "No memories match.",
                (_, Scope::Project) => "Nothing learned about this project yet. Vouy adds notes here as you work, and you can add your own.",
                _ => "Nothing here yet. Notes added here go with tasks in every project.",
            };
            return out.child(div().py(px(14.)).text_size(px(13.)).line_height(px(20.)).text_color(t.muted).child(tr(text))).into_any_element();
        }
        let sent = memory::sent_with_tasks(&all, &project).len();
        let on = all.iter().filter(|r| r.enabled && r.applies_to(&project)).count();
        let list = rows.into_iter().map(|row| self.memory_row(row, scope, cx)).collect::<Vec<_>>();
        out.child(div().flex().flex_col().children(list))
            .when(scope != Scope::Others && sent < on, |d| {
                d.child(div().text_size(px(12.)).line_height(px(18.)).text_color(t.muted).child(crate::tf!("Each task starts with {sent} of these {on}. Vouy searches the rest when it needs them.", sent = sent, on = on)))
            })
            .into_any_element()
    }

    fn memory_row(&self, row: MemoryRow, scope: Scope, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let (id, enabled) = (row.id, row.enabled);
        if self.memory_ui.editing == Some(id) {
            return div()
                .py(px(8.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                    if ev.keystroke.key == "escape" {
                        this.memory_ui.editing = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(div().px(px(14.)).py(px(8.)).rounded(px(14.)).bg(t.field).child(self.memory_ui.edit.clone()))
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(button("mem-save", tr("Save"), true, cx).on_click(cx.listener(|this, _, _, cx| this.memory_save_edit(cx))))
                        .child(button("mem-cancel", tr("Cancel"), false, cx).on_click(cx.listener(|this, _, _, cx| {
                            this.memory_ui.editing = None;
                            cx.notify();
                        }))),
                )
                .into_any_element();
        }
        let mut meta = learned(row.created_ms);
        if scope == Scope::Others {
            meta = format!("{} · {meta}", crate::threads::display_name(&row.project_path));
        }
        let text = row.content.clone();
        div()
            .id(("mem-row", id as usize))
            .py(px(9.))
            .flex()
            .items_start()
            .gap(px(8.))
            .child(
                div()
                    .id(("mem-text", id as usize))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .cursor_pointer()
                    .child(div().text_size(px(13.)).line_height(px(19.)).text_color(if enabled { t.text } else { t.muted }).child(row.content.clone()))
                    .child(div().text_size(px(11.5)).text_color(t.muted).child(if enabled { meta } else { format!("{} · {meta}", tr("Off")) }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.memory_ui.editing = Some(id);
                        this.memory_ui.error = None;
                        this.memory_ui.edit.update(cx, |i, cx| i.set_text(text.clone(), cx));
                        window.focus(&gpui::Focusable::focus_handle(this.memory_ui.edit.read(cx), cx), cx);
                        cx.notify();
                    })),
            )
            .child(icon_button(("mem-del", id as usize), "trash", 14., cx, cx.listener(move |this, _, _, cx| this.memory_delete(row.clone(), cx))).size(px(24.)))
            .child(div().pt(px(2.)).child(toggle(("mem-on", id as usize), enabled, cx).on_click(cx.listener(move |this, _, _, cx| {
                let res = memory::set_item_enabled(id, !enabled);
                this.memory_done(res, cx);
            }))))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: i64, scope: &str, project: &str, content: &str, created: u64) -> MemoryRow {
        MemoryRow { id, scope: scope.into(), project_path: project.into(), category: "note".into(), content: content.into(), tags: String::new(), enabled: id % 2 == 0, created_ms: created, updated_ms: 0 }
    }

    #[test]
    fn lists_one_scope_newest_first_and_searches_every_word() {
        let rows = [row(1, "global", "", "Use Bun", 5), row(2, "project", "/a", "Zig 0.17 builds the engine", 10), row(3, "project", "/a/", "Engine tests are slow", 20), row(4, "project", "/b", "Other", 30)];
        let ids = |scope, query| visible(&rows, scope, "/a", query).iter().map(|r| r.id).collect::<Vec<_>>();
        assert_eq!(ids(Scope::Project, ""), [3, 2], "off rows stay listed, newest first");
        assert_eq!(ids(Scope::Everywhere, ""), [1]);
        assert_eq!(ids(Scope::Others, ""), [4]);
        assert_eq!(ids(Scope::Project, "ENGINE zig"), [2]);
        assert!(visible(&rows, Scope::Project, "", "").is_empty(), "no project open must not match rows");
    }
}
