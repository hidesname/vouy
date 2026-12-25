//! What was done on a day: the tasks, how much was said and which files
//! changed. Read from the tasks' own logs, so no model is asked.

use std::collections::HashSet;
use std::io::BufRead;
use std::ops::Range;
use std::path::Path;

use gpui::{Context, Window};
use serde_json::Value;

use super::palette::Mode;
use crate::app::VouyApp;
use crate::i18n::tr;

/// How many days one can go back.
pub const DAYS: u8 = 6;

#[derive(Clone)]
struct Place {
    id: String,
    title: String,
    project: String,
    children: Vec<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Done {
    pub id: String,
    pub title: String,
    pub project: String,
    pub messages: usize,
    pub files: usize,
    last: u64,
}

#[derive(Default)]
pub struct Day {
    pub back: u8,
    pub busy: bool,
    pub tasks: Vec<Done>,
    date: String,
    run: u64,
}

impl Day {
    pub fn name(&self) -> String {
        match self.back {
            0 => tr("Today"),
            1 => tr("Yesterday"),
            _ => self.date.clone(),
        }
    }

    pub fn total(&self) -> String {
        let sum = |f: fn(&Done) -> usize| self.tasks.iter().map(f).sum::<usize>();
        crate::tf!("Tasks: {tasks} · Messages: {messages} · Files changed: {files}", tasks = self.tasks.len(), messages = sum(|d| d.messages), files = sum(|d| d.files))
    }

    fn markdown(&self) -> String {
        let mut out = format!("## {}\n\n{}\n", if self.back < 2 && !self.date.is_empty() { format!("{} ({})", self.name(), self.date) } else { self.name() }, self.total());
        let mut projects: Vec<&str> = vec![];
        for d in &self.tasks {
            if !projects.contains(&d.project.as_str()) {
                projects.push(&d.project);
            }
        }
        for p in projects {
            out.push_str(&format!("\n### {p}\n\n"));
            for d in self.tasks.iter().filter(|d| d.project == p) {
                out.push_str(&format!("- {}{}\n", d.title, if d.files > 0 { format!(" ({})", counts(d)) } else { String::new() }));
            }
        }
        out
    }
}

/// The quiet detail of a task.
pub fn counts(d: &Done) -> String {
    let messages = crate::tf!("Messages: {n}", n = d.messages);
    if d.files == 0 { messages } else { format!("{messages} · {}", crate::tf!("Files: {n}", n = d.files)) }
}

/// The day's first and last moment in this computer's time, and its date.
fn bounds(back: u8) -> Option<(Range<u64>, String)> {
    let at = |shift: i32| format!("CAST(strftime('%s','now','localtime','start of day','{shift} day','utc') AS INTEGER)");
    let sql = format!("SELECT {}, {}, date('now','localtime','-{back} day')", at(-i32::from(back)), at(1 - i32::from(back)));
    let row = rusqlite::Connection::open_in_memory().ok()?.query_row(&sql, [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?))).ok()?;
    Some((row.0.max(0) as u64 * 1000..row.1.max(0) as u64 * 1000, row.2))
}

/// Messages, changed files and the last sign of life in one log.
fn tally(log: impl BufRead, day: &Range<u64>, files: &mut HashSet<String>) -> (usize, u64) {
    let (mut messages, mut last) = (0, 0);
    for line in log.lines().map_while(Result::ok) {
        if !line.contains("\"type\":\"user\"") && !line.contains("\"type\":\"turn_end\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        let Some(ts) = v["ts"].as_u64().filter(|ts| day.contains(ts)) else { continue };
        match v["type"].as_str() {
            Some("user") if !crate::threads::visible_prompt(v["data"]["text"].as_str().unwrap_or_default()).is_empty() => messages += 1,
            Some("turn_end") => {
                let changed = v["data"]["files"].as_array().into_iter().flatten().filter(|f| matches!(f["action"].as_str(), Some("edit" | "write" | "delete" | "move")) && f["status"] == "success");
                files.extend(changed.filter_map(|f| f["path"].as_str().map(String::from)));
            }
            _ => continue,
        }
        last = last.max(ts);
    }
    (messages, last)
}

fn collect(root: &Path, places: Vec<Place>, day: &Range<u64>) -> Vec<Done> {
    let open = |id: &str| {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
            return None;
        }
        let file = std::fs::File::open(root.join(id).join("log.jsonl")).ok()?;
        // Nothing written since the day began, so nothing of that day is in it.
        let touched = file.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64;
        (touched >= day.start).then(|| std::io::BufReader::new(file))
    };
    let mut out: Vec<Done> = places
        .into_iter()
        .filter_map(|p| {
            let mut files = HashSet::new();
            let (messages, last) = tally(open(&p.id)?, day, &mut files);
            for log in p.children.iter().filter_map(|c| open(c)) {
                tally(log, day, &mut files);
            }
            (messages > 0 || !files.is_empty()).then(|| Done { id: p.id, title: p.title, project: p.project, messages, files: files.len(), last })
        })
        .collect();
    out.sort_by_key(|d| std::cmp::Reverse(d.last));
    out
}

impl VouyApp {
    pub(crate) fn open_today(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_palette(Mode::Today, window, cx);
        if self.extras.palette.open == Some(Mode::Today) {
            self.show_day(0, cx);
        }
    }

    pub(super) fn show_day(&mut self, back: u8, cx: &mut Context<Self>) {
        let day = &mut self.extras.day;
        let run = day.run + 1;
        *day = Day { back, busy: true, run, ..Default::default() };
        let places: Vec<Place> = self
            .projects
            .iter()
            .flat_map(|p| p.threads.iter().map(|t| Place { id: t.id.clone(), title: t.title.clone(), project: p.name.clone(), children: t.children.iter().map(|c| c.id.clone()).collect() }))
            .collect();
        cx.spawn(async move |this, cx| {
            let (tasks, date) = cx
                .background_executor()
                .spawn(async move {
                    let Some((day, date)) = bounds(back) else { return Default::default() };
                    (collect(&crate::config::dir().join("sessions/v2"), places, &day), date)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                let day = &mut app.extras.day;
                if day.run == run {
                    (day.tasks, day.date, day.busy) = (tasks, date, false);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn copy_day(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(self.extras.day.markdown()));
        self.extras_notice(tr("Copied as Markdown."), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_day_starts_at_midnight_and_the_days_meet() {
        let (today, date) = bounds(0).unwrap();
        let (before, _) = bounds(1).unwrap();
        let now = crate::threads::now_ms();
        assert!(today.contains(&now), "{today:?} {now}");
        assert_eq!(before.end, today.start);
        // A day can be an hour shorter or longer when the clocks change.
        assert!((22..=26).contains(&((today.end - today.start) / 3_600_000)));
        assert_eq!(date.len(), 10);
    }

    fn log(rows: &[(u64, &str, Value)]) -> String {
        rows.iter().map(|(ts, kind, data)| json!({"ts": ts, "type": kind, "data": data}).to_string()).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn counts_only_that_day_and_real_changes() {
        let file = |path: &str, action: &str, status: &str| json!({"path": path, "action": action, "status": status});
        let text = log(&[
            (5, "user", json!({"text": "too early"})),
            (10, "user", json!({"text": "hello"})),
            (11, "user", json!({"text": "<system-reminder>x</system-reminder>"})),
            (12, "turn_end", json!({"files": [file("a", "edit", "success"), file("a", "write", "success"), file("b", "read", "success"), file("c", "edit", "failure")]})),
            (20, "user", json!({"text": "too late"})),
        ]);
        let mut files = HashSet::new();
        assert_eq!(tally(text.as_bytes(), &(10..20), &mut files), (1, 12));
        assert_eq!(files.into_iter().collect::<Vec<_>>(), ["a"]);
    }

    #[test]
    fn files_of_subagents_count_for_their_task() {
        let root = std::env::temp_dir().join(format!("vouy-today-{}", std::process::id()));
        for (id, body) in [("one", log(&[(10, "user", json!({"text": "go"}))])), ("kid", log(&[(11, "turn_end", json!({"files": [{"path": "x", "action": "write", "status": "success"}]}))])), ("idle", log(&[(99, "user", json!({"text": "later"}))]))] {
            std::fs::create_dir_all(root.join(id)).unwrap();
            std::fs::write(root.join(id).join("log.jsonl"), body).unwrap();
        }
        let place = |id: &str, kids: &[&str]| Place { id: id.into(), title: id.into(), project: "p".into(), children: kids.iter().map(|k| k.to_string()).collect() };
        let got = collect(&root, vec![place("one", &["kid"]), place("idle", &[]), place("gone", &[])], &(0..50));
        assert_eq!(got, [Done { id: "one".into(), title: "one".into(), project: "p".into(), messages: 1, files: 1, last: 10 }]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn markdown_groups_by_project() {
        let done = |title: &str, project: &str, files| Done { id: "x".into(), title: title.into(), project: project.into(), messages: 2, files, last: 0 };
        let day = Day { date: "2026-01-02".into(), tasks: vec![done("Fix login", "app", 3), done("Write docs", "site", 0), done("Tests", "app", 0)], ..Default::default() };
        assert_eq!(day.markdown(), "## Today (2026-01-02)\n\nTasks: 3 · Messages: 6 · Files changed: 3\n\n### app\n\n- Fix login (Messages: 2 · Files: 3)\n- Tests\n\n### site\n\n- Write docs\n");
    }
}
