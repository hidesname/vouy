//! The whiteboard file: a small JSON document the person and the agent both
//! draw on. The format is described in docs/whiteboard.md.
//!
//! Anything in the file this version does not understand is kept and written
//! back, so a drawing never loses what someone else put there.

use serde_json::{Map, Value, json};

pub const ABOUT: &str = "Vouy whiteboard. title is its name. Edit items and the open board updates. kind is box, ellipse, text, note (all x, y, w, h, text), arrow (from, to, text) or pen (points). Units are pixels, y goes down, later items are on top. color is ink, red, orange, yellow, green, blue, purple or #rrggbb. Set fill to true to fill a box or ellipse.";
pub const MAX_ITEMS: usize = 5_000;
pub const MAX_POINTS: usize = 2_000;
const UNDO: usize = 200;
const UNDO_BYTES: usize = 32 << 20;

pub const COLORS: [(&str, u32, u32); 7] = [
    // name, on light, on dark
    ("ink", 0x1c1c1e, 0xededed),
    ("red", 0xd43d3d, 0xf2716b),
    ("orange", 0xc8641b, 0xf09a4f),
    ("yellow", 0xb38600, 0xe8c04a),
    ("green", 0x23834b, 0x56bd7f),
    ("blue", 0x2a6fd6, 0x6aa5f5),
    ("purple", 0x7c4fd0, 0xa98bf0),
];

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct P {
    pub x: f32,
    pub y: f32,
}

pub fn p(x: f32, y: f32) -> P {
    P { x, y }
}

impl std::ops::Add for P {
    type Output = P;
    fn add(self, o: P) -> P {
        p(self.x + o.x, self.y + o.y)
    }
}
impl std::ops::Sub for P {
    type Output = P;
    fn sub(self, o: P) -> P {
        p(self.x - o.x, self.y - o.y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn of(a: P, b: P) -> Self {
        Self { x: a.x.min(b.x), y: a.y.min(b.y), w: (a.x - b.x).abs(), h: (a.y - b.y).abs() }
    }
    pub fn grow(self, by: f32) -> Self {
        Self { x: self.x - by, y: self.y - by, w: self.w + by * 2., h: self.h + by * 2. }
    }
    pub fn has(&self, q: P) -> bool {
        q.x >= self.x && q.y >= self.y && q.x <= self.x + self.w && q.y <= self.y + self.h
    }
    pub fn meets(&self, o: &Rect) -> bool {
        self.x <= o.x + o.w && o.x <= self.x + self.w && self.y <= o.y + o.h && o.y <= self.y + self.h
    }
    pub fn join(self, o: Rect) -> Rect {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Rect { x, y, w: (self.x + self.w).max(o.x + o.w) - x, h: (self.y + self.h).max(o.y + o.h) - y }
    }
    pub fn center(&self) -> P {
        p(self.x + self.w / 2., self.y + self.h / 2.)
    }
    /// Top left, top right, bottom right, bottom left.
    pub fn corners(&self) -> [P; 4] {
        [p(self.x, self.y), p(self.x + self.w, self.y), p(self.x + self.w, self.y + self.h), p(self.x, self.y + self.h)]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Box,
    Ellipse,
    Text,
    Note,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Area(Kind, Rect),
    Arrow(P, P),
    Pen(Vec<P>),
    /// Something this version can't draw. It is saved back untouched.
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub shape: Shape,
    pub text: String,
    pub color: String,
    pub fill: bool,
    /// Fields this version does not know.
    rest: Map<String, Value>,
}

fn num(v: f32) -> Value {
    let r = (v as f64 * 10.).round() / 10.;
    if r.fract() == 0. { json!(r as i64) } else { json!(r) }
}

fn pair(q: P) -> Value {
    json!([num(q.x), num(q.y)])
}

fn read_num(v: &Value) -> Option<f32> {
    v.as_f64().map(|n| n as f32).filter(|n| n.is_finite() && n.abs() < 1e7)
}

fn read_pair(v: &Value) -> Option<P> {
    let a = v.as_array().filter(|a| a.len() >= 2)?;
    Some(p(read_num(&a[0])?, read_num(&a[1])?))
}

impl Item {
    pub fn new(id: String, shape: Shape, color: &str) -> Self {
        Self { id, shape, text: String::new(), color: color.into(), fill: false, rest: Map::new() }
    }

    pub fn read(v: &Value) -> Item {
        let whole = |v: &Value| Item { id: v["id"].as_str().unwrap_or_default().into(), shape: Shape::Unknown, text: String::new(), color: String::new(), fill: false, rest: v.as_object().cloned().unwrap_or_else(|| Map::from_iter([(String::new(), v.clone())])) };
        let shape = match v["kind"].as_str().unwrap_or_default() {
            "arrow" => read_pair(&v["from"]).zip(read_pair(&v["to"])).map(|(a, b)| Shape::Arrow(a, b)),
            "pen" => v["points"].as_array().filter(|a| a.len() <= 100_000).and_then(|a| a.iter().map(read_pair).collect::<Option<Vec<_>>>()).filter(|a| !a.is_empty()).map(Shape::Pen),
            k => {
                let kind = match k {
                    "box" => Some(Kind::Box),
                    "ellipse" => Some(Kind::Ellipse),
                    "text" => Some(Kind::Text),
                    "note" => Some(Kind::Note),
                    _ => None,
                };
                kind.zip(read_num(&v["x"]).zip(read_num(&v["y"]))).map(|(k, (x, y))| {
                    let (w, h) = default_size(k);
                    let side = |key: &str, d: f32| read_num(&v[key]).filter(|n| *n > 0.).unwrap_or(d);
                    Shape::Area(k, Rect { x, y, w: side("w", w), h: side("h", h) })
                })
            }
        };
        let (Some(shape), Some(o)) = (shape, v.as_object()) else { return whole(v) };
        // A known field with the wrong type is left alone too.
        let bad = |k: &str, ok: fn(&Value) -> bool| o.get(k).is_some_and(|v| !ok(v));
        if bad("text", Value::is_string) || bad("color", Value::is_string) || bad("fill", Value::is_boolean) || bad("id", Value::is_string) {
            return whole(v);
        }
        let known: &[&str] = match shape {
            Shape::Arrow(..) => &["id", "kind", "from", "to", "text", "color", "fill"],
            Shape::Pen(..) => &["id", "kind", "points", "text", "color", "fill"],
            _ => &["id", "kind", "x", "y", "w", "h", "text", "color", "fill"],
        };
        Item {
            id: v["id"].as_str().unwrap_or_default().into(),
            shape,
            text: v["text"].as_str().unwrap_or_default().into(),
            color: v["color"].as_str().unwrap_or("ink").into(),
            fill: v["fill"].as_bool().unwrap_or(false),
            rest: o.iter().filter(|(k, _)| !known.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect(),
        }
    }

    /// One line of JSON with its fields in a set order, so a diff shows
    /// exactly the item that changed.
    fn write(&self) -> String {
        if self.shape == Shape::Unknown {
            return self.rest.get("").cloned().unwrap_or_else(|| Value::Object(self.rest.clone())).to_string();
        }
        let mut out: Vec<(String, Value)> = vec![("id".into(), json!(self.id))];
        let mut add = |k: &str, v: Value| out.push((k.into(), v));
        match &self.shape {
            Shape::Area(k, r) => {
                add("kind", json!(match k { Kind::Box => "box", Kind::Ellipse => "ellipse", Kind::Text => "text", Kind::Note => "note" }));
                for (k, v) in [("x", r.x), ("y", r.y), ("w", r.w), ("h", r.h)] {
                    add(k, num(v));
                }
            }
            Shape::Arrow(a, b) => {
                add("kind", json!("arrow"));
                add("from", pair(*a));
                add("to", pair(*b));
            }
            Shape::Pen(points) => {
                add("kind", json!("pen"));
                add("points", points.iter().map(|q| pair(*q)).collect());
            }
            Shape::Unknown => {}
        }
        if !self.text.is_empty() {
            add("text", json!(self.text));
        }
        add("color", json!(self.color));
        if self.fill {
            add("fill", json!(true));
        }
        out.extend(self.rest.iter().map(|(k, v)| (k.clone(), v.clone())));
        let body: Vec<String> = out.into_iter().map(|(k, v)| format!("{}: {v}", json!(k))).collect();
        format!("{{ {} }}", body.join(", "))
    }

    /// The item as it is saved.
    pub fn value(&self) -> Value {
        serde_json::from_str(&self.write()).unwrap_or_default()
    }

    pub fn bounds(&self) -> Option<Rect> {
        match &self.shape {
            Shape::Area(_, r) => Some(*r),
            Shape::Arrow(a, b) => Some(Rect::of(*a, *b)),
            Shape::Pen(pts) => pts.iter().map(|q| Rect::of(*q, *q)).reduce(Rect::join),
            Shape::Unknown => None,
        }
    }

    pub fn shift(&mut self, d: P) {
        match &mut self.shape {
            Shape::Area(_, r) => (r.x, r.y) = (r.x + d.x, r.y + d.y),
            Shape::Arrow(a, b) => (*a, *b) = (*a + d, *b + d),
            Shape::Pen(pts) => pts.iter_mut().for_each(|q| *q = *q + d),
            Shape::Unknown => {}
        }
    }

    /// Whether a click at `q` lands on the item. `slack` is the reach of the
    /// pointer in board units. An empty box is picked by its edge or its text,
    /// so things inside it stay reachable.
    pub fn hit(&self, q: P, slack: f32) -> bool {
        match &self.shape {
            Shape::Area(kind, r) => {
                let solid = self.fill || !self.text.is_empty() || matches!(kind, Kind::Text | Kind::Note);
                if *kind == Kind::Ellipse {
                    let (rx, ry) = (r.w / 2., r.h / 2.);
                    let c = r.center();
                    let at = |rx: f32, ry: f32| rx > 0. && ry > 0. && ((q.x - c.x) / rx).powi(2) + ((q.y - c.y) / ry).powi(2) <= 1.;
                    return at(rx + slack, ry + slack) && (solid || !at(rx - slack, ry - slack));
                }
                let inner = r.grow(-slack);
                r.grow(slack).has(q) && (solid || inner.w <= 0. || inner.h <= 0. || !inner.has(q))
            }
            Shape::Arrow(a, b) => near(q, *a, *b) <= slack + 1.,
            Shape::Pen(pts) if pts.len() == 1 => near(q, pts[0], pts[0]) <= slack + 1.,
            Shape::Pen(pts) => self.bounds().is_some_and(|r| r.grow(slack + 1.).has(q)) && pts.windows(2).any(|w| near(q, w[0], w[1]) <= slack + 1.),
            Shape::Unknown => false,
        }
    }
}

pub fn default_size(k: Kind) -> (f32, f32) {
    match k {
        Kind::Note => (160., 120.),
        Kind::Text => (200., 28.),
        _ => (160., 90.),
    }
}

/// Distance from `q` to the line between `a` and `b`.
pub fn near(q: P, a: P, b: P) -> f32 {
    let (d, e) = (b - a, q - a);
    let len = d.x * d.x + d.y * d.y;
    let t = if len > 0. { ((e.x * d.x + e.y * d.y) / len).clamp(0., 1.) } else { 0. };
    (e.x - d.x * t).hypot(e.y - d.y * t)
}

/// Drops points a stroke does not need, staying within `slack` of the ink.
pub fn simplify(points: &[P], slack: f32) -> Vec<P> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut spans = vec![(0, points.len() - 1)];
    while let Some((a, b)) = spans.pop() {
        let far = (a + 1..b).map(|i| (near(points[i], points[a], points[b]), i)).max_by(|x, y| x.0.total_cmp(&y.0));
        if let Some((d, i)) = far
            && d > slack
        {
            keep[i] = true;
            spans.push((a, i));
            spans.push((i, b));
        }
    }
    points.iter().zip(keep).filter(|(_, k)| *k).map(|(q, _)| *q).collect()
}

#[derive(Default)]
pub struct Board {
    pub items: Vec<Item>,
    /// Its name, as the person sees it. Empty until someone names it.
    pub title: String,
    rest: Map<String, Value>,
    undo: Vec<Vec<Item>>,
    redo: Vec<Vec<Item>>,
}

impl Board {
    pub fn read(text: &str) -> Result<Board, String> {
        if text.trim().is_empty() {
            return Ok(Board::default());
        }
        let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let o = v.as_object().ok_or("The board must be a JSON object")?;
        let items = match o.get("items") {
            None => vec![],
            Some(Value::Array(a)) if a.len() <= MAX_ITEMS => a.iter().map(Item::read).collect(),
            Some(Value::Array(_)) => return Err(crate::tf!("A board can hold {n} items", n = MAX_ITEMS)),
            Some(_) => return Err("items must be a list".into()),
        };
        let title = o.get("title").and_then(Value::as_str).map(clean_title);
        let known = |k: &str| ["type", "version", "about", "items"].contains(&k) || (k == "title" && title.is_some());
        let mut board = Board { items, title: title.clone().unwrap_or_default(), rest: o.iter().filter(|(k, _)| !known(k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect(), ..Default::default() };
        if v["version"].as_u64().unwrap_or(1) > 1 {
            return Err("This board was made by a newer version of Vouy".into());
        }
        // Selecting works by id, so every item needs its own.
        let mut seen = std::collections::HashSet::new();
        for i in 0..board.items.len() {
            if board.items[i].shape != Shape::Unknown && (board.items[i].id.is_empty() || !seen.insert(board.items[i].id.clone())) {
                let id = board.fresh_id();
                seen.insert(id.clone());
                board.items[i].id = id;
            }
        }
        Ok(board)
    }

    pub fn write(items: &[Item], title: &str, rest: &Map<String, Value>) -> String {
        let mut out = String::from("{\n  \"type\": \"vouyboard\",\n  \"version\": 1,\n");
        if !title.is_empty() {
            out.push_str(&format!("  \"title\": {},\n", json!(title)));
        }
        out.push_str(&format!("  \"about\": {},\n", json!(ABOUT)));
        for (k, v) in rest {
            out.push_str(&format!("  {}: {v},\n", json!(k)));
        }
        out.push_str("  \"items\": [");
        for (i, item) in items.iter().enumerate() {
            out.push_str(if i == 0 { "\n    " } else { ",\n    " });
            out.push_str(&item.write());
        }
        out.push_str(if items.is_empty() { "]\n}\n" } else { "\n  ]\n}\n" });
        out
    }

    pub fn text(&self) -> String {
        Board::write(&self.items, &self.title, &self.rest)
    }

    /// Everything but the undo history, to write away from the UI thread.
    pub fn copy(&self) -> Board {
        Board { items: self.items.clone(), title: self.title.clone(), rest: self.rest.clone(), ..Default::default() }
    }

    /// Takes in what someone else saved, on top of the edits made here since
    /// `base`, the version both sides started from. What came in is one undo
    /// step. `typing` is an item whose words are being typed; it stays.
    /// Says whether the result still has to be saved, and which items here had
    /// to take another id.
    pub fn take(&mut self, base: &Board, theirs: Board, typing: Option<&str>) -> (bool, Vec<(String, String)>) {
        let (items, moved) = merge(&base.items, &self.items, &theirs.items, typing);
        if !same_items(&items, &self.items) {
            self.mark();
            self.items = items;
        }
        if self.title == base.title {
            self.title.clone_from(&theirs.title);
        }
        let left = !same_items(&self.items, &theirs.items) || self.title != theirs.title;
        self.rest = theirs.rest;
        (left, moved)
    }

    pub fn fresh_id(&self) -> String {
        let used: std::collections::HashSet<&str> = self.items.iter().map(|i| i.id.as_str()).collect();
        (self.items.len() + 1..).map(|n| format!("i{n}")).find(|id| !used.contains(id.as_str())).unwrap_or_default()
    }

    /// Call before a change, so undo can come back here.
    pub fn mark(&mut self) {
        self.undo.push(self.items.clone());
        let weight: usize = self.items.iter().map(|i| 160 + i.text.len() + if let Shape::Pen(p) = &i.shape { p.len() * 8 } else { 0 }).sum();
        let room = (UNDO_BYTES / weight.max(1)).clamp(5, UNDO);
        if self.undo.len() > room {
            self.undo.drain(..self.undo.len() - room);
        }
        self.redo.clear();
    }

    /// Forgets the last mark when nothing came of it. True when something did.
    pub fn unmark(&mut self) -> bool {
        let same = self.undo.last().is_some_and(|u| *u == self.items);
        if same {
            self.undo.pop();
        }
        !same
    }

    pub fn step(&mut self, forward: bool) -> bool {
        let (from, to) = if forward { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        let Some(items) = from.pop() else { return false };
        to.push(std::mem::replace(&mut self.items, items));
        true
    }

    /// The topmost item under a point.
    pub fn pick(&self, q: P, slack: f32) -> Option<&Item> {
        self.items.iter().rev().find(|i| i.hit(q, slack))
    }

    pub fn bounds(&self) -> Option<Rect> {
        self.items.iter().filter_map(Item::bounds).reduce(Rect::join)
    }

    /// `side` limits the longer edge, for a picture of the board.
    pub fn svg(&self, side: Option<f32>) -> String {
        let r = self.bounds().unwrap_or(Rect { x: 0., y: 0., w: 400., h: 300. }).grow(24.);
        let k = side.map_or(1., |s| (s / r.w.max(r.h)).min(1.));
        let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
        let mut out = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{} {} {} {}\" width=\"{}\" height=\"{}\" font-family=\"system-ui, sans-serif\" font-size=\"15\">\n", r.x, r.y, r.w, r.h, (r.w * k).max(1.), (r.h * k).max(1.));
        out.push_str(&format!("<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"#ffffff\"/>\n", r.x, r.y, r.w, r.h));
        for i in &self.items {
            let c = format!("#{:06x}", rgb(&i.color, false));
            let fill = if i.fill { format!("fill=\"{c}\" fill-opacity=\"0.18\"") } else { "fill=\"none\"".into() };
            let line = format!("stroke=\"{c}\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\"");
            let words = |out: &mut String, r: Rect, left: bool| {
                if i.text.is_empty() {
                    return;
                }
                let lines = wrap(&i.text, if left { r.w } else { r.w - 16. });
                let tall = lines.len() as f32 * LINE;
                let top = if left { r.y } else { r.y + (r.h - tall).max(0.) / 2. };
                let (x, anchor) = if left { (r.x, "start") } else { (r.x + r.w / 2., "middle") };
                for (n, l) in lines.iter().enumerate() {
                    out.push_str(&format!("<text x=\"{x}\" y=\"{}\" text-anchor=\"{anchor}\" fill=\"{c}\">{}</text>\n", top + n as f32 * LINE + 15., esc(l)));
                }
            };
            match &i.shape {
                Shape::Area(k, r) => {
                    let shape = match k {
                        Kind::Box => format!("<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"8\" {fill} {line}/>\n", r.x, r.y, r.w, r.h),
                        Kind::Note => format!("<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"6\" fill=\"{c}\" fill-opacity=\"0.18\"/>\n", r.x, r.y, r.w, r.h),
                        Kind::Ellipse => format!("<ellipse cx=\"{}\" cy=\"{}\" rx=\"{}\" ry=\"{}\" {fill} {line}/>\n", r.x + r.w / 2., r.y + r.h / 2., r.w / 2., r.h / 2.),
                        Kind::Text => String::new(),
                    };
                    out.push_str(&shape);
                    let inner = if *k == Kind::Note { Rect { x: r.x + 10., y: r.y + 8., w: r.w - 20., h: r.h - 16. } } else { *r };
                    words(&mut out, inner, matches!(k, Kind::Text | Kind::Note));
                }
                Shape::Arrow(a, b) => {
                    let [l, r] = barbs(*a, *b, 12.);
                    out.push_str(&format!("<path d=\"M{} {}L{} {}M{} {}L{} {}L{} {}\" fill=\"none\" {line}/>\n", a.x, a.y, b.x, b.y, l.x, l.y, b.x, b.y, r.x, r.y));
                    let (r, beside) = beside(*a, *b);
                    words(&mut out, r, beside);
                }
                Shape::Pen(pts) => {
                    let d: String = pts.iter().enumerate().map(|(n, q)| format!("{}{} {}", if n == 0 { "M" } else { "L" }, q.x, q.y)).collect();
                    let dot = if pts.len() == 1 { "h0.01" } else { "" };
                    out.push_str(&format!("<path d=\"{d}{dot}\" fill=\"none\" {line}/>\n"));
                }
                Shape::Unknown => {}
            }
        }
        out.push_str("</svg>\n");
        out
    }
}

/// One line, and short enough for a tab.
pub fn clean_title(s: &str) -> String {
    let flat = s.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    flat.chars().take(80).collect::<String>().trim().to_string()
}

/// Positions are rounded in the file, so items are compared as they are saved.
fn same(a: &Item, b: &Item) -> bool {
    a == b || a.write() == b.write()
}

fn same_items(a: &[Item], b: &[Item]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
}

fn key(i: &Item) -> String {
    if i.shape == Shape::Unknown { format!("?{}", i.write()) } else { i.id.clone() }
}

/// Joins two edits of the same board, item by item. When both sides changed an
/// item, `mine` wins: it is the one a person is looking at.
fn merge(base: &[Item], mine: &[Item], theirs: &[Item], typing: Option<&str>) -> (Vec<Item>, Vec<(String, String)>) {
    use std::collections::{HashMap, HashSet};
    let map = |list: &'_ [Item]| list.iter().enumerate().map(|(n, i)| (key(i), n)).collect::<HashMap<_, _>>();
    let (was, here) = (map(base), map(mine));
    let there: HashSet<String> = theirs.iter().map(key).collect();
    let (mut out, mut moved) = (vec![], vec![]);
    // New on both sides under the same id, but not the same thing.
    let mut again = HashSet::new();
    for t in theirs {
        let k = key(t);
        match (was.get(&k), here.get(&k)) {
            (Some(b), None) if same(&base[*b], t) => {}
            (Some(b), Some(m)) => out.push(if same(&base[*b], &mine[*m]) { t.clone() } else { mine[*m].clone() }),
            (None, Some(m)) => {
                if !same(&mine[*m], t) {
                    again.insert(k);
                }
                out.push(t.clone());
            }
            _ => out.push(t.clone()),
        }
    }
    let mut used: HashSet<String> = out.iter().chain(mine).map(|i| i.id.clone()).collect();
    for m in mine {
        let k = key(m);
        if again.contains(&k) {
            let id = (used.len() + 1..).map(|n| format!("i{n}")).find(|id| !used.contains(id)).unwrap_or_default();
            used.insert(id.clone());
            moved.push((k, id.clone()));
            out.push(Item { id, ..m.clone() });
        } else if !there.contains(&k) && (was.get(&k).is_none_or(|b| !same(&base[*b], m)) || typing == Some(m.id.as_str())) {
            out.push(m.clone());
        }
    }
    (out, moved)
}

pub const LINE: f32 = 20.;

/// Breaks text for the SVG, which can't wrap on its own. Widths are a guess
/// at an ordinary sans serif.
fn wrap(text: &str, width: f32) -> Vec<String> {
    let wide = |s: &str| s.chars().map(|c| if c.is_ascii() { 7.8 } else { 15. }).sum::<f32>();
    let mut out = vec![];
    for para in text.split('\n') {
        let mut line = String::new();
        for w in para.split(' ') {
            if !line.is_empty() && wide(&line) + 7.8 + wide(w) > width {
                out.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(w);
        }
        out.push(line);
    }
    out
}

/// Where an arrow's words go: above a flat one, to the right of a steep one.
/// The second value is true when they start at the left edge.
pub fn beside(a: P, b: P) -> (Rect, bool) {
    let m = p((a.x + b.x) / 2., (a.y + b.y) / 2.);
    if (b.y - a.y).abs() > (b.x - a.x).abs() {
        (Rect { x: m.x + 10., y: m.y - LINE / 2., w: 180., h: LINE }, true)
    } else {
        (Rect { x: m.x - 90., y: m.y - 26., w: 180., h: LINE }, false)
    }
}

/// The two ends of an arrow head at `b`.
pub fn barbs(a: P, b: P, size: f32) -> [P; 2] {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len = dx.hypot(dy).max(0.001);
    let s = size.min(len * 0.5);
    let (ux, uy) = (dx / len * s, dy / len * s);
    let (c, k) = (0.866, 0.5);
    [p(b.x - ux * c + uy * k, b.y - uy * c - ux * k), p(b.x - ux * c - uy * k, b.y - uy * c + ux * k)]
}

pub fn rgb(name: &str, dark: bool) -> u32 {
    if let Some(h) = name.strip_prefix('#').filter(|h| h.len() == 6)
        && let Ok(v) = u32::from_str_radix(h, 16)
    {
        return v;
    }
    let c = COLORS.iter().find(|c| c.0 == name).unwrap_or(&COLORS[0]);
    if dark { c.2 } else { c.1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(id: &str, k: Kind, x: f32, y: f32, w: f32, h: f32) -> Item {
        Item::new(id.into(), Shape::Area(k, Rect { x, y, w, h }), "blue")
    }

    fn text(b: &Board) -> String {
        b.text()
    }

    #[test]
    fn a_board_written_by_hand_reads_and_settles() {
        let b = Board::read(r#"{"items":[{"kind":"box","x":1,"y":2,"text":"hi"},{"id":"a","kind":"arrow","from":[0,0],"to":[10,5.25]},{"id":"a","kind":"pen","points":[[1,1],[2,2]]}]}"#).unwrap();
        assert_eq!(b.items[0].bounds().unwrap(), Rect { x: 1., y: 2., w: 160., h: 90. });
        assert!(b.items[0].id != b.items[1].id && b.items[1].id != b.items[2].id);
        let once = text(&b);
        assert_eq!(text(&Board::read(&once).unwrap()), once);
        assert!(once.contains("\"to\": [10,5.3]") || once.contains("\"to\": [10,5.2]"), "{once}");
        assert_eq!(once.lines().filter(|l| l.contains("\"kind\"")).count(), 3, "one item per line");
        assert!(Board::read("").unwrap().items.is_empty());
        assert!(Board::read("{\"items\": [").is_err());
        assert!(Board::read("{\"version\": 2}").is_err());
    }

    #[test]
    fn what_it_does_not_know_survives() {
        let src = r#"{"owner":"me","items":[{"id":"q","kind":"video","src":"a.mp4"},7,{"id":"b","kind":"box","x":0,"y":0,"w":5,"h":5,"link":"x"},{"id":"c","kind":"box","x":"left","y":0}]}"#;
        let b = Board::read(src).unwrap();
        let v: Value = serde_json::from_str(&text(&b)).unwrap();
        assert_eq!(v["owner"], "me");
        assert_eq!(v["items"][0]["src"], "a.mp4");
        assert_eq!(v["items"][1], 7);
        assert_eq!(v["items"][2]["link"], "x");
        assert_eq!(v["items"][3]["x"], "left");
    }

    #[test]
    fn picking_takes_the_top_item_and_sees_through_empty_boxes() {
        let b = Board { items: vec![area("under", Kind::Note, 0., 0., 100., 100.), area("frame", Kind::Box, 0., 0., 100., 100.), Item::new("line".into(), Shape::Arrow(p(0., 200.), p(100., 200.)), "ink")], ..Default::default() };
        let id = |x, y| b.pick(p(x, y), 4.).map(|i| i.id.as_str());
        assert_eq!(id(50., 50.), Some("under"));
        assert_eq!(id(2., 50.), Some("frame"));
        assert_eq!(id(50., 203.), Some("line"));
        assert_eq!(id(50., 210.), None);
        let e = area("e", Kind::Ellipse, 0., 0., 100., 50.);
        assert!(e.hit(p(50., 0.), 3.) && !e.hit(p(50., 25.), 3.) && !e.hit(p(2., 2.), 3.));
        let pen = Item::new("p".into(), Shape::Pen(vec![p(0., 0.), p(50., 50.), p(100., 0.)]), "ink");
        assert!(pen.hit(p(25., 26.), 3.) && !pen.hit(p(50., 10.), 3.));
    }

    #[test]
    fn undo_and_redo_walk_back_and_forth() {
        let mut b = Board::default();
        b.mark();
        b.items.push(area("a", Kind::Box, 0., 0., 5., 5.));
        b.mark();
        b.items[0].shift(p(3., 4.));
        assert!(b.step(false) && b.step(false) && !b.step(false));
        assert!(b.items.is_empty());
        assert!(b.step(true) && b.step(true) && !b.step(true));
        assert_eq!(b.items[0].bounds().unwrap().x, 3.);
        b.mark();
        assert!(!b.unmark());
        assert_eq!(b.undo.len(), 2);
    }

    #[test]
    fn strokes_lose_points_but_not_shape() {
        let pts: Vec<P> = (0..500).map(|i| p(i as f32, if i < 250 { i as f32 } else { 500. - i as f32 })).collect();
        let s = simplify(&pts, 0.5);
        assert!(s.len() <= 4 && s.contains(&p(250., 250.)));
    }

    #[test]
    fn svg_is_valid_and_escapes_text() {
        let mut note = area("n", Kind::Note, 0., 0., 100., 60.);
        note.text = "a < b & \"c\" and quite a few more words".into();
        let b = Board { items: vec![note, area("e", Kind::Ellipse, 5., 5., 10., 10.), Item::new("p".into(), Shape::Pen(vec![p(1., 1.)]), "#ff0000")], ..Default::default() };
        let svg = b.svg(None);
        assert!(b.svg(Some(50.)).contains("width=\"50\""));
        assert!(svg.contains("a &lt; b") && svg.contains("#ff0000") && svg.trim_end().ends_with("</svg>"));
        assert!(svg.find("rx=\"6\"").unwrap() < svg.find("<text").unwrap(), "the note sits under its words");
    }

    #[test]
    fn a_title_is_kept_and_older_files_have_none() {
        let b = Board::read("{\"title\":\"  Launch\\nplan \",\"items\":[]}").unwrap();
        assert_eq!(b.title, "Launch plan");
        assert_eq!(Board::read(&text(&b)).unwrap().title, "Launch plan");
        assert!(!text(&Board::read("{\"items\":[]}").unwrap()).contains("\"title\""));
        let odd = Board::read("{\"title\":7}").unwrap();
        assert!(odd.title.is_empty() && text(&odd).contains("\"title\": 7"));
    }

    #[test]
    fn both_sides_keep_their_edits_and_undo_still_works() {
        let start = r#"{"items":[{"id":"a","kind":"box","x":0,"y":0},{"id":"b","kind":"box","x":50.04,"y":0},{"id":"c","kind":"note","x":90,"y":0},{"id":"d","kind":"note","x":190,"y":0}]}"#;
        let base = Board::read(start).unwrap();
        let mut me = Board::read(start).unwrap();
        me.mark();
        me.items[0].shift(p(5., 5.));
        me.items.retain(|i| i.id != "c");
        me.items.push(Item::new("i5".into(), Shape::Pen(vec![p(1., 1.), p(9., 9.)]), "ink"));
        // The other side read the saved file, moved b, dropped d, and used the same new id.
        let mut them = Board::read(&base.text()).unwrap();
        them.items[1].shift(p(0., 7.));
        them.items.retain(|i| i.id != "d");
        them.items.push(area("i5", Kind::Box, 0., 300., 10., 10.));
        them.title = "Plan".into();
        let (left, moved) = me.take(&base, them, None);
        assert!(left && moved.len() == 1 && moved[0].0 == "i5");
        let ids: Vec<&str> = me.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids[..3], ["a", "b", "i5"]);
        assert_eq!(ids.len(), 4, "{ids:?}");
        assert!(matches!(me.items[3].shape, Shape::Pen(_)) && me.items[3].id != "i5");
        assert_eq!((me.items[0].bounds().unwrap().x, me.items[1].bounds().unwrap().y, me.title.as_str()), (5., 7., "Plan"));
        // First what came in goes, then the person's own edit.
        assert!(me.step(false) && me.items.len() == 4 && me.items[0].bounds().unwrap().x == 5.);
        assert!(me.step(false) && me.items.len() == 4 && me.items[0].bounds().unwrap().x == 0.);
    }

    #[test]
    fn taking_in_a_board_with_no_edits_here_is_the_same_board() {
        let base = Board::read(r#"{"items":[{"id":"a","kind":"box","x":0.04,"y":0},{"kind":"video"}]}"#).unwrap();
        let mut me = base.copy();
        assert!(!me.take(&base, Board::read(&base.text()).unwrap(), None).0);
        assert!(me.undo.is_empty(), "nothing changed, so nothing to undo");
        assert!(!me.take(&base, Board::default(), None).0 && me.items.is_empty());
        let mut typing = base.copy();
        assert!(typing.take(&base, Board::default(), Some("a")).0);
        assert_eq!(typing.items.len(), 1, "words being typed keep their item");
    }
}
