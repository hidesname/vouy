use std::collections::HashMap;

use gpui::prelude::*;
use gpui::{Anchor, AnyElement, Context, FontWeight, SharedString, anchored, deferred, div, px};
use serde_json::json;

use crate::app::VouyApp;
use crate::i18n::tr;
use crate::session::{ConfigOption, Session};
use crate::theme::Theme;
use crate::threads::norm_path;
use crate::ui::{button, icon, menu_item, spinner};
use crate::worktrees::{self, Check, Merge, Probe, RemoveError, Worktree};

/// What the worktree menu currently says, per worktree root.
enum Note {
    Busy(String),
    Done(String),
    Failed(String),
    Overlap(Vec<String>),
    Conflicts(Vec<String>),
    Confirm(Check),
}

#[derive(Default)]
pub struct WorktreeUi {
    /// "New worktree" is picked on the new-task screen. It stays on, so several tasks can be started in a row.
    pub picked: bool,
    /// The last look at a project folder: its path and what git said.
    pub probe: Option<(String, Probe)>,
    pub(crate) creating: usize,
    notes: HashMap<String, Note>,
    checks: HashMap<String, Check>,
}

impl WorktreeUi {
    fn probe_for(&self, cwd: &str) -> Option<&Probe> {
        self.probe.as_ref().filter(|(path, _)| path == cwd).map(|(_, p)| p)
    }

    pub fn on(&self, cwd: &str) -> bool {
        self.picked && self.probe_for(cwd).is_none_or(|p| p.problem().is_none())
    }
}

/// A message taken out of the composer while its worktree is made.
struct Outgoing {
    text: String,
    attachments: Vec<String>,
    tags: Vec<String>,
}

fn first_files(files: &[String], max: usize) -> String {
    let mut out = files.iter().take(max).cloned().collect::<Vec<_>>().join("\n");
    if files.len() > max {
        out.push('\n');
        out.push_str(&crate::tf!("and {n} more", n = files.len() - max));
    }
    out
}

fn check_line(c: &Check) -> String {
    let files = match c.dirty.len() {
        0 => None,
        1 => Some(tr("1 uncommitted change")),
        n => Some(crate::tf!("{n} uncommitted changes", n = n)),
    };
    let commits = match c.unmerged {
        0 => None,
        1 => Some(tr("1 commit to merge")),
        n => Some(crate::tf!("{n} commits to merge", n = n)),
    };
    match (files, commits) {
        (None, None) => tr("Nothing to merge"),
        (a, b) => a.into_iter().chain(b).collect::<Vec<_>>().join(", "),
    }
}

impl VouyApp {
    fn active_worktree(&self) -> Option<Worktree> {
        worktrees::at(&self.session()?.cwd)
    }

    fn worktree_running(&self, w: &Worktree) -> bool {
        self.sessions.values().any(|s| s.running && worktrees::at(&s.cwd).is_some_and(|o| o.root == w.root))
    }

    /// Looks at git again for the folder the new-task screen is on.
    pub fn probe_worktree(&mut self, cx: &mut Context<Self>) {
        let cwd = self.cwd.clone();
        cx.spawn(async move |this, cx| {
            let dir = cwd.clone();
            let probe = cx.background_executor().spawn(async move { worktrees::probe(&dir) }).await;
            let _ = this.update(cx, |app, cx| {
                if app.cwd == cwd {
                    app.worktree.probe = Some((cwd, probe));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Called by `send` before anything leaves the composer. True when the message was handled here.
    pub(crate) fn send_to_worktree(&mut self, id: &str, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(s) = self.sessions.get(id) else { return false };
        if let Some(w) = worktrees::at(&s.cwd) {
            if matches!(self.worktree.notes.get(&w.root), Some(Note::Busy(_))) {
                self.engine_error = Some(tr("Git is still working in this worktree. Send again in a moment."));
                cx.notify();
                return true;
            }
            self.worktree.notes.remove(&w.root);
            self.worktree.checks.remove(&w.root);
            if w.merged {
                worktrees::mark(&w.root, Some(false), None);
            }
            return false;
        }
        if !(s.draft && s.items.is_empty() && s.cwd == self.cwd && self.worktree.on(&self.cwd)) {
            return false;
        }
        let (from, config, cwd) = (id.to_string(), s.config.clone(), s.cwd.clone());
        let out = Outgoing { text: text.to_string(), attachments: std::mem::take(&mut self.attachments), tags: std::mem::take(&mut self.composer_tags) };
        self.input.update(cx, |i, cx| i.clear(cx));
        self.save_draft(String::new());
        self.inputs.remove(id);
        self.engine_error = None;
        self.worktree.creating += 1;
        self.pending_composer_focus = true;
        cx.notify();
        let title = if crate::memory::contains_secret(text) { "private task".to_string() } else { crate::greet::smart_title(text, None) };
        cx.spawn(async move |this, cx| {
            let project = cwd.clone();
            let made = cx.background_executor().spawn(async move { worktrees::create(&project, &title, &worktrees::home()) }).await;
            let w = match made {
                Ok(w) => w,
                Err(e) => {
                    let _ = this.update(cx, |app, cx| app.worktree_failed(&cwd, out, e, cx));
                    return;
                }
            };
            worktrees::register(&w);
            let opened = match this.update(cx, |app, cx| app.spawn_engine_in(w.cwd.clone(), cx)) {
                Ok(startup) => open_session(startup, &w, config).await,
                Err(_) => return,
            };
            let _ = this.update(cx, |app, cx| match opened {
                Ok(session) => app.start_in_worktree(from, session, w, out, cx),
                Err(e) => app.discard_new_worktree(w, out, e, cx),
            });
        })
        .detach();
        true
    }

    /// Runs the taken message in its new task. The person stays where they are if they have moved on or typed.
    fn start_in_worktree(&mut self, from: String, session: Session, w: Worktree, out: Outgoing, cx: &mut Context<Self>) {
        self.worktree.creating = self.worktree.creating.saturating_sub(1);
        let id = session.id.clone();
        let waiting = self.place() == crate::app::Place::Home
            && self.cwd == w.project
            && self.active.as_ref().is_none_or(|a| *a == from || self.sessions.get(a).is_some_and(|s| s.draft))
            && self.input.read(cx).is_empty()
            && self.attachments.is_empty();
        self.owners.insert(session.engine.key, id.clone());
        self.sessions.insert(id.clone(), session);
        let Outgoing { text, attachments, tags } = out;
        let sent = self.send_as(&id, text.clone(), attachments.clone(), tags.clone(), !waiting, cx);
        if !sent {
            self.drop_session(&id);
            let e = self.engine_error.take().unwrap_or_else(|| tr("Could not send the message."));
            self.worktree.creating += 1;
            self.discard_new_worktree(w, Outgoing { text, attachments, tags }, e, cx);
        }
        cx.notify();
    }

    /// Sends to `id` without disturbing what is in the composer. With `stay`, the current view stays too.
    pub(crate) fn send_as(&mut self, id: &str, text: String, attachments: Vec<String>, tags: Vec<String>, stay: bool, cx: &mut Context<Self>) -> bool {
        let count = |app: &Self| app.sessions.get(id).map(|s| s.items.len() + s.queue.len()).unwrap_or(0);
        let before = count(self);
        let kept_text = self.input.read(cx).text().to_string();
        let kept_draft = self.drafts.get(&self.cwd).cloned();
        let kept_files = std::mem::replace(&mut self.attachments, attachments);
        let kept_tags = std::mem::replace(&mut self.composer_tags, tags);
        let kept_active = self.active.replace(id.to_string());
        self.send(text, cx);
        let sent = count(self) > before;
        self.attachments = kept_files;
        self.composer_tags = kept_tags;
        if stay || !sent {
            self.active = kept_active;
        }
        if let Some(draft) = kept_draft {
            self.save_draft(draft);
        }
        self.restoring = true;
        self.input.update(cx, |i, cx| i.set_text(kept_text, cx));
        self.restoring = false;
        if sent && !stay {
            self.refresh_git(cx);
        }
        sent
    }

    fn drop_session(&mut self, id: &str) {
        if let Some(s) = self.sessions.remove(id) {
            self.owners.remove(&s.engine.key);
        }
    }

    /// Nothing ran in it yet, so an unchecked removal still finds a clean folder or leaves it alone.
    fn discard_new_worktree(&mut self, w: Worktree, out: Outgoing, error: String, cx: &mut Context<Self>) {
        let project = w.project.clone();
        cx.background_executor()
            .spawn(async move {
                if worktrees::remove(&w, None).is_ok() {
                    worktrees::unregister(&w.root);
                }
            })
            .detach();
        self.worktree_failed(&project, out, error, cx);
    }

    /// Puts the message back, ahead of anything typed since.
    fn worktree_failed(&mut self, cwd: &str, out: Outgoing, error: String, cx: &mut Context<Self>) {
        self.worktree.creating = self.worktree.creating.saturating_sub(1);
        self.engine_error = Some(error);
        let join = |rest: String| if rest.trim().is_empty() { out.text.clone() } else { format!("{}\n\n{rest}", out.text) };
        if self.cwd == cwd && self.is_empty_thread() {
            let text = join(self.input.read(cx).text().to_string());
            self.input.update(cx, |i, cx| i.set_text(text, cx));
            for file in out.attachments {
                if !self.attachments.contains(&file) {
                    self.attachments.push(file);
                }
            }
            self.composer_tags.extend(out.tags);
        } else {
            let text = join(self.drafts.get(cwd).cloned().or_else(|| crate::db::draft(cwd)).unwrap_or_default());
            self.drafts.insert(cwd.to_string(), text.clone());
            let _ = crate::db::set_draft(cwd, &text);
            self.composer_files.put(crate::app::ComposerFiles::draft_key(cwd), out.attachments, out.tags);
        }
        cx.notify();
    }

    fn check_worktree(&mut self, w: Worktree, ask: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let job = w.clone();
            let res = cx.background_executor().spawn(async move { worktrees::check(&job) }).await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(c) if ask => {
                        app.worktree.notes.insert(w.root, Note::Confirm(c));
                    }
                    Ok(c) => {
                        app.worktree.checks.insert(w.root, c);
                    }
                    Err(e) => {
                        app.worktree.notes.insert(w.root, Note::Failed(e));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn merge_worktree(&mut self, w: Worktree, cx: &mut Context<Self>) {
        if self.worktree_running(&w) || matches!(self.worktree.notes.get(&w.root), Some(Note::Busy(_))) {
            return;
        }
        let title = self.title();
        self.worktree.notes.insert(w.root.clone(), Note::Busy(crate::tf!("Merging into {base}…", base = w.base)));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let job = w.clone();
            let res = cx.background_executor().spawn(async move { worktrees::merge(&job, &title) }).await;
            let _ = this.update(cx, |app, cx| {
                let done = matches!(res, Ok(Merge::Merged(_) | Merge::NothingNew));
                let note = match res {
                    Ok(Merge::Merged(_)) => Note::Done(crate::tf!("Merged into {base}.", base = w.base)),
                    Ok(Merge::NothingNew) => Note::Done(crate::tf!("{base} already has everything from this task.", base = w.base)),
                    Ok(Merge::Conflicts(files)) => Note::Conflicts(files),
                    Ok(Merge::Overlap(files)) => Note::Overlap(files),
                    Err(e) => Note::Failed(e),
                };
                if done {
                    worktrees::mark(&w.root, Some(true), None);
                }
                app.worktree.checks.remove(&w.root);
                app.worktree.notes.insert(w.root.clone(), note);
                app.check_worktree(w, false, cx);
                app.refresh_git(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_worktree(&mut self, w: Worktree, confirmed: Check, cx: &mut Context<Self>) {
        if self.worktree_running(&w) {
            return;
        }
        self.worktree.notes.insert(w.root.clone(), Note::Busy(tr("Removing worktree…")));
        // An engine keeps its folder open, and Windows will not delete a folder in use.
        let inside: Vec<String> = self.sessions.iter().filter(|(_, s)| worktrees::at(&s.cwd).is_some_and(|o| o.root == w.root)).map(|(k, _)| k.clone()).collect();
        let showing = self.active.clone().filter(|a| inside.contains(a));
        let engines: Vec<_> = inside.iter().filter_map(|id| self.sessions.get(id).map(|s| s.engine.clone())).collect();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let job = w.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    // Ask git first, so a refusal costs nothing.
                    let now = worktrees::check(&job)?;
                    if now != confirmed {
                        return Err(RemoveError::Confirm(now));
                    }
                    engines.iter().for_each(|e| e.stop());
                    worktrees::remove(&job, Some(&confirmed))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                let stopped = !matches!(res, Err(RemoveError::Confirm(_)));
                match res {
                    Ok(_) => {
                        app.worktree.notes.remove(&w.root);
                        app.worktree.checks.remove(&w.root);
                        worktrees::mark(&w.root, None, Some(true));
                        app.menu = None;
                    }
                    Err(RemoveError::Confirm(c)) => {
                        app.worktree.notes.insert(w.root.clone(), Note::Confirm(c));
                    }
                    Err(RemoveError::Failed(e)) => {
                        app.worktree.notes.insert(w.root.clone(), Note::Failed(e));
                    }
                }
                if stopped {
                    inside.iter().for_each(|id| app.drop_session(id));
                    let thread = showing.filter(|id| app.active.as_ref() == Some(id)).and_then(|id| app.projects.iter().flat_map(|p| p.threads.iter()).find(|t| t.id == id).cloned());
                    if let Some(t) = thread {
                        app.nav_lock = true;
                        let menu = app.menu.take();
                        app.open(&t, cx);
                        app.menu = menu;
                        app.nav_lock = false;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Deleting the conversation would leave its folder and branch with no way back to them.
    pub(crate) fn worktree_blocks_delete(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let threads = || self.projects.iter().flat_map(|p| p.threads.iter());
        let Some(t) = threads().find(|t| t.id == id).cloned() else { return false };
        let Some(w) = worktrees::at(&t.workspace).filter(|w| std::path::Path::new(&w.root).is_dir()) else { return false };
        if threads().any(|o| o.id != id && norm_path(&o.workspace) == norm_path(&t.workspace)) {
            return false;
        }
        self.engine_error = Some(crate::tf!("Remove this task's worktree first. It holds the branch {branch}.", branch = w.branch));
        self.open(&t, cx);
        self.menu = Some("worktree".into());
        self.check_worktree(w, false, cx);
        true
    }

    /// The "New worktree" row in the new-task location menu.
    pub(crate) fn worktree_menu_item(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let problem = self.worktree.probe_for(&self.cwd).and_then(|p| p.problem());
        let note = problem.unwrap_or("Runs beside your other tasks on its own branch.");
        let on = self.worktree.on(&self.cwd);
        div()
            .flex()
            .flex_col()
            .child(
                menu_item("inst-worktree", tr("New worktree"), on, cx)
                    .when(problem.is_some(), |d| d.text_color(t.faint).cursor_default())
                    .when(problem.is_none(), |d| {
                        d.on_click(cx.listener(|this, _, _, cx| {
                            let _ = crate::remote_server::set_active_instance(None);
                            this.worktree.picked = true;
                            this.menu = None;
                            this.pending_composer_focus = true;
                            this.probe_worktree(cx);
                            cx.notify();
                        }))
                    }),
            )
            .child(div().px(px(9.)).pb(px(5.)).max_w(px(300.)).text_size(px(11.5)).text_color(t.muted).child(tr(note)))
            .into_any_element()
    }

    /// One short line beside the location picker: progress, or what a worktree leaves out.
    pub(crate) fn worktree_hint(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *Theme::get(cx);
        let line = |text: String| div().min_w_0().truncate().text_size(px(12.)).text_color(t.muted).child(text);
        if self.worktree.creating > 0 {
            return Some(div().min_w_0().px(px(6.)).flex().items_center().gap(px(6.)).child(spinner("wt-creating", 12., t.muted)).child(line(tr("Creating worktree…"))).into_any_element());
        }
        if !self.worktree.on(&self.cwd) {
            return None;
        }
        let text = match self.worktree.probe_for(&self.cwd)? {
            Probe::Ready { dirty: true, .. } => tr("Uncommitted changes won't be included"),
            Probe::Ready { submodules: true, .. } => tr("Submodules start empty"),
            _ => return None,
        };
        Some(line(text).px(px(6.)).into_any_element())
    }

    /// Topbar control for a task that runs in a worktree.
    pub(crate) fn worktree_chip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let w = self.active_worktree()?;
        let t = *Theme::get(cx);
        let open = self.menu.as_deref() == Some("worktree");
        let busy = matches!(self.worktree.notes.get(&w.root), Some(Note::Busy(_)));
        let short = w.branch.trim_start_matches("vouy/").to_string();
        let menu = open.then(|| self.worktree_panel(&w, cx));
        let for_click = w.clone();
        Some(
            div()
                .relative()
                .flex_none()
                .child(
                    div()
                        .id("tb-worktree")
                        .when(cfg!(windows), |d| d.occlude())
                        .h(px(28.))
                        .px(px(8.))
                        .mr(px(2.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .rounded(px(9.))
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .text_color(if open { t.text } else { t.muted })
                        .when(open, |d| d.bg(t.hover))
                        .hover(|s| s.bg(t.hover).text_color(t.text))
                        .child(if busy { spinner("tb-wt-spin", 13., t.muted).into_any_element() } else { icon("branch", 14.5, if w.merged { t.soft } else { t.muted }).into_any_element() })
                        .child(div().max_w(px(150.)).truncate().child(short))
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.menu.as_deref() == Some("worktree") {
                                this.menu = None;
                            } else {
                                this.menu = Some("worktree".into());
                                if !matches!(this.worktree.notes.get(&for_click.root), Some(Note::Busy(_) | Note::Conflicts(_))) {
                                    this.worktree.notes.remove(&for_click.root);
                                }
                                this.check_worktree(for_click.clone(), false, cx);
                            }
                            cx.notify();
                        })),
                )
                .children(menu.map(|m| div().absolute().top_0().right(px(2.)).size_0().child(m)))
                .into_any_element(),
        )
    }

    fn worktree_panel(&self, w: &Worktree, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let running = self.worktree_running(w);
        let note = self.worktree.notes.get(&w.root);
        let busy = matches!(note, Some(Note::Busy(_)));
        let blocked = running || busy;
        let say = |text: String, color: gpui::Hsla| div().px(px(9.)).py(px(4.)).text_size(px(12.5)).line_height(px(18.)).text_color(color).child(text);
        let list = |files: &[String]| div().px(px(9.)).pb(px(6.)).text_size(px(12.)).line_height(px(18.)).text_color(t.text).child(first_files(files, 6));
        let row = |id: &'static str, label: String, off: bool, color: gpui::Hsla| {
            div()
                .id(id)
                .h(px(30.))
                .px(px(9.))
                .flex()
                .items_center()
                .rounded(px(9.))
                .text_size(px(13.))
                .text_color(if off { t.faint } else { color })
                .when(!off, |d| d.cursor_pointer().hover(|s| s.bg(t.hover)))
                .child(label)
        };

        let mut body: Vec<AnyElement> = vec![
            div().px(px(9.)).pt(px(6.)).text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(t.text).child(w.branch.clone()).into_any_element(),
        ];
        let summary = if running {
            Some(tr("The task is still running."))
        } else {
            self.worktree.checks.get(&w.root).filter(|_| !matches!(note, Some(Note::Confirm(_)))).map(check_line)
        };
        body.extend(summary.map(|s| say(s, t.muted).into_any_element()));

        if let Some(Note::Confirm(c)) = note {
            if c.loses_work() {
                body.push(say(tr("Removing deletes work that exists nowhere else:"), t.danger).into_any_element());
                if !c.dirty.is_empty() {
                    body.push(list(&c.dirty).into_any_element());
                }
                if c.stray > 0 {
                    body.push(say(crate::tf!("{n} commits that are on no branch", n = c.stray), t.text).into_any_element());
                }
            }
            if c.unmerged > 0 {
                body.push(say(crate::tf!("Commits not in {base}: {n}. They stay on {branch}.", base = w.base, n = c.unmerged, branch = w.branch), t.soft).into_any_element());
            }
            if c.nested {
                body.push(say(tr("Submodules and nested repositories inside it go too, with any work in them."), t.soft).into_any_element());
            }
            if !c.ignored.is_empty() {
                body.push(say(tr("Ignored files go too:"), t.soft).into_any_element());
                body.push(list(&c.ignored).into_any_element());
            }
            body.push(say(tr("The conversation stays and continues in the main folder."), t.muted).into_any_element());
            let (yes, yes_check, no) = (w.clone(), c.clone(), w.root.clone());
            let label = if c.loses_work() { tr("Delete work and remove") } else { tr("Remove worktree") };
            body.push(
                div()
                    .p(px(6.))
                    .flex()
                    .justify_end()
                    .gap(px(6.))
                    .child(button("wt-keep", tr("Cancel"), false, cx).on_click(cx.listener(move |this, _, _, cx| {
                        this.worktree.notes.remove(&no);
                        cx.notify();
                    })))
                    .child(
                        // Its own hover: gpui panics when a hover style is set twice.
                        div()
                            .id("wt-remove-yes")
                            .h(px(30.))
                            .px(px(12.))
                            .flex()
                            .flex_none()
                            .items_center()
                            .rounded_full()
                            .cursor_pointer()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .bg(t.danger.opacity(0.14))
                            .text_color(t.danger)
                            .hover(|s| s.bg(t.danger.opacity(0.22)))
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_worktree(yes.clone(), yes_check.clone(), cx))),
                    )
                    .into_any_element(),
            );
        } else {
            match note {
                Some(Note::Busy(s)) => body.push(say(s.clone(), t.muted).into_any_element()),
                Some(Note::Done(s)) => body.push(say(s.clone(), t.soft).into_any_element()),
                Some(Note::Failed(s)) => body.push(say(s.clone(), t.danger).into_any_element()),
                Some(Note::Overlap(files)) => {
                    body.push(say(tr("Not merged. The main folder has uncommitted changes in the same files. Commit or move them first:"), t.danger).into_any_element());
                    body.push(list(files).into_any_element());
                }
                Some(Note::Conflicts(files)) => {
                    body.push(say(crate::tf!("Not merged. These files conflict with {base}, which is unchanged:", base = w.base), t.danger).into_any_element());
                    body.push(list(files).into_any_element());
                    let prompt = worktrees::resolve_prompt(w, files);
                    let id = self.active.clone().unwrap_or_default();
                    body.push(
                        div()
                            .px(px(6.))
                            .pb(px(6.))
                            .flex()
                            .child(
                                button("wt-resolve", tr("Ask the agent to resolve"), true, cx)
                                    .when(blocked, |d| d.opacity(0.5))
                                    .when(!blocked, |d| d.on_click(cx.listener(move |this, _, _, cx| {
                                        this.menu = None;
                                        this.send_as(&id, prompt.clone(), vec![], vec![], false, cx);
                                        cx.notify();
                                    }))),
                            )
                            .into_any_element(),
                    );
                }
                _ => {}
            }
            let (merge, folder, remove) = (w.clone(), w.cwd.clone(), w.clone());
            body.push(
                row("wt-merge", crate::tf!("Merge into {base}", base = w.base), blocked, t.text)
                    .when(!blocked, |d| d.on_click(cx.listener(move |this, _, _, cx| this.merge_worktree(merge.clone(), cx))))
                    .into_any_element(),
            );
            body.push(
                row("wt-folder", tr("Open folder"), false, t.soft)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        crate::config::reveal(std::path::Path::new(&folder));
                        this.menu = None;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
            body.push(
                row("wt-remove", tr("Remove worktree"), blocked, t.danger)
                    .when(!blocked, |d| d.on_click(cx.listener(move |this, _, _, cx| this.check_worktree(remove.clone(), true, cx))))
                    .into_any_element(),
            );
        }

        let panel = div()
            .id("menu-worktree")
            .w(px(320.))
            .max_h(px(460.))
            .overflow_y_scroll()
            .p(px(5.))
            .rounded(px(14.))
            .bg(t.menu)
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .children(body);
        deferred(anchored().anchor(Anchor::TopRight).snap_to_window_with_margin(px(8.)).child(div().pt(px(34.)).child(crate::ui::appear(SharedString::from("pop-worktree"), panel, -4.))))
            .priority(2)
            .into_any_element()
    }
}

/// Opens a task in the worktree with the choices made on the new-task screen.
async fn open_session(startup: gpui::Task<Result<std::sync::Arc<crate::engine::Engine>, String>>, w: &Worktree, wanted: Vec<ConfigOption>) -> Result<Session, String> {
    let engine = startup.await?;
    let v = engine.request("session/new", json!({"cwd": w.cwd, "mcpServers": [], "_meta": {"vouy": {"profileMcpServers": true}}})).await?;
    let id = v["sessionId"].as_str().filter(|v| !v.is_empty()).ok_or_else(|| tr("Could not open a new task"))?.to_string();
    let parse = |v: &serde_json::Value| v["configOptions"].as_array().into_iter().flatten().map(ConfigOption::parse).collect::<Vec<_>>();
    let mut config = parse(&v);
    // The model decides which other choices exist, so it goes first.
    let (model, rest): (Vec<_>, Vec<_>) = wanted.into_iter().partition(|c| c.category == "model");
    for want in model.into_iter().chain(rest) {
        let differs = config.iter().any(|c| c.id == want.id && c.current != want.current && c.options.iter().any(|o| o.value == want.current));
        if !differs {
            continue;
        }
        let reply = engine.request("session/set_config_option", json!({"sessionId": id, "configId": want.id, "value": want.current})).await?;
        let fresh = parse(&reply);
        if !fresh.is_empty() {
            config = fresh;
        } else if let Some(c) = config.iter_mut().find(|c| c.id == want.id) {
            c.current = want.current;
        }
    }
    let mut s = Session::new(id, w.cwd.clone(), None, engine);
    s.draft = true;
    s.loaded = true;
    s.config = config;
    Ok(s)
}
