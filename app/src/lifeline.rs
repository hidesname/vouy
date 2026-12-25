//! Keeps helper processes from outliving the app.
//!
//! Three layers, so no single way of ending leaves something behind:
//! 1. `shutdown` stops every helper when the app quits.
//! 2. A Vouy helper (bot, engine, Tides runner) is started with its parent's
//!    pid. It watches that process and ends when the parent is gone, however
//!    the parent ended.
//! 3. Anything that isn't Vouy (a dev server, a tunnel) gets a `Guard`: a small
//!    watcher on unix, a kill-on-close job on Windows.

use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};

const PARENT: &str = "VOUY_PARENT_PID";

/// Makes a Vouy helper started from `cmd` end when this process does.
pub fn tie(cmd: &mut Command) {
    cmd.env(PARENT, std::process::id().to_string());
}

/// Called first in `main`, while there is one thread. The variable is removed so
/// commands a helper runs never mistake the app for their own parent.
pub fn obey() {
    let Ok(value) = std::env::var(PARENT) else { return };
    // SAFETY: nothing else runs yet, so no thread can be reading the environment.
    unsafe { std::env::remove_var(PARENT) };
    let Some(parent) = value.parse::<u32>().ok().filter(|p| *p > 1) else { return };
    sys::watch(parent);
}

/// Stops every helper this app started. Runs once, from the quit handler.
pub fn shutdown() {
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.swap(true, Ordering::SeqCst) {
        return;
    }
    crate::view_extensions::stop_telegram_process();
    crate::tides::stop_runner();
    crate::bg_task::stop_all();
    crate::remote_server::stop_tunnel();
    crate::remote_server::stop_local_background();
    crate::voice::shutdown();
    #[cfg(target_os = "linux")]
    crate::linux_voice::stop_speaking();
    crate::computer::shutdown();
    crate::engine::stop_all();
}

/// Asks a helper to end, and forces it after `grace`.
pub fn stop_child(child: &mut Child, whole_group: bool, grace: std::time::Duration) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    sys::ask_to_end(child, whole_group);
    // Windows has no way to ask, so there is nothing to wait for.
    close_child(child, if cfg!(unix) { grace } else { std::time::Duration::ZERO });
}

/// Waits for a helper that was already asked to end, then forces it.
pub fn close_child(child: &mut Child, grace: std::time::Duration) {
    let deadline = std::time::Instant::now() + grace;
    while std::time::Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Ends a process that isn't Vouy, and what it started, if the app dies.
/// Dropping the guard calls it off. The process must lead its own group on unix.
pub struct Guard(#[allow(dead_code)] sys::Guard);

pub fn guard(child: &Child) -> Option<Guard> {
    sys::guard(child).map(Guard)
}

#[cfg(unix)]
mod sys {
    use std::os::unix::process::{CommandExt, parent_id};
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
        fn getpgrp() -> i32;
        fn _exit(code: i32) -> !;
    }
    const SIGTERM: i32 = 15;

    fn alive(pid: u32) -> bool {
        unsafe { kill(pid as i32, 0) == 0 }
    }

    pub fn watch(parent: u32) {
        // A wrapper script can sit between the two, and then the pid itself has to do.
        let direct = parent_id() == parent;
        std::thread::spawn(move || {
            while if direct { parent_id() == parent } else { alive(parent) } {
                std::thread::sleep(Duration::from_millis(700));
            }
            // SAFETY: plain signal calls. A helper that leads its group takes what
            // it is running (curl, a reply in progress) with it. An engine sees
            // its input close at the same moment and gets time to end by itself,
            // since that is how it stops its own commands.
            unsafe {
                let me = std::process::id() as i32;
                if getpgrp() == me {
                    kill(-me, SIGTERM);
                }
                std::thread::sleep(Duration::from_secs(3));
                kill(me, SIGTERM);
                std::thread::sleep(Duration::from_secs(1));
                _exit(0)
            }
        });
    }

    pub fn ask_to_end(child: &Child, whole_group: bool) {
        let pid = child.id() as i32;
        unsafe { kill(if whole_group { -pid } else { pid }, SIGTERM) };
    }

    pub struct Guard(pub Child);

    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    pub fn guard(child: &Child) -> Option<Guard> {
        // The app holds the only write end of this pipe, so `read` returns when
        // the app is gone, whatever ended it.
        Command::new("sh")
            .args(["-c", r#"read _; kill -TERM -- "-$1" 2>/dev/null; sleep 2; kill -KILL -- "-$1" 2>/dev/null"#, "sh", &child.id().to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .ok()
            .map(Guard)
    }
}

#[cfg(windows)]
mod sys {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use std::sync::OnceLock;

    #[repr(C)]
    #[derive(Default)]
    struct Limits {
        process_time: i64,
        job_time: i64,
        flags: u32,
        min_set: usize,
        max_set: usize,
        active: u32,
        affinity: usize,
        priority: u32,
        scheduling: u32,
        io: [u64; 6],
        memory: [usize; 4],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn WaitForSingleObject(handle: *mut c_void, ms: u32) -> u32;
        fn GetCurrentProcess() -> *mut c_void;
        fn TerminateProcess(handle: *mut c_void, code: u32) -> i32;
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(job: *mut c_void, class: i32, info: *const c_void, len: u32) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
    }
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const EXTENDED_LIMITS: i32 = 9;
    const KILL_ON_JOB_CLOSE: u32 = 0x2000;

    pub fn watch(parent: u32) {
        std::thread::spawn(move || unsafe {
            let handle = OpenProcess(SYNCHRONIZE, 0, parent);
            // No handle means the parent already ended.
            if !handle.is_null() {
                WaitForSingleObject(handle, u32::MAX);
            }
            TerminateProcess(GetCurrentProcess(), 0);
        });
    }

    pub fn ask_to_end(_: &Child, _: bool) {}

    pub struct Guard;

    pub fn guard(child: &Child) -> Option<Guard> {
        // One job for the app's whole life. Windows closes it when the app ends,
        // and closing it ends everything inside.
        static JOB: OnceLock<usize> = OnceLock::new();
        let job = *JOB.get_or_init(|| unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            let limits = Limits { flags: KILL_ON_JOB_CLOSE, ..Default::default() };
            if !job.is_null() {
                SetInformationJobObject(job, EXTENDED_LIMITS, (&raw const limits).cast(), size_of::<Limits>() as u32);
            }
            job as usize
        });
        let assigned = job != 0 && unsafe { AssignProcessToJobObject(job as *mut c_void, child.as_raw_handle().cast()) } != 0;
        assigned.then_some(Guard)
    }

    #[cfg(target_pointer_width = "64")]
    const _: () = assert!(size_of::<Limits>() == 144);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};

    fn ends_within(child: &mut Child, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn sleeper() -> Child {
        Command::new("sh").args(["-c", "sleep 60 & wait"]).process_group(0).spawn().unwrap()
    }

    #[test]
    fn guard_ends_the_group_when_its_pipe_closes_and_not_when_called_off() {
        let mut kept = sleeper();
        drop(guard(&kept).unwrap());
        assert!(!ends_within(&mut kept, Duration::from_millis(400)), "calling the guard off must leave the process running");
        stop_child(&mut kept, true, Duration::from_secs(2));

        let mut child = sleeper();
        let mut guard = guard(&child).unwrap();
        // What the app's death does: the write end closes and nothing calls it off.
        drop(guard.0.0.stdin.take());
        assert!(ends_within(&mut child, Duration::from_secs(5)));
        let left = Command::new("pgrep").args(["-g", &child.id().to_string()]).output().unwrap();
        assert!(left.stdout.is_empty(), "the group is still running");
    }

    #[test]
    fn stop_child_forces_a_process_that_ignores_the_request() {
        let mut child = Command::new("sh").args(["-c", "trap '' TERM; while :; do sleep 0.05; done"]).process_group(0).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(150));
        let started = Instant::now();
        stop_child(&mut child, true, Duration::from_millis(300));
        assert!(started.elapsed() >= Duration::from_millis(300));
        assert!(matches!(child.try_wait(), Ok(Some(_))));
    }
}
