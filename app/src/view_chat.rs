use gpui::{Focusable, Anchor, AnimationExt, AnyElement, ClipboardItem, Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, anchored, deferred, div, prelude::*, px};

use crate::app::VouyApp;
use crate::brand::last_part;
use crate::i18n::tr;
use crate::markdown;
use crate::session::{Item, ToolCall};
use crate::view_steps::Act;
use crate::theme::Theme;
use crate::ui::{icon, icon_chip, icon_button, menu_item, menu_title, spacer, spinner};
use crate::view_settings::Section;
use crate::{FocusComposer, GoBack, GoForward, NewThread, OpenFolder, OpenSettings, SearchThreads, ShowShortcuts, StopTask, ToggleRightPanel, ToggleSidebar};

pub(crate) const WIDTH: f32 = 720.;

/// How much Vouy may do without asking, as a picture. Full access stands out.
fn mode_look(cat: &str, mode: &str) -> Option<(&'static str, Option<gpui::Hsla>)> {
    if cat != "mode" {
        return None;
    }
    Some(match mode {
        "ask" => ("hand", None),
        "full-access" => ("alert", None),
        _ => ("shield", None),
    })
}

pub(crate) fn greeting_type(line: String, color: gpui::Hsla) -> gpui::StyledText {
    let mut runs = Vec::new();
    let mut push = |len:usize, face:&'static str| {
        if len == 0 { return; }
        runs.push(gpui::TextRun {
            len,
            font: gpui::Font {
                weight: match face {
                    "Lobster" | "Instrument Serif" => gpui::FontWeight::NORMAL,
                    "Syne" => gpui::FontWeight::EXTRA_BOLD,
                    _ => gpui::FontWeight::BOLD,
                },
                fallbacks: Some(crate::assets::emoji_fallbacks()),
                ..gpui::font(face)
            },
            color, background_color: None, underline: None, strikethrough: None,
        });
    };
    let mut offset = 0;
    if crate::i18n::code() == "en" {
        for word in line.split_whitespace() {
            let key = word.trim_end_matches([',','?']);
            let (split, first, last) = match key {
                "next" | "make" | "look" => (2, "Lobster", "Syne"),
                "build" | "design" | "ship" => (1, "Syne", "Lobster"),
                "explore" | "start" | "closer" => (2, "Syne", "Lobster"),
                "Back" | "mind" | "model" => (1, "Instrument Serif", "Lobster"),
                _ => continue,
            };
            let start = line.find(word).unwrap();
            push(start, "Geist");
            push(split, first);
            push(key.len()-split, last);
            offset = start + key.len();
            break;
        }
    }
    push(line.len()-offset, "Geist");
    gpui::StyledText::new(line).with_runs(runs)
}

pub(crate) fn desktop_title(c: &ToolCall) -> Option<String> {
    if c.name != "computer_use" {
        return None;
    }
    let arg = |key: &str| c.input[key].as_str().unwrap_or("");
    let target = |verb: &str, value: &str| if value.is_empty() { tr(verb) } else { format!("{} · {value}", tr(verb)) };
    Some(match arg("action") {
        "inspect_state" => tr("Inspect desktop"),
        "read_ui" | "read_screen" => target("Read on-screen controls", arg("app")),
        "open_app" => target("Open app", arg("app")),
        "focus_window" => target("Focus window", if arg("app").is_empty() { arg("title") } else { arg("app") }),
        "key" => target("Press shortcut", arg("combo")),
        "browser" if arg("browser_action") == "history" => tr("Open Firefox history"),
        "browser" => target("Control browser", arg("browser_action").replace('_', " ").as_str()),
        "batch" => {
            let n = c.input["actions"].as_array().map_or(0, Vec::len);
            crate::tf!("Desktop workflow · {n} steps", n = n)
        }
        "screenshot" => tr("Capture screenshot"),
        "wait" => tr("Wait for desktop"),
        "" => tr("Desktop action"),
        action => target("Desktop", action.replace('_', " ").as_str()),
    })
}

/// A call that hands work to another agent.
pub(crate) fn is_agent(c: &ToolCall) -> bool {
    let t = c.title.to_lowercase();
    c.name == "team_ask"
        || c.name == "crew_delegate"
        || matches!(c.name.as_str(), "Agent" | "Task")
        || c.input["request"]["agent"].is_string()
        || c.input["agent"].is_string()
        || c.input["subagent_type"].is_string()
        || (!matches!(c.kind.as_str(), "execute" | "read" | "edit" | "search" | "fetch") && (t.contains("subagent") || t.starts_with("agent") || t.starts_with("task")))
}

/// What the chat draws as one piece.
enum Block {
    One(usize),
    /// Calls of one kind in a row.
    Steps(Vec<usize>),
    /// Subagents started or written to in a row.
    Agents(Vec<usize>),
}

fn is_empty_run(c: &ToolCall) -> bool {
    c.name != "computer_use" && !c.running() && c.status != "failed" && crate::view_steps::subject_of(c).trim().is_empty() && c.output.trim().is_empty() && c.diffs.is_empty()
}

const SHOWN_TURNS: usize = 12;

pub(crate) fn above_latest(max: gpui::Pixels, offset: gpui::Pixels) -> bool {
    max > px(0.) && max + offset.min(px(0.)) > px(4.)
}

fn transcript_window(items: &[Item], keep: usize) -> (usize, usize) {
    let mut users = items.iter().enumerate().rev().filter(|(_, item)| matches!(item, Item::User { .. }));
    let start = users.nth(keep.saturating_sub(1)).map_or(0, |(i, _)| i);
    let hidden = users.count();
    (if hidden == 0 { 0 } else { start }, hidden)
}


impl VouyApp {
    fn render_user(&self, idx: usize, text: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let (body, media) = crate::media_viewer::split_message(text);
        let (copy, edit) = (body.clone(), text.to_string());
        let group = SharedString::from(format!("u-{idx}"));
        div()
            .group(group.clone())
            .flex()
            .flex_col()
            .items_end()
            .gap(px(6.))
            .when(!media.is_empty(), |d| d.child(self.render_message_media(idx, &media, cx)))
            .when(!body.is_empty(), |d| d.child(div().max_w(px(520.)).px(px(14.)).py(px(8.)).rounded(px(20.)).bg(t.bubble).text_size(px(14.)).line_height(px(21.)).font_weight(gpui::FontWeight::NORMAL).text_color(t.text).child(crate::view_commands::sent_text(&body, &t, 14.).unwrap_or_else(|| markdown::render(&body, &t, 14.)))))
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .pt(px(2.))
                    .invisible()
                    .group_hover(group, |s| s.visible())
                    .when(!self.sub.is_open(), |d| d.child(icon_button(SharedString::from(format!("ue-{idx}")), "edit-msg", 14., cx, cx.listener(move |this, _, window, cx| this.edit_message(edit.clone(), window, cx))).size(px(24.))))
                    .child(icon_button(SharedString::from(format!("uc-{idx}")), "copy", 14., cx, move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))).size(px(24.))),
            )
            .into_any_element()
    }

    /// The answer. Its last part ends the turn: `card` with what changed, then
    /// what can be done with the answer and how long it took.
    #[allow(clippy::too_many_arguments)]
    fn render_agent(&self, idx: usize, text: &str, end: bool, retry: Option<String>, card: Option<AnyElement>, took: Option<u64>, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        // The newest answer shows what can be done with it. Older ones show it
        // under the pointer.
        let last = retry.is_some();
        let retry = retry.filter(|_| !self.sub.is_open());
        let (text, followups) = split_followups(text);
        let text = text.as_str();
        let copy = text.to_string();
        let group = SharedString::from(format!("a-{idx}"));
        let show_followups = end && retry.is_some() && !followups.is_empty() && !self.session().is_some_and(|s| s.running);
        div()
            .group(group.clone())
            .flex()
            .flex_col()
            .id(group.clone())
            .child(markdown::render_reply(text, &t, 14., std::path::Path::new(&self.active_cwd())))
            .children(card.map(|c| div().pt(px(14.)).child(c)))
            .when(end, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .ml(px(-5.))
                        .pt(px(8.))
                        .when(!last, |d| d.invisible().group_hover(group, |s| s.visible()))
                        .child(icon_button(SharedString::from(format!("ac-{idx}")), "copy", 14., cx, move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))).size(px(24.)))
                        .children(retry.map(|r| icon_button(SharedString::from(format!("ar-{idx}")), "retry", 14., cx, cx.listener(move |this, _, _, cx| this.send(r.clone(), cx))).size(px(24.))))
                        .children(took.map(|n| div().pl(px(6.)).child(crate::view_steps::detail_text(crate::view_steps::whole_span(n), &t)))),
                )
            })
            .when(show_followups, |d| {
                d.child(div().pt(px(10.)).flex().flex_wrap().gap(px(6.)).children(followups.into_iter().enumerate().map(|(i, f)| {
                    let send = f.clone();
                    div()
                        .id(SharedString::from(format!("fu-{idx}-{i}")))
                        .h(px(30.))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .rounded_full()
                        .bg(t.hover)
                        .cursor_pointer()
                        .text_size(px(13.))
                        .text_color(t.soft)
                        .hover(|s| s.bg(t.selected).text_color(t.text))
                        .child(icon("reply", 13., t.muted))
                        .child(f)
                        .on_click(cx.listener(move |this, _, _, cx| this.send(send.clone(), cx)))
                })))
            })
            .into_any_element()
    }

    fn render_permission(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *Theme::get(cx);
        let p = self.session()?.permission.as_ref()?;
        if p.question {
            let mut rows = div().flex().flex_col().gap(px(2.));
            for (i, (id, name, _)) in p.options.iter().enumerate() {
                let id2 = id.clone();
                rows = rows.child(
                    div()
                        .id(SharedString::from(format!("q-{id}")))
                        .px(px(10.))
                        .py(px(7.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .rounded(px(9.))
                        .cursor_pointer()
                        .hover(|s| s.bg(t.hover))
                        .child(div().size(px(20.)).flex_none().flex().items_center().justify_center().rounded(px(6.)).bg(t.hover).text_size(px(12.)).text_color(t.muted).child(format!("{}", i + 1)))
                        .child(div().flex_1().text_size(px(13.5)).text_color(t.text).child(name.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| this.answer(Some(id2.clone()), cx))),
                );
            }
            return Some(
                crate::view_steps::card(&t)
                    .rounded(px(18.))
                    .p(px(8.))
                    .gap(px(8.))
                    .child(div().px(px(10.)).pt(px(8.)).child(crate::markdown::render(&p.title, &t, 14.)))
                    .child(rows)
                    .child(div().px(px(12.)).py(px(6.)).rounded(px(10.)).bg(t.field).child(self.answer_input.clone()))
                    .into_any_element(),
            );
        }
        let options = p.options.iter().map(|(id, name, _)| (id.clone(), name.clone())).collect();
        Some(self.permission_card(&p.kind, if p.subject.is_empty() { &p.title } else { &p.subject }, options, |this, id, cx| this.answer(Some(id), cx), cx))
    }

    /// Asks whether to run something, naming exactly what. Every chat asks
    /// with this card.
    pub(crate) fn permission_card(&self, kind: &str, subject: &str, options: Vec<(String, String)>, answer: fn(&mut Self, String, &mut Context<Self>), cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let mut buttons = div().flex().gap(px(6.)).flex_wrap();
        for (i, (id, name)) in options.into_iter().enumerate() {
            buttons = buttons.child(crate::ui::button(SharedString::from(format!("perm-{id}")), name, i == 0, cx).on_click(cx.listener(move |this, _, _, cx| answer(this, id.clone(), cx))));
        }
        let (what, act) = match kind {
            "execute" => (tr("Allow Vouy to run this command?"), Act::Run),
            "edit" => (tr("Allow Vouy to edit this file?"), Act::Edit),
            "delete" => (tr("Allow Vouy to delete this?"), Act::Delete),
            "fetch" => (tr("Allow Vouy to open this link?"), Act::Page),
            _ => (tr("Allow Vouy to use this tool?"), Act::Other),
        };
        let tint = act.tint(&t);
        crate::view_steps::card(&t)
            .rounded(px(18.))
            .p(px(14.))
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(icon(act.icon(), 16., tint))
                    .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::MEDIUM).text_color(t.text).child(what)),
            )
            .child(
                div()
                    .id("perm-what")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(10.))
                    .bg(t.code_bg)
                    .font_family("Geist Mono")
                    .text_size(px(12.))
                    .line_height(px(19.))
                    .text_color(t.text)
                    .child(subject.to_string()),
            )
            .child(buttons)
            .into_any_element()
    }

    /// One block, with what it is: "user", "agent", "step" or "note".
    #[allow(clippy::too_many_arguments)]
    fn render_block(&self, s: &crate::session::Session, blocks: &[Block], bi: usize, rail: bool, card: Option<AnyElement>, took: Option<u64>, last_user: &mut Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let calls = |v: &[usize]| -> Vec<&ToolCall> { v.iter().filter_map(|i| if let Item::Tool(c) = &s.items[*i] { Some(c) } else { None }).collect() };
        let i = match &blocks[bi] {
            Block::Steps(v) => return self.render_steps(s, &calls(v), rail, cx),
            Block::Agents(v) => return self.render_agents(s, &calls(v), rail, cx),
            Block::One(i) => *i,
        };
        match &s.items[i] {
            Item::User { text, .. } => {
                *last_user = Some(text.clone());
                self.find_mark(i, self.render_user(i, text, cx), cx)
            }
            Item::Agent { text, .. } => {
                let newest = bi + 1 == blocks.len();
                let next_user = blocks.get(bi + 1).is_none_or(|nb| matches!(nb, Block::One(j) if matches!(s.items[*j], Item::User { .. })));
                let end = next_user && !(s.running && newest);
                self.find_mark(i, self.render_agent(i, text, end, last_user.clone().filter(|_| newest), card, took, cx), cx)
            }
            Item::Thought { text, done, secs, started } => self.render_thought(s, i, text, *done, *secs, *started, rail, cx),
            Item::Tool(c) => self.render_steps(s, &[c], rail, cx),
            Item::Plan(e) => self.render_plan(s, i, e, rail, cx),
            Item::Notice { severity, title, detail } => div()
                .flex()
                .items_start()
                .gap(px(11.))
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(t.muted)
                .child(div().h(px(20.)).flex().items_center().child(icon(if severity == "warning" || severity == "error" { "alert" } else { "info" }, 16., t.muted)))
                .child(div().flex_1().min_w_0().child(match detail {
                    Some(d) => format!("{title}  {d}"),
                    None => title.clone(),
                }))
                .into_any_element(),
            Item::Error(e) => div()
                .flex()
                .items_start()
                .gap(px(10.))
                .px(px(14.))
                .py(px(11.))
                .rounded(px(14.))
                .bg(t.danger.opacity(0.1))
                .text_size(px(13.5))
                .line_height(px(20.))
                .text_color(t.text)
                .child(div().h(px(20.)).flex().items_center().child(icon("alert", 16., t.danger)))
                .child(div().flex_1().min_w_0().child(tr(e)))
                .into_any_element(),
        }
    }

    fn render_transcript(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let Some(s) = self.sub_session().or_else(|| self.session()) else { return div().flex_1().into_any_element() };
        let running = s.running;
        if running {
            self.keep_ticking(cx);
        }
        let keep = self.shown_turns.get(&s.id).copied().unwrap_or(SHOWN_TURNS);
        let (start, hidden) = transcript_window(&s.items, keep);
        let mut blocks: Vec<Block> = vec![];
        let mut family = String::new();
        for (i, it) in s.items.iter().enumerate().skip(start) {
            match it {
                Item::Tool(c) => {
                    // A subagent's own steps are shown with it.
                    if is_empty_run(c) || s.details.get(&c.id).is_some_and(|d| d.parent.is_some()) {
                        continue;
                    }
                    let this = crate::view_steps::family(c, s.details.get(&c.id));
                    let same = !this.is_empty() && this == family;
                    match blocks.last_mut() {
                        Some(Block::Steps(v) | Block::Agents(v)) if same => v.push(i),
                        _ if this == "agent" => blocks.push(Block::Agents(vec![i])),
                        _ => blocks.push(Block::Steps(vec![i])),
                    }
                    family = this;
                    continue;
                }
                // A thought without a word says nothing.
                Item::Thought { text, done, .. } if text.trim().is_empty() && (*done || !running) => continue,
                _ => {}
            }
            family.clear();
            blocks.push(Block::One(i));
        }
        let is_user = |b: &Block| matches!(b, Block::One(j) if matches!(s.items[*j], Item::User { .. }));
        let is_agent = |b: &Block| matches!(b, Block::One(j) if matches!(s.items[*j], Item::Agent { .. }));
        let is_step = |b: &Block| match b {
            Block::One(j) => matches!(s.items[*j], Item::Thought { .. } | Item::Plan(_)),
            _ => true,
        };
        let kind_of = |b: &Block| if is_user(b) { "user" } else if is_step(b) { "step" } else if is_agent(b) { "agent" } else { "note" };
        let first_item = |b: &Block| match b {
            Block::One(i) => *i,
            Block::Steps(v) | Block::Agents(v) => v[0],
        };

        // Each finished turn: where it ends, how long it took, and its work,
        // which folds away once the answer is there.
        struct Turn {
            ord: usize,
            items: std::ops::Range<usize>,
            secs: u64,
        }
        let mut ends: std::collections::HashMap<usize, Turn> = Default::default();
        let mut groups: std::collections::HashMap<usize, (usize, usize)> = Default::default();
        let mut saved = None;
        let users: Vec<usize> = (0..blocks.len()).filter(|b| is_user(&blocks[*b])).collect();
        for (k, &ub) in users.iter().enumerate() {
            let bi_end = users.get(k + 1).copied().unwrap_or(blocks.len());
            if running && bi_end == blocks.len() {
                break;
            }
            let user = first_item(&blocks[ub]);
            let ord = hidden + k;
            let secs = s.turn_secs.get(&user).copied().or_else(|| saved.get_or_insert_with(|| crate::session::saved_turns(&s.id)).get(ord.to_string()).and_then(|v| v.as_u64()));
            let thought = || s.items[user..].iter().skip(1).take_while(|i| !matches!(i, Item::User { .. })).map(|i| if let Item::Thought { secs, .. } = i { *secs } else { 0 }).sum();
            let secs = secs.unwrap_or_else(thought);
            let answer = (ub + 1..bi_end).rev().find(|b| is_agent(&blocks[*b]));
            let until = answer.unwrap_or(bi_end);
            if (ub + 1..until).any(|b| is_step(&blocks[b])) {
                groups.insert(ub + 1, (until, user));
            }
            let items = user..blocks.get(bi_end).map_or(s.items.len(), first_item);
            ends.insert(bi_end, Turn { ord, items, secs });
        }

        let mut out: Vec<AnyElement> = vec![];
        let mut last_user: Option<String> = None;
        let mut prev = "";
        if hidden == 0 && self.sub_earlier() {
            out.push(div().pb(px(14.)).flex().justify_center().text_size(px(12.5)).text_color(t.faint).child(tr("Older messages are not shown")).into_any_element());
        }
        if hidden > 0 {
            let sid = s.id.clone();
            out.push(
                div()
                    .pb(px(14.))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("show-earlier")
                            .h(px(28.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .rounded(px(14.))
                            .cursor_pointer()
                            .text_size(px(12.5))
                            .text_color(t.muted)
                            .bg(t.hover)
                            .hover(|d| d.text_color(t.text).bg(t.selected))
                            .child(crate::tf!("Show {n} earlier messages", n = hidden.min(SHOWN_TURNS)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                *this.shown_turns.entry(sid.clone()).or_insert(SHOWN_TURNS) += SHOWN_TURNS;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        let gap = |prev: &str, kind: &str| match (prev, kind) {
            ("", _) | ("step", "step") => 0.,
            (_, "user") => 14.,
            // The message keeps room for its buttons.
            ("user", _) => 2.,
            _ => 12.,
        };
        let mut bi = 0;
        let mut worked = false;
        loop {
            // A turn that ended without an answer still shows what it changed.
            if let Some(turn) = ends.remove(&bi)
                && let Some(card) = self.render_undo(s, &s.items[turn.items], turn.ord, bi == blocks.len(), cx)
            {
                out.push(div().pt(px(12.)).child(card).into_any_element());
                prev = "note";
            }
            if bi >= blocks.len() {
                break;
            }
            if let Some(&(until, user)) = groups.get(&bi) {
                let key = format!("wk-{}-{user}", s.id);
                let open = self.open_tools.contains(&key);
                let secs = (bi..=blocks.len()).find_map(|b| ends.get(&b)).map_or(0, |turn| turn.secs);
                let calls: Vec<&ToolCall> = blocks[bi..until].iter().flat_map(|b| match b {
                    Block::Steps(v) | Block::Agents(v) => v.as_slice(),
                    _ => &[],
                }).filter_map(|i| if let Item::Tool(c) = &s.items[*i] { Some(c) } else { None }).collect();
                out.push(div().pt(px(gap(prev, "agent"))).child(self.render_worked(s, key, open, secs, &calls, cx)).into_any_element());
                prev = "worked";
                // Folded, the work leaves only the subagents that still work.
                for b in bi..until {
                    let busy = || matches!(&blocks[b], Block::Agents(v) if v.iter().any(|i| matches!(&s.items[*i], Item::Tool(c) if self.sub_busy(c))));
                    if !open && !busy() {
                        continue;
                    }
                    let kind = kind_of(&blocks[b]);
                    let rail = open && b + 1 < until && is_step(&blocks[b]) && is_step(&blocks[b + 1]);
                    let el = self.render_block(s, &blocks, b, rail, None, None, &mut last_user, cx);
                    let space = if prev == "worked" { 8. } else { gap(prev, kind) };
                    out.push(div().pt(px(space)).child(el).into_any_element());
                    prev = kind;
                }
                worked = true;
                bi = until;
                continue;
            }
            let kind = kind_of(&blocks[bi]);
            let rail = kind == "step" && blocks.get(bi + 1).is_some_and(&is_step);
            // The answer carries what the turn changed.
            let (mut card, mut took) = (None, None);
            if kind == "agent" && let Some(turn) = ends.remove(&(bi + 1)) {
                card = self.render_undo(s, &s.items[turn.items], turn.ord, bi + 1 == blocks.len(), cx);
                took = Some(turn.secs).filter(|n| *n > 0 && !worked);
            }
            if kind == "user" {
                worked = false;
            }
            let anchor = first_item(&blocks[bi]);
            let el = self.render_block(s, &blocks, bi, rail, card, took, &mut last_user, cx);
            out.push(div().pt(px(gap(prev, kind))).child(crate::ui::appear(SharedString::from(format!("ap-{}-{anchor}", s.id)), div().child(el), 6.)).into_any_element());
            prev = kind;
            bi += 1;
        }
        let perm = if self.sub.is_open() { self.render_sub_permission(cx) } else { self.render_permission(cx) };
        let empty = s.loaded && !running && s.items.is_empty() && self.sub.is_open();
        self.smooth_scroll.attach(
            div()
                .id("transcript")
                .flex_1()
                .overflow_y_scroll()
                .child(
                    div()
                        .w_full()
                        .max_w(px(WIDTH))
                        .mx_auto()
                        .px(px(28.))
                        .pt(px(24.))
                        .pb(px(36.))
                        .flex()
                        .flex_col()
                        .children(out)
                        .when(empty, |d| d.children(self.render_sub_empty(cx)))
                        .when(!s.loaded && !matches!(s.items.last(), Some(Item::Error(_))), |d| d.child(crate::ui::working_indicator("load-task", tr("Opening task"), cx)))
                        .when(running && perm.is_none(), |d| d.child(div().pt(px(12.)).child(self.render_status(s, cx))))
                        .when(!running && perm.is_none(), |d| d.children(self.render_continue(s, cx)))
                        .when_some(s.recovery.clone().filter(|_| running), |d, msg| d.child(crate::ui::appear("recovery", div().pt(px(8.)).flex().items_center().gap(px(8.)).child(icon("alert", 13., t.danger)).child(div().text_size(px(12.5)).text_color(t.danger).child(msg)).child(div().text_size(px(12.5)).text_color(t.faint).child(tr("Press stop to cancel"))), 4.)))
                        .children(perm.map(|p| div().pt(px(16.)).child(p))),
                ),
        )
        .into_any_element()
    }

    pub fn popover(&self, id: &str, items: Vec<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let list = div()
            .id(SharedString::from(format!("menu-{id}")))
            .min_w(px(240.))
            .max_w(px(340.))
            .max_h(px(340.))
            .overflow_y_scroll()
            .p(px(5.))
            .rounded(px(16.))
            .bg(t.menu)
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .children(items);
        deferred(anchored().anchor(Anchor::BottomLeft).snap_to_window_with_margin(px(8.)).child(div().pb(px(35.)).child(crate::ui::appear(SharedString::from(format!("pop-{id}")), list, 4.)))).priority(1).into_any_element()
    }

    fn context_usage(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.is_empty_thread() { return None; }
        let t = *Theme::get(cx);
        let model_id = self.config("model").map(|m| m.current.clone()).unwrap_or_default();
        let fallback_window = crate::multimodal::detect_capabilities(&model_id).context_window;
        let (used, size) = match self.session().and_then(|s| s.usage).filter(|(_, s)| *s > 0) {
            Some((u, s)) => (u, s),
            None => (0, fallback_window),
        };
        if size == 0 {
            return None;
        }
        let f = (used as f32 / size as f32).clamp(0.0, 1.0);
        let pct = ((f * 100.).round() as u64).min(100);
        let color = if f > 0.85 { t.danger } else if f > 0.6 { t.soft } else { t.muted };
        let window_label = crate::multimodal::format_context_window(size);
        Some(
            div()
                .id("ctx-usage")
                .group("ctx-usage")
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.context_pinned = !this.context_pinned;
                    cx.notify();
                }))
                .relative()
                .h(px(28.))
                .px(px(7.))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.))
                .rounded(px(9.))
                .hover(|s| s.bg(t.hover))
                .child(
                    div()
                        .absolute()
                        .bottom(px(34.))
                        .right_0()
                        .whitespace_nowrap()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(9.))
                        .bg(t.menu)
                        .text_size(px(11.5))
                        .text_color(t.soft)
                        .when(!self.context_pinned, |d| d.invisible())
                        .group_hover("ctx-usage", |s| s.visible())
                        .child(if used > 0 {
                            crate::tf!("{u} of {s} context used ({pct}%)", u = short_tokens(used), s = window_label.clone(), pct = pct)
                        } else {
                            crate::tf!("Context window: {s} tokens", s = window_label.clone())
                        }),
                )
                .child(crate::ui::ring::ring(f, 15., t.line_strong, color))
                .child(div().text_size(px(11.5)).text_color(color).child(window_label))
                .into_any_element(),
        )
    }

    pub(crate) fn model_selector(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *Theme::get(cx);

        let mut model = self.config("model")?.clone();
        if self.crew.open && let Some(id) = self.crew.selected.as_ref()
            && let Some(name) = self.crew.bots.iter().find(|b| &b.id == id).and_then(|b| b.model.as_ref()) {
            model.current = name.clone();
        }
        if !self.crew.open && !self.glide.open && let Some(next) = self.model_after_reload() {
            model.current = next;
        }
        let open = self.menu.as_deref() == Some("model");
        let (provider, current_id) = match model.current.split_once('/') {
            Some((p, m)) => (p.to_string(), m.to_string()),
            None => (String::new(), model.current.clone()),
        };
        let raw = model.options.iter().find(|o| o.value == model.current).map(|o| o.name.clone()).unwrap_or(current_id.clone());
        let twin = model.options.iter().any(|o| o.value != model.current && o.value.split_once('/').is_some_and(|(p, _)| p == provider) && last_part(&o.name) == last_part(&raw));
        let name = if twin { raw.clone() } else { crate::brand::model_name(&raw) };
        let brand = crate::brand::provider_icon(&provider, &raw);
        let effort = self.config("thought_level").filter(|e| !self.crew.open && !self.glide.open && e.options.len()>1
            && model.options.iter().find(|c|c.value==model.current).and_then(|c|c.efforts.as_ref()).is_none_or(|levels|!levels.is_empty()));
        let menu = if open {
            let mut left: Vec<AnyElement> = vec![div().px(px(4.)).pt(px(2.)).pb(px(6.)).child(self.model_search.clone()).into_any_element()];
            let query = self.model_search.read(cx).text().trim().to_lowercase();
            let options = merged_models(&model.options, cx.global::<crate::model_catalog::Live>(), &model.current);
            let total = options.len();
            let options: Vec<crate::session::Choice> = options.into_iter().filter(|c| query.is_empty() || c.name.to_lowercase().contains(&query) || c.value.to_lowercase().contains(&query)).collect();
            if options.is_empty() {
                left.push(div().px(px(10.)).py(px(8.)).text_size(px(12.5)).text_color(t.faint).child(if total == 0 { tr("No models yet") } else { tr("No matching models") }).into_any_element());
            }
            let mut same_end: std::collections::HashMap<(&Option<String>, &str), usize> = Default::default();
            for c in &options {
                *same_end.entry((&c.group, last_part(&c.name))).or_default() += 1;
            }
            let mut group: Option<Option<String>> = None;
            for c in &options {
                if group.as_ref() != Some(&c.group) {
                    group = Some(c.group.clone());
                    let label = c.group.clone().unwrap_or_else(|| model.name.clone());
                    left.push(menu_title(crate::brand::label(&label), cx));
                }
                let prov = c.value.split_once('/').map(|x| x.0.to_string()).unwrap_or_default();
                let selected = c.value == model.current;
                let v2 = c.value.clone();
                let lead = crate::ui::model_icon(&prov, &c.name, selected, cx);
                let name = if same_end[&(&c.group, last_part(&c.name))] > 1 { c.name.clone() } else { crate::brand::model_name(&c.name) };
                left.push(
                    crate::ui::menu_row(SharedString::from(format!("mm-{}", c.value)), Some(lead.into_any_element()), name, selected, cx)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pending_composer_focus = true;
                            this.set_model_effort(v2.clone(), None, cx);
                        }))
                        .into_any_element(),
                );
            }
            left.push(menu_item("mi-providers", tr("Connect more providers…"), false, cx).on_click(cx.listener(|this, _, _, cx| this.show_settings(Section::Providers, cx))).into_any_element());

            let slider = effort.map(|eff| {
                let choices: Vec<(String, String)> = eff
                    .options
                    .iter()
                    .map(|o| (o.value.clone(), o.name.clone()))
                    .collect();
                let key = eff.id.clone();
                let entity = cx.entity().clone();
                div()
                    .px(px(10.))
                    .pt(px(4.))
                    .pb(px(8.))
                    .child(
                        crate::ui::effort_slider::EffortSlider::new(
                            "model-effort-slider",
                            choices,
                            eff.current.clone(),
                            t,
                        )
                        .recommended("medium")
                        .width(236.)
                        .on_select(move |val, _, cx| {
                            let k = key.clone();
                            entity.update(cx, |app, cx| app.set_config(k, val, cx));
                        }),
                    )
            });
            let below = self.crew.open || self.is_empty_thread() && !self.glide.open && !self.settings_open && !crate::theme::show_task_title();
            let panel = div()
                .w(px(256.))
                .flex()
                .flex_col()
                .rounded(px(16.))
                .bg(t.menu)
                .occlude()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    this.effort_dragging = false;
                    this.hover_model = None;
                    this.pending_composer_focus = true;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("model-col")
                        .max_h(px(if below {152.} else {296.}))
                        .overflow_y_scroll()
                        .p(px(5.))
                        .children(left),
                )
                .children(slider);
            Some(deferred(anchored().anchor(if below {Anchor::TopLeft} else {Anchor::BottomLeft}).snap_to_window_with_margin(px(8.)).child(div().when(below,|d|d.pt(px(10.))).when(!below,|d|d.pb(px(35.))).child(crate::ui::appear("pop-model", panel, if below {-4.} else {4.})))).priority(1).into_any_element())
        } else {
            None
        };
        Some(
            div()
                .relative()
                .child(
                    div()
                        .id("chip-model")
                        .h(px(26.))
                        .pl(px(8.))
                        .pr(px(7.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(5.))
                        .rounded_full()
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .text_color(if open { t.text } else { t.soft })
                        .when(open, |d| d.bg(t.hover))
                        .hover(|s| s.bg(t.hover).text_color(t.text))
                        .children(brand.map(|b| icon(&crate::brand::icon_path(b), 14., t.soft)))
                        .child(div().max_w(px(148.)).text_size(px(12.)).line_height(px(18.)).truncate().child(name))
                        .children(effort.map(|e|div().text_size(px(12.)).line_height(px(18.)).text_color(t.muted).child(e.current_name())))
                        .child(icon("chevron-down", 12., t.faint))
                        .on_click(cx.listener(|this, _, window, cx| {
                            let opening = this.menu.as_deref() != Some("model");
                            this.menu = opening.then(|| "model".to_string());
                            this.hover_model = None;
                            if opening {
                                this.model_search.update(cx, |i, cx| i.clear(cx));
                                window.focus(&gpui::Focusable::focus_handle(this.model_search.read(cx), cx), cx);
                                this.refresh_catalog(cx);
                            } else {
                                this.pending_composer_focus = true;
                            }
                            cx.notify();
                        })),
                )
                .children(menu)
                .into_any_element(),
        )
    }

    pub(crate) fn config_chip(&self, cat: &'static str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let opt = self.config(cat)?.clone();
        let open = self.menu.as_deref() == Some(cat);
        let menu = if open {
            let mut items: Vec<AnyElement> = vec![];
            let mut group: Option<Option<String>> = None;
            for c in &opt.options {
                if group.as_ref() != Some(&c.group) {
                    group = Some(c.group.clone());
                    if let Some(g) = c.group.clone().filter(|_| group.is_some() && items.len() > 0) {
                        items.push(menu_title(g, cx));
                    }
                }
                let (cid, val) = (opt.id.clone(), c.value.clone());
                items.push(menu_item(SharedString::from(format!("mi-{cat}-{}", c.value)), c.name.clone(), c.value == opt.current, cx).on_click(cx.listener(move |this, _, _, cx| this.set_config(cid.clone(), val.clone(), cx))).into_any_element());
            }
            if cat == "model" {
                items.push(menu_item("mi-providers", tr("Connect more providers…"), false, cx).on_click(cx.listener(|this, _, _, cx| this.show_settings(Section::Providers, cx))).into_any_element());
            }
            Some(self.popover(cat, items, cx))
        } else {
            None
        };
        Some(
            div()
                .relative()
                .child(icon_chip(SharedString::from(format!("chip-{cat}")), mode_look(cat, &opt.current), opt.current_name(), open, cx).on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = if this.menu.as_deref() == Some(cat) { None } else { Some(cat.to_string()) };
                    cx.notify();
                })))
                .children(menu)
                .into_any_element(),
        )
    }

    #[allow(dead_code)]
    fn project_chip(&self, cx: &mut Context<Self>) -> AnyElement {
        let open = self.menu.as_deref() == Some("project");
        let home_str = dirs::home_dir().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
        let at_home = !home_str.is_empty() && crate::threads::norm_path(&self.cwd) == crate::threads::norm_path(&home_str);
        let display_name = if at_home { tr("Dynamic") } else { self.project_name() };
        let (own, color) = crate::config::project_style(&self.cwd);
        let picture = if at_home { "globe".to_string() } else { own.unwrap_or_else(|| "cube".into()) };
        let menu = if open {
            let mut items: Vec<AnyElement> = vec![];
            if !home_str.is_empty() {
                let h = home_str.clone();
                items.push(menu_item("pm-dynamic", tr("Dynamic (anywhere)"), at_home, cx).on_click(cx.listener(move |this, _, _, cx| this.new_thread_in(h.clone(), cx))).into_any_element());
            }
            for p in &self.projects {
                let path = p.path.clone();
                items.push(menu_item(SharedString::from(format!("pm-{}", p.path)), p.name.clone(), p.path == self.cwd, cx).on_click(cx.listener(move |this, _, _, cx| this.new_thread_in(path.clone(), cx))).into_any_element());
            }
            items.push(menu_item("pm-open", tr("Open folder…"), false, cx).on_click(cx.listener(|this, _, _, cx| this.pick_folder(cx))).into_any_element());
            Some(self.popover("project", items, cx))
        } else {
            None
        };
        div()
            .relative()
            .child(icon_chip("chip-project", Some((picture.as_str(), (color != 0).then(|| gpui::rgb(color).into()))), display_name, open, cx).on_click(cx.listener(|this, _, _, cx| {
                this.menu = if this.menu.as_deref() == Some("project") { None } else { Some("project".into()) };
                cx.notify();
            })))
            .children(menu)
            .into_any_element()
    }

    fn render_progress(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *Theme::get(cx);
        let s = self.session()?;
        if !s.running || s.plan.is_empty() || s.plan.iter().all(|e| e.status == "completed") {
            return None;
        }
        let done = s.plan.iter().filter(|e| e.status == "completed").count();
        let current = s.plan.iter().find(|e| e.status == "in_progress").or_else(|| s.plan.iter().find(|e| e.status != "completed")).map(|e| e.content.clone()).unwrap_or_default();
        let open = self.plan_open;
        let list = open.then(|| {
            div().flex().flex_col().gap(px(3.)).px(px(16.)).pb(px(8.)).children(s.plan.iter().map(|e| {
                let (mark, color) = match e.status.as_str() {
                    "completed" => ("circle", t.faint),
                    "in_progress" => ("chevron-right", t.text),
                    _ => ("circle", t.muted),
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    .text_color(color)
                    .child(icon(mark, 12., color))
                    .child(div().min_w_0().truncate().when(e.status == "completed", |d| d.line_through()).child(e.content.clone()))
            }))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .children(list)
                .child(
                    div()
                        .id("prog-bar")
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(16.))
                        .pb(px(8.))
                        .cursor_pointer()
                        .child(spinner("prog-spin", 13., t.muted))
                        .child(div().flex_none().text_size(px(12.5)).text_color(t.faint).child(crate::tf!("{done} of {total}", done = done + 1, total = s.plan.len())))
                        .child(div().min_w_0().truncate().text_size(px(12.5)).text_color(t.soft).child(current))
                        .child(icon(if open { "chevron-down" } else { "chevron-right" }, 11., t.faint))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.plan_open = !this.plan_open;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    fn branch_chip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let current = self.git_branch.as_ref()?.clone();
        let t = *Theme::get(cx);
        let open = self.menu.as_deref() == Some("branch");
        let draft_name = self.branch_input.read(cx).text().trim().to_string();
        let can_create = !draft_name.is_empty();
        let status_msg = self.git_status_msg.clone();

        let menu = if open {
            let mut rows: Vec<AnyElement> = Vec::new();
            let mut listed = self.git_branches.clone();
            if !listed.iter().any(|b| b == &current) {
                listed.insert(0, current.clone());
            }
            for branch in listed {
                let is_cur = branch == current;
                let b_click = branch.clone();
                rows.push(
                    div()
                        .id(SharedString::from(format!("br-{branch}")))
                        .h(px(28.))
                        .px(px(9.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(10.))
                        .cursor_pointer()
                        .hover(|s| s.bg(t.hover))
                        .child(icon("branch", 12., if is_cur { t.accent } else { t.muted }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.5))
                                .text_color(if is_cur { t.text } else { t.soft })
                                .child(branch),
                        )
                        .when(is_cur, |d| d.bg(t.selected))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.checkout_branch(b_click.clone(), cx);
                        }))
                        .into_any_element(),
                );
            }
            let panel = div()
                .w(px(276.))
                .flex()
                .flex_col()
                .rounded(px(16.))
                .bg(t.menu)
                .occlude()
                .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                    if ev.keystroke.key == "escape" {
                        this.menu = None;
                        this.pending_composer_focus = true;
                        cx.notify();
                    }
                }))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    this.pending_composer_focus = true;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("branch-list")
                        .max_h(px(210.))
                        .overflow_y_scroll()
                        .p(px(5.))
                        .children(rows),
                )
                .child(div().h(px(1.)).bg(t.hover).mx(px(8.)))
                .child(
                    div()
                        .p(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .px(px(4.))
                                .text_size(px(11.5))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(t.faint)
                                .child(tr("New vouy/ branch")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .h(px(28.))
                                        .px(px(10.))
                                        .flex()
                                        .items_center()
                                        .rounded_full()
                                        .bg(t.field)
                                        .child(self.branch_input.clone()),
                                )
                                .child(
                                    div()
                                        .id("branch-create-btn")
                                        .h(px(28.))
                                        .px(px(11.))
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .justify_center()
                                        .rounded_full()
                                        .bg(if can_create { t.accent } else { t.selected })
                                        .text_size(px(12.))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(if can_create { t.on_accent } else { t.faint })
                                        .when(can_create, |d| d.cursor_pointer().hover(|s| s.opacity(0.88)))
                                        .child(tr("Create"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let raw = this.branch_input.read(cx).text().to_string();
                                            if !raw.trim().is_empty() {
                                                this.create_vouy_branch(raw, cx);
                                            }
                                        })),
                                ),
                        )
                        .when_some(status_msg.clone(), |d, msg| {
                            d.child(
                                div()
                                    .px(px(4.))
                                    .text_size(px(11.5))
                                    .text_color(t.danger)
                                    .child(msg),
                            )
                        }),
                );
            Some(
                deferred(
                    anchored()
                        .anchor(Anchor::BottomRight)
                        .snap_to_window_with_margin(px(8.))
                        .child(
                            div()
                                .pb(px(35.))
                                .child(crate::ui::appear("pop-branch", panel, 4.)),
                        ),
                )
                .priority(1)
                .into_any_element(),
            )
        } else {
            None
        };

        Some(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .when(!open, |d| {
                    d.when_some(status_msg, |d, msg| {
                        d.child(
                            div()
                                .id("branch-status-err")
                                .max_w(px(220.))
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(t.danger)
                                .cursor_pointer()
                                .child(msg)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.git_status_msg = None;
                                    cx.notify();
                                })),
                        )
                    })
                })
                .child(
                    div()
                        .relative()
                        .child(
                            div()
                                .id("chip-branch")
                                .h(px(26.))
                                .px(px(8.))
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(5.))
                                .rounded_full()
                                .cursor_pointer()
                                .text_size(px(12.))
                                .text_color(if open { t.text } else { t.muted })
                                .when(open, |d| d.bg(t.hover))
                                .hover(|s| s.bg(t.hover).text_color(t.text))
                                .child(icon("branch", 12.5, if open { t.text } else { t.muted }))
                                .child(div().max_w(px(160.)).truncate().child(current))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let opening = this.menu.as_deref() != Some("branch");
                                    this.menu = opening.then(|| "branch".to_string());
                                    if opening {
                                        this.git_status_msg = None;
                                        this.branch_input.update(cx, |i, cx| i.clear(cx));
                                        window.focus(&gpui::Focusable::focus_handle(this.branch_input.read(cx), cx), cx);
                                    } else {
                                        this.pending_composer_focus = true;
                                    }
                                    cx.notify();
                                })),
                        )
                        .children(menu),
                )
                .into_any_element(),
        )
    }

    /// The message box of the chat on screen: the main one's, or an open
    /// subagent's, which takes text only and keeps the model it started with.
    /// An attached file: its kind in color, its name, and what it is.
    #[allow(dead_code)]
    fn file_card(&self, i: usize, path: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let file = std::path::Path::new(path);
        let ext = file.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
        let folder = ext.is_empty() && file.is_dir();
        let glyph = match ext.as_str() {
            _ if folder => "folder",
            "pdf" | "doc" | "docx" | "md" | "txt" | "rtf" => "st-doc",
            "csv" | "xls" | "xlsx" => "st-sheet",
            "zip" | "gz" | "tar" | "7z" => "archive",
            _ => "code",
        };
        let kind = if folder { tr("Folder") } else if ext.is_empty() { tr("File") } else { ext.to_uppercase() };
        let (group, gone) = (SharedString::from(format!("att-f-{i}")), path.to_string());
        div()
            .group(group.clone())
            .h(px(48.))
            .max_w(px(230.))
            .pl(px(7.))
            .pr(px(6.))
            .rounded(px(12.))
            .bg(t.hover)
            .flex()
            .items_center()
            .gap(px(9.))
            .child(div().size(px(34.)).flex_none().rounded(px(8.)).bg(t.selected).flex().items_center().justify_center().child(icon(glyph, 17., t.soft)))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().text_size(px(13.)).text_color(t.text).child(crate::view_steps::base(path)))
                    .child(div().truncate().text_size(px(11.5)).text_color(t.muted).child(kind)),
            )
            .child(
                icon_button(("rm-att", i), "close", 12., cx, cx.listener(move |this, _, _, cx| {
                    this.attachments.retain(|a| a != &gone);
                    cx.notify();
                }))
                .size(px(20.))
                .rounded_full()
                .invisible()
                .group_hover(group, |s| s.visible()),
            )
            .into_any_element()
    }

    pub(crate) fn render_composer(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let sub = self.sub.is_open();
        if let Some(why) = self.sub_read_only() {
            return div().px(px(15.)).py(px(13.)).text_size(px(12.5)).text_color(t.muted).child(tr(why));
        }
        let input = if sub { self.sub.input.clone() } else { self.input.clone() };
        let focus = input.focus_handle(cx);
        let empty = input.read(cx).is_empty();
        let has_attachments = !sub && !self.attachments.is_empty();
        let running = if sub { self.sub_running() } else { self.session().is_some_and(|s| s.running) };
        let send_on = !empty || has_attachments || running;
        let has_tags = !sub && !self.composer_tags.is_empty();
        let compact = crate::config::compact_composer()
            && !has_attachments && !has_tags && input.read(cx).fits_compact_row();
        let slash = if sub { None } else { self.composer_menu(cx) };
        let tag_pills: Vec<AnyElement> = self
            .composer_tags
            .iter()
            .enumerate()
            .map(|(i, tag)| {
                let tag_rm = tag.clone();
                let is_skill = tag.starts_with('$');
                div()
                    .id(("ctag", i))
                    .h(px(24.))
                    .pl(px(8.))
                    .pr(px(5.))
                    .rounded_full()
                    .bg(if is_skill { t.hover } else { t.accent.opacity(0.13) })
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .font_family("Geist Mono")
                    .text_size(px(11.5))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(if is_skill { t.text } else { t.accent })
                    .child(tag.clone())
                    .child(
                        div()
                            .id(("rm-ctag", i))
                            .size(px(15.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(t.hover))
                            .child(icon("close", 9., if is_skill { t.muted } else { t.accent }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.composer_tags.retain(|x| x != &tag_rm);
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        let progress = if sub { None } else { self.render_progress(cx) };
        let queued = if sub { self.sub_queued() } else { self.session().and_then(|s| Some((s.queue.front()?.0.clone(), s.queue.len()))) };
        let is_img = |p: &str| {
            std::path::Path::new(p)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"))
        };
        let extra_att = self.attachments.len().saturating_sub(4);
        let mut files: Vec<AnyElement> = self
            .attachments
            .iter()
            .take(4)
            .enumerate()
            .map(|(i, p)| {
                let path = p.clone();
                let media_kind = crate::media_viewer::kind_of(std::path::Path::new(p));
                if is_img(p) || media_kind.is_some() {
                    let video = media_kind == Some(crate::media_viewer::Kind::Video);
                    let file = std::path::PathBuf::from(p);
                    let shown = if video { Self::video_poster(&file, cx) } else { Some(file.clone()) };
                    let preview = vec![crate::media_viewer::Attachment { path: file.clone(), kind: media_kind.unwrap_or(crate::media_viewer::Kind::Image) }];
                    div()
                        .id(("att-img", i))
                        .group(SharedString::from(format!("att-g-{i}")))
                        .relative()
                        .size(px(44.))
                        .rounded(px(10.))
                        .overflow_hidden()
                        .bg(if video { gpui::hsla(0., 0., 0.1, 1.) } else { t.hover })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.open_media(preview.clone(), 0, cx)))
                        .children(shown.map(|s| gpui::img(s).size_full().object_fit(gpui::ObjectFit::Cover)))
                        .when(video, |d| d.child(div().absolute().inset_0().flex().items_center().justify_center().child(icon("play", 14., gpui::white()))))
                        .child(
                            div()
                                .id(("rm-att", i))
                                .absolute()
                                .top(px(2.))
                                .right(px(2.))
                                .size(px(16.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .bg(gpui::hsla(0., 0., 0., 0.65))
                                .cursor_pointer()
                                .invisible()
                                .group_hover(SharedString::from(format!("att-g-{i}")), |s| s.visible())
                                .child(icon("close", 9., gpui::white()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.attachments.retain(|a| a != &path);
                                    cx.notify();
                                })),
                        )
                        .into_any_element()
                } else {
                    div()
                        .h(px(28.))
                        .px(px(8.))
                        .rounded(px(8.))
                        .bg(t.hover)
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(px(12.))
                        .text_color(t.soft)
                        .child(icon("paperclip", 12., t.faint))
                        .child(crate::view_steps::shown_name(p))
                        .child(icon_button(("rm-att", i), "close", 10., cx, cx.listener(move |this, _, _, cx| {
                            this.attachments.retain(|a| a != &path);
                            cx.notify();
                        })).size(px(16.)).rounded(px(5.)))
                        .into_any_element()
                }
            })
            .collect();
        if extra_att > 0 {
            files.push(
                div()
                    .h(px(28.))
                    .px(px(9.))
                    .rounded(px(8.))
                    .bg(t.selected)
                    .flex()
                    .items_center()
                    .font_family("Geist Mono")
                    .text_size(px(12.))
                    .text_color(t.soft)
                    .child(format!("+{extra_att}"))
                    .into_any_element(),
            );
        }
        let typed = input.read(cx).text().to_string();
        let tide = self.composing_tide(&typed).then(|| self.render_tide_sentence(cx));
        let quick = if sub { None } else { self.quick_card(cx) };
        let below = self.is_empty_thread();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .children(progress)
            .children(quick)
            .when_some(self.dictation.error.clone(), |d, message| d.child(
                div().flex().items_center().gap(px(6.)).text_size(px(12.)).text_color(t.muted)
                    .when(message.starts_with("On-device speech recognition unavailable") && crate::i18n::code() != "en", |row| {
                        row.child(crate::ui::button("dictate-english", "English".to_string(), false, cx)
                            .on_click(cx.listener(|app, _, window, cx| { window.focus(&app.input.focus_handle(cx), cx); app.toggle_dictation("en", cx) })))
                    })
                    .child(message)
                    .child(icon_button("dismiss-dictation", "close", 12., cx, cx.listener(|app, _, _, cx| {
                        app.dictation.error = None;
                        cx.notify();
                    })))))
            .children(queued.map(|(text, count)| {
                div().flex().items_center().gap(px(8.)).px(px(10.)).text_size(px(12.)).text_color(t.muted)
                    .child(icon("clock", 12., t.muted))
                    .child(div().flex_1().truncate().child(text))
                    .child(pending_count(count))
                    .when(!sub, |d| d.child(icon_button("clear-queue", "close", 14., cx, cx.listener(|this, _, _, cx| {
                        if let Some(s) = this.active.as_ref().and_then(|id| this.sessions.get_mut(id)) { s.queue.pop_front(); }
                        cx.notify();
                    }))))
            }))
            .when(self.dictation.active, |d| {
                let levels = self.dictation.levels.clone();
                d.child(div().id("voice-composer").track_focus(&self.input.focus_handle(cx))
                    .on_key_down(cx.listener(|app, event: &gpui::KeyDownEvent, _, cx| {
                        let key = event.keystroke.key.as_str();
                        if matches!(key, "enter" | "escape") {
                            cx.stop_propagation();
                            if key == "escape" { app.finish_dictation(true, cx); } else { app.accept_dictation(cx); }
                        }
                    }))
                    .w_full().h(px(46.)).px(px(9.)).rounded_full().bg(t.composer)
                    .flex().items_center().gap(px(8.))
                    .child(icon_button("discard-voice", "close", 16., cx, cx.listener(|app, _, _, cx| app.finish_dictation(true, cx))).rounded_full())
                    .child(div().flex_1().min_w_0().h(px(26.)).child(gpui::canvas(|_,_,_| (), move |bounds, _, window, _| {
                        let width = f32::from(bounds.size.width);
                        let count = ((width / 4.).floor() as usize).clamp(1, levels.len());
                        let pitch = width / count as f32;
                        for (idx,level) in levels[levels.len()-count..].iter().enumerate() {
                            let h = px(3. + *level as f32);
                            let x = bounds.left() + px((idx as f32 + 0.5) * pitch - 1.);
                            let y = bounds.center().y - h * 0.5;
                            window.paint_quad(gpui::fill(gpui::Bounds::new(gpui::point(x,y),gpui::size(px(2.),h)),t.soft).corner_radii(px(1.)));
                        }
                    }).size_full()))
                    .child(div().id("accept-voice").size(px(30.)).rounded_full().flex().items_center().justify_center()
                        .cursor_pointer().bg(t.accent).child(icon("send", 16., t.on_accent))
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.accept_dictation(cx);
                            window.focus(&app.input.focus_handle(cx), cx);
                        }))))
            })
            .when(!self.dictation.active, |d| d.child(
                div()
                    .id("composer")
                    .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| window.focus(&focus, cx))
                    .key_context("Picker")
                    .on_action(cx.listener(|this, _: &crate::ui::text_input::PickUp, window, cx| if !this.handle_composer_popup_key("up", window, cx) { cx.propagate() }))
                    .on_action(cx.listener(|this, _: &crate::ui::text_input::PickDown, window, cx| if !this.handle_composer_popup_key("down", window, cx) { cx.propagate() }))
                    .on_action(cx.listener(|this, _: &crate::ui::text_input::PickEnter, window, cx| if !this.handle_composer_popup_key("enter", window, cx) { cx.propagate() }))
                    .capture_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                        if (!ev.keystroke.modifiers.modified() && this.handle_composer_popup_key(&ev.keystroke.key, window, cx)) || (!this.sub.is_open() && this.focus_undo(ev, window, cx)) {
                            cx.stop_propagation();
                        }
                    }))
                    .relative()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .pl(px(15.))
                    .pr(px(10.))
                    .pt(px(if compact { 8. } else { 12. }))
                    .pb(px(if compact { 8. } else { 7. }))
                    .rounded(px(24.))
                    .bg(t.composer)
                    // Out of the flow, so nothing moves when the menu opens.
                    .children(slash.map(|menu| div().absolute().left_0().map(|d| if below { d.top(gpui::relative(1.)) } else { d.top_0() }).child(menu)))
                    .children(tide)
                    .when(has_tags, |d| d.child(div().flex().items_center().flex_wrap().gap(px(6.)).children(tag_pills)))
                    .when(has_attachments, |d| d.child(div().flex().items_center().flex_wrap().gap(px(8.)).children(files)))
                    .when(!compact, |d| d.child(div().w_full().min_w_0().pr(px(6.)).min_h(px(22.)).child(input.clone())))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .when(!sub, |d| d.ml(px(-8.)).child(icon_button("attach", "plus", 17., cx, cx.listener(|this, _, _, cx| this.pick_files(cx)))))
                            .when(compact, |d| d.child(div().flex_1().min_w_0().child(input.clone())))
                            .when(!compact, |d| d.when(!sub && !self.is_empty_thread(), |d| d.children(self.config_chip("mode", cx))).child(spacer()))
                            .when(!sub, |d| d.children(self.model_selector(cx).or_else(|| {
                                (self.needs_provider || !crate::config::has_connected_provider()).then(|| {
                                    div()
                                        .id("connect-provider-pill")
                                        .h(px(28.))
                                        .px(px(10.))
                                        .rounded(px(9.))
                                        .bg(t.hover)
                                        .hover(|s| s.bg(t.selected))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .text_size(px(12.5))
                                        .text_color(t.text)
                                        .child(icon("plug", 13., t.accent))
                                        .child(tr("Connect a provider"))
                                        .on_click(cx.listener(|this, _, _, cx| this.show_settings(Section::Providers, cx)))
                                        .into_any_element()
                                })
                            })).children(self.context_usage(cx)))
                            .when(!sub && (cfg!(any(windows, target_os = "linux")) || crate::preview::supported()), |d| {
                                d.child(icon_button("dictate", "mic", 17., cx, cx.listener(|app, _, window, cx| {
                                    window.focus(&app.input.focus_handle(cx), cx);
                                    app.toggle_dictation(crate::i18n::code(), cx);
                                })).rounded_full())
                            })
                            .child(
                                div()
                                    .id("send")
                                    .ml(px(6.))
                                    .size(px(30.))
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .bg(if send_on { t.accent } else { t.selected })
                                    .when(send_on, |d| d.cursor_pointer().hover(|s| s.opacity(0.88)))
                                    .child(if running && empty && !has_attachments {
                                        div().size(px(11.)).rounded(px(3.)).bg(t.on_accent).into_any_element()
                                    } else {
                                        icon("send", 16., if send_on { t.on_accent } else { t.faint }).into_any_element()
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if this.sub.is_open() {
                                            return this.sub_submit(cx);
                                        }
                                        let text = this.input.read(cx).text().to_string();
                                        if text.trim().is_empty() && this.attachments.is_empty() {
                                            if this.session().is_some_and(|s| s.running) {
                                                this.cancel(cx);
                                            }
                                        } else {
                                            this.submit_typed(text, window, cx);
                                        }
                                    })),
                            ),
                    ),
            ))
            .when(self.is_empty_thread(), |d| {
                let open_inst = self.menu.as_deref() == Some("instance");
                let active_inst = crate::remote_server::active_instance();
                let in_worktree = active_inst.is_none() && self.worktree.on(&self.cwd);
                let inst_label = active_inst.as_ref().map(|i| i.name.clone()).unwrap_or_else(|| tr(if in_worktree { "New worktree" } else { "Local" }));
                let inst_menu = if open_inst {
                    let mut items: Vec<AnyElement> = vec![
                        menu_item("inst-local", tr("Local"), active_inst.is_none() && !in_worktree, cx)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let _ = crate::remote_server::set_active_instance(None);
                                this.worktree.picked = false;
                                this.menu = None;
                                cx.notify();
                            }))
                            .into_any_element(),
                        self.worktree_menu_item(cx),
                    ];
                    for inst in crate::remote_server::instances() {
                        let id = inst.id.clone();
                        let on = active_inst.as_ref().is_some_and(|a| a.id == inst.id);
                        items.push(
                            menu_item(SharedString::from(format!("inst-{}", inst.id)), inst.name.clone(), on, cx)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let _ = crate::remote_server::set_active_instance(Some(&id));
                                    this.worktree.picked = false;
                                    this.menu = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    }
                    items.push(
                        menu_item("inst-manage", tr("Remote server & tunnels…"), false, cx)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.menu = None;
                                this.show_settings(Section::General, cx);
                            }))
                            .into_any_element(),
                    );
                    Some(self.popover("instance", items, cx))
                } else {
                    None
                };
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .px(px(6.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .relative()
                                        .child(icon_chip("chip-instance", Some((if active_inst.is_some() { "network" } else if in_worktree { "st-model" } else { "laptop" }, None)), inst_label, open_inst, cx).on_click(cx.listener(|this, _, _, cx| {
                                            this.menu = if this.menu.as_deref() == Some("instance") { None } else { Some("instance".into()) };
                                            cx.notify();
                                        })))
                                        .children(inst_menu),
                                )
                                .children(self.config_chip("mode", cx)),
                        )
                        .children(self.worktree_hint(cx))
                        .child(spacer())
                        .children(self.branch_chip(cx)),
                )
            })
    }

    /// Click it to dress it up. The wardrobe opens beside it, so each change shows on Vouy.
    pub(crate) fn home_wardrobe(&self, anchor: Anchor, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.menu.as_deref() != Some("home-look") {
            return None;
        }
        let t = *Theme::get(cx);
        let app = cx.entity().downgrade();
        let change = std::rc::Rc::new(move |look: String, _: &mut Window, cx: &mut gpui::App| {
            let _ = crate::db::set_pref("home_look", serde_json::json!(look));
            let _ = app.update(cx, |_, cx| cx.notify());
        });
        let panel = div()
            .id("home-look")
            .w(px(368.))
            .max_h(px(460.))
            .overflow_y_scroll()
            .p(px(16.))
            .rounded(px(20.))
            .bg(t.menu)
            .cursor_default()
            .occlude()
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .child(crate::wardrobe::picker("home-look", &crate::wardrobe::home_look(), change, cx));
        Some(deferred(anchored().anchor(anchor).snap_to_window_with_margin(px(8.)).child(crate::ui::appear("pop-home-look", panel, 4.))).priority(1).into_any_element())
    }
}

impl Render for VouyApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sub_prune();
        let t = *Theme::get(cx);
        if self.dictation.active && (self.settings_open || self.attention_open || self.crew.open || self.tides.open || self.glide.open || self.onboarding.is_some()) {
            self.finish_dictation(false, cx);
        }
        self.pixel_active = window.is_window_active() && !cx.reduce_motion() && !crate::config::reduced_motion_enabled()
            && (self.onboarding.is_some()
                || (!self.settings_open && !self.attention_open && !self.tides.open && !self.crew.open && !self.glide.open
                    && self.menu.is_none() && self.media_viewer.is_none() && crate::theme::dither_backdrop() && crate::theme::idle_pixel()
                    && self.is_empty_thread()));
        if self.sky_ahead.is_some() && self.onboarding.is_none() && !self.is_empty_thread() {
            self.sky_ahead = None;
            crate::backdrop::release_sky(cx);
        }
        if !self.pixel_active {
            self.sky_tick = None;
        } else if self.sky_tick.is_none() {
            let touched = self.sky_hover.is_some_and(|p| p.2.elapsed().as_secs_f32() < 0.7) || self.sky_wave.is_some_and(|p| p.2.elapsed().as_secs_f32() < 1.2);
            let gap = std::time::Duration::from_millis(if touched { 50 } else { 90 });
            self.sky_tick = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(gap).await;
                let _ = this.update(cx, |app, cx| {
                    app.sky_tick = None;
                    cx.notify();
                });
            }));
        }
        let preview_visible = self.onboarding.is_none()
            && !self.settings_open
            && !self.attention_open
            && self.right_panel
            && self.right_tab == crate::app::RightTab::Browser
            && !self.preview_loaded.is_empty()
            && self.menu.is_none()
            && !self.tides.open
            && !self.crew.open
            && !self.glide.open
            && self.media_viewer.is_none()
            && !self.extras.covers();
        if !preview_visible {
            self.sync_preview(window, None, false);
        }
        if self.onboarding.is_some() {
            return self.render_onboarding(window, cx).into_any_element();
        }
        let secondary_input_active = self.searching
            || self.extras.focused(window, cx)
            || self.memory_ui.focused(window, cx)
            || (self.right_panel && self.studio.focused(window, cx))
            || self.renaming.is_some()
            || (self.session().is_some_and(|s| s.permission.is_some())
                && self.answer_input.focus_handle(cx).is_focused(window))
            || (self.right_panel
                && (self.file_search.focus_handle(cx).is_focused(window)
                    || self.preview_url.focus_handle(cx).is_focused(window)
                    || self.folio_edit_input.focus_handle(cx).is_focused(window)));
        // A page that hides the composer also hides what had the keyboard, and
        // with it every shortcut.
        let page = self.settings_open || self.attention_open || self.tides.open || self.crew.open || self.glide.open;
        if page && !self.extras.covers() && (self.input.focus_handle(cx).is_focused(window) || self.extras.had_focus(window, cx)) {
            window.focus(&self.root_focus, cx);
        } else if !page && self.root_focus.is_focused(window) {
            self.pending_composer_focus = true;
        }
        if self.pending_composer_focus
            && !self.settings_open
            && !self.attention_open
            && !self.tides.open
            && !self.crew.open
            && !self.glide.open
            && self.menu.is_none()
            && !secondary_input_active
        {
            self.pending_composer_focus = false;
            let input = if self.sub.is_open() { &self.sub.input } else { &self.input };
            window.focus(&input.focus_handle(cx), cx);
        }
        let width = self.sidebar_width();
        let right_width = self.right_panel_width();
        if self.sidebar_anim.is_some() || self.right_anim.is_some() {
            window.request_animation_frame();
        }
        let gap = crate::theme::measure_gap(window);
        crate::theme::sync_glass(window, t.is_dark());
        let empty = self.is_empty_thread();
        let err = self.engine_error.clone();
        let main: AnyElement = if self.settings_open {
            self.follow_provider_form(window, cx);
            self.render_settings(cx)
        } else if self.attention_open {
            self.attention.clone().into_any_element()
        } else if self.tides.open {
            self.render_tides(cx)
        } else if self.crew.open {
            self.render_crew(f32::from(window.viewport_size().width) - width.unwrap_or_default() - right_width.unwrap_or_default(), f32::from(window.viewport_size().height) - 52., window, cx)
        } else if self.glide.open {
            self.render_glide(cx)
        } else if empty {
            let welcome = self.render_welcome(f32::from(window.viewport_size().width) - width.unwrap_or_default() - right_width.unwrap_or_default() - 64., window.viewport_size().height.into(),cx).into_any_element();
            if cx.reduce_motion() || crate::config::reduced_motion_enabled() {
                welcome.into_any_element()
            } else {
                div().flex().flex_col().flex_1().min_h_0().child(welcome)
                    .with_animation(("welcome-in", self.backdrop_idx as usize),gpui::Animation::new(std::time::Duration::from_millis(290)).with_easing(gpui::ease_out_quint()),
                        |d,p|d.opacity(0.4+0.6*p).relative().top(px(8.*(1.-p)))).into_any_element()
            }
        } else {
            let mut clear = t.canvas;
            clear.a = 0.;
            // Two stops alone leave a visible edge, so a solid band runs into a
            // steep part and then a long, faint tail.
            let mut mid = t.canvas;
            mid.a = 0.72;
            let band = |angle, from, to| gpui::linear_gradient(angle, gpui::linear_color_stop(from, 0.), gpui::linear_color_stop(to, 1.));
            div().relative().flex_1().min_h_0().flex().flex_col()
                .child(self.render_transcript(cx))
                // Nothing is above the first message, so it stays clear there.
                .when(self.scroll.offset().y < px(-2.), |d| d.child(div().absolute().top_0().left_0().right(px(10.)).flex().flex_col()
                    .opacity((-f32::from(self.scroll.offset().y) / 40.).clamp(0., 1.))
                    .child(div().h(px(18.)).bg(band(180., t.canvas, mid)))
                    .child(div().h(px(38.)).bg(band(180., mid, clear)))))
                .child(div().absolute().bottom_0().left_0().right(px(10.)).flex().flex_col()
                    .child(div().h(px(52.)).bg(band(0., mid, clear)))
                    .child(div().h(px(28.)).bg(band(0., t.canvas, mid))))
                .when(above_latest(self.scroll.max_offset().y, self.scroll.offset().y), |d| {
                    d.child(div().absolute().bottom(px(10.)).left_0().right_0().flex().justify_center()
                        .child(div().id("jump-to-latest").group("jump-to-latest").size(px(32.))
                            .flex().items_center().justify_center().cursor_pointer().block_mouse_except_scroll()
                            .child(icon("arrow-down", 19., t.soft).group_hover("jump-to-latest", |s| s.text_color(t.text)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.scroll.set_offset(-this.scroll.max_offset());
                                this.scroll.scroll_to_bottom();
                                cx.notify();
                            }))))
                })
                .into_any_element()
        };
        let hide_crew_sb = self.crew.open && self.crew.bots.is_empty();
        let sidebar = width.filter(|_| !hide_crew_sb).map(|w| div().w(px(w)).h_full().flex_none().overflow_hidden().child(self.render_sidebar(window, cx)));
        let right_sidebar = right_width.filter(|_| !self.settings_open).map(|w| {
            div()
                .relative()
                .w(px(w))
                .h_full()
                .flex_none()
                .overflow_hidden()
                .child(self.render_right_sidebar(window, cx))
                .child(
                    div()
                        .id("right-resize")
                        .absolute()
                        .top_0()
                        .left_0()
                        .w(px(5.))
                        .h_full()
                        .cursor_col_resize()
                        .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                            this.right_resizing = true;
                            cx.notify();
                        })),
                )
        });
        let media_viewer = self.render_media_viewer(window, cx);
        let win_w = f32::from(window.viewport_size().width);
        let rounded = crate::theme::rounded_canvas();
        let see_through = crate::theme::blur();
        let linux = cfg!(target_os = "linux");
        let windows = cfg!(windows);
        let round_window = (linux || windows) && !window.is_maximized() && !window.is_fullscreen();
        let outer = if round_window { if windows { px(8.) } else { px(14.) } } else { px(0.) };
        let framed = rounded || see_through || round_window;
        // A shape inside another uses the outer radius minus the gap between them.
        let nested = px(if cfg!(target_os = "macos") { 16. } else if linux { 14. } else { 12. } - gap);
        let radius = if gap > 0. { if rounded || see_through { nested } else { px(4.) } } else if !rounded && !see_through { px(0.) } else if windows { px(16.) } else if linux { px(24.) } else { px(18.) };
        let native = cfg!(windows) || (cfg!(target_os = "macos") && !window.is_fullscreen());
        let framed = framed || gap > 0.;
        let left = if gap == 0. && (linux || native) && sidebar.is_none() { outer } else { radius };
        let right = if gap == 0. && (linux || native) && right_sidebar.is_none() { outer } else { radius };
        let (has_left, has_right) = (sidebar.is_some(), right_sidebar.is_some());
        if linux {
            window.set_client_corner_radii(gpui::Corners::all(outer));
        }
        div()
            .track_focus(&self.root_focus)
            .size_full()
            .flex()
            .when(round_window, |d| d.rounded(outer).overflow_hidden())
            .when(!see_through, |d|d.bg(t.sidebar))
            .when(see_through, |d| d.bg(t.sidebar))
            .text_color(t.text)
            .font(gpui::Font {
                fallbacks: Some(crate::assets::emoji_fallbacks()),
                ..gpui::font("Geist")
            })
            .when(self.right_resizing, |d| {
                let max_right = (win_w - 260.).clamp(760., 1600.);
                d.on_mouse_move(cx.listener(move |this, e: &gpui::MouseMoveEvent, _, cx| {
                    this.right_width = (win_w - f32::from(e.position.x)).clamp(300., max_right);
                    cx.notify();
                }))
                .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.right_resizing = false;
                    cx.notify();
                }))
                .on_mouse_up_out(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.right_resizing = false;
                    cx.notify();
                }))
            })
            .map(|d| self.extras_actions(d, cx))
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| this.provider_form_key(ev, window, cx)))
            .on_action(cx.listener(|this, _: &NewThread, _, cx| this.new_thread(cx)))
            .on_action(cx.listener(|this, _: &GoBack, _, cx| this.go_back(cx)))
            .on_action(cx.listener(|this, _: &GoForward, _, cx| this.go_forward(cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| this.open_settings(cx)))
            .on_action(cx.listener(|this, _: &SearchThreads, window, cx| this.start_search(window, cx)))
            .on_action(cx.listener(|this, _: &OpenFolder, _, cx| this.pick_folder(cx)))
            .on_action(cx.listener(|this, _: &StopTask, _, cx| if this.sub.is_open() { this.sub_stop(cx) } else { this.cancel(cx) }))
            .on_action(cx.listener(|this, _: &FocusComposer, window, cx| {
                this.settings_open = false;
                window.focus(&gpui::Focusable::focus_handle(this.input.read(cx), cx), cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ShowShortcuts, _, cx| {
                this.shortcuts_open = !this.shortcuts_open;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_sidebar(cx)))
            .on_action(cx.listener(|this, _: &ToggleRightPanel, _, cx| this.toggle_right_panel(cx)))
            .children(sidebar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .when(!framed, |d| d.h_full())
                    .when(gap > 0., |d| d.my(px(gap)).when(!has_left, |d| d.ml(px(gap))).when(!has_right, |d| d.mr(px(gap))))
                    .when(framed, |d| d.rounded_l(left).rounded_r(right).overflow_hidden())
                    .flex()
                    .flex_col()
                    .bg(t.canvas)
                    .drag_over::<gpui::ExternalPaths>(move |s, _, _, _| s.bg(t.hover))
                    .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                        for path in paths.paths() {
                            if !path.is_file() { continue; }
                            let p = path.display().to_string();
                            let files = if this.crew.open { &mut this.crew.attachments } else { &mut this.attachments };
                            if !files.contains(&p) { files.push(p); }
                        }
                        this.pending_composer_focus = true;
                        window.refresh();
                        cx.notify();
                    }))
                    .when_some(crate::theme::bg_image(), |d, path| {
                        let mut veil = t.canvas;
                        veil.a = 0.78;
                        d.child(gpui::img(path).absolute().top_0().left_0().size_full().object_fit(gpui::ObjectFit::Cover).when(framed, |img| img.rounded_l(left).rounded_r(right)))
                            .child(div().absolute().top_0().left_0().size_full().bg(veil).when(framed, |d| d.rounded_l(left).rounded_r(right)))
                    })
                    .when(empty && !self.settings_open && !self.attention_open && !self.tides.open && !self.crew.open && !self.glide.open && crate::theme::dither_backdrop(), |d| {
                        d.child(self.render_dither_backdrop(win_w - width.unwrap_or_default() - right_width.unwrap_or_default(), window.viewport_size().height.into(), (left, right), cx))
                    })
                    .child(self.render_topbar(cx))
                    .children(self.render_find(cx))
                    .child(main)
                    .when(!empty && !self.settings_open && !self.attention_open && !self.tides.open && !self.crew.open && !self.glide.open, |d| {
                        d.child(
                            div()
                                .w_full()
                                .pt(px(10.))
                                .pb(px(14.))
                                .child(div().w_full().max_w(px(WIDTH)).mx_auto().px(px(28.)).child(self.render_composer(cx))),
                        )
                    })
                    .children(err.map(|e| {
                        if self.err_timer.as_deref() != Some(e.as_str()) {
                            self.err_timer = Some(e.clone());
                            let shown = e.clone();
                            cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(std::time::Duration::from_secs(8)).await;
                                let _ = this.update(cx, |app, cx| {
                                    if app.engine_error.as_deref() == Some(shown.as_str()) {
                                        app.engine_error = None;
                                        cx.notify();
                                    }
                                });
                            })
                            .detach();
                        }
                        div().absolute().top(px(56.)).left_0().right_0().flex().justify_center().child(crate::ui::appear(
                            SharedString::from(format!("err-{e}")),
                            div()
                                .id("engine-error")
                                .max_w(px(520.))
                                .px(px(14.))
                                .py(px(9.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .rounded(px(12.))
                                .bg(t.menu)
                                .cursor_pointer()
                                .text_size(px(12.5))
                                .text_color(t.soft)
                                .child(icon("alert", 13., t.danger))
                                .child(div().flex_1().min_w_0().child(tr(&e)))
                                .child(icon("close", 11., t.faint))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.engine_error = None;
                                    cx.notify();
                                })),
                            -6.,
                        ))
                    })),
            )
            .children(right_sidebar)
            .children(self.shortcuts_open.then(|| self.render_shortcuts(cx)))
            .when(!cfg!(target_os = "macos") && self.media_viewer.is_none(), |d| d.child(div().absolute().top(px(13.)).right(px(12.)).child(self.window_controls(window, cx))))
            .children(self.render_extras(cx))
            .children(self.render_side_dialog(cx))
            .children(media_viewer)
            .into_any_element()
    }
}

impl VouyApp {
    fn render_shortcuts(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let mac = cfg!(target_os = "macos");
        let m = if mac { "⌘" } else { "Ctrl+" };
        let rows: Vec<(String, &str)> = vec![
            (format!("{m}N"), "New task"),
            (format!("{m}K"), "Search tasks"),
            (format!("{m}L"), "Focus message box"),
            (format!("{m}."), "Stop task"),
            (format!("{m}B"), "Toggle sidebar"),
            (format!("{m}J"), "Toggle side panel"),
            (format!("{m}O"), "Open folder"),
            (format!("{m},"), "Settings"),
            (format!("{m}/"), "Keyboard shortcuts"),
            ("/".into(), "Commands"),
            ("@".into(), "Mention a file or connector"),
        ];
        div()
            .id("shortcuts-scrim")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(0.35))
            .occlude()
            .on_click(cx.listener(|this, _, _, cx| {
                this.shortcuts_open = false;
                cx.notify();
            }))
            .child(crate::ui::appear(
                "shortcuts",
                div()
                    .id("shortcuts")
                    .w(px(360.))
                    .p(px(20.))
                    .rounded(px(18.))
                    .bg(t.menu)
                    .occlude()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(div().pb(px(4.)).text_size(px(15.)).font_weight(gpui::FontWeight::MEDIUM).text_color(t.text).child(tr("Keyboard shortcuts")))
                    .children(rows.into_iter().map(|(k, label)| {
                        div()
                            .flex()
                            .items_center()
                            .child(div().flex_1().text_size(px(13.)).text_color(t.soft).child(tr(label)))
                            .child(div().font_family("Geist").text_size(px(12.5)).text_color(t.muted).child(k))
                    })),
                8.,
            ))
            .into_any_element()
    }
}

fn short_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.)
    } else if n >= 1000 {
        format!("{:.1}k", n as f64 / 1000.)
    } else {
        n.to_string()
    }
}

fn split_followups(text: &str) -> (String, Vec<String>) {
    let tag = crate::engine::FOLLOWUP_TAG;
    if let Some(pos) = text.rfind(tag) {
        let body = text[..pos].trim_end().to_string();
        let rest = &text[pos + tag.len()..];
        let inner = rest.split("]]").next().unwrap_or(rest);
        let items = inner.split('|').map(|s| s.trim().trim_matches('"').to_string()).filter(|s| !s.is_empty() && s.len() < 80 && !s.eq_ignore_ascii_case("none")).take(3).collect();
        return (body, items);
    }
    let last_line_start = text.rfind('\n').map(|i| i + 1).unwrap_or(0);
    let last = text[last_line_start..].trim_start();
    if !last.is_empty() && tag.starts_with(last) {
        return (text[..last_line_start].trim_end().to_string(), vec![]);
    }
    (text.to_string(), vec![])
}

#[cfg(test)]
mod followup_tests {
    use super::split_followups;

    #[test]
    fn splits_and_hides() {
        let (b, f) = split_followups("Done.\n\n[[followups: Run the tests | Deploy it | Add dark mode]]");
        assert_eq!(b, "Done.");
        assert_eq!(f, vec!["Run the tests", "Deploy it", "Add dark mode"]);
        let (b, f) = split_followups("Working\n[[follo");
        assert_eq!(b, "Working");
        assert!(f.is_empty());
        let (b, _) = split_followups("plain text");
        assert_eq!(b, "plain text");
    }
}

fn inferred_efforts_for_model(id: &str) -> Option<Vec<(String, String)>> {
    let low = id.to_ascii_lowercase();
    let reasoning = [
        "deepseek-reasoner",
        "deepseek-r1",
        "deepseek-chat",
        "claude-3-7",
        "claude-3.7",
        "claude-sonnet-4",
        "claude-opus-4",
        "claude-4",
        "claude-",
        "o1",
        "o3",
        "o4",
        "gpt-5",
        "gemini-2.5",
        "gemini-3",
        "grok-3",
        "qwq",
        "kimi",
    ]
    .iter()
    .any(|needle| low.contains(needle));
    if reasoning {
        Some(crate::ui::effort_slider::standard_choices())
    } else {
        None
    }
}

pub(crate) fn merged_models(options: &[crate::session::Choice], live: &crate::model_catalog::Live, current: &str) -> Vec<crate::session::Choice> {
    let prov_of = |v: &str| v.split_once('/').map(|x| x.0.to_string()).unwrap_or_default();
    let effort_lookup = |full_value: &str, id: &str| -> Option<Vec<(String, String)>> {
        options
            .iter()
            .find(|o| o.value == full_value)
            .and_then(|o| o.efforts.clone())
            .or_else(|| inferred_efforts_for_model(id))
    };
    let mut out: Vec<crate::session::Choice> = vec![];
    let mut seen_prov: Vec<String> = vec![];
    for c in options {
        let prov = prov_of(&c.value);
        if live.offline.contains(&prov) && c.value != current {
            continue;
        }
        if let Some(ids) = live.models.get(&prov) {
            if seen_prov.contains(&prov) {
                continue;
            }
            seen_prov.push(prov.clone());
            let group = c.group.clone();
            let mut ids = ids.clone();
            let cur_id = current.strip_prefix(&format!("{prov}/")).map(str::to_string);
            if let Some(cur) = cur_id.filter(|c| !ids.contains(c)) {
                ids.insert(0, cur);
            }
            out.extend(ids.into_iter().map(|id| {
                let value = format!("{prov}/{id}");
                let efforts = effort_lookup(&value, &id);
                crate::session::Choice { value, name: id, group: group.clone(), efforts }
            }));
            continue;
        }
        out.push(c.clone());
    }
    let mut extra: Vec<(&String, &Vec<String>)> = live.models.iter().filter(|(p, _)| !seen_prov.contains(p) && !options.iter().any(|c| prov_of(&c.value) == **p)).collect();
    extra.sort_by(|a, b| a.0.cmp(b.0));
    for (prov, ids) in extra {
        out.extend(ids.iter().map(|id| {
            let value = format!("{prov}/{id}");
            let efforts = effort_lookup(&value, id);
            crate::session::Choice { value, name: id.clone(), group: Some(prov.clone()), efforts }
        }));
    }
    out
}

#[cfg(test)]
mod activity_tests {
    #[test]
    fn follow_only_at_the_bottom_of_a_scrollable_chat() {
        use gpui::px;
        assert!(!super::above_latest(px(0.), px(15.)));
        assert!(!super::above_latest(px(100.), px(-100.)));
        assert!(!super::above_latest(px(100.), px(-105.)));
        assert!(super::above_latest(px(100.), px(-65.)));
        assert!(super::above_latest(px(100.), px(0.)));
    }

    #[test]
    fn limits_transcript_work_to_recent_turns() {
        let user = || super::Item::User { text: String::new(), mid: None };
        let items = vec![user(), super::Item::Error(String::new()), user(), user()];
        assert_eq!(super::transcript_window(&items, 2), (2, 1));
        assert_eq!(super::transcript_window(&items, 3), (0, 0));
        assert_eq!(super::transcript_window(&items, 12), (0, 0));
    }

    #[test]
    fn desktop_shortcut_has_a_specific_title_and_icon() {
        let call = super::ToolCall {
            id: "1".into(), name: "computer_use".into(), title: "Running".into(), kind: "other".into(),
            status: "completed".into(), input: serde_json::json!({"action": "key", "combo": "ctrl+h"}),
            output: String::new(), diffs: vec![], locations: vec![],
        };
        assert_eq!(super::desktop_title(&call).as_deref(), Some("Press shortcut · ctrl+h"));
        assert_eq!(crate::view_steps::act_of(&call, None), super::Act::Computer);
        assert!(!super::is_empty_run(&call));
    }
}

pub(crate) fn pending_count(count: usize) -> String {
    if count > 1 { format!("+{}", count - 1) } else { String::new() }
}
