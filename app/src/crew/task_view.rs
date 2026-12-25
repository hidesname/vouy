//! A team task: the form that starts one, and the page that shows how it goes.

use gpui::Focusable;

use super::*;
use crate::view_tides::sheet;

/// A team task that is being written.
pub(super) struct Draft {
    who: Vec<String>,
    files: Vec<String>,
    /// The message it came from.
    about: Option<String>,
    focus: std::cell::Cell<bool>,
}

impl VouyApp {
    pub(super) fn new_draft(&mut self, goal: String, files: Vec<String>, about: Option<String>, cx: &mut Context<Self>) {
        self.close_mate_panel(cx);
        self.crew.problem = None;
        self.crew.task_title.update(cx, |i, cx| i.clear(cx));
        self.crew.task_goal.update(cx, |i, cx| i.set_text(goal, cx));
        self.crew.draft = Some(Draft { who: self.crew.lineup.clone(), files, about, focus: std::cell::Cell::new(true) });
        cx.notify();
    }

    fn close_draft(&mut self, cx: &mut Context<Self>) {
        self.crew.draft = None;
        self.crew.problem = None;
        self.focus_crew_input();
        cx.notify();
    }

    fn toggle_worker(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(d) = self.crew.draft.as_mut() {
            match d.who.iter().position(|w| w == id) {
                // Somebody has to do it.
                Some(_) if d.who.len() == 1 => {}
                Some(at) => {
                    d.who.remove(at);
                }
                None => d.who.push(id.to_string()),
            }
        }
        cx.notify();
    }

    pub(super) fn start_team_task(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = &self.crew.draft else { return };
        let (who, files, about) = (draft.who.clone(), draft.files.clone(), draft.about.clone());
        let title = self.crew.task_title.read(cx).text().trim().to_string();
        let goal = self.crew.task_goal.read(cx).text().trim().to_string();
        // A title alone says enough.
        let goal = if goal.is_empty() { title.clone() } else { goal };
        self.crew.problem = None;
        if goal.is_empty() {
            self.crew.problem = Some(tr("Say what they should do."));
            return cx.notify();
        }
        if self.crew.run.is_some() {
            self.crew.problem = Some(tr("Another team task is running. Wait for it or stop it first."));
            return cx.notify();
        }
        self.crew.lineup = who;
        if self.begin_relay(title, goal, files, about, cx) {
            let ids = self.crew.lineup.clone();
            self.crew.problem = Settings::edit(|s| s.set_lineup(&ids)).err();
            self.crew.draft = None;
            self.open_chat(cx);
        }
    }

    pub(super) fn render_draft(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let c = &self.crew;
        let Some(draft) = &c.draft else { return div().into_any_element() };
        if draft.focus.take() {
            let title = c.task_title.focus_handle(cx);
            cx.defer(move |cx| {
                if let Some(w) = cx.active_window().or_else(|| cx.windows().first().copied()) {
                    let _ = w.update(cx, |_, window, cx| window.focus(&title, cx));
                }
            });
        }
        let label = |text: &str| div().pt(px(14.)).pb(px(6.)).text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(t.muted).child(tr(text));
        let people: Vec<AnyElement> = c
            .bots
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let on = draft.who.contains(&b.id);
                let id = b.id.clone();
                div()
                    .id(("crew-who", i))
                    .w(px(68.))
                    .py(px(7.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(5.))
                    .rounded(px(14.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.selected))
                    .hover(|s| s.bg(if on { t.selected } else { t.hover }))
                    .child(div().when(!on, |d| d.opacity(0.45)).child(self.head(&b.id, 40., cx)))
                    .child(div().max_w_full().px(px(4.)).truncate().text_size(px(12.)).text_color(if on { t.text } else { t.muted }).child(b.name.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_worker(&id, cx)))
                    .into_any_element()
            })
            .collect();
        let order: Vec<String> = relay::runners(&c.bots, &draft.who).into_iter().map(|m| m.name).collect();
        let body = div()
            .flex()
            .flex_col()
            .child(div().text_size(px(13.)).line_height(px(19.)).text_color(t.muted).child(tr("Teammates work on one goal, one after another, and check each other.")))
            .child(div().pt(px(14.)).child(field(&c.task_title, cx).bg(t.hover)))
            .child(div().id("crew-goal").mt(px(8.)).min_h(px(88.)).max_h(px(170.)).overflow_y_scroll().px(px(14.)).py(px(10.)).rounded(px(14.)).bg(t.hover).text_size(px(13.5)).line_height(px(20.)).child(c.task_goal.clone()))
            .when(!draft.files.is_empty(), |d| d.child(div().pt(px(8.)).flex().flex_wrap().gap(px(6.)).children(draft.files.iter().map(|f| self.file_pill(f, cx)).collect::<Vec<_>>())))
            .child(label("Who does it"))
            .child(div().flex().flex_wrap().gap(px(2.)).children(people))
            .child(div().pt(px(6.)).text_size(px(12.5)).line_height(px(18.)).text_color(t.muted).child(order.join("  →  ")))
            .children(c.problem.clone().map(|p| div().pt(px(12.)).text_size(px(12.5)).line_height(px(18.)).text_color(t.danger).child(p)));
        let foot = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().ml(px(-9.)).child(self.render_project_chip("crew-draft-project", cx)))
            .child(div().flex_1())
            .child(button("crew-draft-cancel", tr("Cancel"), false, cx).on_click(cx.listener(|this, _, _, cx| this.close_draft(cx))))
            .child(button("crew-draft-start", tr("Start"), true, cx).on_click(cx.listener(|this, _, _, cx| this.start_team_task(cx))));
        sheet("crew-draft", tr("New team task"), None, body, foot, |this, cx| this.close_draft(cx), cx)
    }

    /// One step on the line: who, what came of it, and how long it took.
    fn step(&self, id: &str, name: String, word: String, bad: bool, meta: String, last: bool, moving: bool, cx: &Context<Self>) -> (gpui::Div, gpui::Div) {
        let t = *Theme::get(cx);
        let motion = moving.then(|| (SharedString::from("crew-step-live"), "work"));
        let row = div().relative().w_full().flex().gap(px(12.)).pb(px(if last { 0. } else { 20. })).when(!last, |d| d.child(div().absolute().left(px(15.5)).top(px(36.)).bottom(px(4.)).w(px(1.)).bg(t.line_strong)));
        let body = div().flex_1().min_w_0().pt(px(5.)).flex().flex_col().gap(px(3.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(7.))
                .text_size(px(14.))
                .line_height(px(22.))
                .child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(t.text).child(name))
                .child(div().flex_1().min_w_0().truncate().text_color(if bad { t.danger } else { t.muted }).child(word))
                .child(div().flex_none().text_size(px(12.)).text_color(t.muted).child(meta)),
        );
        (row.child(self.head_doing(id, 32., motion, cx)), body)
    }

    fn tool_row(&self, name: &str, target: &str, cwd: &str, ok: Option<bool>, cx: &Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let (picture, verb, object) = tool_words(name, target, cwd);
        let bad = ok == Some(false);
        div()
            .h(px(22.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(12.5))
            .child(icon(picture, 14., if bad { t.danger } else { t.muted }))
            .child(div().flex_none().text_color(t.muted).child(verb))
            .child(div().min_w_0().truncate().text_color(if bad { t.danger } else { t.soft }).child(object))
            .into_any_element()
    }

    fn render_live(&self, live: &LiveRun, last: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mate = live.relay.runner()?;
        let all = self.crew.show_all_tools;
        let skip = if all { 0 } else { live.tools.len().saturating_sub(4) };
        let word = if live.cancel.load(Ordering::Relaxed) {
            tr("Stopping")
        } else if live.waiting {
            tr("Waiting for another run to finish in this folder")
        } else {
            doing(mate, &live.relay)
        };
        let (row, body) = self.step(&mate.id, mate.name.clone(), word, false, duration(live.started.elapsed().as_millis() as u64), last, true, cx);
        let body = body.children(live.tools.iter().skip(skip).map(|(_, name, target, ok)| self.tool_row(name, target, &live.relay.cwd, *ok, cx)).collect::<Vec<_>>()).when(live.tools.len() > 4, |d| {
            d.child(div().flex().child(self.fold_button("crew-tools", if all { tr("Show less") } else { crate::tf!("Show all {n} steps", n = live.tools.len()) }, cx).on_click(cx.listener(|this, _, _, cx| {
                this.crew.show_all_tools = !this.crew.show_all_tools;
                cx.notify();
            }))))
        });
        Some(row.child(body).into_any_element())
    }

    fn render_leg(&self, relay: &Relay, i: usize, last: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let leg = &relay.legs[i];
        let mate = &relay.mates[leg.mate];
        let open = self.crew.unfolded.contains(&i);
        let bad = matches!(leg.state, LegState::Blocked | LegState::Failed);
        let word = match leg.pass {
            Pass::Fix if leg.state == LegState::Passed => tr("Fixed"),
            _ if leg.state == LegState::Passed && !mate.kind.reviews() => tr("Done"),
            _ => state_word(leg.state),
        };
        let can_keep = mate.kind == Kind::Keeper && leg.state == LegState::Passed && !leg.note.is_empty() && crate::memory::enabled();
        let more = !leg.result.is_empty() || !leg.tools.is_empty();
        let tokens = leg.tokens_in + leg.tokens_out;
        let (row, body) = self.step(&mate.id, mate.name.clone(), word, bad, duration(leg.ms), last, false, cx);
        let said = |s: &str, ink| div().text_size(px(14.)).line_height(px(21.)).text_color(ink).child(s.to_string());
        let body = body
            .when(!leg.problem.is_empty(), |d| d.child(said(&leg.problem, t.text)))
            .when(!leg.note.is_empty() && leg.note != leg.problem, |d| d.child(said(&leg.note, t.soft)))
            .when(mate.kind.can_write() && !leg.files.is_empty(), |d| {
                let shown = if open { 200 } else { 4 };
                d.child(
                    div()
                        .pt(px(2.))
                        .flex()
                        .flex_col()
                        .children(leg.files.iter().take(shown).map(|f| div().h(px(22.)).flex().items_center().gap(px(8.)).child(icon("file-edit", 14., t.muted)).child(div().min_w_0().truncate().font_family("Geist Mono").text_size(px(12.)).text_color(t.soft).child(f.clone()))))
                        .when(leg.files.len() > shown, |d| d.child(div().text_size(px(12.5)).text_color(t.muted).child(crate::tf!("and {n} more", n = leg.files.len() - shown)))),
                )
            })
            .when(open, |d| {
                d.child(
                    div()
                        .mt(px(6.))
                        .p(px(14.))
                        .rounded(px(16.))
                        .bg(t.composer)
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .children((!leg.result.is_empty()).then(|| div().text_size(px(13.5)).line_height(px(20.)).text_color(t.text).child(markdown::render(&leg.result, &t, 13.5))))
                        .child(div().flex().flex_col().children(leg.tools.iter().map(|(n, target, ok)| self.tool_row(n, target, &relay.cwd, Some(*ok), cx)).collect::<Vec<_>>()))
                        .when(tokens > 0, |d| d.child(div().text_size(px(12.)).text_color(t.muted).child(crate::tf!("{n} tokens", n = count(tokens))))),
                )
            })
            .child(
                div()
                    .flex()
                    .gap(px(14.))
                    .when(more, |d| {
                        d.child(self.fold_button(("crew-leg", i), if open { tr("Show less") } else { tr("Show full result") }, cx).on_click(cx.listener(move |this, _, _, cx| {
                            if !this.crew.unfolded.remove(&i) {
                                this.crew.unfolded.insert(i);
                            }
                            cx.notify();
                        })))
                    })
                    .when(can_keep, |d| {
                        let (note, cwd) = (leg.note.clone(), relay.cwd.clone());
                        if self.crew.remembered.contains(&i) {
                            return d.child(div().py(px(3.)).text_size(px(12.5)).text_color(t.muted).child(tr("Saved to memory")));
                        }
                        d.child(self.fold_button(("crew-keep", i), tr("Save to project memory"), cx).on_click(cx.listener(move |this, _, _, cx| {
                            match crate::memory::add("project", &cwd, "note", &note, "") {
                                Ok(_) => {
                                    this.crew.remembered.insert(i);
                                }
                                Err(e) => this.crew.problem = Some(e),
                            }
                            cx.notify();
                        })))
                    }),
            );
        row.child(body).into_any_element()
    }

    pub(super) fn render_task(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let c = &self.crew;
        let Some(r) = c.shown() else { return div().into_any_element() };
        let live = c.live();
        let waiting: Vec<(String, String)> = if live.is_some() { r.waiting().iter().map(|m| (m.id.clone(), m.name.clone())).collect() } else { vec![] };
        let mut steps: Vec<AnyElement> = (0..r.legs.len()).map(|i| self.render_leg(r, i, live.is_none() && i + 1 == r.legs.len(), cx)).collect();
        steps.extend(live.and_then(|l| self.render_live(l, waiting.is_empty(), cx)));
        let ahead = waiting.len();
        for (i, (id, name)) in waiting.into_iter().enumerate() {
            let (row, body) = self.step(&id, name, tr("Waiting"), false, String::new(), i + 1 == ahead, false, cx);
            steps.push(row.opacity(0.55).child(body).into_any_element());
        }
        let (picture, word, ink) = state_look(&r.state, &t);
        let took = r.ms() + live.map(|l| l.started.elapsed().as_millis() as u64).unwrap_or(0);
        let changed = match r.changed().len() {
            0 => None,
            1 => Some(tr("1 file changed.")),
            n => Some(crate::tf!("{n} files changed.", n = n)),
        };
        let facts = [Some(duration(took)), Some(crate::threads::display_name(&r.cwd)).filter(|p| !p.is_empty()), changed].into_iter().flatten().collect::<Vec<_>>().join("  ·  ");
        let again = matches!(r.state, State::Stopped(_)) && r.step.is_some() && c.run.is_none();
        let head = div()
            .flex()
            .items_start()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(22.)).line_height(px(29.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(r.heading()))
                    .child(div().pt(px(6.)).flex().items_center().gap(px(6.)).text_size(px(13.)).child(icon(picture, 15., ink)).child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(ink).child(word)).child(div().min_w_0().truncate().text_color(t.muted).child(facts))),
            )
            .when(live.is_some(), |d| d.child(button("crew-stop", tr("Stop"), false, cx).on_click(cx.listener(|this, _, _, cx| this.cancel_crew(cx)))))
            .when(again, |d| d.child(button("crew-again", tr("Try this step again"), true, cx).on_click(cx.listener(|this, _, _, cx| this.retry_leg(cx)))));
        let goal = r.goal.trim();
        let goal = (goal != r.heading()).then(|| div().mt(px(16.)).px(px(16.)).py(px(12.)).rounded(px(16.)).bg(t.composer).text_size(px(14.)).line_height(px(21.)).text_color(t.soft).child(goal.to_string()));
        let stopped = match &r.state {
            State::Stopped(why) if r.legs.last().is_none_or(|l| l.problem != *why) => Some(div().pt(px(14.)).text_size(px(13.)).line_height(px(19.)).text_color(t.muted).child(why.clone())),
            _ => None,
        };
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div().id("crew-legs").flex_1().min_h_0().overflow_y_scroll().track_scroll(&c.chat.task_scroll).child(
                    div()
                        .w_full()
                        .max_w(px(720.))
                        .mx_auto()
                        .px(px(28.))
                        .pt(px(18.))
                        .pb(px(56.))
                        .child(head)
                        .children(goal)
                        .children(c.problem.clone().map(|p| div().pt(px(12.)).text_size(px(13.)).text_color(t.danger).child(p)))
                        .child(div().pt(px(26.)).flex().flex_col().children(steps))
                        .children(stopped),
                ),
            )
            .children(self.fades(c.chat.task_scroll.offset().y, false, cx))
            .into_any_element()
    }
}
