//! Messages sent while Vouy works wait their turn. Here they can be put in
//! another order, taken back or removed.

use std::collections::VecDeque;

use gpui::Context;
use serde_json::Value;

use crate::app::VouyApp;

type Queue = VecDeque<(String, Value)>;

/// Swaps a message with its neighbour. Returns its new place.
fn shift(queue: &mut Queue, at: usize, up: bool) -> Option<usize> {
    let to = if up { at.checked_sub(1)? } else { at + 1 };
    if at >= queue.len() || to >= queue.len() {
        return None;
    }
    queue.swap(at, to);
    Some(to)
}

/// What was typed, and the files that go with it.
fn unpack(text: &str, prompt: &Value) -> (String, Vec<String>) {
    let (body, media) = crate::media_viewer::split_message(text);
    let mut files: Vec<String> = media.into_iter().map(|m| m.path.display().to_string()).collect();
    for part in prompt.as_array().into_iter().flatten() {
        if let Some(path) = part["resource"]["uri"].as_str().and_then(crate::markdown::local_file_path) {
            if !files.contains(&path) {
                files.push(path);
            }
        }
    }
    (body.lines().filter(|l| !l.starts_with("📎 ")).collect::<Vec<_>>().join("\n").trim().to_string(), files)
}

impl VouyApp {
    fn waiting_mut(&mut self) -> Option<&mut Queue> {
        self.active.as_ref().and_then(|id| self.sessions.get_mut(id)).map(|s| &mut s.queue)
    }

    pub(super) fn waiting(&self) -> Vec<String> {
        self.session().into_iter().flat_map(|s| s.queue.iter().map(|(text, _)| text.clone())).collect()
    }

    /// The first one can be sent at any moment, so a message is only touched
    /// while it is still where the person saw it.
    fn still_waiting(&mut self, at: usize, text: &str) -> Option<&mut Queue> {
        self.waiting_mut().filter(|q| q.get(at).is_some_and(|m| m.0 == text))
    }

    pub(super) fn waiting_move(&mut self, at: usize, text: &str, up: bool, cx: &mut Context<Self>) -> Option<usize> {
        let to = shift(self.still_waiting(at, text)?, at, up);
        cx.notify();
        to
    }

    pub(super) fn waiting_remove(&mut self, at: usize, text: &str, cx: &mut Context<Self>) {
        if let Some(q) = self.still_waiting(at, text) {
            q.remove(at);
        }
        cx.notify();
    }

    /// Takes a message out of the line and back into the message box.
    pub(super) fn waiting_edit(&mut self, at: usize, text: &str, cx: &mut Context<Self>) {
        let Some((text, prompt)) = self.still_waiting(at, text).and_then(|q| q.remove(at)) else { return cx.notify() };
        let (body, files) = unpack(&text, &prompt);
        for f in files {
            if !self.attachments.contains(&f) {
                self.attachments.push(f);
            }
        }
        self.add_to_message(&body, cx);
    }

    /// Puts text in the message box, below what is there.
    pub(super) fn add_to_message(&mut self, text: &str, cx: &mut Context<Self>) {
        let now = self.input.read(cx).text().trim_end().to_string();
        let next = if now.is_empty() { text.to_string() } else { format!("{now}\n{text}") };
        self.input.update(cx, |i, cx| i.set_text(next, cx));
        self.pending_composer_focus = true;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn messages_move_one_place_and_stop_at_the_ends() {
        let mut q: Queue = ["a", "b", "c"].map(|t| (t.to_string(), json!([t]))).into();
        let order = |q: &Queue| q.iter().map(|m| m.0.as_str()).collect::<String>();
        assert_eq!(shift(&mut q, 2, true), Some(1));
        assert_eq!(order(&q), "acb");
        assert_eq!(q[1].1, json!(["c"]), "what is sent moves with it");
        assert_eq!(shift(&mut q, 0, true), None);
        assert_eq!(shift(&mut q, 2, false), None);
        assert_eq!(shift(&mut q, 9, true), None);
        assert_eq!(order(&q), "acb");
    }

    #[test]
    fn taking_a_message_back_keeps_its_lines_and_files() {
        let file = std::env::temp_dir().join("a note.txt");
        let uri = crate::app::local_file_uri(&file);
        let prompt = json!([{"type": "text", "text": "x"}, {"type": "resource", "resource": {"uri": uri, "text": "Attached file"}}]);
        let (text, files) = unpack("first\nsecond\n📎 a note.txt", &prompt);
        assert_eq!(text, "first\nsecond");
        assert_eq!(files.iter().map(std::path::PathBuf::from).collect::<Vec<_>>(), [file]);
        assert_eq!(unpack("plain", &json!([])), ("plain".into(), vec![]));
    }
}
