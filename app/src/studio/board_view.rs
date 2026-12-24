//! The whiteboard page.

use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::{
    AnyElement, Bounds, Context, CursorStyle, Entity, EventEmitter, FocusHandle, Focusable, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, PinchEvent, Pixels, Point, ScrollEvent, SharedString,
    TextAlign, TextRun, Window, canvas, div, fill, point, prelude::*, px, size,
};

use super::board::{self, Board, COLORS, Item, Kind, LINE, P, Rect, Shape, p};
use super::file::{self, Loaded, Loader, Page, Shell, Writer};
use super::ui::{self, Ask, item, popup, tip, tool};
use crate::i18n::tr;
use crate::theme::Theme;
use crate::ui::text_input::{SelectAll, Submit, TextInput};

const MAX_BYTES: u64 = 16 << 20;
const FONT: f32 = 15.;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tool {
    Select,
    Pen,
    Arrow,
    Area(Kind),
    Erase,
}

const TOOLS: [(Tool, &str, &str, &str); 8] = [
    (Tool::Select, "st-select", "Select", "v"),
    (Tool::Pen, "st-pen", "Pen", "p"),
    (Tool::Erase, "st-eraser", "Eraser", "e"),
    (Tool::Area(Kind::Box), "st-box", "Box", "r"),
    (Tool::Area(Kind::Ellipse), "st-ellipse", "Ellipse", "o"),
    (Tool::Arrow, "st-arrow", "Arrow", "a"),
    (Tool::Area(Kind::Text), "st-text", "Text", "t"),
    (Tool::Area(Kind::Note), "st-note", "Sticky note", "s"),
];

/// What the pointer is doing while the button is down.
enum Act {
    Pan(Point<Pixels>),
    Move(P),
    Marquee(P, P, HashSet<String>),
    /// Dragging out the last item from this point.
    Draw(P),
    /// A corner of one item; this is the corner that stays.
    Corner(P),
    /// One end of an arrow.
    End(bool),
    /// Rubbing items out: the last point, and whether the pointer has moved
    /// far enough to be more than a click.
    Erase(P, bool),
}

pub struct BoardView {
    shell: Shell,
    focus: FocusHandle,
    board: Board,
    tool: Tool,
    color: String,
    picked: HashSet<String>,
    act: Option<Act>,
    /// Board point at the top left, and the scale.
    pan: P,
    zoom: f32,
    placed: bool,
    area: Rc<Cell<Bounds<Pixels>>>,
    editing: Option<String>,
    input: Entity<TextInput>,
    menu: Option<&'static str>,
    said: Option<String>,
    space: bool,
    /// The board as the file last had it, to join with someone else's edits.
    base: Board,
    /// What the save under way is writing.
    sent: Arc<Mutex<Option<Board>>>,
    naming: bool,
    name: Entity<TextInput>,
}

impl EventEmitter<Ask> for BoardView {}

impl Focusable for BoardView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for BoardView {
    type Value = Board;
    fn shell(&mut self) -> &mut Shell {
        &mut self.shell
    }
    fn loader(&self) -> Loader<Board> {
        let path = self.shell.path.clone();
        Box::new(move || {
            let (bytes, whole) = file::read_limited(&path, MAX_BYTES)?;
            if !whole {
                return Err(tr("This file is too large to open here"));
            }
            let stamp = file::stamp_of(&bytes);
            let (text, _) = file::decode(bytes)?;
            Ok(Loaded { value: Board::read(&text)?, stamp, read_only: None })
        })
    }
    fn adopt(&mut self, b: Board, cx: &mut Context<Self>) {
        let seen = self.board.copy();
        if self.placed {
            self.board.take(&seen, b, None);
        } else {
            self.board = b;
        }
        self.base = self.board.copy();
        self.act = None;
        self.settle(cx);
    }
    fn merges(&self) -> bool {
        true
    }
    fn merge(&mut self, b: Board, cx: &mut Context<Self>) -> bool {
        let theirs = b.copy();
        let (left, moved) = self.board.take(&self.base, b, self.editing.as_deref());
        for (old, new) in moved {
            if self.editing.as_ref() == Some(&old) {
                self.editing = Some(new.clone());
            }
            if self.picked.remove(&old) {
                self.picked.insert(new);
            }
        }
        self.base = theirs;
        self.settle(cx);
        left
    }
    fn busy(&self) -> bool {
        !matches!(self.act, None | Some(Act::Pan(_) | Act::Marquee(..)))
    }
    fn saved(&mut self) {
        if let Some(b) = self.sent.lock().ok().and_then(|mut s| s.take()) {
            self.base = b;
        }
    }
    fn heading(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *Theme::get(cx);
        if self.naming {
            return Some(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(24.))
                    .px(px(7.))
                    .flex()
                    .items_center()
                    .rounded(px(8.))
                    .bg(t.field)
                    .text_size(px(12.5))
                    .capture_action(cx.listener(|this, _: &Submit, window, cx| {
                        cx.stop_propagation();
                        this.rename(cx);
                        window.focus(&this.focus, cx);
                    }))
                    .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                        if e.keystroke.key == "escape" {
                            this.naming = false;
                            window.focus(&this.focus, cx);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .child(self.name.clone())
                    .into_any_element(),
            );
        }
        let can = self.shell.editable();
        Some(
            div()
                .id("bd-title")
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .text_color(t.text)
                .child(self.title())
                .when(can, |d| {
                    d.cursor_text().tooltip(tip(tr("Rename"))).on_click(cx.listener(|this, _, window, cx| {
                        this.commit(cx);
                        let now = this.title();
                        this.name.update(cx, |f, cx| f.set_text(now, cx));
                        this.naming = true;
                        window.focus(&this.name.focus_handle(cx), cx);
                        cx.notify();
                    }))
                })
                .into_any_element(),
        )
    }
    fn writer(&self) -> Option<Writer> {
        let (board, sent) = (self.board.copy(), self.sent.clone());
        Some(Box::new(move || {
            let text = board.text().into_bytes();
            if let Ok(mut s) = sent.lock() {
                *s = Some(board);
            }
            text
        }))
    }
}

impl BoardView {
    /// After the items were replaced from outside.
    fn settle(&mut self, cx: &mut Context<Self>) {
        // Words being typed outlive a reload, as long as their item does.
        self.editing = self.editing.take().filter(|id| self.board.items.iter().any(|i| i.id == *id));
        self.forget();
        if !self.placed {
            self.fit();
        }
        cx.emit(Ask::Touched(self.shell.path.clone()));
        cx.emit(Ask::Named(self.shell.path.clone(), self.title()));
    }

    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            shell: Shell::new(path),
            focus: cx.focus_handle(),
            board: Board::default(),
            tool: Tool::Select,
            color: "ink".into(),
            picked: HashSet::new(),
            act: None,
            pan: p(0., 0.),
            zoom: 1.,
            placed: false,
            area: Rc::default(),
            editing: None,
            input: cx.new(|cx| TextInput::new("Type here", cx).translated().multiline()),
            menu: None,
            said: None,
            space: false,
            base: Board::default(),
            sent: Arc::default(),
            naming: false,
            name: cx.new(|cx| TextInput::new("Name", cx).translated()),
        };
        file::open(&mut this, cx);
        this
    }

    pub fn finish(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        self.rename(cx);
    }

    pub fn typing(&self, window: &Window, cx: &gpui::App) -> bool {
        self.focus.is_focused(window) || [&self.input, &self.name].iter().any(|f| f.focus_handle(cx).is_focused(window))
    }

    pub fn title(&self) -> String {
        if self.board.title.is_empty() { super::board_tool::stem_title(&self.shell.path) } else { self.board.title.clone() }
    }

    /// Only the name in the file changes. The file stays where it is, so
    /// nothing that points at it breaks and nothing can be replaced.
    fn rename(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.naming) {
            return;
        }
        cx.notify();
        let name = board::clean_title(self.name.read(cx).text());
        if !name.is_empty() && name != self.title() && self.shell.editable() {
            self.board.title = name;
            self.changed(cx);
            cx.emit(Ask::Named(self.shell.path.clone(), self.title()));
        }
    }

    /// The board as it is on screen, for the agent. `None` until it is read.
    pub fn look(&self) -> Option<Board> {
        (self.shell.state == file::State::Ready).then(|| self.board.copy())
    }

    /// Runs the agent's edit on the open board, as one undo step. `None` while
    /// the person is in the middle of drawing.
    pub fn agent_edit(&mut self, input: &serde_json::Value, cx: &mut Context<Self>) -> Option<Result<String, String>> {
        if self.busy() || self.shell.state == file::State::Loading {
            return None;
        }
        if !self.shell.editable() {
            return Some(Err("This whiteboard can't be edited right now.".into()));
        }
        let done = super::board_tool::edit(&mut self.board, input, self.editing.as_deref());
        if done.is_ok() {
            self.forget();
            self.changed(cx);
            file::save(self, false, cx);
            cx.emit(Ask::Touched(self.shell.path.clone()));
            cx.emit(Ask::Named(self.shell.path.clone(), self.title()));
        }
        Some(done)
    }

    /// Drops picks whose items are gone.
    fn forget(&mut self) {
        let live: HashSet<&str> = self.board.items.iter().map(|i| i.id.as_str()).collect();
        self.picked.retain(|i| live.contains(i.as_str()));
    }

    fn at(&self, q: Point<Pixels>) -> P {
        let o = q - self.area.get().origin;
        p(f32::from(o.x) / self.zoom + self.pan.x, f32::from(o.y) / self.zoom + self.pan.y)
    }

    fn slack(&self) -> f32 {
        5. / self.zoom
    }

    /// Shows the whole drawing.
    fn fit(&mut self) {
        let a = self.area.get();
        let (w, h) = (f32::from(a.size.width), f32::from(a.size.height));
        if w < 10. || h < 10. {
            return;
        }
        self.placed = true;
        match self.board.bounds() {
            Some(r) => {
                let r = r.grow(28.);
                // The tools cover the bottom, so leave that free.
                let h = h - 52.;
                self.zoom = (w / r.w).min(h / r.h).clamp(0.1, 1.);
                self.pan = p(r.x + r.w / 2. - w / self.zoom / 2., r.y + r.h / 2. - h / self.zoom / 2.);
            }
            None => (self.zoom, self.pan) = (1., p(-w / 2., -h / 2.)),
        }
    }

    fn zoom_at(&mut self, by: f32, at: Point<Pixels>, cx: &mut Context<Self>) {
        let keep = self.at(at);
        self.zoom = (self.zoom * by).clamp(0.1, 8.);
        let now = self.at(at);
        self.pan = self.pan + (keep - now);
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        file::edited(self, cx);
    }

    fn picked_items(&mut self) -> impl Iterator<Item = &mut Item> {
        let picked = &self.picked;
        self.board.items.iter_mut().filter(|i| picked.contains(&i.id))
    }

    /// The one picked item, when it is one.
    fn single(&self) -> Option<&Item> {
        let id = self.picked.iter().next().filter(|_| self.picked.len() == 1)?;
        self.board.items.iter().find(|i| i.id == *id)
    }

    fn start_text(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.board.items.iter().find(|i| i.id == id) else { return };
        if matches!(i.shape, Shape::Pen(_) | Shape::Unknown) || !self.shell.editable() {
            return;
        }
        let text = i.text.clone();
        self.input.update(cx, |f, cx| f.set_text(text, cx));
        self.picked = HashSet::from([id.clone()]);
        self.editing = Some(id);
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.editing.take() else { return };
        let text = self.input.read(cx).text().trim_end().to_string();
        let Some(n) = self.board.items.iter().position(|i| i.id == id) else { return };
        cx.notify();
        if text.is_empty() && matches!(self.board.items[n].shape, Shape::Area(Kind::Text, _)) {
            // Words were all it had.
            self.board.mark();
            self.board.items.remove(n);
            self.forget();
            self.changed(cx);
            return;
        }
        if self.board.items[n].text == text {
            return;
        }
        self.board.mark();
        let i = &mut self.board.items[n];
        i.text = text;
        if let Shape::Area(Kind::Text | Kind::Note, r) = &mut i.shape {
            let lines = i.text.split('\n').map(|l| (l.chars().count() as f32 * 7.8 / r.w.max(20.)).ceil().max(1.)).sum::<f32>();
            r.h = r.h.max(lines * LINE + if r.h > 60. { 20. } else { 6. });
        }
        self.changed(cx);
    }

    fn erase(&mut self, cx: &mut Context<Self>) {
        if self.picked.is_empty() || !self.shell.editable() {
            return;
        }
        self.board.mark();
        let picked = std::mem::take(&mut self.picked);
        self.board.items.retain(|i| !picked.contains(&i.id));
        self.changed(cx);
    }

    fn twin(&mut self, cx: &mut Context<Self>) {
        if self.picked.is_empty() || !self.shell.editable() || self.board.items.len() + self.picked.len() > board::MAX_ITEMS {
            return;
        }
        self.board.mark();
        let copies: Vec<Item> = self.board.items.iter().filter(|i| self.picked.contains(&i.id)).cloned().collect();
        self.picked.clear();
        for mut i in copies {
            i.id = self.board.fresh_id();
            i.shift(p(16., 16.));
            self.picked.insert(i.id.clone());
            self.board.items.push(i);
        }
        self.changed(cx);
    }

    /// Rubs out what lies between two points.
    fn rub(&mut self, from: P, to: P) {
        let slack = self.slack();
        let reach = Rect::of(from, to).grow(slack + 1.);
        let d = to - from;
        let steps = (d.x.hypot(d.y) / slack).ceil().clamp(1., 400.);
        let path: Vec<P> = (0..=steps as usize).map(|n| from + p(d.x * n as f32 / steps, d.y * n as f32 / steps)).collect();
        self.board.items.retain(|i| !(i.bounds().is_some_and(|b| b.meets(&reach)) && path.iter().any(|q| i.hit(*q, slack))));
        self.forget();
    }

    fn undo(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.shell.editable() && self.board.step(forward) {
            self.forget();
            self.changed(cx);
        }
    }

    fn down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.commit(cx);
        window.focus(&self.focus, cx);
        self.said = None;
        if e.button == MouseButton::Middle || self.space {
            self.act = Some(Act::Pan(e.position));
            return;
        }
        let (q, slack) = (self.at(e.position), self.slack());
        cx.notify();
        if self.tool == Tool::Erase && self.shell.editable() {
            self.board.mark();
            if let Some(id) = self.board.pick(q, slack).map(|i| i.id.clone()) {
                self.board.items.retain(|i| i.id != id);
                self.forget();
            }
            self.act = Some(Act::Erase(q, false));
            return;
        }
        if self.tool != Tool::Select && self.shell.editable() {
            if self.board.items.len() >= board::MAX_ITEMS {
                self.said = Some(crate::tf!("A board can hold {n} items", n = board::MAX_ITEMS));
                return;
            }
            self.board.mark();
            let shape = match self.tool {
                Tool::Pen => Shape::Pen(vec![q]),
                Tool::Arrow => Shape::Arrow(q, q),
                Tool::Area(k) => Shape::Area(k, Rect::of(q, q)),
                Tool::Select | Tool::Erase => return,
            };
            let mut new = Item::new(self.board.fresh_id(), shape, &self.color);
            if self.tool == Tool::Area(Kind::Note) && self.color == "ink" {
                new.color = "yellow".into();
            }
            self.picked.clear();
            self.board.items.push(new);
            self.act = Some(Act::Draw(q));
            return;
        }
        if self.shell.editable() && let Some(i) = self.single() {
            match &i.shape {
                Shape::Area(_, r) => {
                    let c = r.corners();
                    if let Some(n) = c.iter().position(|c| (c.x - q.x).abs() < slack * 1.6 && (c.y - q.y).abs() < slack * 1.6) {
                        let still = c[(n + 2) % 4];
                        self.board.mark();
                        self.act = Some(Act::Corner(still));
                        return;
                    }
                }
                Shape::Arrow(a, b) => {
                    if let Some(end) = [(*a, false), (*b, true)].into_iter().find(|(c, _)| board::near(q, *c, *c) < slack * 1.6) {
                        self.board.mark();
                        self.act = Some(Act::End(end.1));
                        return;
                    }
                }
                _ => {}
            }
        }
        let hit = self.board.pick(q, slack).map(|i| i.id.clone());
        match hit {
            Some(id) if e.click_count == 2 => self.start_text(id, window, cx),
            Some(id) => {
                if e.modifiers.shift {
                    if !self.picked.remove(&id) {
                        self.picked.insert(id);
                    }
                } else if !self.picked.contains(&id) {
                    self.picked = HashSet::from([id]);
                }
                if self.shell.editable() {
                    self.board.mark();
                    self.act = Some(Act::Move(q));
                }
            }
            None => {
                let kept = if e.modifiers.shift { self.picked.clone() } else { HashSet::new() };
                self.picked = kept.clone();
                self.act = Some(Act::Marquee(q, q, kept));
            }
        }
    }

    fn moved(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.act.is_none() {
            return;
        }
        if e.pressed_button.is_none() {
            self.up(window, cx);
            return;
        }
        let q = self.at(e.position);
        let near = 1. / self.zoom;
        let shift = e.modifiers.shift;
        match self.act.as_mut() {
            Some(Act::Pan(last)) => {
                let d = e.position - *last;
                *last = e.position;
                self.pan = self.pan - p(f32::from(d.x) / self.zoom, f32::from(d.y) / self.zoom);
            }
            Some(Act::Move(last)) => {
                let d = q - *last;
                *last = q;
                self.picked_items().for_each(|i| i.shift(d));
            }
            Some(Act::Marquee(from, to, kept)) => {
                *to = q;
                let r = Rect::of(*from, q);
                self.picked = kept.clone();
                self.picked.extend(self.board.items.iter().filter(|i| i.bounds().is_some_and(|b| b.meets(&r))).map(|i| i.id.clone()));
            }
            Some(Act::Draw(from)) => {
                let from = *from;
                if let Some(i) = self.board.items.last_mut() {
                    match &mut i.shape {
                        Shape::Pen(pts) => {
                            if pts.last().is_none_or(|l| board::near(q, *l, *l) >= near) && pts.len() < 20_000 {
                                pts.push(q);
                            }
                        }
                        Shape::Arrow(_, to) => *to = q,
                        Shape::Area(_, r) => *r = Rect::of(from, if shift { square(from, q) } else { q }),
                        Shape::Unknown => {}
                    }
                }
            }
            Some(Act::Erase(last, moving)) => {
                // A shaky click must not reach the item underneath.
                if !*moving && board::near(q, *last, *last) < 4. * near {
                    return;
                }
                let from = std::mem::replace(last, q);
                *moving = true;
                self.rub(from, q);
            }
            Some(Act::Corner(still)) => {
                let r = Rect::of(*still, if shift { square(*still, q) } else { q });
                self.picked_items().for_each(|i| {
                    if let Shape::Area(_, x) = &mut i.shape {
                        *x = Rect { w: r.w.max(12.), h: r.h.max(12.), ..r };
                    }
                });
            }
            Some(Act::End(head)) => {
                let head = *head;
                self.picked_items().for_each(|i| {
                    if let Shape::Arrow(a, b) = &mut i.shape {
                        if head { *b = q } else { *a = q }
                    }
                });
            }
            None => {}
        }
        cx.notify();
    }

    fn up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(act) = self.act.take() else { return };
        cx.notify();
        match act {
            Act::Pan(_) | Act::Marquee(..) => {}
            Act::Move(_) | Act::Corner(..) | Act::End(_) | Act::Erase(..) => {
                if self.board.unmark() {
                    self.changed(cx);
                }
            }
            Act::Draw(from) => {
                let zoom = self.zoom;
                let Some(i) = self.board.items.last_mut() else { return };
                let id = i.id.clone();
                let mut write = false;
                match &mut i.shape {
                    Shape::Pen(pts) => {
                        *pts = board::simplify(pts, 0.6 / zoom);
                        pts.truncate(board::MAX_POINTS);
                        self.changed(cx);
                        return;
                    }
                    Shape::Arrow(a, b) if board::near(*a, *b, *b) < 6. / zoom => {
                        // A stray click is not an arrow.
                        self.board.items.pop();
                        self.board.unmark();
                        return;
                    }
                    Shape::Area(k, r) => {
                        if r.w < 8. / zoom || r.h < 8. / zoom {
                            let (w, h) = board::default_size(*k);
                            *r = Rect { x: from.x, y: from.y, w, h };
                        }
                        write = matches!(k, Kind::Text | Kind::Note);
                    }
                    _ => {}
                }
                self.picked = HashSet::from([id.clone()]);
                self.tool = Tool::Select;
                self.changed(cx);
                if write {
                    self.start_text(id, window, cx);
                }
            }
        }
    }

    fn wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let d = e.delta.pixel_delta(px(24.));
        if e.modifiers.secondary(cx) || e.modifiers.control {
            self.zoom_at((f32::from(d.y) * 0.004).exp(), e.position, cx);
        } else {
            let (mut x, mut y) = (f32::from(d.x), f32::from(d.y));
            if e.modifiers.shift && x == 0. {
                std::mem::swap(&mut x, &mut y);
            }
            self.pan = self.pan - p(x / self.zoom, y / self.zoom);
            cx.notify();
        }
        cx.stop_propagation();
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Keys belong to the words being typed.
        if self.editing.is_some() {
            return;
        }
        if !self.focus.is_focused(window) {
            return;
        }
        let m = e.keystroke.modifiers;
        let cmd = m.secondary(cx);
        let mid = self.area.get().center();
        let nudge = if m.shift { 10. } else { 1. };
        match e.keystroke.key.as_str() {
            "z" if cmd => self.undo(m.shift, cx),
            "y" if cmd => self.undo(true, cx),
            "a" if cmd => self.pick_all(cx),
            "d" if cmd => self.twin(cx),
            "s" if cmd => file::save(self, false, cx),
            "=" | "+" if cmd => self.zoom_at(1.25, mid, cx),
            "-" if cmd => self.zoom_at(0.8, mid, cx),
            "0" if cmd => self.zoom_at(1. / self.zoom, mid, cx),
            _ if cmd => return,
            "backspace" | "delete" => self.erase(cx),
            "escape" => {
                self.tool = Tool::Select;
                self.picked.clear();
            }
            "enter" => {
                if let Some(id) = self.single().map(|i| i.id.clone()) {
                    self.start_text(id, window, cx);
                }
            }
            "space" => self.space = true,
            k @ ("left" | "right" | "up" | "down") => {
                if self.picked.is_empty() || !self.shell.editable() {
                    return;
                }
                let d = match k { "left" => p(-nudge, 0.), "right" => p(nudge, 0.), "up" => p(0., -nudge), _ => p(0., nudge) };
                self.board.mark();
                self.picked_items().for_each(|i| i.shift(d));
                self.changed(cx);
            }
            k => match TOOLS.iter().find(|t| t.3 == k) {
                Some(t) => self.tool = t.0,
                None => return,
            },
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn pick_all(&mut self, cx: &mut Context<Self>) {
        self.picked = self.board.items.iter().filter(|i| i.shape != Shape::Unknown).map(|i| i.id.clone()).collect();
        cx.notify();
    }

    fn paint_with(&mut self, name: &str, cx: &mut Context<Self>) {
        self.color = name.into();
        if !self.picked.is_empty() && self.shell.editable() {
            self.board.mark();
            self.picked_items().for_each(|i| i.color = name.into());
            if self.board.unmark() {
                self.changed(cx);
            }
        }
    }

    fn fill_picked(&mut self, cx: &mut Context<Self>) {
        let on = !self.single().is_some_and(|i| i.fill);
        self.board.mark();
        self.picked_items().for_each(|i| {
            if matches!(i.shape, Shape::Area(Kind::Box | Kind::Ellipse, _)) {
                i.fill = on;
            }
        });
        if self.board.unmark() {
            self.changed(cx);
        }
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        let svg = self.board.svg(None);
        let stem = self.title().replace(['/', '\\', ':'], "-");
        let dir = self.shell.path.parent().map(PathBuf::from).unwrap_or_default();
        let ask = cx.prompt_for_new_path(&dir, Some(&format!("{stem}.svg")));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = ask.await else { return };
            // The save dialog already asked about replacing a file.
            let done = cx.background_executor().spawn(async move { file::write_atomic(&path, svg.as_bytes(), None).map(|_| path) }).await;
            let _ = this.update(cx, |this, cx| {
                this.said = Some(match done {
                    Ok(p) => crate::tf!("Saved {file}", file = p.file_name().unwrap_or_default().to_string_lossy()),
                    Err(file::SaveError::Io(e)) => crate::tf!("Could not save: {error}", error = e),
                    Err(_) => return,
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn dock(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let dark = t.is_dark();
        let dot = |name: &str, s: f32| div().size(px(s)).rounded_full().bg(gpui::rgb(board::rgb(name, dark)));
        let open = self.menu == Some("bd-color");
        let colors = open.then(|| {
            COLORS.iter().map(|(name, ..)| {
                div()
                    .id(*name)
                    .size(px(26.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(self.color == *name, |d| d.bg(t.selected))
                    .hover(|s| s.bg(t.hover))
                    .child(dot(name, 13.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.paint_with(name, cx);
                        cx.notify();
                    }))
            })
            .collect::<Vec<_>>()
        });
        div()
            .absolute()
            .bottom(px(12.))
            .left_0()
            .right_0()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .children(colors.map(|c| {
                div().occlude().p(px(4.)).flex().rounded(px(12.)).bg(t.menu).children(c).on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    cx.notify();
                }))
            }))
            .child(
                div()
                    .id("bd-dock")
                    .occlude()
                    .p(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(1.))
                    .rounded(px(12.))
                    .bg(t.menu)
                    .children(TOOLS.iter().map(|(k, ic, name, key)| {
                        tool(*ic, ic, self.tool == *k, cx).tooltip(tip(format!("{}  {}", tr(name), key.to_uppercase()))).on_click(cx.listener(move |this, _, window, cx| {
                            this.commit(cx);
                            this.tool = *k;
                            window.focus(&this.focus, cx);
                            cx.notify();
                        }))
                    }))
                    .child(
                        div()
                            .id("bd-dot")
                            .size(px(26.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .cursor_pointer()
                            .when(open, |d| d.bg(t.selected))
                            .hover(|s| s.bg(t.hover))
                            .tooltip(tip(tr("Color")))
                            .child(dot(&self.color, 13.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.menu = if this.menu == Some("bd-color") { None } else { Some("bd-color") };
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    fn tools(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.shell.state != file::State::Ready {
            return vec![];
        }
        let open = self.menu == Some("bd-more");
        let some = !self.picked.is_empty();
        let items = open.then(|| {
            let mut v = vec![];
            let mut add = |id: &'static str, label: String, on: bool, cx: &mut Context<Self>, f: fn(&mut Self, &mut Context<Self>)| {
                v.push(item(id, label, on, cx, move |this: &mut Self, window, cx| {
                    this.menu = None;
                    window.focus(&this.focus, cx);
                    f(this, cx);
                    cx.notify();
                }))
            };
            add("b-fit", tr("Show everything"), false, cx, |t, _| t.fit());
            add("b-one", tr("Actual size"), false, cx, |t, cx| t.zoom_at(1. / t.zoom, t.area.get().center(), cx));
            if some {
                add("b-dup", tr("Duplicate"), false, cx, |t, cx| t.twin(cx));
                add("b-fill", tr("Fill"), self.single().is_some_and(|i| i.fill), cx, |t, cx| t.fill_picked(cx));
                add("b-del", tr("Delete"), false, cx, |t, cx| t.erase(cx));
            }
            add("b-redo", tr("Redo"), false, cx, |t, cx| t.undo(true, cx));
            add("b-svg", tr("Export as SVG"), false, cx, |t, cx| t.export(cx));
            v
        });
        let bin = (some && self.shell.editable()).then(|| {
            tool("bd-del", "trash", false, cx)
                .tooltip(tip(tr("Delete")))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.commit(cx);
                    this.erase(cx);
                    window.focus(&this.focus, cx);
                }))
                .into_any_element()
        });
        bin.into_iter().chain([
            tool("bd-undo", "st-undo", false, cx).tooltip(tip(tr("Undo"))).on_click(cx.listener(|this, _, _, cx| this.undo(false, cx))).into_any_element(),
            div()
                .relative()
                .child(tool("bd-more", "more", open, cx).on_click(cx.listener(|this, _, _, cx| {
                    this.commit(cx);
                    this.menu = if this.menu == Some("bd-more") { None } else { Some("bd-more") };
                    cx.notify();
                })))
                .children(items.map(|i| popup("bd-menu", i, |this: &mut Self| this.menu = None, cx)))
                .into_any_element(),
        ])
        .collect()
    }

    fn draw(&self, area: Bounds<Pixels>, t: &Theme, window: &mut Window, cx: &mut gpui::App) {
        let (z, dark) = (self.zoom, t.is_dark());
        let to = |q: P| area.origin + point(px((q.x - self.pan.x) * z), px((q.y - self.pan.y) * z));
        let rect = |r: Rect| Bounds::new(to(p(r.x, r.y)), size(px(r.w * z), px(r.h * z)));
        let (w, h) = (f32::from(area.size.width), f32::from(area.size.height));
        let view = Rect { x: self.pan.x, y: self.pan.y, w: w / z, h: h / z };
        // A quiet grid of dots, sparser when far away.
        let mut gap = 24.;
        while gap * z < 18. {
            gap *= 2.;
        }
        let mut dots = t.line_strong;
        dots.a *= 0.75;
        let (mut y, x0) = ((view.y / gap).ceil() * gap, (view.x / gap).ceil() * gap);
        while y < view.y + view.h {
            let mut x = x0;
            while x < view.x + view.w {
                window.paint_quad(fill(Bounds::new(to(p(x, y)), size(px(1.5), px(1.5))), dots));
                x += gap;
            }
            y += gap;
        }
        let stroke = |pts: &[P], closed: bool, wide: f32, c: Hsla, window: &mut Window| {
            let mut b = PathBuilder::stroke(px(wide));
            for (i, q) in pts.iter().enumerate() {
                if i == 0 { b.move_to(to(*q)) } else { b.line_to(to(*q)) }
            }
            if closed {
                b.close();
            }
            if let Ok(path) = b.build() {
                window.paint_path(path, c);
            }
        };
        let font = window.text_style().font();
        let words = |text: &str, r: Rect, middle: bool, c: Hsla, window: &mut Window, cx: &mut gpui::App| {
            if text.is_empty() || FONT * z < 3. {
                return;
            }
            let s: SharedString = text.chars().take(4_000).collect::<String>().into();
            let run = TextRun { len: s.len(), font: font.clone(), color: c, background_color: None, underline: None, strikethrough: None };
            let Ok(lines) = window.text_system().shape_text(s, px(FONT * z), &[run], Some(px((r.w * z).max(8.))), None) else { return };
            let line = px(LINE * z);
            let tall: Pixels = lines.iter().map(|l| l.size(line).height).sum();
            let b = rect(r);
            let mut y = if middle { b.origin.y + ((b.size.height - tall) / 2.).max(px(0.)) } else { b.origin.y };
            let align = if middle { TextAlign::Center } else { TextAlign::Left };
            for l in &lines {
                let _ = l.paint(point(b.origin.x, y), line, align, Some(Bounds::new(b.origin, b.size)), window, cx);
                y += l.size(line).height;
            }
        };
        for i in &self.board.items {
            let Some(b) = i.bounds() else { continue };
            if !b.grow(40.).meets(&view) {
                continue;
            }
            let c: Hsla = gpui::rgb(board::rgb(&i.color, dark)).into();
            let mut wash = c;
            wash.a = if dark { 0.24 } else { 0.18 };
            let show = self.editing.as_deref() != Some(i.id.as_str());
            let text = if show { i.text.as_str() } else { "" };
            let wide = (2. * z).clamp(1., 6.);
            match &i.shape {
                Shape::Area(Kind::Box, r) => {
                    let round = px((8. * z).min(r.w.min(r.h) * z / 2.));
                    if i.fill {
                        window.paint_quad(fill(rect(*r), wash).corner_radii(round));
                    }
                    window.paint_quad(gpui::outline(rect(*r), c, gpui::BorderStyle::Solid).corner_radii(round).border_widths(px(wide)));
                    words(text, Rect { x: r.x + 8., w: r.w - 16., ..*r }, true, c, window, cx);
                }
                Shape::Area(Kind::Note, r) => {
                    window.paint_quad(fill(rect(*r), wash).corner_radii(px(6. * z)));
                    words(text, Rect { x: r.x + 10., y: r.y + 8., w: r.w - 20., h: r.h - 16. }, false, t.text, window, cx);
                }
                Shape::Area(Kind::Text, r) => words(text, *r, false, c, window, cx),
                Shape::Area(Kind::Ellipse, r) => {
                    let m = r.center();
                    let ring: Vec<P> = (0..64)
                        .map(|n| {
                            let a = n as f32 / 64. * std::f32::consts::TAU;
                            p(m.x + a.cos() * r.w / 2., m.y + a.sin() * r.h / 2.)
                        })
                        .collect();
                    if i.fill {
                        let mut b = PathBuilder::fill();
                        ring.iter().enumerate().for_each(|(n, q)| if n == 0 { b.move_to(to(*q)) } else { b.line_to(to(*q)) });
                        b.close();
                        if let Ok(path) = b.build() {
                            window.paint_path(path, wash);
                        }
                    }
                    stroke(&ring, true, wide, c, window);
                    words(text, Rect { x: r.x + 8., w: r.w - 16., ..*r }, true, c, window, cx);
                }
                Shape::Arrow(a, b) => {
                    let [l, r] = board::barbs(*a, *b, 12.);
                    stroke(&[*a, *b], false, wide, c, window);
                    stroke(&[l, *b, r], false, wide, c, window);
                    let (r, beside) = board::beside(*a, *b);
                    words(text, r, !beside, c, window, cx);
                }
                Shape::Pen(pts) if pts.len() == 1 => {
                    let o = to(pts[0]);
                    window.paint_quad(fill(Bounds::new(o - point(px(wide), px(wide)), size(px(wide * 2.), px(wide * 2.))), c).corner_radii(px(wide)));
                }
                Shape::Pen(pts) => stroke(pts, false, wide, c, window),
                Shape::Unknown => {}
            }
        }
        // What is picked, over everything else.
        let grip = |q: P, window: &mut Window| {
            let o = to(q);
            window.paint_quad(fill(Bounds::new(o - point(px(4.), px(4.)), size(px(8.), px(8.))), t.canvas).corner_radii(px(3.)).border_widths(px(1.5)).border_color(t.accent));
        };
        if self.editing.is_none() {
            let one = self.picked.len() == 1;
            for i in self.board.items.iter().filter(|i| self.picked.contains(&i.id)) {
                match &i.shape {
                    Shape::Arrow(a, b) if one => [*a, *b].into_iter().for_each(|q| grip(q, window)),
                    _ => {
                        let Some(b) = i.bounds() else { continue };
                        window.paint_quad(gpui::outline(rect(b.grow(3. / z)), t.accent, gpui::BorderStyle::Solid).corner_radii(px(3.)));
                        if one && matches!(i.shape, Shape::Area(..)) {
                            b.corners().into_iter().for_each(|q| grip(q, window));
                        }
                    }
                }
            }
        }
        if let Some(Act::Marquee(a, b, _)) = &self.act {
            window.paint_quad(fill(rect(Rect::of(*a, *b)), t.selection).corner_radii(px(2.)));
        }
    }
}

/// The far corner of a square from `a` toward `b`.
fn square(a: P, b: P) -> P {
    let s = (b.x - a.x).abs().max((b.y - a.y).abs());
    p(a.x + s.copysign(b.x - a.x), a.y + s.copysign(b.y - a.y))
}

impl gpui::Render for BoardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        if self.editing.is_some() && !self.input.focus_handle(cx).is_focused(window) {
            cx.defer_in(window, |this, window, cx| {
                if !this.input.focus_handle(cx).is_focused(window) {
                    this.commit(cx);
                }
            });
        }
        if self.naming && !self.name.focus_handle(cx).is_focused(window) {
            cx.defer_in(window, |this, window, cx| {
                if !this.name.focus_handle(cx).is_focused(window) {
                    this.rename(cx);
                }
            });
        }
        let tools = self.tools(cx);
        let entity = cx.entity();
        let measured = entity.clone();
        let editor = self.editing.as_ref().and_then(|id| self.board.items.iter().find(|i| i.id == *id)).and_then(|i| {
            let r = match &i.shape {
                Shape::Arrow(a, b) => Rect { x: (a.x + b.x) / 2. - 80., y: (a.y + b.y) / 2. - 14., w: 160., h: 28. },
                _ => i.bounds()?,
            };
            let a = self.area.get().size;
            let w = (r.w * self.zoom).clamp(140., f32::from(a.width).max(160.) - 20.);
            let x = ((r.x - self.pan.x) * self.zoom).clamp(6., (f32::from(a.width) - w - 6.).max(6.));
            let y = ((r.y - self.pan.y) * self.zoom).clamp(6., (f32::from(a.height) - 60.).max(6.));
            Some(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(w))
                    .p(px(8.))
                    .rounded(px(8.))
                    .bg(t.menu)
                    .occlude()
                    .capture_action(cx.listener(|this, _: &Submit, window, cx| {
                        cx.stop_propagation();
                        this.commit(cx);
                        window.focus(&this.focus, cx);
                    }))
                    .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                        if e.keystroke.key == "escape" {
                            this.commit(cx);
                            window.focus(&this.focus, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(self.input.clone()),
            )
        });
        let blank = self.board.items.is_empty() && self.tool == Tool::Select;
        let cursor = if self.space || matches!(self.act, Some(Act::Pan(_))) { CursorStyle::OpenHand } else if self.tool == Tool::Select { CursorStyle::Arrow } else { CursorStyle::Crosshair };
        let body = div()
            .id("board")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .cursor(cursor)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_key_up(cx.listener(|this, e: &gpui::KeyUpEvent, _, cx| {
                if e.keystroke.key == "space" {
                    this.space = false;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| this.pick_all(cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::down))
            .on_mouse_move(cx.listener(Self::moved))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, window, cx| this.up(window, cx)))
            .on_mouse_up(MouseButton::Middle, cx.listener(|this, _: &MouseUpEvent, window, cx| this.up(window, cx)))
            .on_scroll(cx.listener(Self::wheel))
            .on_pinch(cx.listener(|this, e: &PinchEvent, _, cx| this.zoom_at(1. + e.delta, e.position, cx)))
            .child(
                canvas(
                    move |b, _, cx| {
                        measured.update(cx, |v, _| {
                            v.area.set(b);
                            if !v.placed && v.shell.state == file::State::Ready {
                                v.fit();
                            }
                        })
                    },
                    move |b, _, window, cx| {
                        let t = *Theme::get(cx);
                        entity.clone().update(cx, |v, cx| v.draw(b, &t, window, cx));
                    },
                )
                .size_full(),
            )
            .when(blank, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .pb(px(52.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(4.))
                        .px(px(28.))
                        .text_center()
                        .child(div().text_size(px(13.)).text_color(t.text).child(tr("An empty board")))
                        .child(div().text_size(px(12.)).text_color(t.muted).child(tr("Draw here, or ask Vouy to sketch something in this file"))),
                )
            })
            .children(editor)
            .children(self.said.clone().map(|s| div().absolute().top(px(8.)).left_0().right_0().flex().justify_center().child(div().px(px(10.)).py(px(5.)).rounded(px(9.)).bg(t.menu).text_size(px(12.)).text_color(t.text).child(s))))
            .when(self.shell.editable(), |d| d.child(self.dock(cx)))
            .into_any_element();
        ui::frame(self, tools, body, cx)
    }
}
