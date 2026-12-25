//! Glide's small panel on Windows and Linux. It floats at the top of the screen
//! as one row, and grows down into a compact chat. The macOS one is native, in
//! `apple/glide_hud.swift`, and looks the same.

use gpui::{
    App, Bounds, Context, Corners, Entity, Focusable, FontWeight, MouseButton, Render, ScrollHandle, Subscription, Task, WeakEntity, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point, prelude::*,
    px, size,
};

use crate::app::VouyApp;
use crate::i18n::tr;
use crate::theme::Theme;
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::{appear, button, icon, icon_button, menu_item};
use crate::view_glide::plain;

const WIDTH: f32 = 372.;
const BAR: f32 = 46.;
/// The most the chat grows before it scrolls.
const CHAT: f32 = 300.;
const TITLE: &str = "Vouy Glide";

#[derive(Clone, Copy, PartialEq)]
enum Menu {
    Closed,
    Main,
    Models,
}

pub struct GlidePill {
    app: WeakEntity<VouyApp>,
    input: Entity<TextInput>,
    menu: Menu,
    folded: bool,
    height: f32,
    /// The height the text below the row really takes.
    inside: f32,
    turns: usize,
    round: f32,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl GlidePill {
    fn send(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().trim().to_string();
        if !text.is_empty() {
            self.input.update(cx, |i, cx| i.clear(cx));
            self.tell(cx, move |app, cx| app.ask_glide(text, cx));
        }
    }

    fn tell(&self, cx: &mut Context<Self>, what: impl FnOnce(&mut VouyApp, &mut Context<VouyApp>)) {
        let _ = self.app.update(cx, what);
    }

    fn row(&self, id: &'static str, label: &str, on: bool, cx: &mut Context<Self>, act: impl Fn(&mut Self, &mut Context<Self>) + 'static) -> impl IntoElement {
        menu_item(id, tr(label), on, cx).occlude().on_click(cx.listener(move |this, _, _, cx| {
            this.menu = Menu::Closed;
            act(this, cx);
            cx.notify();
        }))
    }

    fn menu(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(app) = self.app.upgrade() else { return div().into_any_element() };
        let list = div().px(px(8.)).pb(px(8.)).flex().flex_col();
        if self.menu == Menu::Models {
            let (models, active) = app.read(cx).glide_models();
            let rows = models.into_iter().enumerate().map(|(i, (id, name))| {
                menu_item(("glide-pill-model", i), name, id == active, cx).occlude().on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = Menu::Closed;
                    let id = id.clone();
                    this.tell(cx, move |app, cx| app.pick_glide_model(id, cx));
                }))
            });
            return list.children(rows.collect::<Vec<_>>()).into_any_element();
        }
        let (some, thinking) = (!app.read(cx).glide.turns.is_empty(), app.read(cx).glide.thinking_mode);
        list.when(some, |d| {
            d.child(self.row("glide-pill-new", "New chat", false, cx, |this, cx| this.tell(cx, |app, cx| app.new_glide_chat(cx))))
                .child(self.row("glide-pill-fold", if self.folded { "Show chat" } else { "Hide chat" }, false, cx, |this, _| this.folded = !this.folded))
        })
        .child(self.row("glide-pill-models", "Model", false, cx, |this, _| this.menu = Menu::Models))
        .child(self.row("glide-pill-think", "Thinking", thinking, cx, |this, cx| {
            this.tell(cx, |app, cx| {
                app.glide.thinking_mode = !app.glide.thinking_mode;
                cx.notify();
            })
        }))
        .child(self.row("glide-pill-page", "Open in Vouy", false, cx, |this, cx| this.tell(cx, |app, cx| app.show_glide_page(cx))))
        .child(self.row("glide-pill-close", "Close", false, cx, |this, cx| this.tell(cx, |app, cx| app.close_glide_hud(cx))))
        .into_any_element()
    }
}

fn options(kind: WindowKind, cx: &App) -> Option<WindowOptions> {
    let screen = cx.primary_display()?.bounds();
    let at = point(screen.center().x - px(WIDTH / 2.), screen.origin.y + px(12.));
    Some(WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(at, size(px(WIDTH), px(BAR))))),
        titlebar: None,
        focus: true,
        show: true,
        kind,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(gpui::WindowDecorations::Client),
        app_id: Some("uy.vo.app.glide".into()),
        ..Default::default()
    })
}

/// The kinds of window to try, best first. A Wayland desktop only lets a layer
/// float over other windows, and some have no layers at all.
fn kinds() -> Vec<WindowKind> {
    let mut kinds = Vec::new();
    #[cfg(target_os = "linux")]
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty()) {
        use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
        kinds.push(WindowKind::LayerShell(LayerShellOptions {
            namespace: "vouy-glide".into(),
            layer: Layer::Overlay,
            anchor: Anchor::TOP,
            margin: Some((px(12.), px(0.), px(0.), px(0.))),
            keyboard_interactivity: KeyboardInteractivity::OnDemand,
            ..Default::default()
        }));
    }
    kinds.push(WindowKind::PopUp);
    kinds
}

pub fn open(app: Entity<VouyApp>, cx: &mut App) -> Task<Option<gpui::AnyWindowHandle>> {
    cx.spawn(async move |cx| {
        for kind in kinds() {
            let app = app.clone();
            let opening = cx.update(|cx| Some(cx.open_window(options(kind, cx)?, move |window, cx| build(app, window, cx))));
            if let Some(opening) = opening
                && let Ok(window) = opening.await
            {
                let window: WindowHandle<GlidePill> = window;
                return Some(window.into());
            }
        }
        None
    })
}

fn build(app: Entity<VouyApp>, window: &mut Window, cx: &mut App) -> Entity<GlidePill> {
    window.set_window_title(TITLE);
    let round = shape(window);
    window.set_client_corner_radii(Corners::all(px(round)));
    cx.new(|cx| {
        let input = cx.new(|cx| TextInput::new("What should I do?", cx).translated());
        window.focus(&input.focus_handle(cx), cx);
        // An X11 pop-up only gets the keyboard when it asks for it, once it is there.
        #[cfg(target_os = "linux")]
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(60)).await;
            take_keys();
        })
        .detach();
        let subs = vec![
            cx.observe(&app, |_, _, cx| cx.notify()),
            cx.subscribe(&input, |this: &mut GlidePill, _, ev: &InputEvent, cx| match ev {
                InputEvent::Submit(_) => this.send(cx),
                _ => cx.notify(),
            }),
        ];
        GlidePill { app: app.downgrade(), input, menu: Menu::Closed, folded: false, height: BAR, inside: 0., turns: 0, round, scroll: ScrollHandle::new(), _subs: subs }
    })
}

#[cfg(target_os = "linux")]
fn take_keys() {
    std::thread::spawn(|| crate::desktop::call(serde_json::json!({"title": TITLE}), "focus_own"));
}

fn shape(window: &mut Window) -> f32 {
    window.set_background_appearance(WindowBackgroundAppearance::Transparent);
    BAR / 2.
}

/// Four bars that follow the voice.
fn wave(level: f32, on: bool, busy: bool, t: &Theme) -> impl IntoElement {
    let loud = (level * 2.4).clamp(0., 1.);
    let rest = [5., 10., 7., 4.];
    div().size(px(30.)).flex().items_center().justify_center().gap(px(2.)).children([0.6, 1., 0.85, 0.5].into_iter().enumerate().map(move |(i, share)| {
        let tall = if busy { 7. } else if on { 4.5 + 11.5 * loud * share } else { rest[i] };
        div().w(px(2.5)).h(px(tall)).rounded_full()
    }).map({
        let color = if on || busy { t.text } else { t.muted };
        move |bar| bar.bg(color)
    }))
}

impl Render for GlidePill {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let Some(app) = self.app.upgrade() else { return div().into_any_element() };
        let panel = app.read(cx).glide_panel();
        let turns: Vec<(bool, String)> = {
            let all = &app.read(cx).glide.turns;
            if all.len() > self.turns {
                self.folded = false;
                self.scroll.scroll_to_bottom();
            }
            self.turns = all.len();
            all[all.len().saturating_sub(30)..].iter().map(|turn| (turn.user, plain(&turn.text))).collect()
        };
        let typed = !self.input.read(cx).is_empty();
        let chat = !turns.is_empty() && !self.folded && self.menu == Menu::Closed;
        let below = chat || !panel.note.is_empty() || self.menu != Menu::Closed;

        let want = if below { BAR + self.inside.min(CHAT) } else { BAR };
        if (want - self.height).abs() > 0.5 {
            self.height = want;
            window.resize(size(px(WIDTH), px(want)));
        }

        let round = if typed { "arrow-up" } else if panel.busy || panel.asking { "stop" } else { "close" };
        let quiet = round == "close";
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
            .bg(if quiet { t.hover } else { t.text })
            .hover(|s| s.opacity(0.88))
            .child(icon(round, if round == "stop" { 12. } else { 15. }, if quiet { t.text } else { t.canvas }))
            .on_click(cx.listener(move |this, _, _, cx| match round {
                "arrow-up" => this.send(cx),
                "stop" => this.tell(cx, |app, cx| app.stop_glide_run(cx)),
                _ => this.tell(cx, |app, cx| app.close_glide_hud(cx)),
            }));
        let this = cx.weak_entity();
        let more = icon_button("glide-pill-more", "more", 16., cx, move |_, _, cx| {
            let _ = this.update(cx, |this, cx| {
                this.menu = if this.menu == Menu::Closed { Menu::Main } else { Menu::Closed };
                cx.notify();
            });
        })
        .occlude();
        let voice = div()
            .id("glide-pill-voice")
            .flex_none()
            .cursor_pointer()
            .occlude()
            .rounded(px(9.))
            .hover(|s| s.bg(t.hover))
            .child(wave(panel.level, panel.listening, panel.busy, &t))
            .on_click(cx.listener(|this, _, _, cx| this.tell(cx, |app, cx| app.switch_glide_voice(cx))));

        // What is heard or done covers the empty field. Typing always wins.
        let line = if panel.heard.is_empty() { panel.hint.clone() } else { panel.heard.clone() };
        let over = !typed && (panel.busy || panel.speaking || panel.listening || !panel.heard.is_empty());
        let field = div()
            .relative()
            .flex_1()
            .min_w_0()
            .occlude()
            .text_size(px(14.))
            .child(div().when(over, |d| d.opacity(0.)).child(self.input.clone()))
            .when(over, |d| {
                d.child(div().absolute().inset_0().flex().items_center().child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).text_color(if panel.heard.is_empty() { t.muted } else { t.text }).child(line)))
            });
        #[cfg(target_os = "linux")]
        let field = field.on_mouse_down(MouseButton::Left, |_, _, _| take_keys());

        let bubbles = turns.into_iter().map(|(user, text)| {
            if user {
                div().w_full().flex().justify_end().child(div().max_w(px(WIDTH - 90.)).px(px(11.)).py(px(6.)).rounded(px(14.)).bg(t.bubble).child(text))
            } else {
                div().w_full().px(px(4.)).child(text)
            }
        });
        let body = if self.menu != Menu::Closed {
            self.menu(cx)
        } else {
            div()
                .px(px(14.))
                .pb(px(12.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .text_size(px(13.))
                .line_height(px(18.))
                .text_color(t.text)
                .when(chat, |d| d.children(bubbles))
                .when(!panel.note.is_empty(), |d| d.child(div().px(px(4.)).child(panel.note.clone())))
                .when(!panel.button.is_empty(), |d| {
                    d.child(div().flex().justify_end().child(button("glide-pill-yes", panel.button.clone(), true, cx).occlude().on_click(cx.listener(|this, _, _, cx| this.tell(cx, |app, cx| app.press_glide_button(cx))))))
                })
                .into_any_element()
        };
        let mut fill = t.menu;
        fill.a = 1.0;
        let me = cx.weak_entity();
        div()
            .size_full()
            .rounded(px(self.round))
            .bg(fill)
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                if ev.keystroke.key != "escape" {
                    return;
                }
                if this.menu != Menu::Closed {
                    this.menu = Menu::Closed;
                    cx.notify();
                } else if !this.input.read(cx).is_empty() {
                    this.input.update(cx, |i, cx| i.clear(cx));
                } else {
                    this.tell(cx, |app, cx| {
                        let now = app.glide_panel();
                        if now.busy || now.asking { app.stop_glide_run(cx) } else { app.close_glide_hud(cx) }
                    });
                }
            }))
            .child(div().h(px(BAR)).flex_none().px(px(8.)).flex().items_center().gap(px(6.)).child(voice).child(field).child(more).child(main))
            .when(below, |d| {
                d.child(
                    div().id("glide-pill-chat").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).child(
                        div()
                            .on_children_prepainted(move |bounds, _, cx| {
                                let tall = bounds.first().map_or(0., |b| f32::from(b.size.height));
                                let _ = me.update(cx, |this, cx| {
                                    if (this.inside - tall).abs() > 0.5 {
                                        this.inside = tall;
                                        this.scroll.scroll_to_bottom();
                                        cx.notify();
                                    }
                                });
                            })
                            .child(appear(if self.menu == Menu::Closed { "glide-pill-body" } else { "glide-pill-menu" }, div().child(body), 4.)),
                    ),
                )
            })
            .into_any_element()
    }
}
