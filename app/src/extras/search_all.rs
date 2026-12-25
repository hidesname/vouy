//! Search what was said in every task, with the words around the match.

use std::io::BufRead;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::{Context, Window};

use super::palette::Mode;
use crate::app::VouyApp;

const MAX_TASKS: usize = 40;
const BEFORE: usize = 36;
const AFTER: usize = 90;

/// A task that can be searched.
#[derive(Clone)]
struct Place {
    id: String,
    title: String,
    project: String,
    updated: u64,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Hit {
    pub id: String,
    pub title: String,
    pub project: String,
    pub text: String,
    pub mark: Range<usize>,
}

#[derive(Default)]
pub struct Found {
    /// What `hits` answer.
    pub query: String,
    pub hits: Vec<Hit>,
    pub busy: bool,
    run: Arc<AtomicU64>,
}

fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Where `query`, already in small letters, is in `text`, whatever the case.
fn find_fold(text: &str, query: &str) -> Option<Range<usize>> {
    let (mut low, mut from) = (String::with_capacity(text.len()), Vec::with_capacity(text.len()));
    for (i, c) in text.char_indices() {
        for l in c.to_lowercase() {
            low.push(l);
            from.extend(std::iter::repeat_n((i, i + c.len_utf8()), l.len_utf8()));
        }
    }
    let at = low.find(query).filter(|_| !query.is_empty())?;
    Some(from[at].0..from[at + query.len() - 1].1)
}

/// One line around the first match, and where the match is in it.
fn snippet(text: &str, query: &str) -> (String, Range<usize>) {
    let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let (flat, query) = (words(text), words(query));
    let Some(hit) = find_fold(&flat, &query) else { return (flat.chars().take(BEFORE + AFTER).collect(), 0..0) };
    let start = flat[..hit.start].char_indices().rev().nth(BEFORE - 1).map_or(0, |(i, _)| i);
    let end = flat[hit.end..].char_indices().nth(AFTER).map_or(flat.len(), |(i, _)| hit.end + i);
    let lead = if start > 0 { "…" } else { "" };
    let shift = |i: usize| i - start + lead.len();
    let tail = if end < flat.len() { "…" } else { "" };
    (format!("{lead}{}{tail}", &flat[start..end]), shift(hit.start)..shift(hit.end))
}

/// What the person or Vouy said in this line of a task's log.
fn said(line: &str) -> Option<String> {
    let user = line.contains("\"type\":\"user\"");
    if !user && !line.contains("\"type\":\"assistant\"") {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let text = v["data"]["text"].as_str()?;
    match v["type"].as_str()? {
        "user" => Some(crate::threads::visible_prompt(text).to_string()),
        "assistant" => Some(text.split(crate::engine::FOLLOWUP_TAG).next().unwrap_or_default().to_string()),
        _ => None,
    }
}

/// The latest match of each task, newest task first.
fn scan(root: &Path, mut places: Vec<Place>, query: &str, stopped: &dyn Fn() -> bool) -> Vec<Hit> {
    let query = query.trim().to_lowercase();
    places.sort_by_key(|p| std::cmp::Reverse(p.updated));
    let mut out = vec![];
    for p in places.into_iter().filter(|p| safe_id(&p.id)) {
        if out.len() == MAX_TASKS || stopped() {
            break;
        }
        let Ok(file) = std::fs::File::open(root.join(&p.id).join("log.jsonl")) else { continue };
        let last = std::io::BufReader::new(file).lines().map_while(Result::ok).filter_map(|l| said(&l)).filter(|t| t.to_lowercase().contains(&query)).last();
        if let Some(text) = last {
            let (text, mark) = snippet(&text, &query);
            out.push(Hit { id: p.id, title: p.title, project: p.project, text, mark });
        }
    }
    out
}

pub fn long_enough(query: &str) -> bool {
    let q = query.trim();
    q.chars().count() >= 2 || q.chars().any(|c| !c.is_ascii())
}

impl VouyApp {
    pub(crate) fn search_all(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_palette(Mode::Search, window, cx);
        if !text.is_empty() && self.extras.palette.open == Some(Mode::Search) {
            self.extras.palette.type_in(text, cx);
        }
    }

    /// Looks again after the words changed. Only the latest search counts.
    pub(super) fn search_all_changed(&mut self, query: String, cx: &mut Context<Self>) {
        let found = &mut self.extras.found;
        let run = found.run.clone();
        let mine = run.fetch_add(1, Ordering::Relaxed) + 1;
        if !long_enough(&query) {
            (found.query, found.hits, found.busy) = (query, vec![], false);
            return cx.notify();
        }
        found.busy = true;
        let places: Vec<Place> = self
            .projects
            .iter()
            .flat_map(|p| p.threads.iter().map(|t| Place { id: t.id.clone(), title: t.title.clone(), project: p.name.clone(), updated: t.updated }))
            .collect();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(160)).await;
            if run.load(Ordering::Relaxed) != mine {
                return;
            }
            let (words, seen) = (query.clone(), run.clone());
            let hits = cx
                .background_executor()
                .spawn(async move { scan(&crate::config::dir().join("sessions/v2"), places, &words, &|| seen.load(Ordering::Relaxed) != mine) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if run.load(Ordering::Relaxed) == mine {
                    let found = &mut app.extras.found;
                    (found.query, found.hits, found.busy) = (query, hits, false);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Stops a search and lets go of what it found.
    pub(super) fn search_all_done(&mut self) {
        let found = &mut self.extras.found;
        found.run.fetch_add(1, Ordering::Relaxed);
        (found.query, found.hits, found.busy) = (String::new(), vec![], false);
    }

    /// Opens the task and goes to the match once its messages are there.
    pub(super) fn open_hit(&mut self, id: String, query: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(thread) = self.projects.iter().flat_map(|p| p.threads.iter()).find(|t| t.id == id).cloned() else { return };
        self.open(&thread, cx);
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..200 {
                let done = this.update_in(cx, |app, window, cx| {
                    if app.active.as_ref() != Some(&id) {
                        return true;
                    }
                    if app.opening.contains_key(&id) || app.is_empty_thread() {
                        return false;
                    }
                    app.open_find(window, cx);
                    app.find_text(&query, cx);
                    true
                });
                if done.unwrap_or(true) {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(100)).await;
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_match_is_found_in_any_case_and_script() {
        assert_eq!(find_fold("Fix the PARSER", "parser"), Some(8..14));
        let text = "İstanbul Übung";
        assert_eq!(&text[find_fold(text, "übung").unwrap()], "Übung", "small letters can take more room");
        assert_eq!(find_fold("abc", ""), None);
        assert_eq!(find_fold("abc", "x"), None);
    }

    #[test]
    fn a_snippet_is_one_line_with_the_match_marked() {
        let long = format!("{}\n\n  the Needle\tis here {}", "é ".repeat(100), "z".repeat(300));
        let (text, mark) = snippet(&long, "needle  is");
        assert_eq!(&text[mark], "Needle is");
        assert!(text.starts_with('…') && text.ends_with('…') && !text.contains('\n'));
        let (text, mark) = snippet("Needle", "needle");
        assert_eq!((text.as_str(), mark), ("Needle", 0..6));
    }

    #[test]
    fn searches_what_was_said_and_nothing_else() {
        let root = std::env::temp_dir().join(format!("vouy-search-{}", std::process::id()));
        let write = |id: &str, lines: &[(&str, &str)]| {
            std::fs::create_dir_all(root.join(id)).unwrap();
            let body: Vec<_> = lines.iter().map(|(kind, text)| serde_json::json!({"type": kind, "data": {"text": text}}).to_string()).collect();
            std::fs::write(root.join(id).join("log.jsonl"), body.join("\n")).unwrap();
        };
        write("old", &[("user", "about Tokens"), ("assistant", "the tokens are counted")]);
        write("new", &[("user", "<vouy-command>tokens</vouy-command>\nhello"), ("tool_result", "tokens")]);
        write("top", &[("assistant", "no TOKENS left")]);
        let places = || [("old", 1), ("new", 2), ("top", 3), ("../old", 4)].map(|(id, updated)| Place { id: id.into(), title: id.into(), project: "p".into(), updated }).to_vec();
        let hits = scan(&root, places(), " tokens ", &|| false);
        assert_eq!(hits.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(), ["top", "old"], "newest first, and only what was said");
        assert_eq!(hits[1].text, "the tokens are counted", "the latest match of a task");
        assert!(scan(&root, places(), "tokens", &|| true).is_empty(), "a newer search stops it");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn one_letter_is_too_little_except_where_it_is_a_word() {
        assert!(!long_enough(" a "));
        assert!(long_enough("ab"));
        assert!(long_enough("猫"));
    }
}
