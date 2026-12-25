#![cfg_attr(windows, windows_subsystem = "windows")]

macro_rules! key {
    ($k:literal) => {
        if cfg!(target_os = "macos") { concat!("cmd-", $k) } else { concat!("ctrl-", $k) }
    };
}

mod app;
mod backdrop;
mod wardrobe;
mod attention;
mod bundled_skills;
mod office_preview;
mod pet;
mod pet_window;
mod pictures;
mod computer;
mod desktop;
mod copilot;
mod crash;
mod folios;
mod ios_sim;
mod team;
mod glide;
mod glide_pill;
mod greet;
mod hooks;
mod kimi;
mod mimo;
mod ollama_cloud;
mod update;
mod usage;
mod model_catalog;
mod apple_fm;
mod cli_bridge;
mod bg_task;
mod assets;
mod brand;
mod commands;
mod config;
mod core_engine;
mod crew;
mod db;
mod design_tools;
mod engine;
mod engine_ffi;
mod extras;
mod file_icons;
mod i18n;
mod import;
mod imessage_bridge;
#[cfg(target_os = "linux")]
mod linux_voice;
mod markdown;
mod chat_media;
mod checkpoints;
mod media_viewer;
mod lifeline;
mod memory;
mod multimodal;
mod notices;
mod oauth;
mod preview;
mod reload;
mod remote_server;
mod review;
mod session;
mod sprite;
mod studio;
mod syntax;
mod theme;
mod threads;
mod toon_config;
mod route;
mod tray;
mod tides;
mod toolkit;
mod integrations;
mod ui;
mod dictation;
mod voice;
mod view_archive;
mod view_profile;
mod view_provider;
mod view_review;
mod view_attention;
mod view_chat;
mod view_checkpoints;
mod view_commands;
mod view_crew;
mod view_media;
mod view_memory;
mod view_extensions;
mod view_glide;
mod view_home;
mod view_onboarding;
mod view_pet;
mod view_right;
mod view_settings;
mod view_sidebar;
mod view_steps;
mod view_subchat;
mod view_tides;
mod view_worktrees;
mod worktrees;

use gpui::{App, Bounds, Focusable, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions, actions, point, prelude::*, px, size};
use gpui_platform::application;

actions!(vouy, [Quit, Hide, HideOthers, ShowAll, Minimize, Zoom, OpenHelp, OpenWebsite, NewThread, ToggleSidebar, ToggleRightPanel, OpenSettings, SearchThreads, OpenFolder, StopTask, FocusComposer, ShowShortcuts, GoBack, GoForward]);

fn main() {
    lifeline::obey();
    crash::install();
    let args = core_engine::normalize_args(std::env::args().collect());
    // A clicked notification on Windows starts the program with its task.
    if args.get(1).and_then(|a| notices::linked_task(a)).is_some_and(notices::hand_over) {
        return;
    }
    match args.get(1).map(String::as_str) {
        Some("telegram") => { if let Err(error)=integrations::telegram(){ eprintln!("{error}"); std::process::exit(1); } return; }
        Some("telegram-send") => {
            let mut text_parts: Vec<String> = Vec::new();
            let mut file_path: Option<std::path::PathBuf> = None;
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--file" && i + 1 < args.len() {
                    file_path = Some(std::path::PathBuf::from(&args[i + 1]));
                    i += 2;
                } else {
                    text_parts.push(args[i].clone());
                    i += 1;
                }
            }
            let msg = text_parts.join(" ");
            let text_opt = if msg.trim().is_empty() { None } else { Some(msg.as_str()) };
            if let Err(error) = integrations::send_telegram_proactive(text_opt, file_path.as_deref()) {
                eprintln!("{error}");
                std::process::exit(1);
            }
            return;
        }
        Some("copilot-token") => std::process::exit(copilot::print_token()),
        Some("kimi-token") => std::process::exit(kimi::print_token()),
        Some("provider-key") => std::process::exit(config::print_provider_key(args.get(2).map(String::as_str).unwrap_or_default())),
        Some("login") if args.get(2).map(String::as_str) == Some("openrouter") => {
            let res = oauth::openrouter_login().and_then(|key| {
                if !config::providers().1.iter().any(|p| p.name == oauth::OPENROUTER) {
                    config::add_preset(oauth::OPENROUTER)?;
                }
                config::save_key(oauth::OPENROUTER, &key)
            });
            match res {
                Ok(()) => {
                    println!("Signed in to OpenRouter. Vouy and the vouy CLI both use this key.");
                    std::process::exit(0)
                }
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1)
                }
            }
        }
        Some("import") => {
            db::init();
            let which = args.get(2).map(String::as_str).unwrap_or("scan");
            match which {
                "scan" | "list" => {
                    let scans = import::scan_all();
                    for s in scans {
                        println!("{:<14} projects={:<3} sessions={}", s.label, s.projects, s.sessions);
                    }
                    std::process::exit(0);
                }
                "all" => match import::import_all() {
                    Ok(r) => {
                        println!("Imported {} session(s) and {} project(s) ({} already existed).", r.imported_sessions, r.imported_projects, r.skipped_existing);
                        std::process::exit(0);
                    }
                    Err(e) => {
                        eprintln!("{e}");
                        std::process::exit(1);
                    }
                },
                other => {
                    if let Some(src) = import::Source::parse(other) {
                        match import::import_source(src) {
                            Ok(r) => {
                                println!("Imported from {}: {} session(s), {} project(s) ({} already existed).", src.label(), r.imported_sessions, r.imported_projects, r.skipped_existing);
                                std::process::exit(0);
                            }
                            Err(e) => {
                                eprintln!("{e}");
                                std::process::exit(1);
                            }
                        }
                    } else {
                        println!("Usage: vouy import <scan|all|claude|codex|opencode|antigravity|gemini|cursor|aider|continue>");
                        std::process::exit(0);
                    }
                }
            }
        }
        Some("memory") => {
            db::init();
            let sub = args.get(2).map(String::as_str).unwrap_or("list");
            let cwd = std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default();
            let payload = match sub {
                "list" | "ls" => serde_json::json!({"action": "list", "scope": args.get(3).map(String::as_str).unwrap_or("all")}),
                "search" => serde_json::json!({"action": "search", "query": args.iter().skip(3).cloned().collect::<Vec<_>>().join(" ")}),
                "add" => {
                    let mut scope = "global";
                    let mut words = Vec::new();
                    let mut i = 3;
                    while i < args.len() {
                        if args[i] == "--project" {
                            scope = "project";
                        } else if args[i] == "--global" {
                            scope = "global";
                        } else {
                            words.push(args[i].clone());
                        }
                        i += 1;
                    }
                    serde_json::json!({"action": "add", "scope": scope, "content": words.join(" ")})
                }
                "rm" | "delete" => {
                    let id = args.get(3).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
                    serde_json::json!({"action": "delete", "id": id})
                }
                _ => {
                    println!("Usage: vouy memory <list|search <query>|add [--project|--global] <note>|rm <id>>");
                    std::process::exit(0);
                }
            };
            match memory::run_tool(&payload, &cwd) {
                Ok(out) => {
                    println!("{out}");
                    std::process::exit(0);
                }
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
        }
        Some("remote-serve") => {
            db::init();
            let args: Vec<String> = args.iter().skip(2).cloned().collect();
            let mut host = "127.0.0.1".to_string();
            let mut port = remote_server::server_port();
            let mut tunnel: Option<String> = None;
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--host" if i + 1 < args.len() => {
                        host = args[i + 1].clone();
                        i += 2;
                    }
                    "--port" if i + 1 < args.len() => {
                        if let Ok(p) = args[i + 1].parse::<u16>() {
                            port = p;
                        }
                        i += 2;
                    }
                    "--tunnel" if i + 1 < args.len() => {
                        tunnel = Some(args[i + 1].clone());
                        i += 2;
                    }
                    _ => i += 1,
                }
            }
            if let Some(t) = tunnel.as_deref() {
                match remote_server::start_tunnel(t, port) {
                    Ok(url) => println!("Tunnel ({t}): {url}"),
                    Err(e) => eprintln!("Tunnel error: {e}"),
                }
            }
            match remote_server::serve(&host, port) {
                Ok(()) => std::process::exit(0),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1)
                }
            }
        }
        _ => {}
    }
    core_engine::run_if_requested_with(&args);
    let app = application().with_assets(assets::Assets);
    app.on_reopen(|cx| {
        if cx.windows().is_empty() {
            open_main(cx);
        }
        if std::env::var("VOUY_HOOK").is_err() { cx.activate(true); }
    });
    app.run(|cx: &mut App| {
        assets::load_fonts(cx);
        config::leave_apple_default();
        config::migrate_legacy_model();
        config::share_saved_keys();
        i18n::init();
        apple_fm::start();
        cli_bridge::start();
        db::init();
        std::thread::spawn(bundled_skills::ensure_bundled_skills);
        remote_server::auto_start_if_paired();
        let system_dark = !matches!(cx.window_appearance(), gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight);
        cx.set_global(theme::Theme::resolve(&theme::Theme::pref(), system_dark));
        ui::text_input::bind_keys(cx);
        cx.bind_keys([
            KeyBinding::new(key!("q"), Quit, None),
            KeyBinding::new(key!("n"), NewThread, None),
            KeyBinding::new(key!("["), GoBack, None),
            KeyBinding::new(key!("]"), GoForward, None),
            KeyBinding::new(key!("b"), ToggleSidebar, None),
            KeyBinding::new(key!("j"), ToggleRightPanel, None),
            KeyBinding::new(key!(","), OpenSettings, None),
            KeyBinding::new(key!("k"), SearchThreads, None),
            KeyBinding::new(key!("o"), OpenFolder, None),
            KeyBinding::new(key!("."), StopTask, None),
            KeyBinding::new(key!("l"), FocusComposer, None),
            KeyBinding::new(key!("/"), ShowShortcuts, None),
        ]);
        extras::bind_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        // Every way of quitting ends here: menu, shortcut, tray, last window, update.
        cx.on_app_quit(|_| {
            lifeline::shutdown();
            async {}
        })
        .detach();
        cx.on_action(|_: &Hide, cx| cx.hide());
        cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
        cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
        cx.on_action(|_: &OpenHelp, cx| cx.open_url("https://vo.uy/docs"));
        cx.on_action(|_: &OpenWebsite, cx| cx.open_url("https://vo.uy"));
        cx.on_action(|_: &Minimize, cx| {
            if let Some(w) = cx.active_window() {
                let _ = w.update(cx, |_, window, _| window.minimize_window());
            }
        });
        cx.on_action(|_: &Zoom, cx| {
            if let Some(w) = cx.active_window() {
                let _ = w.update(cx, |_, window, _| window.zoom_window());
            }
        });
        use gpui::{Menu, MenuItem};
        use i18n::tr;
        let t = |s: &str| -> gpui::SharedString { tr(s).into() };
        cx.set_menus(vec![
            Menu { name: "Vouy".into(), items: vec![MenuItem::action(t("About Vouy"), OpenWebsite), MenuItem::separator(), MenuItem::action(t("Settings"), OpenSettings), MenuItem::separator(), MenuItem::action(t("Hide Vouy"), Hide), MenuItem::action(t("Hide Others"), HideOthers), MenuItem::action(t("Show All"), ShowAll), MenuItem::separator(), MenuItem::action(t("Quit Vouy"), Quit)], disabled: false },
            Menu { name: t("File"), items: vec![MenuItem::action(t("New task"), NewThread), MenuItem::action(t("Open folder"), OpenFolder), MenuItem::separator(), MenuItem::action(t("Stop task"), StopTask)], disabled: false },
            Menu { name: t(if tr("Edit menu") == "Edit menu" { "Edit" } else { "Edit menu" }), items: vec![MenuItem::action(t("Cut"), ui::text_input::Cut), MenuItem::action(t("Copy"), ui::text_input::Copy), MenuItem::action(t("Paste"), ui::text_input::Paste), MenuItem::action(t("Select all"), ui::text_input::SelectAll)], disabled: false },
            Menu { name: t("View"), items: vec![MenuItem::action(t("Toggle sidebar"), ToggleSidebar), MenuItem::action(t("Toggle side panel"), ToggleRightPanel), MenuItem::action(t("Search"), SearchThreads), MenuItem::action(t("Focus message box"), FocusComposer), MenuItem::action(t("Keyboard shortcuts"), ShowShortcuts)], disabled: false },
            Menu { name: t("Window"), items: vec![MenuItem::action(t("Minimize"), Minimize), MenuItem::action(t("Zoom"), Zoom)], disabled: false },
            Menu { name: t("Help"), items: vec![MenuItem::action(t("Vouy help"), OpenHelp), MenuItem::action(t("Website"), OpenWebsite)], disabled: false },
        ]);
        open_main(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() && !cfg!(target_os = "macos") {
                cx.quit();
            }
        })
        .detach();
        if std::env::var("VOUY_HOOK").is_err() { cx.activate(true); }
    });
}

#[cfg(windows)]
fn round_native_window(window: &gpui::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(hwnd: isize, attribute: u32, value: *const u32, size: u32) -> i32;
    }
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_ROUND: u32 = 2;
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return };
    // DWM applies this preference only to restored windows. Older systems ignore it.
    unsafe {
        DwmSetWindowAttribute(handle.hwnd.get(), DWMWA_WINDOW_CORNER_PREFERENCE, &DWMWCP_ROUND, size_of::<u32>() as u32);
    }
}

fn open_main(cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Vouy".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(17.), px(19.))),
            }),
            window_min_size: Some(size(px(820.), px(540.))),
            window_decorations: if cfg!(target_os = "linux") { Some(gpui::WindowDecorations::Client) } else { None },
            app_id: Some("uy.vo.app".into()),
            window_background: theme::window_background(),
            ..Default::default()
        },
        |window, cx| {
            #[cfg(windows)]
            round_native_window(window);
            let view = cx.new(|cx| app::VouyApp::new(window, cx));
            view.update(cx, |app, cx| app.restore_draft(cx));
            let input = view.read(cx).input.clone();
            window.focus(&input.focus_handle(cx), cx);
            view
        },
    )
    .detach_and_log_err(cx);
}

