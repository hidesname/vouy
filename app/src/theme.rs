use gpui::{App, Global, Hsla, Rgba};

#[derive(Clone, Copy)]
pub struct Theme {
    pub canvas: Hsla,
    pub sidebar: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub composer: Hsla,
    pub field: Hsla,
    pub line_strong: Hsla,
    pub text: Hsla,
    pub soft: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub selection: Hsla,
    pub bubble: Hsla,
    pub code_bg: Hsla,
    pub link: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub danger: Hsla,
    pub good: Hsla,
    pub menu: Hsla,
    /// Links, commands and whatever is live.
    pub info: Hsla,
    /// Quiet tints for the icons of an agent's steps. See `step`.
    pub step_read: Hsla,
    pub step_edit: Hsla,
    pub step_run: Hsla,
    pub step_web: Hsla,
    pub step_agent: Hsla,
    pub step_think: Hsla,
}

impl Global for Theme {}

impl Theme {
    pub fn is_dark(&self) -> bool {
        self.canvas.l < 0.5
    }

    /// The tint of a kind of step: read, edit, run, web, agent or think.
    #[allow(dead_code)]
    pub fn step(&self, kind: &str) -> Hsla {
        match kind {
            "read" | "search" => self.step_read,
            "edit" => self.step_edit,
            "run" | "execute" => self.step_run,
            "web" | "fetch" => self.step_web,
            "agent" => self.step_agent,
            "think" => self.step_think,
            _ => self.muted,
        }
    }
}

pub struct Preset {
    pub key: &'static str,
    pub label: &'static str,
    pub dark: bool,
    pub bg: u32,
    pub text: u32,
    pub accent: u32,
}

pub const PRESETS: [Preset; 11] = [
    Preset { key: "dark", label: "Graphite", dark: true, bg: 0x0a0a0a, text: 0xf2f2f2, accent: 0xf2f2f2 },
    Preset { key: "black", label: "Pitch", dark: true, bg: 0x000000, text: 0xf5f5f5, accent: 0xf5f5f5 },
    Preset { key: "midnight", label: "Midnight", dark: true, bg: 0x0a0e17, text: 0xf0f4fa, accent: 0x58a6ff },
    Preset { key: "moss", label: "Moss", dark: true, bg: 0x0b120e, text: 0xedf5f0, accent: 0x34d399 },
    Preset { key: "ember", label: "Ember", dark: true, bg: 0x140e0b, text: 0xf7efe9, accent: 0xfb923c },
    Preset { key: "plum", label: "Plum", dark: true, bg: 0x110c16, text: 0xf3edfa, accent: 0xa78bfa },
    Preset { key: "light", label: "Paper", dark: false, bg: 0xffffff, text: 0x111111, accent: 0x111111 },
    Preset { key: "linen", label: "Linen", dark: false, bg: 0xf8f5ef, text: 0x1f1914, accent: 0xc2591a },
    Preset { key: "sky", label: "Sky", dark: false, bg: 0xf4f8fd, text: 0x0f1b2d, accent: 0x2563eb },
    Preset { key: "sage", label: "Sage", dark: false, bg: 0xf3f8f4, text: 0x122218, accent: 0x16804a },
    Preset { key: "rose", label: "Rose", dark: false, bg: 0xfdf6f8, text: 0x241419, accent: 0xd6336c },
];



fn ch(c: u32, s: u32) -> f32 {
    ((c >> s) & 0xff) as f32
}

pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let m = |s| ((ch(a, s) * (1. - t) + ch(b, s) * t).round() as u32).min(255) << s;
    m(16) | m(8) | m(0)
}

fn hex(c: u32) -> Hsla {
    Rgba { r: ch(c, 16) / 255., g: ch(c, 8) / 255., b: ch(c, 0) / 255., a: 1. }.into()
}

fn alpha(c: u32, a: f32) -> Hsla {
    let mut h = hex(c);
    h.a = a;
    h
}

fn luminance(c: u32) -> f32 {
    let f = |s| {
        let v = ch(c, s) / 255.;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * f(16) + 0.7152 * f(8) + 0.0722 * f(0)
}

fn contrast(a: u32, b: u32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `c`, moved toward the text color until it can be read on `on`.
fn legible(c: u32, text: u32, on: u32, min: f32) -> u32 {
    (0..=20).map(|i| mix(c, text, i as f32 / 20.)).find(|&c| contrast(c, on) >= min).unwrap_or(text)
}

pub fn build(dark: bool, bg: u32, text: u32, accent: u32, blur: bool) -> Theme {
    let on_accent = if luminance(accent) > 0.45 { 0x0a0a0a } else { 0xffffff };
    let toward = if dark { 0xffffff } else { 0x000000 };
    let step = |d: f32, l: f32| mix(bg, toward, if dark { d } else { l });
    let menu = step(0.095, 0.065);
    // Every text color has to hold on the strongest surface it can sit on.
    let read = |c: u32, min: f32| hex(legible(c, text, menu, min));
    let tint = |d: u32, l: u32| read(if dark { d } else { l }, 4.5);
    Theme {
        canvas: hex(bg),
        sidebar: if blur { alpha(step(0.03, 0.), glass_tint(dark)) } else { hex(step(0.03, 0.035)) },
        hover: alpha(toward, if dark { 0.065 } else { 0.05 }),
        selected: alpha(toward, if dark { 0.115 } else { 0.09 }),
        composer: hex(step(0.07, 0.045)),
        field: hex(step(0.085, 0.055)),
        line_strong: alpha(toward, if dark { 0.14 } else { 0.13 }),
        text: hex(text),
        soft: read(mix(text, bg, 0.12), 7.),
        muted: read(mix(text, bg, if dark { 0.30 } else { 0.32 }), 5.5),
        faint: read(mix(text, bg, if dark { 0.45 } else { 0.46 }), 4.5),
        selection: alpha(accent, if dark { 0.34 } else { 0.24 }),
        bubble: hex(step(0.085, 0.05)),
        code_bg: hex(step(0.045, 0.035)),
        link: tint(0x6cb2ff, 0x1d63d8),
        accent: hex(accent),
        on_accent: hex(on_accent),
        danger: tint(0xf87171, 0xd02626),
        good: tint(0x6fd195, 0x1a7f42),
        menu: hex(menu),
        info: tint(0x6cb2ff, 0x1d63d8),
        step_read: tint(0x9fb6da, 0x4b6592),
        step_edit: tint(0xe6b566, 0x945a05),
        step_run: tint(0x86cfa0, 0x257547),
        step_web: tint(0x74bbf5, 0x1a6bb5),
        step_agent: tint(0xb9a0f5, 0x6b46c4),
        step_think: tint(0xdd9cc6, 0x9c3f7c),
    }
}

/// How much of the theme's own color lies over the system's blur. Linux has no
/// blur to rely on, so it stays nearly solid there.
fn glass_tint(dark: bool) -> f32 {
    if cfg!(target_os = "macos") {
        if dark { 0.42 } else { 0.46 }
    } else if cfg!(windows) {
        if dark { 0.66 } else { 0.7 }
    } else {
        0.94
    }
}

/// The space around the main panel when it floats, in pixels.
pub const PANEL_GAP: f32 = 3.;

pub fn float_panel() -> bool {
    crate::db::pref("float_panel").and_then(|v| v.as_bool()).unwrap_or(false)
}

static GAP_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The gap this window has now. A window that fills the screen has none.
pub fn measure_gap(window: &gpui::Window) -> f32 {
    let on = float_panel() && !window.is_maximized() && !window.is_fullscreen();
    GAP_ON.store(on, std::sync::atomic::Ordering::Relaxed);
    panel_gap()
}

/// The gap found by `measure_gap` in this frame.
pub fn panel_gap() -> f32 {
    if GAP_ON.load(std::sync::atomic::Ordering::Relaxed) { PANEL_GAP } else { 0. }
}

/// What the main window is opened with. `sync_glass` adds the rest.
pub fn window_background() -> gpui::WindowBackgroundAppearance {
    use gpui::WindowBackgroundAppearance::*;
    if blur() && !cfg!(vouy_preview) {
        Blurred
    } else if blur() || cfg!(target_os = "linux") || cfg!(windows) {
        Transparent
    } else {
        Opaque
    }
}

static GLASS: std::sync::Mutex<Option<(usize, bool, bool)>> = std::sync::Mutex::new(None);

/// Keeps the window's see-through material in step with the settings and theme.
pub fn sync_glass(window: &gpui::Window, dark: bool) {
    #[cfg(vouy_preview)]
    let id = crate::pet_window::id(window).unwrap_or(0);
    #[cfg(not(vouy_preview))]
    let id = 0usize;
    let want = Some((id, blur(), dark));
    let mut last = GLASS.lock().unwrap_or_else(|e| e.into_inner());
    if *last == want {
        return;
    }
    *last = want;
    drop(last);
    window.set_background_appearance(window_background());
    #[cfg(vouy_preview)]
    {
        unsafe extern "C" {
            fn vouy_window_glass(view: *mut std::ffi::c_void, on: i32, dark: i32);
        }
        // Safety: the view belongs to `window`, which is alive, and frames are drawn on the main thread.
        unsafe { vouy_window_glass(id as *mut std::ffi::c_void, blur() as i32, dark as i32) }
    }
}

fn pref_u32(key: &str) -> Option<u32> {
    crate::db::pref(key).and_then(|v| v.as_str().and_then(|s| u32::from_str_radix(s.trim_start_matches('#'), 16).ok()))
}

pub fn show_task_title() -> bool {
    crate::db::pref("show_task_title").and_then(|v|v.as_bool()).unwrap_or(true)
}

pub fn blur() -> bool {
    crate::db::pref("blur").and_then(|v| v.as_bool()).unwrap_or(false)
}

pub fn rounded_canvas() -> bool {
    crate::db::pref("rounded_canvas").and_then(|v| v.as_bool()).unwrap_or(true)
}

pub fn use_account_name() -> bool {
    crate::db::pref("use_account_name").and_then(|v|v.as_bool()).unwrap_or(false)
}

pub fn idle_pixel() -> bool {
    crate::db::pref("idle_pixel").and_then(|v|v.as_bool()).unwrap_or(true)
}

pub fn dither_backdrop() -> bool {
    crate::db::pref("dither_backdrop").and_then(|v| v.as_bool()).unwrap_or(true)
}

fn hsl(h: f32, s: f32, l: f32) -> u32 {
    let c = (1. - (2. * l - 1.).abs()) * s;
    let x = c * (1. - ((h / 60.) % 2. - 1.).abs());
    let m = l - c / 2.;
    let (r, g, b) = match (h / 60.) as u32 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    let f = |v: f32| (((v + m) * 255.).round() as u32).min(255);
    (f(r) << 16) | (f(g) << 8) | f(b)
}

pub fn palette() -> Vec<Vec<u32>> {
    let mut rows: Vec<Vec<u32>> = [0.92, 0.82, 0.68, 0.55, 0.42, 0.28, 0.14].iter().map(|&l| (0..12).map(|i| hsl(i as f32 * 30., if l > 0.85 || l < 0.2 { 0.55 } else { 0.72 }, l)).collect()).collect();
    rows.push((0..12).map(|i| mix(0x000000, 0xffffff, i as f32 / 11.)).collect());
    rows
}

pub fn is_dark(bg: u32) -> bool {
    luminance(bg) < 0.35
}

pub fn parse_hex(s: &str) -> Option<u32> {
    let h = s.trim().trim_start_matches('#');
    let h = if h.len() == 3 { h.chars().flat_map(|c| [c, c]).collect::<String>() } else { h.to_string() };
    (h.len() == 6).then(|| u32::from_str_radix(&h, 16).ok()).flatten()
}

pub fn colors() -> (u32, u32, u32) {
    let pref = Theme::pref();
    let accent_override = pref_u32("accent");
    if pref == "custom" {
        let v = crate::db::pref("custom_theme").unwrap_or_default();
        let get = |k: &str| v[k].as_str().and_then(parse_hex);
        let bg = get("bg").unwrap_or(0x101418);
        let text = get("text").unwrap_or(if is_dark(bg) { 0xeceae6 } else { 0x1b1a18 });
        return (bg, text, accent_override.unwrap_or(get("accent").unwrap_or(0x6cb6ff)));
    }
    let key = if pref == "system" { "dark" } else { pref.as_str() };
    let p = PRESETS.iter().find(|p| p.key == key).unwrap_or(&PRESETS[0]);
    (p.bg, p.text, accent_override.unwrap_or(p.accent))
}

pub fn set_custom(bg: u32, text: u32, accent: u32) {
    let _ = crate::db::set_pref("custom_theme", serde_json::json!({"bg": format!("{bg:06x}"), "text": format!("{text:06x}"), "accent": format!("{accent:06x}")}));
    let _ = crate::db::set_pref("accent", serde_json::Value::Null);
}

pub fn bg_image() -> Option<std::path::PathBuf> {
    crate::db::pref("bg_image").and_then(|v| v.as_str().map(std::path::PathBuf::from)).filter(|p| p.is_file())
}

pub fn reset(cx: &mut App) {
    for k in ["accent", "custom_theme", "bg_image", "blur", "companion_alpha", "idle_pixel", "use_account_name", "dither_backdrop", "show_task_title", "rounded_canvas", "float_panel", "home_vouy"] {
        let _ = crate::db::set_pref(k, serde_json::Value::Null);
    }
    Theme::apply("dark", cx);
}

impl Theme {
    pub fn resolve(pref: &str, system_dark: bool) -> Self {
        let blur = blur();
        let accent_override = pref_u32("accent");
        if pref == "custom" {
            let (bg, text, accent) = colors();
            return build(is_dark(bg), bg, text, accent, blur);
        }
        let key = match pref {
            "system" | "" => if system_dark { "dark" } else { "light" },
            k => k,
        };
        let p = PRESETS.iter().find(|p| p.key == key).unwrap_or(&PRESETS[0]);
        build(p.dark, p.bg, p.text, accent_override.unwrap_or(p.accent), blur)
    }

    pub fn pref() -> String {
        crate::db::pref("theme").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| "dark".into())
    }

    pub fn refresh(cx: &mut App) {
        let dark = !matches!(cx.window_appearance(), gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight);
        cx.set_global(Self::resolve(&Self::pref(), dark));
        cx.refresh_windows();
    }

    pub fn apply(pref: &str, cx: &mut App) {
        let _ = crate::db::set_pref("theme", serde_json::json!(pref));
        Self::refresh(cx);
    }

    pub fn set_accent(accent: Option<u32>, cx: &mut App) {
        let _ = crate::db::set_pref("accent", accent.map(|a| serde_json::json!(format!("{a:06x}"))).unwrap_or(serde_json::Value::Null));
        Self::refresh(cx);
    }

    pub fn get(cx: &App) -> &Self {
        cx.global::<Theme>()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mixes_colors() {
        assert_eq!(super::mix(0x000000, 0xffffff, 0.5), 0x808080);
        assert_eq!(super::mix(0x102030, 0x102030, 0.3), 0x102030);
    }

    #[test]
    fn text_can_be_read_in_every_theme() {
        let rgb = |c: gpui::Hsla| {
            let c = gpui::Rgba::from(c);
            let f = |v: f32| (v * 255.).round() as u32;
            f(c.r) << 16 | f(c.g) << 8 | f(c.b)
        };
        for p in &super::PRESETS {
            let t = super::build(p.dark, p.bg, p.text, p.accent, false);
            let colors = [("text", t.text), ("soft", t.soft), ("muted", t.muted), ("faint", t.faint), ("link", t.link), ("info", t.info), ("good", t.good), ("danger", t.danger), ("read", t.step_read), ("edit", t.step_edit), ("run", t.step_run), ("web", t.step_web), ("agent", t.step_agent), ("think", t.step_think)];
            for (name, c) in colors {
                for on in [t.canvas, t.menu, t.bubble, t.composer] {
                    let r = super::contrast(rgb(c), rgb(on));
                    assert!(r >= 4.4, "{} {name}: {r:.2}", p.key);
                }
            }
        }
    }
}

pub fn sidebar_palette(cx: &App) -> Theme {
    let mut t=*Theme::get(cx);
    if blur() {
        // What is behind changes, so these are a little stronger than on a page.
        t.soft=t.text.opacity(0.94);
        t.muted=t.text.opacity(0.8);
        t.faint=t.text.opacity(0.7);
    }
    t
}
