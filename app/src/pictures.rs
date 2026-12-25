//! Pictures from disk and from tools, kept at the size they are shown.
//!
//! `gpui::img` with a path or an `Image` keeps the full decode, and its copy on
//! the graphics card, until the app quits: about 30 MB for one screenshot. These
//! are scaled down once, and the ones no page shows are let go past `BUDGET`.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, Global, Image, ImageCacheError, ImageFormat, ImageSource, RenderImage, Window};
use image::AnimationDecoder;

const BUDGET: usize = 48 * 1024 * 1024;
/// How long a page has to draw its pictures again before the others can go.
const SETTLE: Duration = Duration::from_millis(600);
/// The most one moving picture may take.
const MOVING: usize = 24 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Fit {
    /// All of it is seen.
    Contain,
    /// It fills the box, and what sticks out is cut.
    Cover,
}

#[derive(Clone)]
enum Source {
    Path(PathBuf),
    Data(Arc<Image>),
}

type Loaded = Result<Arc<RenderImage>, ImageCacheError>;

struct Entry<T> {
    /// None while it is being read.
    value: Option<T>,
    bytes: usize,
    used: Instant,
}

struct Shelf<T>(HashMap<u64, Entry<T>>);

impl<T> Shelf<T> {
    /// Takes out what was last shown before `since`, oldest first, until the
    /// rest fits in `budget`. What a page still shows always stays.
    fn trim(&mut self, budget: usize, since: Instant) -> Vec<T> {
        let mut total: usize = self.0.values().map(|e| e.bytes).sum();
        let mut old: Vec<(Instant, u64)> = self.0.iter().filter(|(_, e)| e.value.is_some() && e.used < since).map(|(k, e)| (e.used, *k)).collect();
        old.sort();
        let mut out = vec![];
        for (_, key) in old {
            if total <= budget {
                break;
            }
            if let Some(e) = self.0.remove(&key) {
                total -= e.bytes;
                out.extend(e.value);
            }
        }
        out
    }
}

struct Pictures {
    shelf: Shelf<Loaded>,
    trimming: bool,
}

impl Global for Pictures {}

/// A picture file shown in a box of `w` by `h` points.
pub fn file(path: impl Into<PathBuf>, w: f32, h: f32, fit: Fit) -> ImageSource {
    source(Source::Path(path.into()), w, h, fit)
}

/// A picture a tool sent, shown in a box of `w` by `h` points.
pub fn data(image: Arc<Image>, w: f32, h: f32, fit: Fit) -> ImageSource {
    source(Source::Data(image), w, h, fit)
}

fn source(from: Source, w: f32, h: f32, fit: Fit) -> ImageSource {
    ImageSource::from(move |window: &mut Window, cx: &mut App| load(&from, (w, h), fit, window, cx))
}

fn load(from: &Source, (w, h): (f32, f32), fit: Fit, window: &mut Window, cx: &mut App) -> Option<Loaded> {
    let scale = window.scale_factor();
    let to = ((w * scale).ceil().max(1.) as u32, (h * scale).ceil().max(1.) as u32);
    let mut hasher = std::hash::DefaultHasher::new();
    match from {
        Source::Path(p) => (0u8, p).hash(&mut hasher),
        Source::Data(i) => (1u8, i.id()).hash(&mut hasher),
    }
    (to, fit).hash(&mut hasher);
    let key = hasher.finish();
    if !cx.has_global::<Pictures>() {
        cx.set_global(Pictures { shelf: Shelf(HashMap::new()), trimming: false });
    }
    if let Some(e) = cx.global_mut::<Pictures>().shelf.0.get_mut(&key) {
        e.used = Instant::now();
        return e.value.clone();
    }
    cx.global_mut::<Pictures>().shelf.0.insert(key, Entry { value: None, bytes: 0, used: Instant::now() });
    let (from, svg) = (from.clone(), cx.svg_renderer());
    window
        .spawn(cx, async move |cx| {
            let (value, bytes) = cx
                .background_executor()
                .spawn(async move {
                    let made = match &from {
                        Source::Path(p) => std::fs::read(p).map_err(ImageCacheError::from).and_then(|b| read(&b, to, fit, svg)),
                        Source::Data(i) => read(i.bytes(), to, fit, svg),
                    };
                    let bytes = made.as_ref().map_or(0, |i| weight(i));
                    (made, bytes)
                })
                .await;
            let shown = cx.update(|window, cx| {
                if let Some(e) = cx.global_mut::<Pictures>().shelf.0.get_mut(&key) {
                    (e.value, e.bytes) = (Some(value), bytes);
                }
                // Everything on screen is drawn again, so it counts as shown.
                window.refresh();
            });
            if shown.is_err() {
                // The window closed. Another one reads the picture again.
                cx.update_global::<Pictures, _>(|p, _, _| p.shelf.0.remove(&key)).ok();
            }
        })
        .detach();
    trim_later(cx);
    None
}

fn trim_later(cx: &mut App) {
    if std::mem::replace(&mut cx.global_mut::<Pictures>().trimming, true) {
        return;
    }
    cx.spawn(async move |cx| {
        let mut wait = SETTLE;
        loop {
            cx.background_executor().timer(wait).await;
            wait = SETTLE;
            if cx.update(|cx| cx.global::<Pictures>().shelf.0.values().any(|e| e.value.is_none())) {
                continue;
            }
            // Pages draw again first, so all they show was used after `since`.
            let since = Instant::now();
            cx.update(|cx| cx.refresh_windows());
            cx.background_executor().timer(SETTLE).await;
            let done = cx.update(|cx| {
                let p = cx.global_mut::<Pictures>();
                let gone = p.shelf.trim(BUDGET, since);
                let fits = p.shelf.0.values().map(|e| e.bytes).sum::<usize>() <= BUDGET;
                p.trimming = !fits;
                for image in gone.into_iter().flatten() {
                    cx.drop_image(image, None);
                }
                fits
            });
            if done {
                return;
            }
            // One page shows more than that. Look again once it may be gone.
            wait = Duration::from_secs(10);
        }
    })
    .detach();
}

fn weight(image: &RenderImage) -> usize {
    (0..image.frame_count()).filter_map(|i| image.as_bytes(i)).map(<[u8]>::len).sum()
}

fn scaled((w, h): (u32, u32), (tw, th): (u32, u32), fit: Fit) -> (u32, u32) {
    let (x, y) = (tw as f64 / w.max(1) as f64, th as f64 / h.max(1) as f64);
    let k = match fit {
        Fit::Contain => x.min(y),
        Fit::Cover => x.max(y),
    };
    if k >= 1. {
        return (w, h);
    }
    (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1))
}

fn read(bytes: &[u8], to: (u32, u32), fit: Fit, svg: gpui::SvgRenderer) -> Loaded {
    let Ok(format) = image::guess_format(bytes) else {
        return Ok(Image::from_bytes(ImageFormat::Svg, bytes.to_vec()).to_image_data(svg)?);
    };
    Ok(Arc::new(RenderImage::new(frames(bytes, format, to, fit)?)))
}

fn frames(bytes: &[u8], format: image::ImageFormat, to: (u32, u32), fit: Fit) -> Result<Vec<image::Frame>, image::ImageError> {
    let small = |img: image::RgbaImage| {
        let size = scaled(img.dimensions(), to, fit);
        let mut img = if size == img.dimensions() { img } else { image::imageops::thumbnail(&img, size.0, size.1) };
        for p in img.pixels_mut() {
            p.0.swap(0, 2);
        }
        img
    };
    let moving = |all: image::Frames| {
        let (mut out, mut total) = (vec![], 0);
        for f in all {
            let Ok(f) = f else { break };
            let (delay, img) = (f.delay(), small(f.into_buffer()));
            total += img.len();
            if total > MOVING && !out.is_empty() {
                break;
            }
            out.push(image::Frame::from_parts(img, 0, 0, delay));
        }
        out
    };
    let from = || std::io::Cursor::new(bytes);
    let out = match format {
        image::ImageFormat::Gif => moving(image::codecs::gif::GifDecoder::new(from())?.into_frames()),
        image::ImageFormat::WebP => {
            let d = image::codecs::webp::WebPDecoder::new(from())?;
            if d.has_animation() { moving(d.into_frames()) } else { vec![] }
        }
        _ => vec![],
    };
    if !out.is_empty() {
        return Ok(out);
    }
    let mut decoder = image::ImageReader::with_format(from(), format).into_decoder()?;
    let turn = image::ImageDecoder::orientation(&mut decoder)?;
    let mut img = image::DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(turn);
    Ok(vec![image::Frame::new(small(img.into_rgba8()))])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shelf(items: &[(u64, usize, u64)], start: Instant) -> Shelf<u64> {
        Shelf(items.iter().map(|&(k, bytes, at)| (k, Entry { value: Some(k), bytes, used: start + Duration::from_secs(at) })).collect())
    }

    #[test]
    fn the_oldest_go_first_and_what_is_shown_stays() {
        let start = Instant::now();
        let mut s = shelf(&[(1, 40, 0), (2, 40, 1), (3, 40, 2), (4, 40, 9)], start);
        assert_eq!(s.trim(100, start + Duration::from_secs(5)), [1, 2]);
        assert_eq!(s.0.len(), 2);
        // A page that needs more than the budget keeps all of it.
        let mut s = shelf(&[(1, 400, 9), (2, 400, 9), (3, 1, 0)], start);
        assert_eq!(s.trim(100, start + Duration::from_secs(5)), [3]);
        assert!(shelf(&[(1, 40, 0)], start).trim(100, start + Duration::from_secs(5)).is_empty());
    }

    #[test]
    fn a_picture_being_read_is_not_dropped() {
        let start = Instant::now();
        let mut s = shelf(&[(1, 400, 0)], start);
        s.0.insert(2, Entry { value: None, bytes: 0, used: start });
        assert_eq!(s.trim(0, start + Duration::from_secs(5)), [1]);
        assert!(s.0.contains_key(&2));
    }

    #[test]
    fn a_screenshot_is_kept_at_the_size_it_is_shown() {
        let mut png = std::io::Cursor::new(vec![]);
        image::RgbaImage::from_pixel(2560, 1440, image::Rgba([10, 20, 30, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let out = frames(png.get_ref(), image::ImageFormat::Png, (420, 270), Fit::Contain).unwrap();
        assert_eq!(out[0].buffer().dimensions(), (420, 236));
        assert_eq!(out[0].buffer().get_pixel(5, 5).0, [30, 20, 10, 255]);
        assert_eq!(scaled((2560, 1440), (116, 116), Fit::Cover), (206, 116));
        assert_eq!(scaled((40, 30), (300, 220), Fit::Contain), (40, 30));
        assert_eq!(scaled((90_000, 10), (100, 100), Fit::Contain), (100, 1));
    }
}
