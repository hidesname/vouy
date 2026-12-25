use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, AppContext, Context, DispatchPhase, Entity, FocusHandle, Focusable, FontWeight, IntoElement, KeyDownEvent, MouseDownEvent, ParentElement, Point, ScrollHandle, ScrollStrategy, SharedString, Styled, Subscription,
    UniformListScrollHandle, Window, canvas, div, point, prelude::*, px, uniform_list,
};

use crate::app::VouyApp;
use crate::config::{self, CustomProvider, Kind, PROTOCOLS, Provider};
use crate::i18n::tr;
use crate::model_catalog::{self, Live};
use crate::theme::Theme;
use crate::ui::text_input::{InputEvent, PickDown, PickEnter, PickUp, TextInput};
use crate::ui::{button, field, icon, menu_row, model_icon, pick_box, pill, spacer, spinner, toggle};
use crate::view_tides::sheet;

const ROW: f32 = 28.;
const FEW_ROWS: f32 = 2.5;
const MOST_ROWS: f32 = 5.5;
const FIELD: f32 = 36.;
const AROUND_LIST: f32 = 541.;
const NAME_FIELD: f32 = 74.;

#[derive(Clone, Copy, PartialEq)]
enum Check {
    Find,
    Test,
}

#[derive(Clone, Debug, PartialEq)]
enum Row {
    Model(String),
    Add(Vec<String>),
}

#[derive(Debug, PartialEq)]
enum Typed {
    Clear,
    Keep,
    Done,
}

#[derive(Default)]
struct Models {
    chosen: Vec<String>,
    on_top: Vec<String>,
    found: Vec<String>,
    at: Option<usize>,
    switched: bool,
}

fn typed_ids(typed: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    typed.split(|c: char| c == ',' || c.is_whitespace()).filter(|id| config::valid_model_id(id) && seen.insert(*id)).map(str::to_string).collect()
}

impl Models {
    fn has(&self, id: &str) -> bool {
        self.chosen.iter().any(|m| m == id)
    }

    fn missing(&self, typed: &str) -> Vec<String> {
        typed_ids(typed).into_iter().filter(|id| !self.has(id)).collect()
    }

    fn rows(&self, typed: &str) -> Vec<Row> {
        let query = typed.trim().to_lowercase();
        let on_top: HashSet<&String> = self.on_top.iter().collect();
        let listed: Vec<&String> = self.on_top.iter().chain(self.found.iter().filter(|id| !on_top.contains(id))).collect();
        let mut rows: Vec<Row> = listed.iter().filter(|id| id.to_lowercase().contains(&query)).map(|id| Row::Model(id.to_string())).collect();
        let missing = self.missing(typed);
        if missing.len() > 1 || missing.iter().any(|id| rows.is_empty() || !listed.contains(&id)) {
            rows.push(Row::Add(missing));
        }
        rows
    }

    fn aim(&self, rows: &[Row], typed: &str) -> Option<usize> {
        if let Some(at) = self.at.filter(|_| !rows.is_empty()) {
            return Some(at.min(rows.len() - 1));
        }
        let typed = typed.trim();
        if typed.is_empty() {
            return None;
        }
        if let Some(exact) = rows.iter().position(|r| matches!(r, Row::Model(id) if id == typed)) {
            return (!self.has(typed)).then_some(exact);
        }
        let open = rows.iter().position(|r| matches!(r, Row::Model(id) if !self.has(id))).filter(|_| !self.found.is_empty());
        open.or_else(|| rows.iter().position(|r| matches!(r, Row::Add(_))))
    }

    fn flip(&mut self, id: &str) {
        self.switched = true;
        match self.chosen.iter().position(|m| m == id) {
            Some(at) => {
                self.chosen.remove(at);
            }
            None => self.chosen.push(id.to_string()),
        }
    }

    fn add(&mut self, ids: &[String]) {
        for id in ids {
            if !self.has(id) {
                self.chosen.push(id.clone());
            }
        }
        self.settle();
    }

    fn settle(&mut self) {
        self.on_top = self.chosen.clone();
        self.at = None;
    }

    fn typed_anew(&mut self) {
        self.settle();
        self.switched = false;
    }

    fn step(&mut self, typed: &str, down: bool) -> Option<usize> {
        let rows = self.rows(typed);
        let last = rows.len().checked_sub(1)?;
        self.at = Some(match (self.aim(&rows, typed), down) {
            (None, true) => 0,
            (None, false) => last,
            (Some(at), true) => if at == last { 0 } else { at + 1 },
            (Some(at), false) => if at == 0 { last } else { at - 1 },
        });
        self.at
    }

    fn enter(&mut self, typed: &str) -> Typed {
        let rows = self.rows(typed);
        match self.aim(&rows, typed).map(|at| &rows[at]) {
            Some(Row::Add(ids)) => {
                self.add(ids);
                Typed::Clear
            }
            Some(Row::Model(id)) => {
                self.flip(id);
                if self.at.is_some() { Typed::Keep } else { Typed::Clear }
            }
            None if typed.trim().is_empty() => Typed::Done,
            None => Typed::Clear,
        }
    }

    fn may_be_a_search(&self, typed: &str) -> bool {
        let rows = self.rows(typed);
        let whole = |id: &String| rows.contains(&Row::Model(id.clone()));
        !self.left_in_field(typed).iter().all(whole) && rows.iter().any(|row| matches!(row, Row::Model(_)))
    }

    fn left_in_field(&self, typed: &str) -> Vec<String> {
        if self.switched {
            return vec![];
        }
        let missing = self.missing(typed);
        let rows = self.rows(typed);
        let exact = |row: &Row| matches!(row, Row::Model(id) if missing.contains(id));
        let filters = !self.found.is_empty() && rows.iter().any(|r| matches!(r, Row::Model(_)));
        if filters && !rows.iter().any(exact) { vec![] } else { missing }
    }
}

struct Before {
    protocol: usize,
    needs_key: bool,
    key_from_env: bool,
    address: String,
    models: Vec<String>,
}

pub struct Form {
    pub open: bool,
    editing: Option<String>,
    before: Option<Before>,
    in_use: Option<String>,
    protocol: usize,
    needs_key: bool,
    models: Models,
    address: String,
    checking: Option<Check>,
    round: u64,
    status: Option<(bool, String)>,
    limits: Vec<(String, &'static str)>,
    enter_held: bool,
    fresh: Rc<Cell<bool>>,
    room: f32,
    body: ScrollHandle,
    upper: FocusHandle,
    lower: FocusHandle,
    follow: bool,
    list: UniformListScrollHandle,
    name: Entity<TextInput>,
    url: Entity<TextInput>,
    key: Entity<TextInput>,
    model: Entity<TextInput>,
    landing: Rc<RefCell<Option<String>>>,
}

impl Form {
    pub fn new(cx: &mut Context<VouyApp>) -> (Self, Vec<Subscription>) {
        let name = cx.new(|cx| TextInput::new("my-provider", cx).tab_stop().submits_empty());
        let url = cx.new(|cx| TextInput::new("https://api.example.com/v1", cx).tab_stop().submits_empty());
        let key = cx.new(|cx| TextInput::new("Paste API key", cx).translated().masked().tab_stop().submits_empty());
        let model = cx.new(|cx| TextInput::new("Search or type a model ID", cx).translated().tab_stop());
        let subs = vec![
            cx.subscribe(&name, |this, _, ev: &InputEvent, cx| match ev {
                InputEvent::Submit(_) => this.save_provider_form(cx),
                _ => {
                    this.prefs.form.status = None;
                    cx.notify();
                }
            }),
            cx.subscribe(&url, |this, url, ev: &InputEvent, cx| match ev {
                InputEvent::Submit(_) => this.save_provider_form(cx),
                _ => {
                    let typed = url.read(cx).text().trim().to_string();
                    if this.prefs.form.address != typed {
                        this.prefs.form.address = typed;
                        this.forget_found_models(cx);
                    }
                    cx.notify();
                }
            }),
            cx.subscribe(&key, |this, _, ev: &InputEvent, cx| match ev {
                InputEvent::Submit(_) => this.save_provider_form(cx),
                _ => this.forget_found_models(cx),
            }),
            cx.subscribe(&model, |this, model, _: &InputEvent, cx| {
                if !model.read(cx).is_empty() {
                    this.prefs.form.enter_held = false;
                }
                this.prefs.form.models.typed_anew();
                this.prefs.form.list.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }),
        ];
        let form = Self {
            open: false,
            editing: None,
            before: None,
            in_use: None,
            protocol: 0,
            needs_key: true,
            models: Models::default(),
            address: String::new(),
            checking: None,
            round: 0,
            status: None,
            limits: vec![],
            enter_held: false,
            fresh: Rc::default(),
            room: 0.,
            body: ScrollHandle::new(),
            upper: cx.focus_handle(),
            lower: cx.focus_handle(),
            follow: false,
            list: UniformListScrollHandle::new(),
            name,
            url,
            key,
            model,
            landing: Rc::default(),
        };
        (form, subs)
    }

    fn stop_check(&mut self) {
        self.round += 1;
        self.checking = None;
        self.status = None;
    }

    fn cuts_off_chats(&self, new_key: bool) -> bool {
        let Some(before) = &self.before else { return false };
        let same_address = self.address == before.address || config::clean_base_url(&self.address, PROTOCOLS[self.protocol].0).is_ok_and(|url| url == before.address);
        self.protocol != before.protocol || self.needs_key != before.needs_key || !same_address || (self.needs_key && before.key_from_env && new_key)
    }

    fn same_models(&self) -> bool {
        self.before.as_ref().is_some_and(|before| before.models.len() == self.models.chosen.len() && before.models.iter().all(|id| self.models.has(id)))
    }

    fn list_height(&self) -> f32 {
        let around = AROUND_LIST + if self.editing.is_none() { NAME_FIELD } else { 0. };
        (self.room - around).clamp(FEW_ROWS * ROW, MOST_ROWS * ROW) + if self.needs_key { 0. } else { FIELD }
    }
}

fn focus_later(handle: FocusHandle, cx: &mut Context<VouyApp>) {
    cx.defer(move |cx| {
        if let Some(window) = cx.windows().into_iter().find_map(|w| w.downcast::<VouyApp>()) {
            let _ = window.update(cx, |_, window, cx| window.focus(&handle, cx));
        }
    });
}

fn working(el: gpui::Stateful<gpui::Div>, id: &'static str, on: bool, t: &Theme) -> gpui::Div {
    div()
        .relative()
        .flex_none()
        .child(el.when(on, |d| d.opacity(0.)))
        .when(on, |d| d.child(div().absolute().inset_0().flex().items_center().justify_center().child(spinner(id, 14., t.muted))))
}

fn with_the_one_in_use(mut models: Vec<String>, in_use: Option<&String>) -> Vec<String> {
    if let Some(id) = in_use.filter(|id| config::valid_model_id(id) && !models.contains(id)) {
        models.push(id.clone());
    }
    models
}

fn reachable(el: gpui::Stateful<gpui::Div>, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let ring = t.accent;
    el.border_1().border_color(gpui::transparent_black()).tab_index(0).focus_visible(move |s| s.border_color(ring))
}

impl VouyApp {
    pub(crate) fn open_provider_form(&mut self, saved: Option<&Provider>, cx: &mut Context<Self>) {
        let f = &mut self.prefs.form;
        f.stop_check();
        f.open = true;
        f.limits.clear();
        f.enter_held = false;
        f.fresh.set(true);
        f.follow = false;
        f.editing = saved.map(|p| p.name.clone());
        f.in_use = saved.and_then(|p| p.model.clone());
        f.protocol = saved.and_then(|p| PROTOCOLS.iter().position(|x| Some(x.0) == p.protocol.as_deref())).unwrap_or(0);
        f.needs_key = saved.is_none_or(|p| p.kind != Kind::Local);
        f.address = saved.and_then(|p| p.base_url.clone()).unwrap_or_default();
        f.models = Models::default();
        f.before = saved.map(|p| Before {
            protocol: f.protocol,
            needs_key: f.needs_key,
            key_from_env: p.kind == Kind::Key && p.connected && p.key_hint.is_none(),
            address: f.address.clone(),
            models: with_the_one_in_use(config::declared_models(&p.name), p.model.as_ref()),
        });
        if let Some(before) = &f.before {
            f.models.add(&before.models);
        }
        f.list.scroll_to_item(0, ScrollStrategy::Top);
        f.body.set_offset(Point::default());
        if saved.is_some() {
            f.body.scroll_to_bottom();
        }
        let hint = saved.and_then(|p| p.key_hint.as_ref()).map_or_else(|| "Paste API key".into(), |hint| crate::tf!("Saved key {hint}", hint = hint));
        let address = f.address.clone();
        f.name.update(cx, |i, cx| i.clear(cx));
        f.url.update(cx, |i, cx| i.set_text(address, cx));
        f.model.update(cx, |i, cx| i.clear(cx));
        f.key.update(cx, |i, cx| {
            i.clear(cx);
            i.set_placeholder(hint, cx);
        });
        let first = if saved.is_some() { &f.model } else { &f.name };
        focus_later(first.focus_handle(cx), cx);
        cx.notify();
    }

    pub(crate) fn close_provider_form(&mut self, cx: &mut Context<Self>) {
        let f = &mut self.prefs.form;
        f.stop_check();
        f.open = false;
        f.key.update(cx, |i, cx| i.clear(cx));
        focus_later(self.root_focus.clone(), cx);
        cx.notify();
    }

    pub(crate) fn provider_form_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let f = &mut self.prefs.form;
        if !f.open || !self.settings_open || self.extras.covers() {
            return;
        }
        f.follow = ev.keystroke.key == "tab";
        match ev.keystroke.key.as_str() {
            "escape" if self.shortcuts_open => {
                self.shortcuts_open = false;
                cx.notify();
            }
            "escape" if f.model.focus_handle(cx).is_focused(window) && !f.model.read(cx).is_empty() => self.clear_typed_model(cx),
            "escape" => self.close_provider_form(cx),
            "tab" if ev.keystroke.modifiers.shift => window.focus_prev(cx),
            "tab" => window.focus_next(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(crate) fn provider_form_key_up(&mut self) {
        self.prefs.form.enter_held = false;
    }

    pub(crate) fn follow_provider_form(&mut self, window: &Window, cx: &mut Context<Self>) {
        let f = &mut self.prefs.form;
        f.room = window.viewport_size().height.into();
        if !std::mem::take(&mut f.follow) {
            return;
        }
        if f.lower.contains_focused(window, cx) {
            f.body.scroll_to_bottom();
        } else if f.upper.contains_focused(window, cx) {
            f.body.set_offset(Point::default());
        }
    }

    fn clear_typed_model(&mut self, cx: &mut Context<Self>) {
        let f = &mut self.prefs.form;
        f.models.typed_anew();
        f.list.scroll_to_item(0, ScrollStrategy::Top);
        f.model.update(cx, |i, cx| i.clear(cx));
        cx.notify();
    }

    fn forget_found_models(&mut self, cx: &mut Context<Self>) {
        let f = &mut self.prefs.form;
        f.stop_check();
        f.limits.clear();
        f.models.found.clear();
        f.models.settle();
        cx.notify();
    }

    fn models_changed(&mut self, cx: &mut Context<Self>) {
        let f = &mut self.prefs.form;
        if f.checking == Some(Check::Find) {
            f.status = None;
        } else {
            f.stop_check();
        }
        cx.notify();
    }

    fn pick_model(&mut self, row: &Row, cx: &mut Context<Self>) {
        match row {
            Row::Model(id) => self.prefs.form.models.flip(id),
            Row::Add(ids) => {
                self.prefs.form.models.add(ids);
                self.clear_typed_model(cx);
            }
        }
        self.models_changed(cx);
    }

    fn enter_model(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.prefs.form.enter_held, true) {
            return;
        }
        let typed = self.prefs.form.model.read(cx).text().to_string();
        match self.prefs.form.models.enter(&typed) {
            Typed::Done => return self.save_provider_form(cx),
            Typed::Clear => self.clear_typed_model(cx),
            Typed::Keep => {}
        }
        self.models_changed(cx);
    }

    fn step_model(&mut self, down: bool, cx: &mut Context<Self>) {
        let f = &mut self.prefs.form;
        let typed = f.model.read(cx).text().to_string();
        if let Some(at) = f.models.step(&typed, down) {
            f.list.scroll_to_item(at, ScrollStrategy::Nearest);
            f.body.scroll_to_bottom();
        }
        cx.notify();
    }

    fn take_typed_model(&mut self, cx: &mut Context<Self>) {
        let typed = self.prefs.form.model.read(cx).text().to_string();
        let ids = self.prefs.form.models.left_in_field(&typed);
        if !ids.is_empty() {
            self.prefs.form.models.add(&ids);
            self.clear_typed_model(cx);
        }
    }

    fn provider_problem(&mut self, text: &str, at: Option<Entity<TextInput>>, cx: &mut Context<Self>) {
        self.prefs.form.stop_check();
        self.prefs.form.status = Some((false, tr(text)));
        if let Some(at) = at {
            self.prefs.form.follow = true;
            focus_later(at.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn check_provider(&mut self, kind: Check, cx: &mut Context<Self>) {
        if self.prefs.form.checking == Some(kind) {
            return;
        }
        if kind == Check::Test {
            self.take_typed_model(cx);
        }
        let f = &self.prefs.form;
        let (url, key) = (f.url.clone(), f.key.clone());
        let protocol = PROTOCOLS[f.protocol].0;
        let base = match config::custom_base_url(f.editing.as_deref(), url.read(cx).text(), protocol) {
            Ok(base) => base,
            Err(e) => return self.provider_problem(&e, Some(url), cx),
        };
        let secret = if f.needs_key {
            let typed = Some(key.read(cx).text().trim().to_string()).filter(|k| !k.is_empty());
            let Some(secret) = typed.or_else(|| f.editing.as_deref().and_then(config::saved_key)) else {
                return self.provider_problem("Enter the API key first", Some(key), cx);
            };
            if let Err(e) = config::check_key(&secret) {
                return self.provider_problem(&e, Some(key), cx);
            }
            Some(secret)
        } else {
            None
        };
        let model = f.in_use.as_ref().filter(|id| f.models.has(id)).or(f.models.chosen.first()).cloned().filter(|_| kind == Check::Test);
        let limit = model.as_deref().map(|model| config::limit_field(f.editing.as_deref(), &base, protocol, model));
        let f = &mut self.prefs.form;
        f.stop_check();
        f.checking = Some(kind);
        let round = f.round;
        if f.address != base {
            f.address = base.clone();
            url.update(cx, |i, cx| i.set_text(base.clone(), cx));
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let asked = model.clone();
            let found = cx
                .background_executor()
                .spawn(async move {
                    match (&model, limit) {
                        (Some(model), Some(limit)) => model_catalog::try_model(&base, protocol, secret.as_deref(), model, limit).map(|limit| (vec![], Some(limit))),
                        _ => model_catalog::find_models(&base, protocol, secret.as_deref()).map(|ids| (ids, None)),
                    }
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                let f = &mut app.prefs.form;
                if f.round != round {
                    return;
                }
                f.checking = None;
                f.status = Some(match (found, asked) {
                    (Ok((_, limit)), Some(model)) => {
                        f.limits.retain(|(tested, _)| *tested != model);
                        f.limits.extend(limit.map(|limit| (model.clone(), limit)));
                        (true, crate::tf!("Connected. {model} replied.", model = model))
                    }
                    (Ok((ids, _)), None) => {
                        let n = ids.len();
                        f.models.found = ids;
                        f.models.settle();
                        f.list.scroll_to_item(0, ScrollStrategy::Top);
                        let words = match n {
                            0 => tr("Connected, but no chat models were listed."),
                            1 => tr("Found 1 model."),
                            _ => crate::tf!("Found {n} models.", n = n),
                        };
                        (true, words)
                    }
                    (Err(e), _) => (false, tr(&e)),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn save_provider_form(&mut self, cx: &mut Context<Self>) {
        let f = &self.prefs.form;
        if f.editing.is_some() && f.models.may_be_a_search(f.model.read(cx).text()) {
            return self.provider_problem("Type a model ID and press Enter. Add as many as you like.", Some(f.model.clone()), cx);
        }
        self.take_typed_model(cx);
        let f = &self.prefs.form;
        let (editing, protocol, needs_key, models) = (f.editing.clone(), PROTOCOLS[f.protocol].0, f.needs_key, f.models.chosen.clone());
        let name = editing.clone().unwrap_or_else(|| f.name.read(cx).text().trim().to_string());
        let key = f.key.read(cx).text().trim().to_string();
        if editing.is_none()
            && let Err(e) = config::check_custom_name(&name)
        {
            return self.provider_problem(&e, Some(f.name.clone()), cx);
        }
        let base_url = match config::custom_base_url(editing.as_deref(), f.url.read(cx).text(), protocol) {
            Ok(url) => url,
            Err(e) => return self.provider_problem(&e, Some(f.url.clone()), cx),
        };
        let new_key = needs_key && !key.is_empty();
        if new_key && let Err(e) = config::check_key(&key) {
            return self.provider_problem(&e, Some(f.key.clone()), cx);
        }
        let same_models = f.same_models();
        if models.is_empty() && !same_models {
            return self.provider_problem("Add at least one model", Some(f.model.clone()), cx);
        }
        let limits: Vec<_> = f.limits.iter().filter(|(model, _)| f.models.has(model)).map(|(model, limit)| (model.as_str(), *limit)).collect();
        let provider = CustomProvider { name: &name, base_url: &base_url, protocol, models: (!same_models).then_some(models.as_slice()), needs_key, limits: &limits };
        let written = if editing.is_some() { config::edit_custom_provider(&provider) } else { config::add_custom_provider(&provider) };
        if let Err(e) = written {
            return self.provider_problem(&e, None, cx);
        }
        self.catalog_at = None;
        self.prefs.key_for.take_if(|asked| *asked == name);
        if new_key && let Err(e) = config::save_key(&name, &key) {
            self.done(Ok(()), "", true, cx);
            let f = &mut self.prefs.form;
            f.before = Some(Before { protocol: f.protocol, needs_key, key_from_env: false, address: base_url, models });
            f.editing = Some(name);
            let at = f.key.clone();
            return self.provider_problem(&crate::tf!("Could not save: {error}", error = e), Some(at), cx);
        }
        config::use_if_default_cannot_start(&name, self.needs_provider);
        self.close_provider_form(cx);
        let word = if editing.is_some() { crate::tf!("Saved {name}", name = name) } else { tr("Provider added") };
        self.done(Ok(()), &word, true, cx);
        let Some(p) = self.prefs.providers.iter().find(|p| p.name == name) else { return };
        let picked = p.connected.then(|| p.models.clone()).unwrap_or_default();
        cx.update_global::<Live, _>(|live, _| live.replace(&name, picked));
        if editing.is_none() {
            if !p.connected {
                self.prefs.key_for = Some(name.clone());
                self.prefs.key.update(cx, |i, cx| i.clear(cx));
                focus_later(self.prefs.key.focus_handle(cx), cx);
            }
            self.prefs.provider_search.update(cx, |i, cx| i.clear(cx));
            *self.prefs.form.landing.borrow_mut() = Some(name);
        }
        cx.notify();
    }

    pub(crate) fn bring_landed(&self, name: &str) -> Option<impl IntoElement + use<>> {
        let landing = self.prefs.form.landing.clone();
        let scroll: ScrollHandle = self.prefs.scroll.clone();
        let here = landing.borrow().as_deref() == Some(name);
        here.then(move || {
            canvas(
                move |row, window, _| {
                    if landing.borrow_mut().take().is_some() {
                        let below = row.center().y - scroll.bounds().center().y;
                        scroll.set_offset(point(px(0.), (scroll.offset().y - below).min(px(0.))));
                        window.request_animation_frame();
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        })
    }

    fn model_rows(&self, rows: &[Row], aim: Option<usize>, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *Theme::get(cx);
        let f = &self.prefs.form;
        let provider = f.editing.clone().unwrap_or_else(|| f.name.read(cx).text().trim().to_string());
        range
            .filter_map(|i| Some((i, rows.get(i)?.clone())))
            .map(|(i, row)| {
                let (id, on, lead, label) = match &row {
                    Row::Model(id) => {
                        let on = f.models.has(id);
                        (SharedString::from(format!("provider-model-{id}")), on, div().flex().flex_none().items_center().gap(px(8.)).child(pick_box(on, cx)).child(model_icon(&provider, id, on, cx)), id.clone())
                    }
                    Row::Add(ids) => ("provider-add-model".into(), false, div().w(px(17.)).flex().flex_none().justify_center().child(icon("plus", 14., t.muted)), crate::tf!("Add {name}", name = ids.join(", "))),
                };
                let line = menu_row(id, Some(lead.into_any_element()), label, aim == Some(i), cx).when(on, |d| d.text_color(t.text)).on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                    if ev.click_count() < 2 {
                        this.pick_model(&row, cx);
                    }
                }));
                div().px(px(5.)).child(line).into_any_element()
            })
            .collect()
    }

    fn render_models(&self, find: impl IntoElement, cx: &mut Context<Self>) -> (AnyElement, bool) {
        let t = *Theme::get(cx);
        let f = &self.prefs.form;
        let typed = f.model.read(cx).text().to_string();
        let rows = Rc::new(f.models.rows(&typed));
        let aim = f.models.aim(&rows, &typed);
        let empty = rows.is_empty();
        let list = if empty {
            div().size_full().flex().items_center().justify_center().pb(px(FIELD / 2.)).child(find).into_any_element()
        } else {
            let shown = rows.clone();
            uniform_list("provider-models", rows.len(), cx.processor(move |this, range: Range<usize>, _, cx| this.model_rows(&shown, aim, range, cx))).track_scroll(&f.list).size_full().into_any_element()
        };
        let inner = f.list.0.borrow().base_handle.clone();
        let drawn_at = inner.offset();
        let card = div()
            .key_context("Picker")
            .on_action(cx.listener(|this, _: &PickUp, _, cx| this.step_model(false, cx)))
            .on_action(cx.listener(|this, _: &PickDown, _, cx| this.step_model(true, cx)))
            .on_action(cx.listener(|this, _: &PickEnter, _, cx| this.enter_model(cx)))
            .pb(px(5.))
            .rounded(px(15.))
            .bg(t.hover)
            .child(div().h(px(FIELD)).px(px(14.)).flex().items_center().child(f.model.clone()))
            .child(div().h(px(f.list_height())).on_scroll(move |_, _, cx| if inner.offset() != drawn_at { cx.stop_propagation() }).child(list));
        (card.into_any_element(), empty)
    }

    pub(crate) fn render_provider_form(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let f = &self.prefs.form;
        if !f.open {
            return None;
        }
        let t = *Theme::get(cx);
        let head = |text: &str| div().h(px(38.)).pt(px(12.)).pb(px(6.)).flex().items_center().gap(px(7.)).child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(t.muted).child(tr(text)));
        let formats = PROTOCOLS.iter().enumerate().map(|(i, (_, name))| {
            let on = f.protocol == i;
            let choice = div()
                .id(("provider-format", i))
                .h(px(28.))
                .px(px(11.))
                .flex()
                .flex_none()
                .items_center()
                .rounded_full()
                .cursor_pointer()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if on { t.text } else { t.muted })
                .when(on, |d| d.bg(t.selected))
                .when(!on, |d| d.hover(|s| s.bg(t.hover).text_color(t.text)))
                .child(tr(name));
            reachable(choice, &t).on_click(cx.listener(move |this, _, _, cx| {
                if this.prefs.form.protocol != i {
                    this.prefs.form.protocol = i;
                    this.forget_found_models(cx);
                }
            }))
        });
        let formats: Vec<_> = formats.collect();
        let flip = cx.listener(|this, _, window, cx| {
            cx.stop_propagation();
            let f = &mut this.prefs.form;
            f.needs_key = !f.needs_key;
            if !f.needs_key && f.key.focus_handle(cx).is_focused(window) {
                window.focus(&f.model.focus_handle(cx), cx);
            }
            this.forget_found_models(cx);
        });
        let flip = Rc::new(flip);
        let flip_row = flip.clone();
        let switch = reachable(div().id("provider-key-switch").p(px(1.)).rounded_full(), &t).child(toggle("provider-key-toggle", f.needs_key, cx)).on_click(move |ev, window, cx| flip(ev, window, cx));
        let needs_key = head("Needs an API key").id("provider-needs-key").cursor_pointer().child(spacer()).child(switch).on_click(move |ev, window, cx| flip_row(ev, window, cx));
        let find = reachable(button("provider-find", tr("Find models"), false, cx), &t).on_click(cx.listener(|this, _, window, cx| {
            window.focus(&this.prefs.form.model.focus_handle(cx), cx);
            this.check_provider(Check::Find, cx);
        }));
        let finding = f.checking == Some(Check::Find);
        let (models, empty) = self.render_models(working(find, "provider-finding", finding, &t), cx);
        let again = (!empty).then(|| {
            let link = reachable(self.link("provider-find-again", tr("Find models"), false, cx), &t).rounded(px(9.)).on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.prefs.form.model.focus_handle(cx), cx);
                this.check_provider(Check::Find, cx);
            }));
            div().mr(px(-8.)).child(working(link, "provider-finding-again", finding, &t))
        });
        let count = f.models.chosen.len();
        let upper = div()
            .track_focus(&f.upper)
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .flex()
            .flex_col()
            .child(head("Format"))
            .child(div().flex().flex_wrap().items_center().gap(px(4.)).children(formats))
            .when(f.editing.is_none(), |d| d.child(head("Name")).child(field(&f.name, cx).bg(t.hover)))
            .child(head("Base URL"))
            .child(field(&f.url, cx).bg(t.hover))
            .child(needs_key)
            .when(f.needs_key, |d| d.child(field(&f.key, cx).bg(t.hover)));
        let lower = div()
            .track_focus(&f.lower)
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .flex()
            .flex_col()
            .child(head("Models").when(count > 0, |d| d.child(pill(None, count.to_string(), cx))).child(spacer()).children(again))
            .child(models);
        let fresh = f.fresh.clone();
        let one_click = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture || !fresh.get() {
                        return;
                    }
                    if ev.click_count > 1 {
                        cx.stop_propagation();
                    } else {
                        fresh.set(false);
                    }
                });
            },
        );
        let body = div().relative().flex().flex_col().child(one_click.absolute().size_0()).child(upper).child(lower);
        let new_key = !f.key.read(cx).text().trim().is_empty();
        let (mark, ink, words) = match &f.status {
            Some((true, words)) => (Some(icon("check-circle", 14., t.good)), t.muted, words.clone()),
            Some((false, words)) => (Some(icon("alert", 14., t.danger)), t.danger, words.clone()),
            None if f.cuts_off_chats(new_key) => (Some(icon("info", 14., t.muted)), t.muted, tr("Older chats with this provider cannot continue after this change. New tasks will use it.")),
            None => (None, t.muted, tr("Type a model ID and press Enter. Add as many as you like.")),
        };
        let line = div()
            .flex_1()
            .min_w_0()
            .flex()
            .gap(px(7.))
            .text_size(px(12.5))
            .line_height(px(18.))
            .text_color(ink)
            .children(mark.map(|mark| div().h(px(18.)).flex().flex_none().items_center().child(mark)))
            .child(div().flex_1().min_w_0().child(words));
        let status = div().min_h(px(36.)).flex().items_center().child(line);
        let test = reachable(button("provider-test", tr("Test"), false, cx), &t).on_click(cx.listener(|this, _, _, cx| this.check_provider(Check::Test, cx)));
        let save = button("provider-save", tr(if f.editing.is_some() { "Save changes" } else { "Add provider" }), true, cx);
        let save = reachable(div().id("provider-save-ring").m(px(-3.)).p(px(2.)).rounded_full(), &t).child(save).on_click(cx.listener(|this, _, _, cx| this.save_provider_form(cx)));
        let foot = div().flex().flex_col().gap(px(6.)).child(status).child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(px(8.))
                .child(working(test, "provider-testing", f.checking == Some(Check::Test), &t))
                .child(spacer())
                .child(reachable(button("provider-cancel", tr("Cancel"), false, cx), &t).on_click(cx.listener(|this, _, _, cx| this.close_provider_form(cx))))
                .child(save),
        );
        let title = f.editing.as_ref().map_or_else(|| tr("Add a custom provider"), |name| crate::tf!("Edit {name}", name = name));
        Some(sheet("provider-sheet", title, Some(&f.body), body, foot, |this, cx| this.close_provider_form(cx), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| id.to_string()).collect()
    }

    fn models(chosen: &[&str], found: &[&str]) -> Models {
        let mut m = Models { found: ids(found), ..Models::default() };
        m.add(&ids(chosen));
        m
    }

    fn row(id: &str) -> Row {
        Row::Model(id.into())
    }

    fn add(list: &[&str]) -> Row {
        Row::Add(ids(list))
    }

    fn aimed(m: &Models, typed: &str) -> Option<Row> {
        let rows = m.rows(typed);
        m.aim(&rows, typed).map(|at| rows[at].clone())
    }

    #[test]
    fn the_model_in_use_is_always_in_the_list() {
        let used = "b".to_string();
        assert_eq!(with_the_one_in_use(ids(&["a"]), Some(&used)), ["a", "b"]);
        assert_eq!(with_the_one_in_use(ids(&["b", "a"]), Some(&used)), ["b", "a"]);
        assert_eq!(with_the_one_in_use(ids(&["a"]), None), ["a"]);
        assert_eq!(with_the_one_in_use(ids(&["a"]), Some(&String::new())), ["a"]);
    }

    #[test]
    fn typed_text_that_matches_saved_models_may_be_a_search() {
        let saved = models(&["gpt-5-mini", "o4"], &[]);
        assert!(saved.may_be_a_search("mini"));
        for typed in ["", "o4", "qwen3"] {
            assert!(!saved.may_be_a_search(typed), "{typed}");
        }
        assert!(!models(&["gpt-5-mini"], &["gpt-5-mini", "o4"]).may_be_a_search("mini"));
        assert!(!models(&["o4"], &["gpt-5", "gpt-5-mini"]).may_be_a_search("gpt-5"));
    }

    #[test]
    fn typed_text_becomes_model_ids() {
        assert_eq!(typed_ids(" gpt-5, org/model\nqwen3:8b  gpt-5 ,"), ["gpt-5", "org/model", "qwen3:8b"]);
        assert!(typed_ids(" , ").is_empty());
        assert!(typed_ids(&"x".repeat(1025)).is_empty());
    }

    #[test]
    fn several_models_are_added_by_typing() {
        let mut m = models(&[], &[]);
        assert_eq!(m.rows(""), []);
        assert_eq!(m.rows("gpt-5"), [add(&["gpt-5"])]);
        assert_eq!(m.enter("gpt-5"), Typed::Clear);
        assert_eq!(m.enter("gpt-6, org/model"), Typed::Clear);
        assert_eq!(m.chosen, ["gpt-5", "gpt-6", "org/model"]);
        assert_eq!(m.rows("gpt"), [row("gpt-5"), row("gpt-6"), add(&["gpt"])]);
        assert_eq!(aimed(&m, "gpt"), Some(add(&["gpt"])));
        assert_eq!(m.enter("gpt-5"), Typed::Clear);
        assert_eq!(m.chosen.len(), 3);
        assert_eq!(m.enter(" "), Typed::Done);
    }

    #[test]
    fn found_models_are_searched_and_picked() {
        let mut m = models(&["mine"], &["gpt-5", "gpt-5-mini", "mine", "o4"]);
        assert_eq!(m.rows(""), [row("mine"), row("gpt-5"), row("gpt-5-mini"), row("o4")]);
        assert_eq!(aimed(&m, ""), None);
        assert_eq!(aimed(&m, "GPT"), Some(row("gpt-5")));
        assert_eq!(aimed(&m, "gpt-5-mini"), Some(row("gpt-5-mini")));
        assert_eq!(m.enter("gpt"), Typed::Clear);
        assert_eq!(aimed(&m, "gpt"), Some(row("gpt-5-mini")));
        assert_eq!(aimed(&m, "new-one"), Some(add(&["new-one"])));
        m.flip("mine");
        assert_eq!(m.chosen, ["gpt-5"]);
        assert_eq!(m.rows("")[0], row("mine"));
        m.settle();
        assert_eq!(m.rows("")[0], row("gpt-5"));
    }

    #[test]
    fn arrows_walk_the_list_and_enter_switches_a_row() {
        let mut m = models(&[], &["a", "b", "c"]);
        assert_eq!(m.step("", true), Some(0));
        assert_eq!(m.step("", true), Some(1));
        assert_eq!(m.enter(""), Typed::Keep);
        assert_eq!((m.chosen.clone(), m.at), (ids(&["b"]), Some(1)));
        assert_eq!(m.enter(""), Typed::Keep);
        assert!(m.chosen.is_empty());
        assert_eq!(m.step("", true), Some(2));
        assert_eq!(m.step("", true), Some(0));
        assert_eq!(m.step("", false), Some(2));
        m.settle();
        assert_eq!(m.step("", false), Some(2));
        assert_eq!(models(&[], &[]).step("", true), None);
        m.at = Some(9);
        assert_eq!(aimed(&m, "a"), Some(row("a")));
    }

    #[test]
    fn one_new_id_among_typed_ones_is_kept() {
        let mut m = models(&["gpt-5"], &["gpt-5", "o4"]);
        assert_eq!(m.rows("gpt-5, o4"), [add(&["o4"])]);
        assert_eq!(m.enter("gpt-5, o4"), Typed::Clear);
        assert_eq!(m.chosen, ["gpt-5", "o4"]);
        assert_eq!(m.rows("gpt-5, o4"), []);
    }

    #[test]
    fn a_switched_model_is_not_added_back_from_the_field() {
        let mut m = models(&["gpt-5", "gpt-6"], &[]);
        m.flip("gpt-5");
        assert_eq!(m.left_in_field("gpt-5"), ids(&[]));
        assert_eq!(m.chosen, ["gpt-6"]);

        let mut m = models(&["gpt-5", "gpt-5-mini"], &[]);
        m.step("mini", true);
        assert_eq!(m.enter("mini"), Typed::Keep);
        assert_eq!(m.left_in_field("mini"), ids(&[]));

        let mut m = models(&[], &["gpt-5", "gpt-5-mini"]);
        m.flip("gpt-5-mini");
        assert_eq!(m.left_in_field("gpt-5"), ids(&[]));
        m.typed_anew();
        assert_eq!(m.left_in_field("gpt-5"), ["gpt-5"]);
    }

    #[test]
    fn saving_keeps_a_typed_id_but_not_a_search() {
        assert_eq!(models(&[], &[]).left_in_field("gpt-5 o4"), ["gpt-5", "o4"]);
        assert_eq!(models(&["gpt-5"], &[]).left_in_field("gpt-5"), ids(&[]));
        let m = models(&[], &["gpt-5", "o4"]);
        assert_eq!(m.left_in_field("gpt"), ids(&[]));
        assert_eq!(m.left_in_field("gpt-5"), ["gpt-5"]);
        assert_eq!(m.left_in_field("my-own"), ["my-own"]);
    }
}
