//! The first screen: Vouy, one line, the message box, and a few ideas.

use gpui::{Context, IntoElement, ParentElement, Styled, div, prelude::*, px};

use crate::app::VouyApp;
use crate::i18n::tr;
use crate::theme::Theme;
use crate::ui::{icon, spacer};
use crate::view_chat::{WIDTH, greeting_type};

impl VouyApp {
    fn project_suggestions(&self) -> Vec<(String,String)> {
        let cwd=self.active_cwd();
        let project=self.projects.iter().find(|p|p.path==cwd);
        let name=project.map(|p|p.name.clone()).unwrap_or_else(||self.project_name());
        let mut ideas=Vec::new();
        let changes = self.git_changes.iter().filter(|_| self.git_cwd == cwd);
        let ios = changes.clone().any(|f| f.path.starts_with("ios/") || f.path.ends_with(".swift"));
        let mut files = changes.filter(|f| {
            let path=f.path.as_str();
            !f.status.contains('D') && !path.contains(['\n','\r','`']) &&
            !path.split('/').any(|part|part.starts_with('.') || matches!(part,"xcuserdata"|"node_modules"|"dist"|"target"|"vendor"|"Pods"|"build"|"DerivedData")) &&
            matches!(path.rsplit('.').next(),Some("swift"|"kt"|"tsx"|"ts"|"jsx"|"js"|"rs"|"zig"|"py"|"css"|"vue"|"dart"|"go"|"html"|"rb"|"java"|"svelte")) &&
            !path.contains(".generated.") && !path.contains(".min.") && !crate::memory::contains_secret(path)
        }).collect::<Vec<_>>();
        files.sort_by_key(|f|std::cmp::Reverse(f.adds+f.dels));
        for f in files.into_iter().take(2) {
            let file=f.path.rsplit('/').next().unwrap_or_default();
            let stem=file.split('.').next().unwrap_or_default();
            if stem.chars().count()>36 {continue;}
            let topic=stem.to_lowercase();
            let (title,check)=if topic.contains("login") || topic.contains("auth") {
                ("Try signing in with an expired session","Check what happens after a session expires mid-request. Verify that retrying does not loop or lose the current screen.")
            } else if topic.contains("cart") || topic.contains("checkout") {
                ("Try a double tap at checkout","Test rapid repeated taps and a slow response locally. Check for duplicate submissions without placing real orders.")
            } else if topic.contains("search") {
                ("Check what happens when you clear a search","Simulate a slow query followed by clearing the field. Check that stale results cannot reappear.")
            } else if topic.contains("test") {
                ("Run the changed tests in","Run only the affected tests. Explain any failure and give me the smallest reproducible case.")
            } else if file.ends_with(".css") || file.ends_with(".tsx") || topic.contains("view") || topic.contains("screen") {
                ("Try a narrow screen with","Check the updated UI with long labels and larger text. Show the first clipped or overlapping control and a minimal fix.")
            } else {
                ("Find a regression in","Read the diff and its closest caller. Check a boundary case affected by the change and report only reproducible problems.")
            };
            let label=if title.ends_with(" in") || title.ends_with(" with") {format!("{title} {file}")} else {title.to_string()};
            if !ideas.iter().any(|(l,_)|l==&label) {
                ideas.push((label,format!("Review the local changes in `{}`. {check}",f.path)));
            }
        }
        if self.git_cwd == cwd {
            for (label, prompt) in &self.project_hints {
                if !ideas.iter().any(|(l, _)| l == label) {
                    ideas.push((label.clone(), prompt.clone()));
                }
            }
        }
        if let Some(project)=project {
            let recent=project.threads.iter().filter(|th|!self.archived.contains(&th.id))
                .take(10).map(|th|th.title.to_lowercase()).collect::<Vec<_>>();
            let mobile=ios || recent.iter().any(|t| t.split(|c:char| !c.is_alphanumeric()).any(|w| matches!(w,"ios"|"iphone"|"xcode")));
            if mobile {
                for (label,task) in [
                    ("Try the first launch on a small iPhone","Use a local simulator to check the first screen with large text and the keyboard open. Report clipped actions and include a screenshot if available."),
                    ("See what happens when the app goes offline","Trace the first network request on iOS. Simulate a timeout in a local test and check that retry restores the screen without duplicate data."),
                    ("Check the iOS build before opening Xcode","Identify the shared scheme and run a local simulator build without signing. Explain the first actionable error with its file and line."),
                ] { ideas.push((label.to_string(),format!("In {name}, {task}"))); }
            }
            let themes=[
                (["token","cost","budget","usage"],"Measure the cost of a small task","Use a mock provider to count calls, input size and retries on a small edit. Show where we send redundant context."),
                (["animat","motion","shimmer","scroll"],"Check animation smoothness","Trace the busiest animation in this project. Look for a redraw that continues after the view closes and verify a fix."),
                (["queue","crew","agent","thread"],"Test a handoff between tasks","Trace what happens when a follow-up arrives during a run. Check for duplicate execution or messages lost on cancellation."),
                (["deploy","release","build","install"],"Rehearse a release locally","Use the existing packaging scripts to check versioning and required files. Stop before publishing or installing."),
                (["sidebar","composer","layout","settings"],"Check layout at small widths","Review the main navigation and input at the smallest supported size. Find a clipped control and verify a fix."),
                (["memory","lag","slow","performance"],"Check idle resource use","Identify recurring work after a task finishes and measure its impact before suggesting changes."),
            ];
            let mut matches=themes.into_iter().map(|(terms,label,task)|{
                let score=recent.iter().enumerate().filter(|(_,t)|terms.iter().any(|w|t.contains(w))).map(|(i,_)|10-i).sum::<usize>();
                (score,label,task)
            }).filter(|(score,_,_)|*score>0).collect::<Vec<_>>();
            matches.sort_by_key(|(score,_,_)|std::cmp::Reverse(*score));
            for (_,label,task) in matches.into_iter().take(2){
                ideas.push((label.to_string(),format!("In {name}: {task}")));
            }
        }
        let role=crate::db::pref("profile_role").filter(|_|crate::memory::enabled()).unwrap_or_default();
        let tasks=match role.as_str(){
            Some("designer")=>[("Polish the first screen","Review spacing, typography and keyboard focus in the first screen. Propose one specific improvement."),("Check small windows","Find where controls clip in a narrow window and fix the highest-impact issue.")],
            Some("researcher")=>[("Check the evidence","Compare the main claims in the docs to the implementation and cite the relevant files."),("Trace a result","Explain how an input becomes an output, with links to the relevant code.")],
            Some("founder")=>[("Improve the first run","Identify a barrier to completing the first task and suggest a concrete change."),("Prepare a release note","Summarize the latest user-visible changes from the commit history in plain language.")],
            _=>[("Find what delays the first screen","Trace startup from the entry point. Identify one avoidable file read or slow operation."),("Turn a recent bug fix into a regression test","Inspect a recently changed function and add one focused regression test for an uncovered edge case.")],
        };
        for (label,detail) in tasks {ideas.push((format!("{label} in {name}"),format!("In {name}: {detail}")));}
        ideas.push((format!("Try setting up {name} from the README"),"Compare the README setup steps to the build files. Flag stale commands with replacements.".into()));
        for (label,detail) in [
            ("Map a typical user journey","Follow the most common task from entry point to saved result. Note the files involved and one likely failure point."),
            ("Find expensive background work","Locate polling, uncached reads or repeated network requests. Quantify the most likely source of idle overhead."),
            ("Plan a safe release","List the shortest build and smoke checks for this project based on the existing scripts."),
            ("Improve error recovery","Trace the most common failing action and suggest a recovery message that tells the user what to do."),
            ("Explain the last three commits","Summarize the three most recent commits and identify which user flows they affected."),
            ("Find a quick accessibility fix","Check visible labels, keyboard focus and contrast on the main screen. Fix one issue and verify it."),
        ] {ideas.push((format!("{label} · {name}"),format!("In {name}: {detail}")));}
        let start=self.idea_offset%ideas.len();
        ideas.rotate_left(start);
        ideas.truncate(3);
        ideas
    }

    pub(crate) fn render_welcome(&mut self, available: f32, height:f32, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let short=height<620.;
        div()
            .id("welcome-scroll")
            .overflow_y_scroll()
            .min_h_0()
            .relative()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .px(px(28.))
            .when(!short && !self.projects.is_empty(), |d| d.pt(px(66.)))
            .when(self.projects.is_empty(), |d| {
                d.child(
                    div()
                        .w_full()
                        .max_w(px(460.)).my_auto().flex_none()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(10.))
                        .when(!short && crate::wardrobe::home_shown(), |d| d.child(crate::wardrobe::home(250.)))
                        .child(div().text_center().text_size(px(44.)).line_height(px(56.)).child(greeting_type(tr("What shall we make?"), t.text)))
                        .child(
                            div().pt(px(18.)).w_full().flex().gap(px(10.)).children([
                                ("np-open", "folder-open", "Open project", "Work on code you have"),
                                ("np-new", "folder-add", "New project", "Start from an empty folder"),
                            ].map(|(id, glyph, title, sub)| {
                                div()
                                    .id(id)
                                    .flex_1()
                                    .min_w_0()
                                    .p(px(16.))
                                    .flex()
                                    .flex_col()
                                    .rounded(px(20.))
                                    .bg(t.composer)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.menu))
                                    .child(icon(glyph, 24., t.text))
                                    .child(div().pt(px(14.)).truncate().text_size(px(14.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(t.text).child(tr(title)))
                                    .child(div().pt(px(2.)).truncate().text_size(px(12.5)).text_color(t.muted).child(tr(sub)))
                                    .on_click(cx.listener(move |this, _, _, cx| if id == "np-open" { this.pick_folder(cx) } else { this.create_project(cx) }))
                            })),
                        ),
                )
            })
            .when(!self.projects.is_empty(), |d| d.child({
                let title = tr("What shall we work on?");
                let show_title=crate::theme::show_task_title();
                let role=crate::db::pref("profile_role").filter(|_|crate::memory::enabled()).unwrap_or_default();
                let role_line=match role.as_str() {
                    Some("designer")=>"What should we design today?",
                    Some("founder")=>"What should we ship today?",
                    Some("researcher")=>"What should we explore today?",
                    _=>"What should we build today?",
                };
                let personal = if self.backdrop_idx % 4 == 0 && crate::theme::use_account_name() && crate::memory::enabled() {
                    std::env::var("USER").or_else(|_| std::env::var("USERNAME")).ok()
                        .filter(|n| (2..=16).contains(&n.chars().count()) && n.chars().all(char::is_alphabetic)
                            && !matches!(n.as_str(),"root"|"admin"|"user"|"test"))
                        .map(|n| { let mut c=n.chars(); format!("What’s next, {}{}?",c.next().unwrap().to_uppercase(),c.as_str()) })
                } else { None };
                let line=if crate::i18n::code()=="en" {
                    personal.unwrap_or_else(|| {
                        let project=self.projects.iter().find(|p|p.path==self.cwd).map(|p|p.name.clone()).unwrap_or_default();
                        let named=crate::memory::enabled() && !project.is_empty() && project.chars().count()<=22
                            && !matches!(project.to_lowercase().as_str(),"project"|"untitled"|"dynamic") && !project.contains(['/', '\\', '\n']) && !crate::memory::contains_secret(&project)
                            && dirs::home_dir().is_none_or(|home|home!=std::path::Path::new(&self.cwd));
                        match self.backdrop_idx % 10 {
                            0 | 5 => role_line.into(),
                            1 | 6 if named => format!("What’s next for {project}?"),
                            1 | 6 => "Where should we start?".into(),
                            2 | 7 => "What needs a closer look?".into(),
                            3 | 8 if named => format!("Back to {project}?"),
                            3 | 8 => "What’s on your mind?".into(),
                            _ => "What can we make better?".into(),
                        }
                    })
                } else { title.clone() };
                let suggestions = self.project_suggestions();
                let hero_color = if t.canvas.l < 0.5 { gpui::white() } else { gpui::black() };
                let size: f32 = if short || available < 500. { 29. } else { 38. };
                // One line whenever it fits. Vouy's picture is clear at its edges, so the text may use some of it.
                let room = (WIDTH - 56.).min(available) - if short { 24. } else { 24. + 104. };
                let size = size.min(room / (line.chars().count().max(1) as f32 * 0.54)).max(if short { 24. } else { 26. });
                let hero = div().flex_1().min_w_0().pb(px(if short {0.} else {10.})).when(short, |d| d.text_center()).text_size(px(size)).line_height(px(size + 12.))
                    .child(greeting_type(line.clone(), hero_color));
                div()
                    .w_full()
                    .max_w(px(WIDTH - 56.)).my_auto()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(if short {7.} else {13.}))
                    // Vouy sits on the edge of the message box, beside the question.
                    .child(div().flex().items_end().px(px(if short {0.} else {12.})).gap(px(12.))
                        .when(show_title, |d| d.child(hero))
                        .when(!show_title, |d| d.child(spacer()))
                        .when(!short && crate::wardrobe::home_shown(), |d| d.child(crate::wardrobe::home(150.).ml(px(-40.)).mr(px(-14.)).mb(px(-38.)))))
                    .child(self.render_composer(cx))
                    .when(!suggestions.is_empty(), |d| {
                        d.child(div().flex().flex_col().gap(px(2.)).px(px(4.))
                            .children(suggestions.into_iter().enumerate().map(|(i, (s,text))| {
                            div()
                                .id(("greet-sugg", i))
                                .px(px(12.))
                                .py(px(6.))
                                .rounded(px(10.))
                                .cursor_pointer()
                                .text_size(px(13.5))
                                .text_color(t.muted)
                                .hover(|st| st.bg(t.hover).text_color(t.text))
                                .flex().items_center().gap(px(12.))
                                .child(div().flex_1().min_w_0().truncate().child(s))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let text = text.clone();
                                    this.input.update(cx, |i, cx| i.set_text(text, cx));
                                    window.focus(&gpui::Focusable::focus_handle(this.input.read(cx),cx),cx);
                                    cx.notify();
                                }))
                            }))
                            .child(div().flex().flex_wrap().gap(px(2.)).child(div().id("more-ideas").px(px(12.)).py(px(6.)).rounded(px(10.)).cursor_pointer().text_size(px(13.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(t.soft)
                                .hover(|s| s.bg(t.hover).text_color(t.text)).child(tr("More ideas"))
                                .on_click(cx.listener(move |app,_,_,cx|{app.idea_offset=app.idea_offset.wrapping_add(3);cx.notify();})))
                                .when(crate::extras::on(crate::extras::TODAY), |d| d.child(div().id("home-today").px(px(12.)).py(px(6.)).rounded(px(10.)).cursor_pointer().text_size(px(13.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(t.soft)
                                    .hover(|s| s.bg(t.hover).text_color(t.text)).child(tr("What you did today"))
                                    .on_click(cx.listener(|app,_,window,cx| app.run_extra(crate::extras::TODAY, window, cx)))))))
                    })
            }))
    }
}
