//! bug-1527: what `mfb test` does when a signal aimed at `mfb` alone ends the run.
//!
//! `mfb test` links its driver into a private temp directory and runs it. Left to the
//! default dispositions, SIGTERM (a CI timeout), SIGHUP (a closed terminal) and SIGALRM
//! kill `mfb` outright: the driver it spawned is reparented to init and spins on, and
//! the directory is never removed. `mfb spec architecture flows` promises the
//! directory is removed, and the driver must not outlive the command.
//!
//! One rule covers every exit path: while a [`TestDir`] is live, those four signals
//! (and SIGINT, so an interactive Ctrl-C also removes the directory) are caught. A
//! watcher thread, not the handler, reacts: the handler only writes the signal number
//! to a pipe, because nothing else is async-signal-safe.
//!
//! - While the driver runs, the thread waiting for it ([`wait_for_driver`]) sees the
//!   pending signal, SIGTERMs the driver (SIGKILL after a grace period), reaps it,
//!   removes the directory and ends `mfb` by the signal.
//! - At any other time (compiling, linking, printing the coverage report) there is no
//!   driver: the watcher removes the directory and ends `mfb` by the signal itself.
//!
//! "Ends by the signal" means the default disposition is restored and the signal
//! re-raised, so the caller sees the kill (a shell reports 128 + signal), not an exit
//! code. A signal whose prior disposition was "ignore" (`nohup`) stays ignored.
//! Windows has no POSIX signals to catch: a Ctrl-C reaches the driver through the shared
//! console, and nothing here applies.

use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus};

/// The private temp directory `mfb test` links its driver into. Removed when dropped,
/// so every return path out of the build (a codegen error as much as a finished run)
/// cleans up; a signal removes it too (see the module doc).
pub(super) struct TestDir {
    path: PathBuf,
}

impl TestDir {
    /// Adopt `path`, a directory this process just created.
    pub(super) fn adopt(path: PathBuf) -> Self {
        imp::register(&path);
        TestDir { path }
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        imp::unregister(&self.path);
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Wait for `child` while watching for a terminating signal. On one, the driver is
/// terminated and reaped, the temp directory removed and `mfb` ended by the signal:
/// that case does not return.
pub(super) fn wait_for_driver(child: &mut Child) -> std::io::Result<ExitStatus> {
    imp::wait_for_driver(child)
}

#[cfg(unix)]
mod imp {
    use std::os::raw::c_int;
    use std::path::{Path, PathBuf};
    use std::process::{Child, ExitStatus};
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::{Mutex, Once};
    use std::time::{Duration, Instant};

    extern "C" {
        fn signal(signum: c_int, handler: usize) -> usize;
        fn pipe(fds: *mut c_int) -> c_int;
        fn read(fd: c_int, buf: *mut u8, count: usize) -> isize;
        fn write(fd: c_int, buf: *const u8, count: usize) -> isize;
        fn kill(pid: c_int, sig: c_int) -> c_int;
        fn raise(sig: c_int) -> c_int;
    }

    const SIG_DFL: usize = 0;
    const SIG_IGN: usize = 1;
    /// SIGHUP, SIGINT, SIGALRM, SIGTERM: the same numbers on Linux and macOS.
    const CAUGHT: [c_int; 4] = [1, 2, 14, 15];
    const SIGTERM: c_int = 15;
    /// How long a SIGTERMed driver (or runner) gets to die before it is SIGKILLed.
    const GRACE: Duration = Duration::from_secs(2);

    struct State {
        /// Live temp directories, removed on a signal.
        dirs: Vec<PathBuf>,
        /// Drivers currently being waited for; their waiters own the reaction.
        running: usize,
        /// The dispositions to put back when the last directory is dropped.
        previous: [usize; 4],
    }

    static STATE: Mutex<State> = Mutex::new(State {
        dirs: Vec::new(),
        running: 0,
        previous: [SIG_DFL; 4],
    });
    /// The signal a waiter must act on (0 = none); set by the watcher.
    static PENDING: AtomicI32 = AtomicI32::new(0);
    /// The write end of the self-pipe the handler uses.
    static WRITE_FD: AtomicI32 = AtomicI32::new(-1);
    static WATCHER: Once = Once::new();

    fn state() -> std::sync::MutexGuard<'static, State> {
        STATE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    extern "C" fn on_signal(signum: c_int) {
        let byte = signum as u8;
        let fd = WRITE_FD.load(Ordering::SeqCst);
        // SAFETY: `write` is async-signal-safe; `byte` outlives the call.
        unsafe { write(fd, &byte, 1) };
    }

    /// End this process by `signum`, with its default disposition.
    fn die_by(signum: c_int) -> ! {
        // SAFETY: plain libc calls; restoring the default and re-raising is the
        // documented way to end by the signal that was caught.
        unsafe {
            signal(signum, SIG_DFL);
            raise(signum);
        }
        std::process::exit(128 + signum)
    }

    fn remove_dirs(dirs: &[PathBuf]) {
        for dir in dirs {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    fn start_watcher() {
        WATCHER.call_once(|| {
            let mut fds = [0 as c_int; 2];
            // SAFETY: `fds` has room for the two descriptors `pipe` writes.
            if unsafe { pipe(fds.as_mut_ptr()) } != 0 {
                return;
            }
            WRITE_FD.store(fds[1], Ordering::SeqCst);
            let read_fd = fds[0];
            let spawned = std::thread::Builder::new()
                .name("mfb-test-signals".to_string())
                .spawn(move || watch(read_fd));
            if spawned.is_err() {
                WRITE_FD.store(-1, Ordering::SeqCst);
            }
        });
    }

    /// The watcher: turn each signal number the handler wrote into the reaction.
    fn watch(read_fd: c_int) {
        let mut byte = 0u8;
        loop {
            // SAFETY: reads one byte into a live local.
            let got = unsafe { read(read_fd, &mut byte, 1) };
            if got != 1 {
                if got < 0
                    && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
                {
                    continue;
                }
                return;
            }
            let signum = c_int::from(byte);
            let guard = state();
            if guard.running > 0 {
                // A waiter owns the driver: it terminates it, reaps it, then ends us.
                PENDING.store(signum, Ordering::SeqCst);
                continue;
            }
            let dirs = guard.dirs.clone();
            drop(guard);
            remove_dirs(&dirs);
            die_by(signum);
        }
    }

    pub(super) fn register(path: &Path) {
        start_watcher();
        let mut guard = state();
        if WRITE_FD.load(Ordering::SeqCst) >= 0 && guard.dirs.is_empty() {
            for (slot, &signum) in CAUGHT.iter().enumerate() {
                // SAFETY: installs `on_signal`, an async-signal-safe handler.
                let before = unsafe { signal(signum, on_signal as extern "C" fn(c_int) as usize) };
                if before == SIG_IGN {
                    // `nohup` and friends: an ignored signal stays ignored.
                    // SAFETY: restores the disposition just read.
                    unsafe { signal(signum, SIG_IGN) };
                }
                guard.previous[slot] = before;
            }
        }
        guard.dirs.push(path.to_path_buf());
    }

    pub(super) fn unregister(path: &Path) {
        let mut guard = state();
        guard.dirs.retain(|dir| dir != path);
        if guard.dirs.is_empty() && WRITE_FD.load(Ordering::SeqCst) >= 0 {
            for (slot, &signum) in CAUGHT.iter().enumerate() {
                // SAFETY: puts back the disposition `register` replaced.
                unsafe { signal(signum, guard.previous[slot]) };
            }
        }
    }

    pub(super) fn wait_for_driver(child: &mut Child) -> std::io::Result<ExitStatus> {
        state().running += 1;
        let result = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => {}
                Err(err) => break Err(err),
            }
            let signum = PENDING.load(Ordering::SeqCst);
            if signum != 0 {
                terminate_driver(child);
                let dirs = state().dirs.clone();
                remove_dirs(&dirs);
                die_by(signum);
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        state().running -= 1;
        // A signal that landed between the driver's last act and here still ends `mfb`:
        // nothing is left to wait for, but the directory must go and the kill must show.
        let signum = PENDING.load(Ordering::SeqCst);
        if signum != 0 {
            let dirs = state().dirs.clone();
            remove_dirs(&dirs);
            die_by(signum);
        }
        result
    }

    /// SIGTERM the driver, SIGKILL it after the grace period, and reap it.
    fn terminate_driver(child: &mut Child) {
        // SAFETY: `child` is this process's own unreaped child.
        unsafe { kill(child.id() as c_int, SIGTERM) };
        let deadline = Instant::now() + GRACE;
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(not(unix))]
mod imp {
    use std::path::Path;
    use std::process::{Child, ExitStatus};

    pub(super) fn register(_path: &Path) {}

    pub(super) fn unregister(_path: &Path) {}

    pub(super) fn wait_for_driver(child: &mut Child) -> std::io::Result<ExitStatus> {
        child.wait()
    }
}
