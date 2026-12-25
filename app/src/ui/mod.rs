pub mod effort_slider;
pub mod ring;
pub mod smooth_scroll;

pub mod text_input;

use std::time::Duration;

use gpui::{Animation, AnimationExt, AnyElement, App, ClickEvent, ElementId, Entity, FontWeight, Hsla, IntoElement, ParentElement, SharedString, Styled, Svg, Transformation, Window, div, percentage, prelude::*, px, svg};

use crate::theme::Theme;
use text_input::TextInput;

pub fn icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg().path(SharedString::from(format!("icons/{name}.svg"))).size(px(size)).flex_none().text_color(color)
}

pub fn wordmark(height: f32, color: Hsla) -> Svg {
    svg().path("icons/wordmark.svg").w(px(height * 394. / 104.)).h(px(height)).flex_none().text_color(color)
}

/// The in-app Vouy logo. The blue tile is only for the system app icon.
pub fn mark(width: f32, color: Hsla) -> Svg {
    svg().path("icons/mark.svg").w(px(width)).h(px(width * 42. / 80.)).flex_none().text_color(color)
}

pub fn spinner(id: impl Into<ElementId>, size: f32, color: Hsla) -> impl IntoElement {
    icon("loading", size, color).with_animation(id, Animation::new(Duration::from_millis(900)).repeat(), |s, d| s.with_transformation(Transformation::rotate(percentage(d))))
}

pub fn shimmer(id: impl Into<ElementId>, text: impl Into<SharedString>, size: f32, cx: &App) -> impl IntoElement {
    let t = *Theme::get(cx);
    let text: SharedString = text.into();
    div()
        .h(px(size + 8.))
        .flex()
        .items_center()
        .flex_none()
        .text_size(px(size))
        .line_height(px(size + 8.))
        .text_color(t.soft)
        .child(text)
        .with_animation(
            id,
            Animation::new(Duration::from_millis(1400)).repeat().with_easing(gpui::ease_in_out),
            |el, p| el.opacity(0.42 + ((p * std::f32::consts::TAU).sin() * 0.5 + 0.5) * 0.58),
        )
}

pub fn working_indicator(id: impl Into<SharedString>, text: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    let t = *Theme::get(cx);
    let id_s: SharedString = id.into();
    let ink = t.accent;
    let grid = div().size(px(13.)).flex().flex_col().justify_between().children((0..4usize).map(|r| {
        let id_row = id_s.clone();
        div().flex().justify_between().children((0..4usize).map(move |c| {
            let dot_id = SharedString::from(format!("{id_row}-d{r}-{c}"));
            let diag = (r + c) as f32 * 0.16;
            div()
                .size(px(2.2))
                .rounded_full()
                .bg(ink)
                .with_animation(dot_id, Animation::new(Duration::from_millis(1150)).repeat().with_easing(gpui::linear), move |d, p| {
                    let w = (((p - diag) * std::f32::consts::TAU).sin() * 0.5 + 0.5).powf(1.6);
                    d.opacity(0.16 + w * 0.84)
                })
        }))
    }));
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(grid)
        .child(shimmer(SharedString::from(format!("{id_s}-txt")), text, 13., cx))
}

pub fn icon_button(id: impl Into<ElementId>, name: &str, size: f32, cx: &App, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> gpui::Stateful<gpui::Div> {
    let t = *Theme::get(cx);
    let id: ElementId = id.into();
    let group = SharedString::from(format!("ib-{id}"));
    div()
        .id(id)
        .group(group.clone())
        .size(px(28.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(9.))
        .cursor_pointer()
        .hover(|s| s.bg(t.hover))
        .child(icon(name, size, t.soft).group_hover(group, |s| s.text_color(t.text)))
        .on_click(on_click)
}

/// An icon button in a title bar. Windows drags the window from anything the
/// title bar's hitbox covers, so the button has to block it. Use this only in
/// title bars: a button that blocks its row also ends the row's hover, and one
/// shown on hover then disappears under the pointer.
pub fn title_button(id: impl Into<ElementId>, name: &str, size: f32, cx: &App, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> gpui::Stateful<gpui::Div> {
    icon_button(id, name, size, cx, on_click).when(cfg!(windows), |d| d.occlude())
}

pub fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, open: bool, cx: &App) -> gpui::Stateful<gpui::Div> {
    icon_chip(id, None, label, open, cx)
}

/// A chip with a small picture in front, and its color when it is not the usual one.
pub fn icon_chip(id: impl Into<ElementId>, picture: Option<(&str, Option<Hsla>)>, label: impl Into<SharedString>, open: bool, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .h(px(26.))
        .pl(px(7.))
        .pr(px(7.))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .rounded_full()
        .cursor_pointer()
        .text_size(px(12.5))
        .text_color(if open { t.text } else { t.muted })
        .when(open, |d| d.bg(t.hover))
        .hover(|s| s.bg(t.hover).text_color(t.text))
        .children(picture.map(|(name, color)| icon(name, 15., color.unwrap_or(t.muted)).flex_none()))
        .child(div().max_w(px(150.)).truncate().child(label.into()))
        .child(icon("chevron-down", 11., t.faint))
}

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, primary: bool, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .h(px(30.))
        .px(px(12.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .when(primary, |d| d.bg(t.accent).text_color(t.on_accent).hover(|s| s.opacity(0.88)))
        .when(!primary, |d| d.bg(t.hover).text_color(t.text).hover(|s| s.bg(t.selected)))
        .child(label.into())
}

pub fn field(input: &Entity<TextInput>, cx: &App) -> gpui::Div {
    let t = *Theme::get(cx);
    div().h(px(36.)).px(px(14.)).flex().items_center().rounded(px(14.)).bg(t.field).child(input.clone())
}

pub fn toggle(id: impl Into<ElementId>, on: bool, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .w(px(36.))
        .h(px(20.))
        .p(px(2.))
        .flex()
        .flex_none()
        .items_center()
        .when(on, |d| d.justify_end())
        .rounded_full()
        .cursor_pointer()
        .bg(if on { t.accent } else { t.line_strong })
        .hover(|s| s.opacity(0.9))
        .child(div().size(px(16.)).rounded_full().bg(if on { t.on_accent } else { t.soft }))
}

pub fn menu_item(id: impl Into<ElementId>, label: impl Into<SharedString>, selected: bool, cx: &App) -> gpui::Stateful<gpui::Div> {
    menu_row(id, None, label, selected, cx)
}

pub fn menu_row(id: impl Into<ElementId>, lead: Option<AnyElement>, label: impl Into<SharedString>, selected: bool, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .h(px(28.))
        .px(px(9.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(10.))
        .cursor_pointer()
        .hover(|s| s.bg(t.hover))
        .text_size(px(13.))
        .text_color(if selected { t.text } else { t.soft })
        .children(lead)
        .child(div().flex_1().min_w_0().truncate().child(label.into()))
        .when(selected, |d| d.bg(t.selected))
}

pub fn model_icon(provider: &str, model: &str, strong: bool, cx: &App) -> gpui::Svg {
    let t = *Theme::get(cx);
    let path = crate::brand::provider_icon(provider, model).map_or_else(|| "cube".into(), crate::brand::icon_path);
    icon(&path, 14., if strong { t.text } else { t.muted })
}

pub fn pick_box(on: bool, cx: &App) -> gpui::Div {
    let t = *Theme::get(cx);
    div().size(px(17.)).flex().flex_none().items_center().justify_center().rounded(px(6.)).bg(if on { t.selected } else { t.hover }).when(on, |d| d.child(icon("check", 12., t.text)))
}

pub fn menu_title(label: impl Into<SharedString>, cx: &App) -> AnyElement {
    let t = *Theme::get(cx);
    div().px(px(10.)).pt(px(6.)).pb(px(4.)).text_size(px(11.5)).text_color(t.faint).child(label.into()).into_any_element()
}

/// A small rounded label, with an icon in front if it has one.
#[allow(dead_code)]
pub fn pill(icon_name: Option<&str>, label: impl Into<SharedString>, cx: &App) -> gpui::Div {
    let t = *Theme::get(cx);
    div()
        .h(px(22.))
        .px(px(8.))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .rounded_full()
        .bg(t.hover)
        .text_size(px(12.))
        .text_color(t.soft)
        .children(icon_name.map(|n| icon(n, 13., t.muted)))
        .child(label.into())
}

/// A row of a pop-up: icon, name, a small tag after it and a quiet detail at the right.
#[allow(dead_code)]
pub fn popover_row(id: impl Into<ElementId>, icon_name: &str, label: impl Into<SharedString>, badge: Option<SharedString>, trailing: Option<SharedString>, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .h(px(32.))
        .px(px(9.))
        .flex()
        .items_center()
        .gap(px(10.))
        .rounded(px(10.))
        .cursor_pointer()
        .hover(|s| s.bg(t.hover))
        .text_size(px(13.))
        .text_color(t.text)
        .child(icon(icon_name, 16., t.soft))
        .child(div().min_w_0().truncate().child(label.into()))
        .children(badge.map(|b| div().h(px(17.)).px(px(6.)).flex().flex_none().items_center().rounded_full().bg(t.info.opacity(0.14)).text_size(px(11.)).text_color(t.info).child(b)))
        .child(div().flex_1())
        .children(trailing.map(|s| div().flex_none().text_size(px(12.)).text_color(t.muted).child(s)))
}

pub fn spacer() -> impl IntoElement {
    div().flex_1()
}

pub fn appear<E: IntoElement + Styled + 'static>(id: impl Into<ElementId>, el: E, rise: f32) -> impl IntoElement {
    el.with_animation(id, Animation::new(Duration::from_millis(180)).with_easing(gpui::ease_out_quint()), move |d, p| d.opacity(p).relative().top(px((1. - p) * rise)))
}

static DRAG_ARMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn titlebar_space(d: gpui::Div) -> gpui::Div {
    #[cfg(windows)]
    {
        use gpui::{InteractiveElement, MouseButton};
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        #[link(name = "user32")]
        unsafe extern "system" {
            fn ReleaseCapture() -> i32;
            fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
        }
        const WM_SYSCOMMAND: u32 = 0x0112;
        const SC_MOVE_CAPTION: usize = 0xf012;
        return d.window_control_area(gpui::WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |event, window, cx| {
                if event.click_count == 2 {
                    window.zoom_window();
                } else if let Ok(handle) = HasWindowHandle::window_handle(window)
                    && let RawWindowHandle::Win32(hwnd) = handle.as_raw()
                {
                    unsafe {
                        ReleaseCapture();
                        PostMessageW(hwnd.hwnd.get(), WM_SYSCOMMAND, SC_MOVE_CAPTION, 0);
                    }
                }
                cx.stop_propagation();
            });
    }
    #[cfg(not(windows))]
    d
}

pub fn window_drag(d: gpui::Div) -> gpui::Div {
    use gpui::{InteractiveElement, MouseButton, MouseMoveEvent};
    use std::sync::atomic::Ordering;
    if cfg!(windows) {
        return d.window_control_area(gpui::WindowControlArea::Drag);
    }
    if cfg!(target_os = "macos") {
        return d.on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move());
    }
    d.on_mouse_down(MouseButton::Left, |_, _, _| DRAG_ARMED.store(true, Ordering::Relaxed))
        .on_mouse_up(MouseButton::Left, |_, _, _| DRAG_ARMED.store(false, Ordering::Relaxed))
        .on_mouse_move(|e: &MouseMoveEvent, window, _| {
            if e.pressed_button == Some(MouseButton::Left) && DRAG_ARMED.swap(false, Ordering::Relaxed) {
                window.start_window_move();
            }
        })
}

#[allow(dead_code)]
pub fn creative_status(
    actor: &str,
    live_tool: Option<(&str, &str)>,
    custom_status: Option<&str>,
    step_count: usize,
) -> String {
    let who = if actor.trim().is_empty() { "Vouy" } else { actor.trim() };
    if let Some(custom) = custom_status.map(str::trim).filter(|s| !s.is_empty()) {
        let low = custom.to_ascii_lowercase();
        let generic = matches!(low.as_str(), "working" | "working..." | "thinking" | "thinking..." | "idle");
        if !generic {
            return if custom.ends_with("...") {
                custom.to_string()
            } else {
                format!("{custom}...")
            };
        }
    }
    if let Some((tool_name, detail)) = live_tool {
        let lower = tool_name.to_ascii_lowercase();
        let clean_detail: String = detail
            .split_whitespace()
            .next()
            .unwrap_or("")
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .chars()
            .take(28)
            .collect();
        let phrase = if lower.contains("glob") || lower.contains("grep") || lower.contains("search") || lower.contains("find") {
            format!("{who} is searching the project...")
        } else if lower.contains("read") || lower.contains("view") || lower.contains("inspect") {
            if !clean_detail.is_empty() && clean_detail.contains('.') {
                format!("{who} is reading {clean_detail}...")
            } else {
                format!("{who} is reading the code...")
            }
        } else if lower.contains("write") || lower.contains("edit") || lower.contains("patch") {
            if !clean_detail.is_empty() && clean_detail.contains('.') {
                format!("{who} is editing {clean_detail}...")
            } else {
                format!("{who} is writing code...")
            }
        } else if lower.contains("shell") || lower.contains("bash") || lower.contains("exec") || lower.contains("cmd") || lower.contains("term") {
            match step_count % 3 {
                0 => format!("{who} is cooking — running checks..."),
                1 => format!("{who} is running a command..."),
                _ => format!("{who} is grinding through commands..."),
            }
        } else if lower.contains("web") || lower.contains("fetch") || lower.contains("browse") {
            format!("{who} is looking that up...")
        } else if lower.contains("crew") || lower.contains("delegate") || lower.contains("agent") {
            format!("{who} is teaming up with the crew...")
        } else if lower.contains("media") || lower.contains("image") || lower.contains("doc") {
            format!("{who} is crafting the output...")
        } else if lower.contains("toolbox") {
            format!("{who} is picking the right tools...")
        } else {
            format!("{who} is cooking...")
        };
        return phrase;
    }

    let tick = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() / 5)
        .unwrap_or(0) as usize)
        .wrapping_add(step_count);
    let phrases = [
        "is cooking...",
        "is grinding...",
        "is locking in...",
        "is wiring things up...",
        "is crafting...",
        "is putting it together...",
        "is digging in...",
        "is polishing the details...",
    ];
    format!("{who} {}", phrases[tick % phrases.len()])
}

#[cfg(test)]
mod style_tests {
    /// Every source file of the app, with its path from `src`.
    fn sources() -> Vec<(String, String)> {
        fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<(String, String)>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, root, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let name = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                    if name.contains(" 2.") {
                        continue;
                    }
                    out.push((name, std::fs::read_to_string(&p).unwrap()));
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut out = vec![];
        walk(&root, &root, &mut out);
        out
    }

    /// The rules in `docs/ui-style.md` that a machine can check.
    #[test]
    fn every_page_follows_the_style_rules() {
        let mut broken = vec![];
        for (file, text) in sources() {
            if file == "ui/mod.rs" || file == "ui/effort_slider.rs" {
                continue;
            }
            for (i, line) in text.lines().enumerate() {
                let next = text.lines().nth(i + 1).unwrap_or_default();
                let outline = (line.contains(".border_1()") || line.contains(".border_2()")) && !line.contains("transparent_black") && !next.contains("transparent_black") && !line.contains("when(marked");
                if outline {
                    broken.push(format!("{file}:{}: no outlines", i + 1));
                }
                if [".shadow(", ".shadow_sm(", ".shadow_md(", ".shadow_lg(", ".shadow_xl("].iter().any(|s| line.contains(s)) {
                    broken.push(format!("{file}:{}: no shadows", i + 1));
                }
            }
        }
        assert!(broken.is_empty(), "{}", broken.join("\n"));
    }

    /// On Windows a button that blocks the mouse ends its row's hover, so one
    /// shown on hover vanishes under the pointer.
    #[test]
    fn hover_buttons_stay_under_the_pointer() {
        let ui = include_str!("mod.rs");
        let start = ui.find("pub fn icon_button(").unwrap();
        let body = &ui[start..start + ui[start..].find("\n}").unwrap()];
        assert!(!body.contains("occlude"), "only title_button may block the mouse");
        for (file, text) in sources().into_iter().filter(|(f, _)| f != "ui/mod.rs") {
            for part in text.split("title_button(").skip(1) {
                let end = part.find(";\n").unwrap_or(part.len()).min(400);
                let head: String = part.chars().take(end).collect();
                assert!(!head.contains(".invisible()"), "{file}: a title_button must always be visible");
            }
        }
    }
}
