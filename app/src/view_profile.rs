//! Who is using the app, the menu at the foot of the sidebar, the "More" menu
//! and the questions asked before something is deleted.
//!
//! `current` is the only place a profile comes from. Here it is made on this
//! computer. A build with accounts can answer from there instead.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{AnyElement, App, Context, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent, ParentElement, PathPromptOptions, SharedString, Styled, Subscription, Window, div, prelude::*, px};
use serde_json::json;

use crate::app::VouyApp;
use crate::i18n::tr;
use crate::studio::ui::tip;
use crate::theme::Theme;
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::{appear, button, icon};
use crate::view_settings::Section;

#[derive(Clone, PartialEq, Debug)]
pub enum Picture {
    /// A Vouy, by its look in `wardrobe`.
    Look(String),
    /// The first letter of the name on a color.
    Initial(u32),
    Image(PathBuf),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Usage {
    /// How full the ring is, from 0 to 1.
    pub fraction: f32,
    pub label: String,
    /// What the ring measures, in words.
    pub detail: String,
    /// The ring fills up to a real limit, so a nearly full one is a warning.
    pub limited: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Profile {
    pub name: String,
    pub role: String,
    pub picture: Picture,
    pub usage: Option<Usage>,
}

pub const LETTER_COLORS: [u32; 8] = [0x3b82f6, 0x0f9f8f, 0x3f9b57, 0xc98a14, 0xd9603b, 0xcf3f68, 0x8b5cf6, 0x5b6472];

/// The profile to show. A private build can return a signed in account here.
pub fn current() -> Profile {
    let saved = crate::db::pref("profile").unwrap_or_default();
    let name = saved["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).map(str::to_string).unwrap_or_else(system_name);
    Profile { name, role: tr("Local account"), picture: picture_from(&saved["picture"]), usage: None }
}

fn system_name() -> String {
    let raw = std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).unwrap_or_default();
    let mut c = raw.trim().chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_else(|| tr("You"))
}

fn picture_from(v: &serde_json::Value) -> Picture {
    let value = &v["value"];
    match v["kind"].as_str() {
        Some("image") => value.as_str().map(PathBuf::from).filter(|p| p.is_file()).map(Picture::Image),
        Some("letter") => value.as_u64().map(|c| Picture::Initial(c as u32)),
        Some("look") => value.as_str().filter(|l| crate::wardrobe::valid(l)).map(|l| Picture::Look(l.into())),
        _ => None,
    }
    .unwrap_or_else(|| Picture::Look("vouy".into()))
}

fn picture_value(p: &Picture) -> serde_json::Value {
    match p {
        Picture::Image(p) => json!({"kind": "image", "value": p.to_string_lossy()}),
        Picture::Initial(c) => json!({"kind": "letter", "value": c}),
        Picture::Look(l) => json!({"kind": "look", "value": l}),
    }
}

/// Copies a picture into the app's folder as a small square, so the original
/// can move or go away.
pub fn square_picture(from: &Path, folder: &str) -> Result<PathBuf, String> {
    square_into(from, &crate::config::dir().join(folder))
}

fn square_into(from: &Path, dir: &Path) -> Result<PathBuf, String> {
    use image::ImageDecoder;
    let bad = |_| tr("This picture cannot be opened. Use a PNG, JPEG, WebP, GIF or BMP file.");
    let mut reader = image::ImageReader::open(from).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_000);
    limits.max_image_height = Some(16_000);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(bad)?;
    let turn = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(decoder).map_err(bad)?;
    img.apply_orientation(turn);
    let side = img.width().min(img.height());
    let img = img.crop_imm((img.width() - side) / 2, (img.height() - side) / 2, side, side).resize_exact(256, 256, image::imageops::FilterType::Lanczos3);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // A new name each time, or the old picture would stay on screen.
    let to = dir.join(format!("{}.png", crate::threads::now_ms()));
    img.into_rgba8().save_with_format(&to, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(to)
}

const FURS: [&str; 11] = ["fur-blue", "fur-teal", "fur-mint", "fur-lime", "fur-gold", "fur-orange", "fur-red", "fur-pink", "fur-violet", "fur-cocoa", "fur-snow"];

/// The Vouys to pick a face from.
fn faces() -> Vec<&'static str> {
    crate::wardrobe::CAST.iter().map(|c| c.0).chain(FURS).collect()
}

/// The head of a Vouy as a square picture. It is cut out here because only a
/// picture of its own can have round corners.
fn head(look: &str, side: u32) -> Option<Arc<gpui::RenderImage>> {
    type Kept = HashMap<(String, u32), Arc<gpui::RenderImage>>;
    static KEPT: std::sync::LazyLock<std::sync::Mutex<Kept>> = std::sync::LazyLock::new(Default::default);
    let key = (look.to_string(), side);
    if let Some(done) = KEPT.lock().ok().and_then(|k| k.get(&key).cloned()) {
        return Some(done);
    }
    let big = side * 3 / 2;
    let whole = crate::sprite::portrait(&format!("{look}-idle"), big)?;
    let whole = image::RgbaImage::from_raw(big, big, whole.as_bytes(0)?.to_vec())?;
    let cut = image::imageops::crop_imm(&whole, (big - side) / 2, (big - side) * 7 / 12, side, side).to_image();
    let done = Arc::new(gpui::RenderImage::new([image::Frame::new(cut)]));
    if let Ok(mut k) = KEPT.lock() {
        k.insert(key, done.clone());
    }
    Some(done)
}

/// A round picture. A Vouy is shown close up, so its face fills the circle.
pub fn avatar(picture: &Picture, name: &str, size: f32, cx: &App) -> AnyElement {
    let t = *Theme::get(cx);
    let base = div().relative().size(px(size)).flex_none().rounded_full().overflow_hidden();
    match picture {
        Picture::Image(p) => base.child(gpui::img(p.clone()).size_full().rounded_full().object_fit(gpui::ObjectFit::Cover)).into_any_element(),
        Picture::Initial(c) => base
            .bg(gpui::rgb(*c))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(size * 0.44))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(gpui::white())
            .child(name.trim().chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into()))
            .into_any_element(),
        Picture::Look(look) => {
            base.bg(t.info.opacity(if t.is_dark() { 0.42 } else { 0.3 }))
                .children(head(look, if size > 60. { 208 } else { 96 }).map(|f| gpui::img(f).size_full().rounded_full()))
                .into_any_element()
        }
    }
}

/// The parts of the sidebar people can show, hide and put in order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Nav {
    New,
    Search,
    Attention,
    Tides,
    Crew,
    Glide,
    Extensions,
    Memory,
    Archive,
}

impl Nav {
    pub const ALL: [Nav; 9] = [Nav::New, Nav::Search, Nav::Attention, Nav::Tides, Nav::Crew, Nav::Glide, Nav::Extensions, Nav::Memory, Nav::Archive];

    pub fn key(self) -> &'static str {
        match self {
            Nav::New => "new",
            Nav::Search => "search",
            Nav::Attention => "attention",
            Nav::Tides => "tides",
            Nav::Crew => "crew",
            Nav::Glide => "glide",
            Nav::Extensions => "ext",
            Nav::Memory => "memory",
            Nav::Archive => "archive",
        }
    }

    pub fn look(self) -> (&'static str, &'static str) {
        match self {
            Nav::New => ("compose", "New task"),
            Nav::Search => ("search", "Search"),
            Nav::Attention => ("list", "My Attention"),
            Nav::Tides => ("tides", "Tides"),
            Nav::Crew => ("crew", "Crew"),
            Nav::Glide => ("glide", "Glide"),
            Nav::Extensions => ("puzzle", "Extensions"),
            Nav::Memory => ("memory", "Memory"),
            Nav::Archive => ("archive", "Archive"),
        }
    }

    fn shown_at_first(self) -> bool {
        !matches!(self, Nav::Extensions | Nav::Memory | Nav::Archive)
    }

    pub fn available(self) -> bool {
        match self {
            Nav::Crew => crate::config::crew_beta_enabled(),
            Nav::Glide => crate::config::glide_beta_enabled(),
            _ => true,
        }
    }
}

/// The saved order with anything new added, so no entry can get lost.
fn nav_from(saved: &serde_json::Value) -> Vec<(Nav, bool)> {
    let mut out: Vec<(Nav, bool)> = vec![];
    for v in saved.as_array().into_iter().flatten() {
        if let Some(n) = Nav::ALL.into_iter().find(|n| Some(n.key()) == v["id"].as_str())
            && !out.iter().any(|(o, _)| *o == n)
        {
            out.push((n, v["on"].as_bool().unwrap_or(true)));
        }
    }
    for n in Nav::ALL {
        if !out.iter().any(|(o, _)| *o == n) {
            out.push((n, n.shown_at_first()));
        }
    }
    out
}

pub enum Dialog {
    Profile,
    DeleteChats(Vec<String>),
    UndoFiles(Vec<crate::review::FileChange>),
    /// The files of a commit, and the ones among them that may hold a key.
    CommitSecrets(Vec<crate::review::FileChange>, Vec<String>),
}

/// What the sidebar, the archive and the review page keep between frames.
pub struct Side {
    pub width: f32,
    width_seq: u64,
    pub profile: Profile,
    pub nav: Vec<(Nav, bool)>,
    pub dialog: Option<Dialog>,
    draft: Picture,
    draft_error: Option<String>,
    /// How many of `faces` are ready to draw.
    faces: usize,
    tab: usize,
    name_input: Entity<TextInput>,
    pub chat_input: Entity<TextInput>,
    pub renaming_chat: Option<String>,
    pub focus: FocusHandle,
    /// The row the arrow keys are on.
    pub at: Option<usize>,
    /// How many subagents are listed, for chats where that was changed.
    pub subs: HashMap<String, usize>,
    usage_seq: u64,
    pub archive: crate::view_archive::Archive,
    pub review: crate::view_review::Review,
}

pub const WIDTHS: (f32, f32, f32) = (220., 260., 480.);

impl Side {
    pub fn new(cx: &mut Context<VouyApp>) -> (Self, Vec<Subscription>) {
        let name_input = cx.new(|cx| TextInput::new("Your name", cx).translated());
        let chat_input = cx.new(|cx| TextInput::new("Chat name", cx).translated());
        let mut subs = vec![
            cx.subscribe(&name_input, |this, _, ev: &InputEvent, cx| match ev {
                InputEvent::Submit(_) => this.save_profile(cx),
                _ => cx.notify(),
            }),
            cx.subscribe(&chat_input, |this, _, ev: &InputEvent, cx| {
                if let InputEvent::Submit(_) = ev {
                    this.finish_chat_rename(cx);
                }
            }),
        ];
        let (archive, more) = crate::view_archive::Archive::new(cx);
        subs.extend(more);
        let (review, more) = crate::view_review::Review::new(cx);
        subs.extend(more);
        // The first look at the usage waits until the app is up.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(4)).await;
            loop {
                let _ = this.update(cx, |app, cx| app.refresh_usage_ring(cx));
                cx.background_executor().timer(std::time::Duration::from_secs(300)).await;
                if this.update(cx, |_, _| ()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let width = crate::db::pref("sidebar_width").and_then(|v| v.as_f64()).map_or(WIDTHS.1, |w| (w as f32).clamp(WIDTHS.0, WIDTHS.2));
        let profile = current();
        let side = Self {
            width,
            width_seq: 0,
            draft: profile.picture.clone(),
            profile,
            nav: nav_from(&crate::db::pref("sidebar_items").unwrap_or_default()),
            dialog: None,
            draft_error: None,
            faces: 0,
            tab: 0,
            name_input,
            chat_input,
            renaming_chat: None,
            focus: cx.focus_handle(),
            at: None,
            subs: HashMap::new(),
            usage_seq: 0,
            archive,
            review,
        };
        (side, subs)
    }

    fn save_nav(&self) -> Result<(), String> {
        crate::db::set_pref("sidebar_items", json!(self.nav.iter().map(|(n, on)| json!({"id": n.key(), "on": on})).collect::<Vec<_>>()))
    }
}

/// Tokens per day of the last 30 days, oldest first, in this computer's time.
fn daily_tokens() -> Vec<u64> {
    use std::io::BufRead;
    type Kept = HashMap<PathBuf, (u64, Vec<(u64, u64)>)>;
    static KEPT: std::sync::LazyLock<std::sync::Mutex<Kept>> = std::sync::LazyLock::new(Default::default);
    const DAY: u64 = 86_400_000;
    let ahead: i64 = rusqlite::Connection::open_in_memory().and_then(|c| c.query_row("SELECT (julianday('now','localtime') - julianday('now')) * 86400", [], |r| r.get::<_, f64>(0))).map(|s| s.round() as i64 * 1000).unwrap_or(0);
    let day = |ms: u64| ms.saturating_add_signed(ahead) / DAY;
    let now = crate::threads::now_ms();
    let mut out = vec![0u64; 30];
    let Ok(dirs) = std::fs::read_dir(crate::config::dir().join("sessions/v2")) else { return out };
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    for path in dirs.flatten().map(|e| e.path().join("log.jsonl")) {
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        let age = meta.modified().ok().and_then(|m| m.elapsed().ok()).map_or(0, |a| a.as_millis() as u64);
        if age > 31 * DAY {
            continue;
        }
        if kept.get(&path).is_none_or(|(len, _)| *len != meta.len()) {
            let Ok(file) = std::fs::File::open(&path) else { continue };
            let calls = std::io::BufReader::new(file)
                .lines()
                .map_while(Result::ok)
                .filter(|l| l.contains("\"model_call\""))
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(&l).ok())
                .filter_map(|v| {
                    let d = &v["data"];
                    let n = |k: &str| d[k].as_u64().unwrap_or(0);
                    (n("at_ms") > 0).then(|| (n("at_ms"), n("input_tokens") + n("output_tokens")))
                })
                .collect();
            kept.insert(path.clone(), (meta.len(), calls));
        }
        for (at, tokens) in &kept[&path].1 {
            let ago = day(now).saturating_sub(day(*at)) as usize;
            if ago < out.len() {
                out[29 - ago] += tokens;
            }
        }
    }
    out
}

fn usage_of(days: &[u64]) -> Usage {
    let today = days.last().copied().unwrap_or(0);
    let most = days.iter().copied().max().unwrap_or(0);
    let short = crate::usage::short;
    Usage {
        fraction: if most == 0 { 0. } else { today as f32 / most as f32 },
        limited: false,
        label: crate::tf!("{n} tokens today", n = short(today)),
        detail: if most == 0 { tr("No tokens used in the last 30 days.") } else { crate::tf!("A full ring is your busiest day in the last 30, {n} tokens.", n = short(most)) },
    }
}

#[derive(Clone, PartialEq)]
pub enum Act {
    Go(Nav),
    EditSidebar,
    EditProfile,
    Settings(Section),
    LastSettings,
    Themes,
    Theme(String),
}

struct Entry {
    icon: &'static str,
    label: String,
    badge: Option<&'static str>,
    detail: Option<String>,
    act: Act,
    /// A thin line above, where another kind of thing starts.
    line: bool,
}

impl Entry {
    fn new(icon: &'static str, label: &str, act: Act) -> Self {
        Self { icon, label: tr(label), badge: None, detail: None, act, line: false }
    }

    fn line(mut self) -> Self {
        self.line = true;
        self
    }

    fn detail(mut self, d: impl Into<String>) -> Self {
        self.detail = Some(d.into());
        self
    }
}

impl VouyApp {
    pub fn on_archive(&self) -> bool {
        self.settings_open && !self.ext.open && self.prefs.section == Section::Archive
    }

    /// Settings where they were left. The archive shares their place on screen
    /// but is a page of its own.
    pub fn open_settings(&mut self, cx: &mut Context<Self>) {
        let section = if self.prefs.section == Section::Archive { Section::General } else { self.prefs.section };
        self.show_settings(section, cx);
    }

    pub fn refresh_usage_ring(&mut self, cx: &mut Context<Self>) {
        self.side.usage_seq += 1;
        let seq = self.side.usage_seq;
        cx.spawn(async move |this, cx| {
            let days = cx.background_executor().spawn(async { daily_tokens() }).await;
            let _ = this.update(cx, |app, cx| {
                let usage = Some(usage_of(&days));
                if app.side.usage_seq == seq && app.side.profile.usage != usage {
                    app.side.profile.usage = usage;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn set_sidebar_width(&mut self, width: f32, cx: &mut Context<Self>) {
        let width = width.clamp(WIDTHS.0, WIDTHS.2).round();
        if width == self.side.width {
            return;
        }
        self.side.width = width;
        self.side.width_seq += 1;
        let seq = self.side.width_seq;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
            let _ = this.update(cx, |app, _| {
                if app.side.width_seq == seq {
                    let _ = crate::db::set_pref("sidebar_width", json!(app.side.width));
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub fn open_side_menu(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_pos = None;
        self.side.at = None;
        if self.menu.as_deref() == Some(key) {
            self.menu = None;
        } else {
            self.menu = Some(key.into());
            window.focus(&self.side.focus, cx);
        }
        cx.notify();
    }

    fn close_side_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        self.side.at = None;
        self.pending_composer_focus = true;
        cx.notify();
    }

    pub fn go_nav(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        match nav {
            Nav::New => self.new_thread(cx),
            Nav::Search => self.start_search(window, cx),
            Nav::Attention => self.show_attention(cx),
            Nav::Tides => {
                self.attention_open = false;
                self.settings_open = false;
                self.show_tides(cx);
            }
            Nav::Crew => {
                self.attention_open = false;
                self.settings_open = false;
                self.open_crew(cx);
            }
            Nav::Glide => {
                self.attention_open = false;
                self.settings_open = false;
                self.open_glide(cx);
            }
            Nav::Extensions => {
                self.attention_open = false;
                self.show_extensions(crate::view_extensions::Tab::Connectors, cx);
            }
            Nav::Memory => {
                self.attention_open = false;
                self.show_settings(Section::Memory, cx);
            }
            Nav::Archive => self.show_archive(cx),
        }
    }

    fn side_act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        self.side.at = None;
        match act {
            Act::Go(nav) => self.go_nav(nav, window, cx),
            Act::EditSidebar => self.menu = Some("nav-edit".into()),
            Act::Themes => self.menu = Some("profile-theme".into()),
            Act::Theme(key) => Theme::apply(&key, cx),
            Act::EditProfile => {
                self.menu = None;
                self.edit_profile(window, cx);
            }
            Act::Settings(section) => {
                self.attention_open = false;
                self.show_settings(section, cx);
            }
            Act::LastSettings => {
                self.attention_open = false;
                self.open_settings(cx);
            }
        }
        cx.notify();
    }

    fn more_entries(&self) -> Vec<Entry> {
        let mut out: Vec<Entry> = self
            .side
            .nav
            .iter()
            .filter(|(n, on)| !on && n.available())
            .map(|(n, _)| {
                let (ic, label) = n.look();
                let mut e = Entry::new(ic, label, Act::Go(*n));
                if matches!(n, Nav::Crew | Nav::Glide) {
                    e.badge = Some("Beta");
                }
                if *n == Nav::Archive && !self.archived.is_empty() {
                    e.detail = Some(self.archived.len().to_string());
                }
                e
            })
            .collect();
        let edit = Entry::new("sliders", "Edit sidebar...", Act::EditSidebar);
        out.push(if out.is_empty() { edit } else { edit.line() });
        out
    }

    fn profile_entries(&self) -> Vec<Entry> {
        let m = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" };
        vec![
            Entry::new("user-account", "Edit profile", Act::EditProfile),
            Entry::new("settings", "Settings", Act::LastSettings).detail(format!("{m},")).line(),
            Entry::new("s-usage", "Usage", Act::Settings(Section::Usage)),
            Entry::new("s-appearance", "Theme", Act::Settings(Section::Appearance)),
            Entry::new("s-shortcuts", "Shortcuts", Act::Settings(Section::Shortcuts)).detail(format!("{m}/")),
        ]
    }

    fn theme_entries(&self) -> Vec<Entry> {
        let mut out = vec![Entry::new("laptop", "Match system", Act::Theme("system".into()))];
        out.extend(crate::theme::PRESETS.iter().map(|p| Entry::new("circle", p.label, Act::Theme(p.key.into()))));
        out.push(Entry::new("sliders", "More looks", Act::Settings(Section::Appearance)).line());
        out
    }

    /// The rows of a menu. `live` is off for one that waits behind its submenu.
    fn entry_list(&self, id: &'static str, width: f32, entries: Vec<Entry>, live: bool, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = *Theme::get(cx);
        let mut panel = div().id(id).w(px(width)).max_h(px(440.)).overflow_y_scroll().flex_none().p(px(5.)).rounded(px(14.)).bg(menu_fill(&t));
        let pref = Theme::pref();
        for (i, e) in entries.into_iter().enumerate() {
            let act = e.act;
            if e.line {
                panel = panel.child(div().h(px(1.)).mx(px(8.)).my(px(4.)).bg(t.hover));
            }
            let on = if live { self.side.at == Some(i) } else { act == Act::Themes };
            let click = act.clone();
            let mut row = div()
                .id((id, i))
                .h(px(28.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(9.))
                .rounded(px(9.))
                .cursor_pointer()
                .text_size(px(13.))
                .text_color(t.text)
                .when(on, |d| d.bg(t.hover))
                .hover(|s| s.bg(t.hover))
                .on_click(cx.listener(move |this, _, window, cx| this.side_act(click.clone(), window, cx)));
            if act == Act::EditProfile {
                let p = &self.side.profile;
                let used = p.usage.as_ref().map(|u| u.label.clone());
                row = row
                    .h(px(42.))
                    .px(px(6.))
                    .child(avatar(&p.picture, &p.name, 30., cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().line_height(px(17.)).font_weight(gpui::FontWeight::MEDIUM).child(p.name.clone()))
                            .child(div().truncate().text_size(px(11.5)).line_height(px(15.)).text_color(t.muted).child(match used {
                                Some(u) => format!("{} · {u}", p.role),
                                None => p.role.clone(),
                            })),
                    )
                    .child(icon("edit", 14., t.muted))
                    .tooltip(tip(tr("Edit profile")));
                panel = panel.child(row);
                continue;
            }
            row = match &act {
                Act::Theme(key) => match crate::theme::PRESETS.iter().find(|p| p.key == key) {
                    Some(p) => row.child(div().size(px(16.)).flex().flex_none().items_center().justify_center().child(swatch(p, &t))),
                    None => row.child(icon(e.icon, 16., t.soft)),
                },
                _ => row.child(icon(e.icon, 16., t.soft)),
            };
            row = row
                .child(div().min_w_0().truncate().child(e.label))
                .children(e.badge.map(|b| div().h(px(17.)).px(px(6.)).flex().flex_none().items_center().rounded_full().bg(t.hover).text_size(px(11.)).text_color(t.muted).child(tr(b))))
                .child(div().flex_1())
                .children(e.detail.map(|d| div().flex_none().text_size(px(12.)).text_color(t.muted).child(d)));
            if act == Act::Themes {
                row = row.children(crate::theme::PRESETS.iter().find(|p| p.key == pref).map(|p| swatch(p, &t))).child(icon("chevron-right", 11., t.muted));
            }
            if matches!(&act, Act::Theme(key) if *key == pref) {
                row = row.child(icon("check", 13., t.text));
            }
            panel = panel.child(row);
        }
        panel
    }

    /// One menu, or a menu with its submenu beside it, steered from the keyboard.
    fn steered(&self, acts: Vec<Act>, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id("side-menu")
            .flex()
            .items_end()
            .gap(px(5.))
            .occlude()
            .track_focus(&self.side.focus)
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                let n = acts.len();
                let sub = this.menu.as_deref() == Some("profile-theme");
                match ev.keystroke.key.as_str() {
                    "escape" | "left" if sub => {
                        this.menu = Some("profile".into());
                        this.side.at = Some(3);
                    }
                    "escape" => this.close_side_menu(cx),
                    "down" => this.side.at = Some(this.side.at.map_or(0, |i| (i + 1) % n)),
                    "up" => this.side.at = Some(this.side.at.map_or(n - 1, |i| (i + n - 1) % n)),
                    "right" if this.side.at.is_some_and(|i| acts[i] == Act::Themes) => this.side_act(Act::Themes, window, cx),
                    "enter" | "space" => {
                        if let Some(act) = this.side.at.and_then(|i| acts.get(i).cloned()) {
                            this.side_act(act, window, cx);
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_side_menu(cx)))
    }

    pub fn render_more_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = match self.menu.as_deref() {
            Some("nav-more") => {
                let entries = self.more_entries();
                self.steered(entries.iter().map(|e| e.act.clone()).collect(), cx).child(self.entry_list("nav-more-list", 196., entries, true, cx))
            }
            Some("nav-edit") => self.edit_sidebar(cx),
            _ => return None,
        };
        Some(gpui::deferred(gpui::anchored().snap_to_window_with_margin(px(8.)).child(appear("nav-more-pop", div().child(panel), -4.))).priority(2).into_any_element())
    }

    fn move_nav(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        // `from` and `to` count the entries this build has, not the hidden betas.
        let rows: Vec<usize> = (0..self.side.nav.len()).filter(|i| self.side.nav[*i].0.available()).collect();
        let (Some(&a), Some(&b)) = (rows.get(from), rows.get(to)) else { return };
        let item = self.side.nav.remove(a);
        self.side.nav.insert(b, item);
        self.side.at = Some(to);
        self.keep_nav(cx);
    }

    fn flip_nav(&mut self, nav: Nav, cx: &mut Context<Self>) {
        if let Some(e) = self.side.nav.iter_mut().find(|(n, _)| *n == nav) {
            e.1 = !e.1;
        }
        self.keep_nav(cx);
    }

    fn keep_nav(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = self.side.save_nav() {
            self.engine_error = Some(e);
        }
        cx.notify();
    }

    fn edit_sidebar(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = *Theme::get(cx);
        let rows: Vec<(Nav, bool)> = self.side.nav.iter().copied().filter(|(n, _)| n.available()).collect();
        let n = rows.len();
        let navs: Vec<Nav> = rows.iter().map(|r| r.0).collect();
        let list = rows.into_iter().enumerate().map(|(i, (nav, on))| {
            let (ic, label) = nav.look();
            div()
                .id(("nav-edit", i))
                .h(px(34.))
                .px(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(10.))
                .when(self.side.at == Some(i), |d| d.bg(t.selected))
                .hover(|s| s.bg(t.hover))
                .cursor_grab()
                .child(icon("grip", 15., t.faint))
                .child(icon(ic, 16., if on { t.soft } else { t.faint }))
                .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).text_color(if on { t.text } else { t.faint }).child(tr(label)))
                .child(
                    div()
                        .id(("nav-eye", i))
                        .size(px(26.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .cursor_pointer()
                        .hover(|s| s.bg(t.hover))
                        .tooltip(tip(tr(if on { "Hide" } else { "Show" })))
                        .child(icon(if on { "eye" } else { "eye-off" }, 16., if on { t.soft } else { t.faint }))
                        .on_click(cx.listener(move |this, _, _, cx| this.flip_nav(nav, cx))),
                )
                .on_drag(DragNav(i, tr(label)), |d: &DragNav, _, _, cx| cx.new(|_| DragNav(d.0, d.1.clone())))
                .drag_over::<DragNav>(move |s, _, _, _| s.bg(t.selected))
                .on_drop(cx.listener(move |this, d: &DragNav, _, cx| this.move_nav(d.0, i, cx)))
        });
        div()
            .id("nav-edit-panel")
            .w(px(264.))
            .p(px(8.))
            .rounded(px(18.))
            .bg(menu_fill(&t))
            .occlude()
            .track_focus(&self.side.focus)
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                let at = this.side.at;
                match (ev.keystroke.key.as_str(), at) {
                    ("escape", _) => this.close_side_menu(cx),
                    ("up", Some(i)) if ev.keystroke.modifiers.alt => this.move_nav(i, i.saturating_sub(1), cx),
                    ("down", Some(i)) if ev.keystroke.modifiers.alt => this.move_nav(i, (i + 1).min(n - 1), cx),
                    ("down", _) => this.side.at = Some(at.map_or(0, |i| (i + 1) % n)),
                    ("up", _) => this.side.at = Some(at.map_or(n - 1, |i| (i + n - 1) % n)),
                    ("enter" | "space", Some(i)) => this.flip_nav(navs[i], cx),
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_side_menu(cx)))
            .child(div().px(px(6.)).pt(px(4.)).pb(px(8.)).flex().items_center().child(div().flex_1().text_size(px(13.)).font_weight(gpui::FontWeight::MEDIUM).text_color(t.text).child(tr("Edit sidebar"))).child(
                div().id("nav-reset").px(px(6.)).cursor_pointer().text_size(px(12.)).text_color(t.muted).hover(|s| s.text_color(t.text)).child(tr("Reset")).on_click(cx.listener(|this, _, _, cx| {
                    this.side.nav = nav_from(&serde_json::Value::Null);
                    this.keep_nav(cx);
                })),
            ))
            .children(list)
            .child(div().px(px(6.)).pt(px(8.)).pb(px(2.)).text_size(px(11.5)).line_height(px(16.)).text_color(t.muted).child(tr(if cfg!(target_os = "macos") { "Drag to reorder, or hold Option and use the arrow keys. Space shows or hides." } else { "Drag to reorder, or hold Alt and use the arrow keys. Space shows or hides." })))
    }

    pub fn render_profile_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = crate::theme::sidebar_palette(cx);
        let p = &self.side.profile;
        let open = matches!(self.menu.as_deref(), Some("profile" | "profile-theme"));
        let sub = self.menu.as_deref() == Some("profile-theme");
        let menu = open.then(|| {
            let (main, themes) = (self.profile_entries(), self.theme_entries());
            let acts = if sub { &themes } else { &main }.iter().map(|e| e.act.clone()).collect();
            self.steered(acts, cx).child(self.entry_list("profile-list", (self.side.width - 16.).clamp(216., 260.), main, !sub, cx)).when(sub, |d| d.child(self.entry_list("theme-list", 184., themes, true, cx)))
        });
        let ring = p.usage.clone().map(|u| {
            let text = format!("{}\n{}", u.label, u.detail);
            div()
                .id("usage-ring")
                .size(px(30.))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded_full()
                .hover(|s| s.bg(t.hover))
                .tooltip(move |_, cx| cx.new(|_| Note(text.clone())).into())
                .child(crate::ui::ring::ring(u.fraction, 16., t.line_strong, if u.limited && u.fraction > 0.85 { t.danger } else { t.muted }))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.attention_open = false;
                    this.show_settings(Section::Usage, cx);
                }))
        });
        div()
            .relative()
            .child(
                div()
                    .id("profile-row")
                    .h(px(46.))
                    .pl(px(7.))
                    .pr(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(14.))
                    .cursor_pointer()
                    .when(open, |d| d.bg(t.selected))
                    .when(!open, |d| d.hover(|s| s.bg(t.hover)))
                    .child(avatar(&p.picture, &p.name, 30., cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().text_size(px(13.)).line_height(px(17.)).font_weight(gpui::FontWeight::MEDIUM).text_color(t.text).child(p.name.clone()))
                            .child(div().truncate().text_size(px(11.5)).line_height(px(15.)).text_color(t.muted).child(p.role.clone())),
                    )
                    .children(ring)
                    // The menu closes on the press, so the click must not open it again.
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if !open {
                            this.menu = None;
                            this.open_side_menu("profile", window, cx);
                        }
                    })),
            )
            .children(menu.map(|m| div().absolute().top_0().left_0().child(gpui::deferred(gpui::anchored().anchor(gpui::Anchor::BottomLeft).snap_to_window_with_margin(px(8.)).child(div().pb(px(6.)).child(appear("profile-pop", div().child(m), 4.)))).priority(2))))
            .into_any_element()
    }

    pub fn edit_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.side.draft = self.side.profile.picture.clone();
        self.side.draft_error = None;
        self.side.tab = match self.side.draft {
            Picture::Look(_) => 0,
            Picture::Initial(_) => 1,
            Picture::Image(_) => 2,
        };
        // Each render takes a moment to unpack, so they arrive one after another.
        if self.side.faces == 0 {
            cx.spawn(async move |this, cx| {
                for (i, look) in faces().into_iter().enumerate() {
                    cx.background_executor().spawn(async move { head(look, 96) }).await;
                    let _ = this.update(cx, |app, cx| {
                        app.side.faces = i + 1;
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        let name = self.side.profile.name.clone();
        self.side.name_input.update(cx, |i, cx| i.set_text(name, cx));
        self.side.dialog = Some(Dialog::Profile);
        self.pending_composer_focus = false;
        window.focus(&self.side.name_input.focus_handle(cx), cx);
        cx.notify();
    }

    fn save_profile(&mut self, cx: &mut Context<Self>) {
        let name = self.side.name_input.read(cx).text().trim().to_string();
        match crate::db::set_pref("profile", json!({"name": name, "picture": picture_value(&self.side.draft)})) {
            Ok(()) => {
                let usage = self.side.profile.usage.take();
                self.side.profile = Profile { usage, ..current() };
                self.close_dialog(cx);
            }
            Err(e) => self.side.draft_error = Some(e),
        }
        cx.notify();
    }

    fn pick_profile_image(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(tr("Choose").into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(from) = paths.first().cloned() else { return };
            let made = cx.background_executor().spawn(async move { square_picture(&from, "profile") }).await;
            let _ = this.update(cx, |app, cx| {
                match made {
                    Ok(p) => {
                        app.side.draft = Picture::Image(p);
                        app.side.draft_error = None;
                    }
                    Err(e) => app.side.draft_error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn ask(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.menu_pos = None;
        self.side.dialog = Some(dialog);
        self.pending_composer_focus = false;
        window.focus(&self.side.focus, cx);
        cx.notify();
    }

    fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.side.dialog = None;
        self.pending_composer_focus = true;
        cx.notify();
    }

    pub(crate) fn confirm_dialog(&mut self, cx: &mut Context<Self>) {
        match self.side.dialog.take() {
            Some(Dialog::DeleteChats(ids)) => self.delete_chats(ids, cx),
            Some(Dialog::UndoFiles(files)) => self.review_undo(files, cx),
            Some(Dialog::CommitSecrets(files, _)) => self.review_commit_files(files, true, cx),
            Some(Dialog::Profile) => self.save_profile(cx),
            None => {}
        }
        self.pending_composer_focus = true;
        cx.notify();
    }

    /// The box in the middle of the window, over everything else.
    pub fn render_side_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *Theme::get(cx);
        let ask = |title: String, text: String, more: Option<AnyElement>, yes: String, cx: &mut Context<Self>| {
            div()
                .w(px(380.))
                .p(px(22.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().text_size(px(16.)).font_weight(gpui::FontWeight::MEDIUM).text_color(t.text).child(title))
                .child(div().text_size(px(13.)).line_height(px(19.)).text_color(t.muted).child(text))
                .child(
                    div()
                        .pt(px(12.))
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(button("ask-no", tr("Cancel"), false, cx).on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))))
                        .children(more)
                        .child(div().id("ask-yes").h(px(30.)).px(px(14.)).flex().items_center().rounded_full().cursor_pointer().bg(t.danger.opacity(0.18)).hover(|s| s.bg(t.danger.opacity(0.28))).text_size(px(13.)).font_weight(gpui::FontWeight::MEDIUM).text_color(t.danger).child(yes).on_click(cx.listener(|this, _, _, cx| this.confirm_dialog(cx)))),
                )
        };
        let body = match self.side.dialog.as_ref()? {
            Dialog::Profile => self.profile_dialog(cx),
            Dialog::DeleteChats(ids) => {
                let one = ids.len() == 1;
                ask(
                    if one { tr("Delete this chat?") } else { crate::tf!("Delete {n} chats?", n = ids.len()) },
                    match self.chat_title(&ids[0]).filter(|_| one) {
                        Some(name) => crate::tf!("\"{name}\" is removed from this computer with its subagents. This cannot be undone.", name = name),
                        None => tr("They are removed from this computer with their subagents. This cannot be undone."),
                    },
                    None,
                    if one { tr("Delete") } else { crate::tf!("Delete {n} chats", n = ids.len()) },
                    cx,
                )
            }
            Dialog::UndoFiles(files) => ask(
                if files.len() == 1 { tr("Undo the changes in this file?") } else { crate::tf!("Undo the changes in {n} files?", n = files.len()) },
                match &files[..] {
                    [f] => crate::tf!("{file} goes back to the last commit. Vouy keeps a copy of it as it is now.", file = f.path),
                    _ => tr("They go back to the last commit. Vouy keeps a copy of them as they are now."),
                },
                None,
                tr("Undo changes"),
                cx,
            ),
            Dialog::CommitSecrets(files, secret) => {
                let rest: Vec<_> = files.iter().filter(|f| !secret.contains(&f.path)).cloned().collect();
                let names = secret.iter().take(6).cloned().chain((secret.len() > 6).then(|| "...".to_string())).collect::<Vec<_>>().join("\n");
                let more = (!rest.is_empty()).then(|| {
                    button("ask-rest", tr("Leave them out"), false, cx)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_dialog(cx);
                            this.review_commit_files(rest.clone(), true, cx);
                        }))
                        .into_any_element()
                });
                ask(
                    tr("Commit files that may hold keys?"),
                    crate::tf!("Everyone who can read the project could read them too:\n{files}", files = names),
                    more,
                    tr("Commit anyway"),
                    cx,
                )
            }
        };
        let mut veil = t.canvas;
        veil.a = 0.6;
        Some(
            div()
                .id("side-dialog")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(veil)
                .occlude()
                .track_focus(&self.side.focus)
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| match ev.keystroke.key.as_str() {
                    "escape" => {
                        cx.stop_propagation();
                        this.close_dialog(cx);
                    }
                    // Enter sent the commit, so it must not also say yes to this.
                    "enter" if !matches!(this.side.dialog, Some(Dialog::Profile | Dialog::CommitSecrets(..))) => {
                        cx.stop_propagation();
                        this.confirm_dialog(cx);
                    }
                    _ => {}
                }))
                .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)))
                .child(appear("side-dialog-in", div().id("side-dialog-box").max_h(px(640.)).max_w_full().overflow_y_scroll().rounded(px(24.)).bg(t.menu).occlude().on_click(|_, _, cx| cx.stop_propagation()).child(body), 8.))
                .into_any_element(),
        )
    }

    fn profile_dialog(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = *Theme::get(cx);
        let draft = &self.side.draft;
        let name = self.side.name_input.read(cx).text().to_string();
        let tab = self.side.tab;
        let tabs = div().p(px(3.)).flex().rounded_full().bg(t.field).children(["Vouy", "Letter", "Picture"].into_iter().enumerate().map(|(i, label)| {
            div()
                .id(("pf-tab", i))
                .h(px(28.))
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .text_size(px(12.5))
                .text_color(if tab == i { t.text } else { t.muted })
                .when(tab == i, |d| d.bg(t.selected))
                .hover(|s| s.text_color(t.text))
                .child(tr(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.side.tab = i;
                    cx.notify();
                }))
        }));
        let choices: AnyElement = match tab {
            0 => {
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .children(faces().into_iter().enumerate().map(|(i, look)| {
                        let pic = Picture::Look(look.into());
                        let on = *draft == pic;
                        div()
                            .id(("pf-look", i))
                            .p(px(3.))
                            .rounded_full()
                            .cursor_pointer()
                            .when(on, |d| d.bg(t.text))
                            .when(!on, |d| d.hover(|s| s.bg(t.selected)))
                            .child(div().size(px(42.)).rounded_full().bg(t.menu).when(i < self.side.faces, |d| d.child(avatar(&pic, "", 42., cx))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.side.draft = pic.clone();
                                cx.notify();
                            }))
                    }))
                    .into_any_element()
            }
            1 => div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .children(LETTER_COLORS.into_iter().enumerate().map(|(i, c)| {
                    let pic = Picture::Initial(c);
                    let on = *draft == pic;
                    div()
                        .id(("pf-letter", i))
                        .p(px(3.))
                        .rounded_full()
                        .cursor_pointer()
                        .when(on, |d| d.bg(t.text))
                        .when(!on, |d| d.hover(|s| s.bg(t.selected)))
                        .child(avatar(&pic, &name, 42., cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.side.draft = pic.clone();
                            cx.notify();
                        }))
                }))
                .into_any_element(),
            _ => div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(10.))
                .py(px(14.))
                .child(button("pf-pick", tr("Choose a picture"), false, cx).on_click(cx.listener(|this, _, _, cx| this.pick_profile_image(cx))))
                .child(div().text_size(px(12.)).text_color(t.muted).child(tr("It is cropped to a square and stays on this computer.")))
                .into_any_element(),
        };
        div()
            .w(px(436.))
            .p(px(22.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(18.))
                    .child(avatar(draft, &name, 88., cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(div().text_size(px(12.5)).text_color(t.muted).child(tr("Name")))
                            .child(crate::ui::field(&self.side.name_input, cx))
                            .child(div().text_size(px(12.)).text_color(t.muted).child(self.side.profile.role.clone())),
                    ),
            )
            .child(tabs)
            .child(div().min_h(px(112.)).child(choices))
            .children(self.side.draft_error.clone().map(|e| div().text_size(px(12.5)).text_color(t.danger).child(e)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("pf-cancel", tr("Cancel"), false, cx).on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))))
                    .child(button("pf-save", tr("Save"), true, cx).on_click(cx.listener(|this, _, _, cx| this.save_profile(cx)))),
            )
    }

    pub fn chat_title(&self, id: &str) -> Option<String> {
        self.projects.iter().chain(&self.side.archive.projects).flat_map(|p| &p.threads).find(|t| t.id == id).map(|t| t.title.clone())
    }

    pub fn start_chat_rename(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.menu_pos = None;
        let title = self.chat_title(&id).unwrap_or_default();
        self.side.renaming_chat = Some(id);
        self.side.chat_input.update(cx, |i, cx| i.set_text(title, cx));
        self.pending_composer_focus = false;
        window.focus(&self.side.chat_input.focus_handle(cx), cx);
        cx.notify();
    }

    pub fn stop_chat_rename(&mut self, cx: &mut Context<Self>) {
        if self.side.renaming_chat.take().is_some() {
            self.pending_composer_focus = true;
            cx.notify();
        }
    }

    pub fn finish_chat_rename(&mut self, cx: &mut Context<Self>) {
        let title = self.side.chat_input.read(cx).text().split_whitespace().collect::<Vec<_>>().join(" ");
        let Some(id) = self.side.renaming_chat.take() else { return };
        self.pending_composer_focus = true;
        cx.notify();
        if title.is_empty() || self.chat_title(&id).as_deref() == Some(title.as_str()) {
            return;
        }
        let mut cwd = self.cwd.clone();
        for t in self.projects.iter_mut().flat_map(|p| &mut p.threads).filter(|t| t.id == id) {
            t.title.clone_from(&title);
            cwd = crate::worktrees::live_cwd(&t.workspace);
        }
        // The engine owns the name of a chat. One that has the chat open is asked
        // directly, else a short-lived one opens it.
        let open: Option<Arc<crate::engine::Engine>> = self.sessions.get_mut(&id).map(|s| {
            s.title = Some(title.clone());
            s.engine.clone()
        });
        let spare = open.is_none().then(|| self.spawn_engine_in(cwd.clone(), cx));
        cx.spawn(async move |this, cx| {
            let done = async {
                let engine = match (open, spare) {
                    (Some(e), _) => e,
                    (None, Some(start)) => {
                        let e = start.await?;
                        e.request("session/load", json!({"sessionId": id, "cwd": cwd, "mcpServers": []})).await?;
                        e
                    }
                    (None, None) => return Err(String::new()),
                };
                engine.request("_vouy/session/rename", json!({"sessionId": id, "title": title})).await
            }
            .await;
            if let Err(e) = done {
                let _ = this.update(cx, |app, cx| {
                    app.engine_error = Some(if e.is_empty() { tr("Could not rename this chat") } else { e });
                    app.refresh_threads();
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

/// Menus in the sidebar lie on glass, so they take the page's own color in light
/// themes and a clearly lighter one in dark themes.
fn menu_fill(t: &Theme) -> gpui::Hsla {
    if t.is_dark() { t.menu.blend(gpui::white().opacity(0.055)) } else { t.canvas }
}

fn swatch(p: &crate::theme::Preset, t: &Theme) -> gpui::Div {
    div().size(px(14.)).flex_none().p(px(1.)).rounded_full().bg(t.line_strong).child(div().size_full().rounded_full().bg(gpui::rgb(p.bg)).flex().items_center().justify_center().child(div().size(px(5.)).rounded_full().bg(gpui::rgb(p.accent))))
}

struct DragNav(usize, String);

impl gpui::Render for DragNav {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        div().px(px(12.)).py(px(7.)).rounded(px(10.)).bg(t.selected).text_size(px(13.)).text_color(t.text).child(self.1.clone())
    }
}

/// A tooltip that wraps, for more than a word or two.
pub struct Note(pub String);

impl gpui::Render for Note {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let mut lines = self.0.lines();
        div()
            .max_w(px(280.))
            .px(px(11.))
            .py(px(8.))
            .rounded(px(11.))
            .bg(t.menu)
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(div().text_size(px(12.5)).text_color(t.text).child(SharedString::from(lines.next().unwrap_or_default().to_string())))
            .children(lines.map(|l| div().text_size(px(12.)).line_height(px(17.)).text_color(t.muted).child(l.to_string())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_order_survives_unknown_and_missing_entries() {
        let first = nav_from(&serde_json::Value::Null);
        assert_eq!(first.len(), Nav::ALL.len());
        assert!(first.contains(&(Nav::Extensions, false)) && first.contains(&(Nav::New, true)));
        let saved = json!([{"id": "tides", "on": false}, {"id": "egg", "on": true}, {"id": "tides", "on": true}, {"id": "archive", "on": true}]);
        let got = nav_from(&saved);
        assert_eq!(&got[..2], &[(Nav::Tides, false), (Nav::Archive, true)]);
        assert_eq!(got.len(), Nav::ALL.len());
    }

    #[test]
    fn pictures_round_trip_and_fall_back() {
        for p in [Picture::Look("fur-pink+crown".into()), Picture::Initial(0x3b82f6)] {
            assert_eq!(picture_from(&picture_value(&p)), p);
        }
        assert_eq!(picture_from(&json!({"kind": "image", "value": "/no/such.png"})), Picture::Look("vouy".into()));
        assert_eq!(picture_from(&json!({"kind": "look", "value": "../x"})), Picture::Look("vouy".into()));
    }

    #[test]
    fn a_picture_becomes_a_small_square() {
        let dir = std::env::temp_dir().join(format!("vouy-square-{}-{}", std::process::id(), crate::threads::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("wide.png");
        image::RgbaImage::from_fn(900, 300, |x, _| if (300..600).contains(&x) { image::Rgba([0, 200, 0, 255]) } else { image::Rgba([200, 0, 0, 255]) }).save(&src).unwrap();
        let made = image::open(square_into(&src, &dir.join("out")).unwrap()).unwrap().into_rgba8();
        assert_eq!(made.dimensions(), (256, 256));
        assert_eq!(made.get_pixel(128, 128).0, [0, 200, 0, 255]);
        std::fs::write(dir.join("text.png"), "not a picture").unwrap();
        assert!(square_into(&dir.join("text.png"), &dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_ring_measures_today_against_the_busiest_day() {
        let mut days = vec![0; 30];
        assert_eq!(usage_of(&days).fraction, 0.);
        days[10] = 400;
        days[29] = 100;
        assert_eq!(usage_of(&days).fraction, 0.25);
    }
}
