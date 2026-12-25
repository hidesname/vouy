//! Small tools for the agent that answer in one call what would otherwise take
//! many commands. They all sit behind one `app_tools` entry whose description
//! is a short menu, so each one costs a line and not a whole schema.
//!
//! These run without asking, so only harmless ones belong here. Anything that runs
//! a command, sends a message, spends money or controls the computer keeps its own
//! entry, with its approval in `engine::approval`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "toolkit_code.rs"]
mod code;
#[path = "toolkit_design.rs"]
mod design;

pub const GATEWAY: &str = "app_tools";

/// Name, arguments (`*` marks a needed one) and what it does.
const MENU: &[(&str, &str, &str)] = &[
    ("project_info", "path", "stack, scripts with their text, deploy setup, git state and layout; read none of it again"),
    ("folder_size", "path", "biggest items in a folder"),
    ("todo_scan", "path", "TODO, FIXME and HACK notes"),
    ("secret_scan", "path", "leaked keys; run before a deploy or push"),
    ("env_check", "path", "environment names used in code and missing from .env files; never shows values"),
    ("icloud_files", "path, download=true|false", "files that are only in iCloud and make commands hang; can fetch them"),
    ("release_notes", "path, from", "commits since the last tag, grouped"),
    ("port_check", "port*", "what is listening on a port"),
    ("wait_for_url", "url*, seconds", "wait until a server answers; use instead of sleeping or polling"),
    ("site_check", "urls*[]", "status, speed, title, description, share image, headings and alt text of pages"),
    ("link_check", "target*", "broken links on a page (URL) or in a folder of HTML"),
    ("dns_check", "domain*", "A, CNAME, MX, TXT and NS records"),
    ("sitemap", "folder*, base_url*", "write sitemap.xml and robots.txt for a folder of HTML"),
    ("package_info", "names*[], registry=npm|pypi|crates", "latest version, license and size of packages"),
    ("read_document", "path*, max_chars", "text of a docx, xlsx, pptx, pdf or csv"),
    ("csv_info", "path*, column, equals, limit", "columns, ranges, gaps and matching rows of a csv or tsv"),
    ("sqlite_query", "path*, sql", "tables of a SQLite file, or a read-only query"),
    ("text_stats", "path, text", "words, characters, reading time and rough tokens"),
    ("image_info", "path*", "size and format of an image or a folder of images"),
    ("image_convert", "path*, output*, width, height, quality, overwrite", "resize or convert to png, jpg or webp"),
    ("favicon_set", "path*, folder*", "every favicon size, .ico and tags from one square image"),
    ("color_ramp", "color*", "11 even shades of a colour"),
    ("contrast_check", "text*, background*", "WCAG and APCA contrast of two colours"),
    ("notify", "title*, message", "show a desktop notification"),
    ("preview_audit", "url, wait_ms", "screenshots of a page on desktop and phone with overflow, broken images, fonts, headings and console errors"),
    ("font_pair_search", "mood", "distinctive font pairs with CSS"),
    ("motion_preset", "name", "GPU-safe motion snippets; no name lists them"),
    ("generate_icon_svg", "name*, size", "outline SVG icons"),
    ("design_library", "query | id, file", "607 design skills: search, then read one by id. Read one or two before any new UI"),
    ("slop_check", "path", "habits that make a UI look generated, with places and fixes; run before calling UI done"),
    ("design_tokens", "path", "colours, fonts, corners, sizes and DESIGN.md a project already uses"),
    ("error_trace", "text*", "source around each project line in an error or stack trace"),
    ("who_uses", "path*", "files that import a file; check before changing what it exports"),
    ("find_tests", "path*", "tests that cover a file, and how to run them"),
    ("duplicate_code", "path", "copies of 8 lines or more"),
    ("api_routes", "path", "HTTP routes with their files"),
    ("big_files", "path", "longest code files"),
    ("hotspots", "path, file", "files that change most, or together with `file`"),
    ("json_diff", "path*, other*", "what differs between two JSON files"),
    ("folio", "action*=create|update|list|delete, id, title, kind=markdown|mdx|code|html|chart|table|spreadsheet|presentation|diagram|diff|3d|media|terminal, content", "a rich document beside the chat"),
    ("whiteboard", "action*=read|edit|new, path, title, add[], change[], remove[], image", "the user's whiteboard; the open one without path. add {id, kind=box|ellipse|text|note, x, y, w, h, text, color, fill}, arrow {from, to: [x,y] or an item id} or pen {points}; change {id, ...}; remove ids. Use it, not file tools: open boards update live"),
    ("attention", "action*=summary|list_tasks|add_task|update_task|toggle_task|delete_task|list_pages|create_page|update_page|delete_page|list_dbs|create_db|add_row|update_row|delete_row, id, db_id, page_id, parent_id, title, name, status, priority=low|medium|high|urgent, due_date, tags, notes, icon, content_md, pinned, view_mode=table|board, columns[], cells[]", "the user's My Attention tasks, pages and databases"),
];

/// The single tool the model sees. Its menu goes with the instructions, since
/// the engine cuts a tool's description at 1 KB.
pub fn tool() -> Value {
    json!({
        "name": GATEWAY,
        "description": "Run one of the tools listed under App tools in your instructions: its name in tool, its arguments in args. Prefer it to several shell commands.",
        "inputSchema": {"type": "object", "properties": {"tool": {"type": "string"}, "args": {"type": "object"}}, "required": ["tool"]}
    })
}

pub fn menu(cwd: &str) -> String {
    let mut menu = String::from("\n\n# App tools\nRun these with app_tools. * is needed, [] is a list.");
    let mut add = |name: &str, args: &str, does: &str| menu.push_str(&format!("\n{name}({args}): {does}"));
    for (name, args, does) in MENU {
        if *name == "icloud_files" && !cfg!(target_os = "macos") {
            continue;
        }
        add(name, args, does);
    }
    if crate::ios_sim::available() {
        add("ios_simulator", "action*=list|boot|shutdown|screenshot|open_url|install|launch, udid, device, url, app_path, bundle_id", "run and see apps in the iOS Simulator");
    }
    if Path::new(cwd).join(REFERENCES).is_file() {
        add("reference_search", "query*, limit", "design references saved in this project");
    }
    menu
}

const REFERENCES: &str = "design-reference/memorables/meta/all-works-catalog.json";

/// The tool a call really means and its arguments. Models also put the
/// arguments next to `tool`, or send them as text.
pub fn unwrap(name: &str, input: &Value) -> Option<(String, Value)> {
    if name != GATEWAY {
        return None;
    }
    let tool = input["tool"].as_str()?.trim().to_string();
    let args = match &input["args"] {
        Value::Object(o) => Value::Object(o.clone()),
        Value::String(s) => serde_json::from_str(s).ok().filter(Value::is_object).unwrap_or_else(|| json!({})),
        _ => {
            let mut rest = input.as_object()?.clone();
            rest.remove("tool");
            rest.remove("args");
            Value::Object(rest)
        }
    };
    Some((tool, args))
}

/// Whether the menu has it. A call to anything else must not reach a tool that
/// needs its own approval.
pub fn listed(name: &str) -> bool {
    matches!(name, "ios_simulator" | "reference_search") || MENU.iter().any(|m| m.0 == name)
}

pub fn unknown(name: &str) -> String {
    format!("There is no tool '{name}' in app_tools. It has: {}.", MENU.iter().map(|m| m.0).collect::<Vec<_>>().join(", "))
}

pub fn run(name: &str, a: &Value, cwd: &str) -> Result<String, String> {
    let at = |key: &str| a[key].as_str().map(str::trim).filter(|s| !s.is_empty());
    let root = resolve(cwd, at("path").unwrap_or("."));
    let need = |key: &str| at(key).ok_or_else(|| format!("{name} needs `{key}`."));
    match name {
        "project_info" => project_info(&root),
        "folder_size" => folder_size(&root),
        "todo_scan" => todo_scan(&root),
        "secret_scan" => secret_scan(&root),
        "env_check" => env_check(&root),
        "icloud_files" => icloud_files(&root, a["download"] == true),
        "release_notes" => release_notes(&root, at("from")),
        "port_check" => port_check(number(&a["port"]).filter(|p| (1. ..65536.).contains(p)).ok_or("port_check needs `port`.")? as u16),
        "wait_for_url" => wait_for_url(need("url")?, number(&a["seconds"]).unwrap_or(30.).clamp(1., 90.)),
        "site_check" => site_check(&strings(&a["urls"], at("url"))),
        "link_check" => link_check(need("target")?, cwd),
        "dns_check" => dns_check(need("domain")?),
        "sitemap" => sitemap(&resolve(cwd, need("folder")?), need("base_url")?),
        "package_info" => package_info(&strings(&a["names"], at("name")), at("registry").unwrap_or("npm")),
        "read_document" => { need("path")?; read_document(&root, number(&a["max_chars"]).unwrap_or(20_000.).clamp(500., 80_000.) as usize) }
        "csv_info" => { need("path")?; csv_info(&root, at("column"), a["equals"].as_str(), number(&a["limit"]).unwrap_or(5.).clamp(0., 100.) as usize) }
        "sqlite_query" => { need("path")?; sqlite_query(&root, at("sql")) }
        "text_stats" => text_stats(&match a["text"].as_str() { Some(t) => t.to_string(), None => { need("path")?; read_text(&root)? } }),
        "image_info" => { need("path")?; image_info(&root) }
        "image_convert" => { need("path")?; image_convert(&root, &resolve(cwd, need("output")?), a) }
        "favicon_set" => { need("path")?; favicon_set(&root, &resolve(cwd, need("folder")?)) }
        "color_ramp" => color_ramp(need("color")?),
        "contrast_check" => contrast_check(need("text")?, need("background")?),
        "design_library" => design::library(at("query"), at("id"), at("file")),
        "slop_check" => design::slop_check(&root),
        "design_tokens" => design::design_tokens(&root),
        "error_trace" => code::error_trace(need("text")?, cwd),
        "who_uses" => { need("path")?; code::who_uses(&root, cwd) }
        "find_tests" => { need("path")?; code::find_tests(&root, cwd) }
        "duplicate_code" => code::duplicate_code(&root),
        "api_routes" => code::api_routes(&root),
        "big_files" => code::big_files(&root),
        "hotspots" => code::hotspots(&root, at("file")),
        "json_diff" => { need("path")?; code::json_diff(&root, &resolve(cwd, need("other")?)) }
        "notify" => { crate::config::notify(need("title")?, at("message").unwrap_or("")); Ok("Shown.".into()) }
        _ => Err(unknown(name)),
    }
}

// Shared helpers.

fn resolve(cwd: &str, p: &str) -> PathBuf {
    let p = match p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        Some(rest) => dirs::home_dir().unwrap_or_default().join(rest),
        None => PathBuf::from(p),
    };
    if p.is_absolute() { p } else { Path::new(cwd).join(p) }
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.trim().parse().ok())
}

fn strings(list: &Value, one: Option<&str>) -> Vec<String> {
    match list {
        Value::Array(a) => a.iter().filter_map(|v| v.as_str().map(|s| s.trim().to_string())).filter(|s| !s.is_empty()).collect(),
        Value::String(s) => s.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        _ => one.map(str::to_string).into_iter().collect(),
    }
}

fn clip(s: &str, n: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= n { s } else { s.chars().take(n).collect::<String>() + "…" }
}

fn bytes(n: u64) -> String {
    match n {
        0..1_000 => format!("{n} B"),
        1_000..1_000_000 => format!("{:.0} KB", n as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", n as f64 / 1e6),
        _ => format!("{:.2} GB", n as f64 / 1e9),
    }
}

/// A file or folder that is only in iCloud. Opening it waits for a download.
#[cfg(target_os = "macos")]
fn only_in_icloud(m: &std::fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    m.st_flags() & 0x4000_0000 != 0
}
#[cfg(not(target_os = "macos"))]
fn only_in_icloud(_: &std::fs::Metadata) -> bool {
    false
}

const SKIP: &[&str] = &[".git", "node_modules", "target", "dist", "build", "out", ".next", ".nuxt", ".svelte-kit", ".zig-cache", "zig-out", "vendor", ".venv", "venv", "__pycache__", ".turbo", ".cache", ".wrangler", "coverage", "Pods", "DerivedData"];

/// Every file below `root`, nearest first, without following links or opening
/// anything that is only in iCloud. Returns false when it ran out of time.
fn walk(root: &Path, skip: bool, time: Duration, mut f: impl FnMut(&Path, &std::fs::Metadata, bool)) -> bool {
    let started = Instant::now();
    let mut dirs = std::collections::VecDeque::from([root.to_path_buf()]);
    while let Some(dir) = dirs.pop_front() {
        if started.elapsed() > time {
            return false;
        }
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            let cloud = only_in_icloud(&m);
            if m.is_dir() {
                if cloud { f(&e.path(), &m, true) } else if !skip || !SKIP.contains(&e.file_name().to_string_lossy().as_ref()) { dirs.push_back(e.path()) }
            } else if m.is_file() {
                f(&e.path(), &m, cloud);
            }
        }
    }
    true
}

const CODE: &[&str] = &["rs", "zig", "js", "mjs", "cjs", "jsx", "ts", "tsx", "vue", "svelte", "astro", "py", "go", "rb", "php", "java", "kt", "swift", "m", "mm", "c", "h", "cc", "cpp", "cs", "sh", "bash", "zsh", "ps1", "sql", "html", "css", "scss", "json", "toml", "yaml", "yml", "xml", "env", "ini", "conf", "md", "txt", "tf", "gradle", "properties", "plist"];

/// Runs `f` on each line of the text files in a project.
fn lines(root: &Path, mut f: impl FnMut(&str, usize, &str)) -> bool {
    let base = if root.is_file() { root.parent().unwrap_or(root) } else { root };
    let mut one = |p: &Path, m: &std::fs::Metadata, cloud: bool| {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        let ext = p.extension().unwrap_or_default().to_string_lossy();
        if cloud || m.len() > 1_000_000 || !(CODE.contains(&ext.as_ref()) || name.starts_with(".env") || name == "Dockerfile") {
            return;
        }
        let Ok(text) = std::fs::read_to_string(p) else { return };
        let rel = p.strip_prefix(base).unwrap_or(p).to_string_lossy();
        for (i, l) in text.lines().enumerate() {
            if l.len() < 4_000 { f(&rel, i + 1, l) }
        }
    };
    if root.is_file() {
        if let Ok(m) = root.metadata() { one(root, &m, only_in_icloud(&m)) }
        return true;
    }
    walk(root, true, Duration::from_secs(12), one)
}

fn read_text(p: &Path) -> Result<String, String> {
    let m = p.metadata().map_err(|_| format!("{} was not found.", p.display()))?;
    if only_in_icloud(&m) { return Err(format!("{} is only in iCloud. Fetch it with icloud_files first.", p.display())) }
    if m.len() > 30_000_000 { return Err("The file is over 30 MB.".into()) }
    std::fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned()).map_err(|e| e.to_string())
}

fn cmd(program: &str, args: &[&str], cwd: &Path) -> Option<String> {
    let out = crate::engine::silent_cmd(program).args(args).current_dir(cwd).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn web(url: &str) -> Result<&str, String> {
    (url.starts_with("http://") || url.starts_with("https://")).then_some(url).ok_or_else(|| format!("{url} is not an http or https address."))
}

struct Page { status: u16, secs: f64, end: String, kind: String, body: String }

fn get(url: &str, secs: u32, head: bool) -> Result<Page, String> {
    const END: &str = "\u{1}vouy\u{1}";
    let (t, fmt) = (secs.to_string(), format!("{END}%{{http_code}}\n%{{time_total}}\n%{{url_effective}}\n%{{content_type}}"));
    let mut c = crate::engine::silent_cmd("curl");
    c.args(["-q", "-sSL", "--compressed", "--proto", "=http,https", "--proto-redir", "=http,https", "--max-redirs", "8", "--max-time", &t, "--max-filesize", "8000000", "-A", "Mozilla/5.0 (compatible; Vouy)", "-w", &fmt]);
    if head { c.args(["-o", if cfg!(windows) { "NUL" } else { "/dev/null" }, "-r", "0-0"]); }
    let out = c.arg("--").arg(web(url)?).stdin(Stdio::null()).output().map_err(|e| format!("curl: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, tail) = text.rsplit_once(END).unwrap_or(("", ""));
    let mut t = tail.lines();
    let status = t.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    if status == 0 {
        let e = String::from_utf8_lossy(&out.stderr);
        return Err(clip(e.trim().trim_start_matches("curl: "), 160));
    }
    Ok(Page { status, secs: t.next().and_then(|s| s.parse().ok()).unwrap_or(0.), end: t.next().unwrap_or(url).into(), kind: t.next().unwrap_or("").into(), body: body.into() })
}

fn get_json(url: &str) -> Result<Value, String> {
    let p = get(url, 12, false)?;
    if p.status == 404 { return Err("not found".into()) }
    serde_json::from_str(&p.body).map_err(|_| format!("answered {}", p.status))
}

/// `f` for every item, eight at a time, in order.
fn together<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let mut out = Vec::with_capacity(items.len());
    for part in items.chunks(8) {
        std::thread::scope(|s| {
            let jobs: Vec<_> = part.iter().map(|i| s.spawn(|| f(i))).collect();
            out.extend(jobs.into_iter().filter_map(|j| j.join().ok()));
        });
    }
    out
}

// Projects.

/// What to tell the model when a project has files that are only in iCloud: any
/// command that opens one stops without a word until it has downloaded.
/// Never waits for the scan: opening a task would stand still for it. A task
/// gets what the last scan of its folder found, and starts the next one.
pub fn icloud_note(cwd: &str) -> String {
    use std::sync::Mutex;
    static SCANNING: Mutex<Vec<String>> = Mutex::new(Vec::new());
    if !cfg!(target_os = "macos") || cwd.is_empty() { return String::new() }
    let pref = format!("icloud-note:{cwd}");
    let known = crate::db::pref(&pref).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    let mut scanning = SCANNING.lock().unwrap_or_else(|e| e.into_inner());
    if !scanning.iter().any(|c| c == cwd) {
        scanning.push(cwd.to_string());
        let (cwd, before) = (cwd.to_string(), known.clone());
        std::thread::spawn(move || {
            let note = scan_icloud(&cwd);
            if note != before { let _ = crate::db::set_pref(&pref, json!(note)); }
            SCANNING.lock().unwrap_or_else(|e| e.into_inner()).retain(|c| *c != cwd);
        });
    }
    known
}

fn scan_icloud(cwd: &str) -> String {
    // iCloud only ever empties files in these folders.
    let home = dirs::home_dir().unwrap_or_default();
    let synced = ["Desktop", "Documents", "Library/Mobile Documents"].iter().any(|d| Path::new(cwd).starts_with(home.join(d)));
    if !cfg!(target_os = "macos") || !synced { return String::new() }
    let (n, dirs) = cloud_only(Path::new(cwd), Duration::from_millis(1000));
    if n < 20 { return String::new() }
    format!(" {n} files in this folder are only in iCloud, mostly in {}. Any command that opens them hangs with no output. Before you build, install, test or deploy there, run app_tools icloud_files with that path and download=true once, and tell the user that moving the project out of an iCloud folder such as Desktop or Documents fixes it for good.", dirs.join(", "))
}

fn cloud_only(root: &Path, time: Duration) -> (usize, Vec<String>) {
    let (mut n, mut by) = (0, BTreeMap::<String, usize>::new());
    walk(root, false, time, |p, _, cloud| {
        if cloud {
            n += 1;
            let rel = p.strip_prefix(root).unwrap_or(p);
            let dir = rel.parent().map(|d| d.components().take(2).collect::<PathBuf>()).filter(|d| !d.as_os_str().is_empty());
            *by.entry(dir.map_or(".".into(), |d| d.to_string_lossy().into_owned())).or_default() += 1;
        }
    });
    let mut by: Vec<_> = by.into_iter().collect();
    by.sort_by_key(|b| std::cmp::Reverse(b.1));
    (n, by.into_iter().take(3).map(|b| b.0).collect())
}

fn icloud_files(root: &Path, download: bool) -> Result<String, String> {
    if !cfg!(target_os = "macos") { return Ok("Only Macs keep files in iCloud this way.".into()) }
    let (n, dirs) = cloud_only(root, Duration::from_secs(10));
    if n == 0 { return Ok("Every file is on this Mac.".into()) }
    if !download { return Ok(format!("{n} files are only in iCloud, mostly in {}. Call again with download=true to fetch them.", dirs.join(", "))) }
    cmd("brctl", &["download", &root.to_string_lossy()], root).ok_or("macOS did not start the download.")?;
    let started = Instant::now();
    let mut left = n;
    while left > 0 && started.elapsed() < Duration::from_secs(45) {
        std::thread::sleep(Duration::from_secs(3));
        left = cloud_only(root, Duration::from_secs(10)).0;
    }
    Ok(if left == 0 { format!("Fetched {n} files. All of them are on this Mac now.") } else { format!("Fetched {} of {n} files. The rest are still downloading; call again to go on waiting.", n.saturating_sub(left)) })
}

fn project_info(root: &Path) -> Result<String, String> {
    if !root.is_dir() { return Err(format!("{} is not a folder.", root.display())) }
    let mut out = vec![format!("Folder: {}", root.display())];
    let mut parts = vec![root.to_path_buf()];
    let mut layout = vec![];
    for e in std::fs::read_dir(root).map_err(|e| e.to_string())?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let dir = e.file_type().is_ok_and(|t| t.is_dir());
        if name == ".git" || name == ".DS_Store" { continue }
        if dir && !name.starts_with('.') && !SKIP.contains(&name.as_str()) {
            parts.push(e.path());
            if matches!(name.as_str(), "packages" | "apps" | "crates" | "services") {
                parts.extend(std::fs::read_dir(e.path()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).take(12));
            }
        }
        layout.push(if dir { name + "/" } else { name });
    }
    layout.sort();
    let more = layout.len().saturating_sub(60);
    layout.truncate(60);
    out.push(format!("Top level: {}{}", layout.join(" "), if more > 0 { format!(" and {more} more") } else { String::new() }));
    for p in parts.iter().take(40) {
        let rel = p.strip_prefix(root).ok().filter(|r| !r.as_os_str().is_empty()).map_or(".".into(), |r| r.to_string_lossy().into_owned());
        let has = |n: &str| p.join(n).is_file();
        let mut about = vec![];
        if let Some(v) = std::fs::read_to_string(p.join("package.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            let tool = [("bun.lock", "bun"), ("bun.lockb", "bun"), ("pnpm-lock.yaml", "pnpm"), ("yarn.lock", "yarn"), ("package-lock.json", "npm")].iter().find(|l| has(l.0)).map_or("no lock file", |l| l.1);
            about.push(format!("JavaScript, {tool}"));
            let list = |k: &str| v[k].as_object().into_iter().flatten().map(|(k, v)| format!("{k} {}", v.as_str().unwrap_or(""))).collect::<Vec<_>>();
            let mut deps = list("dependencies");
            deps.extend(list("devDependencies"));
            let extra = deps.len().saturating_sub(24);
            deps.truncate(24);
            if !deps.is_empty() { about.push(format!("uses {}{}", deps.join(", "), if extra > 0 { format!(" and {extra} more") } else { String::new() })) }
            if !p.join("node_modules").is_dir() && !root.join("node_modules").is_dir() && !deps.is_empty() { about.push("packages not installed".into()) }
            let scripts: Vec<_> = v["scripts"].as_object().into_iter().flatten().take(16).map(|(k, v)| format!("{k}: {}", clip(v.as_str().unwrap_or(""), 110))).collect();
            if !scripts.is_empty() { about.push(format!("scripts {{ {} }}", scripts.join("; "))) }
        }
        for (file, what) in [("Cargo.toml", "Rust"), ("build.zig", "Zig"), ("go.mod", "Go"), ("pyproject.toml", "Python"), ("requirements.txt", "Python"), ("Gemfile", "Ruby"), ("composer.json", "PHP"), ("pom.xml", "Java"), ("Package.swift", "Swift"), ("pubspec.yaml", "Flutter"), ("deno.json", "Deno"), ("Makefile", "Make"), ("Dockerfile", "Docker")] {
            if has(file) { about.push(what.into()) }
        }
        for (file, what) in [("wrangler.toml", "Cloudflare"), ("wrangler.json", "Cloudflare"), ("wrangler.jsonc", "Cloudflare"), ("vercel.json", "Vercel"), (".vercel/project.json", "Vercel"), ("netlify.toml", "Netlify"), ("fly.toml", "Fly"), ("render.yaml", "Render"), ("firebase.json", "Firebase"), ("railway.json", "Railway")] {
            if has(file) { about.push(format!("deploys to {what} ({file})")) }
        }
        let next: Vec<_> = ["dist", "out", "build"].into_iter().filter(|d| p.join(d).is_dir()).collect();
        if !about.is_empty() {
            if !next.is_empty() { about.push(format!("built into {}", next.join(", "))) }
            about.dedup();
            out.push(format!("[{rel}] {}", about.join(" | ")));
        }
    }
    let flows: Vec<_> = std::fs::read_dir(root.join(".github/workflows")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    if !flows.is_empty() { out.push(format!("GitHub workflows: {}", flows.join(", "))) }
    let guides: Vec<_> = ["AGENTS.md", "CLAUDE.md", "README.md", "CONTRIBUTING.md"].into_iter().filter(|f| root.join(f).is_file()).collect();
    if !guides.is_empty() { out.push(format!("Guides: {}", guides.join(", "))) }
    if let Some(branch) = cmd("git", &["rev-parse", "--abbrev-ref", "HEAD"], root) {
        let changed = cmd("git", &["status", "--porcelain"], root).unwrap_or_default();
        let log = cmd("git", &["log", "-3", "--format=%h %s"], root).unwrap_or_default();
        out.push(format!("Git: {branch}, {} changed files. Last commits: {}", changed.lines().count(), log.lines().map(|l| clip(l, 80)).collect::<Vec<_>>().join("; ")));
    }
    let (n, dirs) = cloud_only(root, Duration::from_secs(3));
    if n > 0 { out.push(format!("Warning: {n} files are only in iCloud (mostly {}). Commands that open them hang; fetch them with icloud_files.", dirs.join(", "))) }
    let mut files = vec![];
    walk(root, true, Duration::from_secs(2), |p, _, _| if files.len() <= 40 && p.file_name().is_some_and(|n| n != ".DS_Store") {
        files.push(p.strip_prefix(root).unwrap_or(p).to_string_lossy().into_owned());
    });
    if files.len() <= 40 { out.push(format!("All files: {}", files.join(" "))) }
    out.extend(run_files(root));
    Ok(out.join("\n"))
}

/// The short scripts a build or deploy runs, in full, so nobody opens them one by one.
fn run_files(root: &Path) -> Vec<String> {
    let mut names = BTreeSet::new();
    if let Some(v) = std::fs::read_to_string(root.join("package.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        for line in v["scripts"].as_object().into_iter().flatten().filter_map(|(_, v)| v.as_str()) {
            names.extend(line.split_whitespace().filter(|w| [".ts", ".js", ".mjs", ".sh", ".py"].iter().any(|x| w.ends_with(x))).map(str::to_string));
        }
    }
    for dir in ["", "scripts"] {
        for e in std::fs::read_dir(root.join(dir)).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n == ".env.example" || (["deploy", "release", "publish", "ship"].iter().any(|k| n.contains(k)) && [".ts", ".js", ".mjs", ".sh", ".py"].iter().any(|x| n.ends_with(x))) {
                names.insert(if dir.is_empty() { n } else { format!("{dir}/{n}") });
            }
        }
    }
    let mut room = 5_000usize;
    let mut out = vec![];
    for n in names {
        let p = root.join(&n);
        let Ok(m) = p.metadata() else { continue };
        if !m.is_file() || only_in_icloud(&m) || m.len() > 1_800 || m.len() as usize > room { continue }
        let Ok(t) = std::fs::read_to_string(&p) else { continue };
        room -= t.len();
        out.push(format!("--- {n}\n{}", t.trim_end()));
    }
    out
}

fn folder_size(root: &Path) -> Result<String, String> {
    if !root.is_dir() { return Err(format!("{} is not a folder.", root.display())) }
    let mut by = BTreeMap::<String, (u64, usize)>::new();
    let (mut all, mut n) = (0, 0);
    let done = walk(root, false, Duration::from_secs(15), |p, m, cloud| {
        if cloud { return }
        let top = p.strip_prefix(root).ok().and_then(|r| r.components().next()).map(|c| c.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
        let e = by.entry(top).or_default();
        (e.0, e.1, all, n) = (e.0 + m.len(), e.1 + 1, all + m.len(), n + 1);
    });
    let mut by: Vec<_> = by.into_iter().collect();
    by.sort_by_key(|b| std::cmp::Reverse(b.1.0));
    let rows: Vec<_> = by.iter().take(20).map(|(k, (s, n))| format!("{:>9}  {k}{}", bytes(*s), if *n > 1 { format!("  ({n} files)") } else { String::new() })).collect();
    Ok(format!("{} in {n} files{}\n{}", bytes(all), if done { "" } else { " so far; the folder is too big to finish" }, rows.join("\n")))
}

fn todo_scan(root: &Path) -> Result<String, String> {
    let (mut hits, mut n) = (vec![], 0);
    lines(root, |f, i, l| {
        if let Some(at) = ["TODO", "FIXME", "HACK", "XXX"].iter().filter_map(|w| l.find(w).filter(|a| {
            let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric() && c != '_');
            edge(l[..*a].chars().next_back()) && edge(l[a + w.len()..].chars().next())
        })).min() {
            n += 1;
            if hits.len() < 60 { hits.push(format!("{f}:{i} {}", clip(&l[at..], 140))) }
        }
    });
    Ok(if n == 0 { "No notes found.".into() } else { format!("{n} notes{}\n{}", if n > hits.len() { ", first 60" } else { "" }, hits.join("\n")) })
}

pub(crate) fn secret_kind(l: &str) -> Option<(&'static str, usize)> {
    const STARTS: &[(&str, usize, &str)] = &[
        ("sk-ant-", 30, "Anthropic key"), ("sk-proj-", 30, "OpenAI key"), ("sk-or-v1-", 40, "OpenRouter key"), ("sk_live_", 20, "Stripe live key"), ("rk_live_", 20, "Stripe live key"),
        ("ghp_", 36, "GitHub token"), ("gho_", 36, "GitHub token"), ("github_pat_", 40, "GitHub token"), ("glpat-", 20, "GitLab token"), ("xoxb-", 30, "Slack token"), ("xoxp-", 30, "Slack token"),
        ("AKIA", 16, "AWS key"), ("AIza", 35, "Google key"), ("npm_", 36, "npm token"), ("hf_", 30, "Hugging Face token"), ("SG.", 50, "SendGrid key"), ("whsec_", 24, "webhook secret"),
    ];
    if l.contains("-----BEGIN") && l.contains("PRIVATE KEY-----") { return Some(("private key", l.find("-----BEGIN")?)) }
    STARTS.iter().find_map(|(start, len, kind)| {
        let at = l.find(start)?;
        if l[..at].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric()) { return None }
        let rest: String = l[at + start.len()..].chars().take_while(|c| c.is_ascii_alphanumeric() || "-_.".contains(*c)).collect();
        // A pattern or a sample repeats itself; a key does not.
        let kinds = rest.chars().collect::<BTreeSet<_>>().len();
        (rest.len() >= *len && kinds >= 10).then_some((*kind, at))
    })
}

fn secret_scan(root: &Path) -> Result<String, String> {
    let mut hits = vec![];
    let done = lines(root, |f, i, l| {
        if let Some((kind, at)) = secret_kind(l) && hits.len() < 80 {
            hits.push((f.to_string(), format!("{f}:{i} {kind} ({}…)", l[at..].chars().take(6).collect::<String>())));
        }
    });
    let base = if root.is_file() { root.parent().unwrap_or(root) } else { root };
    let ignored: BTreeSet<String> = hits.iter().map(|h| h.0.clone()).collect::<BTreeSet<_>>().into_iter().filter(|f| cmd("git", &["check-ignore", "-q", "--", f], base).is_some()).collect();
    let (safe, open): (Vec<_>, Vec<_>) = hits.into_iter().partition(|h| ignored.contains(&h.0));
    let list = |v: Vec<(String, String)>| v.into_iter().map(|h| h.1).collect::<Vec<_>>().join("\n");
    let mut out = if open.is_empty() { "No keys found in files git can see.".to_string() } else { format!("{} possible keys in files that are not ignored by git:\n{}", open.len(), list(open)) };
    if !safe.is_empty() { out += &format!("\nIn ignored files, which is fine:\n{}", list(safe)) }
    if !done { out += "\nThe folder was too big to finish." }
    Ok(out)
}

fn env_names(l: &str) -> Vec<String> {
    let mut out = vec![];
    for (start, end) in [("process.env.", ""), ("import.meta.env.", ""), ("Bun.env.", ""), ("process.env[\"", "\""), ("process.env['", "'"), ("os.environ[\"", "\""), ("os.environ['", "'"), ("os.environ.get(\"", "\""), ("os.environ.get('", "'"), ("os.getenv(\"", "\""), ("os.getenv('", "'"), ("env::var(\"", "\""), ("env::var_os(\"", "\""), ("Getenv(\"", "\""), ("ENV[\"", "\""), ("ENV['", "'")] {
        let mut rest = l;
        while let Some(at) = rest.find(start) {
            rest = &rest[at + start.len()..];
            let name: String = rest.chars().take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_').collect();
            if name.len() > 1 && rest[name.len()..].starts_with(end) { out.push(name) }
        }
    }
    out
}

fn env_check(root: &Path) -> Result<String, String> {
    let mut used = BTreeMap::<String, String>::new();
    lines(root, |f, i, l| if !f.contains(".env") { for n in env_names(l) { used.entry(n).or_insert_with(|| format!("{f}:{i}")); } });
    let mut files = BTreeMap::<String, BTreeSet<String>>::new();
    for e in std::fs::read_dir(root).map_err(|e| e.to_string())?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if (name.starts_with(".env") || name == ".dev.vars") && let Ok(t) = read_text(&e.path()) {
            files.insert(name, t.lines().filter_map(|l| l.trim().trim_start_matches("export ").split_once('=')).map(|(k, _)| k.trim().to_string()).filter(|k| !k.is_empty() && !k.starts_with('#')).collect());
        }
    }
    let usual = ["NODE_ENV", "PATH", "HOME", "CI", "MODE", "DEV", "PROD", "SSR", "BASE_URL", "PORT", "USER", "SHELL", "TMPDIR"];
    let missing: Vec<_> = used.iter().filter(|(k, _)| !usual.contains(&k.as_str()) && !files.values().any(|f| f.contains(*k))).map(|(k, at)| format!("{k} ({at})")).collect();
    let unused: Vec<_> = files.values().flatten().collect::<BTreeSet<_>>().into_iter().filter(|k| !used.contains_key(*k)).cloned().collect();
    let have = files.iter().map(|(f, k)| format!("{f}: {}", k.iter().cloned().collect::<Vec<_>>().join(", "))).collect::<Vec<_>>().join("\n");
    let list = |v: Vec<String>| if v.is_empty() { "none".into() } else { v.join(", ") };
    Ok(format!("{}\nUsed in code but in no file: {}\nIn a file but not seen in code: {}", if have.is_empty() { "No .env files here.".into() } else { have }, list(missing), list(unused)))
}

fn release_notes(root: &Path, from: Option<&str>) -> Result<String, String> {
    if from.is_some_and(|f| f.starts_with('-')) { return Err("`from` must be a tag, branch or commit.".into()) }
    let start = from.map(str::to_string).or_else(|| cmd("git", &["describe", "--tags", "--abbrev=0"], root));
    let range = start.as_ref().map_or("HEAD".into(), |s| format!("{s}..HEAD"));
    let log = cmd("git", &["log", "--no-merges", "-200", "--format=%h%x09%s", &range, "--"], root).ok_or("git could not read the history here.")?;
    let mut groups = BTreeMap::<&str, Vec<String>>::new();
    for l in log.lines() {
        let Some((hash, subject)) = l.split_once('\t') else { continue };
        let low = subject.to_lowercase();
        let g = if low.starts_with("feat") || low.starts_with("add") { "New" } else if low.contains("fix") { "Fixed" } else if ["docs", "chore", "test", "ci", "build", "refactor"].iter().any(|p| low.starts_with(p)) { "Upkeep" } else { "Changed" };
        groups.entry(g).or_default().push(format!("- {} ({hash})", clip(subject, 140)));
    }
    if groups.is_empty() { return Ok(format!("No commits since {}.", start.unwrap_or_else(|| "the start".into()))) }
    let body = ["New", "Changed", "Fixed", "Upkeep"].iter().filter_map(|g| groups.get(g).map(|v| format!("{g}\n{}", v.join("\n")))).collect::<Vec<_>>().join("\n");
    Ok(format!("Since {}:\n{body}", start.unwrap_or_else(|| "the start".into())))
}

// Servers and sites.

fn port_check(port: u16) -> Result<String, String> {
    let open = ["127.0.0.1", "[::1]"].iter().any(|h| format!("{h}:{port}").parse().is_ok_and(|a| std::net::TcpStream::connect_timeout(&a, Duration::from_millis(400)).is_ok()));
    if !open { return Ok(format!("Port {port} is free: nothing answers on this computer.")) }
    let here = Path::new(".");
    let who = if cfg!(windows) {
        cmd("netstat", &["-ano", "-p", "TCP"], here)
            .unwrap_or_default()
            .lines()
            .find(|l| l.contains("LISTENING") && l.split_whitespace().nth(1).is_some_and(|a| a.ends_with(&format!(":{port}"))))
            .and_then(|l| l.split_whitespace().last().map(str::to_string))
            .map(|pid| {
                let name = cmd("tasklist", &["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"], here)
                    .and_then(|t| t.lines().next().and_then(|l| l.split(',').next()).map(|s| s.trim_matches('"').to_string()))
                    .filter(|s| !s.is_empty() && !s.starts_with("INFO:"));
                match name {
                    Some(n) => format!("{n} (process {pid})"),
                    None => format!("process {pid}"),
                }
            })
    } else {
        cmd("lsof", &["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-Fpc"], here)
            .map(|t| {
                let field = |c: char| t.lines().find_map(|l| l.strip_prefix(c)).unwrap_or("?").to_string();
                let pid = field('p');
                let full = cmd("ps", &["-o", "command=", "-p", &pid], here).unwrap_or_default();
                format!("{} (process {pid}): {}", field('c'), clip(&full, 160))
            })
            .or_else(|| {
                cmd("ss", &["-tlnp", &format!("sport = :{port}")], here)
                    .and_then(|t| t.lines().skip(1).find(|l| !l.trim().is_empty()).map(|l| clip(l, 160)))
            })
    };
    Ok(format!("Port {port} is in use by {}.", who.unwrap_or_else(|| "a program this account cannot see".into())))
}

fn wait_for_url(url: &str, secs: f64) -> Result<String, String> {
    web(url)?;
    let started = Instant::now();
    let mut last = String::new();
    while started.elapsed().as_secs_f64() < secs {
        match get(url, 5, false) {
            Ok(p) if p.status < 500 => return Ok(format!("{url} answered {} after {:.1} s.", p.status, started.elapsed().as_secs_f64())),
            Ok(p) => last = format!("answers {}", p.status),
            Err(e) => last = e,
        }
        std::thread::sleep(Duration::from_millis(400));
    }
    Err(format!("{url} was not ready after {secs:.0} s. Last try: {last}. Read the server's log instead of waiting again."))
}

/// Each `<name …>` in a page, as its attributes.
fn tags<'a>(html: &'a str, name: &str) -> Vec<&'a str> {
    let low = html.to_ascii_lowercase();
    let open = format!("<{name}");
    let (mut out, mut at) = (vec![], 0);
    while let Some(i) = low[at..].find(&open) {
        let from = at + i + open.len();
        let Some(end) = low[from..].find('>') else { break };
        if low[from..].starts_with(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/') { out.push(&html[from..from + end]) }
        at = from + end;
    }
    out
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let low = tag.to_ascii_lowercase();
    let mut at = 0;
    while let Some(i) = low[at..].find(name) {
        let from = at + i;
        at = from + name.len();
        if !low[..from].ends_with(|c: char| c.is_ascii_whitespace() || c == '"' || c == '\'') { continue }
        let rest = tag[at..].trim_start();
        let Some(rest) = rest.strip_prefix('=').map(str::trim_start) else { if rest.starts_with('-') { continue } else { return Some(String::new()) } };
        return Some(match rest.chars().next() {
            Some(q @ ('"' | '\'')) => rest[1..].split(q).next().unwrap_or("").to_string(),
            _ => rest.split(|c: char| c.is_ascii_whitespace()).next().unwrap_or("").to_string(),
        });
    }
    None
}

fn meta(html: &str, key: &str) -> Option<String> {
    tags(html, "meta").into_iter().find(|t| [attr(t, "name"), attr(t, "property")].into_iter().flatten().any(|v| v.eq_ignore_ascii_case(key))).and_then(|t| attr(t, "content")).filter(|c| !c.is_empty())
}

fn site_check(urls: &[String]) -> Result<String, String> {
    if urls.is_empty() { return Err("site_check needs `urls`.".into()) }
    Ok(together(&urls[..urls.len().min(24)], |u| match get(u, 15, false) {
        Err(e) => format!("{u}: failed, {e}"),
        Ok(p) => {
            let mut line = format!("{u}: {} in {:.2} s, {}", p.status, p.secs, bytes(p.body.len() as u64));
            if p.end.trim_end_matches('/') != u.trim_end_matches('/') { line += &format!(", went to {}", p.end) }
            if !p.kind.contains("html") { return format!("{line}, {}", p.kind) }
            let h = &p.body;
            let title = h.to_ascii_lowercase().find("<title").and_then(|i| h[i..].split_once('>')).and_then(|t| t.1.split('<').next()).map(|t| clip(t, 90)).filter(|t| !t.is_empty());
            let (h1, img) = (tags(h, "h1").len(), tags(h, "img"));
            let mut bad = vec![];
            if title.is_none() { bad.push("no title".into()) }
            if meta(h, "description").is_none() { bad.push("no description".into()) }
            if meta(h, "og:image").is_none() { bad.push("no share image".into()) }
            if meta(h, "viewport").is_none() { bad.push("no viewport".into()) }
            if h1 != 1 { bad.push(format!("{h1} h1 headings")) }
            if tags(h, "html").first().is_none_or(|t| attr(t, "lang").is_none()) { bad.push("no language".into()) }
            let alt = img.iter().filter(|t| attr(t, "alt").is_none()).count();
            if alt > 0 { bad.push(format!("{alt} of {} images without alt text", img.len())) }
            format!("{line}\n  title: {}\n  {}", title.unwrap_or_else(|| "none".into()), if bad.is_empty() { "no problems".into() } else { format!("to fix: {}", bad.join(", ")) })
        }
    }).join("\n"))
}

fn links(html: &str) -> BTreeSet<String> {
    [("a", "href"), ("link", "href"), ("script", "src"), ("img", "src"), ("source", "src"), ("video", "src"), ("iframe", "src")].iter()
        .flat_map(|(t, a)| tags(html, t).into_iter().filter_map(|t| attr(t, a)).collect::<Vec<_>>())
        .map(|l| l.split('#').next().unwrap_or("").replace("&amp;", "&"))
        .filter(|l| !l.is_empty() && !["mailto:", "tel:", "data:", "javascript:", "blob:"].iter().any(|p| l.starts_with(p)))
        .collect()
}

fn link_check(target: &str, cwd: &str) -> Result<String, String> {
    if target.starts_with("http://") || target.starts_with("https://") {
        let page = get(target, 15, false)?;
        let scheme = page.end.split("://").next().unwrap_or("https").to_string();
        let host = page.end.split("://").nth(1).unwrap_or("").split(['/', '?']).next().unwrap_or("").to_string();
        let origin = format!("{scheme}://{host}");
        let path = page.end[origin.len().min(page.end.len())..].split('?').next().unwrap_or("/");
        let dir = path.rsplit_once('/').map_or("", |d| d.0);
        let all: Vec<String> = links(&page.body).into_iter().map(|l| {
            if l.contains("://") { l } else if let Some(r) = l.strip_prefix("//") { format!("{scheme}://{r}") } else if l.starts_with('/') { format!("{origin}{l}") } else { format!("{origin}{dir}/{}", l.trim_start_matches("./")) }
        }).filter(|l| l.starts_with("http")).collect();
        let some = &all[..all.len().min(80)];
        let bad: Vec<String> = together(some, |l| match get(l, 10, true) { Ok(p) if p.status < 400 || matches!(p.status, 403 | 405 | 416 | 429 | 999) => None, Ok(p) => Some(format!("{} {l}", p.status)), Err(e) => Some(format!("failed {l}: {e}")) }).into_iter().flatten().collect();
        return Ok(format!("Checked {} of {} links. {}", some.len(), all.len(), if bad.is_empty() { "None are broken.".into() } else { format!("{} broken:\n{}", bad.len(), bad.join("\n")) }));
    }
    let root = resolve(cwd, target);
    if !root.is_dir() { return Err(format!("{} is not a folder.", root.display())) }
    let (mut n, mut pages, mut bad) = (0, 0, vec![]);
    walk(&root, false, Duration::from_secs(15), |p, _, cloud| {
        if cloud || !p.extension().is_some_and(|e| e == "html" || e == "htm") || p.components().any(|c| c.as_os_str() == "node_modules") { return }
        let Ok(html) = std::fs::read_to_string(p) else { return };
        pages += 1;
        for l in links(&html).into_iter().filter(|l| !l.contains("://") && !l.starts_with("//")) {
            n += 1;
            let clean = l.split('?').next().unwrap_or("").replace("%20", " ");
            let to = match clean.strip_prefix('/') { Some(r) => root.join(r), None => p.parent().unwrap_or(&root).join(&clean) };
            if !(to.is_file() || to.join("index.html").is_file() || to.with_extension("html").is_file()) {
                bad.push(format!("{} -> {l}", p.strip_prefix(&root).unwrap_or(p).display()));
            }
        }
    });
    let more = bad.len().saturating_sub(80);
    bad.truncate(80);
    Ok(format!("Checked {n} local links on {pages} pages. {}{}", if bad.is_empty() { "None are broken.".into() } else { format!("Broken:\n{}", bad.join("\n")) }, if more > 0 { format!("\nand {more} more") } else { String::new() }))
}

fn dns_check(domain: &str) -> Result<String, String> {
    let d = domain.trim_start_matches("https://").trim_start_matches("http://").split('/').next().unwrap_or("").to_lowercase();
    if d.is_empty() || !d.chars().all(|c| c.is_alphanumeric() || "-_.".contains(c)) { return Err(format!("{domain} is not a domain.")) }
    let rows = together(&["A", "AAAA", "CNAME", "MX", "TXT", "NS"], |t| {
        let v = get_json(&format!("https://dns.google/resolve?name={d}&type={t}"));
        let found = match v { Ok(v) => v["Answer"].as_array().into_iter().flatten().filter_map(|a| a["data"].as_str().map(|s| clip(s, 200))).collect::<Vec<_>>(), Err(e) => vec![format!("lookup failed, {e}")] };
        format!("{t}: {}", if found.is_empty() { "none".into() } else { found.join(" | ") })
    });
    Ok(format!("{d}\n{}", rows.join("\n")))
}

fn sitemap(folder: &Path, base: &str) -> Result<String, String> {
    let base = web(base)?.trim_end_matches('/');
    if !folder.is_dir() { return Err(format!("{} is not a folder.", folder.display())) }
    let mut pages = BTreeSet::new();
    walk(folder, false, Duration::from_secs(15), |p, _, _| {
        let rel = p.strip_prefix(folder).unwrap_or(p).to_string_lossy().replace('\\', "/");
        if let Some(r) = rel.strip_suffix(".html") && !matches!(r.rsplit('/').next(), Some("404" | "500" | "_error")) && !rel.contains("node_modules/") {
            pages.insert(if r == "index" { String::new() } else { r.strip_suffix("/index").map_or(r.to_string(), |r| format!("{r}/")) });
        }
    });
    if pages.is_empty() { return Err("There are no HTML pages in that folder.".into()) }
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace(' ', "%20");
    let xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n{}\n</urlset>\n", pages.iter().map(|p| format!("  <url><loc>{}/{}</loc></url>", esc(base), esc(p))).collect::<Vec<_>>().join("\n"));
    std::fs::write(folder.join("sitemap.xml"), xml).map_err(|e| e.to_string())?;
    let robots = folder.join("robots.txt");
    let kept = robots.exists();
    if !kept { std::fs::write(&robots, format!("User-agent: *\nAllow: /\n\nSitemap: {base}/sitemap.xml\n")).map_err(|e| e.to_string())? }
    Ok(format!("Wrote sitemap.xml with {} pages. {}", pages.len(), if kept { "robots.txt was already there, so I left it." } else { "Wrote robots.txt." }))
}

fn package_info(names: &[String], registry: &str) -> Result<String, String> {
    if names.is_empty() { return Err("package_info needs `names`.".into()) }
    if let Some(bad) = names.iter().find(|n| !n.chars().all(|c| c.is_ascii_alphanumeric() || "-_.@/".contains(c)) || n.contains("..")) { return Err(format!("{bad} is not a package name.")) }
    let s = |v: &Value| v.as_str().unwrap_or("?").to_string();
    Ok(together(&names[..names.len().min(24)], |n| {
        let line = match registry {
            "npm" => get_json(&format!("https://registry.npmjs.org/{}/latest", n.replace('/', "%2f"))).map(|v| {
                let old = v["deprecated"].as_str().map(|d| format!(", DEPRECATED: {}", clip(d, 120))).unwrap_or_default();
                format!("{} | {} | {} unpacked | {} dependencies | {}{old}", s(&v["version"]), s(&v["license"]), bytes(v["dist"]["unpackedSize"].as_u64().unwrap_or(0)), v["dependencies"].as_object().map_or(0, |d| d.len()), clip(v["description"].as_str().unwrap_or(""), 110))
            }),
            "pypi" => get_json(&format!("https://pypi.org/pypi/{n}/json")).map(|v| format!("{} | {} | Python {} | {}", s(&v["info"]["version"]), clip(v["info"]["license_expression"].as_str().or(v["info"]["license"].as_str()).filter(|l| !l.is_empty()).unwrap_or("license not given"), 40), s(&v["info"]["requires_python"]), clip(v["info"]["summary"].as_str().unwrap_or(""), 110))),
            "crates" => get_json(&format!("https://crates.io/api/v1/crates/{n}")).map(|v| format!("{} | {} | {} | {}", s(&v["crate"]["max_stable_version"]), s(&v["versions"][0]["license"]), v["crate"]["updated_at"].as_str().map_or("?", |d| d.get(..10).unwrap_or(d)), clip(v["crate"]["description"].as_str().unwrap_or(""), 110))),
            r => Err(format!("{r} is not npm, pypi or crates")),
        };
        format!("{n}: {}", line.unwrap_or_else(|e| e))
    }).join("\n"))
}

// Documents and data.

fn read_document(p: &Path, max: usize) -> Result<String, String> {
    use crate::office_preview::OfficeDoc::*;
    if p.metadata().is_ok_and(|m| only_in_icloud(&m)) { return Err("That file is only in iCloud. Fetch it with icloud_files first.".into()) }
    let text = match crate::office_preview::load_office_doc(p)? {
        Spreadsheet(d) => d.sheets.iter().map(|s| format!("Sheet {}\n{}", s.name, s.rows.iter().map(|r| r.iter().map(|c| c.value.as_str()).collect::<Vec<_>>().join("\t")).collect::<Vec<_>>().join("\n"))).collect::<Vec<_>>().join("\n\n"),
        WordDoc(d) => d.blocks.iter().map(|b| match b {
            crate::office_preview::DocBlock::Heading(n, t) => format!("{} {t}", "#".repeat(usize::from(*n).clamp(1, 6))),
            crate::office_preview::DocBlock::Paragraph(t) => t.clone(),
            crate::office_preview::DocBlock::Bullet(t) => format!("- {t}"),
            crate::office_preview::DocBlock::Table(r) => r.iter().map(|r| r.join(" | ")).collect::<Vec<_>>().join("\n"),
        }).collect::<Vec<_>>().join("\n"),
        Deck(d) => d.slides.iter().map(|s| format!("Slide {}: {}\n{}", s.index, s.title, s.bullets.join("\n"))).collect::<Vec<_>>().join("\n\n"),
        Pdf(d) => cmd("pdftotext", &["-layout", &p.to_string_lossy(), "-"], Path::new(".")).ok_or_else(|| format!("This PDF{} needs pdftotext (from poppler), which is not installed.", d.page_count.map(|n| format!(" of {n} pages")).unwrap_or_default()))?,
    };
    let n = text.chars().count();
    if text.trim().is_empty() { return Err("The file has no readable text; it may be a scan.".into()) }
    Ok(if n > max { format!("{}\n[first {max} of {n} characters]", text.chars().take(max).collect::<String>()) } else { text })
}

fn csv_info(p: &Path, column: Option<&str>, equals: Option<&str>, limit: usize) -> Result<String, String> {
    let text = read_text(p)?;
    let first = text.lines().next().unwrap_or("");
    let delim = ['\t', ';', ','].into_iter().max_by_key(|d| first.matches(*d).count()).unwrap_or(',');
    let mut rows = crate::office_preview::parse_rfc4180(&text, delim).into_iter();
    let head = rows.next().ok_or("The file is empty.")?;
    let rows: Vec<Vec<String>> = rows.filter(|r| r.iter().any(|c| !c.is_empty())).collect();
    let pick = match column { Some(c) => Some(head.iter().position(|h| h.trim().eq_ignore_ascii_case(c)).ok_or_else(|| format!("There is no column '{c}'. Columns: {}", head.join(", ")))?), None => None };
    let mut out = vec![format!("{} rows, {} columns", rows.len(), head.len())];
    for (i, h) in head.iter().enumerate().take(40) {
        let vals: Vec<&str> = rows.iter().filter_map(|r| r.get(i)).map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
        let nums: Vec<f64> = vals.iter().filter_map(|v| v.replace(',', "").parse().ok()).collect();
        let gaps = rows.len() - vals.len();
        let what = if !vals.is_empty() && nums.len() == vals.len() {
            let (lo, hi) = nums.iter().fold((f64::MAX, f64::MIN), |(a, b), n| (a.min(*n), b.max(*n)));
            format!("number, {lo} to {hi}, mean {:.4}, sum {:.4}", nums.iter().sum::<f64>() / nums.len() as f64, nums.iter().sum::<f64>())
        } else {
            let mut n = BTreeMap::<&str, usize>::new();
            for v in &vals { *n.entry(v).or_default() += 1 }
            let kinds = n.len();
            let mut n: Vec<_> = n.into_iter().collect();
            n.sort_by_key(|v| std::cmp::Reverse(v.1));
            format!("text, {kinds} different, e.g. {}", n.iter().take(4).map(|(v, c)| format!("{} ({c})", clip(v, 30))).collect::<Vec<_>>().join(", "))
        };
        out.push(format!("- {}: {what}{}", h.trim(), if gaps > 0 { format!(", {gaps} empty") } else { String::new() }));
    }
    let shown: Vec<_> = rows.iter().filter(|r| match (pick, equals) { (Some(i), Some(v)) => r.get(i).is_some_and(|c| c.trim().eq_ignore_ascii_case(v.trim())), _ => true }).collect();
    if pick.is_some() && equals.is_some() { out.push(format!("{} rows match", shown.len())) }
    out.push(shown.iter().take(limit).map(|r| clip(&r.join(" | "), 400)).collect::<Vec<_>>().join("\n"));
    Ok(out.join("\n"))
}

fn sqlite_query(p: &Path, sql: Option<&str>) -> Result<String, String> {
    use rusqlite::{Connection, OpenFlags, types::ValueRef};
    if !p.is_file() { return Err(format!("{} was not found.", p.display())) }
    let db = Connection::open_with_flags(p, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(|e| e.to_string())?;
    let _ = db.busy_timeout(Duration::from_secs(3));
    // Read-only does not cover databases a query attaches.
    db.pragma_update(None, "query_only", true).map_err(|e| e.to_string())?;
    let ask = |sql: &str, cap: usize| -> Result<(String, usize), String> {
        let mut st = db.prepare(sql).map_err(|e| e.to_string())?;
        if !st.readonly() || sql.trim_start().get(..6).is_some_and(|w| w.eq_ignore_ascii_case("attach")) { return Err("Only queries that read are allowed.".into()) }
        let names = st.column_names().join(" | ");
        let cols = st.column_count();
        let mut rows = st.query([]).map_err(|e| e.to_string())?;
        let (mut out, mut n) = (vec![names], 0);
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            n += 1;
            if n > cap { break }
            out.push((0..cols).map(|i| match r.get_ref(i) { Ok(ValueRef::Null) => "NULL".into(), Ok(ValueRef::Integer(v)) => v.to_string(), Ok(ValueRef::Real(v)) => v.to_string(), Ok(ValueRef::Text(t)) => clip(&String::from_utf8_lossy(t), 200), Ok(ValueRef::Blob(b)) => format!("[{}]", bytes(b.len() as u64)), Err(e) => e.to_string() }).collect::<Vec<_>>().join(" | "));
        }
        Ok((out.join("\n"), n))
    };
    if let Some(sql) = sql {
        let (text, n) = ask(sql, 100)?;
        return Ok(if n > 100 { format!("{text}\n[first 100 rows]") } else { format!("{text}\n[{n} rows]") });
    }
    let mut st = db.prepare("SELECT name, sql FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name").map_err(|e| e.to_string())?;
    let tables: Vec<(String, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default()))).map_err(|e| e.to_string())?.flatten().collect();
    if tables.is_empty() { return Ok("The database has no tables.".into()) }
    Ok(tables.iter().take(60).map(|(n, sql)| {
        let count: i64 = db.query_row(&format!("SELECT count(*) FROM \"{}\"", n.replace('"', "\"\"")), [], |r| r.get(0)).unwrap_or(-1);
        format!("{n}: {count} rows. {}", clip(sql, 400))
    }).collect::<Vec<_>>().join("\n"))
}

fn text_stats(t: &str) -> Result<String, String> {
    let (words, chars) = (t.split_whitespace().count(), t.chars().count());
    let sentences = t.split(['.', '!', '?']).filter(|s| s.split_whitespace().count() > 1).count().max(1);
    Ok(format!("{words} words, {chars} characters, {} lines, about {sentences} sentences of {:.0} words, {:.1} min to read, roughly {} tokens", t.lines().count(), words as f64 / sentences as f64, words as f64 / 230., chars.div_ceil(4)))
}

// Pictures and colours.

fn picture_line(p: &Path) -> Option<String> {
    let m = p.metadata().ok()?;
    if only_in_icloud(&m) { return Some("only in iCloud".into()) }
    let r = image::ImageReader::open(p).ok()?.with_guessed_format().ok()?;
    let kind = r.format()?;
    let (w, h) = r.into_dimensions().ok()?;
    Some(format!("{w}x{h} {}, {}", format!("{kind:?}").to_lowercase(), bytes(m.len())))
}

fn image_info(p: &Path) -> Result<String, String> {
    if p.is_file() { return picture_line(p).ok_or_else(|| "That is not an image I can read.".into()) }
    if !p.is_dir() { return Err(format!("{} was not found.", p.display())) }
    let mut all = vec![];
    walk(p, true, Duration::from_secs(12), |f, m, _| {
        let ext = f.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp") { all.push((m.len(), f.to_path_buf())) }
    });
    all.sort_by_key(|a| std::cmp::Reverse(a.0));
    let sum: u64 = all.iter().map(|a| a.0).sum();
    let rows: Vec<_> = all.iter().take(60).map(|(_, f)| format!("{}: {}", f.strip_prefix(p).unwrap_or(f).display(), picture_line(f).unwrap_or_else(|| "cannot be read".into()))).collect();
    Ok(format!("{} images, {}{}\n{}", all.len(), bytes(sum), if all.len() > 60 { ", 60 biggest" } else { "" }, rows.join("\n")))
}

fn open_picture(p: &Path) -> Result<image::DynamicImage, String> {
    if !p.is_file() { return Err(format!("{} was not found.", p.display())) }
    image::ImageReader::open(p).and_then(|r| r.with_guessed_format()).map_err(|e| e.to_string())?.decode().map_err(|e| format!("The image cannot be read: {e}"))
}

fn image_convert(p: &Path, to: &Path, a: &Value) -> Result<String, String> {
    if to.exists() && a["overwrite"] != true { return Err(format!("{} already exists. Pass overwrite=true to replace it.", to.display())) }
    let mut img = open_picture(p)?;
    let side = |k: &str| number(&a[k]).map(|n| n.clamp(1., 16_000.) as u32);
    let (w, h) = (side("width"), side("height"));
    let fine = image::imageops::FilterType::Lanczos3;
    img = match (w, h) { (Some(w), Some(h)) => img.resize_to_fill(w, h, fine), (Some(w), None) => img.resize(w, u32::MAX, fine), (None, Some(h)) => img.resize(u32::MAX, h, fine), _ => img };
    if let Some(d) = to.parent() { std::fs::create_dir_all(d).map_err(|e| e.to_string())? }
    let ext = to.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => {
            let f = std::fs::File::create(to).map_err(|e| e.to_string())?;
            let q = number(&a["quality"]).unwrap_or(85.).clamp(1., 100.) as u8;
            img.to_rgb8().write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(f), q)).map_err(|e| e.to_string())?;
        }
        "png" | "webp" => img.to_rgba8().save(to).map_err(|e| e.to_string())?,
        _ => return Err("`output` must end in png, jpg or webp.".into()),
    }
    Ok(format!("Wrote {}: {}", to.display(), picture_line(to).unwrap_or_default()))
}

fn favicon_set(p: &Path, folder: &Path) -> Result<String, String> {
    let img = open_picture(p)?;
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let png = |s: u32| -> Result<Vec<u8>, String> {
        let mut b = std::io::Cursor::new(vec![]);
        img.resize_to_fill(s, s, image::imageops::FilterType::Lanczos3).write_to(&mut b, image::ImageFormat::Png).map_err(|e| e.to_string())?;
        Ok(b.into_inner())
    };
    let ico: Vec<(u32, Vec<u8>)> = [16, 32, 48].into_iter().map(|s| png(s).map(|b| (s, b))).collect::<Result<_, _>>()?;
    let mut file = vec![0, 0, 1, 0, ico.len() as u8, 0];
    let mut at = 6 + 16 * ico.len() as u32;
    for (s, b) in &ico {
        file.extend([*s as u8, *s as u8, 0, 0, 1, 0, 32, 0]);
        file.extend((b.len() as u32).to_le_bytes());
        file.extend(at.to_le_bytes());
        at += b.len() as u32;
    }
    for (_, b) in &ico { file.extend(b) }
    let mut out = vec![("favicon.ico".to_string(), file)];
    for (name, s) in [("favicon-32.png", 32), ("apple-touch-icon.png", 180), ("icon-192.png", 192), ("icon-512.png", 512)] { out.push((name.into(), png(s)?)) }
    if let Some((n, _)) = out.iter().find(|(n, _)| folder.join(n).exists()) { return Err(format!("{n} is already in that folder. Use an empty folder.")) }
    for (n, b) in &out { std::fs::write(folder.join(n), b).map_err(|e| e.to_string())? }
    Ok(format!("Wrote {}.\n<link rel=\"icon\" href=\"/favicon.ico\" sizes=\"any\">\n<link rel=\"icon\" type=\"image/png\" href=\"/favicon-32.png\" sizes=\"32x32\">\n<link rel=\"apple-touch-icon\" href=\"/apple-touch-icon.png\">", out.iter().map(|o| o.0.as_str()).collect::<Vec<_>>().join(", ")))
}

fn rgb(s: &str) -> Result<[f64; 3], String> {
    let h = s.trim().trim_start_matches('#');
    let h = if h.len() == 3 && h.is_ascii() { h.chars().flat_map(|c| [c, c]).collect() } else { h.to_string() };
    if h.len() != 6 || !h.is_ascii() { return Err(format!("{s} is not a colour like #1a2b3c.")) }
    let c = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).map(|v| f64::from(v) / 255.).map_err(|_| format!("{s} is not a colour like #1a2b3c."));
    Ok([c(0)?, c(2)?, c(4)?])
}

fn color_ramp(color: &str) -> Result<String, String> {
    let lin = rgb(color)?.map(|c| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) });
    let [r, g, b] = lin;
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let (ca, cb) = (1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s, 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s);
    let (chroma, hue) = (ca.hypot(cb), cb.atan2(ca));
    let to = |l_: f64, c: f64| -> [f64; 3] {
        let (a, b) = (c * hue.cos(), c * hue.sin());
        let l = (l_ + 0.3963377774 * a + 0.2158037573 * b).powi(3);
        let m = (l_ - 0.1055613458 * a - 0.0638541728 * b).powi(3);
        let s = (l_ - 0.0894841775 * a - 1.2914855480 * b).powi(3);
        [4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s, -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s, -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s]
    };
    let steps = [(50, 0.975, 0.18), (100, 0.945, 0.32), (200, 0.89, 0.55), (300, 0.82, 0.78), (400, 0.73, 0.94), (500, 0.64, 1.), (600, 0.55, 1.), (700, 0.47, 0.92), (800, 0.39, 0.78), (900, 0.32, 0.64), (950, 0.23, 0.48)];
    Ok(steps.map(|(n, l, k)| {
        // Less colour until the shade fits on a normal screen.
        let mut c = chroma * k;
        let mut v = to(l, c);
        while c > 0.001 && v.iter().any(|x| !(-0.0005..=1.0005).contains(x)) { c *= 0.96; v = to(l, c) }
        let hex = v.map(|x| { let x = x.clamp(0., 1.); let x = if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1. / 2.4) - 0.055 }; format!("{:02x}", (x * 255.).round() as u8) }).concat();
        format!("{n}: #{hex}")
    }).join("\n"))
}

fn contrast_check(text: &str, back: &str) -> Result<String, String> {
    let (t, b) = (rgb(text)?, rgb(back)?);
    let lum = |c: [f64; 3]| { let [r, g, b] = c.map(|c| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }); 0.2126 * r + 0.7152 * g + 0.0722 * b };
    let (x, y) = (lum(t), lum(b));
    let ratio = (x.max(y) + 0.05) / (x.min(y) + 0.05);
    // APCA 0.0.98G-4g
    let y = |c: [f64; 3]| { let v = 0.2126729 * c[0].powf(2.4) + 0.7151522 * c[1].powf(2.4) + 0.0721750 * c[2].powf(2.4); if v < 0.022 { v + (0.022 - v).powf(1.414) } else { v } };
    let (ty, by) = (y(t), y(b));
    let lc = if (by - ty).abs() < 0.0005 { 0. } else if by > ty { let c = (by.powf(0.56) - ty.powf(0.57)) * 1.14; if c < 0.1 { 0. } else { (c - 0.027) * 100. } } else { let c = (by.powf(0.65) - ty.powf(0.62)) * 1.14; if c > -0.1 { 0. } else { (c + 0.027) * 100. } };
    let ok = |need: f64| if ratio >= need { "passes" } else { "fails" };
    Ok(format!("WCAG {ratio:.2}:1. Body text (4.5) {}, large text and controls (3) {}, AAA (7) {}. APCA Lc {lc:.0}: {}.", ok(4.5), ok(3.), ok(7.), match lc.abs() { v if v >= 75. => "good for body text", v if v >= 60. => "good for larger text", v if v >= 45. => "headings and controls only", v if v >= 30. => "lines and disabled parts only", _ => "too faint" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vouy-kit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Runs one call for a test harness: `KIT_CALL='{"name":…,"input":…,"cwd":…}'`.
    #[test]
    fn answers_a_harness() {
        let Some(call) = std::env::var("KIT_CALL").ok().and_then(|c| serde_json::from_str::<Value>(&c).ok()) else { return };
        let (name, input) = unwrap(call["name"].as_str().unwrap_or(""), &call["input"]).unwrap_or_default();
        println!("<<<KIT{}KIT>>>", run(&name, &input, call["cwd"].as_str().unwrap_or("/")).unwrap_or_else(|e| e));
    }

    #[test]
    fn calls_reach_the_tool_they_name() {
        let same = Some(("port_check".to_string(), json!({"port": 80})));
        assert_eq!(unwrap(GATEWAY, &json!({"tool": "port_check", "args": {"port": 80}})), same);
        assert_eq!(unwrap(GATEWAY, &json!({"tool": "port_check", "port": 80})), same);
        assert_eq!(unwrap(GATEWAY, &json!({"tool": "port_check", "args": "{\"port\":80}"})), same);
        assert_eq!(unwrap("todo", &json!({"tool": "port_check"})), None);
        for own in ["email_send", "imessage_send", "voice_call", "computer_use", "tides", "media_generate", "crew_delegate", "document_create", "bg_task"] {
            assert!(!listed(own), "{own} needs its own approval");
        }
    }

    #[test]
    fn every_menu_line_has_a_tool_behind_it() {
        let elsewhere = ["preview_audit", "font_pair_search", "motion_preset", "generate_icon_svg", "folio", "whiteboard", "attention", "notify"];
        for (name, ..) in MENU.iter().filter(|m| !elsewhere.contains(&m.0)) {
            let r = run(name, &json!({"path": "/vouy-not-there"}), "/vouy-not-there");
            assert!(!r.as_ref().is_err_and(|e| e.contains("There is no tool")), "{name} is not wired");
        }
        assert!(menu("/").len() < 6_200, "the menu is sent with every request");
    }

    #[test]
    fn reads_a_project() {
        let d = folder("project");
        std::fs::write(d.join("package.json"), r#"{"scripts":{"deploy":"wrangler deploy"},"dependencies":{"hono":"4"}}"#).unwrap();
        std::fs::write(d.join("bun.lock"), "").unwrap();
        std::fs::write(d.join("wrangler.toml"), "").unwrap();
        std::fs::write(d.join(".env"), "SECRET_NAME=hidden-value\nOLD=1\n").unwrap();
        std::fs::write(d.join("a.ts"), "// TODO: tidy\nprocess.env.SECRET_NAME; process.env.NEW_ONE\nconst k = \"ghp_aB3dE5gH7jK9mN1pQ3sT5vW7yZ9bC1dE3fG5\"\n").unwrap();
        let cwd = d.to_str().unwrap();
        let info = run("project_info", &json!({}), cwd).unwrap();
        for part in ["bun", "deploy: wrangler deploy", "Cloudflare", "packages not installed"] { assert!(info.contains(part), "{part} in {info}") }
        std::fs::create_dir_all(d.join("scripts")).unwrap();
        std::fs::write(d.join("scripts/deploy.sh"), "echo going-live\n").unwrap();
        let info = run("project_info", &json!({}), cwd).unwrap();
        assert!(info.contains("--- scripts/deploy.sh\necho going-live") && !info.contains("hidden-value"), "{info}");
        let env = run("env_check", &json!({}), cwd).unwrap();
        assert!(env.contains("NEW_ONE (a.ts:2)") && env.contains("code: OLD") && !env.contains("hidden-value"), "{env}");
        assert!(run("todo_scan", &json!({}), cwd).unwrap().contains("a.ts:1 TODO: tidy"));
        let found = run("secret_scan", &json!({}), cwd).unwrap();
        assert!(found.contains("a.ts:3 GitHub token") && !found.contains("aB3dE5"), "{found}");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn reads_pages_and_links() {
        let d = folder("site");
        std::fs::create_dir_all(d.join("about")).unwrap();
        std::fs::write(d.join("index.html"), "<html lang=en><a href='/about'>a</a><a href=\"/gone\">b</a><img data-src=\"x\" src=/logo.png><a href='mailto:a@b.c'>m</a>").unwrap();
        std::fs::write(d.join("about/index.html"), "<a href='../index.html#top'>home</a>").unwrap();
        let cwd = d.to_str().unwrap();
        let r = run("link_check", &json!({"target": "."}), cwd).unwrap();
        assert!(r.contains("index.html -> /gone") && r.contains("/logo.png") && !r.contains("/about\n") && !r.contains("mailto") && !r.contains("#top"), "{r}");
        run("sitemap", &json!({"folder": ".", "base_url": "https://example.com/"}), cwd).unwrap();
        let x = std::fs::read_to_string(d.join("sitemap.xml")).unwrap();
        assert!(x.contains("<loc>https://example.com/</loc>") && x.contains("<loc>https://example.com/about/</loc>"), "{x}");
        assert_eq!(attr(" data-src=\"x\" src=/logo.png", "src").as_deref(), Some("/logo.png"));
        assert!(run("site_check", &json!({"urls": ["file:///etc/passwd"]}), cwd).unwrap().contains("not an http"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn reads_data_without_changing_it() {
        let d = folder("data");
        let cwd = d.to_str().unwrap();
        std::fs::write(d.join("a.csv"), "name,n\nAda,2\nBo,4\nAda,\n").unwrap();
        let r = run("csv_info", &json!({"path": "a.csv", "column": "name", "equals": "ada"}), cwd).unwrap();
        assert!(r.contains("3 rows") && r.contains("2 to 4, mean 3.0000") && r.contains("2 rows match") && r.contains("1 empty"), "{r}");
        let db = rusqlite::Connection::open(d.join("a.db")).unwrap();
        db.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (7)").unwrap();
        assert!(run("sqlite_query", &json!({"path": "a.db"}), cwd).unwrap().contains("t: 1 rows"));
        assert!(run("sqlite_query", &json!({"path": "a.db", "sql": "select x from t"}), cwd).unwrap().contains("7"));
        for bad in ["DELETE FROM t", "DROP TABLE t", "ATTACH 'b.db' AS b"] { assert!(run("sqlite_query", &json!({"path": "a.db", "sql": bad}), cwd).is_err(), "{bad}") }
        assert_eq!(db.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert!(!d.join("b.db").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn makes_pictures_and_colours() {
        let d = folder("pictures");
        let cwd = d.to_str().unwrap();
        image::RgbaImage::from_pixel(64, 32, image::Rgba([200, 30, 30, 255])).save(d.join("a.png")).unwrap();
        assert!(run("image_convert", &json!({"path": "a.png", "output": "b.jpg", "width": 32}), cwd).unwrap().contains("32x16 jpeg"));
        assert!(run("image_convert", &json!({"path": "a.png", "output": "b.jpg"}), cwd).is_err());
        run("favicon_set", &json!({"path": "a.png", "folder": "icons"}), cwd).unwrap();
        assert!(std::fs::read(d.join("icons/favicon.ico")).unwrap().starts_with(&[0, 0, 1, 0, 3, 0, 16, 16]));
        assert!(run("contrast_check", &json!({"text": "#000", "background": "#fff"}), cwd).unwrap().contains("21.00:1") );
        assert!(run("contrast_check", &json!({"text": "#000", "background": "#fff"}), cwd).unwrap().contains("Lc 106"));
        assert_eq!(run("color_ramp", &json!({"color": "#3b82f6"}), cwd).unwrap().lines().count(), 11);
        assert!(run("color_ramp", &json!({"color": "blé"}), cwd).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }
}
