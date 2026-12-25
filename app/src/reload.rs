use std::time::Duration;

use gpui::{Context, Task};
use serde_json::json;

use crate::app::{VouyApp, provider_of};
use crate::i18n::tr;
use crate::session::{ConfigOption, Item};
use crate::threads::Thread;

const STRICTEST_FIRST: [&str; 3] = ["ask", "auto", "full-access"];

pub struct Reload {
    chat: Option<String>,
    title: Option<String>,
    cwd: String,
    mode: Option<String>,
    model: Option<String>,
    picked: Vec<(String, String)>,
    message: Option<String>,
    holds_messages: bool,
    then: Box<dyn FnOnce(&mut VouyApp, &mut Context<VouyApp>)>,
    _task: Task<()>,
}

enum Step {
    Wait,
    Change(Task<bool>),
    Over,
}

fn allows_more(mode: &str, than: &str) -> bool {
    let place = |mode: &str| STRICTEST_FIRST.iter().position(|m| *m == mode);
    place(mode) > place(than)
}

impl VouyApp {
    fn reloading(&self) -> Option<&Reload> {
        self.reload.as_ref().filter(|r| match &r.chat {
            Some(id) => self.active.as_ref() == Some(id),
            None => self.cwd == r.cwd && (self.active.is_none() || self.session().is_some_and(|s| s.draft)),
        })
    }

    pub(crate) fn reloading_chat(&self) -> bool {
        self.reloading().is_some_and(|r| r.chat.is_some())
    }

    pub(crate) fn title_in_reload(&self) -> Option<String> {
        self.reloading()?.title.clone()
    }

    pub(crate) fn model_after_reload(&self) -> Option<String> {
        self.reloading()?.model.clone()
    }

    pub(crate) fn pick_after_reload(&mut self, model: &str) -> bool {
        let here = self.reloading().is_some();
        if let Some(reload) = self.reload.as_mut().filter(|_| here) {
            reload.model = Some(model.to_string());
        }
        here
    }

    pub(crate) fn set_after_reload(&mut self, id: &str, value: &str, cx: &mut Context<Self>) -> bool {
        if self.reloading().is_none() {
            return false;
        }
        let Some(option) = self.last_config.iter_mut().find(|c| c.id == id) else { return true };
        if option.category == "model" {
            return self.pick_after_reload(value);
        }
        option.current = value.to_string();
        let mode = option.category == "mode";
        if let Some(reload) = self.reload.as_mut() {
            if mode {
                reload.mode = Some(value.to_string());
            }
            reload.picked.retain(|(picked, _)| picked != id);
            reload.picked.push((id.to_string(), value.to_string()));
        }
        if mode {
            self.remember_stricter_mode(id, value, cx);
        }
        true
    }

    fn remember_stricter_mode(&mut self, id: &str, value: &str, cx: &mut Context<Self>) {
        let last = format!("last_cfg_{id}");
        if !crate::db::pref(&last).is_some_and(|mode| mode.as_str().is_some_and(|mode| allows_more(mode, value))) {
            return;
        }
        match crate::db::set_pref(&last, json!(value)) {
            Ok(()) if self.reloading_chat() => self.reset_draft(cx),
            Err(e) => self.engine_error = Some(e),
            _ => {}
        }
    }

    pub(crate) fn hold_no_message(&mut self) {
        if let Some(reload) = &mut self.reload {
            reload.holds_messages = false;
        }
    }

    pub(crate) fn send_after_reload(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let typed_here = self.reloading().is_some_and(|r| r.holds_messages) && self.input.read(cx).text().trim() == text;
        if let Some(reload) = self.reload.as_mut().filter(|_| typed_here) {
            reload.message = Some(text.to_string());
        }
        typed_here
    }

    pub(crate) fn pick_on_fresh_engine(&mut self, model: String, used: &str, cx: &mut Context<Self>) {
        let Some(s) = self.session() else { return };
        let id = s.id.clone();
        let refused = if s.running { Some(tr("Wait for this reply to finish, or stop it first.")) } else { s.engine.lost_provider(provider_of(used)) };
        if refused.is_none() && self.on_fresh_engine(&id, cx, |_, _| {}) {
            self.pick_after_reload(&model);
            return;
        }
        self.engine_error = Some(refused.unwrap_or_else(|| tr("Reopen this task to retry loading before sending.")));
        cx.notify();
    }

    pub(crate) fn on_fresh_engine(&mut self, id: &str, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static) -> bool {
        if !self.sessions.get(id).is_some_and(|s| s.loaded || s.draft) {
            return false;
        }
        self.leave_reload(cx);
        let Some(s) = self.sessions.get(id) else { return false };
        let draft = s.draft && s.items.is_empty();
        let (title, config) = (s.title.clone(), s.config.clone());
        let mode = config.iter().find(|c| c.category == "mode").map(|c| c.current.clone());
        if draft {
            self.reset_draft(cx);
        } else {
            let unlisted = Thread { id: id.to_string(), title: s.title.clone().unwrap_or_default(), workspace: s.cwd.clone(), ..Thread::default() };
            let thread = self.projects.iter().flat_map(|p| p.threads.iter()).find(|t| t.id == id).cloned().unwrap_or(unlisted);
            if let Some(old) = self.sessions.remove(id) {
                self.owners.remove(&old.engine.key);
            }
            let locked = std::mem::replace(&mut self.nav_lock, true);
            self.open(&thread, cx);
            self.nav_lock = locked;
        }
        self.last_config = config;
        let task = cx.spawn(async move |this, cx| {
            for _ in 0..1200 {
                match this.update(cx, |app, cx| app.reload_step(cx)) {
                    Ok(Step::Wait) => cx.background_executor().timer(Duration::from_millis(100)).await,
                    Ok(Step::Change(change)) => {
                        if !change.await {
                            break;
                        }
                    }
                    _ => return,
                }
            }
            let _ = this.update(cx, |app, cx| app.stop_reload(cx));
        });
        self.reload = Some(Reload { chat: (!draft).then(|| id.to_string()), title, cwd: self.cwd.clone(), mode, model: None, picked: vec![], message: None, holds_messages: true, then: Box::new(then), _task: task });
        true
    }

    fn reload_step(&mut self, cx: &mut Context<Self>) -> Step {
        let failed = match self.session() {
            Some(s) => !s.loaded && matches!(s.items.last(), Some(Item::Error(_))),
            None => self.active.is_none() && self.starting.is_none(),
        };
        if failed || self.reloading().is_none() {
            self.leave_reload(cx);
            return Step::Over;
        }
        if !self.session().is_some_and(|s| s.loaded) {
            return Step::Wait;
        }
        if let Some(mode) = self.reload.as_mut().and_then(|r| r.mode.take())
            && let Some(id) = self.active.clone()
            && let Some(change) = self.back_to_stricter_mode(&id, mode, cx)
        {
            return Step::Change(change);
        }
        if let Some(model) = self.reload.as_mut().and_then(|r| r.model.take()) {
            return Step::Change(self.change_model(model, cx));
        }
        if let Some(Reload { then, picked, message, .. }) = self.reload.take() {
            self.apply_picked(picked, cx);
            then(self, cx);
            if let Some(text) = message.filter(|m| self.input.read(cx).text().trim() == m) {
                self.send(text, cx);
            }
        }
        Step::Over
    }

    fn stop_reload(&mut self, cx: &mut Context<Self>) {
        let here = self.reloading().is_some();
        let (model, picked) = self.reload.as_mut().filter(|_| here).map(|r| (r.model.take(), std::mem::take(&mut r.picked))).unwrap_or_default();
        self.leave_reload(cx);
        self.apply_picked(picked, cx);
        if let Some(model) = model {
            self.change_model(model, cx).detach();
        }
    }

    fn apply_picked(&mut self, picked: Vec<(String, String)>, cx: &mut Context<Self>) {
        for (id, value) in picked {
            if self.config(&id).is_some_and(|c| c.options.iter().any(|o| o.value == value)) {
                self.set_config(id, value, cx);
            }
        }
    }

    fn leave_reload(&mut self, cx: &mut Context<Self>) {
        if let Some(Reload { chat: Some(id), mode: Some(mode), .. }) = self.reload.take() {
            self.modes_before.insert(id.clone(), mode);
            self.restore_mode(&id, cx);
        }
    }

    pub(crate) fn restore_mode(&mut self, id: &str, cx: &mut Context<Self>) {
        let reloads = self.reload.as_ref().is_some_and(|r| r.chat.as_deref() == Some(id));
        if reloads || !self.sessions.get(id).is_some_and(|s| s.loaded) {
            return;
        }
        if let Some(mode) = self.modes_before.remove(id)
            && let Some(change) = self.back_to_stricter_mode(id, mode, cx)
        {
            change.detach();
        }
    }

    fn keep_mode_of_new_tasks(&self) {
        if self.mode_picks_waiting > 0 {
            return;
        }
        let waiting = self.sessions.values().find(|s| s.draft && s.items.is_empty());
        if let Some(s) = waiting
            && let Some(mode) = s.config.iter().find(|c| c.category == "mode")
            && crate::db::pref(&format!("last_cfg_{}", mode.id)).is_some_and(|last| last.as_str() == Some(&mode.current))
        {
            let _ = s.engine.call("session/set_config_option", json!({"sessionId": s.id, "configId": mode.id, "value": mode.current}));
        }
    }

    fn back_to_stricter_mode(&mut self, id: &str, before: String, cx: &mut Context<Self>) -> Option<Task<bool>> {
        let s = self.sessions.get(id)?;
        let mode = s.config.iter().find(|c| c.category == "mode" && allows_more(&c.current, &before) && c.options.iter().any(|o| o.value == before))?;
        let (id, option) = (s.id.clone(), mode.id.clone());
        let reply = s.engine.call("session/set_config_option", json!({"sessionId": id, "configId": option, "value": before}));
        Some(cx.spawn(async move |this, cx| {
            let reply = reply.await.unwrap_or_else(|_| Err(tr("Session disconnected")));
            this.update(cx, |app, cx| {
                let changed = reply.is_ok();
                match (reply, app.sessions.get_mut(&id)) {
                    (Ok(v), Some(s)) => {
                        if let Some(options) = v["configOptions"].as_array().filter(|options| !options.is_empty()) {
                            s.config = options.iter().map(ConfigOption::parse).collect();
                        } else if let Some(mode) = s.config.iter_mut().find(|c| c.id == option) {
                            mode.current = before;
                        }
                    }
                    (Err(e), _) if app.active.as_ref() == Some(&id) => app.engine_error = Some(e),
                    _ => {}
                }
                if changed {
                    app.keep_mode_of_new_tasks();
                }
                cx.notify();
                changed
            })
            .unwrap_or(false)
        }))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_reloaded_chat_only_goes_back_to_a_stricter_mode() {
        assert!(super::allows_more("full-access", "ask"));
        assert!(super::allows_more("full-access", "auto"));
        assert!(super::allows_more("auto", "ask"));
        for (now, before) in [("ask", "auto"), ("ask", "full-access"), ("auto", "full-access"), ("ask", "ask"), ("new", "ask")] {
            assert!(!super::allows_more(now, before), "{now} after {before}");
        }
    }
}
