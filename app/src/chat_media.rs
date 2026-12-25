use std::{collections::HashSet, path::{Path, PathBuf}, sync::{Arc, Mutex, OnceLock}};

use gpui::{AnyElement, App, IntoElement, RenderImage, RenderOnce, SharedString, Styled, Task, Window, div, prelude::*, px};

use crate::{markdown, theme::Theme};

static FAILED_URLS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

fn is_failed_url(url: &str) -> bool {
    FAILED_URLS
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .map(|s| s.contains(url))
        .unwrap_or(false)
}

fn mark_failed_url(url: String) {
    if let Ok(mut set) = FAILED_URLS.get_or_init(|| Mutex::new(HashSet::new())).lock() {
        if set.len() >= 256 {
            set.clear();
        }
        set.insert(url);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind { Image, Video }

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Source { Local(PathBuf), Remote(String) }

fn classify(url: &str, explicit_image: bool, cwd: &Path) -> Option<(Kind, Source)> {
    let remote = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"));
    let (extension_path, source) = if let Some(rest) = remote {
        let head = rest.split(['/', '?', '#']).next()?;
        if head.is_empty() || head.contains('@') || url.contains(['\r', '\n', '\0']) { return None; }
        let path = rest.split(['?', '#']).next()?.split_once('/').map_or("", |(_, path)| path);
        (PathBuf::from(path), Source::Remote(url.to_string()))
    } else {
        let decoded = if url.starts_with("file://") {
            markdown::local_file_path(url)?
        } else {
            if url.starts_with("//") || url.contains("://") { return None; }
            markdown::decode_file_uri_path(url).unwrap_or_else(|| url.to_string())
        };
        let path = PathBuf::from(decoded);
        let full = if path.is_absolute() { path.clone() } else {
            if !cwd.is_absolute() || path.components().any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::Prefix(_))) { return None; }
            cwd.join(&path)
        };
        (path, Source::Local(full))
    };
    let extension = extension_path.extension().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
    let kind = match extension.as_str() {
        "mp4" | "m4v" | "webm" | "ogv" | "mov" => Kind::Video,
        "png" | "jpg" | "jpeg" | "gif" | "webp" => Kind::Image,
        _ if explicit_image && matches!(source, Source::Remote(_)) => Kind::Image,
        _ => return None,
    };
    if let Source::Local(path) = &source {
        let meta = path.metadata().ok()?;
        if !meta.is_file() || meta.len() == 0 { return None; }
        if !extension_path.is_absolute() && !path.canonicalize().ok()?.starts_with(cwd.canonicalize().ok()?) { return None; }
    }
    Some((kind, source))
}

pub fn preview(url: &str, _label: &str, explicitly_image: bool, cwd: &Path, index: usize, theme: Theme) -> Option<AnyElement> {
    use std::hash::{Hash, Hasher};
    let (kind, source) = classify(url, explicitly_image, cwd)?;
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hash);
    let key = SharedString::from(format!("reply-media-{index}-{:x}", hash.finish()));
    Some(MediaCard { kind, source, key, theme }.into_any_element())
}

#[derive(IntoElement)]
struct MediaCard { kind: Kind, source: Source, key: SharedString, theme: Theme }

#[derive(Default)]
struct MediaState {
    task: Option<Task<()>>,
    frame: Option<Arc<RenderImage>>,
    error: Option<&'static str>,
    #[cfg(all(target_os = "linux", not(vouy_preview)))]
    video_id: Option<i64>,
}

impl RenderOnce for MediaCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { kind, source, key, theme } = self;
        let auto_source = source.clone();
        let state = window.use_keyed_state(key.clone(), cx, |_, cx| {
            cx.on_release(|state: &mut MediaState, cx| {
                if let Some(frame) = state.frame.take() { cx.drop_image(frame, None); }
            }).detach();
            let mut st = MediaState::default();
            if kind == Kind::Image
                && let Source::Remote(ref url) = auto_source
            {
                if is_failed_url(url) {
                    st.error = Some("Image unavailable");
                } else {
                    let src = auto_source.clone();
                    let failed_key = url.clone();
                    st.task = Some(cx.spawn(async move |weak, cx| {
                        let frame = cx.background_executor().spawn(async move { fetch_image(src) }).await;
                        if frame.is_err() {
                            mark_failed_url(failed_key);
                        }
                        let _ = weak.update(cx, |s, cx| {
                            match frame {
                                Ok(frame) => s.frame = Some(frame),
                                Err(error) => s.error = Some(error),
                            }
                            s.task = None;
                            cx.notify();
                        });
                    }));
                }
            }
            st
        });

        let current = state.read(cx);
        let running = current.task.is_some();
        let frame = current.frame.clone();
        let error = current.error;
        let local_image = match &source { Source::Local(p) if kind == Kind::Image => Some(p.clone()), _ => None };
        let inline_video = cfg!(all(target_os = "linux", not(vouy_preview)));
        let current_key = key.clone();

        let fit = |ar: f32| -> (f32, f32) {
            let ar = ar.clamp(0.42, 2.6);
            let (max_w, max_h) = (500.0_f32, 360.0_f32);
            if ar >= max_w / max_h {
                (max_w, (max_w / ar).max(120.))
            } else {
                ((max_h * ar).max(120.), max_h)
            }
        };

        if let Some(path) = local_image {
            let (w, h) = fit(crate::media_viewer::aspect(&path));
            return div()
                .id(key)
                .w(px(w))
                .h(px(h))
                .rounded(px(16.))
                .overflow_hidden()
                .child(gpui::img(crate::pictures::file(path, w, h, crate::pictures::Fit::Cover)).size_full().object_fit(gpui::ObjectFit::Cover));
        }

        if let Some(frame) = frame {
            let sz = frame.size(0);
            let ar = if sz.height.0 > 0 { sz.width.0 as f32 / sz.height.0 as f32 } else { 16. / 9. };
            let (w, h) = fit(ar);
            let viewport = div()
                .id("media-viewport")
                .w(px(w))
                .h(px(h))
                .child(gpui::img(frame).size_full().object_fit(gpui::ObjectFit::Cover));
            #[cfg(all(target_os = "linux", not(vouy_preview)))]
            let viewport = if let Some(id) = current.video_id {
                let bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::<gpui::Pixels>::default()));
                let measured = bounds.clone();
                viewport.relative().cursor_pointer()
                    .child(div().absolute().inset_0().child(gpui::canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {}).size_full()))
                    .on_mouse_down(gpui::MouseButton::Left, move |ev, _, _| {
                        let b = bounds.get();
                        let x = f32::from(ev.position.x - b.origin.x) / f32::from(b.size.width);
                        let y = f32::from(ev.position.y - b.origin.y) / f32::from(b.size.height);
                        if x.is_finite() && y.is_finite() { for phase in ["move", "down", "up"] {
                                crate::preview::input(id, serde_json::json!({"op": "mouse", "phase": phase, "button": "left", "x": x * 640., "y": y * 360.}));
                            } }
                    })
            } else { viewport };
            return div().id(key).w(px(w)).h(px(h)).rounded(px(16.)).overflow_hidden().child(viewport);
        }

        let container = div()
            .id(key)
            .w_full()
            .max_w(px(500.))
            .rounded(px(16.))
            .overflow_hidden()
            .bg(theme.code_bg);

        if kind == Kind::Video {
            let loader = state.clone();
            let play_source = source.clone();
            return container.child(
                div()
                    .id("video-play-overlay")
                    .w_full()
                    .h(px(210.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.hover))
                    .on_click(move |_, win, cx| {
                        if inline_video {
                            loader.update(cx, |s, cx| {
                                if s.task.is_some() { return; }
                                s.error = None;
                                start_video(s, &play_source, win, cx);
                                cx.notify();
                            });
                        } else {
                            match &play_source {
                                Source::Local(path) => crate::config::reveal(path),
                                Source::Remote(url) => cx.open_url(url),
                            }
                        }
                    })
                    .child(
                        div()
                            .size(px(44.))
                            .rounded_full()
                            .bg(theme.canvas.opacity(0.85))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(16.))
                            .text_color(theme.text)
                            .child("▶"),
                    )
                    .when_some(error, |d, err| {
                        d.child(div().text_size(px(11.5)).text_color(theme.muted).child(err))
                    }),
            );
        }

        let status = error.or(running.then_some("Loading image…")).unwrap_or("Image unavailable");
        div()
            .id(SharedString::from(format!("{}-status", current_key)))
            .py(px(4.))
            .text_size(px(12.))
            .text_color(theme.muted)
            .child(status)
    }
}

fn render_image(mut rgba: image::RgbaImage) -> Arc<RenderImage> {
    for pixel in rgba.pixels_mut() { pixel.0.swap(0, 2); }
    Arc::new(RenderImage::new([image::Frame::new(rgba)]))
}

fn fetch_image(source: Source) -> Result<Arc<RenderImage>, &'static str> {
    let Source::Remote(url) = source else { return Err("Image unavailable"); };
    const MAX_BYTES: usize = 12 * 1024 * 1024;
    let download = crate::engine::silent_cmd("curl")
        .args(["-q", "--globoff", "-fsSL", "--max-redirs", "4", "--max-time", "20", "--max-filesize", "12582912",
            "--proto", "=http,https", "--proto-redir", "=http,https", "--", &url])
        .output().map_err(|_| "Could not load image")?;
    if !download.status.success() || download.stdout.is_empty() { return Err("Image unavailable"); }
    if download.stdout.len() > MAX_BYTES { return Err("Image too large (12 MB limit)"); }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(download.stdout)).with_guessed_format().map_err(|_| "Invalid image")?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(80 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().map_err(|_| "Unsupported or oversized image")?;
    Ok(render_image(img.thumbnail(1120, 520).into_rgba8()))
}

fn start_video(state: &mut MediaState, source: &Source, window: &Window, cx: &mut gpui::Context<MediaState>) {
    #[cfg(all(target_os = "linux", not(vouy_preview)))]
    {
        use crate::preview;
        let Some(id) = preview::create_video() else {
            state.error = Some("Inline video needs QtWebEngine. Open the video externally instead.");
            return;
        };
        struct Player(i64);
        impl Drop for Player { fn drop(&mut self) { preview::destroy(self.0); } }
        let player = Player(id);
        let url = match source { Source::Local(path) => crate::app::local_file_uri(path), Source::Remote(url) => url.clone() };
        preview::sync_frame(id, Some(window), Some(gpui::Bounds::new(gpui::point(px(0.), px(0.)), gpui::size(px(640.), px(360.)))), true);
        preview::load_video(id, &url);
        state.video_id = Some(id);
        state.task = Some(cx.spawn_in(window, async move |weak, cx| {
            let _player = player;
            let mut version = 0;
            let start = std::time::Instant::now();
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
                let next = preview::frame_version(id);
                if next == 0 && (version != 0 || start.elapsed().as_secs() >= 8) { break; }
                if next == version { continue; }
                let Some(frame) = preview::live_image(id) else { continue };
                version = next;
                if !cx.update(|window, cx| weak.update(cx, |s, cx| {
                    if let Some(old) = s.frame.replace(frame) { cx.drop_image(old, Some(window)); }
                    cx.notify();
                }).is_ok()).unwrap_or(false) { return; }
            }
            let _ = cx.update(|window, cx| weak.update(cx, |s, cx| {
                s.video_id = None;
                if let Some(frame) = s.frame.take() { cx.drop_image(frame, Some(window)); }
                s.error = Some("The inline player stopped. Try opening the video externally.");
                s.task = None;
                cx.notify();
            }));
        }));
    }
    #[cfg(not(all(target_os = "linux", not(vouy_preview))))]
    { let _ = (source, window, cx); state.error = Some("Open the video externally to play it."); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_direct_media_without_promoting_web_pages() {
        let root = Path::new("/");
        assert_eq!(classify("https://example.com/a.WEBM?token=abc#start", false, root).unwrap().0, Kind::Video);
        assert_eq!(classify("https://example.com/a.png?size=full", false, root).unwrap().0, Kind::Image);
        assert!(classify("https://example.com/watch?v=abc.mp4", false, root).is_none());
        assert!(classify("https://example.com/generated?id=7", true, root).is_some());
        assert!(classify("file://other/a.png", true, root).is_none());
        assert!(classify("https://example.com.png", false, root).is_none());
    }

    #[test]
    fn resolves_workspace_media_and_rejects_traversal() {
        let root = std::env::temp_dir().join(format!("vouy-media-tests-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("test image.png");
        std::fs::write(&file, b"fixture").unwrap();
        assert_eq!(classify("test%20image.png", false, &root), Some((Kind::Image, Source::Local(file))));
        assert!(classify("../outside.png", false, &root).is_none());
        assert!(classify("missing.webm", false, &root).is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
}
