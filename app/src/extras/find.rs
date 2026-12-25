//! Find in the open conversation. Searches what was said, not tool output.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{AnyElement, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Styled, Subscription, Window, canvas, div, point, prelude::*, px};

use crate::app::VouyApp;
use crate::i18n::tr;
use crate::session::Item;
use crate::theme::Theme;
use crate::ui::icon_button;
use crate::ui::text_input::{InputEvent, PickDown, PickUp, TextInput};

pub struct Find {
    pub(super) open: bool,
    pub(super) input: Entity<TextInput>,
    /// The task and message now shown as the match.
    pub(super) current: Option<(String, usize)>,
    /// Shows `current` for a moment without the search field.
    pub(super) pointed: bool,
    /// Set until the match has been laid out and scrolled to.
    jump: Rc<Cell<bool>>,
}

impl Find {
    pub fn new(cx: &mut Context<VouyApp>) -> (Self, Vec<Subscription>) {
        let input = cx.new(|cx| TextInput::new("Find in this task", cx).translated());
        let sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit(_) => this.find_step(true, cx),
            InputEvent::Changed => {
                this.extras.find.current = None;
                this.find_step(true, cx);
            }
            _ => {}
        });
        (Self { open: false, input, current: None, pointed: false, jump: Default::default() }, vec![sub])
    }
}

fn hits(items: &[Item], query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return vec![];
    }
    let found = |i: &Item| matches!(i, Item::User { text, .. } | Item::Agent { text, .. } if text.to_lowercase().contains(&q));
    items.iter().enumerate().filter(|(_, i)| found(i)).map(|(n, _)| n).collect()
}

/// The next match after `current`, going round at the ends. The first one shown
/// is the latest, because that is where the person is.
fn step(hits: &[usize], current: Option<usize>, back: bool) -> Option<usize> {
    let (first, last) = (*hits.first()?, *hits.last()?);
    Some(match current {
        None => last,
        Some(c) if back => hits.iter().rev().copied().find(|h| *h < c).unwrap_or(last),
        Some(c) => hits.iter().copied().find(|h| *h > c).unwrap_or(first),
    })
}

impl VouyApp {
    pub(crate) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_empty_thread() || self.settings_open || self.attention_open || self.tides.open || self.crew.open || self.glide.open {
            return;
        }
        self.extras.palette.open = None;
        self.extras.find.open = true;
        window.focus(&self.extras.find.input.focus_handle(cx), cx);
        cx.notify();
    }

    /// Looks for `text` right away.
    pub(crate) fn find_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.to_string();
        self.extras.find.input.update(cx, |i, cx| i.set_text(text, cx));
    }

    fn close_find(&mut self, cx: &mut Context<Self>) {
        self.extras.find.open = false;
        self.extras.find.current = None;
        self.pending_composer_focus = true;
        cx.notify();
    }

    /// Goes to the match above (`back`) or below.
    fn find_step(&mut self, back: bool, cx: &mut Context<Self>) {
        let query = self.extras.find.input.read(cx).text().to_string();
        let Some(s) = self.session() else { return };
        let id = s.id.clone();
        let current = self.extras.find.current.as_ref().filter(|(sid, _)| *sid == id).map(|(_, i)| *i);
        let next = step(&hits(&s.items, &query), current, back);
        if let Some(i) = next {
            self.reveal_item(i);
        }
        self.extras.find.current = next.map(|i| (id, i));
        cx.notify();
    }

    /// Makes sure an item is laid out, and scrolls to it once it is marked. It
    /// can be in a folded turn, or further up than is shown.
    pub(super) fn reveal_item(&mut self, i: usize) {
        let Some(s) = self.session().filter(|s| i < s.items.len()) else { return };
        let user = |it: &Item| matches!(it, Item::User { .. });
        let turn = s.items[..=i].iter().rposition(user).unwrap_or(0);
        let (id, turns) = (s.id.clone(), s.items[turn..].iter().filter(|it| user(it)).count() + 1);
        let shown = self.shown_turns.entry(id.clone()).or_insert(12);
        *shown = (*shown).max(turns);
        self.open_tools.insert(format!("wk-{id}-{turn}"));
        self.extras.find.jump.set(true);
    }

    /// Tints the message that holds the match and scrolls to it once.
    pub fn find_mark(&self, idx: usize, el: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let find = &self.extras.find;
        if !(find.open || find.pointed) || !find.current.as_ref().is_some_and(|(sid, i)| *i == idx && self.active.as_ref() == Some(sid)) {
            return el;
        }
        let t = *Theme::get(cx);
        let (jump, scroll) = (find.jump.clone(), self.scroll.clone());
        div()
            .relative()
            .mx(px(-10.))
            .px(px(10.))
            .my(px(-6.))
            .py(px(6.))
            .rounded(px(14.))
            .bg(t.selected)
            .child(
                canvas(
                    move |b, window, _| {
                        if !jump.replace(false) {
                            return;
                        }
                        let (view, now) = (scroll.bounds(), scroll.offset());
                        let y = now.y - (b.top() - view.top() - px(28.));
                        scroll.set_offset(point(now.x, y.min(px(0.)).max(-scroll.max_offset().y)));
                        window.on_next_frame(|window, _| window.refresh());
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(el)
            .into_any_element()
    }

    pub fn render_find(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let find = &self.extras.find;
        if !find.open || self.settings_open || self.attention_open || self.tides.open || self.crew.open || self.glide.open {
            return None;
        }
        let s = self.session().filter(|s| !s.items.is_empty())?;
        let t = *Theme::get(cx);
        let query = find.input.read(cx).text();
        let hits = hits(&s.items, query);
        let at = find.current.as_ref().and_then(|(_, i)| hits.iter().position(|h| h == i));
        let status = match (query.trim().is_empty(), hits.len(), at) {
            (true, ..) => String::new(),
            (_, 0, _) => tr("No matches"),
            (_, n, Some(i)) => crate::tf!("{i} of {n}", i = i + 1, n = n),
            (_, n, None) => n.to_string(),
        };
        Some(
            div()
                .flex_none()
                .w_full()
                .px(px(20.))
                .pb(px(8.))
                .flex()
                .justify_end()
                .child(crate::ui::appear(
                    "find-bar",
                    div()
                        .id("find-bar")
                        .occlude()
                        .w(px(330.))
                        .h(px(40.))
                        .pl(px(14.))
                        .pr(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .rounded(px(16.))
                        .bg(t.menu)
                        .key_context("Picker")
                        .on_action(cx.listener(|this, _: &PickUp, _, cx| this.find_step(true, cx)))
                        .on_action(cx.listener(|this, _: &PickDown, _, cx| this.find_step(false, cx)))
                        .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                            if ev.keystroke.key == "escape" {
                                this.close_find(cx);
                                cx.stop_propagation();
                            }
                        }))
                        .child(div().flex_1().min_w_0().child(find.input.clone()))
                        .child(div().flex_none().px(px(6.)).text_size(px(12.)).text_color(t.muted).child(status))
                        .child(icon_button("find-up", "arrow-up", 14., cx, cx.listener(|this, _, _, cx| this.find_step(true, cx))).size(px(26.)))
                        .child(icon_button("find-down", "chevron-down", 14., cx, cx.listener(|this, _, _, cx| this.find_step(false, cx))).size(px(26.)))
                        .child(icon_button("find-close", "close", 11., cx, cx.listener(|this, _, _, cx| this.close_find(cx))).size(px(26.))),
                    -4.,
                ))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_at_the_latest_match_and_goes_round() {
        let say = |t: &str| Item::User { text: t.into(), mid: None };
        let items = [say("Fix the Parser"), Item::Error("parser".into()), Item::Agent { text: "The parser is fixed".into(), mid: None }, say("thanks"), say("parser again")];
        let h = hits(&items, " PARSER ");
        assert_eq!(h, [0, 2, 4]);
        assert!(hits(&items, "  ").is_empty());
        assert_eq!(step(&h, None, true), Some(4));
        assert_eq!(step(&h, Some(4), true), Some(2));
        assert_eq!(step(&h, Some(0), true), Some(4));
        assert_eq!(step(&h, Some(4), false), Some(0));
        assert_eq!(step(&[], Some(1), false), None);
    }
}
