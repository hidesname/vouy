//! The archive: every chat that was put away, by project, to open, bring back
//! or delete.

use std::collections::HashSet;

use gpui::{AnyElement, Context, Entity, Focusable, IntoElement, KeyDownEvent, ParentElement, SharedString, Styled, Subscription, UniformListScrollHandle, div, prelude::*, px, uniform_list};
use serde_json::json;

use crate::app::{Place, VouyApp};
use crate::i18n::tr;
use crate::studio::ui::tip;
use crate::theme::Theme;
use crate::threads::{self, Project, Thread};
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::{button, icon, icon_button, pick_box};
use crate::view_profile::Dialog;
use crate::view_settings::Section;

pub struct Archive {
    pub projects: Vec<Project>,
    loading: bool,
    picked: HashSet<String>,
    search: Entity<TextInput>,
    scroll: UniformListScrollHandle,
    note: Option<String>,
    seq: u64,
}

impl Archive {
    pub fn new(cx: &mut Context<VouyApp>) -> (Self, Vec<Subscription>) {
        let search = cx.new(|cx| TextInput::new("Search the archive", cx).translated());
        let subs = vec![cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify())];
        (Self { projects: vec![], loading: false, picked: HashSet::new(), search, scroll: UniformListScrollHandle::new(), note: None, seq: 0 }, subs)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    Project(usize, usize),
    Chat(usize, usize),
}

/// The lines of the list: each project with its matching chats below.
fn rows(projects: &[Project], query: &str) -> Vec<Row> {
    let q = query.trim().to_lowercase();
    let mut out = vec![];
    for (i, p) in projects.iter().enumerate() {
        let whole = q.is_empty() || p.name.to_lowercase().contains(&q);
        let hits: Vec<usize> = p.threads.iter().enumerate().filter(|(_, t)| whole || t.title.to_lowercase().contains(&q)).map(|(j, _)| j).collect();
        if !hits.is_empty() {
            out.push(Row::Project(i, hits.len()));
            out.extend(hits.into_iter().map(|j| Row::Chat(i, j)));
        }
    }
    out
}

impl VouyApp {
    pub fn show_archive(&mut self, cx: &mut Context<Self>) {
        self.attention_open = false;
        self.tides.open = false;
        self.side.archive.picked.clear();
        self.side.archive.note = None;
        self.side.archive.search.update(cx, |i, cx| i.clear(cx));
        self.show_settings(Section::Archive, cx);
        self.load_archive(cx);
    }

    pub fn load_archive(&mut self, cx: &mut Context<Self>) {
        let ids = self.archived.clone();
        let a = &mut self.side.archive;
        a.loading = true;
        a.seq += 1;
        let seq = a.seq;
        cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async move { threads::load_archived(&ids) }).await;
            let _ = this.update(cx, |app, cx| {
                if app.side.archive.seq == seq {
                    app.side.archive.loading = false;
                    app.side.archive.projects = found;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn drop_from_archive(&mut self, ids: &HashSet<String>) {
        let a = &mut self.side.archive;
        for p in &mut a.projects {
            p.threads.retain(|t| !ids.contains(&t.id));
        }
        a.projects.retain(|p| !p.threads.is_empty());
        a.picked.retain(|id| !ids.contains(id));
    }

    pub fn archive_chats(&mut self, ids: Vec<String>, archive: bool, cx: &mut Context<Self>) {
        self.menu = None;
        self.menu_pos = None;
        match threads::set_archived(&ids, archive) {
            Ok(set) => self.archived = set,
            Err(e) => {
                self.engine_error = Some(e);
                cx.notify();
                return;
            }
        }
        if archive {
            if self.on_archive() {
                self.load_archive(cx);
            }
        } else {
            // A chat that is back has to be somewhere, so its project returns too.
            let set: HashSet<String> = ids.into_iter().collect();
            let homes: Vec<String> = self.side.archive.projects.iter().filter(|p| p.threads.iter().any(|t| set.contains(&t.id))).map(|p| p.path.clone()).collect();
            let hidden = threads::hidden();
            let mut changed = false;
            for path in homes.iter().filter(|p| hidden.contains(&threads::norm_path(p))) {
                threads::set_hidden(path, false);
                changed = true;
            }
            self.drop_from_archive(&set);
            if changed {
                self.refresh_threads();
            }
        }
        cx.notify();
    }

    fn known_chat(&self, id: &str) -> Option<Thread> {
        self.projects.iter().chain(&self.side.archive.projects).flat_map(|p| &p.threads).find(|t| t.id == id).cloned()
    }

    /// Whether this chat alone still owns a worktree. Deleting it would leave
    /// the folder and its branch with no way back to them.
    fn owns_worktree(&self, t: &Thread) -> bool {
        let here = threads::norm_path(&t.workspace);
        crate::worktrees::at(&t.workspace).is_some_and(|w| std::path::Path::new(&w.root).is_dir()) && !self.projects.iter().chain(&self.side.archive.projects).flat_map(|p| &p.threads).any(|o| o.id != t.id && threads::norm_path(&o.workspace) == here)
    }

    /// Asked for and confirmed. Chats with a live worktree stay.
    pub fn delete_chats(&mut self, mut ids: Vec<String>, cx: &mut Context<Self>) {
        self.menu = None;
        self.menu_pos = None;
        if let [id] = &ids[..] {
            if self.worktree_blocks_delete(&id.clone(), cx) {
                return;
            }
        } else {
            let before = ids.len();
            ids.retain(|id| self.known_chat(id).is_none_or(|t| !self.owns_worktree(&t)));
            let kept = before - ids.len();
            self.side.archive.note = (kept > 0).then(|| crate::tf!("{n} chats were kept because their worktrees still exist. Open them to remove the worktree first.", n = kept));
        }
        if ids.is_empty() {
            cx.notify();
            return;
        }
        let mut all = ids.clone();
        for id in &ids {
            all.extend(self.known_chat(id).into_iter().flat_map(|t| t.children).map(|c| c.id));
        }
        // Stop them first, so nothing writes to a chat while it goes away.
        for id in &all {
            if let Some(s) = self.sessions.remove(id) {
                self.owners.remove(&s.engine.key);
                s.engine.notify("session/cancel", json!({"sessionId": s.id}));
            }
        }
        if let Err(e) = threads::delete(&all) {
            self.engine_error = Some(e);
            cx.notify();
            return;
        }
        let gone: HashSet<String> = all.into_iter().collect();
        let mut pins = false;
        for id in &gone {
            self.checkpoint_forget(id);
            self.archived.remove(id);
            pins |= self.pinned_threads.remove(id);
            self.unseen.remove(id);
            self.inputs.remove(id);
            self.shown_turns.remove(id);
            self.side.subs.remove(id);
        }
        if pins {
            let _ = crate::db::set_pref("pinned_threads", json!(self.pinned_threads));
        }
        let left = |p: &Place| !matches!(p, Place::Thread(id) if gone.contains(id));
        self.nav_back.retain(left);
        self.nav_fwd.retain(left);
        for p in &mut self.projects {
            p.threads.retain(|t| !gone.contains(&t.id));
            for t in &mut p.threads {
                t.children.retain(|c| !gone.contains(&c.id));
            }
        }
        self.drop_from_archive(&gone);
        if self.active.as_ref().is_some_and(|id| gone.contains(id)) {
            self.active = None;
            let stay = self.settings_open;
            self.new_thread(cx);
            self.settings_open = stay;
        }
        cx.notify();
    }

    pub fn render_archive(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let a = &self.side.archive;
        let query = a.search.read(cx).text().to_string();
        let rows = std::rc::Rc::new(rows(&a.projects, &query));
        let shown: Vec<String> = rows.iter().filter_map(|r| if let Row::Chat(p, i) = r { Some(a.projects[*p].threads[*i].id.clone()) } else { None }).collect();
        let total: usize = a.projects.iter().map(|p| p.threads.len()).sum();
        let picked = a.picked.len();
        let all_on = !shown.is_empty() && shown.iter().all(|id| a.picked.contains(id));

        let head = div()
            .pt(px(28.))
            .pb(px(16.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap(px(9.))
                    .child(div().text_size(px(22.)).font_weight(gpui::FontWeight::MEDIUM).text_color(t.text).child(tr("Archive")))
                    .when(total > 0, |d| d.child(div().text_size(px(13.)).text_color(t.muted).child(if total == 1 { tr("1 chat") } else { crate::tf!("{n} chats", n = total) }))),
            )
            .when(total > 0 && picked == 0, |d| {
                let every: Vec<String> = a.projects.iter().flat_map(|p| &p.threads).map(|t| t.id.clone()).collect();
                d.child(button("ar-delete-all", tr("Delete all"), false, cx).text_color(t.danger).on_click(cx.listener(move |this, _, window, cx| this.ask(Dialog::DeleteChats(every.clone()), window, cx))))
            })
            .when(picked > 0, |d| {
                let ids: Vec<String> = a.picked.iter().cloned().collect();
                let ids2 = ids.clone();
                d.child(div().text_size(px(12.5)).text_color(t.muted).pr(px(4.)).child(crate::tf!("{n} selected", n = picked)))
                    .child(button("ar-restore", tr("Restore"), false, cx).on_click(cx.listener(move |this, _, _, cx| this.archive_chats(ids.clone(), false, cx))))
                    .child(button("ar-delete", tr("Delete"), false, cx).text_color(t.danger).on_click(cx.listener(move |this, _, window, cx| this.ask(Dialog::DeleteChats(ids2.clone()), window, cx))))
            });

        let bar = div()
            .pb(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(div().flex_1().min_w_0().h(px(36.)).px(px(13.)).flex().items_center().gap(px(9.)).rounded(px(14.)).bg(t.field).child(icon("search", 15., t.muted)).child(div().flex_1().min_w_0().child(a.search.clone())))
            .when(!shown.is_empty(), |d| {
                d.child(
                    div()
                        .id("ar-all")
                        .h(px(36.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(10.))
                        .cursor_pointer()
                        .hover(|s| s.bg(t.hover))
                        .text_size(px(13.))
                        .text_color(t.soft)
                        .child(pick_box(all_on, cx))
                        .child(tr("Select all"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if all_on {
                                this.side.archive.picked.clear();
                            } else {
                                this.side.archive.picked.extend(shown.iter().cloned());
                            }
                            cx.notify();
                        })),
                )
            });

        let body: AnyElement = if rows.is_empty() {
            let (line, more) = if a.loading {
                (tr("Loading..."), String::new())
            } else if total > 0 {
                (tr("No archived chat matches your search."), String::new())
            } else {
                (tr("The archive is empty."), tr("Right click a chat in the sidebar and choose Archive to put it away. You can read, restore or delete it here."))
            };
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .pt(px(120.))
                .gap(px(8.))
                .child(icon("archive", 30., t.faint))
                .child(div().pt(px(4.)).text_size(px(14.)).text_color(t.text).child(line))
                .child(div().max_w(px(360.)).text_center().text_size(px(13.)).line_height(px(19.)).text_color(t.muted).child(more))
                .into_any_element()
        } else {
            let lines = rows.clone();
            uniform_list(
                "archive-list",
                lines.len(),
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| range.filter_map(|i| Some(this.archive_row(*lines.get(i)?, cx))).collect::<Vec<_>>()),
            )
            .track_scroll(&a.scroll)
            .flex_1()
            .min_h_0()
            .into_any_element()
        };

        div()
            .id("archive")
            .flex_1()
            .min_h_0()
            .flex()
            .justify_center()
            .track_focus(&self.side.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let a = &mut this.side.archive;
                match ev.keystroke.key.as_str() {
                    "escape" if !a.picked.is_empty() => a.picked.clear(),
                    "escape" if !a.search.read(cx).is_empty() => a.search.update(cx, |i, cx| i.clear(cx)),
                    "escape" => {
                        this.settings_open = false;
                        this.pending_composer_focus = true;
                    }
                    "delete" | "backspace" if !a.picked.is_empty() && !a.search.focus_handle(cx).is_focused(window) => {
                        let ids = a.picked.iter().cloned().collect();
                        this.ask(Dialog::DeleteChats(ids), window, cx);
                    }
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                div()
                    .w_full()
                    .max_w(px(760.))
                    .h_full()
                    .px(px(28.))
                    .flex()
                    .flex_col()
                    .child(head)
                    .when(total > 0, |d| d.child(bar))
                    .children(a.note.clone().map(|n| div().pb(px(10.)).text_size(px(12.5)).text_color(t.danger).child(n)))
                    .child(body),
            )
            .into_any_element()
    }

    fn archive_row(&self, row: Row, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let a = &self.side.archive;
        match row {
            Row::Project(p, n) => {
                let Some(p) = a.projects.get(p) else { return div().into_any_element() };
                div()
                    .h(px(42.))
                    .px(px(8.))
                    .pb(px(6.))
                    .flex()
                    .items_end()
                    .gap(px(9.))
                    .child(crate::view_sidebar::project_icon(&p.path, false, 17., t.muted))
                    .child(div().min_w_0().truncate().text_size(px(13.)).font_weight(gpui::FontWeight::MEDIUM).text_color(t.text).child(p.name.clone()))
                    .child(div().text_size(px(12.)).text_color(t.muted).child(n.to_string()))
                    .into_any_element()
            }
            Row::Chat(p, i) => {
                let Some(th) = a.projects.get(p).and_then(|p| p.threads.get(i)) else { return div().into_any_element() };
                let on = a.picked.contains(&th.id);
                let group = SharedString::from(format!("ar-{}", th.id));
                let (pick, back, gone, open) = (th.id.clone(), th.id.clone(), th.id.clone(), th.clone());
                div()
                    .h(px(42.))
                    .py(px(1.))
                    .child(
                        div()
                            .id(SharedString::from(format!("arr-{}", th.id)))
                            .group(group.clone())
                            .size_full()
                            .pl(px(8.))
                            .pr(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .rounded(px(11.))
                            .cursor_pointer()
                            .when(on, |d| d.bg(t.selected))
                            .when(!on, |d| d.hover(|s| s.bg(t.hover)))
                            .child(
                                div()
                                    .id(SharedString::from(format!("arp-{}", th.id)))
                                    .size(px(26.))
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .child(pick_box(on, cx))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if !this.side.archive.picked.remove(&pick) {
                                            this.side.archive.picked.insert(pick.clone());
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(div().flex_1().min_w_0().truncate().text_size(px(13.5)).text_color(t.text).child(th.title.clone()))
                            .when(!th.children.is_empty(), |d| d.child(div().flex().items_center().gap(px(4.)).text_size(px(12.)).text_color(t.muted).child(icon("subagents", 13., t.muted)).child(th.children.len().to_string())))
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .gap(px(2.))
                                    .invisible()
                                    .group_hover(group, |s| s.visible())
                                    .child(
                                        icon_button(SharedString::from(format!("arb-{}", th.id)), "restore", 16., cx, cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.archive_chats(vec![back.clone()], false, cx);
                                        }))
                                        .tooltip(tip(tr("Restore"))),
                                    )
                                    .child(
                                        icon_button(SharedString::from(format!("ard-{}", th.id)), "trash", 16., cx, cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.ask(Dialog::DeleteChats(vec![gone.clone()]), window, cx);
                                        }))
                                        .tooltip(tip(tr("Delete"))),
                                    ),
                            )
                            .child(div().w(px(40.)).flex_none().text_right().text_size(px(12.)).text_color(t.muted).child(threads::ago(th.updated)))
                            .on_click(cx.listener(move |this, _, _, cx| this.open(&open, cx))),
                    )
                    .into_any_element()
            }
        }
    }

    /// Shown in the title bar of an archived chat.
    pub fn archived_chip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.active.clone().filter(|id| self.archived.contains(id))?;
        Some(
            button("tb-restore", tr("Restore"), false, cx)
                .when(cfg!(windows), |d| d.occlude())
                .mr(px(4.))
                .tooltip(tip(tr("This chat is archived")))
                .on_click(cx.listener(move |this, _, _, cx| this.archive_chats(vec![id.clone()], false, cx)))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_finds_chats_by_title_and_project() {
        let chat = |title: &str| Thread { id: title.into(), title: title.into(), ..Default::default() };
        let projects = [Project { path: "/a".into(), name: "Shop".into(), threads: vec![chat("Fix cart"), chat("Add login")] }, Project { path: "/b".into(), name: "Blog".into(), threads: vec![chat("Cart icons")] }];
        assert_eq!(rows(&projects, "").len(), 5);
        assert_eq!(rows(&projects, "CART"), [Row::Project(0, 1), Row::Chat(0, 0), Row::Project(1, 1), Row::Chat(1, 0)]);
        assert_eq!(rows(&projects, "shop").len(), 3);
        assert!(rows(&projects, "nothing").is_empty());
    }
}
