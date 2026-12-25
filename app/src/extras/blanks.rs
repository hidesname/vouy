//! Blanks in saved prompts. `{{name}}` asks for a value each time the prompt
//! is used, and `{{name=value}}` starts with one.

use gpui::{AnyElement, AppContext, Context, Entity, Focusable, FontWeight, ParentElement, Styled, Window, div, prelude::*, px};

use crate::app::VouyApp;
use crate::i18n::tr;
use crate::theme::Theme;
use crate::ui::text_input::{PickDown, PickEnter, PickUp, TextInput};
use crate::ui::{button, field};

const MAX_NAME: usize = 40;
const MAX_FIELDS: usize = 8;

#[derive(Clone, PartialEq, Debug)]
struct Blank {
    name: String,
    preset: String,
}

/// The text up to each blank with the blank, and what is left after the last.
/// Braces that hold anything but a plain name are ordinary text.
fn parts(text: &str) -> (Vec<(&str, &str, Blank)>, &str) {
    let mut out = vec![];
    let (mut from, mut at) = (0, 0);
    while let Some(open) = text[at..].find("{{").map(|i| at + i) {
        let Some(close) = text[open + 2..].find("}}").map(|i| open + 2 + i) else { break };
        let inner = &text[open + 2..close];
        let (name, preset) = inner.split_once('=').unwrap_or((inner, ""));
        let (name, preset) = (name.trim(), preset.trim());
        let plain = !name.is_empty() && name.chars().count() <= MAX_NAME && name.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')) && !inner.contains(['{', '\n']);
        if plain {
            out.push((&text[from..open], &text[open..close + 2], Blank { name: name.into(), preset: preset.into() }));
            from = close + 2;
            at = from;
        } else {
            at = open + 1;
        }
    }
    (out, &text[from..])
}

/// Each blank once, in the order they appear.
fn blanks(text: &str) -> Vec<Blank> {
    let mut out: Vec<Blank> = vec![];
    for (_, _, b) in parts(text).0 {
        match out.iter_mut().find(|o| o.name == b.name) {
            Some(o) if o.preset.is_empty() => o.preset = b.preset,
            Some(_) => {}
            None => out.push(b),
        }
    }
    out.truncate(MAX_FIELDS);
    out
}

/// Fills the blanks. One without a value stays as it was written, so that it
/// is seen in the message box.
fn fill(text: &str, values: &[(String, String)]) -> String {
    let (parts, rest) = parts(text);
    let mut out = String::with_capacity(text.len());
    for (before, raw, blank) in parts {
        out.push_str(before);
        let value = values.iter().find(|(n, _)| *n == blank.name).map(|(_, v)| v.trim()).filter(|v| !v.is_empty());
        out.push_str(value.unwrap_or(raw));
    }
    out.push_str(rest);
    out
}

pub struct Form {
    text: String,
    fields: Vec<(String, Entity<TextInput>)>,
}

impl Form {
    pub(super) fn focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.fields.iter().any(|(_, f)| f.focus_handle(cx).is_focused(window))
    }
}

impl VouyApp {
    /// Puts a saved prompt in the message box, after asking for its blanks.
    pub(super) fn use_prompt(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let blanks = blanks(&text);
        if blanks.is_empty() {
            return self.add_to_message(&text, cx);
        }
        let fields: Vec<_> = blanks
            .into_iter()
            .map(|b| {
                let input = cx.new(|cx| {
                    let mut i = TextInput::new("", cx);
                    i.set_text(b.preset, cx);
                    i
                });
                (b.name, input)
            })
            .collect();
        window.focus(&fields[0].1.focus_handle(cx), cx);
        self.pending_composer_focus = false;
        self.extras.form = Some(Form { text, fields });
        cx.notify();
    }

    fn close_form(&mut self, cx: &mut Context<Self>) {
        self.extras.form = None;
        self.pending_composer_focus = true;
        cx.notify();
    }

    fn finish_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.extras.form.take() else { return };
        let values: Vec<_> = form.fields.iter().map(|(name, f)| (name.clone(), f.read(cx).text().to_string())).collect();
        self.add_to_message(&fill(&form.text, &values), cx);
    }

    /// Goes to the next field, or the one before. Enter in the last one is done.
    fn step_form(&mut self, back: bool, enter: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.extras.form else { return };
        let n = form.fields.len();
        let at = form.fields.iter().position(|(_, f)| f.focus_handle(cx).is_focused(window)).unwrap_or(0);
        if enter && at + 1 == n {
            return self.finish_form(cx);
        }
        let to = (at + if back { n - 1 } else { 1 }) % n;
        window.focus(&form.fields[to].1.focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn render_form(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let form = self.extras.form.as_ref()?;
        let t = *Theme::get(cx);
        let card = div()
            .id("blanks")
            .occlude()
            .w(px(440.))
            .max_w_full()
            .max_h_full()
            .overflow_y_scroll()
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .rounded(px(20.))
            .bg(t.menu)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_form(cx)))
            .key_context("Picker")
            .on_action(cx.listener(|this, _: &PickUp, window, cx| this.step_form(true, false, window, cx)))
            .on_action(cx.listener(|this, _: &PickDown, window, cx| this.step_form(false, false, window, cx)))
            .on_action(cx.listener(|this, _: &PickEnter, window, cx| this.step_form(false, true, window, cx)))
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| match ev.keystroke.key.as_str() {
                "escape" => {
                    this.close_form(cx);
                    cx.stop_propagation();
                }
                "tab" => {
                    this.step_form(ev.keystroke.modifiers.shift, false, window, cx);
                    cx.stop_propagation();
                }
                _ => {}
            }))
            .child(div().text_size(px(15.)).font_weight(FontWeight::MEDIUM).text_color(t.text).child(tr("Fill in the blanks")))
            .children(form.fields.iter().map(|(name, input)| {
                div().flex().flex_col().gap(px(6.)).child(div().truncate().text_size(px(12.5)).text_color(t.muted).child(name.clone())).child(field(input, cx).text_size(px(13.5)))
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("blanks-cancel", tr("Cancel"), false, cx).on_click(cx.listener(|this, _, _, cx| this.close_form(cx))))
                    .child(button("blanks-done", tr("Insert"), true, cx).on_click(cx.listener(|this, _, _, cx| this.finish_form(cx)))),
            );
        Some(super::palette::veil(crate::ui::appear("blanks-in", card, -6.), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_each_blank_once_and_leaves_code_alone() {
        let names = |t: &str| blanks(t).into_iter().map(|b| (b.name, b.preset)).collect::<Vec<_>>();
        assert_eq!(names("Test {{file}} on {{ branch = main }}, then {{file}}"), [("file".into(), String::new()), ("branch".into(), "main".into())]);
        assert_eq!(names("{{a}} {{a=1}}"), [("a".into(), "1".into())]);
        for code in ["{{ user.name }}", "{{}}", "{{ open", "style={{ color: 'red' }}", "{ a }", "{{a\n=b}}"] {
            assert!(names(code).is_empty(), "{code}");
        }
        assert_eq!(names("{{{name}}}").len(), 1);
        assert_eq!(names("Prüfe {{Dateiname ü}}")[0].0, "Dateiname ü");
    }

    #[test]
    fn fills_every_place_and_keeps_what_was_left_empty() {
        let v = |n: &str, t: &str| (n.to_string(), t.to_string());
        assert_eq!(fill("{{a}} é {{b=x}} {{a}} {{ c.d }}", &[v("a", " one "), v("b", "two")]), "one é two one {{ c.d }}");
        assert_eq!(fill("do {{a}} now", &[v("a", "  ")]), "do {{a}} now");
        assert_eq!(fill("{{a}}", &[v("a", "{{b}}"), v("b", "no")]), "{{b}}", "a value is never read as a blank");
        assert_eq!(fill("plain", &[]), "plain");
    }
}
