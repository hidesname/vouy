use gpui::{AnyElement, Font, FontStyle, FontWeight, Hsla, IntoElement, ParentElement, SharedString, Styled, StyledText, TextRun, div, font, prelude::*, px};
use pulldown_cmark::{Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::theme::Theme;

#[derive(Default, Clone, Copy)]
struct Style {
    bold: bool,
    italic: bool,
    link: bool,
    strike: bool,
    muted: bool,
    sup: bool,
    sub: bool,
}

#[derive(Default)]
struct Inline {
    text: String,
    runs: Vec<TextRun>,
    links: Vec<(std::ops::Range<usize>, String)>,
    /// Where inline code is, for the soft shape behind it.
    code: Vec<std::ops::Range<usize>>,
}

pub struct LinkRequest(pub Option<String>, pub u64);

impl gpui::Global for LinkRequest {}

pub(crate) fn link_color(t: &Theme) -> Hsla {
    t.link
}

pub(crate) fn local_file_path(url: &str) -> Option<String> {
    let path = url.strip_prefix("file://")?;
    let path = path.strip_prefix("localhost/").map_or_else(|| path.to_string(), |p| format!("/{p}"));
    let path = decode_file_uri_path(&path)?;
    if path.contains('\0') { return None; }
    // file:///C:/x names the Windows path C:/x.
    let b = path.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        return Some(path[1..].to_string());
    }
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return Some(path);
    }
    // file:////host/x names a file on another computer.
    (path.starts_with('/') && !path.starts_with("//")).then_some(path)
}

fn open_link(url: String, cx: &mut gpui::App) {
    let url = local_file_path(&url).map_or(url, |path| format!("vouy-file:{path}"));
    let seq = cx.try_global::<LinkRequest>().map(|l| l.1).unwrap_or(0) + 1;
    cx.set_global(LinkRequest(Some(url), seq));
}

enum Container {
    Root,
    Quote,
    Callout { label: &'static str, color: Hsla },
    Footnote { label: String },
    Definition,
    List { ordered: bool, next: u64 },
    Item { marker: Marker },
    Table { rows: Vec<Vec<Inline>>, head: usize, align: Vec<Alignment> },
}

enum Marker {
    Dot,
    Number(String),
    Done(bool),
}

struct Builder<'a> {
    t: &'a Theme,
    size: f32,
    stack: Vec<(Container, Vec<AnyElement>)>,
    inline: Inline,
    style: Vec<Style>,
    heading: Option<HeadingLevel>,
    code: Option<(String, String)>,
    cell: Option<Inline>,
    row: Vec<Inline>,
    link_url: Option<String>,
    image: Option<(String, String)>,
    media_root: Option<&'a std::path::Path>,
    media_index: usize,
}

pub const REPLY_FONTS: [(&str, &str); 3] = [("geist", "Geist"), ("system", "System"), ("mono", "Mono")];

static REPLY_FONT_CACHE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn encode_font(key: &str) -> u8 {
    match key {
        "system" => 2,
        "mono" => 3,
        _ => 1,
    }
}

pub fn set_reply_font(key: &str) {
    REPLY_FONT_CACHE.store(encode_font(key), std::sync::atomic::Ordering::Relaxed);
}

pub fn reply_font() -> &'static str {
    let mut v = REPLY_FONT_CACHE.load(std::sync::atomic::Ordering::Relaxed);
    if v == 0 {
        let key = crate::db::pref("reply_font").and_then(|val| val.as_str().map(str::to_string)).unwrap_or_default();
        v = encode_font(&key);
        REPLY_FONT_CACHE.store(v, std::sync::atomic::Ordering::Relaxed);
    }
    match v {
        2 => ".SystemUIFont",
        3 => "Geist Mono",
        _ => "Geist",
    }
}

fn sans(weight: FontWeight, italic: bool) -> Font {
    let mut f = font(reply_font());
    f.weight = weight;
    if italic {
        f.style = FontStyle::Italic;
    }
    f.fallbacks = Some(crate::assets::emoji_fallbacks());
    f
}

fn mono() -> Font {
    let mut f = font("Geist Mono");
    f.weight = FontWeight::NORMAL;
    f.fallbacks = Some(crate::assets::emoji_fallbacks());
    f
}

impl<'a> Builder<'a> {
    fn cur(&self) -> Style {
        self.style.last().copied().unwrap_or_default()
    }

    fn quoted(&self) -> bool {
        self.stack.iter().any(|c| matches!(c.0, Container::Quote))
    }

    fn target(&mut self) -> &mut Inline {
        if let Some(c) = self.cell.as_mut() { c } else { &mut self.inline }
    }

    fn push_text(&mut self, s: &str, code: bool) {
        let st = self.cur();
        let heading = self.heading.is_some();
        let t = self.t;
        let weight = if heading {
            FontWeight::SEMIBOLD
        } else if st.bold {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        };
        let color: Hsla = if st.link { link_color(t) } else if st.muted { t.muted } else if self.quoted() { t.soft } else { t.text };
        let mapped;
        let s = if st.sup || st.sub {
            mapped = s.chars().map(|c| if st.sup { sup_char(c) } else { sub_char(c) }).collect::<String>();
            mapped.as_str()
        } else {
            s
        };
        let run = TextRun {
            len: s.len(),
            font: if code { mono() } else { sans(weight, st.italic) },
            color,
            background_color: None,
            underline: st.link.then(|| gpui::UnderlineStyle { thickness: px(1.), color: Some(color.opacity(0.35)), wavy: false }),
            strikethrough: st.strike.then(|| gpui::StrikethroughStyle { thickness: px(1.), color: Some(t.muted) }),
        };
        let url = if st.link { self.link_url.clone() } else { None };
        let target = self.target();
        let start = target.text.len();
        target.text.push_str(s);
        target.runs.push(run);
        if code {
            target.code.push(start..start + s.len());
        }
        if let Some(u) = url.filter(|u| !u.is_empty()) {
            target.links.push((start..start + s.len(), u));
        }
    }

    fn push_image_link(&mut self, url: String, alt: &str) {
        let label = if alt.trim().is_empty() { short_url(&url) } else { alt.trim().to_string() };
        let outer = self.link_url.clone();
        self.link_url.get_or_insert(url);
        self.style.push(Style { link: true, ..self.cur() });
        self.push_text(&label, false);
        self.style.pop();
        self.link_url = outer;
    }

    fn push_plain(&mut self, s: &str) {
        if self.cur().link || !s.contains("http") {
            self.push_text(s, false);
            return;
        }
        let mut rest = s;
        while let Some(pos) = rest.find("https://").into_iter().chain(rest.find("http://")).min() {
            if pos > 0 {
                self.push_text(&rest[..pos], false);
            }
            let tail = &rest[pos..];
            let end = tail.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | ')' | ']' | '>' | '<')).unwrap_or(tail.len());
            let url = tail[..end].trim_end_matches(['.', ',', ';', ':']);
            self.link_url = Some(url.to_string());
            self.style.push(Style { link: true, ..self.cur() });
            self.push_text(&short_url(url), false);
            self.style.pop();
            self.link_url = None;
            rest = &tail[url.len()..];
        }
        if !rest.is_empty() {
            self.push_text(rest, false);
        }
    }

    fn text_element(&self, inline: Inline, size: f32, line: f32) -> AnyElement {
        let styled = StyledText::new(SharedString::from(inline.text.clone())).with_runs(inline.runs);
        let shapes = (!inline.code.is_empty()).then(|| code_shapes(styled.layout().clone(), inline.code, line, self.t.hover));
        let place = || div().relative().text_size(px(size)).line_height(px(line)).children(shapes);
        if inline.links.is_empty() {
            return place().child(styled).into_any_element();
        }
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        inline.text.hash(&mut h);
        let (ranges, urls): (Vec<_>, Vec<_>) = inline.links.into_iter().unzip();
        let text = gpui::InteractiveText::new(SharedString::from(format!("md-{:x}", h.finish())), styled).on_click(ranges, move |i, _, cx| {
            if let Some(u) = urls.get(i) {
                open_link(u.clone(), cx);
            }
        });
        place().child(text).into_any_element()
    }

    fn media(&mut self, url: &str, label: &str, explicit_image: bool) -> Option<AnyElement> {
        let root = self.media_root?;
        let media = crate::chat_media::preview(url, label, explicit_image, root, self.media_index, *self.t)?;
        self.media_index += 1;
        Some(media)
    }

    fn flush(&mut self) {
        if self.inline.text.is_empty() {
            return;
        }
        let inline = std::mem::take(&mut self.inline);
        if self.heading.is_none()
            && inline.links.len() == 1
            && inline.links[0].0.start == 0
            && inline.links[0].0.end >= inline.text.trim_end().len()
        {
            let url = inline.links[0].1.clone();
            let label = inline.text.trim();
            let item = self.media(&url, label, false).unwrap_or_else(|| link_chip(&url, Some(label), self.t));
            self.stack.last_mut().unwrap().1.push(item);
            return;
        }
        if self.heading.is_none() && inline.links.is_empty() && inline.runs.len() == 1 && inline.code.len() == 1 && looks_like_path(inline.text.trim()) {
            let path = inline.text.trim();
            let item = self.media(path, "", false).unwrap_or_else(|| file_chip(path, self.t));
            self.stack.last_mut().unwrap().1.push(item);
            return;
        }
        if self.heading.is_none() && inline.links.is_empty() && inline.text.len() < 512 && !inline.text.contains('\n') {
            if let Some(item) = self.media(inline.text.trim(), "", false) {
                self.stack.last_mut().unwrap().1.push(item);
                return;
            }
        }
        let (size, line) = match self.heading {
            Some(HeadingLevel::H1) => (self.size + 6., self.size + 14.),
            Some(HeadingLevel::H2) => (self.size + 3., self.size + 12.),
            Some(_) => (self.size + 1., self.size + 10.),
            None => (self.size, body_line(self.size)),
        };
        let el = self.text_element(inline, size, line);
        let first = self.stack.last().is_some_and(|c| c.1.is_empty());
        let el = if self.heading.is_some() && !first { div().pt(px(if matches!(self.heading, Some(HeadingLevel::H1 | HeadingLevel::H2)) { 12. } else { 8. })).child(el).into_any_element() } else { el };
        self.stack.last_mut().unwrap().1.push(el);
    }

    fn close(&mut self) {
        let (c, children) = self.stack.pop().unwrap();
        let t = self.t;
        let el = match c {
            Container::Quote => div()
                .flex()
                .gap(px(13.))
                .child(div().w(px(3.)).flex_none().rounded_full().bg(t.line_strong))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(8.)).children(children))
                .into_any_element(),
            Container::Callout { label, color } => div()
                .px(px(14.))
                .py(px(11.))
                .rounded(px(14.))
                .bg(color.opacity(0.1))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(div().text_size(px(self.size - 1.)).font_weight(FontWeight::MEDIUM).text_color(color).child(crate::i18n::tr(label)))
                .children(children)
                .into_any_element(),
            Container::Footnote { label } => div()
                .flex()
                .gap(px(8.))
                .text_size(px(self.size - 2.))
                .text_color(t.muted)
                .child(div().flex_none().min_w(px(18.)).text_color(t.faint).child(format!("{label}.")))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(4.)).children(children))
                .into_any_element(),
            Container::Definition => div().pl(px(18.)).flex().flex_col().gap(px(4.)).children(children).into_any_element(),
            Container::List { .. } => div().flex().flex_col().gap(px(6.)).children(children).into_any_element(),
            Container::Item { marker } => {
                let line = body_line(self.size);
                let mark = div().w(px(20.)).h(px(line)).flex_none().flex().items_center();
                let mark = match marker {
                    Marker::Dot => mark.pl(px(6.)).child(div().size(px(5.)).rounded_full().bg(t.faint)),
                    Marker::Number(n) => mark.text_size(px(self.size)).text_color(t.muted).child(n),
                    // An open item is a ring, a finished one a quiet dot.
                    Marker::Done(true) => mark.pl(px(4.)).child(div().size(px(7.)).rounded_full().bg(t.muted)),
                    Marker::Done(false) => mark.child(crate::ui::icon("circle", 15., t.faint)),
                };
                div().flex().gap(px(6.)).child(mark).child(div().flex_1().min_w_0().flex().flex_col().gap(px(6.)).children(children)).into_any_element()
            }
            Container::Table { rows, head, align } => {
                let cols = rows.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
                // A column is as wide as its words need, within reason.
                let wide: Vec<f32> = (0..cols).map(|c| rows.iter().filter_map(|r| r.get(c)).map(|i| i.text.chars().count()).max().unwrap_or(0).clamp(6, 42) as f32).collect();
                let sum: f32 = wide.iter().sum();
                let mut grid = div().w_full().flex().flex_col().rounded(px(14.)).bg(t.code_bg).overflow_hidden().pb(px(4.));
                for (ri, row) in rows.into_iter().enumerate() {
                    let top = ri < head;
                    let mut cells: Vec<Option<Inline>> = row.into_iter().map(Some).collect();
                    cells.resize_with(cols, || None);
                    if ri > 0 {
                        grid = grid.child(div().mx(px(14.)).h(px(1.)).bg(t.hover));
                    }
                    grid = grid.child(div().flex().w_full().px(px(4.)).children(cells.into_iter().enumerate().map(|(ci, cell)| {
                        let el = cell.map(|mut cell| {
                            if top {
                                for run in &mut cell.runs {
                                    run.color = t.muted;
                                    run.font.weight = FontWeight::MEDIUM;
                                }
                            }
                            self.text_element(cell, self.size - 1., (self.size - 1.) * 1.54)
                        });
                        div()
                            .w(gpui::relative(wide[ci] / sum))
                            .min_w_0()
                            .px(px(10.))
                            .py(px(8.))
                            .flex()
                            .map(|d| match align.get(ci) {
                                Some(Alignment::Right) => d.justify_end(),
                                Some(Alignment::Center) => d.justify_center(),
                                _ => d,
                            })
                            .children(el.map(|e| div().min_w_0().child(e)))
                    })));
                }
                grid.into_any_element()
            }
            Container::Root => unreachable!(),
        };
        self.stack.last_mut().unwrap().1.push(el);
    }
}

pub fn render(src: &str, t: &Theme, size: f32) -> AnyElement {
    render_inner(src, t, size, None)
}

/// Text that stays in the background, such as a thought.
pub(crate) fn render_quiet(src: &str, t: &Theme, size: f32) -> AnyElement {
    render_inner(src, &Theme { text: t.muted, soft: t.muted, ..*t }, size, None)
}

fn body_line(size: f32) -> f32 {
    (size * 1.64).round()
}

/// The rounded shapes behind inline code, one for each line it runs over.
fn code_shapes(layout: gpui::TextLayout, ranges: Vec<std::ops::Range<usize>>, line: f32, fill: Hsla) -> AnyElement {
    gpui::canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            let text = layout.text();
            let h = px((line * 0.84).round());
            for r in &ranges {
                let Some(part) = text.get(r.clone()) else { continue };
                let at: Vec<_> = part.char_indices().filter_map(|(i, _)| layout.position_for_index(r.start + i)).collect();
                let end = layout.position_for_index(r.end);
                // The letters are all as wide as the first.
                let step = at.windows(2).find(|w| w[0].y == w[1].y).map(|w| w[1].x - w[0].x).or_else(|| Some(end?.x - at.first()?.x)).unwrap_or_default();
                // The place before the first letter of a line is the end of the
                // line above it.
                let mut at = at;
                let letters: Vec<char> = part.chars().collect();
                for i in 1..at.len() {
                    if at[i - 1].y < at[i].y {
                        at[i - 1] = gpui::point(at[i].x - step, at[i].y);
                    }
                }
                let mut from = 0;
                for row in at.chunk_by(|a, b| a.y == b.y) {
                    // A space at the end of a line gets no shape.
                    let blank = letters.get(from..from + row.len()).map_or(0, |l| l.iter().rev().take_while(|c| **c == ' ').count());
                    from += row.len();
                    let row = &row[..(row.len() - blank).max(1)];
                    let origin = gpui::point(row[0].x - px(2.), row[0].y + (px(line) - h) / 2.);
                    let size = gpui::size(row[row.len() - 1].x + step - row[0].x + px(4.), h);
                    window.paint_quad(gpui::fill(gpui::Bounds { origin, size }, fill).corner_radii(px(5.)));
                }
            }
        },
    )
    .absolute()
    .size_full()
    .into_any_element()
}

pub fn render_reply(src: &str, t: &Theme, size: f32, cwd: &std::path::Path) -> AnyElement {
    render_inner(src, t, size, Some(cwd))
}

fn render_inner(src: &str, t: &Theme, size: f32, media_root: Option<&std::path::Path>) -> AnyElement {
    let mut b = Builder { t, size, stack: vec![(Container::Root, vec![])], inline: Inline::default(), style: vec![], heading: None, code: None, cell: None, row: vec![], link_url: None, image: None, media_root, media_index: 0 };
    let parser = Parser::new_ext(src, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_FOOTNOTES | Options::ENABLE_MATH | Options::ENABLE_GFM | Options::ENABLE_DEFINITION_LIST | Options::ENABLE_SUPERSCRIPT | Options::ENABLE_SUBSCRIPT);
    for ev in parser {
        match ev {
            Event::Start(tag) => match tag {
                Tag::Paragraph => b.flush(),
                Tag::Heading { level, .. } => {
                    b.flush();
                    b.heading = Some(level);
                }
                Tag::BlockQuote(kind) => {
                    b.flush();
                    let c = match kind {
                        Some(BlockQuoteKind::Note) => Container::Callout { label: "Note", color: t.link },
                        Some(BlockQuoteKind::Tip) => Container::Callout { label: "Tip", color: t.soft },
                        Some(BlockQuoteKind::Important) => Container::Callout { label: "Important", color: gpui::hsla(0.75, 0.6, 0.65, 1.) },
                        Some(BlockQuoteKind::Warning) => Container::Callout { label: "Warning", color: gpui::hsla(0.11, 0.85, 0.55, 1.) },
                        Some(BlockQuoteKind::Caution) => Container::Callout { label: "Caution", color: t.danger },
                        None => Container::Quote,
                    };
                    b.stack.push((c, vec![]));
                }
                Tag::FootnoteDefinition(label) => {
                    b.flush();
                    b.stack.push((Container::Footnote { label: label.to_string() }, vec![]));
                }
                Tag::DefinitionList => b.flush(),
                Tag::DefinitionListTitle => {
                    b.flush();
                    b.style.push(Style { bold: true, ..b.cur() });
                }
                Tag::DefinitionListDefinition => {
                    b.flush();
                    b.stack.push((Container::Definition, vec![]));
                }
                Tag::Superscript => b.style.push(Style { sup: true, ..b.cur() }),
                Tag::Subscript => b.style.push(Style { sub: true, ..b.cur() }),
                Tag::Image { dest_url, .. } => b.image = Some((dest_url.to_string(), String::new())),
                Tag::CodeBlock(kind) => {
                    b.flush();
                    let lang = match kind {
                        CodeBlockKind::Fenced(l) => l.split_whitespace().next().unwrap_or("").to_string(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    b.code = Some((lang, String::new()));
                }
                Tag::List(start) => {
                    b.flush();
                    b.stack.push((Container::List { ordered: start.is_some(), next: start.unwrap_or(1) }, vec![]));
                }
                Tag::Item => {
                    b.flush();
                    let marker = match b.stack.last_mut() {
                        Some((Container::List { ordered: true, next }, _)) => {
                            let m = Marker::Number(format!("{next}."));
                            *next += 1;
                            m
                        }
                        _ => Marker::Dot,
                    };
                    b.stack.push((Container::Item { marker }, vec![]));
                }
                Tag::Table(align) => {
                    b.flush();
                    b.stack.push((Container::Table { rows: vec![], head: 0, align }, vec![]));
                }
                Tag::TableHead | Tag::TableRow => b.row.clear(),
                Tag::TableCell => b.cell = Some(Inline::default()),
                Tag::Strong => b.style.push(Style { bold: true, ..b.cur() }),
                Tag::Emphasis => b.style.push(Style { italic: true, ..b.cur() }),
                Tag::Strikethrough => b.style.push(Style { strike: true, ..b.cur() }),
                Tag::Link { dest_url, .. } => {
                    b.link_url = Some(dest_url.to_string());
                    b.style.push(Style { link: true, ..b.cur() });
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => b.flush(),
                TagEnd::Heading(_) => {
                    b.flush();
                    b.heading = None;
                }
                TagEnd::DefinitionListTitle => {
                    b.flush();
                    b.style.pop();
                }
                TagEnd::Superscript | TagEnd::Subscript => {
                    b.style.pop();
                }
                TagEnd::Image => {
                    if let Some((url, alt)) = b.image.take() {
                        if b.cell.is_some() {
                            b.push_image_link(url, &alt);
                            continue;
                        }
                        b.flush();
                        let item = b.media(&url, &alt, true).unwrap_or_else(|| image_block(&url, &alt, t));
                        b.stack.last_mut().unwrap().1.push(item);
                    }
                }
                TagEnd::BlockQuote(_) | TagEnd::List(_) | TagEnd::Item | TagEnd::Table | TagEnd::FootnoteDefinition | TagEnd::DefinitionListDefinition => {
                    b.flush();
                    b.close();
                }
                TagEnd::CodeBlock => {
                    if let Some((lang, code)) = b.code.take() {
                        let el = code_block(&lang, code.trim_end_matches('\n'), t);
                        b.stack.last_mut().unwrap().1.push(el);
                    }
                }
                TagEnd::TableCell => {
                    if let Some(c) = b.cell.take() {
                        b.row.push(c);
                    }
                }
                TagEnd::TableHead | TagEnd::TableRow => {
                    let row = std::mem::take(&mut b.row);
                    let is_head = matches!(tag, TagEnd::TableHead);
                    if let Some((Container::Table { rows, head, .. }, _)) = b.stack.last_mut() {
                        rows.push(row);
                        if is_head {
                            *head = rows.len();
                        }
                    }
                }
                TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough => {
                    b.style.pop();
                }
                TagEnd::Link => {
                    b.style.pop();
                    b.link_url = None;
                }
                _ => {}
            },
            Event::Text(s) => {
                if let Some((_, alt)) = b.image.as_mut() {
                    alt.push_str(&s);
                } else if let Some((_, code)) = b.code.as_mut() {
                    code.push_str(&s);
                } else {
                    b.push_plain(&s);
                }
            }
            Event::Code(s) => b.push_text(&s, true),
            Event::SoftBreak => b.push_text(" ", false),
            Event::HardBreak => b.push_text("\n", false),
            Event::Rule => {
                b.flush();
                b.stack.last_mut().unwrap().1.push(div().h(px(1.)).my(px(6.)).bg(t.line_strong).into_any_element());
            }
            Event::InlineMath(m) => {
                b.style.push(Style { italic: true, ..b.cur() });
                b.push_text(&math_text(&m), false);
                b.style.pop();
            }
            Event::DisplayMath(m) => {
                b.flush();
                b.stack.last_mut().unwrap().1.push(
                    div()
                        .w_full()
                        .py(px(6.))
                        .flex()
                        .justify_center()
                        .text_size(px(size + 2.))
                        .text_color(t.text)
                        .child(StyledText::new(SharedString::from(math_text(&m))).with_runs(vec![TextRun { len: math_text(&m).len(), font: sans(FontWeight::NORMAL, true), color: t.text, background_color: None, underline: None, strikethrough: None }]))
                        .into_any_element(),
                );
            }
            Event::FootnoteReference(label) => {
                b.style.push(Style { muted: true, sup: true, ..b.cur() });
                b.push_text(&label, false);
                b.style.pop();
            }
            Event::TaskListMarker(done) => {
                if let Some((Container::Item { marker }, _)) = b.stack.last_mut() {
                    *marker = Marker::Done(done);
                }
            }
            _ => {}
        }
    }
    b.flush();
    while b.stack.len() > 1 {
        b.close();
    }
    let (_, children) = b.stack.pop().unwrap();
    div().w_full().flex().flex_col().gap(px(size * 0.86)).children(children).into_any_element()
}

fn code_runs_cache() -> &'static std::sync::Mutex<std::collections::HashMap<u64, std::sync::Arc<Vec<TextRun>>>> {
    static C: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<u64, std::sync::Arc<Vec<TextRun>>>>> = std::sync::OnceLock::new();
    C.get_or_init(Default::default)
}

fn highlighted_code_runs(lang: &str, code: &str, t: &Theme) -> std::sync::Arc<Vec<TextRun>> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    lang.hash(&mut h);
    code.hash(&mut h);
    ((t.canvas.l * 1000.) as i32).hash(&mut h);
    let key = h.finish();
    if let Ok(c) = code_runs_cache().lock()
        && let Some(hit) = c.get(&key)
    {
        return hit.clone();
    }
    let kind = crate::syntax::Lang::from_fence(lang);
    let mut st = crate::syntax::State::default();
    let mut out = Vec::new();
    let mut parts = code.split('\n').peekable();
    while let Some(line) = parts.next() {
        if !line.is_empty() {
            out.extend(crate::syntax::runs(line, kind, &mut st, t));
        }
        if parts.peek().is_some() {
            out.push(TextRun { len: 1, font: mono(), color: t.soft, background_color: None, underline: None, strikethrough: None });
        }
    }
    let arc = std::sync::Arc::new(out);
    if let Ok(mut c) = code_runs_cache().lock() {
        if c.len() >= 128 {
            c.clear();
        }
        c.insert(key, arc.clone());
    }
    arc
}

pub fn code_block(lang: &str, code: &str, t: &Theme) -> AnyElement {
    let copy = SharedString::from(code.to_string());
    let n = code.lines().count();
    let cut = (n > CODE_LINES + 8).then(|| code.match_indices('\n').nth(CODE_LINES - 1).map(|(i, _)| i)).flatten();
    CodeBlock { id: chip_id("code", &format!("{lang}{code}")), lang: lang.to_string(), code: copy, cut, more: n.saturating_sub(CODE_LINES), t: *t }.into_any_element()
}

/// Longer code is cut here until all of it is asked for.
const CODE_LINES: usize = 40;

#[derive(IntoElement)]
struct CodeBlock {
    id: SharedString,
    lang: String,
    code: SharedString,
    cut: Option<usize>,
    more: usize,
    t: Theme,
}

#[derive(Default)]
struct CodeView {
    /// Long lines run on and scroll sideways.
    straight: bool,
    all: bool,
    copied: bool,
}

fn lang_name(lang: &str) -> String {
    match lang.to_lowercase().as_str() {
        "" | "text" | "txt" | "plain" | "plaintext" => crate::i18n::tr("Text"),
        "ts" | "typescript" => "TypeScript".into(),
        "tsx" => "TSX".into(),
        "js" | "javascript" => "JavaScript".into(),
        "jsx" => "JSX".into(),
        "rs" | "rust" => "Rust".into(),
        "py" | "python" => "Python".into(),
        "sh" | "bash" | "zsh" | "shell" | "console" => crate::i18n::tr("Terminal"),
        "cpp" | "c++" => "C++".into(),
        "cs" | "csharp" => "C#".into(),
        "rb" => "Ruby".into(),
        "kt" => "Kotlin".into(),
        "yml" => "YAML".into(),
        "md" => "Markdown".into(),
        l @ ("html" | "css" | "json" | "yaml" | "toml" | "xml" | "sql" | "scss" | "svg" | "php") => l.to_uppercase(),
        l => l.chars().next().map(|c| c.to_uppercase().collect::<String>() + &l[c.len_utf8()..]).unwrap_or_default(),
    }
}

impl gpui::RenderOnce for CodeBlock {
    fn render(self, window: &mut gpui::Window, cx: &mut gpui::App) -> impl IntoElement {
        let t = self.t;
        let view = window.use_keyed_state(self.id.clone(), cx, |_, _| CodeView::default());
        let CodeView { straight, all, copied } = *view.read(cx);
        let shown: SharedString = match self.cut {
            Some(at) if !all => self.code[..at].to_string().into(),
            _ => self.code.clone(),
        };
        let runs = highlighted_code_runs(&self.lang, &shown, &t);
        let styled = if runs.is_empty() { div().child(shown).into_any_element() } else { StyledText::new(shown).with_runs((*runs).clone()).into_any_element() };
        let ext = match self.lang.to_lowercase().as_str() {
            "typescript" => "ts".to_string(),
            "javascript" => "js".into(),
            "rust" => "rs".into(),
            "python" => "py".into(),
            "bash" | "zsh" | "shell" | "console" => "sh".into(),
            "" | "text" | "plain" | "plaintext" => "txt".into(),
            l => l.to_string(),
        };
        let (wrap, copy, more) = (view.clone(), view.clone(), view);
        let code = self.code;
        let body = div().px(px(14.)).pb(px(12.)).font_family("Geist Mono").text_size(px(12.5)).line_height(px(20.)).text_color(t.soft);
        div()
            .w_full()
            .min_w_0()
            .rounded(px(14.))
            .bg(t.code_bg)
            .overflow_hidden()
            .child(
                div()
                    .h(px(38.))
                    .pl(px(12.))
                    .pr(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(crate::file_icons::mark(&format!("x.{ext}"), 16., &t))
                    .child(div().flex_1().min_w_0().pl(px(6.)).truncate().text_size(px(12.5)).text_color(t.muted).child(lang_name(&self.lang)))
                    .when(copied, |d| d.child(div().flex_none().pr(px(4.)).text_size(px(12.)).text_color(t.muted).child(crate::i18n::tr("Copied"))))
                    .child(crate::ui::icon_button("wrap", "wrap", 14., cx, move |_, _, cx| wrap.update(cx, |v, cx| { v.straight = !v.straight; cx.notify(); })).size(px(24.)))
                    .child(
                        crate::ui::icon_button("copy", "copy", 13., cx, move |_, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(code.to_string()));
                            copy.update(cx, |v, cx| {
                                v.copied = true;
                                cx.notify();
                                cx.spawn(async move |this, cx| {
                                    cx.background_executor().timer(std::time::Duration::from_millis(1400)).await;
                                    let _ = this.update(cx, |v: &mut CodeView, cx| { v.copied = false; cx.notify(); });
                                })
                                .detach();
                            });
                        })
                        .size(px(24.)),
                    )
                    .id(self.id.clone()),
            )
            .child(if straight {
                body.id(SharedString::from(format!("{}-x", self.id))).overflow_x_scroll().restrict_scroll_to_axis().whitespace_nowrap().child(styled).into_any_element()
            } else {
                body.child(styled).into_any_element()
            })
            .when(self.cut.is_some() && !all, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("{}-m", self.id)))
                        .h(px(32.))
                        .px(px(14.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .cursor_pointer()
                        .text_size(px(12.))
                        .text_color(t.muted)
                        .hover(|s| s.text_color(t.text))
                        .child(crate::tf!("Show {n} more", n = self.more))
                        .child(crate::ui::icon("chevron-down", 11., t.muted))
                        .on_click(move |_, _, cx| more.update(cx, |v, cx| { v.all = true; cx.notify(); })),
                )
            })
    }
}

pub fn short_url(url: &str) -> String {
    let rest = url.trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.");
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let path = path.trim_end_matches('/');
    if path.is_empty() {
        return host.to_string();
    }
    let shown: String = path.chars().take(28).collect();
    if shown.len() < path.len() { format!("{host}/{shown}...") } else { format!("{host}/{path}") }
}

#[cfg(test)]
mod short_url_tests {
    #[test]
    fn shortens() {
        assert_eq!(super::short_url("https://www.github.com/"), "github.com");
        assert_eq!(super::short_url("https://vo.uy/docs"), "vo.uy/docs");
        assert!(super::short_url("https://example.com/a/very/long/path/that/keeps/going/on/and/on").ends_with("..."));
    }
}

fn link_chip(url: &str, label: Option<&str>, t: &Theme) -> AnyElement {
    if let Some(path) = local_file_path(url) {
        let label = label.filter(|label| *label != url && *label != path);
        return file_chip_labeled(&path, label, t);
    }
    let blue = link_color(t);
    let rest = url.trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.");
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let path = path.trim_end_matches('/');
    let short = short_url(url);
    let label = label.filter(|label| !label.is_empty() && *label != url && *label != short);
    let primary = label.unwrap_or(host).to_string();
    let detail = if label.is_some() { host.to_string() } else if path.is_empty() { String::new() } else { format!("/{path}") };
    let open = url.to_string();
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    let _ = blue;
    div()
        .flex()
        .child(
            div()
                .id(SharedString::from(format!("chip-{}", h.finish())))
                .max_w(px(360.))
                .p(px(6.))
                .pr(px(12.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(16.))
                .bg(t.hover)
                .cursor_pointer()
                .hover(|s| s.bg(t.selected))
                .child(
                    div()
                        .size(px(34.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(10.))
                        .bg(t.canvas)
                        .overflow_hidden()
                        .child(match favicon(host) {
                            Some(p) => gpui::img(p).size(px(20.)).flex_none().rounded(px(6.)).into_any_element(),
                            None => crate::ui::icon("globe", 16., t.soft).into_any_element(),
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().min_w_0().truncate().text_size(px(13.)).line_height(px(17.)).font_weight(FontWeight::MEDIUM).text_color(t.text).child(primary))
                        .when(!detail.is_empty(), |d| d.child(div().min_w_0().truncate().text_size(px(11.5)).line_height(px(15.)).text_color(t.muted).child(detail))),
                )
                .child(crate::ui::icon("external", 13., t.faint))
                .on_click(move |_, _, cx| open_link(open.clone(), cx)),
        )
        .into_any_element()
}

fn sup_char(c: char) -> char {
    match c {
        '0' => '⁰', '1' => '¹', '2' => '²', '3' => '³', '4' => '⁴', '5' => '⁵', '6' => '⁶', '7' => '⁷', '8' => '⁸', '9' => '⁹',
        '+' => '⁺', '-' => '⁻', '=' => '⁼', '(' => '⁽', ')' => '⁾', 'n' => 'ⁿ', 'i' => 'ⁱ', 'x' => 'ˣ', 'a' => 'ᵃ', 'b' => 'ᵇ', 'k' => 'ᵏ', 'T' => 'ᵀ',
        _ => c,
    }
}

fn sub_char(c: char) -> char {
    match c {
        '0' => '₀', '1' => '₁', '2' => '₂', '3' => '₃', '4' => '₄', '5' => '₅', '6' => '₆', '7' => '₇', '8' => '₈', '9' => '₉',
        '+' => '₊', '-' => '₋', '=' => '₌', '(' => '₍', ')' => '₎', 'i' => 'ᵢ', 'j' => 'ⱼ', 'n' => 'ₙ', 'x' => 'ₓ', 'k' => 'ₖ', 'a' => 'ₐ', 'e' => 'ₑ',
        _ => c,
    }
}

const SYMBOLS: &[(&str, &str)] = &[
    ("alpha", "α"), ("beta", "β"), ("gamma", "γ"), ("delta", "δ"), ("epsilon", "ε"), ("varepsilon", "ε"), ("zeta", "ζ"), ("eta", "η"), ("theta", "θ"), ("iota", "ι"), ("kappa", "κ"), ("lambda", "λ"), ("mu", "μ"), ("nu", "ν"), ("xi", "ξ"), ("pi", "π"), ("rho", "ρ"), ("sigma", "σ"), ("tau", "τ"), ("upsilon", "υ"), ("phi", "φ"), ("varphi", "φ"), ("chi", "χ"), ("psi", "ψ"), ("omega", "ω"),
    ("Gamma", "Γ"), ("Delta", "Δ"), ("Theta", "Θ"), ("Lambda", "Λ"), ("Xi", "Ξ"), ("Pi", "Π"), ("Sigma", "Σ"), ("Phi", "Φ"), ("Psi", "Ψ"), ("Omega", "Ω"),
    ("times", "×"), ("cdot", "·"), ("div", "÷"), ("pm", "±"), ("mp", "∓"), ("leq", "≤"), ("le", "≤"), ("geq", "≥"), ("ge", "≥"), ("neq", "≠"), ("ne", "≠"), ("approx", "≈"), ("equiv", "≡"), ("sim", "∼"), ("propto", "∝"),
    ("infty", "∞"), ("partial", "∂"), ("nabla", "∇"), ("sum", "∑"), ("prod", "∏"), ("int", "∫"), ("oint", "∮"), ("sqrt", "√"),
    ("in", "∈"), ("notin", "∉"), ("subset", "⊂"), ("subseteq", "⊆"), ("supset", "⊃"), ("cup", "∪"), ("cap", "∩"), ("emptyset", "∅"), ("forall", "∀"), ("exists", "∃"), ("neg", "¬"), ("land", "∧"), ("lor", "∨"),
    ("to", "→"), ("rightarrow", "→"), ("leftarrow", "←"), ("Rightarrow", "⇒"), ("Leftarrow", "⇐"), ("iff", "⇔"), ("mapsto", "↦"), ("ldots", "…"), ("cdots", "⋯"), ("dots", "…"), ("circ", "∘"), ("degree", "°"),
    ("mathbb{R}", "ℝ"), ("mathbb{N}", "ℕ"), ("mathbb{Z}", "ℤ"), ("mathbb{Q}", "ℚ"), ("mathbb{C}", "ℂ"), ("quad", "  "), ("qquad", "    "), (",", " "), (";", " "), ("left", ""), ("right", ""),
];

fn group(chars: &[char], i: &mut usize) -> String {
    if *i < chars.len() && chars[*i] == '{' {
        let mut depth = 0;
        let start = *i + 1;
        while *i < chars.len() {
            match chars[*i] {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        let g: String = chars[start..*i].iter().collect();
                        *i += 1;
                        return g;
                    }
                }
                _ => {}
            }
            *i += 1;
        }
        chars[start..].iter().collect()
    } else if *i < chars.len() {
        *i += 1;
        chars[*i - 1].to_string()
    } else {
        String::new()
    }
}

pub fn math_text(src: &str) -> String {
    let chars: Vec<char> = src.trim().chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' => {
                i += 1;
                let rest: String = chars[i..].iter().collect();
                if rest.starts_with("frac") {
                    i += 4;
                    let a = math_text(&group(&chars, &mut i));
                    let b = math_text(&group(&chars, &mut i));
                    let wrap = |s: String| if s.chars().count() > 1 { format!("({s})") } else { s };
                    out.push_str(&format!("{}/{}", wrap(a), wrap(b)));
                } else if rest.starts_with("sqrt") {
                    i += 4;
                    let a = math_text(&group(&chars, &mut i));
                    out.push_str(&if a.chars().count() > 1 { format!("√({a})") } else { format!("√{a}") });
                } else if rest.starts_with("text") || rest.starts_with("mathrm") || rest.starts_with("operatorname") || rest.starts_with("mathbf") {
                    i += rest.chars().position(|ch| ch == '{').unwrap_or(chars.len() - i);
                    out.push_str(&group(&chars, &mut i));
                } else if let Some((name, sym)) = SYMBOLS.iter().filter(|(n, _)| rest.starts_with(n) && !rest[n.len()..].starts_with(|ch: char| ch.is_ascii_alphabetic() && n.chars().all(|x| x.is_ascii_alphabetic()))).max_by_key(|(n, _)| n.len()) {
                    i += name.chars().count();
                    out.push_str(sym);
                } else {
                    let word: String = chars[i..].iter().take_while(|ch| ch.is_ascii_alphabetic()).collect();
                    i += word.chars().count().max(1);
                    out.push_str(&word);
                }
            }
            '^' | '_' => {
                i += 1;
                let g = math_text(&group(&chars, &mut i));
                let mapped: String = g.chars().map(|ch| if c == '^' { sup_char(ch) } else { sub_char(ch) }).collect();
                if mapped.chars().zip(g.chars()).any(|(m, o)| m == o && !o.is_whitespace()) {
                    out.push_str(&format!("{}({g})", if c == '^' { "^" } else { "_" }));
                } else {
                    out.push_str(&mapped);
                }
            }
            '{' | '}' => i += 1,
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

fn looks_like_path(s: &str) -> bool {
    if s.is_empty() || s.len() > 200 || s.contains(' ') || s.contains("://") {
        return false;
    }
    let name = s.rsplit(['/', '\\']).next().unwrap_or(s);
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    (s.contains('/') || !ext.is_empty()) && !ext.is_empty() && ext.len() <= 6 && ext.chars().all(|c| c.is_ascii_alphanumeric()) && !name.starts_with('.') && name.chars().next().is_some_and(|c| c.is_alphanumeric() || c == '_')
}

fn chip_id(kind: &str, s: &str) -> SharedString {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    SharedString::from(format!("{kind}-{}", h.finish()))
}

fn file_chip(path: &str, t: &Theme) -> AnyElement {
    file_chip_labeled(path, None, t)
}

fn file_chip_labeled(path: &str, label: Option<&str>, t: &Theme) -> AnyElement {
    let blue = link_color(t);
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let title = label.unwrap_or(name).to_string();
    let detail = if title == name { String::new() } else { name.to_string() };
    let open = format!("vouy-file:{path}");
    div()
        .flex()
        .child(
            div()
                .id(chip_id("file", path))
                .max_w(px(460.))
                .h(px(30.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(9.))
                .bg(blue.opacity(0.08))
                .cursor_pointer()
                .hover(|s| s.bg(blue.opacity(0.15)))
                .child(crate::file_icons::mark(path, 16., t))
                .child(div().min_w_0().truncate().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(blue).child(title))
                .when(!detail.is_empty(), |d| d.child(div().min_w_0().truncate().text_size(px(12.)).text_color(t.muted).child(detail)))
                .on_click(move |_, _, cx| open_link(open.clone(), cx)),
        )
        .into_any_element()
}

fn image_block(url: &str, alt: &str, t: &Theme) -> AnyElement {
    let decoded = local_file_path(url).or_else(|| decode_file_uri_path(url));
    let path = std::path::Path::new(decoded.as_deref().unwrap_or(url));
    if path.is_absolute() && path.exists() {
        let open = format!("vouy-file:{}", path.display());
        return div()
            .id(chip_id("img", &open))
            .max_w(px(300.))
            .max_h(px(220.))
            .rounded(px(14.))
            .overflow_hidden()
            .cursor_pointer()
            .on_click(move |_, _, cx| open_link(open.clone(), cx))
            .child(gpui::img(crate::pictures::file(path, 300., 220., crate::pictures::Fit::Contain)).max_w(px(300.)).max_h(px(220.)))
            .into_any_element();
    }
    link_chip(url, Some(alt), t)
}

pub(crate) fn decode_file_uri_path(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

static FETCHING: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);

pub(crate) fn favicon(host: &str) -> Option<std::path::PathBuf> {
    if host.is_empty() || !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return None;
    }
    let dir = dirs::home_dir()?.join(".vouy/cache/favicons");
    let path = dir.join(format!("{host}.ico"));
    if let Ok(m) = std::fs::metadata(&path) {
        return (m.len() > 0).then_some(path);
    }
    let mut guard = FETCHING.lock().ok()?;
    let set = guard.get_or_insert_with(Default::default);
    if !set.insert(host.to_string()) {
        return None;
    }
    let host = host.to_string();
    std::thread::spawn(move || {
        let _ = std::fs::create_dir_all(&dir);
        let tmp = dir.join(format!("{host}.part"));
        let ok = crate::engine::silent_cmd("curl")
            .args(["-sfL", "-m", "6", "--max-filesize", "200000", "-o"])
            .arg(&tmp)
            .arg(format!("https://{host}/favicon.ico"))
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let bytes = if ok { std::fs::read(&tmp).unwrap_or_default() } else { Vec::new() };
        let image = bytes.starts_with(&[0, 0, 1, 0]) || bytes.starts_with(&[0x89, b'P', b'N', b'G']) || bytes.starts_with(b"GIF8") || bytes.starts_with(&[0xff, 0xd8]);
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::write(dir.join(format!("{host}.ico")), if image { bytes } else { Vec::new() });
    });
    None
}

#[cfg(test)]
mod rich_tests {
    #[test]
    fn parses_only_local_file_uris_and_decodes_names() {
        assert_eq!(super::local_file_path("file:///tmp/Screen%20shot.png").as_deref(), Some("/tmp/Screen shot.png"));
        assert_eq!(super::local_file_path("file://localhost/tmp/a").as_deref(), Some("/tmp/a"));
        assert_eq!(super::local_file_path("file://example.com/tmp/a"), None);
        assert_eq!(super::local_file_path("file:///tmp/%00"), None);
        assert_eq!(super::local_file_path("file:////host/share/a.exe"), None);
    }

    #[test]
    fn writes_math_as_unicode() {
        assert_eq!(super::math_text(r"E = mc^2"), "E = mc²");
        assert_eq!(super::math_text(r"\frac{a+b}{2}"), "(a+b)/2");
        assert_eq!(super::math_text(r"\sum_{i=1}^{n} x_i \leq \infty"), "∑ᵢ₌₁ⁿ xᵢ ≤ ∞");
        assert_eq!(super::math_text(r"\alpha \in \mathbb{R}"), "α ∈ ℝ");
        assert_eq!(super::math_text(r"\sqrt{x}"), "√x");
    }

    #[test]
    fn spots_file_paths() {
        assert!(super::looks_like_path("src/main.rs"));
        assert!(super::looks_like_path("README.md"));
        assert!(!super::looks_like_path("cargo build"));
        assert!(!super::looks_like_path("v0"));
        assert!(!super::looks_like_path("https://x.com/a.js"));
        assert!(!super::looks_like_path(".env"));
    }
}
