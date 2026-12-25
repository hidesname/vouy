//! Tools that answer a question about a codebase in one call.
use super::{clip, cmd, lines, read_text, resolve};
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

fn some(list: Vec<String>, most: usize, none: &str) -> String {
    if list.is_empty() { return none.into() }
    let more = if list.len() > most { format!("\nand {} more", list.len() - most) } else { String::new() };
    format!("{}{more}", list.into_iter().take(most).collect::<Vec<_>>().join("\n"))
}

fn real(root: &Path) -> Result<(), String> {
    root.exists().then_some(()).ok_or_else(|| format!("{} was not found.", root.display()))
}

/// The code each line of an error or stack trace points at.
pub fn error_trace(text: &str, cwd: &str) -> Result<String, String> {
    let at = Regex::new(r#"File "([^"]+)", line (\d+)|((?:[A-Za-z]:)?[\w./\\@+\-\[\]]+\.[A-Za-z]{1,6})(?::|\()(\d+)"#).unwrap();
    let root = Path::new(cwd);
    let mut seen = BTreeSet::new();
    let mut out = vec![];
    for c in at.captures_iter(text) {
        let (Some(file), Some(line)) = (c.get(1).or(c.get(3)), c.get(2).or(c.get(4)).and_then(|n| n.as_str().parse::<usize>().ok())) else { continue };
        let path = resolve(cwd, file.as_str().trim_start_matches("file://"));
        let inside = path.canonicalize().ok().zip(root.canonicalize().ok()).is_some_and(|(p, r)| p.starts_with(r));
        if !inside || path.components().any(|p| p.as_os_str() == "node_modules") || !path.is_file() || !seen.insert((path.clone(), line)) { continue }
        let Ok(source) = read_text(&path) else { continue };
        let from = line.saturating_sub(4);
        let frame: Vec<String> = source.lines().enumerate().skip(from).take(7).map(|(i, l)| format!("{}{:>5} {}", if i + 1 == line { '>' } else { ' ' }, i + 1, l.chars().take(160).collect::<String>())).collect();
        out.push(format!("{}:{line}\n{}", path.strip_prefix(root).unwrap_or(&path).display(), frame.join("\n")));
        if out.len() == 8 { break }
    }
    if out.is_empty() { return Ok("No line of it points into this project.".into()) }
    Ok(out.join("\n\n"))
}

fn stem(path: &Path) -> String {
    let own = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
    // index.ts, mod.rs and __init__.py go by the name of their folder.
    if matches!(own.as_str(), "index" | "mod" | "__init__") { path.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().to_string()).unwrap_or(own) } else { own }
}

/// Files that import a file.
pub fn who_uses(path: &Path, cwd: &str) -> Result<String, String> {
    real(path)?;
    let name = stem(path);
    let find = Regex::new(&format!(r"\b(import|require|from|use|mod|include|export)\b.*\b{}\b", regex::escape(&name))).unwrap();
    let mut out = vec![];
    lines(Path::new(cwd), |file, n, line| if !path.ends_with(file) && find.is_match(line) { out.push(format!("{file}:{n} {}", clip(line, 110))) });
    Ok(some(out, 40, &format!("Nothing imports {name}.")))
}

fn is_test(file: &str) -> bool {
    let f = file.to_lowercase().replace('\\', "/");
    let name = f.rsplit('/').next().unwrap_or_default();
    name.contains(".test.") || name.contains(".spec.") || name.contains("_test.") || name.contains("_tests.") || name.starts_with("test_") || f.contains("/tests/") || f.starts_with("tests/") || f.contains("__tests__/")
}

/// The tests that cover a file, and how this project runs tests.
pub fn find_tests(path: &Path, cwd: &str) -> Result<String, String> {
    real(path)?;
    let name = stem(path);
    let word = Regex::new(&format!(r"\b{}\b", regex::escape(&name))).unwrap();
    let (mut hits, mut inside) = (BTreeMap::<String, usize>::new(), false);
    lines(Path::new(cwd), |file, _, line| {
        if is_test(file) { if file.contains(&name) || word.is_match(line) { *hits.entry(file.into()).or_default() += 1 } }
        else if path.ends_with(file) { inside |= line.contains("#[test]") || line.starts_with("test \"") }
    });
    let mut list: Vec<_> = hits.into_iter().collect();
    list.sort_by_key(|(f, n)| (!f.contains(&name), std::cmp::Reverse(*n)));
    let mut out: Vec<String> = list.into_iter().map(|(f, _)| f).collect();
    if inside { out.insert(0, "tests inside the file itself".into()) }
    let has = |f: &str| Path::new(cwd).join(f).is_file();
    let script = std::fs::read_to_string(Path::new(cwd).join("package.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["scripts"]["test"].as_str().map(str::to_string));
    let run = if let Some(s) = script { format!("test script: {s}") } else if has("Cargo.toml") { "cargo test <name>".into() } else if has("go.mod") { "go test ./...".into() } else if has("build.zig") { "zig build test".into() } else if has("pyproject.toml") || has("pytest.ini") { "pytest <file>".into() } else { String::new() };
    Ok(format!("{}{}", some(out, 20, &format!("No test mentions {name}.")), if run.is_empty() { run } else { format!("\n{run}") }))
}

/// The same lines in two places.
pub fn duplicate_code(root: &Path) -> Result<String, String> {
    real(root)?;
    const RUN: usize = 8;
    let mut files: BTreeMap<String, Vec<(usize, u64)>> = BTreeMap::new();
    let mut total = 0;
    lines(root, |file, n, line| {
        let line = line.trim();
        if total > 600_000 || line.len() < 4 || matches!(file.rsplit('.').next(), Some("json" | "md" | "txt" | "yaml" | "yml" | "xml" | "toml")) || file.contains(".min.") { return }
        if ["import ", "use ", "//", "#include", "from "].iter().any(|s| line.starts_with(s)) { return }
        total += 1;
        let hash = line.bytes().filter(|b| !b.is_ascii_whitespace()).fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3));
        files.entry(file.into()).or_default().push((n, hash));
    });
    let files: Vec<_> = files.into_iter().collect();
    let mut first: HashMap<Vec<u64>, (usize, usize)> = HashMap::new();
    let mut found = vec![];
    for (f, (name, code)) in files.iter().enumerate() {
        let mut i = 0;
        while i + RUN <= code.len() {
            let key: Vec<u64> = code[i..i + RUN].iter().map(|l| l.1).collect();
            // The same line over and over is a table and not a copy.
            if key.iter().collect::<BTreeSet<_>>().len() < RUN / 2 { i += 1; continue }
            match first.get(&key) {
                Some(&(g, j)) if g != f || j + RUN <= i => {
                    let other = &files[g].1;
                    let mut n = RUN;
                    while i + n < code.len() && j + n < other.len() && code[i + n].1 == other[j + n].1 && (g != f || j + n < i) { n += 1 }
                    found.push((n, format!("{n} lines: {}:{} and {name}:{}", files[g].0, other[j].0, code[i].0)));
                    i += n;
                }
                _ => { first.entry(key).or_insert((f, i)); i += 1 }
            }
        }
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    Ok(some(found.into_iter().map(|f| f.1).collect(), 20, "No copy of 8 lines or more."))
}

/// Addresses a project answers on.
pub fn api_routes(root: &Path) -> Result<String, String> {
    real(root)?;
    let call = Regex::new(r#"\b(?:app|router|api|server|routes?|r|fastify|\w*Router)\.(get|post|put|patch|delete|all)\(\s*["'`](/[^"'`]*)"#).unwrap();
    let mark = Regex::new(r#"@\w+\.(get|post|put|patch|delete|route)\(\s*["']([^"']+)"#).unwrap();
    let axum = Regex::new(r#"\.route\(\s*"([^"]+)"\s*,\s*(\w+)"#).unwrap();
    let next = Regex::new(r"export\s+(?:async\s+)?(?:function|const)\s+(GET|POST|PUT|PATCH|DELETE)\b").unwrap();
    let mut out = BTreeSet::new();
    lines(root, |file, n, line| {
        if is_test(file) { return }
        for c in call.captures_iter(line).chain(mark.captures_iter(line)) { out.insert(format!("{} {}  {file}:{n}", c[1].to_uppercase(), &c[2])); }
        for c in axum.captures_iter(line) { out.insert(format!("{} {}  {file}:{n}", c[2].to_uppercase(), &c[1])); }
        let slashed = format!("/{}", file.replace('\\', "/"));
        if let Some((_, at)) = slashed.split_once("/app/").filter(|_| slashed.contains("/route.")) && let Some(c) = next.captures(line) {
            let at: Vec<&str> = at.split('/').filter(|p| !p.starts_with('(') && !p.starts_with("route.")).collect();
            out.insert(format!("{} /{}  {file}:{n}", &c[1], at.join("/")));
        }
    });
    Ok(some(out.into_iter().collect(), 80, "No routes found."))
}

/// The longest code files, which are the ones worth splitting.
pub fn big_files(root: &Path) -> Result<String, String> {
    real(root)?;
    let mut count = BTreeMap::<String, usize>::new();
    lines(root, |file, n, _| if !matches!(file.rsplit('.').next(), Some("json" | "md" | "txt" | "lock" | "xml")) { count.insert(file.into(), n); });
    let mut all: Vec<_> = count.into_iter().collect();
    all.sort_by_key(|f| std::cmp::Reverse(f.1));
    Ok(some(all.into_iter().take(20).map(|(f, n)| format!("{n} lines {f}")).collect(), 20, "No code here."))
}

/// Files that change most, and what changes along with one of them.
pub fn hotspots(root: &Path, file: Option<&str>) -> Result<String, String> {
    let git = |args: &[&str]| cmd("git", args, root);
    let log = git(&["log", "--since=6 months ago", "-n", "1500", "--no-merges", "--name-only", "--format=%x01"]).ok_or("This folder has no git history.")?;
    let mut count = BTreeMap::<&str, usize>::new();
    let mut commits = 0;
    for commit in log.split('\u{1}') {
        let names: Vec<&str> = commit.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        // A commit that touches everything says nothing about what goes together.
        if names.is_empty() || names.len() > 60 || file.is_some_and(|f| !names.iter().any(|n| n.ends_with(f))) { continue }
        commits += 1;
        for n in names.into_iter().filter(|n| file.is_none_or(|f| !n.ends_with(f))) { *count.entry(n).or_default() += 1 }
    }
    let mut all: Vec<_> = count.into_iter().collect();
    all.sort_by_key(|f| std::cmp::Reverse(f.1));
    let head = file.map_or(format!("{commits} commits in 6 months, files by how often they changed"), |f| format!("{commits} commits changed {f}, along with"));
    Ok(format!("{head}\n{}", some(all.into_iter().take(20).map(|(f, n)| format!("{n} {f}")).collect(), 20, "nothing")))
}

/// What differs between two JSON files.
pub fn json_diff(a: &Path, b: &Path) -> Result<String, String> {
    let read = |p: &PathBuf| serde_json::from_str::<Value>(&read_text(p)?).map_err(|e| format!("{}: {e}", p.display()));
    fn compare(at: &str, a: &Value, b: &Value, out: &mut Vec<String>) {
        match (a, b) {
            (Value::Object(x), Value::Object(y)) => for k in x.keys().chain(y.keys().filter(|k| !x.contains_key(*k))) {
                let at = if at.is_empty() { k.clone() } else { format!("{at}.{k}") };
                match (x.get(k), y.get(k)) {
                    (Some(a), Some(b)) => compare(&at, a, b, out),
                    (Some(a), None) => out.push(format!("- {at}: {}", clip(&a.to_string(), 90))),
                    (None, Some(b)) => out.push(format!("+ {at}: {}", clip(&b.to_string(), 90))),
                    _ => {}
                }
            },
            (Value::Array(x), Value::Array(y)) => {
                for (i, (a, b)) in x.iter().zip(y).enumerate() { compare(&format!("{at}[{i}]"), a, b, out) }
                if x.len() != y.len() { out.push(format!("~ {at}: {} items, then {}", x.len(), y.len())) }
            }
            _ if a != b => out.push(format!("~ {at}: {}, then {}", clip(&a.to_string(), 60), clip(&b.to_string(), 60))),
            _ => {}
        }
    }
    let mut out = vec![];
    compare("", &read(&a.to_path_buf())?, &read(&b.to_path_buf())?, &mut out);
    Ok(some(out, 80, "They are the same."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_questions_about_code() {
        let d = std::env::temp_dir().join(format!("vouy-code-kit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src/app/api/(v1)/boats")).unwrap();
        let block: String = (0..10).map(|i| format!("  const boat{i} = load({i});\n")).collect();
        std::fs::write(d.join("src/price.ts"), format!("export function price() {{\n{block}}}\n")).unwrap();
        std::fs::write(d.join("src/cart.ts"), format!("import {{ price }} from './price'\napp.get('/cart', show)\n{block}")).unwrap();
        std::fs::write(d.join("src/price.test.ts"), "import { price } from './price'\n").unwrap();
        std::fs::write(d.join("src/app/api/(v1)/boats/route.ts"), "export async function POST() {}\n").unwrap();
        std::fs::write(d.join("package.json"), r#"{"scripts":{"test":"bun test"}}"#).unwrap();
        std::fs::write(d.join("a.json"), r#"{"a":1,"b":[1,2],"c":{"d":1}}"#).unwrap();
        std::fs::write(d.join("b.json"), r#"{"a":2,"b":[1],"c":{"e":1}}"#).unwrap();
        let cwd = d.to_str().unwrap();
        let trace = error_trace("TypeError: x\n    at price (src/price.ts:3:9)\n  at node (node:internal:1)\n File \"/etc/passwd\", line 1", cwd).unwrap();
        assert!(trace.contains(">    3   const boat1") && !trace.contains("root"), "{trace}");
        let uses = who_uses(&d.join("src/price.ts"), cwd).unwrap();
        assert!(uses.contains("cart.ts:1") && !uses.contains("src/price.ts:"), "{uses}");
        let tests = find_tests(&d.join("src/price.ts"), cwd).unwrap();
        assert!(tests.contains("price.test.ts") && tests.contains("bun test"), "{tests}");
        let twice = duplicate_code(&d).unwrap();
        assert!(twice.starts_with("10 lines:"), "{twice}");
        let routes = api_routes(&d).unwrap();
        assert!(routes.contains("GET /cart") && routes.contains("POST /api/boats"), "{routes}");
        assert!(big_files(&d).unwrap().contains("price.ts"));
        let diff = json_diff(&d.join("a.json"), &d.join("b.json")).unwrap();
        for part in ["~ a: 1, then 2", "~ b: 2 items, then 1", "- c.d: 1", "+ c.e: 1"] { assert!(diff.contains(part), "{diff}") }
        assert!(who_uses(&d.join("nope.ts"), cwd).is_err() && hotspots(&d, None).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }
}
