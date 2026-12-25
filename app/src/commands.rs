//! Everything that can be typed as `/command` or `$command`: the list, how it
//! is read, and what each one does. The menus are in `view_commands.rs`.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use gpui::{Context, Window};
use serde_json::Value;

use crate::app::{RightTab, VouyApp};
use crate::i18n::tr;
use crate::view_settings::Section;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    Task,
    Code,
    Open,
    Model,
    Vouy,
    Shell,
    Quick,
    Skill,
    Server,
    Yours,
    Engine,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Group::Task => "This task",
            Group::Code => "Ask Vouy to",
            Group::Open => "Open",
            Group::Model => "Model and access",
            Group::Vouy => "Around Vouy",
            Group::Shell => "Shell",
            Group::Quick => "Quick answers",
            Group::Skill => "Skills",
            Group::Server => "Connected servers",
            Group::Yours => "Your commands",
            Group::Engine => "More",
        }
    }
}

/// What a command does.
#[derive(Clone, Copy)]
pub enum Act {
    /// Something in the app. No model is asked.
    App(fn(&mut VouyApp, &str, &mut Window, &mut Context<VouyApp>)),
    /// A message to the model, with these instructions in front.
    Ask(&'static str),
}

pub struct Command {
    pub name: &'static str,
    pub icon: &'static str,
    pub group: Group,
    pub text: &'static str,
    /// `<needed>` or `[optional]`.
    pub hint: &'static str,
    pub act: Act,
}

const fn app(name: &'static str, icon: &'static str, group: Group, text: &'static str, hint: &'static str, run: fn(&mut VouyApp, &str, &mut Window, &mut Context<VouyApp>)) -> Command {
    Command { name, icon, group, text, hint, act: Act::App(run) }
}

const fn ask(name: &'static str, icon: &'static str, text: &'static str, hint: &'static str, prompt: &'static str) -> Command {
    Command { name, icon, group: Group::Code, text, hint, act: Act::Ask(prompt) }
}

pub static ALL: &[Command] = &[
    // This task
    app("new", "compose", Group::Task, "Start a new task", "", |a, _, _, cx| a.new_thread(cx)),
    app("compact", "list", Group::Task, "Shorten the conversation to free up space", "", |a, _, _, cx| a.send_engine("/compact", cx)),
    app("undo", "st-undo", Group::Task, "Undo the file changes of the last turn", "", |a, _, _, cx| {
        if !a.undo_last_turn(cx) {
            a.extras_notice(tr("There are no file changes to undo in this task."), cx);
        }
    }),
    app("fork", "fork", Group::Task, "Copy this task and continue in the copy", "", |a, _, _, cx| match a.open_task() {
        Some(id) => a.fork_thread(id, cx),
        None => a.need_task(cx),
    }),
    app("find", "search", Group::Task, "Search in this conversation", "[text]", |a, arg, window, cx| {
        if a.is_empty_thread() {
            return a.need_task(cx);
        }
        a.open_find(window, cx);
        if !arg.is_empty() {
            a.find_text(arg, cx);
        }
    }),
    app("messages", "chat", Group::Task, "Go to a message", "", |a, _, window, cx| a.run_extra(crate::extras::MESSAGES, window, cx)),
    app("waiting", "clock", Group::Task, "Waiting messages", "", |a, _, window, cx| a.run_extra(crate::extras::WAITING, window, cx)),
    app("copy", "copy", Group::Task, "Copy the last reply", "", |a, _, _, cx| {
        let last = a.session().and_then(|s| s.items.iter().rev().find_map(|i| if let crate::session::Item::Agent { text, .. } = i { Some(text.clone()) } else { None }));
        match last {
            Some(text) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                a.extras_notice(tr("Copied the last reply."), cx);
            }
            None => a.extras_notice(tr("There is no reply to copy yet."), cx),
        }
    }),
    app("retry", "retry", Group::Task, "Send the last message to another model", "", |a, _, window, cx| {
        if a.is_empty_thread() { a.need_task(cx) } else { a.run_extra(crate::extras::RETRY, window, cx) }
    }),
    app("export", "download", Group::Task, "Save this task as Markdown", "", |a, _, _, cx| if a.is_empty_thread() { a.need_task(cx) } else { a.export_task(cx) }),
    app("rename", "edit", Group::Task, "Give this task a new name", "<name>", |a, arg, _, cx| if a.is_empty_thread() { a.need_task(cx) } else { a.send_engine(&format!("/rename {arg}"), cx) }),
    app("pin", "pin", Group::Task, "Pin or unpin this task", "", |a, _, _, cx| match a.open_task() {
        Some(id) => a.toggle_pin_thread(id, cx),
        None => a.need_task(cx),
    }),
    app("archive", "archive", Group::Task, "Archive this task and start a new one", "", |a, _, _, cx| match a.open_task() {
        Some(id) => {
            a.toggle_archive(id, cx);
            a.new_thread(cx);
        }
        None => a.need_task(cx),
    }),
    app("stop", "stop", Group::Task, "Stop what is running", "", |a, _, _, cx| a.cancel(cx)),
    // Ask Vouy to
    ask("plan", "plan", "Write a plan first, then follow it", "<what to do>", "First create a clear, concise step-by-step plan (and track it with todo/attention if helpful), then execute each step cleanly and verify."),
    ask("goal", "flag", "Keep working until the goal is met", "<goal>", "Work autonomously until the stated goal is completely achieved and verified. Diagnose and fix failures directly without unnecessary stops."),
    ask("forge", "engine", "Build it end to end, with tests", "<what to build>", "Full SDLC execution: architecture, implementation, tests, edge cases, and verified results."),
    ask("sites", "globe", "Build a website and preview it", "<the site>", "Design, build, live-preview in the built-in Browser Preview, verify visually with zero console errors, and prepare the site for publishing."),
    ask("subagents", "agent", "Split the work between several agents", "<what to do>", "Break the request into independent parts and hand each part to its own subagent, running them in parallel where they do not touch the same files. Give each one the context it needs. When all are done, check the results together and report once."),
    ask("review", "brands/github", "Review the changes for real problems", "[what to look at]", "Review the uncommitted changes, or what the message names. Read the surrounding code before judging. Report only real problems, worst first, each with its file and line, why it breaks, and a fix. Say so if nothing is wrong. Do not edit files."),
    ask("fix", "tool", "Find the cause of a problem and fix it", "[problem]", "Reproduce the problem first, find its root cause, make the smallest fix that solves it, and prove it with a run or a test. With no problem named, use the latest error in this conversation, or else the project's failing build or tests."),
    ask("test", "flask", "Run the tests, or write missing ones", "[what to test]", "Find how this project runs its tests. With nothing named, run them and explain any failure. With something named, add focused tests for it, including the edge cases, and run them until they pass."),
    ask("explain", "book", "Explain code in plain words", "[file or idea]", "Explain what the message names, or this project if it names nothing. Start with the idea in two sentences, then how it works step by step, with links to the files. Use plain words. Do not edit files."),
    ask("commit", "commit", "Commit the changes with a clear message", "[note]", "Look at the uncommitted changes and recent commit messages. Leave out anything that looks like a secret or a leftover. Commit with a short message in the style of this repository. Do not push."),
    ask("pr", "suggest-up", "Prepare a pull request", "[note]", "Check the branch against its base, write a short title and a description of what changed and how it was tested, and show both. Ask before pushing or opening the pull request."),
    ask("changelog", "list", "Write release notes from recent commits", "[since]", "Read the commits since the last release or tag, or since what the message names. Write release notes for the people who use this product: plain words, grouped, no internals. Follow the format of the existing changelog if there is one."),
    ask("standup", "chat", "Sum up what changed since yesterday", "", "Sum up the work in this project since yesterday from the commits and uncommitted changes: what is done, what is in progress, and what looks blocked. At most eight short lines. Do not edit files."),
    ask("docs", "st-doc", "Write or update the documentation", "[topic]", "Bring the documentation in line with the code for the named topic, or for the recent changes. Check every command and path you mention. Keep it short and practical."),
    ask("design", "st-design", "Improve how a screen looks", "[screen]", "Improve the design of the named screen, or of the main screen. Look at it first, name the weakest points in layout, type, color and spacing, then fix them in the style of the product and look at it again on a wide and a narrow window."),
    ask("secure", "shield", "Look for security problems", "[area]", "Check the named area, or the parts that handle input, sign-in, files and secrets. Report only problems that can really be used, with the file, how it could be abused, and the fix. Never print a secret. Do not edit files."),
    ask("speed", "gauge", "Find what makes it slow", "[area]", "Measure first. Find the slowest part of the named area, or of the start of the app, explain why it is slow, fix the biggest cause, and measure again. Show both numbers."),
    ask("clean", "sliders", "Simplify code without changing what it does", "[file]", "Simplify the named code, or the recently changed code, without changing its behavior. Remove what is not used and what repeats. Run the tests or the build afterwards."),
    // Open
    app("changes", "diff", Group::Open, "See what changed in the files", "", |a, _, _, cx| a.open_right_tab(RightTab::Review, cx)),
    app("files", "tab-files", Group::Open, "Browse the project's files", "", |a, _, _, cx| a.open_right_tab(RightTab::Files, cx)),
    app("browser", "tab-browser", Group::Open, "Open the built-in browser", "[address]", |a, arg, _, cx| a.open_preview((!arg.is_empty()).then(|| arg.to_string()), cx)),
    app("terminal", "terminal", Group::Open, "Open a terminal in this folder", "", |a, _, _, cx| {
        if let Err(e) = open_terminal(&a.active_cwd()) {
            a.extras_notice(e, cx);
        }
    }),
    app("screenshot", "camera", Group::Open, "Attach a picture of the screen", "", |a, _, _, cx| a.attach_screenshot(cx)),
    app("attach", "paperclip", Group::Open, "Attach files", "", |a, _, _, cx| a.pick_files(cx)),
    app("folder", "folder-open", Group::Open, "Open another folder", "", |a, _, _, cx| a.pick_folder(cx)),
    app("branch", "branch", Group::Open, "Start a new Git branch", "<name>", |a, arg, _, cx| a.create_vouy_branch(arg.to_string(), cx)),
    app("worktree", "st-model", Group::Open, "Start a task in its own copy of the project", "", |a, _, _, cx| a.worktree_next(cx)),
    // Model and access
    app("model", "cube", Group::Model, "Change the model", "[name]", |a, arg, _, cx| a.setting_or_menu("model", arg, cx)),
    app("effort", "gauge", Group::Model, "Change how long it thinks", "[level]", |a, arg, _, cx| a.setting_or_menu("effort", arg, cx)),
    app("mode", "hand", Group::Model, "Choose what Vouy may do without asking", "[ask or full]", |a, arg, _, cx| a.setting_or_menu("mode", arg, cx)),
    app("providers", "plug", Group::Model, "Connect a provider", "", |a, _, _, cx| a.show_settings(Section::Providers, cx)),
    app("add-provider", "plus", Group::Model, "Add a custom provider", "", |a, _, _, cx| {
        a.show_settings(Section::Providers, cx);
        a.open_provider_form(None, cx);
    }),
    // Around Vouy
    Command {
        name: "tide",
        icon: "tides",
        group: Group::Vouy,
        text: "Repeat something on a schedule",
        hint: "<what and when>",
        act: Act::Ask("Use the native `tides` tool to create, inspect, schedule, or run the requested recurring Tide automation."),
    },
    app("crew", "crew", Group::Vouy, "Open Crew", "", |a, _, _, cx| a.open_crew(cx)),
    app("attention", "bell", Group::Vouy, "Open your tasks and notes, or add one", "[task to add]", |a, arg, _, cx| {
        if arg.is_empty() {
            return a.show_attention(cx);
        }
        a.send(format!("/attention {arg}"), cx);
    }),
    app("memory", "memory", Group::Vouy, "See what Vouy remembers, or add to it", "[something to remember]", |a, arg, _, cx| {
        if arg.is_empty() {
            return a.open_right_tab(RightTab::Memory, cx);
        }
        let note = match crate::memory::add("project", &a.active_cwd(), "note", arg, "") {
            Ok(_) => tr("Vouy will remember that in this project."),
            Err(e) => tr(&e),
        };
        a.extras_notice(note, cx);
    }),
    app("prompts", "chat", Group::Vouy, "Insert a saved prompt", "", |a, _, window, cx| a.run_extra(crate::extras::PROMPTS, window, cx)),
    app("search", "search-code", Group::Vouy, "Search in all tasks", "[text]", |a, arg, window, cx| a.search_all(arg, window, cx)),
    app("today", "calendar", Group::Vouy, "What you did today", "", |a, _, window, cx| a.run_extra(crate::extras::TODAY, window, cx)),
    app("voice", "mic", Group::Vouy, "Speak instead of typing", "", |a, _, _, cx| a.toggle_dictation(crate::i18n::code(), cx)),
    app("pet", "pet", Group::Vouy, "Show or hide Vouy on the desktop", "", |_, _, _, cx| crate::view_pet::flip(cx)),
    app("theme", "s-appearance", Group::Vouy, "Change the colors", "[name]", |a, arg, _, cx| {
        let want = arg.to_lowercase();
        if want.is_empty() {
            return a.show_settings(Section::Appearance, cx);
        }
        match crate::theme::PRESETS.iter().find(|p| p.key == want || p.label.to_lowercase() == want) {
            Some(p) => crate::theme::Theme::apply(p.key, cx),
            None => {
                let names = crate::theme::PRESETS.iter().map(|p| p.label).collect::<Vec<_>>().join(", ");
                a.extras_notice(crate::tf!("There is no such theme. Pick one of: {names}", names = names), cx);
            }
        }
    }),
    app("usage", "usage", Group::Vouy, "See tokens and cost", "", |a, _, _, cx| a.show_settings(Section::Usage, cx)),
    app("profile", "user", Group::Vouy, "Your name, role and preferences", "", |a, _, _, cx| a.show_settings(Section::General, cx)),
    app("skills", "ext-skills", Group::Vouy, "Manage skills", "", |a, _, _, cx| a.show_settings(Section::Skills, cx)),
    app("settings", "settings", Group::Vouy, "Open settings", "", |a, _, _, cx| a.show_settings(Section::General, cx)),
    app("shortcuts", "keyboard", Group::Vouy, "Keyboard shortcuts", "", |a, _, _, cx| a.show_settings(Section::Shortcuts, cx)),
    app("commands", "slash", Group::Vouy, "Add your own commands", "", |a, _, _, cx| match own_file() {
        Ok(path) => a.open_link(format!("vouy-file:{}", path.display()), cx),
        Err(e) => a.extras_notice(e, cx),
    }),
];

/// Typed as they are run: name, icon, what it runs, one line, hint.
pub const SHELL: &[(&str, &str, &str, &str, &str)] = &[
    ("ls", "folder", "ls", "List this folder", "[folder]"),
    ("status", "branch", "git status --short --branch", "Git status", ""),
    ("diff", "diff", "git diff --stat", "Which files changed, and how much", "[file]"),
    ("log", "clock", "git log --oneline -15", "The latest commits", ""),
    ("cat", "file", "cat", "Show a file", "<file>"),
    ("git", "branch", "git", "Any Git command", "<command>"),
    ("run", "terminal", "", "Any command", "<command>"),
];

/// Answered by the app itself: name, icon, one line.
pub const QUICK: &[(&str, &str, &str)] = &[
    ("tokens", "gauge", "Tokens this task has used"),
    ("cost", "usage", "What this task has cost"),
    ("cwd", "folder", "The folder Vouy works in"),
    ("branch", "branch", "The current Git branch"),
    ("model", "cube", "The model in use"),
    ("env", "key", "Names of the environment variables, without values"),
    ("version", "info", "The version of Vouy"),
];

/// Not in any menu. Name, the character, and what it says.
pub const HIDDEN: &[(&str, &str, &str)] = &[
    ("vouy", "vouy", "Hi. I live here."),
    ("party", "fur-pink+party", "It works on my machine. Party time."),
    ("king", "fur-gold+cape+crown", "Your build passed. Bow, please."),
    ("magic", "fur-teal+cape+wizard", "I turned your bug into a feature."),
    ("cool", "fur-snow+shades", "No warnings. No worries."),
    ("rain", "fur-blue+boots+beanie", "Dressed for a cloudy deploy."),
    ("surprise", "", "Made this one up just now."),
];

pub fn find(name: &str) -> Option<&'static Command> {
    ALL.iter().find(|c| c.name == name)
}

/// Splits `/name rest` or `$name rest`. A path such as `/usr/bin` is not one.
pub fn split(text: &str) -> Option<(char, &str, &str)> {
    let text = text.trim_start();
    let sigil = text.chars().next().filter(|c| matches!(c, '/' | '$'))?;
    let rest = &text[1..];
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let name = &rest[..end];
    (!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))).then(|| (sigil, name, rest[end..].trim()))
}

pub fn needs_argument(hint: &str) -> bool {
    hint.starts_with('<')
}

/// A command the person wrote in `commands.json`.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Own {
    pub sigil: char,
    pub name: String,
    pub text: String,
    pub hint: String,
    pub prompt: String,
    pub run: String,
}

fn parse_own(v: &Value) -> Vec<Own> {
    let list = v["commands"].as_array().or_else(|| v.as_array());
    list.into_iter()
        .flatten()
        .filter_map(|c| {
            let get = |k: &str| c[k].as_str().unwrap_or_default().trim().to_string();
            let full = get("name");
            let (sigil, name) = match full.strip_prefix('$') {
                Some(n) => ('$', n),
                None => ('/', full.trim_start_matches('/')),
            };
            let own = Own { sigil, name: name.to_lowercase(), text: get("text"), hint: get("hint"), prompt: get("prompt"), run: get("run") };
            let ok = split(&format!("{sigil}{}", own.name)).is_some_and(|(_, n, rest)| n == own.name && rest.is_empty()) && (!own.prompt.is_empty() || !own.run.is_empty());
            ok.then_some(own)
        })
        .take(200)
        .collect()
}

fn own_path() -> PathBuf {
    crate::config::dir().join("commands.json")
}

/// The person's own commands. The file is looked at again every two seconds at most.
pub fn own() -> Vec<Own> {
    static KEPT: Mutex<Option<(Instant, Vec<Own>)>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, list)) = kept.as_ref()
        && at.elapsed() < Duration::from_secs(2)
    {
        return list.clone();
    }
    let list = std::fs::read(own_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).map(|v| parse_own(&v)).unwrap_or_default();
    *kept = Some((Instant::now(), list.clone()));
    list
}

/// The file with the person's commands, made with one example if it is missing.
fn own_file() -> Result<PathBuf, String> {
    let path = own_path();
    if !path.exists() {
        let sample = serde_json::json!({"commands": [
            {"name": "/ship", "text": "Test, then commit", "hint": "[note]", "prompt": "Run the tests. If they pass, commit the changes with a clear message."},
            {"name": "$lint", "text": "Check the code style", "run": "bun run lint"}
        ]});
        let body = serde_json::to_string_pretty(&sample).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(crate::config::dir()).and_then(|_| std::fs::write(&path, body)).map_err(|e| e.to_string())?;
    }
    Ok(path)
}

/// Skills and connected servers by name, read again every ten seconds at most.
fn skill_names() -> Vec<String> {
    static KEPT: Mutex<Option<(Instant, Vec<String>)>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, list)) = kept.as_ref()
        && at.elapsed() < Duration::from_secs(10)
    {
        return list.clone();
    }
    let list: Vec<String> = crate::bundled_skills::catalog().iter().map(|s| s.slug.to_string()).chain(crate::config::skills().into_iter().map(|s| s.name)).collect();
    *kept = Some((Instant::now(), list.clone()));
    list
}

static NAMES: Mutex<(Vec<String>, Vec<String>)> = Mutex::new((vec![], vec![]));

/// What only the running app knows: the engine's commands and the connected servers.
pub fn remember(engine: Vec<String>, servers: Vec<String>) {
    *NAMES.lock().unwrap_or_else(|e| e.into_inner()) = (engine, servers);
}

pub fn is_server(name: &str) -> bool {
    NAMES.lock().unwrap_or_else(|e| e.into_inner()).1.iter().any(|n| n == name)
}

fn is_skill(name: &str) -> bool {
    skill_names().iter().any(|n| n == name) || is_server(name)
}

/// The words of `text` that are commands, to be shown in blue. A command
/// counts at the start; a skill counts anywhere.
fn ranges_with(text: &str, starts: impl Fn(char, &str) -> bool, skill: impl Fn(&str) -> bool) -> Vec<Range<usize>> {
    let mut out = vec![];
    if !text.contains(['/', '$']) {
        return out;
    }
    if let Some((sigil, name, _)) = split(text)
        && starts(sigil, name)
    {
        let at = text.len() - text.trim_start().len();
        out.push(at..at + 1 + name.len());
    }
    for (at, _) in text.match_indices('$') {
        if out.iter().any(|r| r.contains(&at)) || !(at == 0 || text[..at].ends_with(char::is_whitespace)) {
            continue;
        }
        let word = &text[at + 1..];
        let word = &word[..word.find(char::is_whitespace).unwrap_or(word.len())];
        let word = word.trim_end_matches(['.', ',', ';', ':', '!', '?', ')']);
        if !word.is_empty() && skill(word) {
            out.push(at..at + 1 + word.len());
        }
    }
    out
}

fn starts_message(sigil: char, name: &str) -> bool {
    if own().iter().any(|o| o.sigil == sigil && o.name == name) {
        return true;
    }
    match sigil {
        '/' => find(name).is_some() || NAMES.lock().unwrap_or_else(|e| e.into_inner()).0.iter().any(|n| n == name),
        _ => SHELL.iter().any(|s| s.0 == name) || QUICK.iter().any(|q| q.0 == name) || HIDDEN.iter().any(|h| h.0 == name),
    }
}

pub fn ranges(text: &str) -> Vec<Range<usize>> {
    ranges_with(text, starts_message, is_skill)
}

/// The exact command a shell shortcut stands for.
fn shell_line(name: &str, args: &str) -> Option<String> {
    let (_, _, base, _, hint) = SHELL.iter().find(|s| s.0 == name)?;
    if needs_argument(hint) && args.is_empty() {
        return None;
    }
    Some([*base, args].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" "))
}

/// The name of a task that starts with a shell shortcut: the command itself.
pub fn title(text: &str) -> Option<String> {
    let (sigil, name, args) = split(text)?;
    if sigil != '$' {
        return None;
    }
    shell_line(name, args.lines().next().unwrap_or_default()).map(|l| l.chars().take(48).collect())
}

/// Shell shortcuts go to the engine's own shell tool, so its permission rules
/// and its approval card apply to them like to any other command.
fn shell_prompt(line: &str) -> String {
    let fence = if line.contains("```") { "````" } else { "```" };
    format!("Shell shortcut. Use the shell tool once to run exactly the command below in the current folder. Do not change it, and do not get around a refusal. Then answer with one short line about the result; the output is already shown.\n{fence}sh\n{line}\n{fence}")
}

fn own_prompt(o: &Own, args: &str) -> String {
    let fill = |s: &str| if s.contains("{args}") { s.replace("{args}", args) } else if args.is_empty() { s.to_string() } else { format!("{s} {args}") };
    if o.run.is_empty() { fill(&o.prompt) } else { shell_prompt(&fill(&o.run)) }
}

/// The instructions the model gets in front of a message that uses commands.
pub fn directives(text: &str) -> Vec<String> {
    let mut out = vec![];
    if let Some((sigil, name, args)) = split(text) {
        if let Some(o) = own().iter().find(|o| o.sigil == sigil && o.name == name) {
            out.push(own_prompt(o, args));
        } else if sigil == '/' && name == "attention" {
            out.push("Mode: /attention. Use the native `attention` tool to organize tasks, Markdown pages, or structured databases in My Attention.".into());
        } else if sigil == '/' && let Some(Act::Ask(prompt)) = find(name).map(|c| c.act) {
            out.push(format!("Mode: /{name}. {prompt}"));
        } else if sigil == '$' && let Some(line) = shell_line(name, args) {
            out.push(shell_prompt(&line));
        }
    }
    for r in ranges_with(text, |_, _| false, is_skill) {
        let name = &text[r.start + 1..r.end];
        out.push(if is_server(name) {
            format!("Use the connected MCP server `{name}` for this request.")
        } else {
            format!("Apply skill `{name}` (from ~/.vouy/skills/{name}/SKILL.md if present) to this request.")
        });
    }
    // Marked, so a reopened task shows only what the person wrote.
    out.into_iter().map(|d| hidden_note(&d)).collect()
}

/// Words for the model that a reopened task does not show.
pub fn hidden_note(text: &str) -> String {
    format!("{NOTE_OPEN}{text}{NOTE_CLOSE}")
}

const NOTE_OPEN: &str = "<vouy-command>";
const NOTE_CLOSE: &str = "</vouy-command>";

/// Removes the instructions of commands from a replayed message.
pub fn without_directives(mut text: &str) -> &str {
    while let Some((_, rest)) = text.strip_prefix(NOTE_OPEN).and_then(|t| t.split_once(NOTE_CLOSE)) {
        text = rest.trim_start_matches('\n');
    }
    text
}

/// A short answer shown above the message box.
#[derive(Clone, PartialEq, Debug)]
pub struct Quick {
    pub title: String,
    pub body: String,
    pub icon: &'static str,
    /// A character instead of an icon.
    pub look: Option<String>,
    /// The task it was asked in. It is not shown in another one.
    pub task: Option<String>,
}

/// Calls, input, output and estimated cost of one task.
fn task_totals(id: &str) -> Option<(u64, u64, u64, f64)> {
    use std::io::BufRead;
    if id.is_empty() || !id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')) {
        return None;
    }
    let file = std::fs::File::open(crate::config::dir().join("sessions/v2").join(id).join("log.jsonl")).ok()?;
    let (mut map, mut sum) = (Default::default(), crate::usage::Summary { daily: vec![0; 280], ..Default::default() });
    let mut out = (0, 0, 0, 0.);
    for line in std::io::BufReader::new(file).lines().map_while(Result::ok).filter(|l| l.contains("\"model_call\"")) {
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        let d = &v["data"];
        if d["outcome"].as_str() == Some("failed") {
            continue;
        }
        out.3 += crate::usage::add_call(&mut map, &mut sum, d, 0);
        out.0 += 1;
        out.1 += d["input_tokens"].as_u64().unwrap_or(0);
        out.2 += d["output_tokens"].as_u64().unwrap_or(0);
    }
    (out.0 > 0).then_some(out)
}

/// Names only. A value could be a secret.
fn env_names() -> Vec<String> {
    let mut names: Vec<String> = std::env::vars_os().map(|(k, _)| k.to_string_lossy().to_string()).collect();
    names.sort();
    names
}

fn open_terminal(dir: &str) -> Result<(), String> {
    let fail = || tr("Could not open a terminal here.");
    let dir = std::path::Path::new(dir);
    if !dir.is_dir() {
        return Err(fail());
    }
    if cfg!(target_os = "macos") {
        return std::process::Command::new("open").args(["-a", "Terminal"]).arg(dir).status().ok().filter(|s| s.success()).map(|_| ()).ok_or_else(fail);
    }
    let tries: &[(&str, &[&str])] = if cfg!(windows) {
        &[("wt", &["-d", "."]), ("cmd", &["/C", "start", "cmd"])]
    } else {
        &[("x-terminal-emulator", &[]), ("gnome-terminal", &[]), ("konsole", &[]), ("xfce4-terminal", &[]), ("kitty", &[]), ("alacritty", &[]), ("foot", &[]), ("xterm", &[])]
    };
    for (bin, args) in tries {
        if let Ok(mut child) = std::process::Command::new(bin).args(*args).current_dir(dir).spawn() {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(());
        }
    }
    Err(fail())
}

/// Takes a picture of the screen. On a Mac the person picks the part.
fn take_screenshot(path: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let done = std::process::Command::new("screencapture").args(["-i", "-x"]).arg(path).status().map(|_| ()).map_err(|e| e.to_string());
    #[cfg(target_os = "linux")]
    let done = crate::computer::take_linux_screenshot(path);
    #[cfg(windows)]
    let done = {
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; $b=[System.Windows.Forms.SystemInformation]::VirtualScreen; $i=New-Object System.Drawing.Bitmap $b.Width,$b.Height; $g=[System.Drawing.Graphics]::FromImage($i); $g.CopyFromScreen($b.Left,$b.Top,0,0,$i.Size); $i.Save('{}')",
            crate::config::ps_quoted(&path.to_string_lossy())
        );
        crate::engine::silent_cmd("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]).status().map(|_| ()).map_err(|e| e.to_string())
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    let done: Result<(), String> = Err(String::new());
    done
}

impl VouyApp {
    fn open_task(&self) -> Option<String> {
        self.active.clone().filter(|_| !self.is_empty_thread())
    }

    fn need_task(&mut self, cx: &mut Context<Self>) {
        self.extras_notice(tr("Open a task first."), cx);
    }

    /// A command the engine answers. With nothing said yet there is nothing to do.
    fn send_engine(&mut self, line: &str, cx: &mut Context<Self>) {
        if self.is_empty_thread() {
            return self.need_task(cx);
        }
        self.send(line.to_string(), cx);
    }

    /// Sets it when a value is given, otherwise opens its menu in the message box.
    fn setting_or_menu(&mut self, what: &str, arg: &str, cx: &mut Context<Self>) {
        if !arg.is_empty() {
            return self.send(format!("/{what} {arg}"), cx);
        }
        self.menu = Some(if what == "mode" { "mode" } else { "model" }.into());
        cx.notify();
    }

    fn worktree_next(&mut self, cx: &mut Context<Self>) {
        if !self.is_empty_thread() {
            self.new_thread(cx);
        }
        let _ = crate::remote_server::set_active_instance(None);
        self.worktree.picked = true;
        self.pending_composer_focus = true;
        self.probe_worktree(cx);
        self.extras_notice(tr("Your next task gets its own copy of the project."), cx);
    }

    fn attach_screenshot(&mut self, cx: &mut Context<Self>) {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let dir = crate::config::dir().join("attachments");
        let path = dir.join(format!("screen-{stamp}.png"));
        cx.spawn(async move |this, cx| {
            let shot = path.clone();
            let done = cx
                .background_executor()
                .spawn(async move {
                    let _ = std::fs::create_dir_all(&dir);
                    take_screenshot(&shot)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                // Without a file and without an error, the person pressed Escape.
                if path.is_file() {
                    app.attachments.push(path.display().to_string());
                    app.pending_composer_focus = true;
                } else if done.is_err() {
                    app.extras_notice(tr("Could not take a screenshot."), cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs `text` if it is a command the app handles itself. Anything else is a message.
    pub(crate) fn try_command(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((sigil, name, args)) = split(text) else { return false };
        if let Some(o) = own().into_iter().find(|o| o.sigil == sigil && o.name == name) {
            return self.wants_more(&o.hint, args, cx);
        }
        if sigil == '/' {
            let Some(c) = find(name) else { return false };
            if self.wants_more(c.hint, args, cx) {
                return true;
            }
            let Act::App(run) = c.act else { return false };
            let args = args.to_string();
            self.input.update(cx, |i, cx| i.set_text("", cx));
            self.popup_index = 0;
            run(self, &args, window, cx);
            cx.notify();
            return true;
        }
        if let Some(s) = SHELL.iter().find(|s| s.0 == name) {
            return self.wants_more(s.4, args, cx);
        }
        if QUICK.iter().any(|q| q.0 == name) || HIDDEN.iter().any(|h| h.0 == name) {
            self.input.update(cx, |i, cx| i.set_text("", cx));
            self.popup_index = 0;
            self.quick(name.to_string(), cx);
            return true;
        }
        false
    }

    fn wants_more(&mut self, hint: &str, args: &str, cx: &mut Context<Self>) -> bool {
        let missing = needs_argument(hint) && args.is_empty();
        if missing {
            self.extras_notice(crate::tf!("This command needs more: {what}", what = tr(hint.trim_matches(['<', '>']))), cx);
        }
        missing
    }

    fn quick(&mut self, name: String, cx: &mut Context<Self>) {
        if let Some((_, look, says)) = HIDDEN.iter().find(|h| h.0 == name) {
            let look = if look.is_empty() {
                let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(7);
                crate::wardrobe::surprise(seed)
            } else {
                look.to_string()
            };
            return self.show_quick(Quick { title: tr(says), body: String::new(), icon: "pet", look: Some(look), task: None }, cx);
        }
        let Some((_, icon, title)) = QUICK.iter().copied().find(|q| q.0 == name) else { return };
        let card = move |body: String| Quick { title: tr(title), body, icon, look: None, task: None };
        let body = match name.as_str() {
            "cwd" => self.active_cwd(),
            "branch" => self.git_branch.clone().unwrap_or_else(|| tr("This folder is not a Git repository.")),
            "model" => self.config("model").map(|m| format!("{}\n{}", crate::brand::model_name(&m.current_name()), m.current)).unwrap_or_else(|| tr("No model is connected.")),
            "env" => env_names().join("\n"),
            "version" => format!("Vouy {}", env!("CARGO_PKG_VERSION")),
            _ => {
                let context = self.session().and_then(|s| s.usage);
                let id = self.open_task().unwrap_or_default();
                cx.spawn(async move |this, cx| {
                    let sum = cx.background_executor().spawn(async move { task_totals(&id) }).await;
                    let _ = this.update(cx, |app, cx| {
                        let body = match sum {
                            None => tr("Nothing yet. Send a message first."),
                            Some((calls, _, _, cost)) if name == "cost" => crate::tf!("About {cost} for {calls} model calls", cost = crate::usage::usd(cost), calls = calls),
                            Some((_, input, output, _)) => {
                                let mut lines = vec![crate::tf!("{n} in", n = crate::usage::short(input)), crate::tf!("{n} out", n = crate::usage::short(output))];
                                if let Some((used, size)) = context.filter(|(_, s)| *s > 0) {
                                    lines.push(crate::tf!("{used} of {size} context used", used = crate::usage::short(used), size = crate::usage::short(size)));
                                }
                                lines.join("\n")
                            }
                        };
                        app.show_quick(card(body), cx);
                    });
                })
                .detach();
                return;
            }
        };
        self.show_quick(card(body), cx);
    }

    fn show_quick(&mut self, q: Quick, cx: &mut Context<Self>) {
        self.extras.quick = Some(Quick { task: self.active.clone(), ..q });
        self.pending_composer_focus = true;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_commands_and_leaves_paths_alone() {
        assert_eq!(split("/plan add tests"), Some(('/', "plan", "add tests")));
        assert_eq!(split("  $ls  -la "), Some(('$', "ls", "-la")));
        assert_eq!(split("/new"), Some(('/', "new", "")));
        assert_eq!(split("/fix\nthe build"), Some(('/', "fix", "the build")));
        for plain in ["/usr/bin is missing", "/", "$", "hello /plan", "", "/ plan"] {
            assert_eq!(split(plain), None, "{plain}");
        }
    }

    #[test]
    fn colors_only_real_commands() {
        let cmd = |c: char, n: &str| (c, n) == ('/', "plan") || (c, n) == ('$', "ls");
        let skill = |n: &str| n == "pdf";
        let got = |t: &str| ranges_with(t, cmd, skill).into_iter().map(|r| t[r].to_string()).collect::<Vec<_>>();
        assert_eq!(got("/plan the thing"), ["/plan"]);
        assert_eq!(got("/planet"), [""; 0]);
        assert_eq!(got("then /plan it"), [""; 0]);
        assert_eq!(got(" $ls -la"), ["$ls"]);
        assert_eq!(got("/plan a report with $pdf, please"), ["/plan", "$pdf"]);
        assert_eq!(got("é ü $pdf"), ["$pdf"], "offsets are bytes, not letters");
        assert_eq!(got("costs $5 or a$pdf"), [""; 0]);
    }

    #[test]
    fn every_command_is_named_once_and_has_an_icon() {
        assert!(ALL.len() >= 30);
        let mut names: Vec<_> = ALL.iter().map(|c| c.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), ALL.len());
        let icons = ALL.iter().map(|c| c.icon).chain(SHELL.iter().map(|s| s.1)).chain(QUICK.iter().map(|q| q.1));
        for i in icons {
            assert!(crate::assets::Assets::get(&format!("icons/{i}.svg")).is_some(), "no icon {i}");
        }
        for (name, look, _) in HIDDEN {
            assert!(look.is_empty() || crate::wardrobe::valid(look), "{name} has no such look");
        }
    }

    #[test]
    fn shell_shortcuts_go_through_the_shell_tool() {
        assert_eq!(shell_line("ls", "-la").as_deref(), Some("ls -la"));
        assert_eq!(shell_line("run", "make all").as_deref(), Some("make all"));
        assert_eq!(shell_line("git", ""), None, "it needs a command");
        assert_eq!(shell_line("nope", "x"), None);
        assert_eq!(title("$ls src").as_deref(), Some("ls src"));
        assert_eq!(title("/plan it"), None);
        let p = shell_prompt("echo '```'");
        assert!(p.contains("shell tool") && p.contains("\n````sh\necho '```'\n````"));
    }

    #[test]
    fn instructions_are_not_shown_again() {
        let sent = directives("/plan a trip");
        assert!(sent[0].contains("Mode: /plan. "));
        let whole = format!("{}\n/plan a trip", sent.join("\n"));
        assert_eq!(without_directives(&whole), "/plan a trip");
        assert_eq!(crate::threads::visible_prompt(&whole), "/plan a trip");
        assert!(directives("hello").is_empty());
    }

    #[test]
    fn env_shows_names_only() {
        let names = env_names();
        assert!(names.iter().any(|n| n == "PATH" || n == "Path"));
        assert!(!names.iter().any(|n| n.contains('=') && !n.starts_with('=')));
    }

    #[test]
    fn reads_the_persons_own_commands() {
        let v = serde_json::json!({"commands": [
            {"name": "/Ship", "prompt": "Ship it"},
            {"name": "$lint", "run": "bun lint {args}"},
            {"name": "no spaces", "prompt": "x"},
            {"name": "/empty"}
        ]});
        let got = parse_own(&v);
        assert_eq!(got.iter().map(|o| format!("{}{}", o.sigil, o.name)).collect::<Vec<_>>(), ["/ship", "$lint"]);
        assert_eq!(own_prompt(&got[0], "now"), "Ship it now");
        assert!(own_prompt(&got[1], "src").contains("bun lint src\n"));
    }
}
