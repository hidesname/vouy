//! The menus that open while typing `/`, `$` or `@` in the message box, and
//! the small card with the answer to a `$` command.

use gpui::{Anchor, AnyElement, Context, FontWeight, SharedString, Window, anchored, deferred, div, prelude::*, px};

use crate::app::VouyApp;
use crate::commands::{self, Act, Group, Own};
use crate::i18n::tr;
use crate::theme::Theme;
use crate::ui::{icon, icon_button};

#[derive(Clone)]
enum Pick {
    /// Typed as it is, and run when it needs nothing more.
    Command { sigil: char, name: String, needs: bool, ask: bool },
    /// A skill or a server. It can stand anywhere in a message.
    Word(String),
    File { path: String },
}

#[derive(Clone)]
struct Row {
    icon: &'static str,
    group: Group,
    name: String,
    hint: String,
    text: String,
    pick: Pick,
}

/// What is being typed: `/` or `$` with the letters after it.
#[derive(Clone, PartialEq, Debug)]
struct Typing {
    sigil: char,
    query: String,
    /// Where the sign stands in the text.
    at: usize,
}

fn typing(text: &str) -> Option<Typing> {
    if let Some(q) = text.strip_prefix('/')
        && !q.contains(char::is_whitespace)
        && !q.contains('/')
    {
        return Some(Typing { sigil: '/', query: q.to_lowercase(), at: 0 });
    }
    let at = text.rfind(['$', '@'])?;
    let (before, rest) = text.split_at(at);
    let (sigil, q) = (rest.chars().next()?, &rest[1..]);
    let free = before.is_empty() || before.ends_with(char::is_whitespace);
    (free && !q.contains(char::is_whitespace)).then(|| Typing { sigil, query: q.to_lowercase(), at })
}

/// Lower is better. Names count before descriptions.
fn score(q: &str, name: &str, text: &str) -> Option<usize> {
    let name = name.to_lowercase();
    if name.starts_with(q) {
        Some(0)
    } else if name.contains(q) {
        Some(1)
    } else {
        text.to_lowercase().contains(q).then_some(2)
    }
}

impl VouyApp {
    fn command_rows(&self, now: &Typing) -> Vec<Row> {
        let q = now.query.as_str();
        let servers = crate::view_extensions::configured_server_names(self);
        let engine: Vec<(String, String)> = self.session().map(|s| s.commands.clone()).unwrap_or_default();
        commands::remember(engine.iter().map(|e| e.0.clone()).collect(), servers.clone());
        let mut found: Vec<(usize, Row)> = vec![];
        let mut add = |row: Row, english: &str| {
            if found.iter().any(|(_, r)| r.name == row.name) {
                return;
            }
            if let Some(s) = score(q, &row.name, &row.text).or_else(|| score(q, &row.name, english)) {
                found.push((s, row));
            }
        };
        let start = now.at == 0;
        if start {
            for Own { sigil, name, text, hint, run, .. } in commands::own().into_iter().filter(|o| o.sigil == now.sigil) {
                let pick = Pick::Command { sigil, name: name.clone(), needs: commands::needs_argument(&hint), ask: true };
                let text = if text.is_empty() { run } else { text };
                add(Row { icon: if sigil == '$' { "terminal" } else { "slash" }, group: Group::Yours, name, hint, text, pick }, "");
            }
        }
        if now.sigil == '/' {
            for c in commands::ALL {
                let pick = Pick::Command { sigil: '/', name: c.name.into(), needs: commands::needs_argument(c.hint), ask: matches!(c.act, Act::Ask(_)) };
                add(Row { icon: c.icon, group: c.group, name: c.name.into(), hint: hint(c.hint), text: tr(c.text), pick }, c.text);
            }
            for (name, text) in engine {
                let pick = Pick::Command { sigil: '/', name: name.clone(), needs: false, ask: false };
                add(Row { icon: "slash", group: Group::Engine, name, hint: String::new(), text, pick }, "");
            }
        } else {
            if start {
                for (name, ic, _, text, h) in commands::SHELL {
                    let pick = Pick::Command { sigil: '$', name: name.to_string(), needs: commands::needs_argument(h), ask: true };
                    add(Row { icon: ic, group: Group::Shell, name: name.to_string(), hint: hint(h), text: tr(text), pick }, text);
                }
                for (name, ic, text) in commands::QUICK {
                    let pick = Pick::Command { sigil: '$', name: name.to_string(), needs: false, ask: false };
                    add(Row { icon: ic, group: Group::Quick, name: name.to_string(), hint: String::new(), text: tr(text), pick }, text);
                }
            }
            let skills = crate::bundled_skills::catalog().iter().map(|s| (s.slug.to_string(), s.description.to_string()));
            for (name, text) in skills.chain(crate::config::skills().into_iter().map(|s| (s.name, s.description))) {
                add(Row { icon: "ext-skills", group: Group::Skill, name: name.clone(), hint: String::new(), text, pick: Pick::Word(name) }, "");
            }
            for name in servers {
                add(Row { icon: "plug", group: Group::Server, name: name.clone(), hint: String::new(), text: tr("Use this server in the message"), pick: Pick::Word(name) }, "");
            }
        }
        if !q.is_empty() {
            found.sort_by_key(|(s, _)| *s);
        }
        found.into_iter().map(|(_, r)| r).collect()
    }

    fn mention_rows(&mut self, q: &str) -> Vec<Row> {
        let root = std::path::PathBuf::from(self.active_cwd());
        let file = |path: &str| {
            let trimmed = path.trim_end_matches('/');
            let (dir, name) = trimmed.rsplit_once('/').unwrap_or(("", trimmed));
            Row {
                icon: if path.ends_with('/') { "folder" } else { "file" },
                group: Group::Open,
                name: crate::studio::board_title(&root.join(path).to_string_lossy()).unwrap_or_else(|| name.to_string()),
                hint: String::new(),
                text: dir.to_string(),
                pick: Pick::File { path: path.to_string() },
            }
        };
        let servers = crate::view_extensions::configured_server_names(self).into_iter().filter(|n| n.to_lowercase().contains(q)).take(4).map(|n| Row {
            icon: "plug",
            group: Group::Server,
            name: n.clone(),
            hint: String::new(),
            text: tr("Connected server"),
            pick: Pick::File { path: n },
        });
        let mut rows: Vec<Row> = servers.collect();
        let list = self.mention_list();
        let mut scored: Vec<(usize, &String)> = list
            .iter()
            .filter_map(|f| {
                let low = f.to_lowercase();
                let name = low.trim_end_matches('/').rsplit('/').next().unwrap_or(&low);
                let s = if q.is_empty() {
                    f.matches('/').count() * 10 + f.len()
                } else if name.starts_with(q) {
                    f.len()
                } else if low.contains(q) {
                    1000 + f.len()
                } else {
                    return None;
                };
                Some((s, f))
            })
            .collect();
        scored.sort();
        rows.extend(scored.into_iter().take(12).map(|(_, f)| file(f)));
        rows
    }

    fn composer_rows(&mut self, now: &Typing) -> Vec<Row> {
        if now.sigil == '@' { self.mention_rows(&now.query) } else { self.command_rows(now) }
    }

    /// Puts `word` where the person was typing it, ready for the next one.
    fn complete(&mut self, at: usize, word: &str, window: &mut Window, cx: &mut Context<Self>) {
        let kept = self.input.read(cx).text().get(..at).unwrap_or_default().to_string();
        self.input.update(cx, |i, cx| i.set_text(format!("{kept}{word} "), cx));
        self.popup_index = 0;
        window.focus(&gpui::Focusable::focus_handle(self.input.read(cx), cx), cx);
        cx.notify();
    }

    /// `run` is false for Tab, which only completes the word.
    fn pick_row(&mut self, pick: Pick, at: usize, run: bool, window: &mut Window, cx: &mut Context<Self>) {
        match pick {
            Pick::File { path } => {
                self.pick_mention(path, window, cx);
                self.popup_index = 0;
            }
            Pick::Word(name) => self.complete(at, &format!("${name}"), window, cx),
            Pick::Command { sigil, name, needs, .. } => {
                let text = format!("{sigil}{name}");
                // The Tide sentence needs the message box, so it only opens.
                if !run || needs || name == "tide" {
                    return self.complete(0, &text, window, cx);
                }
                self.submit_typed(text, window, cx);
            }
        }
    }

    /// Runs what is typed: a command of the app, a new Tide, or else a message.
    pub(crate) fn submit_typed(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.take_command(&text, window, cx) {
            self.send(text, cx);
        }
    }

    fn take_command(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.composing_tide(text) {
            let empty = commands::split(text).is_none_or(|(_, _, what)| what.is_empty());
            self.tide_sentence_submit(text.to_string(), cx);
            if !empty {
                self.input.update(cx, |i, cx| i.set_text("", cx));
            }
            return true;
        }
        self.try_command(text, window, cx)
    }

    /// Whether the message box shows the sentence that makes a Tide.
    pub(crate) fn composing_tide(&self, text: &str) -> bool {
        !self.sub.is_open() && commands::split(text).is_some_and(|(sigil, name, _)| sigil == '/' && name == "tide") && text.trim_start().starts_with("/tide") && !text.trim_start()[5..].is_empty()
    }

    pub(crate) fn handle_composer_popup_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.sub.is_open() || !matches!(key, "up" | "down" | "enter" | "tab" | "escape") {
            return false;
        }
        let text = self.input.read(cx).text().to_string();
        let now = typing(&text);
        let rows = now.as_ref().map(|n| self.composer_rows(n)).unwrap_or_default();
        let Some(now) = now.filter(|_| !rows.is_empty()) else {
            return key == "enter" && self.take_command(&text, window, cx);
        };
        let count = rows.len();
        let at = self.popup_index.min(count - 1);
        match key {
            "escape" => {
                self.input.update(cx, |i, cx| i.set_text(text[..now.at].to_string(), cx));
                self.popup_index = 0;
                cx.notify();
            }
            "up" | "down" => {
                self.popup_index = if key == "up" { (at + count - 1) % count } else { (at + 1) % count };
                // Group headings take a place in the list too.
                let headed = now.query.is_empty() && now.sigil != '@';
                let heads = if headed { (0..=self.popup_index).filter(|i| *i == 0 || rows[*i].group != rows[i - 1].group).count() } else { 0 };
                let first = self.popup_index == 0;
                self.extras.menu_scroll.scroll_to_item(if first { 0 } else { self.popup_index + heads });
                cx.notify();
            }
            _ => {
                // What is typed in full wins over the marked row, so `/new` is never something else.
                let hidden = now.sigil == '$' && commands::HIDDEN.iter().any(|h| h.0 == now.query);
                if key == "enter" && hidden && !rows.iter().any(|r| r.name == now.query) {
                    return self.take_command(&text, window, cx);
                }
                self.pick_row(rows[at].pick.clone(), now.at, key == "enter", window, cx);
            }
        }
        true
    }

    pub(crate) fn composer_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *Theme::get(cx);
        let now = typing(self.input.read(cx).text())?;
        let rows = self.composer_rows(&now);
        if rows.is_empty() {
            return None;
        }
        let sel = self.popup_index.min(rows.len() - 1);
        let files = now.sigil == '@';
        let headed = now.query.is_empty() && !files;
        let mut list: Vec<AnyElement> = vec![];
        let mut last = None;
        for (i, row) in rows.into_iter().enumerate() {
            if headed && last != Some(row.group) {
                list.push(div().px(px(9.)).pt(px(if last.is_none() { 4. } else { 12. })).pb(px(4.)).text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(t.muted).child(tr(row.group.label())).into_any_element());
            }
            last = Some(row.group);
            let active = i == sel;
            let (pick, at) = (row.pick.clone(), now.at);
            let ask = matches!(row.pick, Pick::Command { ask: true, .. });
            list.push(
                div()
                    .id(("composer-row", i))
                    .h(px(32.))
                    .flex_none()
                    .px(px(9.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(t.selected))
                    .hover(|s| s.bg(t.hover))
                    .child(icon(row.icon, 16., if active { t.text } else { t.muted }).flex_none())
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(230.))
                            .flex()
                            .items_baseline()
                            .gap(px(6.))
                            .child(div().truncate().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(t.text).child(if files { row.name } else { format!("{}{}", now.sigil, row.name) }))
                            .when(!row.hint.is_empty(), |d| d.child(div().flex_none().text_size(px(12.)).text_color(t.faint).child(row.hint))),
                    )
                    .child(div().flex_1().min_w_0().truncate().when(!files, |d| d.text_right()).text_size(px(12.5)).text_color(t.muted).child(row.text))
                    // A click on a request to the model leaves room to add to it.
                    .on_click(cx.listener(move |this, _, window, cx| this.pick_row(pick.clone(), at, !ask, window, cx)))
                    .into_any_element(),
            );
        }
        let key = |k: &'static str, what: &str| {
            div().flex().items_center().gap(px(5.)).child(div().px(px(5.)).h(px(17.)).flex().items_center().rounded(px(5.)).bg(t.hover).text_size(px(11.)).text_color(t.soft).child(k)).child(tr(what))
        };
        let foot = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .px(px(9.))
            .pt(px(7.))
            .pb(px(3.))
            .text_size(px(11.5))
            .text_color(t.faint)
            .child(key("↑↓", "Choose"))
            .child(key("↵", if files { "Add" } else { "Run" }))
            .when(!files, |d| d.child(key("tab", "Complete")))
            .child(key("esc", "Close"));
        // On the first screen there is only room below the message box.
        let below = self.is_empty_thread();
        let panel = div()
            .id("composer-menu")
            .map(|d| if below { d.mt(px(8.)) } else { d.mb(px(8.)) })
            .w(px(540.))
            .p(px(5.))
            .rounded(px(16.))
            .bg(t.menu)
            .occlude()
            .child(div().id("composer-menu-list").max_h(px(300.)).overflow_y_scroll().track_scroll(&self.extras.menu_scroll).flex().flex_col().children(list))
            .child(foot);
        Some(deferred(anchored().anchor(if below { Anchor::TopLeft } else { Anchor::BottomLeft }).snap_to_window_with_margin(px(8.)).child(crate::ui::appear("composer-menu-in", panel, if below { -6. } else { 6. }))).priority(1).into_any_element())
    }

    /// The answer to the last `$` command.
    pub(crate) fn quick_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *Theme::get(cx);
        let q = self.extras.quick.clone().filter(|q| q.task == self.active)?;
        let copy = q.body.clone();
        let picture = match &q.look {
            // Shown from the head down, so the face is never cut off.
            Some(look) => crate::sprite::sprite("quick-look", format!("{look}-happy"), 76.).once_then(format!("{look}-idle")).into_any_element(),
            None => div().pt(px(1.)).px(px(2.)).child(icon(q.icon, 16., t.muted)).into_any_element(),
        };
        let long = q.body.lines().count() > 6;
        let card = div()
            .flex()
            .when(q.look.is_some() || q.body.is_empty(), |d| d.items_center())
            .gap(px(12.))
            .p(px(12.))
            .rounded(px(16.))
            .bg(t.composer)
            .child(picture)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(div().text_size(px(if q.look.is_some() { 14. } else { 12.5 })).text_color(if q.look.is_some() { t.text } else { t.muted }).child(q.title.clone()))
                    .when(!q.body.is_empty(), |d| {
                        d.child(
                            div()
                                .id("quick-body")
                                .max_h(px(160.))
                                .overflow_y_scroll()
                                .text_size(px(if long { 12. } else { 14. }))
                                .line_height(px(if long { 18. } else { 21. }))
                                .text_color(t.text)
                                .when(long, |d| d.font_family("Geist Mono"))
                                .children(q.body.lines().map(|l| div().child(l.to_string()))),
                        )
                    }),
            )
            .when(!copy.is_empty(), |d| d.child(icon_button("quick-copy", "copy", 14., cx, move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()))).size(px(24.))))
            .child(
                icon_button("quick-close", "close", 14., cx, cx.listener(|this, _, _, cx| {
                    this.extras.quick = None;
                    cx.notify();
                }))
                .size(px(24.)),
            );
        Some(crate::ui::appear(SharedString::from(format!("quick-{}", q.title)), card, 4.).into_any_element())
    }
}

/// The hint is translated without its brackets.
fn hint(raw: &str) -> String {
    let word = raw.trim_matches(['<', '>', '[', ']']);
    if word.is_empty() { String::new() } else { tr(word) }
}

/// A sent message with its commands in blue. `None` when it has none.
pub fn sent_text(body: &str, t: &Theme, size: f32) -> Option<AnyElement> {
    let ranges = commands::ranges(body);
    let first = body.trim_start().lines().next()?;
    let lead = body.len() - body.trim_start().len();
    let line_end = lead + first.len();
    let marks: Vec<_> = ranges.into_iter().filter(|r| r.end <= line_end).map(|r| (r.start - lead..r.end - lead, gpui::HighlightStyle { color: Some(crate::markdown::link_color(t)), ..Default::default() })).collect();
    if marks.is_empty() {
        return None;
    }
    let rest = body[line_end..].trim().to_string();
    let line = gpui::StyledText::new(first.to_string()).with_highlights(marks);
    Some(div().flex().flex_col().gap(px(6.)).child(div().child(line)).when(!rest.is_empty(), |d| d.child(crate::markdown::render(&rest, t, size))).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_what_is_being_typed() {
        let at = |t: &str| typing(t).map(|n| (n.sigil, n.query, n.at));
        assert_eq!(at("/Pl"), Some(('/', "pl".into(), 0)));
        assert_eq!(at("/plan x"), None);
        assert_eq!(at("/usr/bin"), None);
        assert_eq!(at("$"), Some(('$', "".into(), 0)));
        assert_eq!(at("make a $pd"), Some(('$', "pd".into(), 7)));
        assert_eq!(at("é @src/ma"), Some(('@', "src/ma".into(), 3)));
        assert_eq!(at("a@b.com"), None);
        assert_eq!(at("costs 5$ now"), None);
    }

    #[test]
    fn names_rank_before_descriptions() {
        assert_eq!(score("pl", "plan", ""), Some(0));
        assert_eq!(score("an", "plan", ""), Some(1));
        assert_eq!(score("steps", "plan", "Write steps"), Some(2));
        assert_eq!(score("zzz", "plan", "Write steps"), None);
    }
}
