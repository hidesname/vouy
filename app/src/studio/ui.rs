//! The frame every studio page shares: its name line, its tools, and the
//! question it asks when the file changed underneath it.

use gpui::{AnyElement, App, Context, Div, ElementId, Hsla, IntoElement, SharedString, Stateful, Window, div, prelude::*, px};

use super::file::{self, Clash, Page, State};
use crate::i18n::tr;
use crate::theme::Theme;
use crate::ui::{appear, button, icon, menu_item, spinner};

pub const HEAD: f32 = 34.;

/// Asks the app for something a page can't do alone.
#[derive(Clone, Debug)]
pub enum Ask {
    /// Put this file in the message box.
    Attach(std::path::PathBuf),
    /// Show this file in the web preview.
    Preview(std::path::PathBuf),
    /// The file changed, by anyone.
    Touched(std::path::PathBuf),
    /// This file goes by this name now.
    Named(std::path::PathBuf, String),
}

/// A small square button. `on` marks the chosen tool.
pub fn tool(id: impl Into<ElementId>, name: &str, on: bool, cx: &App) -> Stateful<Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .size(px(26.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .when(on, |d| d.bg(t.selected))
        .hover(|s| s.bg(if on { t.selected } else { t.hover }))
        .child(icon(name, 13.5, if on { t.text } else { t.soft }))
}

/// A small text button.
pub fn word(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool, cx: &App) -> Stateful<Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .h(px(26.))
        .px(px(9.))
        .flex()
        .flex_none()
        .items_center()
        .rounded(px(8.))
        .cursor_pointer()
        .text_size(px(12.))
        .text_color(if on { t.text } else { t.muted })
        .when(on, |d| d.bg(t.selected))
        .hover(|s| s.bg(if on { t.selected } else { t.hover }).text_color(t.text))
        .child(label.into())
}

pub fn tip(text: String) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

struct Tip(String);
impl gpui::Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        div().px(px(8.)).py(px(4.)).rounded(px(8.)).bg(t.menu).text_size(px(11.5)).text_color(t.text).child(self.0.clone())
    }
}

/// A menu that opens under its button, held to the window.
pub fn popup<V: 'static>(id: &'static str, items: Vec<AnyElement>, close: impl Fn(&mut V) + 'static, cx: &mut Context<V>) -> AnyElement {
    let t = *Theme::get(cx);
    let list = div()
        .id(id)
        .w(px(220.))
        .max_h(px(420.))
        .overflow_y_scroll()
        .p(px(5.))
        .rounded(px(12.))
        .bg(t.menu)
        .occlude()
        .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
            close(this);
            cx.notify();
        }))
        .children(items);
    div()
        .absolute()
        .top(px(28.))
        .right_0()
        .child(gpui::deferred(gpui::anchored().anchor(gpui::Anchor::TopRight).snap_to_window_with_margin(px(8.)).child(appear(SharedString::from(format!("{id}-pop")), list, -4.))).priority(2))
        .into_any_element()
}

pub fn item<V: 'static>(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool, cx: &mut Context<V>, f: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static) -> AnyElement {
    menu_item(id, label, on, cx).on_click(cx.listener(move |this, _, w, cx| f(this, w, cx))).into_any_element()
}

/// Whether edits reached the disk, in one or two words.
fn status<P: Page>(page: &mut P, t: &Theme) -> Option<(String, Hsla)> {
    let s = page.shell();
    if s.state != State::Ready {
        None
    } else if let Some(why) = &s.read_only {
        // An empty reason means there was never anything to edit.
        (!why.is_empty()).then(|| (tr("Read only"), t.muted))
    } else if s.clash.is_some() || s.save_error.is_some() {
        Some((tr("Not saved"), t.danger))
    } else if s.dirty() {
        Some((tr("Saving"), t.muted))
    } else {
        None
    }
}

/// The name line, then the page's own tools, then the clash question.
pub fn frame<P: Page + gpui::EventEmitter<Ask>>(page: &mut P, tools: Vec<AnyElement>, body: AnyElement, cx: &mut Context<P>) -> Div {
    let t = *Theme::get(cx);
    let note = status(page, &t);
    let heading = page.heading(cx);
    let s = page.shell();
    let (name, path, reason) = (s.name(), s.path.clone(), s.read_only.clone());
    let attach = path.clone();
    let head = div()
        .h(px(HEAD))
        .flex_none()
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(2.))
        .child(
            div()
                .id("st-name")
                .flex_1()
                .min_w(px(40.))
                .flex()
                .items_baseline()
                .gap(px(7.))
                .pr(px(6.))
                .child(heading.unwrap_or_else(|| div().min_w_0().truncate().text_size(px(12.5)).text_color(t.text).child(name).into_any_element()))
                .children(note.map(|(s, c)| div().flex_none().text_size(px(11.5)).text_color(c).child(s)))
                .when_some(reason, |d, r| d.tooltip(tip(r))),
        )
        .children(tools)
        .child(tool("st-attach", "attach", false, cx).tooltip(tip(tr("Add to message"))).on_click(cx.listener(move |_, _, _, cx| cx.emit(Ask::Attach(attach.clone())))))
        .child(tool("st-out", "external", false, cx).tooltip(tip(tr("Open in another app"))).on_click(move |_, _, _| crate::media_viewer::open_external(&path)));
    let s = page.shell();
    let ask = match (s.clash, &s.save_error) {
        (Some(Clash::Changed), _) => Some((tr("This file changed on disk while you were editing"), true)),
        (Some(Clash::Deleted), _) => Some((tr("This file was moved or deleted"), false)),
        (None, Some(e)) => Some((crate::tf!("Could not save: {error}", error = e), false)),
        _ => None,
    };
    let (can_write, clash) = (s.editable(), s.clash.is_some());
    let bar = ask.map(|(text, theirs)| {
        div()
            .flex_none()
            .px(px(12.))
            .py(px(7.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .bg(t.code_bg)
            .child(div().flex_1().min_w(px(200.)).text_size(px(12.)).text_color(t.text).child(text))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(px(6.))
                    .when(theirs, |d| d.child(button("st-theirs", tr("Load the new version"), false, cx).h(px(26.)).text_size(px(12.)).on_click(cx.listener(|p, _, _, cx| file::reload(p, cx)))))
                    .when(can_write, |d| {
                        d.child(button("st-mine", if theirs { tr("Keep my version") } else { tr("Save again") }, true, cx).h(px(26.)).text_size(px(12.)).on_click(cx.listener(move |p, _, _, cx| file::save(p, clash, cx))))
                    }),
            )
    });
    let body = match &page.shell().state {
        State::Loading => div().flex_1().flex().items_center().justify_center().child(spinner("st-load", 14., t.muted)).into_any_element(),
        State::Failed(e) => div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .px(px(28.))
            .text_center()
            .child(div().text_size(px(13.)).text_color(t.text).child(tr("This file can't be shown")))
            .child(div().text_size(px(12.)).text_color(t.muted).child(e.clone()))
            .into_any_element(),
        State::Ready => body,
    };
    div().size_full().min_h_0().flex().flex_col().child(head).children(bar).child(body)
}
