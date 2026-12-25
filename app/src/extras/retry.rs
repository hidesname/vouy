//! Sends the last message again, to another model, in the same task.

use gpui::Context;
use serde_json::json;

use crate::app::VouyApp;
use crate::i18n::tr;
use crate::session::{ConfigOption, Item};

impl VouyApp {
    pub(crate) fn last_message(&self) -> Option<String> {
        self.session()?.items.iter().rev().find_map(|i| if let Item::User { text, .. } = i { Some(text.clone()) } else { None })
    }

    pub(crate) fn retry_with(&mut self, model: String, cx: &mut Context<Self>) {
        let Some(message) = self.last_message() else {
            self.extras_notice(tr("Send a message first, then try it with another model."), cx);
            return;
        };
        let Some(s) = self.session() else { return };
        if s.running {
            self.extras_notice(tr("Wait for this reply to finish, or stop it first."), cx);
            return;
        }
        let id = s.id.clone();
        let again = model.clone();
        if self.after_new_memory(&id, cx, move |app, cx| app.retry_with(again, cx)) {
            self.hold_no_message();
            return;
        }
        let Some(s) = self.session() else { return };
        let Some(option) = s.config.iter().find(|c| c.category == "model").map(|c| c.id.clone()) else { return };
        let (sid, key) = (s.id.clone(), s.engine.key);
        // The switch has to land before the message does. It stays in this task:
        // the model for new tasks is the person's own choice.
        let reply = s.engine.call("session/set_config_option", json!({"sessionId": sid, "configId": option, "value": model}));
        cx.spawn(async move |this, cx| {
            let res = reply.await.unwrap_or_else(|_| Err("Session disconnected".into()));
            let _ = this.update(cx, |app, cx| {
                let v = match res {
                    Ok(v) => v,
                    Err(e) => return app.extras_notice(tr(&e), cx),
                };
                let Some(s) = app.sessions.get_mut(&sid).filter(|s| s.engine.key == key) else { return };
                s.usage = None;
                if let Some(list) = v["configOptions"].as_array().filter(|l| !l.is_empty()) {
                    s.config = list.iter().map(ConfigOption::parse).collect();
                } else if let Some(c) = s.config.iter_mut().find(|c| c.id == option) {
                    c.current = model;
                }
                if s.running || app.active.as_deref() != Some(sid.as_str()) {
                    return;
                }
                let (text, media) = crate::media_viewer::split_message(&message);
                // Sending empties the composer, so what was being written goes back after.
                let writing = app.input.read(cx).text().to_string();
                let attached = std::mem::replace(&mut app.attachments, media.into_iter().map(|m| m.path).filter(|p| p.is_file()).map(|p| p.display().to_string()).collect());
                let tags = std::mem::take(&mut app.composer_tags);
                app.send(text, cx);
                app.attachments = attached;
                app.composer_tags = tags;
                app.input.update(cx, |i, cx| i.set_text(writing, cx));
            });
        })
        .detach();
    }
}
