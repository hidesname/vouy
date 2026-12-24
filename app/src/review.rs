//! What changed in a project: reads it from git, groups it into a tree and
//! folds long diffs. Nothing here draws, so all of it can be tested.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

/// More changed files than anyone reviews by hand, and still quick to list.
const FILE_LIMIT: usize = 5000;
/// Lines kept around a change when a diff opens.
const CONTEXT: usize = 3;
/// Lines one click on a gap brings back on each side.
pub const STEP: usize = 20;
const DIFF_BYTES: u64 = 1_500_000;
const DIFF_LINES: usize = 20_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, PartialOrd, Ord)]
pub enum Kind {
    Added,
    Changed,
    Deleted,
    Renamed,
    Conflict,
}

#[derive(Clone, PartialEq, Debug)]
pub struct FileChange {
    /// From the project folder, with `/` between the parts.
    pub path: String,
    pub old: Option<String>,
    pub kind: Kind,
    pub untracked: bool,
    pub adds: usize,
    pub dels: usize,
    pub binary: bool,
    /// Taken out of git with `git rm --cached`, but still on disk.
    pub kept: bool,
    /// When a picture small enough for a thumbnail was last written.
    pub thumb: Option<std::time::SystemTime>,
}

impl FileChange {
    /// Pictures, videos and other files without lines to compare.
    pub fn plain(&self) -> bool {
        self.binary || is_picture(&self.path) || crate::media_viewer::kind_of(Path::new(&self.path)).is_some()
    }
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Commit {
    pub hash: String,
    pub title: String,
    pub at: u64,
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Repo {
    pub git: bool,
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub remote: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub files: Vec<FileChange>,
    /// Changed files past the limit.
    pub more: usize,
    pub commits: Vec<Commit>,
}

fn git(cwd: &str) -> Command {
    let mut c = crate::engine::silent_cmd("git");
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX"] {
        c.env_remove(var);
    }
    c.env("GIT_TERMINAL_PROMPT", "0").env("GIT_EDITOR", "true").stdin(std::process::Stdio::null());
    c.args(["--literal-pathspecs", "-c", "core.quotepath=false", "-C", cwd]);
    c
}

fn read(cwd: &str, args: &[&str]) -> Option<String> {
    let o = git(cwd).arg("--no-optional-locks").args(args).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Runs git with a list of paths on stdin, which has no length limit.
fn with_paths(cwd: &str, args: &[&str], paths: &[&str]) -> Result<String, String> {
    let mut c = git(cwd);
    c.args(args);
    feed(c, paths)
}

fn feed(mut c: Command, paths: &[&str]) -> Result<String, String> {
    use std::io::Write;
    c.args(["--pathspec-from-file=-", "--pathspec-file-nul"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    let text = paths.join("\0");
    if let Some(mut pipe) = child.stdin.take() {
        pipe.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    }
    outcome(child.wait_with_output())
}

fn outcome(out: std::io::Result<std::process::Output>) -> Result<String, String> {
    let out = out.map_err(|e| e.to_string())?;
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() {
        return Ok(stdout.into_owned());
    }
    let lines: Vec<&str> = stderr.lines().chain(stdout.lines()).map(str::trim).filter(|l| !l.is_empty()).collect();
    let Some(at) = lines.iter().position(|l| l.starts_with("fatal:") || l.starts_with("error:") || l.starts_with("! ")).or((!lines.is_empty()).then_some(0)) else { return Err("git failed".into()) };
    // The line that names the problem first, then all git and its hooks said.
    let mut text = lines[at].trim_start_matches("fatal: ").trim_start_matches("error: ").to_string();
    for (_, l) in lines.iter().enumerate().filter(|(i, _)| *i != at).take(40) {
        text.push('\n');
        text.extend(l.chars().take(300));
    }
    Err(text)
}

/// What the working files are compared with: the last commit, or nothing at all
/// in a repository without one.
fn base(cwd: &str) -> String {
    if read(cwd, &["rev-parse", "-q", "--verify", "HEAD"]).is_some() {
        return "HEAD".into();
    }
    read(cwd, &["hash-object", "-t", "tree", "--stdin"]).map(|t| t.trim().to_string()).unwrap_or_else(|| "HEAD".into())
}

/// Whether the start of a file holds a zero byte, which is how git tells too.
fn holds_zero(path: &Path) -> bool {
    use std::io::Read;
    let mut head = vec![];
    std::fs::File::open(path).is_ok_and(|f| f.take(8000).read_to_end(&mut head).is_ok()) && head.contains(&0)
}

/// Reads `git status --porcelain=v2 -z --branch`. Paths outside `prefix` are dropped.
fn parse_status(text: &str, prefix: &str) -> Repo {
    let mut repo = Repo { git: true, ..Default::default() };
    let mut parts = text.split('\0');
    let here = |p: &str| p.strip_prefix(prefix).map(str::to_string);
    let mut gone: HashSet<String> = HashSet::new();
    while let Some(line) = parts.next() {
        let Some((tag, rest)) = line.split_once(' ') else { continue };
        let mut file = None;
        match tag {
            "#" => match rest.split_once(' ') {
                Some(("branch.head", b)) => repo.branch = Some(b.to_string()),
                Some(("branch.upstream", b)) => repo.upstream = Some(b.to_string()),
                Some(("branch.ab", ab)) => {
                    let mut n = ab.split(' ').map(|n| n.trim_start_matches(['+', '-']).parse().unwrap_or(0));
                    repo.ahead = n.next().unwrap_or(0);
                    repo.behind = n.next().unwrap_or(0);
                }
                _ => {}
            },
            "1" => {
                let f: Vec<&str> = rest.splitn(8, ' ').collect();
                if let [xy, .., path] = f[..] && f.len() == 8 {
                    let kind = if xy.contains('D') { Kind::Deleted } else if xy.starts_with('A') || xy.ends_with('A') { Kind::Added } else { Kind::Changed };
                    file = here(path).map(|p| (p, None, kind, false));
                    if xy == "D." {
                        gone.extend(here(path));
                    }
                }
            }
            "2" => {
                let from = parts.next().unwrap_or_default();
                let f: Vec<&str> = rest.splitn(9, ' ').collect();
                if let [.., score, path] = f[..] && f.len() == 9 {
                    // A copy leaves the file it came from alone.
                    file = here(path).map(|p| if score.starts_with('C') { (p, None, Kind::Added, false) } else { (p, here(from), Kind::Renamed, false) });
                }
            }
            "u" => {
                let f: Vec<&str> = rest.splitn(10, ' ').collect();
                if let [.., path] = f[..] && f.len() == 10 {
                    file = here(path).map(|p| (p, None, Kind::Conflict, false));
                }
            }
            // Taken out of git on purpose, so it is not new.
            "?" => file = here(rest).filter(|p| !gone.contains(p)).map(|p| (p.trim_end_matches('/').to_string(), None, Kind::Added, true)),
            _ => {}
        }
        if let Some((path, old, kind, untracked)) = file {
            if repo.files.len() < FILE_LIMIT {
                repo.files.push(FileChange { path, old, kind, untracked, adds: 0, dels: 0, binary: false, kept: false, thumb: None });
            } else {
                repo.more += 1;
            }
        }
    }
    repo
}

/// Reads `git diff --numstat -z`: lines added and removed, `None` for a binary file.
fn parse_numstat(text: &str) -> HashMap<String, Option<(usize, usize)>> {
    let mut out = HashMap::new();
    let mut parts = text.split('\0');
    while let Some(line) = parts.next() {
        let mut f = line.splitn(3, '\t');
        let (Some(a), Some(d), Some(path)) = (f.next(), f.next(), f.next()) else { continue };
        // A renamed file has its two names in the next two parts.
        let path = if path.is_empty() { parts.nth(1).unwrap_or_default() } else { path };
        out.insert(path.to_string(), a.trim().parse().ok().zip(d.parse().ok()));
    }
    out
}

pub fn load(cwd: &str) -> Repo {
    let Some(prefix) = (!cwd.trim().is_empty()).then(|| read(cwd, &["rev-parse", "--show-prefix"])).flatten() else { return Repo::default() };
    let Some(status) = read(cwd, &["status", "--porcelain=v2", "-z", "--branch", "--untracked-files=all", "--", "."]) else { return Repo { git: true, ..Default::default() } };
    let mut repo = parse_status(&status, prefix.trim_end_matches(['\n', '\r']));
    let counts = read(cwd, &["diff", &base(cwd), "--numstat", "-z", "-M", "--relative"]).map(|t| parse_numstat(&t)).unwrap_or_default();
    let mut budget = 400;
    for f in &mut repo.files {
        let full = Path::new(cwd).join(&f.path);
        f.kept = f.kind == Kind::Deleted && full.symlink_metadata().is_ok();
        if f.kind != Kind::Deleted && drawable(&f.path) {
            f.thumb = full.metadata().ok().filter(|m| m.is_file() && m.len() < 12_000_000).and_then(|m| m.modified().ok());
        }
        match counts.get(&f.path) {
            Some(Some((a, d))) => (f.adds, f.dels) = (*a, *d),
            Some(None) => f.binary = true,
            None if f.untracked => {
                let Ok(meta) = full.symlink_metadata() else { continue };
                // A repository inside this one is listed as one folder.
                f.binary = meta.is_dir() || meta.is_file() && holds_zero(&full);
                if budget > 0 && !f.binary && meta.is_file() && meta.len() < 512_000 && let Ok(bytes) = std::fs::read(&full) {
                    budget -= 1;
                    f.adds = String::from_utf8_lossy(&bytes).lines().count();
                }
            }
            None => {}
        }
    }
    let remotes = read(cwd, &["remote"]).unwrap_or_default();
    repo.remote = remotes.lines().find(|r| *r == "origin").or(remotes.lines().next()).map(str::to_string);
    if repo.upstream.is_none() {
        // Without an upstream, everything on no remote yet is waiting.
        repo.ahead = read(cwd, &["rev-list", "--count", "HEAD", "--not", "--remotes"]).and_then(|n| n.trim().parse().ok()).unwrap_or(0);
    }
    repo.commits = read(cwd, &["log", "-n", "6", "--pretty=format:%h%x09%ct%x09%s"])
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut f = l.splitn(3, '\t');
            Some(Commit { hash: f.next()?.into(), at: f.next()?.parse::<u64>().ok()? * 1000, title: f.next()?.into() })
        })
        .collect();
    repo
}

/// The paths git has to touch for these files. A rename has two.
fn paths_of(files: &[FileChange]) -> Vec<&str> {
    files.iter().flat_map(|f| std::iter::once(f.path.as_str()).chain(f.old.as_deref())).collect()
}

/// Commits these files as they are on disk. Others stay as they were, staged or not.
pub fn commit(cwd: &str, files: &[FileChange], message: &str) -> Result<String, String> {
    let paths = paths_of(files);
    if paths.is_empty() {
        return Err(crate::i18n::tr("Choose a file to commit."));
    }
    // A file kept on disk stays out of git. One that is gone from the index as
    // well has nothing left to add, and git would refuse the whole list for it.
    let kept: HashSet<&str> = files.iter().filter(|f| f.kept).map(|f| f.path.as_str()).collect();
    let on_disk = |p: &str| Path::new(cwd).join(p).symlink_metadata().is_ok();
    let known: HashSet<String> = if paths.iter().all(|p| on_disk(p)) { HashSet::new() } else { read(cwd, &["ls-files", "-z"]).unwrap_or_default().split('\0').map(str::to_string).collect() };
    let add: Vec<&str> = paths.iter().copied().filter(|p| !kept.contains(p) && (on_disk(p) || known.contains(*p))).collect();
    if !add.is_empty() {
        with_paths(cwd, &["add", "-A"], &add)?;
    }
    // Git refuses to commit a part of a merge, so a merge is finished whole.
    let merging = read(cwd, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).is_some();
    let others = if merging { vec![] } else { staged_besides(cwd, &paths)? };
    if others.is_empty() {
        outcome(git(cwd).args(["commit", "-m", message]).output())?;
    } else {
        commit_without(cwd, &others, message)?;
    }
    Ok(read(cwd, &["rev-parse", "--short", "HEAD"]).unwrap_or_default().trim().to_string())
}

/// What is staged anywhere in the repository and not in `paths`, from its root.
fn staged_besides(cwd: &str, paths: &[&str]) -> Result<Vec<String>, String> {
    let prefix = read(cwd, &["rev-parse", "--show-prefix"]).unwrap_or_default();
    let prefix = prefix.trim_end_matches(['\n', '\r']);
    let ours: HashSet<String> = paths.iter().map(|p| format!("{prefix}{p}")).collect();
    let staged = outcome(git(cwd).args(["diff", "--cached", "--name-only", "--no-renames", "--no-relative", "-z"]).output())?;
    Ok(staged.split('\0').filter(|p| !p.is_empty() && !ours.contains(*p)).map(str::to_string).collect())
}

/// Commits what is staged except `others`, which stay staged. They are taken
/// out of a copy of the index, so the real one is never changed.
fn commit_without(cwd: &str, others: &[String], message: &str) -> Result<(), String> {
    struct Copy(PathBuf);
    impl Drop for Copy {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let line = |args: &[&str]| outcome(git(cwd).args(args).output()).map(|t| t.trim_end_matches(['\n', '\r']).to_string());
    let top = line(&["rev-parse", "--show-toplevel"])?;
    let index = Path::new(cwd).join(line(&["rev-parse", "--git-path", "index"])?);
    let index = std::path::absolute(index).map_err(|e| e.to_string())?;
    let copy = Copy(index.with_file_name(format!("index.vouy-{}", std::process::id())));
    std::fs::copy(&index, &copy.0).map_err(|e| e.to_string())?;
    let mut reset = git(&top);
    reset.env("GIT_INDEX_FILE", &copy.0).args(["reset", "-q"]);
    feed(reset, &others.iter().map(String::as_str).collect::<Vec<_>>())?;
    outcome(git(cwd).env("GIT_INDEX_FILE", &copy.0).args(["commit", "-m", message]).output()).map(|_| ())
}

/// Names of files that usually hold keys or passwords.
fn private(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let sample = ["example", "sample", "template", "dist"].iter().any(|e| name.ends_with(e));
    let env = name == ".env" || name.starts_with(".env.") || name.ends_with(".env") || name == ".envrc" || name == ".dev.vars";
    let stores = [".pem", ".key", ".p12", ".pfx", ".p8", ".jks", ".keystore", ".ppk"].iter().any(|e| name.ends_with(e));
    let known = matches!(name.as_str(), "id_rsa" | "id_ed25519" | "id_ecdsa" | "id_dsa" | ".npmrc" | ".pypirc" | ".netrc" | ".pgpass" | ".htpasswd" | "credentials" | "service-account.json");
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    let data = matches!(ext, "json" | "yaml" | "yml" | "toml" | "txt" | "ini" | "xml" | "") && (name.contains("secret") || name.contains("credential"));
    !sample && (env || stores || known || data)
}

/// The files of a commit that look like they hold a key or a password, by name
/// or by a line that would be new in the history.
pub fn secrets(cwd: &str, files: &[FileChange]) -> Vec<String> {
    let bad = |l: &str| crate::toolkit::secret_kind(l).is_some();
    // One diff for all files: a commit can have thousands.
    let text = read(cwd, &["diff", &base(cwd), "-U0", "-M", "--no-color", "--no-ext-diff", "--no-textconv", "--relative", "--src-prefix=a/", "--dst-prefix=b/"]).unwrap_or_default();
    let mut hits: HashSet<&str> = HashSet::new();
    let (mut path, mut head) = ("", true);
    for l in text.lines() {
        if l.starts_with("diff --git ") {
            (path, head) = ("", true);
        } else if head && l.starts_with("+++ b/") {
            path = l[6..].trim_end_matches('\t');
        } else if l.starts_with("@@") {
            head = false;
        } else if !head && l.starts_with('+') && bad(l) {
            hits.insert(path);
        }
    }
    let whole = |f: &FileChange| {
        let full = Path::new(cwd).join(&f.path);
        full.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() < 20_000_000) && std::fs::read(&full).is_ok_and(|b| String::from_utf8_lossy(&b).lines().any(bad))
    };
    // Git writes a name with a quote or a line break in it in its own way.
    let odd = |p: &str| p.contains(['"', '\\']) || p.contains(char::is_control);
    let holds = |f: &FileChange| if f.untracked { !f.binary && whole(f) } else { hits.contains(f.path.as_str()) || odd(&f.path) && whole(f) };
    files.iter().filter(|f| f.kind != Kind::Deleted && (private(&f.path) || holds(f))).map(|f| f.path.clone()).collect()
}

pub fn push(cwd: &str, repo: &Repo) -> Result<(), String> {
    let mut c = git(cwd);
    c.arg("push");
    if repo.upstream.is_none() {
        c.args(["-u", repo.remote.as_deref().ok_or("This project has no remote.")?, "HEAD"]);
    }
    outcome(c.output()).map(|_| ())
}

/// Puts files back as they were at the last commit. What was on disk is first
/// copied to `keep`, because git cannot bring it back.
pub fn undo(cwd: &str, files: &[FileChange], keep: &Path) -> Result<(), String> {
    let root = Path::new(cwd);
    for f in files {
        let from = root.join(&f.path);
        // A link or a nested repository has no content to keep a copy of.
        if from.symlink_metadata().is_ok_and(|m| !m.is_file()) {
            return Err(crate::tf!("{file} is not a regular file, so it cannot be undone here.", file = f.path));
        }
        if from.symlink_metadata().is_ok_and(|m| m.is_file()) {
            let to = keep.join(&f.path);
            std::fs::create_dir_all(to.parent().unwrap_or(keep)).and_then(|_| std::fs::copy(&from, &to)).map_err(|e| e.to_string())?;
        }
    }
    let known: HashSet<String> = read(cwd, &["ls-tree", "-r", "-z", "--name-only", "HEAD"]).unwrap_or_default().split('\0').map(str::to_string).collect();
    let (back, new): (Vec<&str>, Vec<&str>) = paths_of(files).into_iter().partition(|p| known.contains(*p));
    if !back.is_empty() {
        with_paths(cwd, &["restore", "--source=HEAD", "--staged", "--worktree"], &back)?;
    }
    if !new.is_empty() {
        with_paths(cwd, &["reset", "-q"], &new)?;
        for p in new {
            let full = root.join(p);
            if full.symlink_metadata().is_ok() {
                std::fs::remove_file(&full).map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}

/// The changes as text for a model to name. Files that may hold keys are left out.
pub fn describe(cwd: &str, files: &[FileChange]) -> String {
    let mut out = String::new();
    for f in files.iter().take(200) {
        out.push_str(&format!("{:?} {} +{} -{}\n", f.kind, f.path, f.adds, f.dels));
    }
    if files.len() > 200 {
        out.push_str(&format!("and {} more files\n", files.len() - 200));
    }
    // Lock files are long and say nothing about why.
    let skip = |p: &str| {
        let name = p.rsplit('/').next().unwrap_or(p).to_ascii_lowercase();
        private(p) || name.starts_with(".env") || name.contains("secret") || name.contains("credential") || name.contains("lock.") || name.ends_with(".lock")
    };
    for f in files.iter().filter(|f| !f.plain() && f.kind != Kind::Deleted && !skip(&f.path)).take(24) {
        let text: String = raw_diff(cwd, f, 2).into_iter().filter(|l| l.0 != ' ').take(60).map(|(k, _, _, l)| format!("{k}{}\n", l.chars().take(200).collect::<String>())).collect();
        if crate::memory::contains_secret(&text) {
            continue;
        }
        out.push_str(&format!("\n{}\n{text}", f.path));
        if out.len() > 12_000 {
            break;
        }
    }
    out
}

/// A line of a diff: '+', '-', ' ' or '@', then its old and new number.
pub type Raw = (char, u32, u32, String);

pub fn parse_unified(text: &str) -> Vec<Raw> {
    let mut out = vec![];
    let (mut old, mut new) = (0u32, 0u32);
    let mut started = false;
    for l in text.lines() {
        if l.starts_with("@@") {
            let start = |sign: char| l.split(' ').find_map(|p| p.strip_prefix(sign)).and_then(|p| p.split(',').next()?.parse().ok()).unwrap_or(1);
            (old, new) = (start('-'), start('+'));
            // The first hunk of a whole file says nothing.
            if started || old > 1 || new > 1 {
                out.push(('@', old, new, l.splitn(3, "@@").nth(2).unwrap_or_default().trim().to_string()));
            }
            started = true;
        } else if !started {
            continue;
        } else if let Some(r) = l.strip_prefix('+') {
            out.push(('+', 0, new, r.to_string()));
            new += 1;
        } else if let Some(r) = l.strip_prefix('-') {
            out.push(('-', old, 0, r.to_string()));
            old += 1;
        } else if let Some(r) = l.strip_prefix(' ') {
            out.push((' ', old, new, r.to_string()));
            old += 1;
            new += 1;
        }
    }
    out
}

/// A model's answer as a commit message: no fences or quotes, a title and at
/// most a few lines below it.
pub fn message_of(answer: &str) -> String {
    let mut lines: Vec<&str> = answer.lines().map(str::trim_end).filter(|l| !l.trim_start().starts_with("```")).skip_while(|l| l.trim().is_empty()).take(9).collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let Some((title, rest)) = lines.split_first() else { return String::new() };
    let title = title.trim().trim_matches(['"', '`', '*']).trim_end_matches('.');
    let rest = rest.join("\n");
    let rest = rest.trim();
    if rest.is_empty() { title.to_string() } else { format!("{title}\n\n{rest}") }
}

fn raw_diff(cwd: &str, f: &FileChange, context: usize) -> Vec<Raw> {
    let full = Path::new(cwd).join(&f.path);
    if f.untracked {
        let small = full.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() <= DIFF_BYTES);
        let Some(bytes) = small.then(|| std::fs::read(&full).ok()).flatten().filter(|b| !b.iter().take(8000).any(|b| *b == 0)) else { return vec![] };
        return String::from_utf8_lossy(&bytes).lines().take(DIFF_LINES).enumerate().map(|(i, l)| ('+', 0, i as u32 + 1, l.to_string())).collect();
    }
    let around = format!("-U{context}");
    let mut paths = vec!["--"];
    paths.extend(f.old.as_deref());
    paths.push(&f.path);
    let run = |head: &[&str]| read(cwd, &[head, &[around.as_str(), "-M", "--no-color", "--no-ext-diff", "--no-textconv", "--relative"], &paths].concat()).filter(|t| !t.is_empty());
    let text = run(&["diff", &base(cwd)]).or_else(|| run(&["diff", "--cached"])).unwrap_or_default();
    let mut rows = parse_unified(&text);
    rows.truncate(DIFF_LINES);
    rows
}

/// The whole file with its changes, so any hidden line can be shown later. A
/// very large file comes in pieces instead.
pub fn diff(cwd: &str, f: &FileChange) -> Vec<Raw> {
    let size = std::fs::metadata(Path::new(cwd).join(&f.path)).map(|m| m.len()).unwrap_or(0);
    raw_diff(cwd, f, if size > DIFF_BYTES { CONTEXT } else { 1_000_000 })
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shown {
    Line(usize),
    /// Hidden lines: the first one, and how many.
    Gap(usize, usize),
}

/// Hides unchanged lines away from any change. `open` holds how many lines were
/// brought back at both ends of the gap that starts at a line.
pub fn fold(kinds: &[char], open: &HashMap<usize, usize>) -> Vec<Shown> {
    let mut out = Vec::with_capacity(kinds.len().min(4096));
    let mut i = 0;
    while i < kinds.len() {
        if kinds[i] != ' ' {
            out.push(Shown::Line(i));
            i += 1;
            continue;
        }
        let end = kinds[i..].iter().position(|k| *k != ' ').map_or(kinds.len(), |n| i + n);
        let head = if i == 0 { 0 } else { CONTEXT };
        let tail = if end == kinds.len() { 0 } else { CONTEXT };
        let key = i;
        let more = open.get(&key).copied().unwrap_or(0);
        let from = (i + head + more).min(end);
        let to = end.saturating_sub(tail + more).max(from);
        // A gap of a line or two takes as much room as the lines.
        if to - from <= 2 {
            out.extend((i..end).map(Shown::Line));
        } else {
            out.extend((i..from).map(Shown::Line));
            out.push(Shown::Gap(from, to - from));
            out.extend((to..end).map(Shown::Line));
        }
        i = end;
    }
    out
}

/// The run of unchanged lines a gap belongs to, which is its key in `fold`.
pub fn gap_key(kinds: &[char], line: usize) -> usize {
    kinds[..line].iter().rposition(|k| *k != ' ').map_or(0, |i| i + 1)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Side {
    Pair(Option<usize>, Option<usize>),
    Gap(usize, usize),
}

/// Puts removed lines at the left of the added ones that replace them.
pub fn pairs(kinds: &[char], shown: &[Shown]) -> Vec<Side> {
    let mut out = vec![];
    let (mut left, mut right): (Vec<usize>, Vec<usize>) = (vec![], vec![]);
    let flush = |left: &mut Vec<usize>, right: &mut Vec<usize>, out: &mut Vec<Side>| {
        for i in 0..left.len().max(right.len()) {
            out.push(Side::Pair(left.get(i).copied(), right.get(i).copied()));
        }
        left.clear();
        right.clear();
    };
    for s in shown {
        match *s {
            Shown::Line(i) if kinds[i] == '-' => {
                if !right.is_empty() {
                    flush(&mut left, &mut right, &mut out);
                }
                left.push(i);
            }
            Shown::Line(i) if kinds[i] == '+' => right.push(i),
            Shown::Line(i) => {
                flush(&mut left, &mut right, &mut out);
                out.push(Side::Pair(Some(i), Some(i)));
            }
            Shown::Gap(a, n) => {
                flush(&mut left, &mut right, &mut out);
                out.push(Side::Gap(a, n));
            }
        }
    }
    flush(&mut left, &mut right, &mut out);
    out
}

#[derive(Clone, PartialEq, Debug)]
pub enum Node {
    Folder { path: String, name: String, depth: usize, files: Vec<usize>, open: bool },
    /// Many files of one sort that changed the same way.
    Group { key: String, kind: Kind, pictures: bool, depth: usize, files: Vec<usize>, open: bool },
    File { file: usize, depth: usize },
}

#[derive(Default)]
struct Dir {
    dirs: BTreeMap<String, Dir>,
    files: Vec<usize>,
}

impl Dir {
    fn all(&self, out: &mut Vec<usize>) {
        for d in self.dirs.values() {
            d.all(out);
        }
        out.extend(&self.files);
    }
}

pub fn is_picture(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "icns" | "svg" | "avif" | "heic" | "tif" | "tiff")
}

/// Pictures the app can draw, for a thumbnail and the viewer.
pub fn drawable(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg" | "tif" | "tiff")
}

/// Files as a tree. Folders and groups stay shut until they are in `opened`
/// (or `expand_all` is set, such as during search). A folder that only holds a
/// folder shares its line.
pub fn tree(files: &[FileChange], shown: &[usize], expand_all: bool, opened: &HashSet<String>) -> Vec<Node> {
    let mut root = Dir::default();
    for &i in shown {
        let mut at = &mut root;
        let mut parts: Vec<&str> = files[i].path.split('/').collect();
        parts.pop();
        for p in parts {
            at = at.dirs.entry(p.to_string()).or_default();
        }
        at.files.push(i);
    }
    let mut out = vec![];
    walk(&root, "", 0, files, expand_all, opened, &mut out);
    out
}

fn walk(dir: &Dir, path: &str, depth: usize, files: &[FileChange], expand_all: bool, opened: &HashSet<String>, out: &mut Vec<Node>) {
    for (name, sub) in &dir.dirs {
        let mut name = name.clone();
        let mut at = sub;
        while let (true, Some((n, d))) = (at.files.is_empty() && at.dirs.len() == 1, at.dirs.iter().next()) {
            name = format!("{name}/{n}");
            at = d;
        }
        let full = if path.is_empty() { name.clone() } else { format!("{path}/{name}") };
        let mut inside = vec![];
        at.all(&mut inside);
        let open = expand_all || opened.contains(&full);
        out.push(Node::Folder { path: full.clone(), name, depth, files: inside, open });
        if open {
            walk(at, &full, depth + 1, files, expand_all, opened, out);
        }
    }
    let mut sorts: BTreeMap<(Kind, bool), Vec<usize>> = BTreeMap::new();
    for &i in &dir.files {
        sorts.entry((files[i].kind, is_picture(&files[i].path))).or_default().push(i);
    }
    let big = |k: &(Kind, bool), n: usize| k.1 && n >= 5 || k.0 == Kind::Deleted && n >= 8;
    for &i in &dir.files {
        let sort = (files[i].kind, is_picture(&files[i].path));
        if !big(&sort, sorts[&sort].len()) {
            out.push(Node::File { file: i, depth });
        }
    }
    for (sort, list) in &sorts {
        if big(sort, list.len()) {
            let key = format!("{path}|{:?}|{}", sort.0, sort.1);
            let open = opened.contains(&key);
            out.push(Node::Group { key, kind: sort.0, pictures: sort.1, depth, files: list.clone(), open });
            if open {
                out.extend(list.iter().map(|&file| Node::File { file, depth: depth + 1 }));
            }
        }
    }
}

/// Where a copy of undone work goes.
pub fn undone_dir() -> PathBuf {
    crate::config::dir().join("undone").join(crate::threads::now_ms().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, kind: Kind) -> FileChange {
        FileChange { path: path.into(), old: None, kind, untracked: false, adds: 1, dels: 1, binary: false, kept: false, thumb: None }
    }

    #[test]
    fn eighty_deleted_pictures_are_one_line() {
        let mut files: Vec<FileChange> = (0..80).map(|i| file(&format!("app/assets/companion/busy{i}.png"), Kind::Deleted)).collect();
        files.push(file("app/assets/companion/readme.md", Kind::Changed));
        files.push(file("CHANGELOG.md", Kind::Changed));
        let all: Vec<usize> = (0..files.len()).collect();
        let rows = tree(&files, &all, true, &HashSet::new());
        assert_eq!(rows.len(), 4);
        assert!(matches!(&rows[0], Node::Folder { name, depth: 0, files, open: true, .. } if name == "app/assets/companion" && files.len() == 81));
        assert_eq!(rows[1], Node::File { file: 80, depth: 1 });
        let Node::Group { key, pictures: true, kind: Kind::Deleted, files: list, open: false, .. } = &rows[2] else { panic!("{:?}", rows[2]) };
        assert_eq!(list.len(), 80);
        assert_eq!(rows[3], Node::File { file: 81, depth: 0 });
        assert_eq!(tree(&files, &all, true, &HashSet::from([key.clone()])).len(), 84);
        // Closed by default when expand_all is false.
        assert_eq!(tree(&files, &all, false, &HashSet::new()).len(), 2);
        assert!(tree(&files, &[], false, &HashSet::new()).is_empty());
    }

    #[test]
    fn folders_split_where_they_branch() {
        let files = [file("a/b/one.rs", Kind::Changed), file("a/c/two.rs", Kind::Added), file("a/c/d/three.rs", Kind::Added)];
        let names: Vec<String> = tree(&files, &[0, 1, 2], true, &HashSet::new())
            .into_iter()
            .map(|n| match n {
                Node::Folder { name, depth, .. } => format!("{depth}{name}"),
                Node::File { file, depth } => format!("{depth}{}", files[file].path.rsplit('/').next().unwrap()),
                Node::Group { .. } => "group".into(),
            })
            .collect();
        assert_eq!(names, ["0a", "1b", "2one.rs", "1c", "2d", "3three.rs", "2two.rs"]);
    }

    #[test]
    fn a_thousand_files_group_quickly() {
        let files: Vec<FileChange> = (0..5000).map(|i| file(&format!("src/m{}/f{i}.rs", i % 70), Kind::Changed)).collect();
        let all: Vec<usize> = (0..files.len()).collect();
        let at = std::time::Instant::now();
        assert_eq!(tree(&files, &all, true, &HashSet::new()).len(), 5071);
        assert!(at.elapsed().as_millis() < 500);
    }

    #[test]
    fn long_unchanged_parts_fold_and_open() {
        let kinds: Vec<char> = std::iter::repeat_n(' ', 100).chain(['-', '+']).chain(std::iter::repeat_n(' ', 100)).collect();
        let shown = fold(&kinds, &HashMap::new());
        assert_eq!(shown.first(), Some(&Shown::Gap(0, 97)));
        assert_eq!(shown.last(), Some(&Shown::Gap(105, 97)));
        assert_eq!(shown.len(), 2 + 3 + 3 + 2);
        assert_eq!(gap_key(&kinds, 105), 102);
        let more = fold(&kinds, &HashMap::from([(102, STEP)]));
        assert_eq!(more.iter().filter(|s| matches!(s, Shown::Line(_))).count(), 8 + 2 * STEP);
        assert_eq!(fold(&kinds, &HashMap::from([(0, 500), (102, 500)])).len(), kinds.len());
        assert_eq!(fold(&[' ', '+', ' '], &HashMap::new()).len(), 3);
    }

    #[test]
    fn removed_and_added_lines_stand_side_by_side() {
        let kinds = [' ', '-', '-', '+', ' ', '+'];
        let shown: Vec<Shown> = (0..6).map(Shown::Line).collect();
        assert_eq!(pairs(&kinds, &shown), [Side::Pair(Some(0), Some(0)), Side::Pair(Some(1), Some(3)), Side::Pair(Some(2), None), Side::Pair(Some(4), Some(4)), Side::Pair(None, Some(5))]);
    }

    #[test]
    fn status_and_counts_are_read() {
        let text = "# branch.oid 1\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\x001 .M N... 100644 100644 100644 a a app/a b.rs\x001 D. N... 100644 000000 000000 a a app/gone.png\x002 R. N... 100644 100644 100644 a a R100 app/new.rs\0app/old.rs\0u UU N... 1 1 1 1 a a a app/both.rs\0? app/fresh.txt\0? other/x\0";
        let r = parse_status(text, "app/");
        assert_eq!((r.branch.as_deref(), r.upstream.as_deref(), r.ahead, r.behind), (Some("main"), Some("origin/main"), 2, 1));
        assert_eq!(r.files.iter().map(|f| (f.path.as_str(), f.kind)).collect::<Vec<_>>(), [("a b.rs", Kind::Changed), ("gone.png", Kind::Deleted), ("new.rs", Kind::Renamed), ("both.rs", Kind::Conflict), ("fresh.txt", Kind::Added)]);
        assert_eq!(r.files[2].old.as_deref(), Some("old.rs"));
        let n = parse_numstat("3\t1\ta.rs\0-\t-\tb.png\x005\t0\t\0old.rs\0new.rs\0");
        assert_eq!((n["a.rs"], n["b.png"], n["new.rs"]), (Some((3, 1)), None, Some((5, 0))));
    }

    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn commits_and_undoes_only_the_chosen_files() {
        let dir = Temp(std::env::temp_dir().join(format!("vouy-review-{}-{}", std::process::id(), crate::threads::now_ms())));
        let repo = dir.0.join("repo/app");
        std::fs::create_dir_all(&repo).unwrap();
        let cwd = repo.to_string_lossy().to_string();
        let run = |args: &[&str]| outcome(git(&cwd).args(args).output()).unwrap_or_else(|e| panic!("{args:?}: {e}"));
        let write = |p: &str, t: &str| std::fs::write(repo.join(p), t).unwrap();
        outcome(git(&dir.0.join("repo").to_string_lossy()).args(["init", "-q", "-b", "main"]).output()).unwrap();
        for (k, v) in [("user.name", "T"), ("user.email", "t@example.com"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")] {
            run(&["config", k, v]);
        }
        write("keep.txt", "one\n");
        write("gone.txt", "bye\n");
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", "first"]);

        write("keep.txt", "one\ntwo\n");
        write("new [1].txt", "hello\n");
        std::fs::remove_file(repo.join("gone.txt")).unwrap();
        let r = load(&cwd);
        assert_eq!(r.files.len(), 3);
        let of = |r: &Repo, p: &str| r.files.iter().find(|f| f.path == p).cloned().unwrap_or_else(|| panic!("no {p}"));
        assert_eq!((of(&r, "keep.txt").adds, of(&r, "gone.txt").dels, of(&r, "new [1].txt").adds), (1, 1, 1));
        assert_eq!(diff(&cwd, &of(&r, "keep.txt")), [(' ', 1, 1, "one".to_string()), ('+', 0, 2, "two".to_string())]);

        commit(&cwd, &[of(&r, "gone.txt"), of(&r, "new [1].txt")], "second").unwrap();
        let r = load(&cwd);
        assert_eq!(r.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["keep.txt"]);
        assert_eq!(r.commits[0].title, "second");
        assert!(commit(&cwd, &[], "none").is_err());

        write("fresh.txt", "mine\n");
        let r = load(&cwd);
        let keep = dir.0.join("kept");
        undo(&cwd, &r.files, &keep).unwrap();
        assert!(load(&cwd).files.is_empty());
        assert_eq!(std::fs::read_to_string(repo.join("keep.txt")).unwrap(), "one\n");
        assert!(!repo.join("fresh.txt").exists());
        assert_eq!(std::fs::read_to_string(keep.join("fresh.txt")).unwrap(), "mine\n");
        assert_eq!(std::fs::read_to_string(keep.join("keep.txt")).unwrap(), "one\ntwo\n");
    }

    /// A repository of its own in the temporary folder.
    struct Lab(Temp, String);

    impl Lab {
        fn new(name: &str) -> Self {
            let dir = Temp(std::env::temp_dir().join(format!("vouy-review-{name}-{}-{}", std::process::id(), crate::threads::now_ms())));
            std::fs::create_dir_all(dir.0.join("repo")).unwrap();
            let cwd = dir.0.join("repo").to_string_lossy().to_string();
            let lab = Self(dir, cwd);
            lab.git(&["init", "-q", "-b", "main"]);
            for (k, v) in [("user.name", "T"), ("user.email", "t@example.com"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")] {
                lab.git(&["config", k, v]);
            }
            lab
        }
        fn at(&self, path: &str) -> PathBuf {
            Path::new(&self.1).join(path)
        }
        fn git(&self, args: &[&str]) -> String {
            outcome(git(&self.1).args(args).output()).unwrap_or_else(|e| panic!("{args:?}: {e}"))
        }
        fn write(&self, path: &str, text: impl AsRef<[u8]>) {
            std::fs::create_dir_all(self.at(path).parent().unwrap()).unwrap();
            std::fs::write(self.at(path), text).unwrap();
        }
        fn paths(&self) -> Vec<String> {
            let mut all: Vec<String> = load(&self.1).files.into_iter().map(|f| f.path).collect();
            all.sort();
            all
        }
        fn pick(&self, paths: &[&str]) -> Vec<FileChange> {
            let all = load(&self.1).files;
            paths.iter().map(|p| all.iter().find(|f| f.path == *p).cloned().unwrap_or_else(|| panic!("no {p}"))).collect()
        }
        /// What the last commit changed.
        fn last(&self) -> Vec<String> {
            let text = self.git(&["show", "--name-status", "--no-renames", "--format=", "-z", "HEAD"]);
            let mut all: Vec<String> = text.split('\0').collect::<Vec<_>>().chunks(2).filter(|c| c.len() == 2).map(|c| format!("{} {}", c[0], c[1])).collect();
            all.sort();
            all
        }
    }

    #[test]
    fn ignored_files_are_never_listed() {
        let lab = Lab::new("ignore");
        lab.write("excludes", "*.global\n");
        lab.git(&["config", "core.excludesFile", &lab.at("excludes").to_string_lossy()]);
        lab.write(".git/info/exclude", "excludes\nlocal/\n");
        lab.write(".gitignore", "*.log\n!keep.log\n");
        lab.write("deep/er/.gitignore", "/only here\n");
        for f in ["a.log", "keep.log", "x.global", "local/a.txt", "deep/er/only here", "deep/only here", "deep/er/日本 cödé.txt"] {
            lab.write(f, "x\n");
        }
        assert_eq!(lab.paths(), [".gitignore", "deep/er/.gitignore", "deep/er/日本 cödé.txt", "deep/only here", "keep.log"]);
    }

    #[test]
    fn a_repository_without_commits_works() {
        let lab = Lab::new("unborn");
        lab.write("one file.txt", "a\nb\n");
        lab.write("two.txt", "c\n");
        lab.git(&["add", "one file.txt", "two.txt"]);
        lab.write("one file.txt", "a\nb\nmore\n");
        let f = lab.pick(&["one file.txt"]);
        assert_eq!((f[0].kind, f[0].adds, diff(&lab.1, &f[0]).len()), (Kind::Added, 3, 3));
        commit(&lab.1, &f, "first").unwrap();
        assert_eq!(lab.last(), ["A one file.txt"]);
        assert_eq!(lab.git(&["show", "HEAD:one file.txt"]), "a\nb\nmore\n");
        // The other one is still staged.
        assert_eq!(lab.git(&["diff", "--cached", "--name-only"]).trim(), "two.txt");
        // The folder around it is no repository.
        assert_eq!(load(&lab.0.0.to_string_lossy()), Repo::default());
    }

    #[test]
    fn what_was_staged_by_hand_commits_as_chosen() {
        let lab = Lab::new("staged");
        for f in ["gone.txt", "old näme.txt", "secret.txt", "sub/other.txt", "tracked.log"] {
            lab.write(f, format!("{f}\nsome text\nto recognize\n"));
        }
        lab.git(&["add", "-A"]);
        lab.git(&["commit", "-q", "-m", "first"]);
        lab.git(&["rm", "-q", "gone.txt"]);
        lab.git(&["mv", "old näme.txt", "new näme.txt"]);
        // Out of git, but still on disk and now ignored.
        lab.git(&["rm", "-q", "--cached", "secret.txt"]);
        lab.write(".gitignore", "secret.txt\n*.log\n");
        lab.write("tracked.log", "changed\n");
        lab.write("sub/other.txt", "mine\n");
        lab.git(&["add", "sub/other.txt"]);
        let files = lab.pick(&["gone.txt", "new näme.txt", "secret.txt", "tracked.log", ".gitignore"]);
        assert_eq!(files[1].old.as_deref(), Some("old näme.txt"));
        assert!(files[2].kept && !files[0].kept);
        commit(&lab.1, &files, "second").unwrap();
        assert_eq!(lab.last(), ["A .gitignore", "A new näme.txt", "D gone.txt", "D old näme.txt", "D secret.txt", "M tracked.log"]);
        assert!(lab.at("secret.txt").exists());
        assert_eq!(lab.paths(), ["sub/other.txt"]);
        assert_eq!(lab.git(&["diff", "--cached", "--name-only"]).trim(), "sub/other.txt");
        // From a folder inside the repository, only what is in it.
        let sub = lab.at("sub").to_string_lossy().to_string();
        lab.write("top.txt", "x\n");
        lab.git(&["add", "top.txt"]);
        commit(&sub, &load(&sub).files, "third").unwrap();
        assert_eq!(lab.last(), ["M sub/other.txt"]);
        assert_eq!(lab.paths(), ["top.txt"]);
        assert!(!std::fs::read_dir(lab.at(".git")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains("vouy")));
    }

    #[test]
    fn pictures_and_binaries_have_no_diff() {
        let lab = Lab::new("plain");
        lab.write("a.png", b"\x89PNG\0\0");
        lab.write("big.bin", vec![0u8; 600_000]);
        lab.write("logo.svg", "<svg/>\n");
        lab.write("text.txt", "x\n");
        lab.git(&["init", "-q", "inner"]);
        lab.write("inner/x", "x");
        let f = lab.pick(&["a.png", "big.bin", "logo.svg", "text.txt", "inner"]);
        assert_eq!(f.iter().map(|f| (f.plain(), f.thumb.is_some())).collect::<Vec<_>>(), [(true, true), (true, false), (true, true), (false, false), (true, false)]);
    }

    #[test]
    #[cfg(unix)]
    fn the_whole_error_of_a_hook_is_shown() {
        use std::os::unix::fs::PermissionsExt;
        let lab = Lab::new("hook");
        lab.write("a.txt", "x\n");
        lab.write(".git/hooks/pre-commit", "#!/bin/sh\necho 'lint: a.txt is wrong' >&2\necho 'error: 1 problem' >&2\nexit 1\n");
        std::fs::set_permissions(lab.at(".git/hooks/pre-commit"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(commit(&lab.1, &lab.pick(&["a.txt"]), "x").unwrap_err(), "1 problem\nlint: a.txt is wrong");
    }

    #[test]
    fn keys_are_noticed_before_a_commit() {
        let lab = Lab::new("keys");
        // Put together here, so this file does not look like it holds one.
        let key = format!("{}{}", "ghp_", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8");
        lab.write("old.rs", format!("let k = \"{key}\";\n"));
        lab.write("src/a b.rs", "one\n");
        lab.git(&["add", "-A"]);
        lab.git(&["commit", "-q", "-m", "first"]);
        lab.write("old.rs", format!("let k = \"{key}\";\nmore\n"));
        lab.write("src/a b.rs", format!("one\n{key}\n"));
        for (f, text) in [(".env", "A=1\n"), (".env.example", "A=\n"), ("server.pem", "x\n"), ("secrets.rs", "fn x() {}\n"), ("new.txt", &*key), ("plain.txt", "x\n")] {
            lab.write(f, text);
        }
        let files = load(&lab.1).files;
        let mut found = secrets(&lab.1, &files);
        found.sort();
        assert_eq!(found, [".env", "new.txt", "server.pem", "src/a b.rs"]);
        let told = describe(&lab.1, &files);
        assert!(!told.contains(&key) && !told.contains("A=1") && told.contains(".env +"));
    }

    #[test]
    fn an_answer_becomes_a_message() {
        assert_eq!(message_of("```\n\"Fix the list.\"\n```\n"), "Fix the list");
        assert_eq!(message_of("\nAdd icons\n\n- One\n- Two\n"), "Add icons\n\n- One\n- Two");
        assert_eq!(message_of("  \n"), "");
    }
}
