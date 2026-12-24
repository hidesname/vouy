//! The file under a studio page: load, watch, and save without ever writing
//! over something the page has not seen.
//!
//! A page and the agent work on the same file. The page remembers a digest of
//! the bytes it last read or wrote. Before each save the file is read again,
//! and a different digest stops the save and asks the person what to keep.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use gpui::{Context, Task};
use sha2::{Digest, Sha256};

const WATCH: Duration = Duration::from_millis(800);
const SETTLE: Duration = Duration::from_millis(500);

/// The bytes a page last agreed on with the disk. `None` means no file.
pub type Stamp = Option<[u8; 32]>;

pub fn stamp_of(bytes: &[u8]) -> Stamp {
    Some(Sha256::digest(bytes).into())
}

/// Size and time, cheap enough to look at once a second.
pub type Meta = Option<(u64, SystemTime)>;

pub fn meta_of(path: &Path) -> Meta {
    let m = std::fs::metadata(path).ok()?;
    let (mut len, mut at) = (m.len(), m.modified().ok()?);
    // SQLite keeps fresh writes in a log beside the database.
    if super::is_database(path)
        && let Ok(w) = std::fs::metadata(wal_of(path))
        && let Ok(t) = w.modified()
    {
        len += w.len();
        at = at.max(t);
    }
    Some((len, at))
}

pub fn wal_of(path: &Path) -> PathBuf {
    let mut w = path.as_os_str().to_owned();
    w.push("-wal");
    PathBuf::from(w)
}

#[derive(Debug, PartialEq)]
pub enum SaveError {
    /// The file is not what the page last saw.
    Changed,
    Io(String),
}

fn current(path: &Path) -> Result<Stamp, SaveError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(stamp_of(&bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(SaveError::Io(e.to_string())),
    }
}

/// Replaces `path` in one step. `expected` is what the page last saw, or
/// `None` to write no matter what is there.
pub fn write_atomic(path: &Path, bytes: &[u8], expected: Option<Stamp>) -> Result<Stamp, SaveError> {
    let io = |e: std::io::Error| SaveError::Io(e.to_string());
    // Follow a link so the link itself survives the rename.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(want) = expected
        && current(&target)? != want
    {
        return Err(SaveError::Changed);
    }
    let dir = target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = target.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut tag = [0u8; 6];
    getrandom::fill(&mut tag).map_err(|e| SaveError::Io(e.to_string()))?;
    let tag: String = tag.iter().map(|b| format!("{b:02x}")).collect();
    let temp = dir.join(format!(".{name}.{tag}.tmp"));
    let written = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        f.write_all(bytes)?;
        if let Ok(m) = std::fs::metadata(&target) {
            // A read-only file must fail here rather than be replaced.
            if m.permissions().readonly() {
                return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "The file is read-only"));
            }
            f.set_permissions(m.permissions())?;
        }
        f.sync_all()
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&temp);
        return Err(io(e));
    }
    // Writing took time. Look once more right before the swap.
    if let Some(want) = expected {
        match current(&target) {
            Ok(now) if now == want => {}
            other => {
                let _ = std::fs::remove_file(&temp);
                return Err(other.err().unwrap_or(SaveError::Changed));
            }
        }
    }
    if let Err(e) = std::fs::rename(&temp, &target) {
        let _ = std::fs::remove_file(&temp);
        return Err(io(e));
    }
    Ok(stamp_of(bytes))
}

/// Reads at most `limit` bytes. The flag says whether that was all of it.
pub fn read_limited(path: &Path, limit: u64) -> Result<(Vec<u8>, bool), String> {
    use std::io::Read;
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    f.take(limit + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let whole = bytes.len() as u64 <= limit;
    bytes.truncate(limit as usize);
    Ok((bytes, whole))
}

/// What must survive an edit but is not part of the text: the byte order mark
/// and the line ending.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shape {
    pub bom: bool,
    pub crlf: bool,
}

const BOM: &str = "\u{feff}";

/// Splits UTF-8 text from its shape. Lines keep their own endings.
pub fn decode(bytes: Vec<u8>) -> Result<(String, Shape), String> {
    let mut text = String::from_utf8(bytes).map_err(|_| "This file is not UTF-8 text".to_string())?;
    let bom = text.starts_with(BOM);
    if bom {
        text.drain(..BOM.len());
    }
    let crlf = text.find('\n').is_some_and(|i| i > 0 && text.as_bytes()[i - 1] == b'\r');
    Ok((text, Shape { bom, crlf }))
}

pub fn encode(text: &str, shape: Shape) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 3);
    if shape.bom {
        out.extend_from_slice(BOM.as_bytes());
    }
    out.extend_from_slice(text.as_bytes());
    out
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Clash {
    Changed,
    Deleted,
}

#[derive(PartialEq)]
pub enum State {
    Loading,
    Ready,
    Failed(String),
}

pub struct Shell {
    pub path: PathBuf,
    pub state: State,
    pub clash: Option<Clash>,
    pub save_error: Option<String>,
    /// Why this file can't be edited here, if it can't.
    pub read_only: Option<String>,
    /// The last save holds this lock while it writes, so a second save or a
    /// close never mistakes our own write for someone else's.
    stamp: Arc<Mutex<Stamp>>,
    meta: Meta,
    rev: u64,
    saved: u64,
    saving: bool,
    loading: u64,
    missing: u8,
    pending: Option<Task<()>>,
}

impl Shell {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            state: State::Loading,
            clash: None,
            save_error: None,
            read_only: None,
            stamp: Arc::default(),
            meta: None,
            rev: 0,
            saved: 0,
            saving: false,
            loading: 0,
            missing: 0,
            pending: None,
        }
    }

    pub fn dirty(&self) -> bool {
        self.rev != self.saved
    }

    pub fn editable(&self) -> bool {
        self.state == State::Ready && self.read_only.is_none()
    }

    pub fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
    }
}

/// What a background read brings back.
pub struct Loaded<T> {
    pub value: T,
    pub stamp: Stamp,
    pub read_only: Option<String>,
}

pub type Loader<T> = Box<dyn FnOnce() -> Result<Loaded<T>, String> + Send>;
pub type Writer = Box<dyn FnOnce() -> Vec<u8> + Send>;

pub trait Page: Sized + 'static {
    type Value: Send + 'static;
    fn shell(&mut self) -> &mut Shell;
    /// Reads and parses the file away from the UI thread.
    fn loader(&self) -> Loader<Self::Value>;
    fn adopt(&mut self, value: Self::Value, cx: &mut Context<Self>);
    /// Turns the page back into bytes, away from the UI thread.
    fn writer(&self) -> Option<Writer>;
    /// Whether `merge` can join this page's edits with someone else's.
    fn merges(&self) -> bool {
        false
    }
    /// Takes in a newer file without losing edits. True when the page then
    /// holds something the file does not.
    fn merge(&mut self, value: Self::Value, cx: &mut Context<Self>) -> bool {
        self.adopt(value, cx);
        false
    }
    /// In the middle of something a newer file must not interrupt.
    fn busy(&self) -> bool {
        false
    }
    /// The page's own name line, when a file name is not what to show.
    fn heading(&mut self, _: &mut Context<Self>) -> Option<gpui::AnyElement> {
        None
    }
    /// What `writer` last handed out is now on disk.
    fn saved(&mut self) {}
}

pub fn open<P: Page>(page: &mut P, cx: &mut Context<P>) {
    reload(page, cx);
    cx.on_app_quit(|page, _| {
        flush(page);
        async {}
    })
    .detach();
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(WATCH).await;
            let Ok(probe) = this.update(cx, |page, _| {
                let s = page.shell();
                (!s.saving && s.state != State::Loading).then(|| (s.path.clone(), s.meta, s.stamp.clone()))
            }) else {
                return;
            };
            let Some((path, before, stamp)) = probe else { continue };
            let p = path.clone();
            let (now, same) = cx
                .background_executor()
                .spawn(async move {
                    let now = meta_of(&p);
                    if now == before {
                        return (now, true);
                    }
                    let known = stamp.lock().map(|s| *s).unwrap_or(None);
                    (now, known.is_some() && now.is_some() && current(&p).ok() == Some(known))
                })
                .await;
            if now == before && now.is_some() {
                continue;
            }
            let _ = this.update(cx, |page, cx| {
                let (joins, busy) = (page.merges(), page.busy());
                let s = page.shell();
                if s.saving || s.state == State::Loading || s.path != path || s.meta != before {
                    return;
                }
                if now.is_none() {
                    // Editors that save by renaming leave a short gap.
                    s.missing = s.missing.saturating_add(1);
                    if s.missing == 2 {
                        s.clash = Some(Clash::Deleted);
                        cx.notify();
                    }
                    return;
                }
                s.missing = 0;
                if same {
                    s.meta = now;
                    if s.clash.take().is_some() {
                        cx.notify();
                    }
                } else if joins {
                    if !busy {
                        pull(page, true, cx);
                    }
                } else if s.dirty() {
                    if s.clash != Some(Clash::Changed) {
                        s.clash = Some(Clash::Changed);
                        cx.notify();
                    }
                } else {
                    reload(page, cx);
                }
            });
        }
    })
    .detach();
}

/// Reads the file again and drops edits that were not saved.
pub fn reload<P: Page>(page: &mut P, cx: &mut Context<P>) {
    pull(page, false, cx);
}

/// `keep` joins the file with the edits here instead of dropping them.
fn pull<P: Page>(page: &mut P, keep: bool, cx: &mut Context<P>) {
    let loader = page.loader();
    let s = page.shell();
    s.loading += 1;
    let (ticket, rev, path) = (s.loading, s.rev, s.path.clone());
    if !keep {
        s.pending = None;
    }
    cx.spawn(async move |this, cx| {
        let (meta, loaded) = cx
            .background_executor()
            .spawn(async move {
                // Taken first: a write during the read shows up as a later change.
                let meta = meta_of(&path);
                (meta, loader())
            })
            .await;
        let _ = this.update(cx, |page, cx| {
            // Left alone, the next look at the file finds the change again.
            if keep && page.busy() {
                return;
            }
            let s = page.shell();
            if s.loading != ticket || (keep && s.saving) {
                return;
            }
            if s.rev != rev && !keep {
                s.clash = Some(Clash::Changed);
                cx.notify();
                return;
            }
            match loaded {
                Ok(l) => {
                    s.meta = meta;
                    if let Ok(mut st) = s.stamp.lock() {
                        *st = l.stamp;
                    }
                    s.saved = s.rev;
                    s.clash = None;
                    s.save_error = None;
                    s.read_only = l.read_only;
                    s.missing = 0;
                    s.state = State::Ready;
                    if !keep {
                        page.adopt(l.value, cx);
                    } else if page.merge(l.value, cx) {
                        edited(page, cx);
                    }
                }
                // Edits stay on screen while the file can't be read.
                Err(_) if keep && s.dirty() => {
                    s.meta = meta;
                    s.clash = Some(Clash::Changed);
                }
                Err(e) => {
                    s.meta = meta;
                    s.state = State::Failed(e);
                }
            }
            cx.notify();
        });
    })
    .detach();
}

/// Call after every edit. The save follows once typing pauses.
pub fn edited<P: Page>(page: &mut P, cx: &mut Context<P>) {
    page.shell().rev += 1;
    let wait = cx.spawn(async move |this, cx| {
        cx.background_executor().timer(SETTLE).await;
        let _ = this.update(cx, |page, cx| save(page, false, cx));
    });
    page.shell().pending = Some(wait);
    cx.notify();
}

/// `force` writes over whatever is on disk, after the person chose that.
pub fn save<P: Page>(page: &mut P, force: bool, cx: &mut Context<P>) {
    let s = page.shell();
    if s.read_only.is_some() || s.state != State::Ready || s.saving || (!force && (s.clash.is_some() || !s.dirty())) {
        return;
    }
    let Some(writer) = page.writer() else { return };
    let s = page.shell();
    s.saving = true;
    let (path, rev, stamp) = (s.path.clone(), s.rev, s.stamp.clone());
    cx.spawn(async move |this, cx| {
        let done = cx.background_executor().spawn(async move { write_locked(&path, writer, &stamp, force) }).await;
        let _ = this.update(cx, |page, cx| {
            let (joins, busy) = (page.merges(), page.busy());
            let s = page.shell();
            s.saving = false;
            match done {
                Ok(meta) => {
                    s.meta = meta;
                    s.saved = s.saved.max(rev);
                    s.clash = None;
                    s.save_error = None;
                    let more = s.dirty();
                    page.saved();
                    if more {
                        save(page, false, cx);
                    }
                }
                Err(SaveError::Changed) if joins => {
                    // While busy, the next look at the file does this.
                    if !busy {
                        pull(page, true, cx);
                    }
                }
                Err(SaveError::Changed) => s.clash = Some(Clash::Changed),
                Err(SaveError::Io(e)) => s.save_error = Some(e),
            }
            cx.notify();
        });
    })
    .detach();
}

fn write_locked(path: &Path, writer: Writer, stamp: &Mutex<Stamp>, force: bool) -> Result<Meta, SaveError> {
    let bytes = writer();
    let mut held = stamp.lock().unwrap_or_else(|e| e.into_inner());
    *held = write_atomic(path, &bytes, (!force).then_some(*held))?;
    Ok(meta_of(path))
}

/// Saves now and waits. False when edits are still not on disk.
pub fn flush<P: Page>(page: &mut P) -> bool {
    let s = page.shell();
    if !s.dirty() || s.read_only.is_some() {
        return true;
    }
    if s.clash.is_some() {
        return false;
    }
    let Some(writer) = page.writer() else { return true };
    let s = page.shell();
    let stamp = s.stamp.clone();
    match write_locked(&s.path, writer, &stamp, false) {
        Ok(meta) => {
            s.meta = meta;
            s.saved = s.rev;
            page.saved();
            true
        }
        Err(SaveError::Changed) => {
            s.clash = Some(Clash::Changed);
            false
        }
        Err(SaveError::Io(e)) => {
            s.save_error = Some(e);
            false
        }
    }
}

#[cfg(test)]
pub fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("vouy-studio-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_never_replaces_what_it_has_not_seen() {
        let dir = temp_dir("clash");
        let p = dir.join("a.csv");
        std::fs::write(&p, "one").unwrap();
        let seen = stamp_of(b"one");
        std::fs::write(&p, "agent").unwrap();
        assert_eq!(write_atomic(&p, b"mine", Some(seen)), Err(SaveError::Changed));
        assert_eq!(std::fs::read(&p).unwrap(), b"agent");
        let now = write_atomic(&p, b"mine", None).unwrap();
        assert_eq!(now, stamp_of(b"mine"));
        std::fs::remove_file(&p).unwrap();
        assert_eq!(write_atomic(&p, b"again", Some(now)), Err(SaveError::Changed));
        assert!(!p.exists());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "no temp files left behind");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_save_keeps_links_and_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("mode");
        let (real, link) = (dir.join("real.md"), dir.join("link.md"));
        std::fs::write(&real, "a").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o640)).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write_atomic(&link, b"b", Some(stamp_of(b"a"))).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read(&real).unwrap(), b"b");
        assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o640);
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o440)).unwrap();
        assert!(matches!(write_atomic(&real, b"c", None), Err(SaveError::Io(_))));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn text_keeps_its_mark_and_endings() {
        let bytes = "\u{feff}a\r\nb\r\n".as_bytes().to_vec();
        let (text, shape) = decode(bytes.clone()).unwrap();
        assert_eq!((text.as_str(), shape), ("a\r\nb\r\n", Shape { bom: true, crlf: true }));
        assert_eq!(encode(&text, shape), bytes);
        assert!(decode(vec![0xff, 0xfe]).is_err());
    }
}
