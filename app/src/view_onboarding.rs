use std::time::{Duration, Instant};

use gpui::{Animation, AnimationExt, AnyElement, Context, FontWeight, Hsla, IntoElement, ParentElement, SharedString, Styled, Window, div, prelude::*, px, Focusable};

use crate::app::VouyApp;
use crate::config::{self, Provider};
use crate::i18n::{self, tr};
use crate::sprite::sprite;
use crate::theme::Theme;
use crate::ui::{button, field, icon, mark, spinner, toggle};

const CONNECT: usize = 1;
const LOOK: usize = 2;
const PROFILE: usize = 3;
const LAST: usize = 4;
/// Where characters stand, as a share of the window's height, and where their
/// feet and their hair are inside a frame.
const GROUND: f32 = 0.83;
const FEET: f32 = 0.85;
const ROLES: [(&str, &str, &str); 4] = [
    ("developer", "Software developer", "Code, bugs, builds"),
    ("designer", "Product designer", "Screens and motion"),
    ("founder", "Founder or indie maker", "Idea to launch"),
    ("researcher", "Student or researcher", "Sources and answers"),
];

enum How {
    Cli(&'static str),
    Account(Box<Provider>),
    Key(&'static str),
    Local(&'static str),
}

struct Choice {
    name: String,
    label: String,
    model: String,
    connected: bool,
    how: How,
}

fn rise<E: Styled + IntoElement + 'static>(id: impl Into<SharedString>, el: E, delay: f32) -> impl IntoElement {
    let delay = delay.min(0.18);
    let total = 260. + delay * 1000.;
    let start = delay * 1000. / total;
    el.with_animation(id.into(), Animation::new(Duration::from_millis(total as u64)), move |d, p| {
        let q = ((p - start) / (1. - start)).clamp(0., 1.);
        let e = 1. - (1. - q).powi(4);
        if config::reduced_motion_enabled() { d } else { d.opacity(e).relative().top(px((1. - e) * 8.)) }
    })
}

/// A provider's logo on its own: one ink, no tile behind it.
fn logo(name: &str, model: &str, size: f32, ink: Hsla) -> gpui::Svg {
    let path = crate::brand::provider_icon(name, model).map(crate::brand::icon_path).unwrap_or_else(|| "cube".into());
    icon(&path, size, ink)
}

/// Rough width of a headline in letters. Chinese, Japanese and Korean ones are twice as wide.
fn width(s: &str) -> f32 {
    s.chars().map(|c| if c as u32 > 0x2e80 { 1.8 } else { 1. }).sum()
}

/// Splits a headline where its two lines come out most even.
fn two_lines(s: &str) -> Vec<String> {
    let cut = s.match_indices(' ').map(|(i, _)| i).min_by_key(|i| width(&s[..*i]).max(width(&s[i + 1..])) as u32);
    match cut {
        Some(i) => vec![s[..i].to_string(), s[i + 1..].to_string()],
        None => vec![s.to_string()],
    }
}

/// Fades a full-window layer in without moving what is placed inside it.
fn layer(id: String, inner: gpui::Div, delay: f32) -> gpui::Div {
    div().absolute().inset_0().child(rise(id, div().size_full().child(inner), delay))
}

/// Text that sits straight on the landscape.
fn ink(t: &Theme) -> Hsla {
    if t.is_dark() { gpui::white() } else { t.text }
}

/// A character standing on the ground, centred on `x`.
fn standing(key: impl Into<SharedString>, clip: impl Into<SharedString>, x: f32, ground: f32, size: f32, still: bool) -> gpui::Div {
    let s = sprite(key, clip, size);
    div().absolute().left(px(x - size / 2.)).top(px(ground - size * FEET)).child(if still { s.still() } else { s })
}

fn wide_button(id: &'static str, glyph: &str, label: String, primary: bool, cx: &gpui::App) -> gpui::Stateful<gpui::Div> {
    let t = *Theme::get(cx);
    let ink = if primary { t.on_accent } else { t.text };
    button(id, label, primary, cx).h(px(42.)).px(px(20.)).gap(px(9.)).text_size(px(14.5)).child(icon(glyph, 16., ink))
}

/// The crew member that stands for each kind of work.
fn role_look(role: &str) -> &'static str {
    match role {
        "developer" => "maker",
        "designer" => "writer",
        "founder" => "keeper",
        "researcher" => "critic",
        _ => "",
    }
}

fn saved_role() -> String {
    crate::db::pref("profile_role").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

impl VouyApp {
    fn finish_onboarding(&mut self, cx: &mut Context<Self>) {
        let _ = config::set_onboarded();
        self.onboarding = None;
        self.reset_draft(cx);
        cx.notify();
    }

    fn onboarding_step(&mut self, step: usize, cx: &mut Context<Self>) {
        self.onboarding = Some(step.min(LAST));
        self.onboarding_at = Instant::now();
        self.prefs.key_for = None;
        self.prefs.status = None;
        self.reload_providers();
        if step == CONNECT {
            self.refresh_cli_status(cx);
        }
        cx.notify();
    }

    fn progress(&self, step: usize, cx: &mut Context<Self>) -> AnyElement {
        let on = ink(Theme::get(cx));
        div()
            .flex()
            .items_center()
            .children([CONNECT, LOOK, PROFILE].map(|n| {
                div()
                    .id(("ob-rail", n))
                    .px(px(3.))
                    .py(px(12.))
                    .cursor_pointer()
                    .child(div().w(px(if n == step { 44. } else { 22. })).h(px(5.)).rounded_full().bg(on.opacity(if n <= step { 1. } else { 0.28 })))
                    .on_click(cx.listener(move |this, _, _, cx| this.onboarding_step(n, cx)))
            }))
            .into_any_element()
    }

    fn connect_choices(&self) -> Vec<Choice> {
        let known = |name: &str| self.prefs.providers.iter().find(|p| p.name == name).cloned();
        let mut out = vec![];
        for (binary, name, label) in [("claude", crate::cli_bridge::CLAUDE_PROVIDER, "Claude Code"), ("agy", crate::cli_bridge::AGY_PROVIDER, "Antigravity"), ("opencode", crate::cli_bridge::OPENCODE_PROVIDER, "OpenCode")] {
            let connected = known(name).is_some();
            if connected || self.prefs.cli_status.get(binary).is_some_and(|s| s.0) {
                out.push(Choice { name: name.into(), label: label.into(), model: String::new(), connected, how: How::Cli(binary) });
            }
        }
        for name in ["codex", "grok", "copilot", "openrouter", "anthropic", "gemini", "deepseek", "mistral", "groq", "cohere", "ollama-local", "lmstudio"] {
            let preset = config::PRESETS.iter().position(|p| p.name == name);
            let label = preset.map(|i| config::PRESETS[i].label.split(" (").next().unwrap_or_default().to_string());
            let model = preset.map(|i| config::PRESETS[i].model.to_string()).unwrap_or_default();
            let found = known(name);
            let connected = found.as_ref().is_some_and(|p| p.connected);
            let how = match (&found, preset) {
                (Some(p), _) if p.builtin || p.oauth => How::Account(Box::new(p.clone())),
                (_, Some(i)) if crate::oauth::supports(name) => How::Account(Box::new(config::oauth_placeholder(i))),
                (_, Some(i)) if config::PRESETS[i].key => How::Key(config::PRESETS[i].name),
                (_, Some(i)) => How::Local(config::PRESETS[i].name),
                _ => continue,
            };
            let label = label.or_else(|| found.map(|p| p.label)).unwrap_or_else(|| name.into());
            out.push(Choice { name: name.into(), label, model, connected, how });
        }
        out
    }

    fn connect_choice(&mut self, how: &How, window: &mut Window, cx: &mut Context<Self>) {
        self.prefs.status = None;
        self.prefs.key_for = None;
        match how {
            How::Cli(binary) => self.connect_cli_provider(binary, cx),
            How::Account(p) => self.sign_in(p, cx),
            How::Key(name) | How::Local(name) => {
                let exists = self.prefs.providers.iter().any(|p| p.name == *name);
                if !exists && let Err(e) = config::add_preset(name) {
                    self.prefs.status = Some((false, e));
                    cx.notify();
                    return;
                }
                if matches!(how, How::Key(_)) {
                    self.prefs.key_for = Some(name.to_string());
                    self.prefs.key.update(cx, |i, cx| i.clear(cx));
                    window.focus(&self.prefs.key.focus_handle(cx), cx);
                }
                self.reload_providers();
                cx.notify();
            }
        }
    }

    fn connect_step(&self, columns: u16, roomy: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let on = ink(&t);
        let mut grid = div().w_full().grid().grid_cols(columns).gap(px(4.));
        let mut editor = None;
        for c in self.connect_choices() {
            let busy = self.prefs.signing_in.as_deref() == Some(c.name.as_str());
            let editing = !c.connected && self.prefs.key_for.as_deref() == Some(c.name.as_str());
            let connected = c.connected;
            let action = match (&c.how, connected) {
                (_, true) => tr("Connected"),
                (How::Cli(_), _) => tr("Use this computer's sign-in"),
                (How::Account(_), _) => tr("Connect"),
                (How::Key(_), _) => tr("Paste an API key"),
                (How::Local(_), _) => tr("Runs on this computer"),
            };
            if editing {
                editor = Some(c.label.clone());
            }
            let how = c.how;
            grid = grid.child(
                div()
                    .id(SharedString::from(format!("ob-p-{}", c.name)))
                    .min_w_0()
                    .h(px(if roomy { 88. } else { 70. }))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .rounded(px(20.))
                    .when(connected || editing, |d| d.bg(on.opacity(0.16)))
                    .when(!connected && !busy && !editing, |d| {
                        d.cursor_pointer().hover(|s| s.bg(on.opacity(0.10))).on_click(cx.listener(move |this, _, window, cx| this.connect_choice(&how, window, cx)))
                    })
                    .child(if busy { spinner("ob-busy", 30., on) .into_any_element() } else { logo(&c.name, &c.model, if roomy { 38. } else { 32. }, on).into_any_element() })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(div().truncate().text_size(px(if roomy { 16.5 } else { 15. })).font_weight(FontWeight::SEMIBOLD).text_color(on).child(c.label))
                            .child(div().truncate().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(on.opacity(0.74)).child(action)),
                    ),
            );
        }
        let note = self.prefs.status.clone().or_else(|| self.engine_error.clone().map(|e| (false, e)));
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.))
            .children(note.map(|(ok, msg)| {
                div().px(px(14.)).py(px(10.)).flex().items_center().gap(px(9.)).rounded(px(16.)).bg(t.menu).text_size(px(13.5)).line_height(px(19.)).text_color(if ok { t.text } else { t.danger })
                    .child(icon(if ok { "info" } else { "alert" }, 16., if ok { t.soft } else { t.danger }))
                    .child(div().flex_1().min_w_0().child(tr(&msg)))
            }))
            .children(editor.map(|label| {
                div()
                    .p(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .rounded(px(22.))
                    .bg(t.menu)
                    .child(div().px(px(2.)).text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(crate::tf!("API key for {name}", name = label)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(field(&self.prefs.key, cx).flex_1().min_w_0())
                            .child(button("ob-key-save", tr("Save"), true, cx).h(px(36.)).on_click(cx.listener(|this, _, _, cx| this.save_key(cx))))
                            .child(button("ob-key-cancel", tr("Cancel"), false, cx).h(px(36.)).on_click(cx.listener(|this, _, _, cx| {
                                this.prefs.key_for = None;
                                this.prefs.key.update(cx, |i, cx| i.clear(cx));
                                cx.notify();
                            }))),
                    )
            }))
            .child(div().mx(px(-14.)).child(grid))
            .into_any_element()
    }

    /// Picking a theme repaints the whole window.
    fn look_step(&self, columns: u16, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let on = ink(&t);
        let current = Theme::pref();
        // A tiny copy of the app: sidebar, two lines of text and the composer.
        let view = |bg: u32, text: u32, accent: u32| {
            let line = |w: f32, a: f32| div().w(gpui::relative(w)).h(px(5.)).rounded_full().bg(Hsla::from(gpui::rgb(text)).opacity(a));
            div()
                .flex_1()
                .h_full()
                .bg(gpui::rgb(bg))
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(line(0.55, 0.9))
                .child(line(0.36, 0.45))
                .child(div().flex_1())
                .child(div().w_full().h(px(16.)).pr(px(4.)).flex().items_center().justify_end().rounded_full().bg(Hsla::from(gpui::rgb(text)).opacity(0.10)).child(div().size(px(9.)).rounded_full().bg(gpui::rgb(accent))))
        };
        let card = |key: &'static str, label: String, view: gpui::Div| {
            let picked = current == key;
            div()
                .id(SharedString::from(format!("ob-th-{key}")))
                .min_w_0()
                .p(px(4.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .rounded(px(20.))
                .cursor_pointer()
                .when(picked, |d| d.bg(on.opacity(0.22)))
                .when(!picked, |d| d.hover(|s| s.bg(on.opacity(0.12))))
                .child(view.rounded(px(16.)).h(px(74.)).flex_none().w_full())
                .child(div().pb(px(4.)).text_center().truncate().text_size(px(13.)).font_weight(if picked { FontWeight::BOLD } else { FontWeight::MEDIUM }).text_color(on.opacity(if picked { 1. } else { 0.82 })).child(label))
                .on_click(cx.listener(move |_, _, _, cx| Theme::apply(key, cx)))
        };
        let mut themes = div().w_full().grid().grid_cols(columns).gap(px(4.));
        for p in crate::theme::PRESETS.iter() {
            themes = themes.child(card(p.key, tr(p.label), view(p.bg, p.text, p.accent)));
        }
        let pair = div().flex().gap(px(3.)).child(view(0xffffff, 0x111111, 0x111111).rounded_l(px(16.))).child(view(0x111111, 0xf2f2f2, 0xf2f2f2).rounded_r(px(16.)));
        themes = themes.child(card("system", tr("System"), pair));

        let active = config::language().unwrap_or_else(|| i18n::code().into());
        let name = i18n::LANGS.iter().find(|(c, _)| *c == active).map_or("English", |(_, n)| *n);
        let open = self.setup_langs;
        let chip = |id: String, label: String, picked: bool| {
            div()
                .id(SharedString::from(id))
                .h(px(34.))
                .px(px(14.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded_full()
                .cursor_pointer()
                .bg(on.opacity(if picked { 0.24 } else { 0.10 }))
                .hover(|s| s.bg(on.opacity(0.20)))
                .text_size(px(13.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(on)
                .child(label)
        };
        let mut langs = div().w_full().flex().flex_wrap().gap(px(6.)).child(
            chip("ob-lang".into(), format!("{}: {name}", tr("Language")), false)
                .child(icon(if open { "chevron-left" } else { "chevron-right" }, 12., on))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.setup_langs = !this.setup_langs;
                    cx.notify();
                })),
        );
        if open {
            for (code, label) in i18n::LANGS.iter() {
                let code: &'static str = code;
                langs = langs.child(chip(format!("ob-l-{code}"), label.to_string(), active == code).on_click(cx.listener(move |this, _, _, cx| {
                    this.setup_langs = false;
                    this.set_language(Some(code), cx);
                })));
            }
        }
        div().w_full().flex().flex_col().gap(px(14.)).child(div().mx(px(-6.)).child(themes)).child(langs).into_any_element()
    }

    /// The four characters stand in a row. Click one to be it.
    fn role_row(&self, w: f32, h: f32, cx: &mut Context<Self>) -> AnyElement {
        let on = ink(Theme::get(cx));
        let role = saved_role();
        let col = (w * 0.94 / 4.).min(330.);
        let left = (w - col * 4.) / 2.;
        let ground = h * 0.735;
        let mut row = div().absolute().inset_0();
        for (i, (key, title, sub)) in ROLES.into_iter().enumerate() {
            let picked = role == key;
            let size = (col * 1.12).min(h * 0.50) * if picked { 1.12 } else { 0.94 };
            let look = role_look(key);
            row = row.child(
                div()
                    .id(SharedString::from(format!("ob-role-{key}")))
                    .absolute()
                    .left(px(left + col * i as f32))
                    .top(px(ground - size * 0.66))
                    .w(px(col))
                    .h(px(size * 0.66 + 74.))
                    .cursor_pointer()
                    .child(standing(format!("ob-face-{key}"), format!("{look}-{}", if picked { "work" } else { "idle" }), col / 2., size * 0.66, size, !picked))
                    .child(
                        div().absolute().bottom_0().left_0().right_0().flex().justify_center().child(
                            div()
                                .max_w_full()
                                .px(px(16.))
                                .py(px(8.))
                                .flex()
                                .flex_col()
                                .items_center()
                                .rounded(px(20.))
                                .when(picked, |d| d.bg(on))
                                .child(div().max_w_full().truncate().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).text_color(if picked { Theme::get(cx).canvas.alpha(1.) } else { on }).child(tr(title)))
                                .child(div().max_w_full().truncate().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(if picked { Theme::get(cx).canvas.alpha(0.78) } else { on.opacity(0.76) }).child(tr(sub))),
                        ),
                    )
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let _ = crate::db::set_pref("profile_role", serde_json::json!(key));
                        let _ = crate::memory::upsert_role(title);
                        cx.notify();
                    })),
            );
        }
        row.into_any_element()
    }

    fn notify_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = ink(Theme::get(cx));
        let notify = config::notifications();
        div()
            .id("ob-notify")
            .flex()
            .items_center()
            .gap(px(12.))
            .cursor_pointer()
            .child(toggle("ob-notify-t", notify, cx))
            .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(on).child(tr("A quiet ping when a task is done")))
            .on_click(cx.listener(move |_, _, _, cx| {
                let _ = config::set_notifications(!notify);
                cx.notify();
            }))
            .into_any_element()
    }

    /// A small copy of the app in the picked theme, with Vouy looking over it.
    fn preview_card(&self, mw: f32, mh: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let bar = |w: f32, c: Hsla| div().w(px(w)).h(px(7.)).rounded_full().bg(c);
        let nav = |g: &str, w: f32| div().h(px(24.)).flex().items_center().gap(px(8.)).child(icon(g, 14., t.soft)).child(bar(w, t.line_strong));
        div()
            .w(px(mw))
            .h(px(mh))
            .flex()
            .rounded(px(20.))
            .overflow_hidden()
            .bg(t.canvas.alpha(1.))
            .child(
                div()
                    .w(px(mw * 0.30))
                    .h_full()
                    .flex_none()
                    .rounded_l(px(20.))
                    .bg(t.sidebar.alpha(1.))
                    .p(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(div().pb(px(10.)).child(mark(30., t.text)))
                    .child(nav("compose", mw * 0.10))
                    .child(nav("search", mw * 0.08))
                    .child(nav("tides", mw * 0.09))
                    .child(nav("crew", mw * 0.07)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .child(div().flex().justify_end().child(div().px(px(12.)).py(px(8.)).rounded(px(14.)).bg(t.bubble).text_size(px(12.)).text_color(t.text).child(tr("Make the button feel alive"))))
                    .child(div().pt(px(4.)).flex().items_center().gap(px(8.)).child(icon("file-edit", 14., t.muted)).child(bar(mw * 0.22, t.line_strong)))
                    .child(div().flex().items_center().gap(px(8.)).child(icon("terminal", 14., t.muted)).child(bar(mw * 0.30, t.line_strong)))
                    .child(bar(mw * 0.52, t.selected))
                    .child(div().flex_1())
                    .child(
                        div()
                            .h(px(44.))
                            .pl(px(14.))
                            .pr(px(8.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .rounded(px(16.))
                            .bg(t.composer)
                            .child(bar(70., t.line_strong))
                            .child(div().size(px(28.)).flex().items_center().justify_center().rounded_full().bg(t.accent).child(icon("arrow-up", 14., t.on_accent))),
                    ),
            )
            .into_any_element()
    }

    fn setup_page(&mut self, step: usize, w: f32, h: f32, cx: &mut Context<Self>) -> AnyElement {
        let on = ink(Theme::get(cx));
        let (title, hint) = match step {
            CONNECT => (tr("Pick your model"), tr("Connect a provider or local model. You can skip and add one later.")),
            LOOK => (tr("Make it look right"), tr("Click a theme to try it on.")),
            _ => (tr("What do you make?"), tr("Saved only on this computer.")),
        };
        let connected = self.prefs.providers.iter().any(|p| p.connected);
        let skip = step == CONNECT && !connected;
        let next = if skip { tr("Skip for now") } else { tr("Continue") };
        let staged = w >= 1000.;
        let edge = (w * 0.055).clamp(32., 90.);
        let form = if staged { w * 0.56 - edge } else { w - edge * 2. };
        let content = match step {
            CONNECT => Some(self.connect_step(if form > 560. { 3 } else { 2 }, h > 700., cx)),
            LOOK => Some(self.look_step(4, cx)),
            _ => None,
        };
        let size = (w * 0.046).clamp(36., 62.);
        let ground = h * GROUND;
        let (sx, sw) = (w * 0.79, w * 0.38);
        let stage = match step {
            CONNECT if staged => {
                let s = (sw * 1.12).min(h * 0.68);
                Some(standing("ob-buddy", if connected { "vouy-happy" } else { "vouy-idle" }, sx, ground, s, false).into_any_element())
            }
            LOOK if staged => {
                let (mw, mh) = (sw * 0.92, (h * 0.40).min(sw * 0.72));
                let s = mh * 0.86;
                Some(
                    div()
                        .absolute()
                        .inset_0()
                        .child(standing("ob-buddy", "vouy-idle", sx, ground - mh + s * 0.14, s, false))
                        .child(div().absolute().left(px(sx - mw / 2.)).top(px(ground - mh)).child(self.preview_card(mw, mh, cx)))
                        .into_any_element(),
                )
            }
            PROFILE => Some(self.role_row(w, h, cx)),
            _ => None,
        };
        let backdrop = self.render_dither_backdrop(w, h, (px(0.), px(0.)), cx);
        let page = Theme::get(cx).canvas.alpha(1.);
        div()
            .relative()
            .size_full()
            .bg(page)
            .child(backdrop)
            // Calms the letters where the text sits.
            .child(div().absolute().left_0().top_0().bottom_0().w(px(if staged { w * 0.72 } else { w })).bg(gpui::linear_gradient(90., gpui::linear_color_stop(page.opacity(0.74), if staged { 0.45 } else { 0.8 }), gpui::linear_color_stop(page.opacity(if staged { 0. } else { 0.6 }), 1.))))
            .children(stage.map(|s| layer(format!("ob-st-{step}"), div().absolute().inset_0().child(s), 0.05)))
            .child(
                div()
                    .absolute()
                    .top(px(60.))
                    .left(px(edge))
                    .w(px(form))
                    .when(step != PROFILE, |d| d.bottom(px(84.)))
                    .flex()
                    .flex_col()
                    .child(rise(
                        format!("ob-q-{step}"),
                        div()
                            .flex_none()
                            .pb(px(20.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(div().text_size(px(size)).line_height(px(size * 1.16)).child(crate::view_chat::greeting_type(title, on)))
                            .child(div().text_size(px(16.)).line_height(px(23.)).font_weight(FontWeight::MEDIUM).text_color(on.opacity(0.84)).child(hint))
                            .when(step == PROFILE, |d| d.child(div().pt(px(14.)).child(self.notify_row(cx)))),
                        0.,
                    ))
                    .children(content.map(|c| {
                        div().id(("ob-scroll", step)).flex_1().min_h_0().overflow_y_scroll().mx(px(-16.)).px(px(16.)).child(rise(format!("ob-c-{step}"), div().child(c), 0.04))
                    })),
            )
            .child(
                div()
                    .absolute()
                    .left(px(edge))
                    .right(px(edge))
                    .bottom(px(24.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(wide_button("ob-back", "arrow-left", String::new(), false, cx).px(px(13.)).gap(px(0.)).on_click(cx.listener(move |this, _, _, cx| this.onboarding_step(step - 1, cx))))
                    .child(self.progress(step, cx))
                    .child(wide_button("ob-next", "arrow-right", next, !skip, cx).on_click(cx.listener(move |this, _, _, cx| this.onboarding_step(step + 1, cx)))),
            )
            .into_any_element()
    }

    /// The first and last page: a poster with the headline behind the characters.
    fn cover_page(&mut self, step: usize, w: f32, h: f32, cx: &mut Context<Self>) -> AnyElement {
        let on = ink(Theme::get(cx));
        let done = step == LAST;
        let (title, sub) = if done {
            (tr("Ready to build"), tr("Open a folder and tell Vouy what you want."))
        } else {
            (tr("Let’s make something good"), tr("Vouy plans, builds and checks the work with you."))
        };
        let primary = if done {
            wide_button("ob-open", "folder-open", tr("Open folder"), true, cx).on_click(cx.listener(|this, _, _, cx| {
                this.finish_onboarding(cx);
                this.pick_folder(cx);
            }))
        } else {
            wide_button("ob-start", "arrow-right", tr("Set up Vouy"), true, cx).on_click(cx.listener(|this, _, _, cx| this.onboarding_step(CONNECT, cx)))
        };
        let other = button("ob-cover-later", if done { tr("Start building") } else { tr("Set up later") }, false, cx).h(px(42.)).px(px(20.)).text_size(px(14.5)).on_click(cx.listener(|this, _, _, cx| this.finish_onboarding(cx)));

        // The headline fills the width, on one line at the end and two at the start.
        let rows = if done { vec![title] } else { two_lines(&title) };
        let letters = rows.iter().map(|r| width(r)).fold(8., f32::max);
        let size = (w * 0.88 / (letters * 0.56)).min(w * 0.118).min(h * 0.2).max(36.);
        let edge = (w * 0.055).clamp(32., 90.);
        let ground = h * GROUND;
        let mut cast = div().absolute().inset_0();
        if done {
            // The whole crew came along.
            let s = (w * 0.24).min(h * 0.40);
            for (i, who) in ["scout", "writer", "tester", "maker", "critic", "keeper"].into_iter().enumerate() {
                let x = [0.10, 0.90, 0.215, 0.785, 0.33, 0.67][i];
                cast = cast.child(standing(format!("ob-end-{who}"), format!("{who}-idle"), w * x, ground - h * [0.03, 0.03, 0.015, 0.015, 0., 0.][i], s * [0.88, 0.88, 0.94, 0.94, 1., 1.][i], true));
            }
            cast = cast.child(standing("ob-vouy", "vouy-happy", w / 2., ground + h * 0.03, (h * 0.56).min(w * 0.36), false));
        } else {
            let s = (h * 0.70).min(w * 0.50);
            cast = cast.child(div().absolute().left(px((w - s) / 2.)).top(px(h * 0.90 - s * FEET)).child(sprite("ob-vouy", "vouy-wave", s).once_then("vouy-idle")));
        }
        let backdrop = self.render_dither_backdrop(w, h, (px(0.), px(0.)), cx);
        let page = Theme::get(cx).canvas.alpha(1.);
        div()
            .relative()
            .size_full()
            .bg(page)
            .child(backdrop)
            .child(layer(
                format!("ob-t-{step}"),
                div()
                    .absolute()
                    .top(px(h * if done { 0.13 } else { 0.095 }))
                    .left(px(edge))
                    .right(px(edge))
                    .flex()
                    .flex_col()
                    .items_center()
                    .children(rows.into_iter().map(|r| div().text_center().text_size(px(size)).line_height(px(size * 0.98)).child(crate::view_chat::greeting_type(r, on))))
                    .when(done, |d| d.child(div().pt(px(12.)).text_center().text_size(px(18.)).line_height(px(26.)).font_weight(FontWeight::MEDIUM).text_color(on.opacity(0.88)).child(sub.clone()))),
                0.,
            ))
            .child(layer(format!("ob-v-{step}"), cast, 0.04))
            .child(layer(
                format!("ob-b-{step}"),
                div()
                    .absolute()
                    .left(px(edge))
                    .right(px(edge))
                    .bottom(px(if done { 26. } else { h * 0.06 }))
                    .flex()
                    .items_end()
                    .map(|d| if done { d.justify_center() } else { d.justify_between() })
                    .when(!done, |d| {
                        d.child(
                            div()
                                .w(px(w * 0.21))
                                .flex()
                                .flex_col()
                                .gap(px(9.))
                                .child(div().text_size(px(17.)).line_height(px(25.)).font_weight(FontWeight::SEMIBOLD).text_color(on).child(sub))
                                .when(h > 640. && w > 1000., |d| {
                                    d.child(div().pt(px(6.)).flex().flex_col().gap(px(9.)).children([("plug", "60 model providers"), ("retry", "Undo any turn"), ("tides", "Works on a schedule")].map(|(g, l)| {
                                        div().flex().items_center().gap(px(10.)).text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(on.opacity(0.88)).child(icon(g, 18., on)).child(tr(l))
                                    })))
                                }),
                        )
                    })
                    .child(div().flex().gap(px(10.)).map(|d| if done { d } else { d.flex_col().items_end() }).child(primary).child(other)),
                0.08,
            ))
            .into_any_element()
    }

    pub fn render_onboarding(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let step = self.onboarding.unwrap_or(0).min(LAST);
        let (w, h) = (f32::from(window.viewport_size().width), f32::from(window.viewport_size().height));
        let page = if step == 0 || step == LAST { self.cover_page(step, w, h, cx) } else { self.setup_page(step, w, h, cx) };
        div()
            .relative()
            .size_full()
            .when(cfg!(target_os = "linux"), |d| d.rounded(px(14.)).overflow_hidden())
            .font_family("Geist")
            .child(page)
            .child(div().absolute().top_0().left_0().right_0().h(px(44.)).map(crate::ui::window_drag))
            .when(!cfg!(target_os = "macos"), |d| d.child(div().absolute().top(px(13.)).right(px(12.)).child(self.window_controls(window, cx))))
    }
}

#[cfg(test)]
mod tests {
    use super::two_lines;

    #[test]
    fn headline_splits_evenly() {
        assert_eq!(two_lines("Let’s make something good"), ["Let’s make", "something good"]);
        assert_eq!(two_lines("一起做点好东西"), ["一起做点好东西"]);
    }
}
