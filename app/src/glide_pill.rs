//! Glide's small panel on systems without the native one. It floats at the top
//! of the screen and grows down when there is an answer or a question.

use gpui::{App, Bounds, Context, Entity, Focusable, FontWeight, MouseButton, Render, Subscription, Task, WeakEntity, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point, prelude::*, px, size};

use crate::app::VouyApp;
use crate::i18n::tr;
use crate::theme::Theme;
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::{button, icon, icon_button};

const WIDTH: f32 = 360.;
const BAR: f32 = 44.;

/// Whether Glide opens as this panel instead of a page in the window.
pub fn wanted() -> bool {
    cfg!(target_os = "windows")
}

pub struct GlidePill {
    app: WeakEntity<VouyApp>,
    input: Entity<TextInput>,
    height: f32,
    _subs: Vec<Subscription>,
}

impl GlidePill {
    fn send(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().trim().to_string();
        if !text.is_empty() {
            self.input.update(cx, |i, cx| i.clear(cx));
            let _ = self.app.update(cx, |app, cx| app.ask_glide(text, cx));
        }
    }
}

/// Lines a text takes in the panel, close enough to size the window.
fn lines(text: &str) -> usize {
    text.lines().map(|l| l.chars().map(|c| if c as u32 > 0x2E80 { 2 } else { 1 }).sum::<usize>().div_ceil(48).max(1)).sum::<usize>().clamp(1, 7)
}

pub fn open(app: Entity<VouyApp>, cx: &mut App) -> Option<Task<gpui::Result<WindowHandle<GlidePill>>>> {
    let screen = cx.primary_display()?.bounds();
    let at = point(screen.center().x - px(WIDTH / 2.), screen.origin.y + px(14.));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(at, size(px(WIDTH), px(BAR))))),
        titlebar: None,
        focus: true,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("uy.vo.app.glide".into()),
        ..Default::default()
    };
    Some(cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            let input = cx.new(|cx| TextInput::new("What should I do?", cx).translated());
            window.focus(&input.focus_handle(cx), cx);
            let subs = vec![
                cx.observe(&app, |_, _, cx| cx.notify()),
                cx.subscribe(&input, |this: &mut GlidePill, _, ev: &InputEvent, cx| match ev {
                    InputEvent::Submit(_) => this.send(cx),
                    _ => cx.notify(),
                }),
            ];
            GlidePill { app: app.downgrade(), input, height: BAR, _subs: subs }
        })
    }))
}

impl Render for GlidePill {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let Some(app) = self.app.upgrade() else { return div().into_any_element() };
        let (busy, asking, hint, said) = app.read(cx).glide_panel();
        let typed = !self.input.read(cx).is_empty();
        let want = if said.is_empty() { BAR } else { BAR + 14. + lines(&said) as f32 * 18. + if asking { 38. } else { 0. } };
        if (want - self.height).abs() > 0.5 {
            self.height = want;
            window.resize(size(px(WIDTH), px(want)));
        }
        let round = if busy || asking { "stop" } else if typed { "send" } else { "close" };
        let main = div()
            .id("glide-pill-main")
            .size(px(30.))
            .rounded_full()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .occlude()
            .bg(t.text)
            .hover(|s| s.opacity(0.88))
            .child(icon(round, if round == "stop" { 12. } else { 15. }, t.canvas))
            .on_click(cx.listener(|this, _, _, cx| {
                let Some(app) = this.app.upgrade() else { return };
                let (busy, asking, ..) = app.read(cx).glide_panel();
                if busy || asking {
                    app.update(cx, |app, cx| app.stop_glide(cx));
                } else if !this.input.read(cx).is_empty() {
                    this.send(cx);
                } else {
                    app.update(cx, |app, cx| app.close_glide_hud(cx));
                }
            }));
        let open_app = {
            let app = self.app.clone();
            icon_button("glide-pill-page", "window", 15., cx, move |_, _, cx| {
                let _ = app.update(cx, |app, cx| app.show_glide_page(cx));
            })
            .occlude()
        };
        div()
            .size_full()
            .rounded(px(BAR / 2.))
            .bg(t.menu)
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    let _ = this.app.update(cx, |app, cx| if app.glide_panel().0 { app.stop_glide(cx) } else { app.close_glide_hud(cx) });
                }
            }))
            .child(
                div()
                    .h(px(BAR))
                    .flex_none()
                    .pl(px(18.))
                    .pr(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(if busy || asking {
                        div().flex_1().min_w_0().truncate().text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(t.muted).child(hint).into_any_element()
                    } else {
                        div().flex_1().min_w_0().occlude().text_size(px(14.)).child(self.input.clone()).into_any_element()
                    })
                    .child(open_app)
                    .child(main),
            )
            .when(!said.is_empty(), |d| d.child(div().px(px(18.)).max_h(px(126.)).overflow_hidden().text_size(px(13.)).line_height(px(18.)).text_color(t.text).child(said)))
            .when(asking, |d| {
                d.child(div().px(px(12.)).pt(px(6.)).flex().justify_end().child(button("glide-pill-yes", tr("Continue"), true, cx).occlude().on_click(cx.listener(|this, _, _, cx| {
                    let _ = this.app.update(cx, |app, cx| app.answer_glide(true, cx));
                }))))
            })
            .into_any_element()
    }
}
