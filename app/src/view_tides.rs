use gpui::{AnyElement, Anchor, Context, Entity, FontWeight, IntoElement, ParentElement, PathPromptOptions, SharedString, Styled, Subscription, anchored, deferred, div, prelude::*, px};

use crate::app::VouyApp;
use crate::i18n::tr;
use crate::theme::Theme;
use crate::tides::{self, Tide};
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::{appear, button, field, icon, icon_button, menu_item, menu_title, toggle};

const UNITS: [(&str, &str); 3] = [("m", "minutes"), ("h", "hours"), ("d", "days")];

/// What the sentence in the message box offers, as `tides::describe` reads it.
const TIMES: [&str; 8] = ["1h", "3h", "daily 08:00", "daily 12:00", "daily 18:00", "2d", "7d", "30d"];

/// Name, prompt, whether it runs daily, and the time or the hours between runs.
const STARTERS: [(&str, &str, bool, &str); 5] = [
    ("Morning email brief", "Summarize my email every morning and flag anything urgent", true, "08:00"),
    ("Daily repo changelog", "Summarize commits and changes in this project over the last 24 hours", true, "09:00"),
    ("Hourly bug scan", "Look for new bugs, failing tests, or regressions in this repo", false, "1"),
    ("PR & issue triage", "Review open pull requests and issues and list top priorities", true, "10:00"),
    ("Dependency audit", "Check outdated packages and security advisories once a day", true, "18:00"),
];

const ACCESS: [&str; 3] = ["read", "edit", "full"];

pub struct Tides {
    pub open: bool,
    pub list: Vec<Tide>,
    form: bool,
    name: Entity<TextInput>,
    what: Entity<TextInput>,
    amount: Entity<TextInput>,
    time: Entity<TextInput>,
    daily: bool,
    unit: usize,
    access: usize,
    folder: String,
    error: Option<String>,
    confirm: Option<String>,
    busy: bool,
    /// The row whose details and past runs are shown.
    unfolded: Option<String>,
    /// What the sentence in the message box is set to.
    when: usize,
    may: usize,
}

impl Tides {
    pub fn new(cx: &mut Context<VouyApp>) -> (Self, Vec<Subscription>) {
        let name = cx.new(|cx| TextInput::new("Name (optional)", cx).translated());
        let what = cx.new(|cx| TextInput::new("Summarize my email and flag anything urgent", cx).translated().multiline());
        let amount = cx.new(|cx| TextInput::new("1", cx));
        let time = cx.new(|cx| TextInput::new("08:00", cx));
        let subs = [&name, &what, &amount, &time]
            .iter()
            .map(|e| {
                cx.subscribe(*e, |app: &mut VouyApp, _, ev: &InputEvent, cx| {
                    if matches!(ev, InputEvent::Submit(_)) && app.tides.form && !app.tides.busy {
                        app.submit_tide(cx);
                    }
                    cx.notify();
                })
            })
            .collect();
        let state = Self {
            open: false,
            list: vec![],
            form: false,
            name,
            what,
            amount,
            time,
            daily: true,
            unit: 1,
            access: 0,
            folder: String::new(),
            error: None,
            confirm: None,
            busy: false,
            unfolded: None,
            when: 2,
            may: 0,
        };
        (state, subs)
    }
}

/// The picture and color for a kind of work, picked from its words.
fn kind_of(tide: &str) -> &'static str {
    let low = tide.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| low.contains(w));
    if has(&["mail", "inbox", "message"]) {
        "chat"
    } else if has(&["bug", "test", "build", "fail"]) {
        "terminal"
    } else if has(&["package", "depend", "secur", "advisor"]) {
        "shield"
    } else if has(&["issue", "pull request", "triage"]) {
        "fork"
    } else if has(&["commit", "repo", "change"]) {
        "branch"
    } else if has(&["site", "web", "uptime", "news"]) {
        "globe"
    } else {
        "clock"
    }
}

/// An icon with the room around it that lines up rows.
pub(crate) fn tile(name: &str, size: f32) -> gpui::Div {
    div().size(px(size)).flex_none().flex().items_center().justify_center().child(icon(name, (size * 0.58).max(16.), gpui::hsla(0., 0., 0.52, 1.)))
}

/// A form over the page. A click beside it closes it.
pub(crate) fn sheet(id: &'static str, title: String, scroll: Option<&gpui::ScrollHandle>, body: impl IntoElement, foot: impl IntoElement, close: impl Fn(&mut VouyApp, &mut Context<VouyApp>) + Clone + 'static, cx: &mut Context<VouyApp>) -> AnyElement {
    let t = *Theme::get(cx);
    let (beside, cross) = (close.clone(), close);
    let card = div()
        .id(id)
        .w_full()
        .max_w(px(480.))
        .max_h_full()
        .flex()
        .flex_col()
        .rounded(px(24.))
        .bg(t.composer)
        .occlude()
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex_none()
                .pl(px(22.))
                .pr(px(14.))
                .pt(px(16.))
                .pb(px(6.))
                .flex()
                .items_center()
                .child(div().flex_1().min_w_0().truncate().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(title))
                .child(icon_button("sheet-close", "close", 14., cx, cx.listener(move |this, _, _, cx| cross(this, cx)))),
        )
        .child(div().id("sheet-body").flex_1().min_h_0().overflow_y_scroll().when_some(scroll, |d, scroll| d.track_scroll(scroll)).px(px(22.)).pb(px(8.)).child(body))
        .child(div().flex_none().px(px(22.)).pt(px(8.)).pb(px(18.)).child(foot));
    div()
        .id("sheet-back")
        .absolute()
        .inset_0()
        .p(px(20.))
        .flex()
        .items_center()
        .justify_center()
        .bg(t.canvas.opacity(0.72))
        .occlude()
        .on_click(cx.listener(move |this, _, _, cx| beside(this, cx)))
        .child(appear(id, card, 8.))
        .into_any_element()
}

fn folder_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

impl VouyApp {
    pub fn show_tides(&mut self, cx: &mut Context<Self>) {
        self.new_thread(cx);
        self.tides.open = true;
        self.tides.confirm = None;
        self.tides.form = false;
        self.tides.error = None;
        if !self.sidebar {
            self.toggle_sidebar(cx);
        }
        self.tides_refresh(cx);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(5)).await;
                let Ok(open) = this.update(cx, |app, _| app.tides.open) else { break };
                if !open {
                    break;
                }
                let _ = this.update(cx, |app, cx| app.tides_refresh(cx));
            }
        })
        .detach();
        cx.notify();
    }

    pub fn tides_refresh(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let list = cx.background_executor().spawn(async { tides::list() }).await;
            let _ = this.update(cx, |app, cx| {
                app.tides.list = list;
                app.refresh_threads();
                cx.notify();
            });
        })
        .detach();
    }

    fn tide_task(&mut self, cx: &mut Context<Self>, job: impl FnOnce() -> Result<(), String> + Send + 'static) {
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { job() }).await;
            let _ = this.update(cx, |app, cx| {
                app.tides.busy = false;
                match res {
                    Ok(()) => {
                        app.tides.error = None;
                        app.tides.form = false;
                        app.tides.name.update(cx, |i, cx| i.clear(cx));
                        app.tides.what.update(cx, |i, cx| i.clear(cx));
                    }
                    Err(e) => app.tides.error = Some(e),
                }
                app.tides_refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn open_tide_form(&mut self, name: &str, what: &str, daily: bool, when: &str, cx: &mut Context<Self>) {
        self.tides.form = true;
        self.tides.error = None;
        self.tides.daily = daily;
        self.tides.access = 0;
        self.tides.folder = self.cwd.clone();
        self.tides.name.update(cx, |i, cx| i.set_text(name.to_string(), cx));
        self.tides.what.update(cx, |i, cx| i.set_text(what.to_string(), cx));
        if daily {
            self.tides.time.update(cx, |i, cx| i.set_text(when.to_string(), cx));
        } else {
            self.tides.amount.update(cx, |i, cx| i.set_text(when.to_string(), cx));
            self.tides.unit = 1;
        }
        cx.notify();
    }

    fn close_tide_form(&mut self, cx: &mut Context<Self>) {
        self.tides.form = false;
        self.tides.error = None;
        cx.notify();
    }

    fn pick_tide_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(tr("Open").into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.first()
            {
                let path = path.to_string_lossy().to_string();
                let _ = this.update(cx, |app, cx| {
                    app.tides.folder = path;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn submit_tide(&mut self, cx: &mut Context<Self>) {
        let what = self.tides.what.read(cx).text().trim().to_string();
        if what.is_empty() {
            self.tides.error = Some(tr("Say what the Tide should do"));
            cx.notify();
            return;
        }
        let schedule = if self.tides.daily {
            let time = self.tides.time.read(cx).text().trim().to_string();
            let valid = time.split_once(':').is_some_and(|(h, m)| h.parse::<u8>().is_ok_and(|h| h < 24) && m.len() == 2 && m.parse::<u8>().is_ok_and(|m| m < 60));
            if !valid {
                self.tides.error = Some(tr("Use a time like 08:00"));
                cx.notify();
                return;
            }
            time
        } else {
            let Ok(n) = self.tides.amount.read(cx).text().trim().parse::<u32>() else {
                self.tides.error = Some(tr("Enter a number"));
                cx.notify();
                return;
            };
            if n == 0 {
                self.tides.error = Some(tr("Enter a number"));
                cx.notify();
                return;
            }
            format!("{n}{}", UNITS[self.tides.unit].0)
        };
        let named = self.tides.name.read(cx).text().trim().to_string();
        let name: String = if named.is_empty() { what.lines().next().unwrap_or("").chars().take(50).collect() } else { named.chars().take(80).collect() };
        let folder = if self.tides.folder.is_empty() { self.cwd.clone() } else { self.tides.folder.clone() };
        let model = self.config("model").map(|c| c.current.clone());
        let access = self.tides.access;
        self.tides.busy = true;
        self.tides.error = None;
        let first = self.tides.list.is_empty();
        self.tide_task(cx, move || {
            tides::create(&name, &what, &folder, model.as_deref(), ACCESS[access], &schedule)?;
            if first {
                tides::ensure_runner();
            }
            Ok(())
        });
        cx.notify();
    }

    fn open_last_run(&mut self, session: &str, cx: &mut Context<Self>) {
        let found = self.projects.iter().flat_map(|p| p.threads.iter()).find(|t| t.id == session).cloned();
        if let Some(t) = found {
            self.open(&t, cx);
        }
    }

    /// The new Tide form.
    fn render_tide_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let s = &self.tides;
        let label = |text: &str| div().pt(px(12.)).pb(px(6.)).text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(t.muted).child(tr(text));
        let choice = |id: &'static str, text: String, on: bool| {
            div()
                .id(id)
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
                .child(text)
        };
        let mut when = div().flex().flex_wrap().items_center().gap(px(4.));
        when = when
            .child(choice("tide-daily", tr("Daily at"), s.daily).on_click(cx.listener(|this, _, _, cx| {
                this.tides.daily = true;
                cx.notify();
            })))
            .child(choice("tide-every", tr("Every"), !s.daily).on_click(cx.listener(|this, _, _, cx| {
                this.tides.daily = false;
                cx.notify();
            })))
            .child(div().w(px(6.)));
        if s.daily {
            when = when.child(div().w(px(84.)).child(field(&s.time, cx).bg(t.hover)));
        } else {
            when = when.child(div().w(px(64.)).child(field(&s.amount, cx).bg(t.hover)));
            for (i, (_, word)) in UNITS.iter().enumerate() {
                when = when.child(choice(["tide-u-m", "tide-u-h", "tide-u-d"][i], tr(word), s.unit == i).on_click(cx.listener(move |this, _, _, cx| {
                    this.tides.unit = i;
                    cx.notify();
                })));
            }
        }
        let access = div().flex().flex_wrap().items_center().gap(px(4.)).children(ACCESS.iter().enumerate().map(|(i, level)| {
            choice(["tide-a-read", "tide-a-edit", "tide-a-full"][i], tides::access_label(level), s.access == i).on_click(cx.listener(move |this, _, _, cx| {
                this.tides.access = i;
                cx.notify();
            }))
        }));
        let folder = div()
            .id("tide-folder")
            .h(px(36.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(14.))
            .bg(t.hover)
            .cursor_pointer()
            .hover(|s| s.bg(t.selected))
            .child(icon("folder", 15., t.muted))
            .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).text_color(t.text).child(folder_name(&s.folder)))
            .child(icon("chevron-right", 11., t.faint))
            .on_click(cx.listener(|this, _, _, cx| this.pick_tide_folder(cx)));
        let body = div()
            .flex()
            .flex_col()
            .child(label("What should it do?"))
            .child(div().id("tide-what").min_h(px(76.)).max_h(px(150.)).overflow_y_scroll().px(px(14.)).py(px(10.)).rounded(px(14.)).bg(t.hover).text_size(px(13.5)).line_height(px(20.)).child(s.what.clone()))
            .child(div().pt(px(8.)).child(field(&s.name, cx).bg(t.hover)))
            .child(label("When"))
            .child(when)
            .child(label("Folder"))
            .child(folder)
            .child(label("Allowed to"))
            .child(access)
            .when(s.access == 2, |d| d.child(div().pt(px(6.)).text_size(px(12.)).text_color(t.muted).child(tr("Runs commands without asking"))))
            .children(s.error.clone().map(|e| div().pt(px(10.)).text_size(px(12.5)).text_color(t.danger).child(e)));
        let busy = s.busy;
        let foot = div()
            .flex()
            .justify_end()
            .gap(px(8.))
            .child(button("tide-cancel", tr("Cancel"), false, cx).on_click(cx.listener(|this, _, _, cx| this.close_tide_form(cx))))
            .child(button("tide-create", tr("Create Tide"), true, cx).when(busy, |d| d.opacity(0.5)).on_click(cx.listener(|this, _, _, cx| {
                if !this.tides.busy {
                    this.submit_tide(cx);
                }
            })));
        sheet("tide-sheet", tr("New Tide"), None, body, foot, |this, cx| this.close_tide_form(cx), cx)
    }

    /// A choice in the sentence, with its menu above it.
    fn sentence_pick(&self, id: &'static str, picture: &str, label: String, rows: Vec<(String, bool)>, pick: impl Fn(&mut Self, usize, &mut Context<Self>) + Clone + 'static, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let open = self.menu.as_deref() == Some(id);
        let menu = open.then(|| {
            let rows: Vec<_> = rows
                .into_iter()
                .enumerate()
                .map(|(i, (label, on))| {
                    let pick = pick.clone();
                    menu_item((id, i), label, on, cx).on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.pending_composer_focus = true;
                        pick(this, i, cx);
                        cx.notify();
                    }))
                })
                .collect();
            let list = div().min_w(px(180.)).p(px(5.)).rounded(px(16.)).bg(t.menu).occlude().on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }));
            deferred(anchored().anchor(Anchor::BottomLeft).snap_to_window_with_margin(px(8.)).child(div().pb(px(6.)).child(appear(id, list.children(rows), 4.)))).priority(1)
        });
        div()
            .flex_none()
            .children(menu)
            .child(
                div()
                    .id(id)
                    .h(px(26.))
                    .px(px(9.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(if open { t.selected } else { t.hover })
                    .hover(|s| s.bg(t.selected))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text)
                    .child(icon(picture, 13., t.muted))
                    .child(div().max_w(px(180.)).truncate().child(label))
                    .child(icon("chevron-down", 10., t.faint))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = (!open).then(|| id.to_string());
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    /// When a new Tide runs, where, and what it may do. The message box shows
    /// this above its text, and the text says what the Tide does.
    pub(crate) fn render_tide_sentence(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let s = &self.tides;
        let when = TIMES[s.when.min(TIMES.len() - 1)];
        let times = TIMES.iter().enumerate().map(|(i, w)| (tides::describe(w), i == s.when)).collect();
        let levels = ACCESS.iter().enumerate().map(|(i, a)| (tides::access_label(a), i == s.may)).collect();
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(13.))
                    .text_color(t.muted)
                    .child(tile("tides", 26.))
                    .child(self.sentence_pick("tide-s-when", "clock", tides::describe(when), times, |this, i, _| this.tides.when = i, cx))
                    .child(tr("in"))
                    .child(div().max_w(px(160.)).truncate().font_weight(FontWeight::MEDIUM).text_color(t.text).child(folder_name(&self.cwd)))
                    .child(self.sentence_pick("tide-s-may", "shield", tides::access_label(ACCESS[s.may]), levels, |this, i, _| this.tides.may = i, cx)),
            )
            .children(s.error.clone().map(|e| div().text_size(px(12.5)).text_color(t.danger).child(e)))
            .into_any_element()
    }

    /// Makes a Tide from the text beside the sentence, then shows it in the list.
    pub(crate) fn tide_sentence_submit(&mut self, text: String, cx: &mut Context<Self>) {
        let what = sentence_work(&text).to_string();
        if what.is_empty() {
            self.tides.error = Some(tr("Say what the Tide should do"));
            return cx.notify();
        }
        if self.tides.busy {
            return;
        }
        let when = TIMES[self.tides.when.min(TIMES.len() - 1)];
        let schedule = when.strip_prefix("daily ").unwrap_or(when);
        let name: String = what.lines().next().unwrap_or("").chars().take(50).collect();
        let (folder, access) = (self.cwd.clone(), ACCESS[self.tides.may]);
        let model = self.config("model").map(|c| c.current.clone());
        self.show_tides(cx);
        self.tides.busy = true;
        self.tides.may = 0;
        self.tide_task(cx, move || {
            tides::create(&name, &what, &folder, model.as_deref(), access, schedule)?;
            tides::ensure_runner();
            Ok(())
        });
        cx.notify();
    }

    /// Past runs of a Tide. Each one is a task that carries the Tide's name.
    fn tide_runs(&self, tide: &Tide) -> Vec<(String, u64)> {
        let mut runs: Vec<(String, u64)> = self
            .projects
            .iter()
            .flat_map(|p| &p.threads)
            .filter(|th| tide.last_session.as_deref() == Some(th.id.as_str()) || (th.title == tide.name && th.workspace == tide.workspace))
            .map(|th| (th.id.clone(), th.updated))
            .collect();
        runs.sort_by_key(|r| std::cmp::Reverse(r.1));
        runs.truncate(20);
        runs
    }

    fn render_tide_details(&self, tide: &Tide, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let id = tide.id.clone();
        let sure = self.tides.confirm.as_deref() == Some(id.as_str());
        let key = |what: &str| SharedString::from(format!("tide-{what}-{id}"));
        let next = match tide.access.as_str() {
            "read" => "edit",
            "edit" => "full",
            _ => "read",
        };
        let (run_id, acc_id, del_id) = (id.clone(), id.clone(), id.clone());
        let failed = tide.last_status.as_deref() == Some("failed");
        let last = tide.last_session.clone();
        let runs = self.tide_runs(tide);
        let rows: Vec<AnyElement> = runs
            .into_iter()
            .enumerate()
            .map(|(i, (session, at))| {
                let newest = last.as_deref() == Some(session.as_str());
                let (picture, ink) = if newest && failed { ("alert", t.danger) } else if newest && tide.running() { ("loading", t.muted) } else { ("clock", t.muted) };
                let text = if newest && failed { tr("Failed") } else if newest && tide.running() { tr("Running now") } else { tr("Finished") };
                div()
                    .id(SharedString::from(format!("tide-ran-{i}")))
                    .h(px(32.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .hover(|s| s.bg(t.hover))
                    .text_size(px(13.))
                    .child(icon(picture, 14., ink))
                    .child(div().flex_1().text_color(t.soft).child(text))
                    .child(div().text_size(px(12.)).text_color(t.muted).child(crate::threads::ago(at)))
                    .child(icon("chevron-right", 11., t.faint))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_last_run(&session, cx)))
                    .into_any_element()
            })
            .collect();
        div()
            .pl(px(62.))
            .pr(px(14.))
            .pb(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().text_size(px(13.)).line_height(px(20.)).text_color(t.soft).child(tide.prompt.clone()))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .when(!tide.running(), |d| {
                        d.child(button(key("run"), tr("Run now"), false, cx).on_click(cx.listener(move |this, _, _, cx| {
                            let id = run_id.clone();
                            if let Some(x) = this.tides.list.iter_mut().find(|x| x.id == id) {
                                x.last_status = Some("running".into());
                            }
                            this.tide_task(cx, move || tides::run_now(&id));
                            cx.notify();
                        })))
                    })
                    .child(button(key("access"), tides::access_label(&tide.access), false, cx).on_click(cx.listener(move |this, _, _, cx| {
                        let id = acc_id.clone();
                        this.tide_task(cx, move || tides::set_access(&id, next));
                    })))
                    .child(button(key("delete"), tr(if sure { "Delete for good?" } else { "Delete" }), false, cx).text_color(t.danger).on_click(cx.listener(move |this, _, _, cx| {
                        let id = del_id.clone();
                        if this.tides.confirm.take().as_deref() == Some(id.as_str()) {
                            this.tide_task(cx, move || tides::remove(&id));
                        } else {
                            this.tides.confirm = Some(id);
                        }
                        cx.notify();
                    }))),
            )
            .child(if rows.is_empty() {
                div().text_size(px(12.5)).text_color(t.muted).child(tr("No runs yet"))
            } else {
                div().mx(px(-10.)).flex().flex_col().children(rows)
            })
            .into_any_element()
    }

    fn render_tide_row(&self, tide: &Tide, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let id = tide.id.clone();
        let open = self.tides.unfolded.as_deref() == Some(id.as_str());
        let picture = kind_of(&format!("{} {}", tide.name, tide.prompt));
        let paused = tide.paused;
        let failed = tide.last_status.as_deref() == Some("failed");
        let (row_id, pause_id) = (id.clone(), id.clone());
        let result = tides::last_text(tide).map(|text| {
            let ink = if failed { t.danger } else { t.muted };
            div().flex().items_center().justify_end().gap(px(5.)).text_size(px(12.)).text_color(ink).when(failed, |d| d.child(icon("alert", 12., ink))).child(text)
        });
        div()
            .rounded(px(16.))
            .when(open, |d| d.bg(t.composer))
            .child(
                div()
                    .id(SharedString::from(format!("tide-{id}")))
                    .px(px(14.))
                    .py(px(11.))
                    .rounded(px(16.))
                    .cursor_pointer()
                    .when(!open, |d| d.hover(|s| s.bg(t.hover)))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(tile(picture, 36.).when(paused, |d| d.opacity(0.45)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_size(px(14.)).line_height(px(20.)).font_weight(FontWeight::MEDIUM).text_color(if paused { t.muted } else { t.text }).child(tide.name.clone()))
                            .child(div().truncate().text_size(px(12.5)).line_height(px(18.)).text_color(t.muted).child(format!("{}  ·  {}", tides::describe(&tide.schedule), folder_name(&tide.workspace)))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .items_end()
                            .child(div().text_size(px(12.5)).line_height(px(20.)).text_color(if paused { t.muted } else { t.soft }).child(tides::next_text(tide)))
                            .children(result),
                    )
                    .child(toggle(SharedString::from(format!("tide-on-{id}")), !paused, cx).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let id = pause_id.clone();
                        if let Some(x) = this.tides.list.iter_mut().find(|x| x.id == id) {
                            x.paused = !paused;
                        }
                        this.tide_task(cx, move || tides::set_paused(&id, !paused));
                        cx.notify();
                    })))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tides.confirm = None;
                        this.tides.unfolded = (!open).then(|| row_id.clone());
                        cx.notify();
                    })),
            )
            .when(open, |d| d.child(self.render_tide_details(tide, cx)))
            .into_any_element()
    }

    /// Ready ideas, for a page with no Tides on it.
    fn render_starters(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let rows = STARTERS.iter().enumerate().map(|(i, (title, prompt, daily, when))| {
            let picture = kind_of(prompt);
            let time = tides::describe(&if *daily { format!("daily {when}") } else { format!("{when}h") });
            div()
                .id(("tide-starter", i))
                .px(px(14.))
                .py(px(11.))
                .rounded(px(16.))
                .hover(|s| s.bg(t.hover))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(tile(picture, 36.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().text_size(px(14.)).line_height(px(20.)).font_weight(FontWeight::MEDIUM).text_color(t.text).child(tr(title)))
                        .child(div().truncate().text_size(px(12.5)).line_height(px(18.)).text_color(t.muted).child(tr(prompt))),
                )
                .child(div().flex_none().text_size(px(12.5)).text_color(t.muted).child(time))
                .child(icon("plus", 14., t.muted))
                .on_click(cx.listener(move |this, _, _, cx| this.open_tide_form(&tr(title), &tr(prompt), *daily, when, cx)))
        });
        div().flex().flex_col().child(div().pl(px(4.)).child(menu_title(tr("Ideas to start with"), cx))).children(rows).into_any_element()
    }

    /// Keeping awake and running while closed, which hold for every Tide.
    fn render_tide_options(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let open = self.menu.as_deref() == Some("tide-options");
        let menu = open.then(|| {
            let awake = crate::db::pref("keep_awake").and_then(|v| v.as_bool()).unwrap_or(true);
            let row = |title: String, note: String, switch: gpui::Stateful<gpui::Div>| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(div().flex_1().min_w_0().child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(t.text).child(title)).child(div().pt(px(1.)).text_size(px(12.)).line_height(px(17.)).text_color(t.muted).child(note)))
                    .child(switch)
            };
            let mut list = div().w(px(320.)).p(px(16.)).flex().flex_col().gap(px(16.)).rounded(px(16.)).bg(t.menu).occlude().on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }));
            list = list.child(row(
                tr("Keep this device awake"),
                tr("While Vouy is open, so no run is missed."),
                toggle("tide-awake", awake, cx).on_click(cx.listener(move |this, _, _, cx| {
                    let _ = crate::db::set_pref("keep_awake", serde_json::json!(!awake));
                    this.sync_keep_awake();
                    cx.notify();
                })),
            ));
            if tides::background_supported() {
                let on = tides::background_enabled();
                list = list.child(row(
                    tr("Run Tides when Vouy is closed"),
                    if cfg!(target_os = "macos") { tr("A Mac that was asleep runs missed Tides when it wakes") } else { tr("A computer that was asleep runs missed Tides when it wakes") },
                    toggle("tide-background", on, cx).on_click(cx.listener(move |this, _, _, cx| {
                        this.tides.error = tides::set_background(!on).err();
                        cx.notify();
                    })),
                ));
            }
            deferred(anchored().anchor(Anchor::TopLeft).snap_to_window_with_margin(px(8.)).child(div().pt(px(6.)).child(appear("tide-options-in", list, -4.)))).priority(1)
        });
        div()
            .flex_none()
            .child(icon_button("tide-options", "sliders", 16., cx, cx.listener(move |this, _, _, cx| {
                this.menu = (!open).then(|| "tide-options".to_string());
                cx.notify();
            })))
            .child(div().flex().justify_end().children(menu))
            .into_any_element()
    }

    pub fn render_tides(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let s = &self.tides;
        let list = if s.list.is_empty() {
            self.render_starters(cx)
        } else {
            div().flex().flex_col().gap(px(2.)).children(s.list.iter().map(|tide| self.render_tide_row(tide, cx)).collect::<Vec<_>>()).into_any_element()
        };
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && this.tides.form {
                    this.close_tide_form(cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div().id("tides").flex_1().min_h_0().overflow_y_scroll().child(
                    div()
                        .w_full()
                        .max_w(px(780.))
                        .mx_auto()
                        .px(px(28.))
                        .pt(px(20.))
                        .pb(px(56.))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .px(px(14.))
                                .pb(px(18.))
                                .flex()
                                .items_start()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(div().text_size(px(24.)).line_height(px(30.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(tr("Tides")))
                                        .child(div().pt(px(2.)).text_size(px(13.5)).line_height(px(20.)).text_color(t.muted).child(tr("Work that Vouy does on its own, on a schedule."))),
                                )
                                .child(self.render_tide_options(cx))
                                .child(button("tide-new", tr("New"), true, cx).on_click(cx.listener(|this, _, _, cx| this.open_tide_form("", "", true, "08:00", cx)))),
                        )
                        .children(s.error.clone().filter(|_| !s.form).map(|e| div().px(px(14.)).pb(px(10.)).text_size(px(12.5)).text_color(t.danger).child(e)))
                        .child(list),
                ),
            )
            .when(s.form, |d| d.child(self.render_tide_form(cx)))
            .into_any_element()
    }
}

/// The work in a message, without the command in front of it.
fn sentence_work(text: &str) -> &str {
    let text = text.trim();
    match text.strip_prefix("/tide") {
        Some(rest) if rest.is_empty() || rest.starts_with(char::is_whitespace) => rest.trim(),
        _ => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_is_not_part_of_the_work() {
        assert_eq!(sentence_work("/tide  check the build "), "check the build");
        assert_eq!(sentence_work("/tide"), "");
        assert_eq!(sentence_work("/tides are nice"), "/tides are nice");
        assert_eq!(sentence_work("check it"), "check it");
    }

    #[test]
    fn every_time_in_the_sentence_reads_as_words() {
        for w in TIMES {
            assert_ne!(tides::describe(w), w);
        }
    }
}
