use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Default)]
pub struct Thread {
    pub id: String,
    pub title: String,
    pub workspace: String,
    pub updated: u64,
    pub parent_id: Option<String>,
    pub agent_name: Option<String>,
    pub children: Vec<Thread>,
}

pub struct Project {
    pub path: String,
    pub name: String,
    pub threads: Vec<Thread>,
}

/// Normalize a filesystem path for consistent cross-platform comparison.
/// Strips Windows extended-length prefixes (`\\?\`, `\\?\UNC\`), converts `\` to `/`,
/// collapses redundant slashes, trims trailing slashes (preserving `/` and `c:/`),
/// and lowercases Windows paths (and drive letters everywhere).
pub fn norm_path(p: &str) -> String {
    let raw = p.trim();
    if raw.is_empty() {
        return String::new();
    }
    // `get` keeps a non-ASCII character in the first 8 bytes from panicking.
    let head = raw.get(..8).unwrap_or_default();
    let stripped = if head.eq_ignore_ascii_case(r"\\?\UNC\") {
        format!("//{}", &raw[8..])
    } else if head.eq_ignore_ascii_case("//?/UNC/") {
        format!("//{}", &raw[8..])
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else if let Some(rest) = raw.strip_prefix("//?/") {
        rest.to_string()
    } else {
        raw.to_string()
    };

    let replaced = stripped.replace('\\', "/");
    let mut s = String::with_capacity(replaced.len());
    let unc = replaced.starts_with("//");
    let iter_src = if unc {
        s.push_str("//");
        &replaced[2..]
    } else {
        replaced.as_str()
    };
    let mut prev_slash = unc;
    for ch in iter_src.chars() {
        if ch == '/' {
            if !prev_slash {
                s.push('/');
            }
            prev_slash = true;
        } else {
            s.push(ch);
            prev_slash = false;
        }
    }

    let is_windows_drive = {
        let bytes = s.as_bytes();
        bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
    };

    while s.len() > 1 && (s.ends_with('/') || ((cfg!(windows) || is_windows_drive || unc) && s.ends_with(' '))) {
        let bytes = s.as_bytes();
        if bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/' {
            break;
        }
        if unc && s == "//" {
            break;
        }
        s.pop();
    }

    if cfg!(windows) || is_windows_drive || unc {
        s.to_lowercase()
    } else {
        s
    }
}

pub fn known() -> Vec<String> {
    crate::db::pref("known_projects").and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

pub fn remember(path: &str) {
    let path = &crate::worktrees::project_of(path);
    let key = norm_path(path);
    if key.is_empty() || key == "/" {
        return;
    }
    let mut list = known();
    if !list.iter().any(|p| norm_path(p) == key) {
        list.insert(0, path.to_string());
        let _ = crate::db::set_pref("known_projects", serde_json::json!(list));
    }
    let _ = crate::db::set_pref("last_cwd", serde_json::json!(path));
}

pub fn forget(path: &str) {
    let key = norm_path(path);
    if key.is_empty() {
        return;
    }
    let mut list = known();
    let before = list.len();
    list.retain(|p| norm_path(p) != key);
    if list.len() != before {
        let _ = crate::db::set_pref("known_projects", serde_json::json!(list));
    }
    if let Some(last) = crate::db::pref("last_cwd").and_then(|v| v.as_str().map(str::to_string))
        && norm_path(&last) == key
    {
        let _ = crate::db::set_pref("last_cwd", serde_json::Value::Null);
    }
}

pub fn last_cwd() -> Option<String> {
    crate::db::pref("last_cwd")
        .and_then(|v| v.as_str().map(str::to_string))
        .filter(|p| Path::new(p).is_dir() && !is_hidden(p))
}

pub fn display_name(path: &str) -> String {
    let key = norm_path(path);
    crate::db::pref("project_names")
        .and_then(|v| {
            v.get(path)
                .and_then(|n| n.as_str())
                .or_else(|| {
                    v.as_object().and_then(|o| {
                        o.iter().find_map(|(k, val)| (norm_path(k) == key).then(|| val.as_str()).flatten())
                    })
                })
                .map(str::to_string)
        })
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string()))
}

pub fn set_display_name(path: &str, name: &str) {
    let key = norm_path(path);
    let mut all = crate::db::pref("project_names").filter(|v| v.is_object()).unwrap_or_else(|| serde_json::json!({}));
    if let Some(o) = all.as_object_mut() {
        o.retain(|k, _| norm_path(k) != key);
        if !name.trim().is_empty() {
            o.insert(path.to_string(), serde_json::json!(name.trim()));
        }
    }
    let _ = crate::db::set_pref("project_names", all);
}

pub fn cached() -> Vec<Project> {
    build(crate::db::cached_threads().into_iter().map(|r| Thread {
        id: r.id,
        title: r.title,
        workspace: r.cwd,
        updated: r.updated,
        ..Default::default()
    }).collect())
}

fn append_v2_index_line(index_path: &Path, formatted_line: &str) -> Result<(), String> {
    if let Some(parent) = index_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut last_err = String::new();
    for attempt in 0..5 {
        let open_res = std::fs::OpenOptions::new()
            .read(true)
            .create(true)
            .append(true)
            .open(index_path);
        match open_res {
            Ok(mut file) => {
                let needs_leading_newline = match file.metadata() {
                    Ok(meta) if meta.len() > 0 => {
                        let mut last = [0u8; 1];
                        file.seek(SeekFrom::End(-1)).is_ok()
                            && file.read_exact(&mut last).is_ok()
                            && last[0] != b'\n'
                    }
                    _ => false,
                };
                let write_res = (|| -> std::io::Result<()> {
                    if needs_leading_newline {
                        file.write_all(b"\n")?;
                    }
                    file.write_all(formatted_line.as_bytes())?;
                    file.flush()
                })();
                match write_res {
                    Ok(()) => return Ok(()),
                    Err(e) => last_err = e.to_string(),
                }
            }
            Err(e) => last_err = e.to_string(),
        }
        if attempt < 4 {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    Err(if last_err.is_empty() { "Failed to write index.jsonl".into() } else { last_err })
}

pub fn persist_title(id: &str, workspace: &str, title: &str, updated: u64, turns: usize) -> Result<(), String> {
    let root = dirs::home_dir().ok_or("Missing home directory")?.join(".vouy/sessions/v2");
    let line = serde_json::json!({
        "op": "put", "id": id, "role": "root", "host": "app", "title": title,
        "workspace": workspace, "origin": workspace, "created": updated,
        "updated": updated, "turns": turns, "opened": [0,0,0,0,0]
    }).to_string();
    let formatted = crate::import::format_v2_event(&line[..line.len() - 1]);
    append_v2_index_line(&root.join("index.jsonl"), &formatted)
}

pub fn load() -> Vec<Project> {
    let Some(text) = index_text() else { return cached() };
    let (rows, has_deletions) = parse_index(&text);
    if rows.is_empty() && !has_deletions { return cached(); }
    let all: Vec<Thread> = rows.into_values().collect();
    let _ = crate::db::replace_threads(
        all.iter()
            .filter(|t| t.parent_id.is_none())
            .map(|t| crate::db::ThreadRow { id: t.id.clone(), cwd: t.workspace.clone(), title: t.title.clone(), updated: t.updated })
            .collect(),
    );
    build(all)
}

/// The chats of an index file, and whether it deletes any.
fn parse_index(text: &str) -> (HashMap<String, Thread>, bool) {
    let mut rows: HashMap<String, Thread> = HashMap::new();
    let mut gone: HashSet<String> = HashSet::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        let id = v["id"].as_str().unwrap_or_default().to_string();
        if id.is_empty() {
            continue;
        }
        if v["op"].as_str() == Some("del") {
            rows.remove(&id);
            gone.insert(id);
            continue;
        }
        // An engine that was still writing can note a chat after it was
        // deleted. Only an import brings a deleted id back on purpose.
        if gone.contains(&id) && !id.starts_with("imp-") { continue; }
        if v["op"] == "opened" { continue; }
        let parent_id = v["parent_id"]
            .as_str()
            .or_else(|| v["parent"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if v["role"].as_str().is_some_and(|r| r != "root") && parent_id.is_none() {
            continue;
        }
        let title = v["title"].as_str().unwrap_or_default().to_string();
        let workspace = v["workspace"].as_str().unwrap_or_default().to_string();
        if is_internal_thread(&workspace, &title) {
            continue;
        }
        let agent_name = v["agent_name"]
            .as_str()
            .or_else(|| v["agent"].as_str())
            .or_else(|| v["role"].as_str().filter(|r| !matches!(*r, "root" | "child" | "subagent")))
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        rows.insert(
            id.clone(),
            Thread {
                id,
                title,
                workspace,
                updated: v["updated"].as_u64().unwrap_or(0),
                parent_id,
                agent_name,
                children: Vec::new(),
            },
        );
    }
    (rows, !gone.is_empty())
}

fn index_text() -> Option<String> {
    std::fs::read_to_string(dirs::home_dir()?.join(".vouy/sessions/v2/index.jsonl")).ok().filter(|t| !t.trim().is_empty())
}

/// Archived chats by project, also of projects that were taken off the sidebar.
pub fn load_archived(ids: &HashSet<String>) -> Vec<Project> {
    if ids.is_empty() { return vec![]; }
    let all: Vec<Thread> = match index_text() {
        Some(text) => parse_index(&text).0.into_values().collect(),
        None => crate::db::cached_threads().into_iter().map(|r| Thread { id: r.id, title: r.title, workspace: r.cwd, updated: r.updated, ..Default::default() }).collect(),
    };
    keep_archived(group(all, &HashSet::new()), ids)
}

fn keep_archived(mut projects: Vec<Project>, ids: &HashSet<String>) -> Vec<Project> {
    for p in &mut projects {
        p.threads.retain(|t| ids.contains(&t.id));
    }
    projects.retain(|p| !p.threads.is_empty());
    projects.sort_by_key(|p| std::cmp::Reverse(p.threads[0].updated));
    projects
}

fn is_internal_thread(workspace: &str, title: &str) -> bool {
    workspace.replace('\\', "/").contains("/.vouy/internal")
        || workspace.contains("\\.vouy\\internal")
        || title.starts_with("INSTANT ")
        || title.starts_with("You are Glide")
        || title.starts_with("You are Vouy")
}

fn timestamp_ms(raw: u64) -> u64 {
    match raw {
        0..=999_999_999 => 0,
        1_000_000_000..=9_999_999_999 => raw * 1000,
        1_000_000_000_000_000_000.. => raw / 1_000_000,
        1_000_000_000_000_000.. => raw / 1000,
        _ => raw,
    }
}

pub fn visible_prompt(raw: &str) -> &str {
    let mut text = raw.trim();
    loop {
        let Some(tag) = ["environment_context", "environmentcontext", "pasted_content", "pastedcontent", "ide_opened_file", "vouy-command", "system-reminder", "user_instructions"]
            .into_iter().find(|tag| text.strip_prefix('<').and_then(|s| s.strip_prefix(tag)).is_some_and(|tail| tail.starts_with(['>', ' ', '\n']))) else { break };
        let Some((_, rest)) = text.split_once(&format!("</{tag}>")) else { return "" };
        text = rest.trim();
    }
    if let Some((_,tail))=text.split_once("## My request:"){return tail.trim();}
    if text.starts_with("# AGENTS.md instructions") || text.starts_with("AGENTS.md instructions") {return "";}
    text
}

pub fn placeholder(title: &str) -> bool {
    let text = title.trim();
    text.is_empty() || text.starts_with('<') || ["new task", "new chat", "untitled", "untitled session", "untitled chat", "untitled task", "untitled conversation"]
        .iter().any(|label| text.eq_ignore_ascii_case(label))
}

fn recovered_title(id: &str, updated: u64) -> String {
    use std::io::{BufRead,BufReader,Read};
    use std::sync::{Mutex,LazyLock};
    static CACHE: LazyLock<Mutex<HashMap<String,(u64,String)>>> = LazyLock::new(Default::default);
    if let Ok(cache)=CACHE.lock() && let Some((stamp,title))=cache.get(id) && *stamp==updated {
        return title.clone();
    }
    let mut title=None;
    if !id.is_empty() && id.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'-'|b'_'))
        && let Ok(file)=std::fs::File::open(crate::config::dir().join("sessions/v2").join(id).join("log.jsonl")) {
        for line in BufReader::new(file.take(96*1024)).lines().map_while(Result::ok){
            let Ok(msg)=serde_json::from_str::<serde_json::Value>(&line) else{continue};
            if msg["type"]!="user"{continue;}
            let prompt=visible_prompt(msg["data"]["text"].as_str().unwrap_or_default());
            if prompt.is_empty()||prompt.starts_with('<')||crate::memory::contains_secret(prompt){continue;}
            let short=crate::greet::short_title(prompt);
            if !placeholder(&short) && short != crate::i18n::tr("New task") {
                let greeting = short == crate::i18n::tr("Quick chat") || short == "Quick chat";
                title = Some(short);
                if !greeting { break; }
            }
        }
    }
    let name=title.unwrap_or_else(||format!("Session · {}",id.chars().rev().take(5).collect::<String>().chars().rev().collect::<String>()));
    if let Ok(mut cache)=CACHE.lock(){
        if cache.len()>=4096{cache.clear();}
        cache.insert(id.to_owned(),(updated,name.clone()));
    }
    name
}

/// The role a subagent was started with. Only its own log names it.
fn recovered_role(id: &str) -> Option<String> {
    use std::io::BufRead;
    use std::sync::{LazyLock, Mutex};
    static CACHE: LazyLock<Mutex<HashMap<String, Option<String>>>> = LazyLock::new(Default::default);
    if let Some(role) = CACHE.lock().ok().and_then(|c| c.get(id).cloned()) {
        return role;
    }
    if !safe_id(id) {
        return None;
    }
    let file = std::fs::File::open(crate::config::dir().join("sessions/v2").join(id).join("log.jsonl")).ok()?;
    let role = std::io::BufReader::new(file.take(96 * 1024)).lines().take(8).map_while(Result::ok).find_map(|line| {
        let v: serde_json::Value = serde_json::from_str(&line).ok()?;
        (v["key"] == "prefs").then(|| role_in(v["value"]["instructions"].as_str().unwrap_or_default())).flatten()
    });
    if let Ok(mut c) = CACHE.lock() {
        c.insert(id.to_string(), role.clone());
    }
    role
}

fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

/// "You are the css-audit subagent. ..." is about "css-audit".
fn role_in(text: &str) -> Option<String> {
    let line = text.trim_start().lines().next()?;
    let head = line.get(..8).filter(|h| h.eq_ignore_ascii_case("you are ")).map(|_| &line[8..])?;
    let head = ["the ", "a ", "an "].iter().find_map(|a| head.get(..a.len()).filter(|h| h.eq_ignore_ascii_case(a)).map(|_| &head[a.len()..])).unwrap_or(head);
    let words: Vec<&str> = head.split_whitespace().take(5).collect();
    let at = words.iter().position(|w| matches!(w.trim_matches(|c: char| !c.is_alphanumeric()).to_ascii_lowercase().as_str(), "subagent" | "agent"))?;
    (1..=3).contains(&at).then(|| words[..at].join(" ").trim_matches(['"', '\'', '`']).to_string()).filter(|n| !n.is_empty())
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) if !s.split(' ').next().unwrap_or_default().contains(['.', '/', '(']) => f.to_uppercase().collect::<String>() + c.as_str(),
        _ => s.to_string(),
    }
}

/// A prompt such as "Implement ONLY posts.ts and export ..." as a short name.
pub fn short_name(raw: &str) -> String {
    if let Some(role) = role_in(raw) {
        return capital(&role.replace(['-', '_'], " "));
    }
    let mut text = raw.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().trim_start_matches(['#', '-', '*', '>', ' ']);
    const LEAD: [&str; 16] = ["child ·", "child:", "subagent:", "task:", "goal:", "title:", "please ", "your only task is to ", "your task is to ", "your job is to ", "your only job is to ", "you must ", "you should ", "i want you to ", "can you ", "now "];
    while let Some(l) = LEAD.iter().find(|l| text.get(..l.len()).is_some_and(|h| h.eq_ignore_ascii_case(l))) {
        text = text[l.len()..].trim_start();
    }
    for stop in [". ", "; ", ": ", ", ", " (", " - ", "..."] {
        if let Some((head, _)) = text.split_once(stop) && head.split_whitespace().count() >= 2 {
            text = head;
        }
    }
    let mut words: Vec<String> = vec![];
    let mut len = 0;
    for w in text.split_whitespace() {
        let w = w.trim_matches(['`', '"', '\'', '*', ',']).trim_end_matches(['.', '!', '?', ':', '…']);
        if w.is_empty() || matches!(w, "ONLY" | "EXACTLY" | "JUST" | "STRICTLY" | "MUST") || matches!(w.to_ascii_lowercase().as_str(), "the" | "a" | "an" | "only") {
            continue;
        }
        // "and" starts the next step, which is more than a name needs.
        if words.len() >= 2 && matches!(w, "and" | "then" | "so" | "that" | "which" | "AND") {
            break;
        }
        let w = if w.contains('/') && !w.contains("://") { w.trim_end_matches('/').rsplit('/').next().unwrap_or(w) } else { w };
        len += w.chars().count() + 1;
        if words.len() >= 6 || len > 36 && !words.is_empty() {
            break;
        }
        words.push(w.chars().take(36).collect());
    }
    while words.len() > 1 && words.last().is_some_and(|w| matches!(w.to_ascii_lowercase().as_str(), "to" | "in" | "of" | "for" | "with" | "or" | "from" | "on" | "by" | "at" | "into" | "and" | "is" | "as")) {
        words.pop();
    }
    if words.is_empty() { crate::i18n::tr("Subagent") } else { capital(&words.join(" ")) }
}

/// One short name for each subagent of a chat. Two never read the same.
pub fn child_names(children: &[Thread]) -> Vec<String> {
    let role = |t: &Thread| t.agent_name.as_deref().map(str::trim).filter(|n| !n.is_empty() && !["child", "root", "subagent", "agent", "general", "default"].iter().any(|g| n.eq_ignore_ascii_case(g))).map(short_name);
    let roles: Vec<Option<String>> = children.iter().map(role).collect();
    let mut used: HashMap<String, usize> = HashMap::new();
    children
        .iter()
        .zip(&roles)
        .map(|(t, r)| {
            let name = match r {
                Some(r) if roles.iter().flatten().filter(|o| *o == r).count() == 1 || placeholder(&t.title) => r.clone(),
                _ => short_name(&t.title),
            };
            let n = used.entry(name.clone()).or_default();
            *n += 1;
            if *n == 1 { name } else { format!("{name} {n}") }
        })
        .collect()
}

fn build(threads: Vec<Thread>) -> Vec<Project> {
    let hide: HashSet<String> = hidden().into_iter().map(|h| norm_path(&h)).collect();
    let mut projects = group(threads, &hide);
    let mut seen_keys: HashSet<String> = projects.iter().map(|p| norm_path(&p.path)).collect();
    for path in known() {
        let key = norm_path(&path);
        if !key.is_empty() && !hide.contains(&key) && !seen_keys.contains(&key) && Path::new(&path).is_dir() {
            seen_keys.insert(key);
            let name = display_name(&path);
            projects.push(Project { path, name, threads: vec![] });
        }
    }
    projects.sort_by(|a, b| {
        let pa = crate::db::project_pinned(&a.path);
        let pb = crate::db::project_pinned(&b.path);
        pb.cmp(&pa).then(b.threads.first().map(|t| t.updated).cmp(&a.threads.first().map(|t| t.updated)))
    });
    projects
}

/// Puts subagents under their chat and chats under their project.
fn group(threads: Vec<Thread>, hide: &HashSet<String>) -> Vec<Project> {
    let mut roots: Vec<Thread> = Vec::new();
    let mut children_by_parent: HashMap<String, Vec<Thread>> = HashMap::new();
    for mut t in threads {
        t.updated = timestamp_ms(t.updated);
        t.title = visible_prompt(&t.title).to_owned();
        if placeholder(&t.title) || t.title == crate::i18n::tr("New task") {
            t.title = recovered_title(&t.id, t.updated);
        }
        if t.parent_id.is_some() && t.agent_name.is_none() {
            t.agent_name = recovered_role(&t.id);
        }
        if let Some(pid) = t.parent_id.clone().filter(|p| !p.is_empty()) {
            children_by_parent.entry(pid).or_default().push(t);
        } else {
            roots.push(t);
        }
    }
    let mut by: HashMap<String, (String, Vec<Thread>)> = HashMap::new();
    for mut t in roots {
        if let Some(kids) = children_by_parent.remove(&t.id) {
            t.children.extend(kids);
            t.children.sort_by(|a, b| b.updated.cmp(&a.updated));
        }
        // A task in a worktree belongs to the project it branched from.
        let home = crate::worktrees::project_of(&t.workspace);
        let key = norm_path(&home);
        let entry = by.entry(key).or_insert_with(|| (home.clone(), Vec::new()));
        if entry.1.first().is_none_or(|first| t.updated > first.updated) && !home.is_empty() {
            entry.0 = home;
        }
        entry.1.push(t);
    }
    by.into_iter()
        .filter(|(key, _)| !hide.contains(key))
        .map(|(_, (path, mut threads))| {
            threads.sort_by(|a, b| b.updated.cmp(&a.updated));
            let name = display_name(&path);
            Project { path, name, threads }
        })
        .collect()
}

pub fn archived() -> std::collections::HashSet<String> {
    crate::db::pref("archived_threads").and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

/// `set` with these chats archived or brought back.
pub fn with_archived(set: &HashSet<String>, ids: &[String], archive: bool) -> HashSet<String> {
    let mut set = set.clone();
    for id in ids {
        if archive {
            set.insert(id.clone());
        } else {
            set.remove(id);
        }
    }
    set
}

pub fn set_archived(ids: &[String], archive: bool) -> Result<HashSet<String>, String> {
    let set = with_archived(&archived(), ids, archive);
    crate::db::set_pref("archived_threads", serde_json::json!(set))?;
    Ok(set)
}

fn said(line: &str, query: &str) -> bool {
    if !(line.contains("\"type\":\"user\"") || line.contains("\"type\":\"assistant\"")) {
        return false;
    }
    let Ok(record) = serde_json::from_str::<serde_json::Value>(line) else { return false };
    let Some(text) = record["data"]["text"].as_str() else { return false };
    let text = match record["type"].as_str() {
        Some("user") => visible_prompt(text),
        Some("assistant") => text,
        _ => return false,
    };
    text.to_lowercase().contains(query)
}

pub fn search_content(query: &str) -> std::collections::HashSet<String> {
    let mut hits = std::collections::HashSet::new();
    let q = query.to_lowercase();
    let Some(home) = dirs::home_dir() else { return hits };
    let Ok(rd) = std::fs::read_dir(home.join(".vouy/sessions/v2")) else { return hits };
    for e in rd.flatten() {
        let log = e.path().join("log.jsonl");
        use std::io::BufRead;
        let Ok(file) = std::fs::File::open(&log) else { continue };
        for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
            if said(&line, &q) {
                hits.insert(e.file_name().to_string_lossy().to_string());
                break;
            }
        }
    }
    hits
}

pub fn hidden() -> Vec<String> {
    let raw: Vec<String> = crate::db::pref("hidden_projects").and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(raw.len());
    for p in raw {
        let norm = norm_path(&p);
        if !norm.is_empty() && seen.insert(norm.clone()) {
            out.push(norm);
        }
    }
    out
}

pub fn is_hidden(path: &str) -> bool {
    let key = norm_path(path);
    if key.is_empty() {
        return false;
    }
    hidden().iter().any(|h| h == &key)
}

pub fn set_hidden(path: &str, hide: bool) {
    let key = norm_path(path);
    if key.is_empty() {
        return;
    }
    if hide {
        forget(path);
    }
    let mut list = hidden();
    list.retain(|p| p != &key);
    if hide {
        list.push(key);
    }
    let _ = crate::db::set_pref("hidden_projects", serde_json::json!(list));
}

/// Deletes chats for good: the index first, so a failure leaves them whole.
pub fn delete(ids: &[String]) -> Result<(), String> {
    let root = dirs::home_dir().ok_or("no home folder")?.join(".vouy/sessions/v2");
    erase(&root, ids)?;
    let gone: HashSet<&String> = ids.iter().collect();
    crate::db::replace_threads(crate::db::cached_threads().into_iter().filter(|r| !gone.contains(&r.id)).collect())?;
    set_archived(ids, false).map(|_| ())
}

fn erase(root: &Path, ids: &[String]) -> Result<(), String> {
    let lines: String = ids
        .iter()
        .filter(|id| safe_id(id))
        .map(|id| {
            let line = serde_json::json!({"op": "del", "id": id, "ts": now_ms()}).to_string();
            crate::import::format_v2_event(&line[..line.len() - 1])
        })
        .collect();
    if lines.is_empty() {
        return Ok(());
    }
    append_v2_index_line(&root.join("index.jsonl"), &lines)?;
    for id in ids.iter().filter(|id| safe_id(id)) {
        let dir = root.join(id);
        if dir.is_dir() {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
    Ok(())
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn ago(ms: u64) -> String {
    let ms = timestamp_ms(ms);
    if ms == 0 { return String::new(); }
    let now = now_ms();
    let s = now.saturating_sub(ms) / 1000;
    match s {
        0..60 => crate::i18n::tr("now"),
        60..3600 => crate::tf!("{n}m", n = s / 60),
        3600..86400 => crate::tf!("{n}h", n = s / 3600),
        86400..2592000 => crate::tf!("{n}d", n = s / 86400),
        2592000..31536000 => format!("{}mo", s / 2592000),
        _ => format!("{}y", s / 31536000),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn search_reads_what_was_said_not_how_it_is_stored() {
        let line = |kind: &str, text: &str| serde_json::json!({"type": kind, "data": {"text": text}}).to_string();
        for word in ["text", "type", "user", "data"] {
            assert!(!super::said(&line("user", "Hello"), word), "{word}");
        }
        assert!(super::said(&line("user", r"Open C:\Users\Ann"), r"c:\users"));
        assert!(super::said(&line("assistant", "He said \"yes\""), "said \"yes\""));
        assert!(!super::said(&line("tool", "Hello"), "hello"));
    }

    use super::*;

    #[test]
    fn norm_path_handles_windows_and_unix() {
        assert_eq!(norm_path("/Users/alex/repo/"), "/Users/alex/repo");
        assert_eq!(norm_path("/"), "/");
        assert_eq!(norm_path(r"\\?\C:\Users\Alex\Repo\"), norm_path("c:/users/alex/repo"));
        assert_eq!(norm_path(r"  C:\Users\Alex\Repo \  "), "c:/users/alex/repo");
        assert_eq!(norm_path(r"C:\"), "c:/");
        assert_eq!(norm_path(r"\\?\UNC\Server\Share\Dir\"), "//server/share/dir");
        assert_eq!(norm_path(r"\\?\unc\SERVER\share\dir "), "//server/share/dir");
        assert_eq!(norm_path(""), "");
        assert_eq!(norm_path("/home/jörg/repo/"), "/home/jörg/repo");
    }

    #[test]
    fn append_v2_index_line_creates_and_guards_newline() {
        let dir = std::env::temp_dir().join(format!("vouy-threads-test-{}", now_ms()));
        let idx = dir.join("sessions/v2/index.jsonl");
        std::fs::create_dir_all(idx.parent().unwrap()).unwrap();
        // Write a line without trailing newline
        std::fs::write(&idx, r#"{"op":"put","id":"a"}"#).unwrap();
        append_v2_index_line(&idx, "{\"op\":\"del\",\"id\":\"a\"}\n").unwrap();
        let content = std::fs::read_to_string(&idx).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], r#"{"op":"put","id":"a"}"#);
        assert_eq!(lines[1], r#"{"op":"del","id":"a"}"#);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn internal_filter_only_drops_known_internal_prompts() {
        assert!(is_internal_thread("/Users/a/.vouy/internal/tmp", "anything"));
        assert!(is_internal_thread(r"C:\Users\a\.vouy\internal\tmp", "anything"));
        assert!(is_internal_thread("/repo", "You are Glide, an assistant"));
        assert!(is_internal_thread("/repo", "You are Vouy, an assistant"));
        assert!(is_internal_thread("/repo", "INSTANT summary"));
        assert!(!is_internal_thread("/repo", "You are helping me refactor auth"));
    }

    #[test]
    fn build_groups_worktree_tasks_under_the_original_project() {
        let w = crate::worktrees::Worktree {
            project: "/tmp/wt-home".into(),
            repo: "/tmp/wt-home".into(),
            root: "/tmp/wt-trees/zz9".into(),
            cwd: "/tmp/wt-trees/zz9".into(),
            branch: "vouy/a-zz9".into(),
            base: "main".into(),
            ..Default::default()
        };
        crate::worktrees::register(&w);
        let thread = |id: &str, cwd: &str, updated| Thread { id: id.into(), title: "Fix the parser".into(), workspace: cwd.into(), updated, ..Default::default() };
        let projects = build(vec![thread("main", "/tmp/wt-home", 2_000_000_000_000), thread("side", &w.cwd, 2_000_000_001_000)]);
        crate::worktrees::unregister(&w.root);
        let home = projects.iter().find(|p| p.path == "/tmp/wt-home").expect("project");
        assert_eq!(home.threads.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["side", "main"]);
        assert_eq!(home.threads[0].workspace, w.cwd);
        assert!(!projects.iter().any(|p| p.path == w.cwd));
    }

    #[test]
    fn build_nests_subagent_children_under_parent() {
        let parent = Thread {
            id: "root-1".into(),
            title: "Build dashboard".into(),
            workspace: "/tmp/demo-proj".into(),
            updated: 2_000_000_000_000,
            ..Default::default()
        };
        let child_a = Thread {
            id: "sub-1".into(),
            title: "Audit CSS tokens".into(),
            workspace: "/tmp/demo-proj".into(),
            updated: 2_000_000_001_000,
            parent_id: Some("root-1".into()),
            agent_name: Some("Explorer".into()),
            children: vec![],
        };
        let child_b = Thread {
            id: "sub-2".into(),
            title: "Run unit tests".into(),
            workspace: "/tmp/demo-proj".into(),
            updated: 2_000_000_002_000,
            parent_id: Some("root-1".into()),
            agent_name: Some("Verifier".into()),
            children: vec![],
        };
        let projects = build(vec![parent, child_a, child_b]);
        let proj = projects.iter().find(|p| p.path == "/tmp/demo-proj").expect("project");
        assert_eq!(proj.threads.len(), 1);
        assert_eq!(proj.threads[0].children.len(), 2);
        assert_eq!(proj.threads[0].children[0].id, "sub-2");
        assert_eq!(proj.threads[0].children[1].id, "sub-1");
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn put(id: &str, parent: Option<&str>) -> String {
        serde_json::json!({"op": "put", "id": id, "role": if parent.is_some() { "child" } else { "root" }, "parent": parent, "title": format!("Chat {id}"), "workspace": "/tmp/arch", "updated": 2_000_000_000_000u64}).to_string() + "\n"
    }

    #[test]
    fn archived_chats_are_listed_restored_and_deleted_for_good() {
        let root = std::env::temp_dir().join(format!("vouy-archive-test-{}-{}", std::process::id(), now_ms()));
        for id in ["one", "two", "kid"] {
            std::fs::create_dir_all(root.join(id)).unwrap();
        }
        let idx = root.join("index.jsonl");
        std::fs::write(&idx, put("one", None) + &put("two", None) + &put("kid", Some("one"))).unwrap();
        let shown = |set: &HashSet<String>| -> Vec<String> {
            let (rows, _) = parse_index(&std::fs::read_to_string(&idx).unwrap());
            let mut out: Vec<String> = keep_archived(group(rows.into_values().collect(), &HashSet::new()), set).into_iter().flat_map(|p| p.threads).map(|t| t.id).collect();
            out.sort();
            out
        };
        let set = with_archived(&HashSet::new(), &ids(&["one", "two"]), true);
        assert_eq!(shown(&set), ["one", "two"]);
        let back = with_archived(&set, &ids(&["two"]), false);
        assert_eq!(shown(&back), ["one"]);
        assert!(root.join("two").is_dir());

        erase(&root, &ids(&["one", "kid"])).unwrap();
        assert_eq!(shown(&set), ["two"]);
        assert!(!root.join("one").exists() && !root.join("kid").exists() && root.join("two").is_dir());
        // An engine that was still running writes the chat once more.
        std::fs::write(&idx, std::fs::read_to_string(&idx).unwrap() + &put("one", None)).unwrap();
        assert_eq!(shown(&set), ["two"]);
        // A name that is not an id never reaches the disk.
        erase(&root, &ids(&["../two", ""])).unwrap();
        assert!(root.join("two").is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn prompts_become_short_names() {
        for (raw, name) in [
            ("Implement ONLY posts.ts and export getPosts()", "Implement posts.ts"),
            ("child · Implement ONLY audio.ts, nothing else", "Implement audio.ts"),
            ("You are the reader subagent. Your only task is to read src/cart.ts", "Reader"),
            ("You are the css-audit agent.", "Css audit"),
            ("Your task is to check src/view/cart.ts for bugs. Do not edit.", "Check cart.ts for bugs"),
            ("Edit ONLY game.ts and add a score", "Edit game.ts"),
            ("Audit CSS tokens", "Audit CSS tokens"),
            ("posts.ts", "posts.ts"),
            ("", "Subagent"),
        ] {
            assert_eq!(short_name(raw), name, "{raw}");
        }
        assert!(short_name(&"word ".repeat(80)).chars().count() <= 36);
        assert!(short_name("日本語のとても長いタイトルをここに書いてみるとどうなるのか確かめるためのテキストです").chars().count() <= 36);
    }

    #[test]
    fn subagents_of_one_chat_have_their_own_names() {
        let kid = |agent: &str, title: &str| Thread { title: title.into(), agent_name: Some(agent.into()), ..Default::default() };
        let names = child_names(&[kid("explorer", "Find the parser"), kid("explorer", "Find the tests"), kid("reviewer", "Check it all"), kid("child", "Edit ONLY a.ts"), kid("child", "Edit ONLY a.ts")]);
        assert_eq!(names, ["Find parser", "Find tests", "Reviewer", "Edit a.ts", "Edit a.ts 2"]);
    }
}
