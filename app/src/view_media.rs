//! The media viewer overlay and the media thumbnails of user messages.

use gpui::{AnimationExt, AnyElement, Bounds, Context, IntoElement, ParentElement, Pixels, SharedString, Styled, Window, canvas, div, prelude::*, px};

use crate::app::VouyApp;
use crate::i18n::tr;
use crate::media_viewer::{Attachment, FramePlayer, Kind, MediaViewer, frame_image};
use crate::theme::Theme;
use crate::ui::icon;

const EASE_MS: u64 = 180;

impl VouyApp {
    pub fn open_media(&mut self, items: Vec<Attachment>, index: usize, cx: &mut Context<Self>) {
        if items.is_empty() { return; }
        self.close_media_players();
        self.media_viewer = Some(MediaViewer::new(items, index));
        cx.notify();
    }

    pub fn close_media(&mut self, cx: &mut Context<Self>) {
        self.close_media_players();
        self.media_viewer = None;
        self.pending_composer_focus = true;
        cx.notify();
    }

    fn close_media_players(&mut self) {
        if let Some(v) = self.media_viewer.as_mut() {
            if let Some(id) = v.web_id.take() { crate::preview::destroy(id); }
            v.web_loaded = None;
            v.player = None;
        }
    }

    pub fn step_media(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(len) = self.media_viewer.as_ref().map(|v| v.items.len()) else { return };
        if len < 2 { return; }
        self.close_media_players();
        if let Some(v) = self.media_viewer.as_mut() {
            v.index = (v.index as isize + delta).rem_euclid(len as isize) as usize;
        }
        cx.notify();
    }

    fn toggle_media_playback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let restart = match self.media_viewer.as_mut().and_then(|v| v.player.as_mut()) {
            Some(p) if p.ended => true,
            Some(p) => { p.playing = !p.playing; false }
            None => true,
        };
        if restart { self.start_frame_player(window, cx); }
        cx.notify();
    }

    fn start_frame_player(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = self.media_viewer.as_mut() else { return };
        let Some(item) = viewer.current().cloned() else { return };
        viewer.player = None;
        let Some(mut player) = FramePlayer::start(&item.path) else { return };
        let Some(rx) = player.rx.take() else { return };
        let period = std::time::Duration::from_millis(1000 / crate::media_viewer::FPS);
        player.task = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(period).await;
                let playing = cx.update(|_, cx| this.update(cx, |app, _| {
                    app.media_viewer.as_ref().and_then(|v| v.player.as_ref()).map(|p| p.playing)
                }));
                match playing {
                    Ok(Ok(Some(true))) => {}
                    Ok(Ok(Some(false))) => continue,
                    _ => return,
                }
                let next = match rx.try_recv() {
                    Ok(buf) => Some(buf),
                    Err(std::sync::mpsc::TryRecvError::Empty) => continue,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
                };
                let ended = next.is_none();
                let image = next.and_then(frame_image);
                let alive = cx.update(|window, cx| this.update(cx, |app, cx| {
                    let Some(p) = app.media_viewer.as_mut().and_then(|v| v.player.as_mut()) else { return false };
                    if ended {
                        p.ended = true;
                        p.playing = false;
                        p.failed = p.frames_shown == 0;
                    } else if let Some(image) = image {
                        if let Some(old) = p.frame.replace(image) { cx.drop_image(old, Some(window)); }
                        p.frames_shown += 1;
                    }
                    cx.notify();
                    !ended
                }));
                if !matches!(alive, Ok(Ok(true))) { return; }
            }
        }));
        if let Some(v) = self.media_viewer.as_mut() { v.player = Some(player); }
    }

    /// Keeps the native player (macOS) over the measured video area.
    fn sync_web_player(&mut self, window: &mut Window, bounds: Bounds<Pixels>) {
        let Some(v) = self.media_viewer.as_mut() else { return };
        v.bounds.set(bounds);
        let Some(item) = v.current().cloned() else { return };
        if item.kind != Kind::Video || !cfg!(vouy_preview) { return; }
        if v.web_id.is_none() {
            v.web_id = crate::preview::create(window);
        }
        let Some(id) = v.web_id else { return };
        if v.web_loaded.as_deref() != Some(item.path.as_path()) {
            crate::preview::load(id, &crate::app::local_file_uri(&item.path));
            v.web_loaded = Some(item.path.clone());
        }
        crate::preview::sync_frame(id, Some(window), Some(bounds), bounds.size.width > px(1.));
    }

    pub fn render_media_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let viewer = self.media_viewer.as_ref()?;
        let item = viewer.current()?.clone();
        let count = viewer.items.len();
        let index = viewer.index;
        let opened = viewer.opened;
        if !self.media_focus.is_focused(window) {
            window.focus(&self.media_focus, cx);
        }
        let native_video = item.kind == Kind::Video && cfg!(vouy_preview);
        if item.kind == Kind::Video && !native_video
            && self.media_viewer.as_ref().is_some_and(|v| v.player.is_none())
            && crate::media_viewer::ffmpeg().is_some()
        {
            self.start_frame_player(window, cx);
        }
        let viewer = self.media_viewer.as_ref()?;
        let fg = gpui::hsla(0., 0., 0.96, 1.);
        let dim = gpui::hsla(0., 0., 0.96, 0.62);
        let hover = gpui::hsla(0., 0., 1., 0.10);
        let name = item.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let entity = cx.entity();

        let text_button = |id: &'static str, label: String| {
            div()
                .id(id)
                .h(px(30.))
                .px(px(12.))
                .flex()
                .items_center()
                .rounded(px(8.))
                .text_size(px(13.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(dim)
                .cursor_pointer()
                .hover(move |s| s.bg(hover).text_color(fg))
                .child(label)
        };

        let open_path = item.path.clone();
        let reveal_path = item.path.clone();
        // The title sits in the middle, so it never runs under the macOS window
        // buttons (top left) or the Windows/Linux window controls (top right).
        let top = div()
            .relative()
            .h(px(56.))
            .flex_none()
            .px(px(16.))
            .flex()
            .items_center()
            .justify_end()
            .gap(px(4.))
            .child(
                div().absolute().top_0().bottom_0().left(px(240.)).right(px(240.)).flex().items_center().justify_center().gap(px(10.))
                    .child(div().min_w_0().truncate().text_size(px(13.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(fg).child(name))
                    .when(count > 1, |d| d.child(div().flex_none().text_size(px(12.5)).text_color(dim).font_family("Geist Mono").child(format!("{} / {}", index + 1, count)))),
            )
            .child(text_button("mv-open", tr("Open")).on_click(move |_, _, _| crate::media_viewer::open_external(&open_path)))
            .child(text_button("mv-reveal", tr("Show in folder")).on_click(move |_, _, _| crate::media_viewer::show_in_folder(&reveal_path)))
            .child(
                div().id("mv-close").size(px(32.)).flex().items_center().justify_center().rounded(px(8.)).cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(icon("close", 16., fg))
                    .on_click(cx.listener(|this, _, _, cx| this.close_media(cx))),
            );

        let measure = {
            let entity = entity.clone();
            div().absolute().inset_0().child(
                canvas(
                    move |bounds: Bounds<Pixels>, window: &mut Window, cx| {
                        entity.update(cx, |app, _| app.sync_web_player(window, bounds));
                    },
                    |_, _, _, _| {},
                )
                .size_full(),
            )
        };

        let content: AnyElement = match item.kind {
            Kind::Image => {
                // In steps, so dragging the window's edge doesn't read the file for every size.
                let room = |v: Pixels| (f32::from(v) / 512.).ceil() * 512.;
                let view = window.viewport_size();
                gpui::img(crate::pictures::file(&item.path, room(view.width), room(view.height), crate::pictures::Fit::Contain)).size_full().object_fit(gpui::ObjectFit::Contain).into_any_element()
            }
            Kind::Video if native_video => div().size_full().relative().child(measure).into_any_element(),
            Kind::Video => {
                let player = viewer.player.as_ref();
                let frame = player.and_then(|p| p.frame.clone());
                let paused = player.is_some_and(|p| !p.playing);
                let failed = player.is_some_and(|p| p.failed);
                if crate::media_viewer::ffmpeg().is_none() || failed {
                    let poster = Self::video_poster(&item.path, cx);
                    let ext = item.path.clone();
                    div().size_full().flex().flex_col().items_center().justify_center().gap(px(16.))
                        .children(poster.map(|p| gpui::img(crate::pictures::file(p, 560., 315., crate::pictures::Fit::Contain)).max_w(px(560.)).max_h(px(315.)).rounded(px(14.)).object_fit(gpui::ObjectFit::Contain)))
                        .child(div().text_size(px(13.5)).text_color(dim).child(if failed {
                            tr("This video format can't be played here.")
                        } else {
                            tr("Install ffmpeg to play videos inside Vouy.")
                        }))
                        .child(
                            div().id("mv-play-ext").h(px(36.)).px(px(16.)).flex().items_center().gap(px(8.)).rounded(px(10.))
                                .bg(gpui::hsla(0., 0., 1., 0.12)).hover(|s| s.bg(gpui::hsla(0., 0., 1., 0.18))).cursor_pointer()
                                .text_size(px(13.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(fg)
                                .child(icon("play", 13., fg)).child(tr("Play in system player"))
                                .on_click(move |_, _, _| crate::media_viewer::open_external(&ext)),
                        )
                        .into_any_element()
                } else {
                    div().id("mv-video").size_full().relative().cursor_pointer()
                        .children(frame.map(|f| gpui::img(f).size_full().object_fit(gpui::ObjectFit::Contain)))
                        .when(paused || player.is_none(), |d| d.child(
                            div().absolute().inset_0().flex().items_center().justify_center().child(
                                div().size(px(64.)).rounded_full().bg(gpui::hsla(0., 0., 0., 0.55)).flex().items_center().justify_center()
                                    .child(icon("play", 26., fg)),
                            ),
                        ))
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_media_playback(window, cx)))
                        .into_any_element()
                }
            }
        };

        let arrow = |id: &'static str, name: &'static str, delta: isize, cx: &mut Context<Self>| {
            div().id(id).size(px(44.)).flex().items_center().justify_center().rounded_full().cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(icon(name, 22., fg))
                .on_click(cx.listener(move |this, _, _, cx| this.step_media(delta, cx)))
        };

        let stage = div()
            .relative()
            .flex_1()
            .min_h_0()
            .px(px(if count > 1 { 76. } else { 32. }))
            .pb(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div().id("mv-backdrop").absolute().inset_0()
                    .on_click(cx.listener(|this, _, _, cx| this.close_media(cx))),
            )
            .child(div().id("mv-content").relative().size_full().occlude().child(content))
            .when(count > 1, |d| {
                d.child(div().absolute().left(px(16.)).top_0().bottom_0().flex().items_center().child(arrow("mv-prev", "chevron-left", -1, cx)))
                    .child(div().absolute().right(px(16.)).top_0().bottom_0().flex().items_center().child(arrow("mv-next", "chevron-right", 1, cx)))
            });

        let reduced = cx.reduce_motion() || crate::config::reduced_motion_enabled();
        let overlay = div()
            .id("media-viewer")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.media_focus)
            .bg(gpui::hsla(220. / 360., 0.12, 0.04, 0.97))
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => this.close_media(cx),
                    "left" => this.step_media(-1, cx),
                    "right" => this.step_media(1, cx),
                    "space" => this.toggle_media_playback(window, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(top)
            .child(stage);
        if reduced || opened.elapsed().as_millis() as u64 > EASE_MS * 2 {
            return Some(overlay.into_any_element());
        }
        Some(
            overlay
                .with_animation(
                    SharedString::from(format!("mv-in-{:?}", opened)),
                    gpui::Animation::new(std::time::Duration::from_millis(EASE_MS)).with_easing(gpui::ease_out_quint()),
                    |d, p| d.opacity(p),
                )
                .into_any_element(),
        )
    }

    /// A video's poster frame, made in the background the first time.
    pub fn video_poster(path: &std::path::Path, cx: &mut Context<Self>) -> Option<std::path::PathBuf> {
        let (poster, build) = crate::media_viewer::poster(path);
        if build {
            let path = path.to_path_buf();
            cx.spawn(async move |this, cx| {
                cx.background_executor().spawn(async move { crate::media_viewer::build_poster(path) }).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        poster
    }

    /// Rounded, borderless thumbnails for the media a user message carries.
    pub fn render_message_media(&self, idx: usize, media: &[Attachment], cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let single = media.len() == 1;
        let tiles = media.iter().enumerate().map(|(i, item)| {
            let (w, h) = if single {
                let ar = if item.kind == Kind::Image { crate::media_viewer::aspect(&item.path) } else { 16. / 9. };
                let h = 176.;
                ((h * ar).clamp(112., 300.), h)
            } else {
                (116., 116.)
            };
            let all = media.to_vec();
            let open = cx.listener(move |this, _, _, cx| this.open_media(all.clone(), i, cx));
            let tile = div()
                .id(SharedString::from(format!("um-{idx}-{i}")))
                .relative()
                .w(px(w))
                .h(px(h))
                .rounded(px(16.))
                .overflow_hidden()
                .bg(t.hover)
                .cursor_pointer()
                .on_click(open);
            match item.kind {
                Kind::Image => tile
                    .child(gpui::img(crate::pictures::file(&item.path, w, h, crate::pictures::Fit::Cover)).size_full().object_fit(gpui::ObjectFit::Cover))
                    .into_any_element(),
                Kind::Video => {
                    let poster = Self::video_poster(&item.path, cx);
                    tile.bg(gpui::hsla(0., 0., 0.08, 1.))
                        .children(poster.map(|p| gpui::img(crate::pictures::file(p, w, h, crate::pictures::Fit::Cover)).size_full().object_fit(gpui::ObjectFit::Cover)))
                        .child(
                            div().absolute().inset_0().flex().items_center().justify_center().child(
                                div().size(px(40.)).rounded_full().bg(gpui::hsla(0., 0., 0., 0.5)).flex().items_center().justify_center()
                                    .child(icon("play", 17., gpui::white())),
                            ),
                        )
                        .into_any_element()
                }
            }
        });
        div().flex().flex_wrap().justify_end().gap(px(6.)).max_w(px(520.)).children(tiles).into_any_element()
    }
}
