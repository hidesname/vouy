//! Every message the person sent in the open task, to jump back to one.

use std::time::Duration;

use gpui::Context;

use crate::app::VouyApp;
use crate::session::Item;

const LINE: usize = 160;

#[derive(Clone, PartialEq, Debug)]
pub struct Sent {
    /// Its place among the task's items.
    pub at: usize,
    pub nth: usize,
    pub text: String,
    /// How the answer starts.
    pub answer: String,
}

fn line(text: &str) -> String {
    let (text, _) = crate::media_viewer::split_message(text);
    let first = text.lines().map(|l| l.trim().trim_start_matches(['#', '>', '-', '*', ' '])).find(|l| !l.is_empty()).unwrap_or_default();
    first.chars().filter(|c| !matches!(c, '*' | '`')).take(LINE).collect()
}

/// The messages that hold every word of `query`, or whose answer does. Newest first.
pub fn list(items: &[Item], query: &str) -> Vec<Sent> {
    let query = query.to_lowercase();
    let mut out = vec![];
    let mut nth = 0;
    for (at, item) in items.iter().enumerate() {
        let Item::User { text, .. } = item else { continue };
        nth += 1;
        let answers = items[at + 1..].iter().take_while(|i| !matches!(i, Item::User { .. })).filter_map(|i| if let Item::Agent { text, .. } = i { Some(text.split(crate::engine::FOLLOWUP_TAG).next().unwrap_or_default()) } else { None });
        let answers: Vec<&str> = answers.collect();
        let hay = if query.is_empty() { String::new() } else { format!("{text} {}", answers.join(" ")).to_lowercase() };
        if query.split_whitespace().all(|w| hay.contains(w)) {
            // The last thing said is the answer. What comes before is on the way to it.
            let answer = answers.iter().rev().map(|a| line(a)).find(|l| !l.is_empty()).unwrap_or_default();
            out.push(Sent { at, nth, text: line(text), answer });
        }
    }
    out.reverse();
    out
}

impl VouyApp {
    /// Scrolls to a message and tints it for a moment.
    pub(super) fn go_to_message(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(id) = self.session().filter(|s| at < s.items.len()).map(|s| s.id.clone()) else { return };
        self.sub_forget_open();
        self.reveal_item(at);
        let find = &mut self.extras.find;
        find.pointed = true;
        find.current = Some((id, at));
        let shown = find.current.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1600)).await;
            let _ = this.update(cx, |app, cx| {
                let find = &mut app.extras.find;
                if find.current == shown {
                    find.pointed = false;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_messages_newest_first_with_the_answer() {
        let user = |t: &str| Item::User { text: t.into(), mid: None };
        let agent = |t: &str| Item::Agent { text: t.into(), mid: None };
        let items = [user("\nFix the parser\nplease"), agent("Looking."), agent("## **Fixed** `parse`\nmore about Unicode"), user("thanks"), user("now the tests")];
        let all = list(&items, "");
        assert_eq!(all.iter().map(|s| (s.at, s.nth, s.text.as_str())).collect::<Vec<_>>(), [(4, 3, "now the tests"), (3, 2, "thanks"), (0, 1, "Fix the parser")]);
        assert_eq!(all[2].answer, "Fixed parse");
        assert_eq!(all[0].answer, "");
        assert_eq!(list(&items, "unicode PARSER").len(), 1, "words from the answer count too");
        assert!(list(&items, "nothing").is_empty());
        assert!(list(&[], "").is_empty());
    }
}
