use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc;
use base64::Engine as _;
use gpui::{AppContext, Context, Entity, PathPromptOptions, ScrollHandle, Subscription, Window};
use serde_json::json;

use crate::engine::{Engine, Incoming};
use crate::session::{ConfigOption, Item, Permission, Session};
use crate::threads::{self, Project, Thread};
use crate::ui::text_input::{InputEvent, TextInput};
use crate::view_settings::Prefs;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RightTab {
    Review,
    Files,
    Browser,
    Simulator,
    Folios,
    Tasks,
    Memory,
    /// A project file open in its own page.
    Studio(u32),
}

#[derive(Clone)]
pub struct GitChange {
    pub path: String,
    pub status: String,
    pub adds: usize,
    pub dels: usize,
}

#[derive(Debug, Default, PartialEq, Eq)]
enum ComposerChrome {
    #[default]
    Empty,
    Text,
    Slash(String),
    Mention(String),
    Dollar(String),
}

fn composer_chrome(text: &str) -> ComposerChrome {
    if text.is_empty() {
        ComposerChrome::Empty
    } else if let Some(query) = text.strip_prefix('/').filter(|q| !q.contains(' ')) {
        ComposerChrome::Slash(query.to_lowercase())
    } else if let Some((before, query)) = text.rsplit_once('@')
        && (before.is_empty() || before.ends_with(' ') || before.ends_with('\n')) && !query.contains(' ')
    {
        ComposerChrome::Mention(query.to_lowercase())
    } else if let Some((before, query)) = text.rsplit_once('$')
        && (before.is_empty() || before.ends_with(' ') || before.ends_with('\n')) && !query.contains(' ')
    {
        ComposerChrome::Dollar(query.to_lowercase())
    } else {
        ComposerChrome::Text
    }
}

fn draft_writer() -> std::sync::mpsc::Sender<(String, String)> {
    let (tx, rx) = std::sync::mpsc::channel::<(String, String)>();
    std::thread::spawn(move || {
        while let Ok((cwd, text)) = rx.recv() {
            let mut drafts = HashMap::from([(cwd, text)]);
            std::thread::sleep(Duration::from_millis(180));
            drafts.extend(rx.try_iter());
            for (cwd, text) in drafts {
                let _ = crate::db::set_draft(&cwd, &text);
            }
        }
    });
    tx
}

pub struct VouyApp {
    pub input: Entity<TextInput>,
    pub projects: Vec<Project>,
    pub projects_hidden: bool,
    pub sky_origin: std::rc::Rc<std::cell::Cell<gpui::Point<gpui::Pixels>>>,
    pub sky_hover: Option<(f32, f32, Instant)>,
    pub sky_wave: Option<(f32, f32, Instant)>,
    pub glyph_cache: crate::backdrop::GlyphCache,
    pub setup_langs: bool,
    pub wave_clock: Instant,
    pub pixel_active: bool,
    pub backdrop_idx: usize,
    pub idea_offset: usize,
    pub collapsed: HashSet<String>,
    pub(crate) collapsed_subthreads: HashSet<String>,
    pub expanded: HashSet<String>,
    pub sessions: HashMap<String, Session>,
    pub active: Option<String>,
    pub cwd: String,
    pub sidebar: bool,
    pub right_panel: bool,
    pub right_tab: RightTab,
    pub open_tabs: Vec<RightTab>,
    pub right_width: f32,
    pub right_anim: Option<(Instant, bool)>,
    pub right_resizing: bool,
    pub git_changes: Vec<GitChange>,
    pub git_cwd: String,
    pub(crate) git_revision: u64,
    pub(crate) git_branch: Option<String>,
    pub(crate) git_branches: Vec<String>,
    pub(crate) branch_input: Entity<TextInput>,
    pub(crate) commit_input: Entity<TextInput>,
    pub(crate) commit_status: Option<String>,
    pub(crate) git_status_msg: Option<String>,
    pub(crate) project_hints: Vec<(String, String)>,
    pub(crate) pending_composer_focus: bool,
    pub file_search: Entity<TextInput>,
    pub expanded_dirs: HashSet<String>,
    pub dir_cache: HashMap<String, Vec<(String, bool)>>,
    pub viewing_file: Option<(String, String)>,
    pub(crate) studio: crate::studio::Studio,
    pub(crate) viewing_office: Option<crate::office_preview::OfficeDoc>,
    pub preview_id: Option<i64>,
    pub preview_url: Entity<TextInput>,
    pub answer_input: Entity<TextInput>,
    pub preview_loaded: String,
    /// The page's newest picture, where the window draws the page itself.
    #[cfg(target_os = "linux")]
    pub(crate) preview_image: Option<std::sync::Arc<gpui::RenderImage>>,
    #[cfg(target_os = "linux")]
    pub(crate) preview_focus: gpui::FocusHandle,
    pub preview_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    pub(crate) last_preview_sync: Option<(gpui::Bounds<gpui::Pixels>, std::time::Instant)>,
    pub preview_state: crate::preview::PreviewState,
    pub preview_inspect: bool,
    pub preview_console_open: bool,
    pub preview_console: Vec<String>,
    pub preview_errors: usize,
    pub folios: Vec<crate::folios::Folio>,
    pub active_folio: Option<String>,
    pub folio_scope: String,
    pub folio_editing: bool,
    pub folio_source_view: bool,
    pub folio_slide: usize,
    pub folio_edit_input: Entity<TextInput>,

    pub sim_devices: Vec<crate::ios_sim::SimDevice>,
    pub sim_selected: Option<String>,
    pub sim_frame: Option<Arc<gpui::Image>>,
    pub sim_shots: Vec<std::path::PathBuf>,
    pub sim_busy: bool,
    pub sim_polling: bool,
    pub sim_error: Option<String>,
    pub menu: Option<String>,
    pub menu_pos: Option<gpui::Point<gpui::Pixels>>,
    pub open_tools: HashSet<String>,
    pub engine_error: Option<String>,
    pub update: crate::update::State,
    pub nav_back: Vec<Place>,
    pub nav_fwd: Vec<Place>,
    pub nav_lock: bool,
    pub err_timer: Option<String>,
    pub awake: Option<crate::config::Awake>,
    pub scroll: ScrollHandle,
    pub(crate) smooth_scroll: crate::ui::smooth_scroll::SmoothScroll,
    pub(crate) sub: crate::view_subchat::SubChats,
    pub(crate) sidebar_scroll: crate::ui::smooth_scroll::SmoothScroll,
    pub last_config: Vec<ConfigOption>,
    pub(crate) reload: Option<crate::reload::Reload>,
    pub(crate) modes_before: HashMap<String, String>,
    pub(crate) mode_picks_waiting: usize,
    pub search: Entity<TextInput>,
    pub rename_input: Entity<TextInput>,
    pub renaming: Option<String>,
    pub shown_turns: std::collections::HashMap<String, usize>,
    pub searching: bool,
    pub settings_open: bool,
    pub(crate) attention_open: bool,
    pub(crate) attention: gpui::Entity<crate::view_attention::AttentionState>,
    pub prefs: Prefs,
    pub ext: crate::view_extensions::Ext,
    pub tides: crate::view_tides::Tides,
    pub crew: crate::view_crew::CrewState,
    pub glide: crate::view_glide::GlideState,
    /// Tasks whose engine is still reading them, and what to send once they are open.
    pub opening: HashMap<String, Option<String>>,
    /// The task as its new engine tells it, by engine. Shown in one go when complete.
    replays: HashMap<u64, Session>,
    pub dictation: crate::dictation::Dictation,
    pub composer_tags: Vec<String>,
    pub popup_index: usize,
    pub attachments: Vec<String>,
    pub media_viewer: Option<crate::media_viewer::MediaViewer>,
    pub media_focus: gpui::FocusHandle,
    /// Holds the keyboard on pages without a composer, so shortcuts still work there.
    pub(crate) root_focus: gpui::FocusHandle,
    recent: Vec<String>,
    pub sidebar_anim: Option<(Instant, bool)>,
    pub hover_model: Option<String>,
    pub effort_dragging: bool,
    pub(crate) side: crate::view_profile::Side,
    pub context_pinned: bool,
    pub plan_open: bool,
    pub link_seq: u64,
    pub model_search: Entity<TextInput>,
    pub catalog_at: Option<Instant>,
    pub archived: std::collections::HashSet<String>,
    pub pinned_threads: std::collections::HashSet<String>,
    pub content_hits: (String, std::collections::HashSet<String>),
    pub shortcuts_open: bool,
    pub unseen: std::collections::HashSet<String>,
    pub mention_files: Option<(String, std::sync::Arc<Vec<String>>)>,
    pub onboarding: Option<usize>,
    pub onboarding_at: Instant,
    /// Next redraw of the moving sky.
    pub sky_tick: Option<gpui::Task<()>>,
    pub(crate) sky_ahead: Option<(bool, usize)>,
    pub(crate) restoring: bool,
    composer_chrome: ComposerChrome,
    pub(crate) drafts: HashMap<String, String>,
    draft_writer: std::sync::mpsc::Sender<(String, String)>,
    pub(crate) inputs: HashMap<String, String>,
    pub(crate) composer_files: ComposerFiles,
    tx: mpsc::UnboundedSender<(u64, Incoming)>,
    pub(crate) owners: HashMap<u64, String>,
    pub(crate) worktree: crate::view_worktrees::WorktreeUi,
    pub(crate) memory_ui: crate::view_memory::MemoryUi,
    pub(crate) extras: crate::extras::Extras,
    pub(crate) undo: crate::view_checkpoints::Undo,
    pub(crate) starting: Option<Arc<String>>,
    pub(crate) needs_provider: bool,
    _subs: Vec<Subscription>,
}

pub(crate) fn provider_of(model: &str) -> &str {
    model.split_once('/').map_or("", |(provider, _)| provider)
}

fn attachment_image_mime(path: &std::path::Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        _ => None,
    }
}

fn normalize_attachment_image(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let image = image::load_from_memory(bytes).map_err(|error| error.to_string())?;
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).map_err(|error| error.to_string())?;
    Ok(png.into_inner())
}

pub(crate) fn local_file_uri(path: &std::path::Path) -> String {
    let absolute = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(path) };
    let mut text = absolute.to_string_lossy().to_string();
    if cfg!(windows) { text = text.replace('\\', "/"); }
    // Windows: `\\?\C:\x` and `C:\x` both become `/C:/x`, so the URI reads file:///C:/x.
    // `\\?\UNC\host\share` is the share `//host/share`.
    if let Some(rest) = text.strip_prefix("//?/UNC/") { text = format!("//{rest}"); }
    else if let Some(rest) = text.strip_prefix("//?/") { text = rest.to_string(); }
    let drive = text.as_bytes().get(1) == Some(&b':') && text.as_bytes()[0].is_ascii_alphabetic();
    if drive { text.insert(0, '/'); }
    let mut uri = String::from("file://");
    for (i, byte) in text.bytes().enumerate() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~') || (drive && i == 2 && byte == b':') {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

#[cfg(test)]
mod uri_tests {
    #[test]
    fn file_uris_round_trip_on_every_platform() {
        let uri = super::local_file_uri(std::path::Path::new("/tmp/Screen shot.png"));
        assert_eq!(uri, "file:///tmp/Screen%20shot.png");
        assert_eq!(crate::markdown::local_file_path(&uri).as_deref(), Some("/tmp/Screen shot.png"));
        #[cfg(windows)]
        {
            let uri = super::local_file_uri(std::path::Path::new(r"C:\Users\Derek\a b.png"));
            assert_eq!(uri, "file:///C:/Users/Derek/a%20b.png");
            assert_eq!(crate::markdown::local_file_path(&uri).as_deref(), Some("C:/Users/Derek/a b.png"));
        }
    }
}

#[derive(Default)]
pub(crate) struct ComposerFiles(HashMap<String, (Vec<String>, Vec<String>)>);

impl ComposerFiles {
    pub(crate) fn draft_key(cwd: &str) -> String {
        format!("draft:{cwd}")
    }

    pub(crate) fn put(&mut self, key: String, files: Vec<String>, tags: Vec<String>) {
        if files.is_empty() && tags.is_empty() {
            return;
        }
        let kept = self.0.entry(key).or_default();
        for (list, more) in [(&mut kept.0, files), (&mut kept.1, tags)] {
            for item in more {
                if !list.contains(&item) { list.push(item); }
            }
        }
    }

    pub(crate) fn take(&mut self, key: &str) -> (Vec<String>, Vec<String>) {
        self.0.remove(key).unwrap_or_default()
    }
}

fn editable_text(text: &str) -> String {
    text.lines().filter(|l| !l.starts_with("📎 ")).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod composer_files_tests {
    #[test]
    fn editing_keeps_lines_and_mentions() {
        assert_eq!(super::editable_text("@src/main.rs fix this\n\n- one\n- two\n📎 notes.pdf"), "@src/main.rs fix this\n\n- one\n- two");
    }

    #[test]
    fn files_wait_with_the_task_they_were_added_to() {
        let mut kept = super::ComposerFiles::default();
        kept.put("a".into(), vec!["/a.png".into()], vec!["/plan".into()]);
        assert_eq!(kept.take("b"), Default::default());
        assert_eq!(kept.take("a"), (vec!["/a.png".to_string()], vec!["/plan".to_string()]));
        assert_eq!(kept.take("a"), Default::default());
    }
}

impl VouyApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_appearance(window, |_, _, cx| {
            let pref = crate::theme::Theme::pref();
            if pref == "system" {
                crate::theme::Theme::apply(&pref, cx);
            }
        })
        .detach();
        cx.set_global(crate::markdown::LinkRequest(None, 0));
        cx.defer_in(window, |app, window, cx| {
            app.start_tray(cx);
            app.start_notices(cx);
            crate::view_pet::attach(window.window_handle(), cx);
            if crate::update::auto() {
                app.check_update(true, cx);
            }
        });
        cx.observe_global::<crate::markdown::LinkRequest>(|this, cx| {
            let req = cx.global::<crate::markdown::LinkRequest>();
            if req.1 != this.link_seq
                && let Some(url) = req.0.clone()
            {
                this.link_seq = req.1;
                this.open_link(url, cx);
            }
        })
        .detach();
        let input = cx.new(|cx| TextInput::new("Ask anything, / for commands", cx).translated().multiline().colored(crate::commands::ranges));
        let sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit(text) => this.send(text.clone(), cx),
            InputEvent::PastedImage(path) => {
                let p = path.display().to_string();
                if !this.attachments.contains(&p) {
                    this.attachments.push(p);
                }
                cx.notify();
            }
            InputEvent::Changed => {
                if this.dictation.active && this.input.read(cx).text() != this.dictation.rendered {
                    this.finish_dictation(false, cx);
                }
                let text = this.input.read(cx).text();
                let chrome = composer_chrome(text);
                if this.is_empty_thread() && !this.restoring && !this.dictation.active {
                    this.save_draft(text.to_string());
                }
                if this.composer_chrome != chrome || cfg!(debug_assertions) && std::env::var_os("VOUY_COMPACT_COMPOSER").is_some() {
                    this.composer_chrome = chrome;
                    this.popup_index = 0;
                    cx.notify();
                }
            }
        });
        let model_search = cx.new(|cx| TextInput::new("Search models", cx).translated());
        let model_search_sub = cx.subscribe(&model_search, |_, _, _: &InputEvent, cx| cx.notify());
        cx.set_global(crate::model_catalog::Live::default());
        let search = cx.new(|cx| TextInput::new("Search tasks", cx).translated());
        let search_sub = cx.subscribe(&search, |this, _, _: &InputEvent, cx| {
            let q = this.search.read(cx).text().trim().to_lowercase();
            if q.len() < 3 {
                this.content_hits = Default::default();
            } else if q != this.content_hits.0 {
                this.content_hits.1.clear();
                this.content_hits.0 = q.clone();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(300)).await;
                    if !this.update(cx, |app, _| app.content_hits.0 == q).unwrap_or(false) { return; }
                    let query = q.clone();
                    let hits = cx.background_executor().spawn(async move { crate::threads::search_content(&query) }).await;
                    let _ = this.update(cx, |app, cx| {
                        if app.content_hits.0 == q {
                            app.content_hits.1 = hits;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            cx.notify()
        });
        let file_search = cx.new(|cx| TextInput::new("Search files", cx).translated());
        let file_search_sub = cx.subscribe(&file_search, |_, _, _: &InputEvent, cx| cx.notify());
        let preview_url = cx.new(|cx| TextInput::new("Enter URL or localhost port", cx).translated());
        let rename_input = cx.new(|cx| TextInput::new("Project name", cx).translated());
        let rename_sub = cx.subscribe(&rename_input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit(_) => this.finish_rename(cx),
            _ => cx.notify(),
        });
        let answer_input = cx.new(|cx| TextInput::new("Type your own answer", cx).translated());
        let answer_sub = cx.subscribe(&answer_input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit(text) if !text.trim().is_empty() => this.answer(Some(format!("__text__:{}", text.trim())), cx),
            _ => cx.notify(),
        });
        let preview_sub = cx.subscribe(&preview_url, |this, _, ev: &InputEvent, cx| {
            if let InputEvent::Submit(text) = ev {
                this.load_preview_url(text.clone(), cx);
            }
        });
        let folio_edit_input = cx.new(|cx| TextInput::new("Edit folio content...", cx).translated());
        let folio_edit_sub = cx.subscribe(&folio_edit_input, |_, _, _: &InputEvent, cx| cx.notify());
        let branch_input = cx.new(|cx| TextInput::new("New branch name...", cx).translated());
        let branch_input_sub = cx.subscribe(&branch_input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit(text) if !text.trim().is_empty() => this.create_vouy_branch(text.clone(), cx),
            _ => cx.notify(),
        });
        let (side, side_subs) = crate::view_profile::Side::new(cx);
        let commit_input = cx.new(|cx| TextInput::new("Describe your changes", cx).translated().multiline());
        let commit_input_sub = cx.subscribe(&commit_input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit(_) => this.review_commit(cx),
            _ => {
                if this.commit_status.is_some() {
                    this.commit_status = None;
                }
                cx.notify();
            }
        });
        let (prefs, mut prefs_subs) = Prefs::new(cx);
        let (ext, ext_subs) = crate::view_extensions::Ext::new(cx);
        prefs_subs.extend(ext_subs);
        let (tides, tides_subs) = crate::view_tides::Tides::new(cx);
        prefs_subs.extend(tides_subs);
        let (crew, crew_subs) = crate::view_crew::CrewState::new(cx);
        prefs_subs.extend(crew_subs);
        let (glide, glide_subs) = crate::view_glide::GlideState::new(cx);
        prefs_subs.extend(glide_subs);
        let (memory_ui, memory_subs) = crate::view_memory::MemoryUi::new(cx);
        prefs_subs.extend(memory_subs);
        let (extras, extras_subs) = crate::extras::Extras::new(cx);
        prefs_subs.extend(extras_subs);
        let (tx, mut rx) = mpsc::unbounded::<(u64, Incoming)>();
        cx.spawn(async move |this, cx| {
            while let Some((key, msg)) = rx.next().await {
                let mut batch = vec![(key, msg)];
                while batch.len() < 64 {
                    match rx.try_recv() {
                        Ok(next) => batch.push(next),
                        Err(_) => break,
                    }
                }
                if this.update(cx, |app, cx| {
                    for (k, m) in batch {
                        app.incoming(k, m, cx);
                    }
                }).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(180)).await;
                if this.update(cx, |app, cx| {
                    if app.sessions.values().any(|s| s.running) {
                        cx.notify();
                    }
                }).is_err() { break; }
            }
        })
        .detach();
        let projects = threads::load();
        let collapsed: HashSet<String> = crate::db::pref("collapsed_projects")
            .and_then(|v| v.as_array().cloned())
            .map(|arr| {
                arr.into_iter()
                    .filter_map(|v| v.as_str().map(threads::norm_path))
                    .filter(|p| !p.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let saved_cwd = crate::db::pref("last_cwd")
            .and_then(|v| v.as_str().map(str::to_string))
            .filter(|p| std::path::Path::new(p).is_dir() && !threads::is_hidden(p));
        let cwd = saved_cwd
            .or_else(|| threads::last_cwd().filter(|c| projects.iter().any(|p| &p.path == c)))
            .or_else(|| projects.first().map(|p| p.path.clone()))
            .unwrap_or_else(|| dirs::home_dir().map(|p| p.to_string_lossy().to_string()).unwrap_or_default());
        let scroll = ScrollHandle::new();
        let smooth_scroll = crate::ui::smooth_scroll::SmoothScroll::new(scroll.clone());
        let sidebar_scroll = crate::ui::smooth_scroll::SmoothScroll::new(ScrollHandle::new());
        let attention = cx.new(|cx| crate::view_attention::AttentionState::new(cx));
        let mut app = Self {
            input,
            projects,
            projects_hidden: false,
            idea_offset: 0,
            sky_origin: Default::default(),
            sky_hover: None,
            sky_wave: None,
            glyph_cache: Default::default(),
            setup_langs: false,
            wave_clock: Instant::now(),
            pixel_active: false,
            backdrop_idx: (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as usize).unwrap_or(0)) % 10,
            collapsed,
            collapsed_subthreads: HashSet::new(),
            expanded: HashSet::new(),
            sessions: HashMap::new(),
            active: None,
            cwd,
            sidebar: true,
            right_panel: false,
            right_tab: RightTab::Review,
            open_tabs: vec![RightTab::Review],
            right_width: 440.,
            right_anim: None,
            right_resizing: false,
            git_changes: vec![],
            git_cwd: String::new(),
            git_revision: 0,
            git_branch: None,
            git_branches: vec![],
            branch_input,
            commit_input,
            commit_status: None,
            git_status_msg: None,
            project_hints: vec![],
            pending_composer_focus: false,
            file_search,
            expanded_dirs: HashSet::new(),
            dir_cache: HashMap::new(),
            viewing_file: None,
            studio: Default::default(),
            viewing_office: None,
            preview_id: None,
            preview_url,
            rename_input,
            renaming: None,
            shown_turns: Default::default(),
            answer_input,
            preview_loaded: String::new(),
            #[cfg(target_os = "linux")]
            preview_image: None,
            #[cfg(target_os = "linux")]
            preview_focus: cx.focus_handle(),
            preview_bounds: None,
            last_preview_sync: None,
            preview_state: Default::default(),
            preview_inspect: false,
            preview_console_open: false,
            preview_console: vec![],
            preview_errors: 0,
            folios: vec![],
            active_folio: None,
            folio_scope: String::new(),
            folio_editing: false,
            folio_source_view: false,
            folio_slide: 0,
            folio_edit_input,

            sim_devices: vec![],
            sim_selected: crate::db::pref("last_sim_udid").and_then(|v| v.as_str().map(str::to_string)),
            sim_frame: None,
            sim_shots: vec![],
            sim_busy: false,
            sim_polling: false,
            sim_error: None,
            menu: None,
            menu_pos: None,
            open_tools: HashSet::new(),
            media_viewer: None,
            media_focus: cx.focus_handle(),
            root_focus: cx.focus_handle(),
            update: Default::default(),
            nav_back: vec![],
            nav_fwd: vec![],
            nav_lock: false,
            engine_error: crate::crash::unseen().map(|_| crate::i18n::tr("Vouy quit unexpectedly last time. The report is in Settings, About.")),
            err_timer: None,
            awake: None,
            scroll,
            smooth_scroll,
            sub: crate::view_subchat::SubChats::new(cx),
            sidebar_scroll,
            last_config: vec![],
            reload: None,
            modes_before: HashMap::new(),
            mode_picks_waiting: 0,
            search,
            searching: false,
            settings_open: false,
            attention_open: false,
            attention,
            prefs,
            ext,
            tides,
            crew,
            glide,
            opening: HashMap::new(),
            replays: HashMap::new(),
            dictation: Default::default(),
            composer_tags: vec![],
            popup_index: 0,
            attachments: vec![],
            recent: vec![],
            sidebar_anim: None,
            hover_model: None,
            effort_dragging: false,
            side,
            context_pinned: false,
            plan_open: false,
            link_seq: 0,
            model_search,
            catalog_at: None,
            archived: crate::threads::archived(),
            pinned_threads: crate::db::pref("pinned_threads")
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default(),
            content_hits: (String::new(), Default::default()),
            shortcuts_open: false,
            unseen: Default::default(),
            mention_files: None,
            onboarding_at: Instant::now(),
            sky_tick: None,
            sky_ahead: None,
            restoring: false,
            composer_chrome: ComposerChrome::default(),
            drafts: HashMap::new(),
            draft_writer: draft_writer(),
            inputs: HashMap::new(),
            composer_files: Default::default(),
            onboarding: (!crate::config::onboarded()).then_some(0),
            tx,
            owners: HashMap::new(),
            worktree: Default::default(),
            memory_ui,
            extras,
            undo: Default::default(),
            starting: None,
            needs_provider: false,
            _subs: {
                prefs_subs.push(sub);
                prefs_subs.push(search_sub);
                prefs_subs.push(model_search_sub);

                prefs_subs.push(file_search_sub);
                prefs_subs.push(preview_sub);
                prefs_subs.push(answer_sub);
                prefs_subs.push(rename_sub);
                prefs_subs.push(folio_edit_sub);
                prefs_subs.push(branch_input_sub);
                prefs_subs.push(commit_input_sub);
                prefs_subs.extend(side_subs);
                prefs_subs
            },
        };
        if let Some(saved) = crate::db::draft(&app.cwd).filter(|s| !s.is_empty()) {
            app.drafts.insert(app.cwd.clone(), saved.clone());
            app.composer_chrome = composer_chrome(&saved);
            app.restoring = true;
            app.input.update(cx, |i, cx| i.set_text(saved, cx));
            app.restoring = false;
        }
        app.start_draft(cx);
        app.refresh_git(cx);
        std::thread::spawn(crate::tides::ensure_runner);
        #[cfg(any(windows, target_os = "linux"))]
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut news = crate::preview::news();
            while news.next().await.is_some() {
                while news.try_recv().is_ok() {}
                let cont = this.update(cx, |app, cx| {
                    if app.right_panel
                        && app.right_tab == RightTab::Browser
                        && let Some(id) = app.preview_id
                    {
                        #[cfg(target_os = "linux")]
                        if let Some(text) = crate::preview::take_copied(id) {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                        }
                        app.preview_state = crate::preview::state(id);
                        app.preview_errors = crate::preview::error_count(id);
                        if app.preview_console_open {
                            app.preview_console = crate::preview::console_logs(id);
                        }
                        cx.notify();
                    }
                });
                if cont.is_err() {
                    break;
                }
            }
        })
        .detach();
        app
    }

    pub fn session(&self) -> Option<&Session> {
        self.active.as_ref().and_then(|id| self.sessions.get(id))
    }

    pub fn active_cwd(&self) -> String {
        self.session().map(|s| s.cwd.clone()).unwrap_or_else(|| self.cwd.clone())
    }

    pub fn config(&self, category: &str) -> Option<&ConfigOption> {
        self.session().map(|s| &s.config).filter(|c| !c.is_empty()).unwrap_or(&self.last_config).iter().find(|c| c.category == category || c.id == category)
    }

    pub fn project_name(&self) -> String {
        if self.cwd.is_empty() { String::new() } else { crate::threads::display_name(&self.cwd) }
    }

    pub fn finish_rename(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.renaming.take() {
            let name = self.rename_input.read(cx).text().to_string();
            crate::threads::set_display_name(&path, &name);
            let shown = crate::threads::display_name(&path);
            if let Some(p) = self.projects.iter_mut().find(|p| p.path == path) {
                p.name = shown;
            }
        }
        self.menu = None;
        cx.notify();
    }

    pub fn title(&self) -> String {
        self.title_in_reload().or_else(|| self.session()?.title.clone()).filter(|title| !threads::placeholder(title)).unwrap_or_else(|| crate::i18n::tr("New task"))
    }

    pub fn is_empty_thread(&self) -> bool {
        self.active.as_ref().is_none_or(|id| !self.opening.contains_key(id))
            && self.session().is_none_or(|s| s.items.is_empty() && s.permission.is_none())
    }

    fn spawn_engine(&self, cx: &mut Context<Self>) -> gpui::Task<Result<Arc<Engine>, String>> {
        self.spawn_engine_in(self.cwd.clone(), cx)
    }

    pub(crate) fn spawn_engine_in(&self, cwd: String, cx: &mut Context<Self>) -> gpui::Task<Result<Arc<Engine>, String>> {
        let tx = self.tx.clone();
        cx.background_executor().spawn(async move {
            let engine = Engine::spawn(tx)?;
            engine.initialize(&cwd).await?;
            Ok(engine)
        })
    }

    pub fn start_draft(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.session()
            && s.draft
            && s.items.is_empty()
            && s.cwd == self.cwd
        {
            return;
        }
        if self.starting.as_deref() == Some(&self.cwd) {
            return;
        }
        let cwd = self.cwd.clone();
        // Identity distinguishes even A → B → A and resets in the same folder.
        let request = Arc::new(cwd.clone());
        self.starting = Some(request.clone());
        let startup = self.spawn_engine(cx);
        cx.spawn(async move |this, cx| {
            let res = async {
                let engine = startup.await?;
                let v = engine.request("session/new", json!({"cwd": cwd, "mcpServers": [], "_meta": {"vouy": {"profileMcpServers": true}}})).await?;
                let sid = v["sessionId"].as_str().filter(|v| !v.is_empty())
                    .ok_or_else(|| "Could not open a new task".to_string())?;
                let mut config: Vec<_> = v["configOptions"].as_array().into_iter().flatten().map(ConfigOption::parse).collect();
                let mut desired = config.clone();
                for (cid, value) in remembered_choices(&mut desired) {
                    if let Ok(reply) = engine.request("session/set_config_option", json!({"sessionId": sid, "configId": cid, "value": value})).await {
                        if let Some(options) = reply["configOptions"].as_array().filter(|list| !list.is_empty()) {
                            config = options.iter().map(ConfigOption::parse).collect();
                        } else if let Some(option) = config.iter_mut().find(|c| c.id == cid) {
                            option.current = value;
                        }
                    }
                }
                if let Some((cid, value)) = toon_effort_choice(&config, &cwd)
                    && let Ok(reply) = engine.request("session/set_config_option", json!({"sessionId": sid, "configId": cid, "value": value})).await
                {
                    if let Some(options) = reply["configOptions"].as_array().filter(|list| !list.is_empty()) {
                        config = options.iter().map(ConfigOption::parse).collect();
                    } else if let Some(option) = config.iter_mut().find(|c| c.id == cid) {
                        option.current = value;
                    }
                }
                Ok::<_, String>((engine, sid.to_owned(), config))
            }
            .await;
            let _ = this.update(cx, |app, cx| {
                if !app.starting.as_ref().is_some_and(|current| Arc::ptr_eq(current, &request)) {
                    return;
                }
                app.starting = None;
                if app.cwd != cwd {
                    return;
                }
                match res {
                    Ok((engine, id, config)) => {
                        let mut s = Session::new(id.clone(), cwd.clone(), None, engine.clone());
                        s.draft = true;
                        s.loaded = true;
                        s.config = config;
                        if !s.config.is_empty() && app.active.is_none() {
                            app.last_config = s.config.clone();
                        }
                        app.owners.insert(engine.key, id.clone());
                        let stale: Vec<String> = app.sessions.iter().filter(|(_, s)| s.draft && s.items.is_empty()).map(|(k, _)| k.clone()).collect();
                        for k in stale {
                            app.sessions.remove(&k);
                        }
                        app.sessions.insert(id.clone(), s);
                        if app.active.is_none() {
                            app.active = Some(id.clone());
                        }
                        if app.active.as_deref() == Some(id.as_str()) {
                            app.needs_provider = false;
                            app.engine_error = None;
                        }
                    }
                    Err(e) if app.active.is_none() && e.contains("AI_GATEWAY_API_KEY") => {
                        app.needs_provider = true;
                        if crate::config::use_connected_default() || crate::apple_fm::use_available_default() {
                            app.needs_provider = false;
                            app.start_draft(cx);
                        } else if !crate::config::has_connected_provider() {
                            cx.spawn(async move |this, cx| {
                                let found = cx
                                    .background_executor()
                                    .spawn(async {
                                        for bin in ["opencode", "claude", "agy"] {
                                            let st = crate::integrations::check_status(bin);
                                            if st.0 {
                                                return Some((bin, st));
                                            }
                                        }
                                        None
                                    })
                                    .await;
                                if let Some((bin, st)) = found {
                                    let _ = this.update(cx, |app, cx| {
                                        app.prefs.cli_status.insert(bin.to_string(), st);
                                        if !crate::config::has_connected_provider() {
                                            app.connect_cli_provider(bin, cx);
                                        }
                                    });
                                }
                            })
                            .detach();
                        }
                    }
                    Err(e) if app.active.is_none() => app.engine_error = Some(e),
                    Err(_) => {},
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn reset_draft(&mut self, cx: &mut Context<Self>) {
        let drafts: Vec<String> = self.sessions.iter().filter(|(_, s)| s.draft && s.items.is_empty()).map(|(k, _)| k.clone()).collect();
        let was_active = self.active.as_ref().is_some_and(|a| drafts.contains(a));
        for k in drafts {
            self.sessions.remove(&k);
        }
        if was_active {
            self.active = None;
        }
        self.starting = None;
        self.start_draft(cx);
    }

    pub fn pick_folder(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(crate::i18n::tr("Open").into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.first()
            {
                let path = path.to_string_lossy().to_string();
                let _ = this.update(cx, |app, cx| {
                    crate::threads::set_hidden(&path, false);
                    if !app.projects.iter().any(|p| p.path == path) {
                        let name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        app.projects.insert(0, Project { path: path.clone(), name, threads: vec![] });
                    }
                    app.new_thread_in(path, cx);
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub fn create_project(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        let base = dirs::home_dir().map(|h| h.join("Desktop")).unwrap_or_default();
        let rx = cx.prompt_for_new_path(&base, Some(&crate::i18n::tr("New project")));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                if let Err(e) = std::fs::create_dir_all(&path) {
                    let _ = this.update(cx, |app, cx| {
                        app.engine_error = Some(e.to_string());
                        cx.notify();
                    });
                    return;
                }
                let path = path.to_string_lossy().to_string();
                let _ = this.update(cx, |app, cx| {
                    crate::threads::set_hidden(&path, false);
                    if !app.projects.iter().any(|p| p.path == path) {
                        let name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        app.projects.insert(0, Project { path: path.clone(), name, threads: vec![] });
                    }
                    app.new_thread_in(path, cx);
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub fn place(&self) -> Place {
        if self.settings_open {
            Place::Settings(self.prefs.section)
        } else if self.attention_open {
            Place::Attention
        } else if let Some(id) = self.active.clone().filter(|_| !self.is_empty_thread()) {
            Place::Thread(id)
        } else {
            Place::Home
        }
    }

    pub fn show_attention(&mut self, cx: &mut Context<Self>) {
        self.remember_place();
        self.finish_dictation(false, cx);
        self.menu = None;
        self.settings_open = false;
        self.ext.open = false;
        self.tides.open = false;
        self.crew.open = false;
        self.glide.open = false;
        self.attention_open = true;
        self.attention.update(cx, |a, cx| a.refresh(cx));
        cx.notify();
    }

    pub fn remember_place(&mut self) {
        if self.nav_lock {
            return;
        }
        let p = self.place();
        if self.nav_back.last() != Some(&p) {
            self.nav_back.push(p);
            if self.nav_back.len() > 60 {
                self.nav_back.remove(0);
            }
        }
        self.nav_fwd.clear();
    }

    fn go_to(&mut self, p: Place, cx: &mut Context<Self>) {
        self.finish_dictation(false, cx);
        self.nav_lock = true;
        match p {
            Place::Settings(s) => self.show_settings(s, cx),
            Place::Attention => self.show_attention(cx),
            Place::Home => self.new_thread(cx),
            Place::Thread(id) => {
                let t = self.projects.iter().flat_map(|p| p.threads.iter()).find(|t| t.id == id).cloned();
                match t {
                    Some(t) => {
                        self.settings_open = false;
                        self.attention_open = false;
                        self.open(&t, cx);
                    }
                    None => self.new_thread(cx),
                }
            }
        }
        self.nav_lock = false;
        cx.notify();
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if !self.settings_open && !self.attention_open && self.sub_back(cx) {
            return;
        }
        let cur = self.place();
        while let Some(p) = self.nav_back.pop() {
            if p != cur {
                self.nav_fwd.push(cur);
                self.go_to(p, cx);
                return;
            }
        }
        if self.settings_open || self.ext.open || self.attention_open {
            self.nav_fwd.push(cur);
            self.settings_open = false;
            self.ext.open = false;
            self.attention_open = false;
            cx.notify();
        }
    }

    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        let cur = self.place();
        while let Some(p) = self.nav_fwd.pop() {
            if p != cur {
                self.nav_back.push(cur);
                self.go_to(p, cx);
                return;
            }
        }
    }

    pub fn new_thread(&mut self, cx: &mut Context<Self>) {
        self.remember_place();
        self.backdrop_idx = (self.backdrop_idx + 1) % 10;
        self.stash_input(cx);
        self.menu = None;
        self.settings_open = false;
        self.attention_open = false;
        self.tides.open = false;
        self.crew.open = false;
        self.glide.open = false;
        if let Some(id) = self.sessions.iter().find(|(_, s)| s.draft && s.items.is_empty() && s.cwd == self.cwd).map(|(k, _)| k.clone()) {
            self.active = Some(id);
        } else {
            self.active = None;
            self.start_draft(cx);
        }
        self.restore_draft(cx);
        self.restore_files();
        self.refresh_git(cx);
        self.pending_composer_focus = true;
        cx.notify();
    }

    pub(crate) fn save_draft(&mut self, text: String) {
        if self.drafts.get(&self.cwd) != Some(&text) {
            self.drafts.insert(self.cwd.clone(), text.clone());
            let _ = self.draft_writer.send((self.cwd.clone(), text));
        }
    }

    pub fn restore_draft(&mut self, cx: &mut Context<Self>) {
        let text = self.drafts.get(&self.cwd).cloned().or_else(|| crate::db::draft(&self.cwd)).unwrap_or_default();
        self.restoring = true;
        self.input.update(cx, |i, cx| i.set_text(text, cx));
        self.restoring = false;
    }

    pub fn new_thread_in(&mut self, cwd: String, cx: &mut Context<Self>) {
        self.finish_dictation(false, cx);
        crate::threads::remember(&cwd);
        self.cwd = cwd;
        self.new_thread(cx);
    }

    fn files_key(&self) -> String {
        match &self.active {
            Some(id) => match self.sessions.get(id) {
                Some(s) if s.draft => ComposerFiles::draft_key(&s.cwd),
                _ => id.clone(),
            },
            None => ComposerFiles::draft_key(&self.cwd),
        }
    }

    fn restore_files(&mut self) {
        let key = self.files_key();
        (self.attachments, self.composer_tags) = self.composer_files.take(&key);
    }

    fn stash_input(&mut self, cx: &mut Context<Self>) {
        self.finish_dictation(false, cx);
        let key = self.files_key();
        self.composer_files.put(key, std::mem::take(&mut self.attachments), std::mem::take(&mut self.composer_tags));
        let Some(id) = self.active.clone() else { return };
        let text = self.input.read(cx).text().to_string();
        if text.is_empty() {
            self.inputs.remove(&id);
        } else {
            self.inputs.insert(id, text);
        }
    }

    pub fn open(&mut self, t: &Thread, cx: &mut Context<Self>) {
        self.remember_place();
        self.sub_forget_open();
        self.unseen.remove(&t.id);
        self.stash_input(cx);
        let text = self.inputs.get(&t.id).cloned().unwrap_or_default();
        self.restoring = true;
        self.input.update(cx, |i, cx| i.set_text(text, cx));
        self.restoring = false;
        self.menu = None;
        self.settings_open = false;
        self.attention_open = false;
        self.tides.open = false;
        self.crew.open = false;
        self.glide.open = false;
        self.cwd = crate::worktrees::project_of(&t.workspace);
        self.active = Some(t.id.clone());
        self.restore_files();
        self.scroll = ScrollHandle::new();
        self.smooth_scroll = crate::ui::smooth_scroll::SmoothScroll::new(self.scroll.clone());
        self.scroll.scroll_to_bottom();
        if self.opening.contains_key(&t.id) {
            self.pending_composer_focus = true;
            cx.notify();
            return;
        }
        // A task whose engine exited (or whose load failed) reloads on a fresh engine.
        if self.sessions.get(&t.id).is_some_and(|s| !s.running && (!self.owners.contains_key(&s.engine.key) || (!s.loaded && matches!(s.items.last(), Some(Item::Error(_)))))) {
            if let Some(old) = self.sessions.remove(&t.id) { self.owners.remove(&old.engine.key); }
        }
        if self.sessions.contains_key(&t.id) {
            self.touch(&t.id.clone());
            self.refresh_git(cx);
            self.pending_composer_focus = true;
            cx.notify();
            return;
        }
        self.refresh_git(cx);
        let (id, cwd, title) = (t.id.clone(), crate::worktrees::live_cwd(&t.workspace), t.title.clone());
        // The saved text shows at once. The engine's fuller copy takes its place.
        self.opening.insert(id.clone(), None);
        self.sessions.insert(id.clone(), Session::new(id.clone(), cwd.clone(), Some(title.clone()), Engine::standin()));
        let saved = {
            let id = id.clone();
            cx.background_executor().spawn(async move { crate::session::recover_text(&id) })
        };
        let peek = id.clone();
        cx.spawn(async move |this, cx| {
            let items = saved.await;
            let _ = this.update(cx, |app, cx| {
                if !app.opening.contains_key(&peek) { return }
                if let Some(s) = app.sessions.get_mut(&peek).filter(|s| s.items.is_empty()) {
                    s.items = items;
                    if app.active.as_ref() == Some(&peek) { app.scroll.scroll_to_bottom(); }
                    cx.notify();
                }
            });
        })
        .detach();
        let startup = self.spawn_engine(cx);
        cx.spawn(async move |this, cx| {
            let result = startup.await;
            let Ok(Some(engine)) = this.update(cx, |app, cx| {
                if app.active.as_ref() != Some(&id) || !app.opening.contains_key(&id) {
                    app.opening.remove(&id);
                    app.sessions.remove(&id);
                    return None;
                }
                let engine = match result {
                    Ok(engine) => engine,
                    Err(e) => {
                        app.opening.remove(&id);
                        app.sessions.remove(&id);
                        app.active = None;
                        app.engine_error = Some(e);
                        cx.notify();
                        return None;
                    }
                };
                app.owners.insert(engine.key, id.clone());
                app.replays.insert(engine.key, Session::new(id.clone(), cwd.clone(), Some(title), engine.clone()));
                Some(engine)
            }) else { return };
            let res = engine.request("session/load", json!({"sessionId": id, "cwd": cwd, "mcpServers": [], "_meta": {"vouy": {"profileMcpServers": true}}})).await;
            let _ = this.update(cx, |app, cx| {
                let waiting = app.opening.remove(&id).flatten();
                let Some(mut s) = app.replays.remove(&engine.key) else { return };
                s.loaded = res.is_ok();
                s.close_thoughts();
                match res {
                    Ok(v) => {
                        let cfg: Vec<ConfigOption> = v["configOptions"].as_array().into_iter().flatten().map(ConfigOption::parse).collect();
                        if !cfg.is_empty() {
                            s.config = cfg;
                        }
                    }
                    Err(e) => {
                        if s.items.is_empty()
                            && let Some(shown) = app.sessions.get_mut(&id)
                        {
                            s.items.append(&mut shown.items);
                        }
                        s.items.push(Item::Error(format!("{e} · {}", crate::i18n::tr("Read only. Reopen the task to retry."))));
                    }
                }
                let ready = s.loaded;
                app.sessions.insert(id.clone(), s);
                app.touch(&id);
                app.restore_mode(&id, cx);
                app.checkpoint_load(&id, cx);
                app.sub_watch(&id, cx);
                if app.active.as_ref() == Some(&id) {
                    app.refresh_git(cx);
                    app.scroll.scroll_to_bottom();
                    if ready && waiting.is_some() {
                        let text = app.input.read(cx).text().to_string();
                        app.send(text, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        self.pending_composer_focus = true;
        cx.notify();
    }

    pub fn send(&mut self, text: String, cx: &mut Context<Self>) {
        self.finish_dictation(false, cx);
        let text = text.trim().to_string();
        if text.is_empty() && self.attachments.is_empty() {
            return;
        }
        if (self.needs_provider && self.active.is_none()) || (!crate::config::has_connected_provider() && self.config("model").is_none()) {
            self.engine_error = None;
            self.show_settings(crate::view_settings::Section::Providers, cx);
            cx.notify();
            return;
        }
        if self.send_after_reload(&text, cx) {
            return;
        }
        let Some(id) = self.active.clone().filter(|id| self.sessions.contains_key(id)) else {
            self.engine_error.get_or_insert_with(|| "Getting your workspace ready. Send again in a moment.".into());
            if self.active.is_none() {
                self.start_draft(cx);
            }
            cx.notify();
            return;
        };
        // Still being read: the message stays in the box and goes out by itself.
        let reloading = self.reloading_chat();
        if let Some(waiting) = self.opening.get_mut(&id) {
            if reloading {
                self.engine_error = Some(crate::i18n::tr("Reconnecting. Send again in a moment."));
            } else {
                *waiting = Some(text);
            }
            cx.notify();
            return;
        }
        if !text.is_empty() && self.typed_setting(&text, cx) {
            return;
        }
        if self.send_to_worktree(&id, &text, cx) {
            return;
        }
        if self.send_with_new_memory(&id, &text, cx) {
            return;
        }
        // The engine behind this task exited. Start a fresh one and keep the
        // composer as is, so the next send goes to a live session.
        if self.sessions.get(&id).is_some_and(|s| !s.running && !self.owners.contains_key(&s.engine.key)) {
            let draft = self.sessions.get(&id).is_some_and(|s| s.draft && s.items.is_empty());
            let thread = self.projects.iter().flat_map(|p| p.threads.iter()).find(|t| t.id == id).cloned();
            if draft {
                self.reset_draft(cx);
            } else if let Some(t) = thread {
                self.open(&t, cx);
            }
            self.engine_error = Some(crate::i18n::tr("Reconnecting. Send again in a moment."));
            cx.notify();
            return;
        }

        if let Some(s) = self.sessions.get(&id).filter(|s| !s.loaded && !s.draft) {
            let failed = matches!(s.items.last(), Some(Item::Error(_)));
            self.engine_error = Some(crate::i18n::tr(if failed { "Reopen this task to retry loading before sending." } else { "Reconnecting. Send again in a moment." }));
            cx.notify();
            return;
        }
        let mut prompt = Vec::new();
        // Cleared only once the message is accepted, so a failed attachment keeps them.
        let active_tags = self.composer_tags.clone();
        for tag in &active_tags {
            let directive = match tag.as_str() {
                "/sites" => "Mode: /sites — Design, build, live-preview in the built-in Browser Preview, verify visually with zero console errors, and prepare the site for publishing.",
                "/plan" => "Mode: /plan — First create a clear, concise step-by-step plan (and track it with todo/attention if helpful), then execute each step cleanly and verify.",
                "/goal" => "Mode: /goal — Work autonomously until the stated goal is completely achieved and verified. Diagnose and fix failures directly without unnecessary stops.",
                "/forge" => "Mode: /forge — Full SDLC execution: architecture, implementation, tests, edge cases, and verified results.",
                "/tide" => "Mode: /tide — Use the native `tides` tool to create, inspect, schedule, or run the requested recurring Tide automation.",
                "/attention" => "Mode: /attention — Use the native `attention` tool to organize tasks, Markdown pages, or structured databases in My Attention.",
                other if other.starts_with('$') => "",
                _ => "",
            };
            if !directive.is_empty() {
                prompt.push(json!({"type": "text", "text": directive}));
            } else if let Some(skill_name) = tag.strip_prefix('$') {
                prompt.push(json!({"type": "text", "text": format!("Apply skill `{skill_name}` (from ~/.vouy/skills/{skill_name}/SKILL.md if present) to this request.")}));
            }
        }
        prompt.extend(crate::commands::directives(&text).into_iter().map(|d| json!({"type": "text", "text": d})));
        if text.to_lowercase().contains("tide") && ["schedule", "create", "set up", "every"].iter().any(|w|text.to_lowercase().contains(w)) {
            prompt.push(json!({"type":"text","text":"Use the native `tides` tool (actions: list, create, run, pause, resume, delete, set_access) to manage recurring Vouy Tides."}));
        }
        if !text.is_empty() {
            prompt.push(json!({"type": "text", "text": text}));
        }
        let mut shown = if active_tags.is_empty() {
            text.clone()
        } else if text.is_empty() {
            active_tags.join(" ")
        } else {
            format!("{} {}", active_tags.join(" "), text)
        };
        for path in &self.attachments {
            let file = std::path::Path::new(path);
            let name = file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.clone());
            if attachment_image_mime(file).is_some() {
                let source = match std::fs::read(file) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        self.engine_error = Some(format!("Could not read {name}: {error}"));
                        cx.notify();
                        return;
                    }
                };
                let bytes = match normalize_attachment_image(&source) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        self.engine_error = Some(format!("Could not decode image {name}: {error}"));
                        cx.notify();
                        return;
                    }
                };
                if bytes.len() > 5 * 1024 * 1024 {
                    self.engine_error = Some(format!("{name} is too large to send as an image (5 MiB limit)."));
                    cx.notify();
                    return;
                }
                prompt.push(json!({"type": "image", "mimeType": "image/png", "data": base64::engine::general_purpose::STANDARD.encode(bytes)}));
                if !shown.is_empty() { shown.push('\n'); }
                shown.push_str(&format!("![Image]({})", local_file_uri(file)));
            } else if crate::media_viewer::kind_of(file) == Some(crate::media_viewer::Kind::Video) {
                prompt.push(json!({"type": "resource", "resource": {
                    "uri": local_file_uri(file),
                    "text": format!("Attached video: {name} at {}. Inspect it as part of the request (for example extract frames with ffmpeg).", file.display())
                }}));
                if !shown.is_empty() { shown.push('\n'); }
                shown.push_str(&format!("![Video]({})", local_file_uri(file)));
            } else {
                prompt.push(json!({"type": "resource", "resource": {
                    "uri": local_file_uri(file),
                    "text": format!("Attached file: {name}. Please inspect this file as part of the request.")
                }}));
                if !shown.is_empty() { shown.push('\n'); }
                shown.push_str(&format!("📎 {name}"));
            }
        }
        // A command must stay the first thing the engine reads.
        if !text.starts_with('/') {
            let cwd = self.sessions.get(&id).map(|s| s.cwd.clone()).unwrap_or_default();
            if let Some(note) = self.board_note(&id, &cwd, cx) {
                prompt.insert(0, json!({"type": "text", "text": crate::commands::hidden_note(&note)}));
            }
        }
        self.input.update(cx, |i, cx| i.clear(cx));
        self.save_draft(String::new());
        self.inputs.remove(&id);
        self.attachments.clear();
        self.composer_tags.clear();
        let text = shown;
        let s = self.sessions.get_mut(&id).unwrap();
        if s.running {
            s.queue.push_back((text, json!(prompt)));
            self.pending_composer_focus = true;
            cx.notify();
            return;
        }
        let was_draft = s.draft;
        s.draft = false;
        let touch_id = id.clone();
        s.add_user(text.clone());
        s.running = true;
        s.started = Some(Instant::now());
        s.turn_user = s.items.len().saturating_sub(1);
        let needs_title = s.title.as_deref().is_none_or(crate::greet::is_weak_title);
        if needs_title {
            s.title = Some(if crate::memory::contains_secret(&text) {
                crate::i18n::tr("Private task")
            } else {
                crate::greet::smart_title(&text, None)
            });
        }
        let engine = s.engine.clone();
        let cwd = s.cwd.clone();
        let title = s.title.clone().unwrap_or_default();
        let turns = s.items.iter().filter(|i| matches!(i, Item::User { .. })).count().max(1);
        if needs_title && !title.is_empty() && !threads::placeholder(&title) {
            let _ = crate::threads::persist_title(&id, &cwd, &title, crate::threads::now_ms(), turns);
        }
        if was_draft {
            self.insert_thread(&id, &cwd, title.clone());
        } else if needs_title {
            for thread in self.projects.iter_mut().flat_map(|p| &mut p.threads).filter(|t| t.id == id) {
                thread.title.clone_from(&title);
            }
        }
        // A worktree task leaves the project's own draft in place.
        if was_draft && crate::worktrees::at(&cwd).is_none() {
            self.start_draft(cx);
        }
        self.touch(&touch_id);
        self.scroll.scroll_to_bottom();
        let sid = id.clone();
        self.sync_awake_on();
        let _ = engine;
        if let Some(s) = self.sessions.get_mut(&sid) {
            s.route_tried.clear();
        }
        self.start_turn(sid, json!(prompt), cx);
        self.pending_composer_focus = true;
        cx.notify();
    }

    fn start_turn(&mut self, sid: String, prompt: serde_json::Value, cx: &mut Context<Self>) {
        let Some(engine) = self.sessions.get(&sid).map(|s| s.engine.clone()) else { return };
        self.sub_watch(&sid, cx);
        let saved = self.checkpoint_begin(&sid, &prompt, cx);
        cx.spawn(async move |this, cx| {
            saved.await;
            let noted = this.update(cx, |app, _| (!app.checkpoint_stopped(&sid)).then(|| app.checkpoint_prompt(&sid, &prompt))).ok().flatten();
            let res = match noted {
                Some(noted) => engine.request("session/prompt", json!({"sessionId": sid, "prompt": noted})).await,
                None => Ok(json!({"stopReason": "cancelled"})),
            };
            let _ = this.update(cx, |app, cx| {
                // The task may have been reloaded on another engine meanwhile.
                if !app.sessions.get(&sid).is_some_and(|s| s.engine.key == engine.key) {
                    return;
                }
                if let Err(e) = &res
                    && app.route_retry(&sid, e, prompt.clone(), cx)
                {
                    return;
                }
                app.checkpoint_heard(&sid, res.is_ok());
                // The engine reports a turn that failed as an ordinary reply.
                let refused = res.as_ref().is_ok_and(|r| matches!(r["stopReason"].as_str(), Some("refusal" | "refused")));
                if refused {
                    crate::view_pet::failed(&sid, cx);
                }
                app.checkpoint_end(&sid, cx);
                if let Some(s) = app.sessions.get_mut(&sid) {
                    s.running = false;
                    s.recovery = None;
                    crate::computer::hide_overlay();
                    if let Some(st) = s.started {
                        let u = s.turn_user;
                        s.turn_secs.insert(u, st.elapsed().as_secs().max(1));
                        let ord = s.items[..u.min(s.items.len())].iter().filter(|i| matches!(i, Item::User { .. })).count();
                        crate::session::save_turn_secs(&s.id, ord, st.elapsed().as_secs().max(1));
                    }
                    s.close_thoughts();
                    let cur_title = s.title.as_deref().unwrap_or_default();
                    let title_weak = crate::greet::is_weak_title(cur_title) || cur_title.chars().count() < 5;
                    if title_weak {
                        let first_user = s.items.iter().find_map(|i| match i {
                            Item::User { text, .. } if !text.trim().is_empty() => Some(text.as_str()),
                            _ => None,
                        });
                        let first_reply = s.items.iter().find_map(|i| match i {
                            Item::Agent { text, .. } if !text.trim().is_empty() => Some(text.as_str()),
                            _ => None,
                        });
                        if let Some(u_text) = first_user
                            && !crate::memory::contains_secret(u_text)
                        {
                            let refined = crate::greet::smart_title(u_text, first_reply);
                            if !refined.is_empty() && !threads::placeholder(&refined) {
                                s.title = Some(refined.clone());
                                let turns = s.items.iter().filter(|i| matches!(i, Item::User { .. })).count().max(1);
                                let _ = crate::threads::persist_title(&s.id, &s.cwd, &refined, crate::threads::now_ms(), turns);
                            }
                        }
                    }
                    let title = s.title.clone().unwrap_or_else(|| crate::i18n::tr("Task"));
                    if app.active.as_deref() != Some(sid.as_str()) || cx.active_window().is_none() {
                        app.unseen.insert(sid.clone());
                    }
                    let ok = res.is_ok() && !refused;
                    let stopped = res.as_ref().is_ok_and(|r| r["stopReason"] == "cancelled");
                    if let Err(e) = res {
                        s.items.push(Item::Error(e));
                    }
                    if cx.active_window().is_none() && !stopped {
                        use crate::notices::Kind;
                        let (kind, says) = if ok { (Kind::Finished, "Task finished") } else { (Kind::Failed, "Task failed") };
                        crate::notices::tell(kind, &title, &crate::i18n::tr(says), &sid);
                    }
                    if ok && !stopped && crate::db::pref("sound").and_then(|v| v.as_bool()).unwrap_or(true) {
                        std::thread::spawn(crate::config::play_done_sound);
                    }
                    if stopped {
                    } else if let Some(to) = crate::config::imessage_to() {
                        let text = crate::config::human_status(&title, ok);
                        let mail_text = text.clone();
                        std::thread::spawn(move || {
                            let _ = crate::config::send_imessage(&to, &text);
                        });
                        if !crate::config::email_to().is_empty() {
                            std::thread::spawn(move || {
                                let _ = crate::config::email_all("Vouy", &mail_text);
                            });
                        }
                    } else if !crate::config::email_to().is_empty() {
                        let text = crate::config::human_status(&title, ok);
                        std::thread::spawn(move || {
                            let _ = crate::config::email_all("Vouy", &text);
                        });
                    }
                }
                if app.active.as_deref() == Some(sid.as_str()) {
                    app.pending_composer_focus = true;
                }
                app.start_next_queued(sid, cx);
                app.sync_awake();
                app.sync_thread_titles();
                cx.notify();
            });
        })
        .detach();
    }

    fn start_next_queued(&mut self, sid: String, cx: &mut Context<Self>) {
        if let Some(s) = self.sessions.get_mut(&sid)
            && let Some((text, prompt)) = s.queue.pop_front()
        {
            if s.title.as_deref().is_none_or(crate::greet::is_weak_title)
                && !crate::memory::contains_secret(&text)
            {
                let next_title = crate::greet::smart_title(&text, None);
                s.title = Some(next_title.clone());
                let turns = s.items.iter().filter(|i| matches!(i, Item::User { .. })).count().max(1);
                let _ = crate::threads::persist_title(&s.id, &s.cwd, &next_title, crate::threads::now_ms(), turns);
            }
            s.add_user(text);
            s.running = true;
            s.started = Some(Instant::now());
            s.turn_user = s.items.len().saturating_sub(1);
            s.route_tried.clear();
            self.start_turn(sid, prompt, cx);
        }
    }

    fn route_retry(&mut self, sid: &str, error: &str, prompt: serde_json::Value, cx: &mut Context<Self>) -> bool {
        if !crate::route::enabled() || crate::route::is_cancel(error) {
            return false;
        }
        let Some(s) = self.sessions.get_mut(sid) else { return false };
        if s.route_tried.len() >= 2 || s.items.iter().skip(s.turn_user).any(|item| matches!(item, Item::Tool(_))) {
            return false;
        }
        let message=error.to_ascii_lowercase();
        if ["step limit", "input limit", "step_limit", "input_limit", "budget"].iter().any(|s|message.contains(s)) { return false; }
        let Some(model_opt) = s.config.iter().find(|c| c.category == "model").cloned() else { return false };
        let current = model_opt.current.clone();
        if !s.route_tried.contains(&current) {
            s.route_tried.push(current.clone());
        }
        let offered: Vec<String> = model_opt.options.iter().map(|o| o.value.clone()).collect();
        let Some(next) = crate::route::next(&crate::route::list(), &offered, &s.route_tried) else { return false };
        s.route_tried.push(next.clone());
        let name = |v: &str| model_opt.options.iter().find(|o| o.value == v).map(|o| o.name.clone()).unwrap_or_else(|| v.to_string());
        s.items.push(Item::Error(crate::tf!("{from} failed: {error}. Route switched to {to} and is trying again.", from = name(&current), error = crate::route::short(error), to = name(&next))));
        for c in s.config.iter_mut() {
            if c.category == "model" {
                c.current = next.clone();
            }
        }
        let engine = s.engine.clone();
        let (sid, config_id) = (sid.to_string(), model_opt.id.clone());
        cx.spawn(async move |this, cx| {
            let switched = engine.request("session/set_config_option", json!({"sessionId": sid, "configId": config_id, "value": next})).await;
            let _ = this.update(cx, |app, cx| {
                if let Ok(v) = &switched
                    && let (Some(list), Some(s)) = (v["configOptions"].as_array().filter(|l| !l.is_empty()), app.sessions.get_mut(&sid))
                {
                    s.config = list.iter().map(ConfigOption::parse).collect();
                }
                if let Err(error) = switched {
                    app.checkpoint_end(&sid, cx);
                    if let Some(s) = app.sessions.get_mut(&sid) {
                        s.running = false;
                        s.recovery = None;
                        s.close_thoughts();
                        s.items.push(Item::Error(error));
                        if let Some(model) = s.config.iter_mut().find(|c| c.category == "model") {
                            model.current = current;
                        }
                    }
                    if app.active.as_deref() == Some(sid.as_str()) {
                        app.pending_composer_focus = true;
                    }
                    app.start_next_queued(sid, cx);
                    app.sync_awake();
                    app.sync_thread_titles();
                } else {
                    app.start_turn(sid, prompt, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        true
    }

    pub fn check_update(&mut self, quiet: bool, cx: &mut Context<Self>) {
        if matches!(self.update, crate::update::State::Checking | crate::update::State::Installing) {
            return;
        }
        if !quiet {
            self.update = crate::update::State::Checking;
        }
        cx.spawn(async move |this, cx| {
            if quiet {
                cx.background_executor().timer(std::time::Duration::from_secs(8)).await;
            }
            let res = cx.background_executor().spawn(async { crate::update::check() }).await;
            let _ = this.update(cx, |app, cx| {
                app.update = match res {
                    Ok(Some(r)) => crate::update::State::Available(r),
                    Ok(None) => if quiet { crate::update::State::Idle } else { crate::update::State::Latest },
                    Err(e) => if quiet { crate::update::State::Idle } else { crate::update::State::Failed(e) },
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub fn install_update(&mut self, cx: &mut Context<Self>) {
        let crate::update::State::Available(release) = self.update.clone() else { return };
        if self.sessions.values().any(|s| s.running) {
            self.update = crate::update::State::Failed(crate::i18n::tr("Wait for running tasks to finish, then update"));
            cx.notify();
            return;
        }
        self.update = crate::update::State::Installing;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { crate::update::install(&release) }).await;
            let _ = this.update(cx, |app, cx| match res {
                Ok(()) => cx.quit(),
                Err(e) => {
                    app.update = crate::update::State::Failed(e);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn start_tray(&mut self, cx: &mut Context<Self>) {
        if let Some(mut rx) = crate::tray::install() {
            crate::tray::set_running(self.sessions.values().filter(|s| s.running).count());
            cx.spawn(async move |this, cx| {
                use futures::StreamExt;
                while let Some(pick) = rx.next().await {
                    if this.update(cx, |app, cx| app.tray_pick(pick, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    fn tray_pick(&mut self, pick: crate::tray::Pick, cx: &mut Context<Self>) {
        use crate::tray::Pick;
        if pick == Pick::Quit {
            cx.quit();
            return;
        }
        if pick == Pick::Pet {
            crate::view_pet::flip(cx);
            return;
        }
        cx.activate(true);
        match pick {
            Pick::NewTask => self.new_thread(cx),
            Pick::Settings => self.show_settings(crate::view_settings::Section::General, cx),
            _ => {}
        }
        cx.notify();
    }

    fn sync_awake_on(&mut self) {
        crate::tray::set_running(self.sessions.values().filter(|s| s.running).count().max(1));
        if self.awake.is_none() && crate::db::pref("keep_awake").and_then(|v| v.as_bool()).unwrap_or(true) {
            self.awake = crate::config::keep_awake();
        }
    }

    pub fn sync_keep_awake(&mut self) {
        let on = crate::db::pref("keep_awake").and_then(|v| v.as_bool()).unwrap_or(true);
        if on {
            if self.awake.is_none() {
                self.awake = crate::config::keep_awake();
            }
        } else if let Some(mut c) = self.awake.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    pub fn sync_awake(&mut self) {
        crate::tray::set_running(self.sessions.values().filter(|s| s.running).count());
        if !self.sessions.values().any(|s| s.running)
            && let Some(mut c) = self.awake.take()
        {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    fn touch(&mut self, id: &str) {
        self.recent.retain(|r| r != id);
        self.recent.push(id.to_string());
        let keep = 4;
        let idle: Vec<String> = self
            .recent
            .iter()
            .rev()
            .skip(keep)
            .filter(|r| self.active.as_deref() != Some(r.as_str()) && self.sessions.get(*r).is_some_and(|s| !s.running && !s.draft && s.permission.is_none()))
            .cloned()
            .collect();
        for r in idle {
            self.sessions.remove(&r);
            self.owners.retain(|_, v| v != &r);
            self.recent.retain(|x| x != &r);
            self.shown_turns.remove(&r);
        }
        if self.dir_cache.len() > 256 {
            self.dir_cache.clear();
        }
    }

    pub fn pick_files(&mut self, cx: &mut Context<Self>) {
        let crew = self.crew.open;
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some(crate::i18n::tr("Attach").into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |app, cx| {
                    let files = if crew { &mut app.crew.attachments } else { &mut app.attachments };
                    for p in paths {
                        let p = p.to_string_lossy().to_string();
                        if !files.contains(&p) {
                            files.push(p);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn refresh_catalog(&mut self, cx: &mut Context<Self>) {
        if self.catalog_at.is_some_and(|t| t.elapsed().as_secs() < 60) {
            return;
        }
        let asked = Some(Instant::now());
        self.catalog_at = asked;
        cx.spawn(async move |this, cx| {
            let live = cx.background_executor().spawn(async { crate::model_catalog::fetch() }).await;
            let _ = this.update(cx, |app, cx| {
                if app.catalog_at == asked {
                    cx.set_global(live);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn mention_list(&mut self) -> std::sync::Arc<Vec<String>> {
        let cwd = self.active_cwd();
        if let Some((c, list)) = &self.mention_files
            && *c == cwd
        {
            return list.clone();
        }
        let mut files: Vec<String> = crate::engine::silent_cmd("git")
            .args(["ls-files", "--cached", "--others", "--exclude-standard"])
            .current_dir(&cwd)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).lines().take(20000).map(str::to_string).collect())
            .unwrap_or_default();
        if files.is_empty() {
            fn walk(root: &std::path::Path, dir: &std::path::Path, depth: usize, out: &mut Vec<String>) {
                if depth > 4 || out.len() > 5000 {
                    return;
                }
                let Ok(rd) = std::fs::read_dir(dir) else { return };
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().to_string();
                    if name.starts_with('.') || matches!(name.as_str(), "node_modules" | "target" | "dist" | "build") {
                        continue;
                    }
                    let p = e.path();
                    if p.is_dir() {
                        walk(root, &p, depth + 1, out);
                    } else if let Ok(rel) = p.strip_prefix(root) {
                        // Match `git ls-files`, which always uses `/`.
                        out.push(rel.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"));
                    }
                }
            }
            walk(std::path::Path::new(&cwd), std::path::Path::new(&cwd), 0, &mut files);
        }
        let mut dirs: std::collections::BTreeSet<String> = Default::default();
        for f in &files {
            let mut p = std::path::Path::new(f).parent();
            while let Some(d) = p.filter(|d| !d.as_os_str().is_empty()) {
                dirs.insert(format!("{}/", d.display()));
                p = d.parent();
            }
        }
        files.extend(dirs);
        let list = std::sync::Arc::new(files);
        self.mention_files = Some((cwd, list.clone()));
        list
    }

    pub fn pick_mention(&mut self, rel: String, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().to_string();
        let start = text.rfind('@').unwrap_or(text.len());
        let mut kept = text[..start].to_string();
        let path = std::path::Path::new(&self.active_cwd()).join(rel.trim_end_matches('/')).display().to_string();
        if std::path::Path::new(&path).exists() {
            if !self.attachments.contains(&path) {
                self.attachments.push(path);
            }
        } else {
            kept.push_str(&format!("@{rel} "));
        }
        self.input.update(cx, |i, cx| i.set_text(kept, cx));
        window.focus(&gpui::Focusable::focus_handle(self.input.read(cx), cx), cx);
        cx.notify();
    }

    pub fn edit_message(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let (text, media) = crate::media_viewer::split_message(&text);
        for item in media {
            let p = item.path.display().to_string();
            if item.path.is_file() && !self.attachments.contains(&p) { self.attachments.push(p); }
        }
        let text = editable_text(&text);
        self.input.update(cx, |i, cx| i.set_text(text, cx));
        window.focus(&gpui::Focusable::focus_handle(self.input.read(cx), cx), cx);
        cx.notify();
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar = !self.sidebar;
        self.sidebar_anim = Some((Instant::now(), self.sidebar));
        cx.notify();
    }

    pub fn open_link(&mut self, url: String, cx: &mut Context<Self>) {
        if let Some(rel) = url.strip_prefix("vouy-file:") {
            // Even looking at a file on a Windows share signs in to whoever runs it.
            if rel.starts_with("//") || rel.starts_with("\\\\") {
                return;
            }
            let p = std::path::Path::new(rel);
            let full = if p.is_absolute() { p.to_path_buf() } else { std::path::Path::new(&self.active_cwd()).join(p) };
            if full.is_file() && let Some(kind) = crate::media_viewer::kind_of(&full) {
                self.open_media(vec![crate::media_viewer::Attachment { path: full, kind }], 0, cx);
                return;
            }
            if full.is_file() {
                self.show_file(full.display().to_string(), cx);
                if !self.right_panel {
                    self.toggle_right_panel(cx);
                }
            } else {
                self.engine_error = Some(crate::tf!("{file} is not in this project", file = rel));
            }
            cx.notify();
            return;
        }
        if !crate::preview::supported() {
            if let Some(u) = crate::preview::normalize_url(&url) {
                crate::media_viewer::follow_link(&u);
            }
            return;
        }
        if !self.open_tabs.contains(&RightTab::Browser) {
            self.open_tabs.push(RightTab::Browser);
        }
        self.right_tab = RightTab::Browser;
        self.load_preview_url(url, cx);
        if !self.right_panel {
            self.toggle_right_panel(cx);
        }
        cx.notify();
    }

    pub fn toggle_right_panel(&mut self, cx: &mut Context<Self>) {
        self.right_panel = !self.right_panel;
        self.right_anim = Some((Instant::now(), self.right_panel));
        if self.right_panel {
            self.refresh_git(cx);
            if self.right_tab == RightTab::Files {
                let cwd = self.active_cwd();
                self.load_dir(cwd, cx);
            }
            if self.right_tab == RightTab::Browser && self.preview_loaded.is_empty()
                && let Some(u) = self.session().and_then(|s| s.detect_preview_url())
            {
                self.load_preview_url(u, cx);
            }
        }
        cx.notify();
    }

    pub fn right_panel_width(&mut self) -> Option<f32> {
        let full = self.right_width;
        match self.right_anim {
            Some((start, opening)) => {
                let t = (start.elapsed().as_secs_f32() / 0.22).min(1.);
                let e = 1. - (1. - t).powi(3);
                if t >= 1. {
                    self.right_anim = None;
                    return self.right_panel.then_some(full);
                }
                Some(full * if opening { e } else { 1. - e })
            }
            None => self.right_panel.then_some(full),
        }
    }

    pub fn open_preview(&mut self, url: Option<String>, cx: &mut Context<Self>) {
        if !self.open_tabs.contains(&RightTab::Browser) {
            self.open_tabs.push(RightTab::Browser);
        }
        self.right_tab = RightTab::Browser;
        if !self.right_panel {
            self.right_panel = true;
            self.right_anim = Some((Instant::now(), true));
        }
        let target = url.or_else(|| self.session().and_then(|s| s.detect_preview_url()));
        if let Some(u) = target {
            self.load_preview_url(u, cx);
        }
        cx.notify();
    }

    pub fn load_dir(&mut self, dir: String, cx: &mut Context<Self>) {
        if dir.is_empty() {
            return;
        }
        let d = dir.clone();
        cx.spawn(async move |this, cx| {
            let entries = cx.background_executor().spawn(async move { read_dir_entries(&d) }).await;
            let _ = this.update(cx, |app, cx| {
                app.dir_cache.insert(dir, entries);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_dir(&mut self, dir: String, cx: &mut Context<Self>) {
        if !self.expanded_dirs.remove(&dir) {
            self.expanded_dirs.insert(dir.clone());
            if !self.dir_cache.contains_key(&dir) {
                self.load_dir(dir, cx);
            }
        }
        cx.notify();
    }


    pub fn load_preview_url(&mut self, raw: String, cx: &mut Context<Self>) {
        let Some(url) = crate::preview::normalize_url(&raw) else { return };
        self.preview_loaded = url.clone();
        self.preview_url.update(cx, |i, cx| i.set_text(url.clone(), cx));
        if let Some(id) = self.preview_id {
            crate::preview::load(id, &url);
        }
        cx.notify();
    }

    pub fn sync_preview(&mut self, window: &mut Window, bounds: Option<gpui::Bounds<gpui::Pixels>>, visible: bool) {
        if let Some(b) = bounds {
            self.preview_bounds = Some(b);
        }
        if visible && self.preview_id.is_none() && crate::preview::supported() {
            self.preview_id = crate::preview::create(window);
            if let Some(id) = self.preview_id {
                if self.preview_loaded.is_empty()
                    && let Some(u) = self.session().and_then(|s| s.detect_preview_url())
                {
                    self.preview_loaded = u;
                }
                if !self.preview_loaded.is_empty() {
                    crate::preview::load(id, &self.preview_loaded);
                }
            }
        }
        if let Some(id) = self.preview_id {
            crate::preview::sync_frame(id, Some(window), self.preview_bounds, visible);
            if visible {
                let now = Instant::now();
                let same_bounds = self
                    .last_preview_sync
                    .as_ref()
                    .is_some_and(|(prev_b, prev_t)| Some(*prev_b) == self.preview_bounds && now.duration_since(*prev_t) < Duration::from_millis(150));
                if !same_bounds {
                    if let Some(b) = self.preview_bounds {
                        self.last_preview_sync = Some((b, now));
                    }
                    let st = crate::preview::state(id);
                    self.preview_state = st;
                    self.preview_errors = crate::preview::error_count(id);
                    if self.preview_console_open {
                        self.preview_console = crate::preview::console_logs(id);
                    }
                }
            }
        }
    }

    pub fn poll_preview_inspect(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.preview_id else { return };
        // A page can report a pick by itself. Only one the person asked for may
        // write in the message box.
        if let Some(raw) = crate::preview::take_inspected(id).filter(|_| self.preview_inspect) {
            self.preview_inspect = false;
            let info: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
            let sel = info["selector"].as_str().unwrap_or("element");
            let txt = info["text"].as_str().unwrap_or("");
            let url = if self.preview_state.url.is_empty() { self.preview_loaded.as_str() } else { self.preview_state.url.as_str() };
            let note = if txt.is_empty() {
                format!("Inspecting `{sel}` on {url}: ")
            } else {
                format!("Inspecting `{sel}` (\"{txt}\") on {url}: ")
            };
            self.attach_preview_screenshot(cx);
            self.input.update(cx, |i, cx| {
                let cur = i.text().to_string();
                let next = if cur.trim().is_empty() { note } else { format!("{cur}\n{note}") };
                i.set_text(next, cx);
            });
            cx.notify();
        }
    }

    pub fn attach_preview_screenshot(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.preview_id else { return };
        let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let path = crate::config::dir().join("cache/preview").join(format!("shot-{ts}.png"));
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move { crate::preview::snapshot(id, &path).then(|| path.to_string_lossy().to_string()) })
                .await;
            if let Some(p) = saved {
                let _ = this.update(cx, |app, cx| {
                    if !app.attachments.contains(&p) {
                        app.attachments.push(p);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn folio_key(&self) -> String {
        self.active.clone().unwrap_or_else(|| {
            let cwd = self.active_cwd();
            if cwd.is_empty() { "default".into() } else { cwd }
        })
    }

    pub fn open_right_tab(&mut self, tab: RightTab, cx: &mut Context<Self>) {
        if !self.open_tabs.contains(&tab) {
            self.open_tabs.push(tab);
        }
        self.right_tab = tab;
        if !self.right_panel {
            self.right_panel = true;
            self.right_anim = Some((Instant::now(), true));
        }
        match tab {
            RightTab::Review => self.refresh_git(cx),
            RightTab::Files => {
                let cwd = self.active_cwd();
                self.load_dir(cwd, cx);
            }
            RightTab::Simulator => self.refresh_simulators(cx),
            RightTab::Folios => {
                self.folio_scope.clear();
                self.refresh_folios();
            }
            _ => {}
        }
        cx.notify();
    }

    pub fn close_right_tab(&mut self, tab: RightTab, cx: &mut Context<Self>) {
        if !self.studio_close(tab, cx) {
            return;
        }
        if self.open_tabs.len() <= 1 {
            self.toggle_right_panel(cx);
            return;
        }
        self.open_tabs.retain(|t| *t != tab);
        if self.right_tab == tab {
            self.right_tab = self.open_tabs[0];
        }
        cx.notify();
    }

    pub fn refresh_simulators(&mut self, cx: &mut Context<Self>) {
        if !crate::ios_sim::available() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let devs = cx.background_executor().spawn(async { crate::ios_sim::list_devices() }).await;
            let _ = this.update(cx, |app, cx| {
                app.sim_devices = devs;
                let selected_booted = app.sim_devices.iter().any(|d| Some(d.udid.as_str()) == app.sim_selected.as_deref() && d.booted);
                if !selected_booted
                    && let Some(booted) = app.sim_devices.iter().find(|d| d.booted)
                {
                    app.sim_selected = Some(booted.udid.clone());
                } else if !app.sim_devices.iter().any(|d| Some(d.udid.as_str()) == app.sim_selected.as_deref()) {
                    let saved = crate::db::pref("last_sim_udid").and_then(|v| v.as_str().map(str::to_string));
                    app.sim_selected = saved
                        .filter(|u| app.sim_devices.iter().any(|d| &d.udid == u))
                        .or_else(|| app.sim_devices.first().map(|d| d.udid.clone()));
                }
                if app.sim_devices.iter().any(|d| Some(d.udid.as_str()) == app.sim_selected.as_deref() && d.booted) {
                    app.ensure_sim_poll(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn sim_boot_or_stop(&mut self, boot: bool, cx: &mut Context<Self>) {
        let Some(udid) = self.sim_selected.clone() else { return };
        self.sim_busy = true;
        self.sim_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    if boot {
                        crate::ios_sim::boot(&udid)
                    } else {
                        crate::ios_sim::shutdown(&udid)
                    }
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.sim_busy = false;
                if let Err(e) = res {
                    app.sim_error = Some(e);
                } else if !boot {
                    app.sim_frame = None;
                }
                app.refresh_simulators(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn ensure_sim_poll(&mut self, cx: &mut Context<Self>) {
        if self.sim_polling {
            return;
        }
        self.sim_polling = true;
        cx.spawn(async move |this, cx| {
            loop {
                let state = this.update(cx, |app, _| {
                    let visible = app.right_panel && app.right_tab == RightTab::Simulator && !app.settings_open && !app.tides.open;
                    let udid = app.sim_selected.clone().filter(|u| app.sim_devices.iter().any(|d| &d.udid == u && d.booted));
                    (visible, udid)
                });
                let Ok((visible, Some(udid))) = state else {
                    let _ = this.update(cx, |app, _| app.sim_polling = false);
                    break;
                };
                if visible {
                    let u2 = udid.clone();
                    let bytes = cx.background_executor().spawn(async move { crate::ios_sim::live_frame_bytes(&u2).ok() }).await;
                    let _ = this.update(cx, |app, cx| {
                        if let Some(b) = bytes {
                            app.sim_frame = Some(Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Jpeg, b)));
                            cx.notify();
                        }
                    });
                }
                cx.background_executor().timer(Duration::from_millis(1600)).await;
            }
        })
        .detach();
    }

    pub fn open_simulator_panel(&mut self, udid: Option<String>, cx: &mut Context<Self>) {
        if !crate::ios_sim::available() {
            return;
        }
        if let Some(u) = udid {
            self.sim_selected = Some(u.clone());
            let _ = crate::db::set_pref("last_sim_udid", json!(u));
        }
        self.open_right_tab(RightTab::Simulator, cx);
    }

    pub fn refresh_folios(&mut self) {
        let key = self.folio_key();
        if self.folio_scope != key {
            self.folio_scope = key.clone();
            self.folios = crate::folios::load_all(&key);
            if !self.folios.iter().any(|f| Some(f.id.as_str()) == self.active_folio.as_deref()) {
                self.active_folio = self.folios.first().map(|f| f.id.clone());
            }
        }
    }

    pub fn refresh_git(&mut self, cx: &mut Context<Self>) {
        let cwd = self.active_cwd();
        if cwd.is_empty() {
            return;
        }
        if self.git_cwd != cwd {
            self.git_changes.clear();
            self.git_branch = None;
            self.git_branches.clear();
            self.git_status_msg = None;
            self.commit_status = None;
            self.project_hints.clear();
            self.idea_offset = 0;
        }
        self.probe_worktree(cx);
        self.checkpoint_warm(&cwd);
        let same_workspace = self.git_cwd == cwd;
        self.git_cwd = cwd.clone();
        self.git_revision = self.git_revision.wrapping_add(1);
        let revision = self.git_revision;
        let requested = cwd.clone();
        cx.spawn(async move |this, cx| {
            if same_workspace {
                cx.background_executor().timer(Duration::from_millis(160)).await;
                if !this.update(cx, |app, _| app.git_revision == revision).unwrap_or(false) {
                    return;
                }
            }
            let snap = cx
                .background_executor()
                .spawn(async move { collect_workspace_snapshot(&cwd) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.git_revision == revision && app.active_cwd() == requested && app.git_cwd == requested {
                    app.git_changes = snap.changes;
                    app.git_branch = snap.branch;
                    app.git_branches = snap.branches;
                    app.project_hints = snap.hints;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn checkout_branch(&mut self, branch: String, cx: &mut Context<Self>) {
        let cwd = self.active_cwd();
        let branch = branch.trim().to_string();
        if cwd.is_empty() || branch.is_empty() {
            return;
        }
        if self.git_branch.as_deref() == Some(branch.as_str()) {
            self.menu = None;
            self.git_status_msg = None;
            self.pending_composer_focus = true;
            cx.notify();
            return;
        }
        self.menu = None;
        self.git_status_msg = None;
        cx.notify();
        let target_cwd = cwd.clone();
        let target_branch = branch.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let out = crate::engine::silent_cmd("git")
                        .args(["-C", &target_cwd, "checkout", &target_branch])
                        .output();
                    if let Ok(ref o) = out
                        && !o.status.success()
                        && String::from_utf8_lossy(&o.stderr).contains("already used by worktree")
                        && !crate::worktrees::owns_branch(&target_branch)
                    {
                        return crate::engine::silent_cmd("git")
                            .args(["-C", &target_cwd, "checkout", "--ignore-other-worktrees", &target_branch])
                            .output();
                    }
                    out
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.active_cwd() != cwd {
                    return;
                }
                match res {
                    Ok(out) if out.status.success() => {
                        app.git_branch = Some(branch);
                        app.git_status_msg = None;
                        app.pending_composer_focus = true;
                        app.refresh_git(cx);
                    }
                    Ok(out) => {
                        let err = String::from_utf8_lossy(&out.stderr);
                        let msg = err
                            .lines()
                            .map(str::trim)
                            .find(|l| !l.is_empty())
                            .unwrap_or("Could not switch branch.")
                            .to_string();
                        app.git_status_msg = Some(msg);
                        cx.notify();
                    }
                    Err(e) => {
                        app.git_status_msg = Some(format!("Git error: {e}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub fn create_vouy_branch(&mut self, raw_name: String, cx: &mut Context<Self>) {
        let Some(full_branch) = normalize_vouy_branch(&raw_name) else {
            self.git_status_msg = Some("Enter a valid branch name.".into());
            cx.notify();
            return;
        };
        let cwd = self.active_cwd();
        if cwd.is_empty() {
            return;
        }
        self.git_status_msg = None;
        cx.notify();
        let target_cwd = cwd.clone();
        let target_branch = full_branch.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    crate::engine::silent_cmd("git")
                        .args(["-C", &target_cwd, "checkout", "-b", &target_branch])
                        .output()
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.active_cwd() != cwd {
                    return;
                }
                match res {
                    Ok(out) if out.status.success() => {
                        app.git_branch = Some(full_branch);
                        app.git_status_msg = None;
                        app.branch_input.update(cx, |i, cx| i.clear(cx));
                        app.menu = None;
                        app.pending_composer_focus = true;
                        app.refresh_git(cx);
                    }
                    Ok(out) => {
                        let err = String::from_utf8_lossy(&out.stderr);
                        let msg = err
                            .lines()
                            .map(str::trim)
                            .find(|l| !l.is_empty())
                            .unwrap_or("Could not create branch.")
                            .to_string();
                        app.git_status_msg = Some(msg);
                        cx.notify();
                    }
                    Err(e) => {
                        app.git_status_msg = Some(format!("Git error: {e}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn persist_collapsed_projects(&self) {
        let mut list: Vec<String> = self
            .collapsed
            .iter()
            .map(|p| threads::norm_path(p))
            .filter(|p| !p.is_empty())
            .collect();
        list.sort();
        list.dedup();
        let _ = crate::db::set_pref("collapsed_projects", json!(list));
    }

    pub fn sidebar_width(&mut self) -> Option<f32> {
        let full = self.side.width;
        match self.sidebar_anim {
            Some((start, opening)) => {
                let t = (start.elapsed().as_secs_f32() / 0.22).min(1.);
                let e = 1. - (1. - t).powi(3);
                if t >= 1. {
                    self.sidebar_anim = None;
                    return self.sidebar.then_some(full);
                }
                Some(full * if opening { e } else { 1. - e })
            }
            None => self.sidebar.then_some(full),
        }
    }

    fn insert_thread(&mut self, id: &str, cwd: &str, title: String) {
        let project = crate::worktrees::project_of(cwd);
        crate::threads::remember(&project);
        let title = if threads::placeholder(&title) { crate::i18n::tr("New task") } else { title };
        let t = Thread { id: id.into(), title, workspace: cwd.into(), updated: threads::now_ms(), ..Default::default() };
        let norm_cwd = crate::threads::norm_path(&project);
        if let Some(p) = self.projects.iter_mut().find(|p| crate::threads::norm_path(&p.path) == norm_cwd) {
            p.threads.insert(0, t);
        } else {
            let name = threads::display_name(&project);
            self.projects.insert(0, Project { path: project, name, threads: vec![t] });
        }
    }

    pub fn refresh_threads(&mut self) {
        let fresh = threads::load();
        if !fresh.is_empty() {
            let pending: Vec<(String, String, String)> = self
                .sessions
                .values()
                .filter(|s| !s.draft && !fresh.iter().any(|p| p.threads.iter().any(|t| t.id == s.id)))
                .map(|s| (s.id.clone(), s.cwd.clone(), s.title.clone().unwrap_or_default()))
                .collect();
            self.projects = fresh;
            for (id, cwd, title) in pending {
                self.insert_thread(&id, &cwd, title);
            }
        }
        self.sync_thread_titles();
    }

    fn sync_thread_titles(&mut self) {
        for p in &mut self.projects {
            for t in &mut p.threads {
                if let Some(s) = self.sessions.get(&t.id)
                    && let Some(title) = &s.title
                    && !threads::placeholder(title)
                {
                    t.title = title.clone();
                }
            }
        }
    }

    pub fn fork_thread(&mut self, id: String, cx: &mut Context<Self>) {
        let before: std::collections::HashSet<String> = self.projects.iter().flat_map(|p| p.threads.iter().map(|t| t.id.clone())).collect();
        let cwd = self.projects.iter().flat_map(|p| p.threads.iter()).find(|t| t.id == id).map(|t| crate::worktrees::live_cwd(&t.workspace)).unwrap_or_else(|| self.cwd.clone());
        cx.spawn(async move |this, cx| {
            let dir = cwd.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    let out = crate::engine::command().args(["session", "fork", &id]).current_dir(&dir).stdin(std::process::Stdio::null()).output().map_err(|e| e.to_string())?;
                    if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(()) => {
                        app.refresh_threads();
                        let fresh = app.projects.iter().flat_map(|p| p.threads.iter()).filter(|t| !before.contains(&t.id)).max_by_key(|t| t.updated).cloned();
                        match fresh {
                            Some(t) => app.open(&t, cx),
                            None => app.engine_error = Some(crate::i18n::tr("Could not fork this chat")),
                        }
                    }
                    Err(e) => app.engine_error = Some(if e.is_empty() { crate::i18n::tr("Could not fork this chat") } else { e }),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_archive(&mut self, id: String, cx: &mut Context<Self>) {
        let archive = !self.archived.contains(&id);
        self.archive_chats(vec![id], archive, cx);
    }

    pub fn toggle_pin_thread(&mut self, id: String, cx: &mut Context<Self>) {
        self.menu = None;
        self.menu_pos = None;
        if !self.pinned_threads.remove(&id) {
            self.pinned_threads.insert(id);
        }
        if let Err(e) = crate::db::set_pref("pinned_threads", json!(self.pinned_threads)) {
            self.engine_error = Some(e);
        }
        cx.notify();
    }

    pub fn hide_project(&mut self, path: String, cx: &mut Context<Self>) {
        self.menu = None;
        self.menu_pos = None;
        let key = crate::threads::norm_path(&path);
        if self.renaming.as_deref().is_some_and(|p| crate::threads::norm_path(p) == key) {
            self.renaming = None;
        }
        crate::threads::set_hidden(&path, true);
        crate::threads::forget(&path);
        let removed_ids: HashSet<String> = self
            .projects
            .iter()
            .filter(|p| crate::threads::norm_path(&p.path) == key)
            .flat_map(|p| p.threads.iter().map(|t| t.id.clone()))
            .collect();
        self.projects.retain(|p| crate::threads::norm_path(&p.path) != key);
        self.collapsed.retain(|p| crate::threads::norm_path(p) != key);
        self.persist_collapsed_projects();
        self.expanded.retain(|p| crate::threads::norm_path(p) != key);
        if !removed_ids.is_empty() {
            for id in &removed_ids {
                self.unseen.remove(id);
            }
        }
        let active_removed = self.active.as_ref().is_some_and(|id| removed_ids.contains(id));
        if active_removed || crate::threads::norm_path(&self.cwd) == key {
            let next_cwd = self
                .projects
                .first()
                .map(|p| p.path.clone())
                .unwrap_or_else(|| {
                    dirs::home_dir()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_default()
                });
            self.cwd = next_cwd;
            self.active = None;
            self.new_thread(cx);
        }
        cx.notify();
    }

    pub fn toggle_pin(&mut self, path: String, cx: &mut Context<Self>) {
        self.menu = None;
        self.menu_pos = None;
        let _ = crate::db::set_project_pinned(&path, !crate::db::project_pinned(&path));
        self.refresh_threads();
        cx.notify();
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        crate::computer::hide_overlay();
        if let Some(s) = self.active.as_ref().and_then(|id| self.sessions.get_mut(id)) {
            s.queue.clear();
            if s.running { crate::view_pet::stopped(&s.id, cx); }
            self.undo.cancel(&s.id);
            s.engine.notify("session/cancel", json!({"sessionId": s.id}));
            if let Some(p) = s.permission.take() {
                p.respond(json!({"outcome": {"outcome": "cancelled"}}));
            }
        }
        cx.notify();
    }

    fn typed_setting(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some((cmd, arg)) = text.strip_prefix('/').and_then(|t| t.split_once(' ')) else { return false };
        let arg = arg.trim();
        let category = match cmd {
            "model" => "model",
            "effort" => "thought_level",
            "permissions" | "mode" => "mode",
            "fast" => "fast",
            _ => return false,
        };
        let opt = if category == "fast" {
            self.session().and_then(|s| s.config.iter().find(|c| c.id.contains("fast") || c.name.to_lowercase().contains("fast")).cloned())
        } else {
            self.config(category).cloned()
        };
        let Some(opt) = opt else { return false };
        let value = match category {
            "mode" => pick_permission_mode(&opt.options, arg),
            "model" => pick_choice(&crate::view_chat::merged_models(&opt.options, cx.global::<crate::model_catalog::Live>(), &opt.current), arg).or_else(|| pick_choice(&opt.options, arg)),
            _ => pick_choice(&opt.options, arg),
        };
        let Some(value) = value else {
            self.engine_error = Some(crate::tf!("No {setting} matches \"{value}\"", setting = opt.name.to_lowercase(), value = arg));
            self.input.update(cx, |i, cx| i.clear(cx));
            cx.notify();
            return true;
        };
        self.input.update(cx, |i, cx| i.clear(cx));
        if category == "model" {
            self.set_model_effort(value, None, cx);
        } else {
            self.set_config(opt.id.clone(), value, cx);
        }
        true
    }

    pub fn set_config(&mut self, config_id: String, value: String, cx: &mut Context<Self>) {
        let keep_open = self
            .active
            .as_ref()
            .and_then(|id| self.sessions.get(id))
            .and_then(|s| s.config.iter().find(|c| c.id == config_id))
            .is_some_and(|c| c.category == "thought_level");
        if !keep_open {
            self.menu = None;
        }
        if self.set_after_reload(&config_id, &value, cx) {
            cx.notify();
            return;
        }
        let Some(s) = self.active.as_ref().and_then(|id| self.sessions.get_mut(id)) else { return };
        let Some(c) = s.config.iter().find(|c| c.id == config_id) else { return };
        if c.category == "model" {
            self.set_model_effort(value, None, cx);
            return;
        }
        let remember = c.category != "thought_level";
        let mode_pick = usize::from(c.category == "mode");
        if c.category == "thought_level" {
            if let Some(opt) = s.config.iter_mut().find(|c| c.id == config_id) {
                opt.current = value.clone();
            }
            cx.notify();
        }
        let engine = s.engine.clone();
        let sid = s.id.clone();
        self.mode_picks_waiting += mode_pick;
        let reply = engine.call("session/set_config_option", json!({"sessionId": sid, "configId": config_id, "value": value}));
        cx.spawn(async move |this, cx| {
            let result = reply.await.unwrap_or_else(|_| Err(crate::i18n::tr("Session disconnected")));
            let _ = this.update(cx, |app, cx| {
                app.mode_picks_waiting -= mode_pick;
                let active = app.active.as_deref() == Some(&sid);
                let Some(session) = app.sessions.get_mut(&sid).filter(|s| s.engine.key == engine.key) else { return };
                match result {
                    Ok(v) => {
                        if let Some(list) = v["configOptions"].as_array().filter(|l| !l.is_empty()) {
                            session.config = list.iter().map(ConfigOption::parse).collect();
                        } else if let Some(option) = session.config.iter_mut().find(|c| c.id == config_id) {
                            option.current = value;
                        }
                        if active {
                            app.last_config = session.config.clone();
                        }
                        if remember && let Some(option) = session.config.iter().find(|c| c.id == config_id) {
                            match crate::db::set_pref(&format!("last_cfg_{config_id}"), json!(option.current)) {
                                Ok(()) if active && !session.draft => app.reset_draft(cx),
                                Err(e) if active => app.engine_error = Some(e),
                                _ => {}
                            }
                        }
                    }
                    Err(e) if active => app.engine_error = Some(e),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn set_model_effort(&mut self, model: String, effort: Option<String>, cx: &mut Context<Self>) {
        self.menu = None;
        self.hover_model = None;
        if self.crew.open {
            self.set_crew_model(Some(model), cx);
            return;
        }
        if self.glide.open {
            self.glide.selected_model = model.clone();
            if let Some(ref eff) = effort {
                self.glide.thinking_mode = !matches!(eff.as_str(), "instant" | "low" | "none" | "minimal");
            }
            cx.notify();
            return;
        }
        if self.pick_after_reload(&model) {
            cx.notify();
            return;
        }
        if let Some(s) = self.session()
            && let Some(used) = s.config.iter().find(|c| c.category == "model").map(|c| c.current.clone())
            && !s.engine.knows(provider_of(&model))
        {
            return self.pick_on_fresh_engine(model, &used, cx);
        }
        self.change_model(model, cx).detach();
    }

    pub(crate) fn change_model(&mut self, model: String, cx: &mut Context<Self>) -> gpui::Task<bool> {
        let Some(s) = self.active.as_ref().and_then(|id| self.sessions.get_mut(id)) else { return gpui::Task::ready(false) };
        let Some((model_config_id, used)) = s.config.iter().find(|c| c.category == "model").map(|c| (c.id.clone(), c.current.clone())) else {
            if !self.active.as_ref().is_some_and(|id| self.opening.contains_key(id)) {
                self.engine_error = Some(crate::i18n::tr("Reopen this task to retry loading before sending."));
            }
            cx.notify();
            return gpui::Task::ready(false);
        };
        let old_model = Some(used);
        let engine = s.engine.clone();
        let sid = s.id.clone();
        for c in s.config.iter_mut() {
            if c.category == "model" {
                c.current = model.clone();
            }
        }
        s.usage = None;
        s.model_asked = Some(model.clone());
        self.last_config = s.config.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let model_result = engine
                .request("session/set_config_option", json!({"sessionId": sid, "configId": model_config_id, "value": model}))
                .await;
            let final_result = model_result;
            this.update(cx, |app, cx| {
                if !app.sessions.get(&sid).is_some_and(|s| s.engine.key == engine.key && s.model_asked.as_ref() == Some(&model)) {
                    return false;
                }
                let changed = final_result.is_ok();
                match final_result {
                    Ok(value) => {
                        let _ = crate::db::set_pref("last_model", json!(model));

                        crate::config::set_default_model(&model);
                        if app.active.as_deref() == Some(&sid) && app.sessions.get(&sid).is_some_and(|s| !s.draft) {
                            app.reset_draft(cx);
                        }
                        if let (Some(session), Some(options)) = (app.sessions.get_mut(&sid), value["configOptions"].as_array().filter(|options| !options.is_empty())) {
                            session.config = options.iter().map(ConfigOption::parse).collect();
                            if app.active.as_deref() == Some(&sid) {
                                app.last_config = session.config.clone();
                            }
                        }
                    }
                    Err(error) => {
                        if let Some(session) = app.sessions.get_mut(&sid) {
                            for config in &mut session.config {
                                if config.category == "model"
                                    && let Some(value) = &old_model
                                {
                                    config.current = value.clone();
                                }
                            }
                            if app.active.as_deref() == Some(&sid) {
                                app.last_config = session.config.clone();
                            }
                        }
                        if app.active.as_deref() == Some(&sid) {
                            app.engine_error = Some(error);
                        }
                    }
                }
                cx.notify();
                changed
            })
            .unwrap_or(false)
        })
    }

    pub fn answer(&mut self, option: Option<String>, cx: &mut Context<Self>) {
        let Some(s) = self.active.as_ref().and_then(|id| self.sessions.get_mut(id)) else { return };
        if let Some(p) = s.permission.take() {
            let outcome = match option {
                Some(id) => json!({"outcome": {"outcome": "selected", "optionId": id}}),
                None => json!({"outcome": {"outcome": "cancelled"}}),
            };
            p.respond(outcome);
        }
        self.pending_composer_focus = true;
        cx.notify();
    }

    /// Something waits for an answer: says so, wherever the user is.
    fn asked(&mut self, sid: &str, cx: &mut Context<Self>) {
        let Some(s) = self.sessions.get(sid) else { return };
        let question = s.permission.as_ref().is_some_and(|p| p.question);
        if cx.active_window().is_none() {
            let title = s.title.clone().unwrap_or_else(|| crate::i18n::tr("Task"));
            crate::notices::tell(crate::notices::Kind::Answer, &title, &crate::i18n::tr(if question { "Vouy has a question" } else { "Vouy needs your OK" }), sid);
        }
        if self.active.as_deref() == Some(sid) {
            self.answer_input.update(cx, |i, cx| i.clear(cx));
            if !crate::view_chat::above_latest(self.scroll.max_offset().y, self.scroll.offset().y) {
                self.scroll.scroll_to_bottom();
            }
        }
        if crate::db::pref("sound").and_then(|v| v.as_bool()).unwrap_or(true) {
            crate::config::play_attention_sound();
        }
    }

    fn incoming(&mut self, key: u64, msg: Incoming, cx: &mut Context<Self>) {
        let owner = self.owners.get(&key).cloned();
        match msg {
            Incoming::Notification { method, params } => {
                if self.sub_incoming(key, &method, &params, cx) {
                    return;
                }
                if method == "session/update" {
                    if let Some(s) = self.replays.get_mut(&key) {
                        if params["sessionId"].as_str().is_none_or(|id| id == s.id) { s.apply(&params["update"]); }
                        return;
                    }
                    let sid = params["sessionId"].as_str().map(str::to_string).or(owner);
                    if let Some(s) = sid.and_then(|id| self.sessions.get_mut(&id)).filter(|s| s.engine.key == key) {
                        let before = s.title.clone();
                        let update_kind = params["update"]["sessionUpdate"].as_str().unwrap_or_default();
                        let update_status = params["update"]["status"].as_str().unwrap_or_default();
                        let waited = s.permission.as_ref().map(|p| p.rpc_id.clone());
                        s.apply(&params["update"]);
                        let asks = s.permission.as_ref().filter(|p| Some(&p.rpc_id) != waited.as_ref()).map(|_| s.id.clone());
                        if s.title.as_deref().is_some_and(threads::placeholder) { s.title = before.clone(); }
                        if s.title != before {
                            let (id, title, cwd) = (s.id.clone(), s.title.clone().unwrap_or_default(), s.cwd.clone());
                            let turns = s.items.iter().filter(|i| matches!(i, Item::User { .. })).count().max(1);
                            if !title.is_empty() && !threads::placeholder(&title) {
                                let _ = crate::threads::persist_title(&id, &cwd, &title, crate::threads::now_ms(), turns);
                            }
                            for p in &mut self.projects {
                                if let Some(t) = p.threads.iter_mut().find(|t| t.id == id) {
                                    t.title = title.clone();
                                }
                            }
                        }
                        if self.active.as_deref() == Some(s.id.as_str()) {
                            if s.running && !crate::view_chat::above_latest(self.scroll.max_offset().y, self.scroll.offset().y) {
                                self.scroll.scroll_to_bottom();
                            }
                            if update_kind == "tool_call_update" && matches!(update_status, "completed" | "failed") {
                                let tool_kind = params["update"]["kind"].as_str().unwrap_or("");
                                let mutating = !matches!(tool_kind, "read" | "search" | "list" | "think" | "fetch");
                                if mutating && self.right_panel {
                                    self.refresh_git(cx);
                                }
                            }
                        }
                        if let Some(sid) = asks {
                            self.asked(&sid, cx);
                        }
                    }
                }
            }
            Incoming::Request { id, method, mut params } => {
                let inner = (method == "libvouy/tool_call").then(|| crate::toolkit::unwrap(params["name"].as_str().unwrap_or(""), &params["input"])).flatten();
                let Some(s) = owner.and_then(|sid| self.sessions.get_mut(&sid)).filter(|s| s.engine.key == key) else { return };
                if params["sessionId"].as_str().is_some_and(|sid| sid != s.id) {
                    s.engine.respond_error(id);
                    return;
                }
                if let Some((name, input)) = inner.as_ref().filter(|i| crate::toolkit::listed(&i.0)) {
                    params["name"] = json!(name);
                    params["input"] = input.clone();
                }
                if method == "session/request_permission" {
                    if s.permission.is_some() {
                        // Never replace an unanswered prompt or leave its caller waiting.
                        s.engine.respond(id, json!({"outcome": {"outcome": "cancelled"}}));
                        return;
                    }
                    s.permission = Some(Permission::new(id, s.engine.clone(), &params["toolCall"], &params["options"]));
                    let sid = s.id.clone();
                    self.asked(&sid, cx);
                } else if inner.as_ref().is_some_and(|i| !crate::toolkit::listed(&i.0)) {
                    let name = inner.map(|i| i.0).unwrap_or_default();
                    s.engine.respond(id, json!({"content": crate::toolkit::unknown(&name), "isError": true}));
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("todo") {
                    let entries: Vec<crate::session::PlanEntry> = params["input"]["items"].as_array().into_iter().flatten().map(|e| crate::session::PlanEntry { content: e["content"].as_str().unwrap_or_default().to_string(), status: e["status"].as_str().unwrap_or("pending").to_string() }).filter(|e| !e.content.is_empty()).collect();
                    s.set_plan(entries);
                    s.engine.respond(id, json!({"content": "Checklist updated."}));
                    cx.notify();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("browser_inspect") {
                    let engine = s.engine.clone();
                    if let Some(u) = params["input"]["url"].as_str().filter(|u| !u.trim().is_empty()) {
                        self.open_preview(Some(u.to_string()), cx);
                    }
                    if let Some(pid) = self.preview_id {
                        let st = crate::preview::state(pid);
                        let logs = crate::view_right::inspection_logs(&crate::preview::console_logs(pid));
                        let errs = crate::preview::error_count(pid);
                        let url = if st.url.is_empty() { self.preview_loaded.clone() } else { st.url };
                        cx.background_executor()
                            .spawn(async move {
                                let dom = crate::preview::dom_summary(pid);
                                let reply = json!({"url": url, "loading": st.loading, "errorCount": errs, "console": logs, "dom": serde_json::from_str::<serde_json::Value>(&dom).unwrap_or(json!(dom))}).to_string();
                                engine.respond(id, json!({"content": reply}));
                            })
                            .detach();
                    } else {
                        engine.respond(id, json!({"content": "No built-in browser preview is open yet. Pass a url parameter to open one."}));
                    }
                    cx.notify();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("browser_screenshot") {
                    let engine = s.engine.clone();
                    if let Some(pid) = self.preview_id {
                        let errs = crate::preview::error_count(pid);
                        let url = if self.preview_state.url.is_empty() { self.preview_loaded.clone() } else { self.preview_state.url.clone() };
                        let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                        let path = crate::config::dir().join("cache/preview").join(format!("shot-{ts}.png"));
                        cx.background_executor()
                            .spawn(async move {
                                let reply = if crate::preview::snapshot(pid, &path) {
                                    json!({"path": path.to_string_lossy(), "url": url, "errorCount": errs}).to_string()
                                } else {
                                    "Could not capture browser screenshot.".to_string()
                                };
                                engine.respond(id, json!({"content": reply}));
                            })
                            .detach();
                    } else {
                        engine.respond(id, json!({"content": "No built-in browser preview is open to screenshot."}));
                    }
                    cx.notify();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("preview_audit") {
                    let engine = s.engine.clone();
                    let raw_url = params["input"]["url"]
                        .as_str()
                        .filter(|u| !u.trim().is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| {
                            if !self.preview_state.url.is_empty() {
                                self.preview_state.url.clone()
                            } else {
                                self.preview_loaded.clone()
                            }
                        });
                    let Some(url) = crate::preview::normalize_url(&raw_url) else {
                        engine.respond(id, json!({"content": "Provide a url to audit (or open a page in the built-in preview first)."}));
                        return;
                    };
                    let wait_ms = params["input"]["wait_ms"]
                        .as_u64()
                        .unwrap_or(600)
                        .clamp(100, 5000) as u32;
                    let ts = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0);
                    let cache_dir = crate::config::dir().join("cache/preview");
                    let desktop_path = cache_dir.join(format!("audit-{ts}-desktop.png"));
                    let mobile_path = cache_dir.join(format!("audit-{ts}-mobile.png"));
                    cx.background_executor()
                        .spawn(async move {
                            use base64::Engine as _;
                            let desktop_raw = crate::preview::audit_viewport(&url, 1440, 900, wait_ms, &desktop_path);
                            let mobile_raw = crate::preview::audit_viewport(&url, 390, 844, wait_ms, &mobile_path);
                            if desktop_raw.is_none() && mobile_raw.is_none() {
                                engine.respond(
                                    id,
                                    json!({"content": "Offscreen preview_audit is unavailable on this platform or the page failed to load."}),
                                );
                                return;
                            }
                            let parse_report = |raw: Option<String>| -> serde_json::Value {
                                match raw {
                                    Some(s) => serde_json::from_str::<serde_json::Value>(&s).unwrap_or_else(|_| json!(s)),
                                    None => serde_json::Value::Null,
                                }
                            };
                            let mut images: Vec<serde_json::Value> = Vec::new();
                            let mut total_b64 = 0usize;
                            for path in [&desktop_path, &mobile_path] {
                                if let Ok(bytes) = std::fs::read(path)
                                    && !bytes.is_empty()
                                {
                                    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                                    if b64.len() <= 4_800_000 && total_b64 + b64.len() <= 7_500_000 {
                                        total_b64 += b64.len();
                                        images.push(json!({
                                            "type": "image",
                                            "data": b64,
                                            "mimeType": "image/png"
                                        }));
                                    }
                                }
                            }
                            let summary = json!({
                                "url": url,
                                "desktop": parse_report(desktop_raw),
                                "mobile": parse_report(mobile_raw),
                                "desktopPath": desktop_path.to_string_lossy(),
                                "mobilePath": mobile_path.to_string_lossy()
                            })
                            .to_string();
                            if !images.is_empty() {
                                engine.respond(
                                    id,
                                    json!({
                                        "contentType": "rich",
                                        "content": serde_json::json!({
                                            "text": summary,
                                            "images": images
                                        }).to_string()
                                    }),
                                );
                            } else {
                                engine.respond(id, json!({"content": summary}));
                            }
                        })
                        .detach();
                    cx.notify();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("font_pair_search") {
                    let mood = params["input"]["mood"].as_str();
                    let reply = crate::design_tools::font_pair_search(mood);
                    s.engine.respond(id, json!({"content": reply}));
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("motion_preset") {
                    let name = params["input"]["name"].as_str();
                    let reply = crate::design_tools::motion_preset(name);
                    s.engine.respond(id, json!({"content": reply}));
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("generate_icon_svg") {
                    let name = params["input"]["name"].as_str().unwrap_or("");
                    let size = params["input"]["size"].as_u64().map(|v| v as u32);
                    let reply = crate::design_tools::generate_icon_svg(name, size);
                    s.engine.respond(id, json!({"content": reply}));
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("reference_search") {
                    let query = params["input"]["query"].as_str().unwrap_or("");
                    let limit = params["input"]["limit"].as_u64().map(|v| v as usize);
                    let reply = crate::design_tools::reference_search(std::path::Path::new(&s.cwd), query, limit);
                    s.engine.respond(id, json!({"content": reply}));
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("folio") {
                    let engine = s.engine.clone();
                    let scope = s.id.clone();
                    let action = params["input"]["action"].as_str().unwrap_or("list");
                    let reply = match action {
                        "create" | "update" => {
                            let fid = params["input"]["id"].as_str();
                            let title = params["input"]["title"].as_str().unwrap_or("Untitled");
                            let kind = params["input"]["kind"].as_str().unwrap_or("markdown");
                            let content = params["input"]["content"].as_str().unwrap_or("");
                            match crate::folios::upsert(&scope, fid, title, kind, content) {
                                Ok(f) => {
                                    self.folio_scope = scope.clone();
                                    self.folios = crate::folios::load_all(&scope);
                                    self.active_folio = Some(f.id.clone());
                                    self.folio_editing = false;
                                    self.folio_slide = 0;
                                    if !self.open_tabs.contains(&RightTab::Folios) {
                                        self.open_tabs.push(RightTab::Folios);
                                    }
                                    self.right_tab = RightTab::Folios;
                                    if !self.right_panel {
                                        self.right_panel = true;
                                        self.right_anim = Some((Instant::now(), true));
                                    }
                                    format!("Folio '{}' saved (id: {}).", f.title, f.id)
                                }
                                Err(e) => format!("Failed to save folio: {e}"),
                            }
                        }
                        "delete" => {
                            let fid = params["input"]["id"].as_str().unwrap_or("");
                            crate::folios::remove(&scope, fid);
                            self.folio_scope = scope.clone();
                            self.folios = crate::folios::load_all(&scope);
                            if self.active_folio.as_deref() == Some(fid) {
                                self.active_folio = self.folios.first().map(|f| f.id.clone());
                            }
                            format!("Deleted folio '{fid}'.")
                        }
                        _ => {
                            let list = crate::folios::load_all(&scope);
                            let summary: Vec<serde_json::Value> = list.iter().map(|f| json!({"id": f.id, "title": f.title, "kind": f.kind})).collect();
                            json!(summary).to_string()
                        }
                    };
                    engine.respond(id, json!({"content": reply}));
                    cx.notify();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("team_ask") {
                    let engine = s.engine.clone();
                    let prompt = params["input"]["prompt"].as_str().unwrap_or("").to_string();
                    let models: Vec<String> = params["input"]["models"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
                    cx.background_executor()
                        .spawn(async move {
                            let reply = crate::team::ask(&prompt, &models);
                            engine.respond(id, json!({"content": reply}));
                        })
                        .detach();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("crew_delegate") {
                    let engine = s.engine.clone();
                    let input = params["input"].clone();
                    let cwd = s.cwd.clone();
                    cx.background_executor()
                        .spawn(async move {
                            let reply = crate::crew::delegate_tool(&input, &cwd).unwrap_or_else(|e| format!("Crew delegation error: {e}"));
                            engine.respond(id, json!({"content": reply}));
                        })
                        .detach();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("whiteboard") {
                    let engine = s.engine.clone();
                    let cwd = s.cwd.clone();
                    let front = self.active.as_deref() == Some(s.id.as_str());
                    self.whiteboard_tool(params["input"].clone(), cwd, front, move |reply| engine.respond(id, reply), cx);
                    cx.notify();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("memory_manage") {
                    let engine = s.engine.clone();
                    let input = params["input"].clone();
                    let cwd = s.cwd.clone();
                    // Only what the person wrote can become a memory.
                    let said: Vec<String> = s.items.iter().filter_map(|i| if let Item::User { text, .. } = i { Some(text.clone()) } else { None }).collect();
                    cx.background_executor()
                        .spawn(async move {
                            let reply = crate::memory::run_agent_tool(&input, &cwd, &said).unwrap_or_else(|e| format!("Memory error: {e}"));
                            engine.respond(id, json!({"content": reply}));
                        })
                        .detach();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("media_generate") {
                    let engine = s.engine.clone();
                    let mut input = params["input"].clone();
                    if input["modality"] == "image" && input["model"].as_str().is_none_or(|m| m.trim().is_empty())
                        && let Some(active) = s.config.iter().find(|c| c.category == "model" || c.id == "model")
                        && let Some((provider, model)) = active.current.split_once('/')
                        && matches!(provider, "openrouter" | "openai" | "xai" | "grok")
                        && crate::multimodal::detect_capabilities(model).native_image_gen
                    {
                        input["model"] = json!(active.current);
                    }
                    let cwd = s.cwd.clone();
                    cx.background_executor()
                        .spawn(async move {
                            let reply = crate::multimodal::run_media_tool(&input, &cwd).unwrap_or_else(|e| format!("Media tool error: {e}"));
                            engine.respond(id, json!({"content": reply}));
                        })
                        .detach();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("document_create") {
                    let engine = s.engine.clone();
                    let input = params["input"].clone();
                    let cwd = s.cwd.clone();
                    cx.background_executor()
                        .spawn(async move {
                            let reply = crate::multimodal::run_document_tool(&input, &cwd).unwrap_or_else(|e| format!("Document tool error: {e}"));
                            engine.respond(id, json!({"content": reply}));
                        })
                        .detach();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("computer_use") {
                    let engine = s.engine.clone();
                    let action = params["input"]["action"].as_str().unwrap_or("").to_string();
                    let input = params["input"].clone();
                    cx.background_executor()
                        .spawn(async move {
                            let reply = crate::computer::run_for_agent(&action, &input);
                            engine.respond(id, json!({"content": reply.to_string(), "isError": reply["ok"] != true}));
                        })
                        .detach();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("bg_task") {
                    let engine = s.engine.clone();
                    let action = params["input"]["action"].as_str().unwrap_or("list").to_string();
                    let input = params["input"].clone();
                    let cwd = s.cwd.clone();
                    cx.background_executor()
                        .spawn(async move {
                            let reply = crate::bg_task::run_tool(&action, &input, &cwd);
                            engine.respond(id, json!({"content": reply}));
                        })
                        .detach();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("imessage_send") {
                    let engine = s.engine.clone();
                    let input = params["input"].clone();
                    cx.background_executor()
                        .spawn(async move {
                            let reply = crate::imessage_bridge::run_imessage_tool(&input);
                            engine.respond(id, json!({"content": reply}));
                        })
                        .detach();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("email_send") {
                    let engine = s.engine.clone();
                    let subject = params["input"]["subject"].as_str().unwrap_or("Vouy").to_string();
                    let body = params["input"]["message"].as_str().unwrap_or("").to_string();
                    cx.background_executor()
                        .spawn(async move {
                            let reply = match crate::config::email_all(&subject, &body) {
                                Ok(n) => format!("Sent to {n} address(es)."),
                                Err(e) => e,
                            };
                            engine.respond(id, json!({"content": reply}));
                        })
                        .detach();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("voice_call") {
                    let engine = s.engine.clone();
                    let input = params["input"].clone();
                    cx.background_executor()
                        .spawn(async move {
                            let reply = crate::imessage_bridge::run_voice_tool(&input);
                            engine.respond(id, json!({"content": reply}));
                        })
                        .detach();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("ios_simulator") {
                    let engine = s.engine.clone();
                    let action = params["input"]["action"].as_str().unwrap_or("list").to_string();
                    let input = params["input"].clone();
                    cx.spawn(async move |this, cx| {
                        let (reply, udid) = cx.background_executor().spawn(async move { crate::ios_sim::run_tool(&action, &input) }).await;
                        if let Some(u) = udid {
                            let _ = this.update(cx, |app, cx| app.open_simulator_panel(Some(u), cx));
                        }
                        engine.respond(id, json!({"content": reply}));
                    })
                    .detach();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("tides") {
                    let engine = s.engine.clone();
                    let input = params["input"].clone();
                    cx.spawn(async move |this, cx| {
                        let result = cx.background_executor().spawn(async move {
                            crate::tides::handle_agent_tool(&input)
                        }).await;
                        let _ = this.update(cx, |app, cx| {
                            if app.tides.open {
                                app.tides.list = crate::tides::list();
                                cx.notify();
                            }
                        });
                        let reply = serde_json::to_string(&result).unwrap_or_else(|_| "{}".into());
                        engine.respond(id, json!({"content": reply}));
                    })
                    .detach();
                } else if method == "libvouy/tool_call" && params["name"].as_str() == Some("attention") {
                    let engine = s.engine.clone();
                    let input = params["input"].clone();
                    cx.spawn(async move |this, cx| {
                        let result = cx.background_executor().spawn(async move {
                            crate::attention::handle_agent_tool(&input)
                        }).await;
                        let _ = this.update(cx, |app, cx| {
                            app.attention.update(cx, |a, cx| a.refresh(cx));
                            cx.notify();
                        });
                        let reply = serde_json::to_string(&result).unwrap_or_else(|_| "{}".into());
                        engine.respond(id, json!({"content": reply}));
                    })
                    .detach();
                } else if let Some((name, input)) = inner {
                    let engine = s.engine.clone();
                    let cwd = s.cwd.clone();
                    cx.background_executor()
                        .spawn(async move {
                            let (text, failed) = crate::toolkit::run(&name, &input, &cwd).map_or_else(|e| (e, true), |t| (t, false));
                            engine.respond(id, json!({"content": text, "isError": failed}));
                        })
                        .detach();
                } else {
                    s.engine.respond_error(id);
                }
            }
            Incoming::Exited(tail) => {
                self.owners.remove(&key);
                if let Some(id) = owner.clone().filter(|id| self.sessions.get(id).is_some_and(|s| s.engine.key == key)) {
                    self.checkpoint_end(&id, cx);
                }
                let mut exited_active = false;
                if let Some(s) = owner.and_then(|id| self.sessions.get_mut(&id)).filter(|s| s.engine.key == key) {
                    s.permission = None;
                    if !s.running {
                        cx.notify();
                        return;
                    }
                    s.running = false;
                    s.recovery = None;
                    crate::computer::hide_overlay();
                    if let Some(st) = s.started {
                        let u = s.turn_user;
                        s.turn_secs.insert(u, st.elapsed().as_secs().max(1));
                        let ord = s.items[..u.min(s.items.len())].iter().filter(|i| matches!(i, Item::User { .. })).count();
                        crate::session::save_turn_secs(&s.id, ord, st.elapsed().as_secs().max(1));
                    }
                    s.close_thoughts();
                    s.items.push(Item::Error(if tail.is_empty() { "Session disconnected. Send again to reconnect.".into() } else { tail }));
                    exited_active = self.active.as_deref() == Some(s.id.as_str());
                }
                if exited_active {
                    self.pending_composer_focus = true;
                }
            }
        }
        cx.notify();
    }
}

impl Drop for VouyApp {
    fn drop(&mut self) {
        crate::computer::shutdown();
        crate::remote_server::stop_tunnel();
        crate::remote_server::stop_local_background();
        if let Some(mut awake) = self.awake.take() {
            let _ = awake.kill();
            let _ = awake.wait();
        }
        if let Some(id) = self.preview_id.take() {
            crate::preview::destroy(id);
        }
    }
}

fn read_dir_entries(dir: &str) -> Vec<(String, bool)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut dirs = vec![];
    let mut files = vec![];
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if matches!(name.as_str(), ".git" | "node_modules" | "target" | ".zig-cache" | "zig-out" | ".next" | ".DS_Store") {
            continue;
        }
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            dirs.push((name, true));
        } else {
            files.push((name, false));
        }
    }
    dirs.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    files.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    dirs.extend(files);
    dirs
}

fn has_git_dir(cwd: &str) -> bool {
    let mut cur = Some(std::path::Path::new(cwd));
    while let Some(dir) = cur {
        if dir.join(".git").exists() {
            return true;
        }
        cur = dir.parent();
    }
    false
}

fn collect_git_changes(cwd: &str) -> Vec<GitChange> {
    if cwd.trim().is_empty() || !has_git_dir(cwd) {
        return vec![];
    }
    let Ok(st) = crate::engine::silent_cmd("git").args(["--no-optional-locks", "-C", cwd, "-c", "core.quotepath=false", "-c", "status.relativePaths=true", "-c", "color.status=false", "status", "--short", "--", "."]).output() else {
        return vec![];
    };
    if !st.status.success() || st.stdout.is_empty() {
        return vec![];
    }
    let mut numstat: std::collections::HashMap<String, (usize, usize)> = Default::default();
    for args in [vec!["-C", cwd, "-c", "core.quotepath=false", "diff", "--relative", "--numstat", "--", "."], vec!["-C", cwd, "-c", "core.quotepath=false", "diff", "--relative", "--cached", "--numstat", "--", "."]] {
        if let Ok(ns) = crate::engine::silent_cmd("git").args(args).output()
            && ns.status.success()
        {
            for line in String::from_utf8_lossy(&ns.stdout).lines() {
                let mut parts = line.split('\t');
                let (Some(a), Some(d), Some(p)) = (parts.next(), parts.next(), parts.next()) else { continue };
                let adds = a.parse::<usize>().unwrap_or(0);
                let dels = d.parse::<usize>().unwrap_or(0);
                let e = numstat.entry(p.to_string()).or_default();
                e.0 += adds;
                e.1 += dels;
            }
        }
    }
    let mut out = vec![];
    for line in String::from_utf8_lossy(&st.stdout).lines().take(120) {
        if line.len() < 4 {
            continue;
        }
        let code = line[..2].trim().to_string();
        let raw_path = line[3..].trim();
        let path = raw_path.rsplit(" -> ").next().unwrap_or(raw_path).trim_matches('"').to_string();
        let (mut adds, dels) = numstat.get(&path).copied().unwrap_or((0, 0));
        if code == "??" {
            let full = std::path::Path::new(cwd).join(&path);
            if full.symlink_metadata().is_ok_and(|m|m.is_file() && m.len()<64_000)
                && let Ok(text) = std::fs::read_to_string(&full)
            {
                adds = text.lines().count();
            }
        }
        out.push(GitChange { path, status: code, adds, dels });
    }
    out
}

struct WorkspaceGitSnapshot {
    changes: Vec<GitChange>,
    branch: Option<String>,
    branches: Vec<String>,
    hints: Vec<(String, String)>,
}

pub(crate) fn normalize_vouy_branch(raw_name: &str) -> Option<String> {
    let mut s = raw_name.trim().to_ascii_lowercase();
    loop {
        if let Some(rest) = s.strip_prefix("vouy/") {
            s = rest.to_string();
        } else if let Some(rest) = s.strip_prefix("voui/") {
            s = rest.to_string();
        } else if let Some(rest) = s.strip_prefix('/') {
            s = rest.to_string();
        } else {
            break;
        }
    }
    let mut slug = String::with_capacity(s.len());
    let mut prev_dash = false;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        None
    } else {
        Some(format!("vouy/{slug}"))
    }
}

fn collect_git_branches(cwd: &str) -> (Option<String>, Vec<String>) {
    if cwd.trim().is_empty() || !has_git_dir(cwd) {
        return (None, vec![]);
    }
    let branch = crate::engine::silent_cmd("git")
        .args(["--no-optional-locks", "-C", cwd, "rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());
    let mut branches: Vec<String> = crate::engine::silent_cmd("git")
        .args(["--no-optional-locks", "-C", cwd, "branch", "--format=%(refname:short)"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    // Put current branch and main/master near the top for fast switching.
    let cur = branch.clone();
    branches.sort_by(|a, b| {
        let rank = |name: &str| -> u8 {
            if cur.as_deref() == Some(name) {
                0
            } else if name == "main" || name == "master" {
                1
            } else if name.starts_with("vouy/") {
                2
            } else {
                3
            }
        };
        rank(a).cmp(&rank(b)).then_with(|| a.cmp(b))
    });
    (branch, branches)
}

fn collect_project_hints(cwd: &str) -> Vec<(String, String)> {
    let root = std::path::Path::new(cwd);
    if cwd.trim().is_empty() || !root.is_dir() {
        return vec![];
    }
    let mut hints: Vec<(String, String)> = Vec::new();
    let mut push_hint = |label: String, prompt: String| {
        if hints.len() < 6 && !hints.iter().any(|(l, _)| l == &label) {
            hints.push((label, prompt));
        }
    };

    // Inspect top-level files and directories once (fast, non-recursive).
    let mut has_xcodeproj = false;
    let mut top_dirs: HashSet<String> = HashSet::new();
    if let Ok(rd) = std::fs::read_dir(root) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.ends_with(".xcodeproj") || name.ends_with(".xcworkspace") {
                has_xcodeproj = true;
            }
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                top_dirs.insert(name);
            }
        }
    }

    let has_cargo_root = root.join("Cargo.toml").is_file();
    let has_cargo_app = root.join("app/Cargo.toml").is_file();
    let has_zig = root.join("build.zig").is_file();
    let has_pkg = root.join("package.json").is_file();
    let has_bun = root.join("bun.lock").is_file() || root.join("bun.lockb").is_file();
    let has_python = root.join("pyproject.toml").is_file() || root.join("requirements.txt").is_file();
    let has_go = root.join("go.mod").is_file();
    let has_swift = root.join("Package.swift").is_file() || has_xcodeproj;
    let has_wrangler = root.join("wrangler.toml").is_file()
        || root.join("wrangler.json").is_file()
        || root.join("wrangler.jsonc").is_file();
    let has_docker = root.join("Dockerfile").is_file();

    // Recent git commit subjects (if this is a git repo).
    if has_git_dir(cwd)
        && let Ok(out) = crate::engine::silent_cmd("git")
            .args(["--no-optional-locks", "-C", cwd, "log", "-n", "4", "--pretty=format:%s"])
            .output()
        && out.status.success()
    {
        let subjects: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("Merge ") && !crate::memory::contains_secret(l))
            .map(str::to_string)
            .collect();
        if let Some(latest) = subjects.first() {
            let short: String = if latest.chars().count() > 42 {
                format!("{}...", latest.chars().take(39).collect::<String>().trim_end())
            } else {
                latest.clone()
            };
            push_hint(
                format!("Review recent commit: {short}"),
                format!("Inspect the latest commit (`{latest}`) and check for regressions, missing edge cases, or follow-up cleanup."),
            );
        }
    }

    // Stack-specific grounded suggestions.
    if has_cargo_app && has_zig {
        push_hint(
            "Audit failing tests in app/".into(),
            "Run the test suite in `app/` and diagnose any failing or flaky tests with minimal fixes.".into(),
        );
        push_hint(
            "Check build.zig and build scripts".into(),
            "Inspect `build.zig` and workspace build scripts for stale flags, unused steps, or cross-platform build issues.".into(),
        );
    } else if has_cargo_root || has_cargo_app {
        let target = if has_cargo_app && !has_cargo_root { "app/" } else { "the Rust workspace" };
        push_hint(
            format!("Run cargo test in {target}"),
            format!("Run `cargo test` in {target}, list compiler warnings, and fix the highest-impact issues."),
        );
        push_hint(
            "Audit Cargo.toml dependencies".into(),
            "Inspect `Cargo.toml` dependencies and module boundaries for unused crates, feature bloat, or compile bottlenecks.".into(),
        );
    } else if has_zig {
        push_hint(
            "Run zig build test".into(),
            "Run `zig build test` and inspect `build.zig` for failing assertions or platform target issues.".into(),
        );
    }

    if has_pkg {
        let pkg_text = std::fs::read_to_string(root.join("package.json")).unwrap_or_default();
        let pkg_low = pkg_text.to_ascii_lowercase();
        let is_next = pkg_low.contains("\"next\"");
        let is_vite = pkg_low.contains("\"vite\"");
        let is_astro = pkg_low.contains("\"astro\"");
        let is_react = pkg_low.contains("\"react\"");
        let runner = if has_bun { "bun" } else { "the configured package runner" };
        let framework = if is_next {
            "Next.js"
        } else if is_astro {
            "Astro"
        } else if is_vite {
            "Vite"
        } else if is_react {
            "React"
        } else {
            "Node/JS"
        };
        if is_next || is_vite || is_astro || is_react {
            push_hint(
                format!("Inspect {framework} mobile layout & performance"),
                format!("Audit the {framework} views for mobile overflow, layout shifts, and heavy client bundles."),
            );
            push_hint(
                format!("Audit {framework} routes and handlers"),
                format!("Trace the main {framework} routes and API handlers for error handling, loading states, and edge cases."),
            );
        }
        if pkg_low.contains("\"test\"") || pkg_low.contains("\"lint\"") {
            push_hint(
                "Run project test and lint scripts".into(),
                format!("Run the test and lint scripts from `package.json` using {runner} and fix any failing checks."),
            );
        }
    }

    if has_python {
        push_hint(
            "Run Python tests and check types".into(),
            "Run the Python test suite and audit key modules for unhandled exceptions or missing type annotations.".into(),
        );
    }

    if has_go {
        push_hint(
            "Run go test with race detector".into(),
            "Run `go test -race ./...` and investigate any failing tests or concurrency hazards.".into(),
        );
    }

    if has_swift {
        push_hint(
            "Check Swift build and UI states".into(),
            "Verify the Swift target builds cleanly and audit main views for layout clipping or state bugs.".into(),
        );
    }

    if has_wrangler {
        push_hint(
            "Audit Cloudflare Worker config".into(),
            "Inspect the Wrangler configuration, bindings, and request handlers for misconfigurations or cold-start overhead.".into(),
        );
    } else if has_docker {
        push_hint(
            "Review Dockerfile layers and size".into(),
            "Inspect the `Dockerfile` for layer caching efficiency, security best practices, and image size reductions.".into(),
        );
    }

    // Directory-grounded ideas to round out 4-6 hints.
    if top_dirs.contains("tests") {
        push_hint(
            "Check test coverage in tests/".into(),
            "Review `tests/` against recent source changes and add a focused regression test for an uncovered edge case.".into(),
        );
    }
    if top_dirs.contains("scripts") {
        push_hint(
            "Audit automation in scripts/".into(),
            "Inspect `scripts/` for brittle paths, missing error handling, or outdated commands.".into(),
        );
    }
    if top_dirs.contains("docs") {
        push_hint(
            "Verify docs/ against current code".into(),
            "Compare key guides in `docs/` against the current implementation and flag outdated instructions.".into(),
        );
    }
    drop(push_hint);
    if top_dirs.contains("src") && hints.len() < 4 {
        let label = "Audit error handling in src/".to_string();
        if !hints.iter().any(|(l, _)| l == &label) {
            hints.push((
                label,
                "Scan `src/` for silent error swallowing, panics, or missing user-facing recovery messages.".into(),
            ));
        }
    }

    hints
}

fn collect_workspace_snapshot(cwd: &str) -> WorkspaceGitSnapshot {
    let changes = collect_git_changes(cwd);
    let (branch, branches) = collect_git_branches(cwd);
    let hints = collect_project_hints(cwd);
    WorkspaceGitSnapshot { changes, branch, branches, hints }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Thread(String),
    Home,
    Attention,
    Settings(crate::view_settings::Section),
}

pub fn toon_effort_choice(config: &[ConfigOption], cwd: &str) -> Option<(String, String)> {
    let want = crate::toon_config::load(cwd)?.effort?;
    let opt = config.iter().find(|c| c.category == "thought_level")?;
    let val = pick_choice(&opt.options, &want)?;
    (val != opt.current).then(|| (opt.id.clone(), val))
}

pub fn remembered_choices(config: &mut [ConfigOption]) -> Vec<(String, String)> {
    let mut out = vec![];
    for c in config.iter_mut() {
        let key = match c.category.as_str() {
            "model" => "last_model".to_string(),
            "thought_level" => continue,
            _ => format!("last_cfg_{}", c.id),
        };
        let Some(want) = crate::db::pref(&key).and_then(|v| v.as_str().map(str::to_string)) else { continue };
        if want != c.current && c.options.iter().any(|o| o.value == want) {
            c.current = want.clone();
            out.push((c.id.clone(), want));
        }
    }
    if let Some(i) = out.iter().position(|(id, _)| config.iter().any(|c| c.category == "model" && &c.id == id)) {
        let m = out.remove(i);
        out.insert(0, m);
    }
    out
}

// A partial or empty word must never select a more permissive mode.
fn pick_permission_mode(options: &[crate::session::Choice], arg: &str) -> Option<String> {
    if arg.is_empty() { return None; }
    options.iter().find(|c| c.value.eq_ignore_ascii_case(arg) || c.name.eq_ignore_ascii_case(arg)).map(|c| c.value.clone())
}

pub fn pick_choice(options: &[crate::session::Choice], arg: &str) -> Option<String> {
    let a = arg.to_lowercase();
    let a = match a.as_str() {
        "on" | "yes" | "true" => "on".to_string(),
        "off" | "no" | "false" => "off".to_string(),
        _ => a,
    };
    let exact = options.iter().find(|c| c.value.to_lowercase() == a || c.name.to_lowercase() == a);
    let loose = || {
        options.iter().find(|c| {
            let v = c.value.to_lowercase();
            let n = c.name.to_lowercase();
            v.ends_with(&format!("/{a}")) || (a == "on" && (v == "true" || n.contains("on"))) || (a == "off" && (v == "false" || n.contains("off"))) || v.contains(&a) || n.contains(&a)
        })
    };
    exact.or_else(loose).map(|c| c.value.clone())
}

#[cfg(test)]
mod typed_tests {
    use crate::session::Choice;

    fn c(v: &str, n: &str) -> Choice {
        Choice { value: v.into(), name: n.into(), group: None, efforts: None }
    }

    #[test]
    fn permission_mode_requires_an_explicit_choice() {
        let modes = [c("full", "Full access"), c("ask", "Ask first")];
        assert_eq!(super::pick_permission_mode(&modes, ""), None);
        assert_eq!(super::pick_permission_mode(&modes, "access"), None);
        assert_eq!(super::pick_permission_mode(&modes, "ASK").as_deref(), Some("ask"));
        assert_eq!(super::pick_permission_mode(&modes, "Full access").as_deref(), Some("full"));
    }

    #[test]
    fn picks_choices_from_typed_words() {
        let models = [c("openrouter/qwen/qwen3-coder:free", "Qwen3 Coder (free)"), c("codex/gpt-6", "GPT-6")];
        assert_eq!(super::pick_choice(&models, "gpt-6").as_deref(), Some("codex/gpt-6"));
        assert_eq!(super::pick_choice(&models, "qwen3").as_deref(), Some("openrouter/qwen/qwen3-coder:free"));
        let fast = [c("false", "Off"), c("true", "On")];
        assert_eq!(super::pick_choice(&fast, "on").as_deref(), Some("true"));
        assert_eq!(super::pick_choice(&fast, "off").as_deref(), Some("false"));
        assert_eq!(super::pick_choice(&models, "nothing"), None);
    }
}

#[cfg(test)]
mod composer_tests {
    use super::{ComposerChrome, composer_chrome};

    #[test]
    fn only_changes_in_composer_controls_need_window_refresh() {
        assert_eq!(composer_chrome("hello"), composer_chrome("hello world"));
        assert_ne!(composer_chrome(""), composer_chrome("h"));
        assert_eq!(composer_chrome("/OPEN"), ComposerChrome::Slash("open".into()));
        assert_eq!(composer_chrome("read @SRC"), ComposerChrome::Mention("src".into()));
        assert_eq!(composer_chrome("/open file"), ComposerChrome::Text);
        assert_eq!(composer_chrome("email@example.com"), ComposerChrome::Text);
    }

    #[test]
    fn normalizes_vouy_branch_names() {
        assert_eq!(super::normalize_vouy_branch("Fix Login Bug!").as_deref(), Some("vouy/fix-login-bug"));
        assert_eq!(super::normalize_vouy_branch("vouy/my-feature").as_deref(), Some("vouy/my-feature"));
        assert_eq!(super::normalize_vouy_branch("vouy/vouy/double").as_deref(), Some("vouy/double"));
        assert_eq!(super::normalize_vouy_branch("voui/typo-prefix").as_deref(), Some("vouy/typo-prefix"));
        assert_eq!(super::normalize_vouy_branch("  ---  "), None);
        assert_eq!(super::normalize_vouy_branch("feat/sub branch").as_deref(), Some("vouy/feat-sub-branch"));
    }
}
