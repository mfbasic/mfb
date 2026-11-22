use super::*;

/// Fold the coverage sidecars (`coverage.covmap.json` written by the build, plus
/// `coverage.covdata`/`coverage.covfail` written by the run) into `coverage.html`
/// (plan-18-C). Best-effort: a missing sidecar warns rather than fails.
pub(super) fn generate_coverage_report(project_dir: &Path) {
    let covmap = project_dir.join(crate::testing::COVMAP_FILE);
    let Some(slots) = crate::testing::coverage::read_covmap(&covmap) else {
        err_println!("warning: coverage map missing; skipping coverage report");
        return;
    };
    // `remove_coverage_sidecars` cleared the run-written files before the run, so a
    // file present here was written by this run; one absent means the program ended
    // before its dump, and there is nothing to report (bug-1744).
    let covdata = project_dir.join(crate::testing::COVDATA_FILE);
    if !covdata.exists() {
        err_println!("warning: the test run wrote no coverage data; skipping coverage report");
        return;
    }
    let counts = crate::testing::coverage::read_counts(&covdata);
    if counts.len() != slots.len() {
        err_println!(
            "warning: the coverage data has {} counts for {} instrumented lines; skipping coverage report",
            counts.len(),
            slots.len()
        );
        return;
    }
    let failed =
        crate::testing::coverage::read_failed(&project_dir.join(crate::testing::COVFAIL_FILE));
    let html = crate::testing::coverage::generate_html(project_dir, &slots, &counts, &failed);
    let out = project_dir.join(crate::testing::COVERAGE_HTML);
    match std::fs::write(&out, html) {
        Ok(()) => out_println!("Wrote coverage report to {}", out.display()),
        Err(err) => err_println!("warning: failed to write coverage report: {err}"),
    }
}

/// Remove the files a `--coverage` run writes (`coverage.covdata`, `coverage.covfail`)
/// before the run, so a run that ends without its dump cannot leave the previous
/// build's counts to be folded in against this build's slot map (bug-1744).
pub(super) fn remove_coverage_sidecars(project_dir: &Path) {
    for name in [crate::testing::COVDATA_FILE, crate::testing::COVFAIL_FILE] {
        let _ = std::fs::remove_file(project_dir.join(name));
    }
}

/// Everything `mfb test` needs once the driver is linked.
pub(super) struct TestSession<'a> {
    /// The private temp directory the driver was linked into; removed afterwards.
    pub(super) dir: &'a Path,
    pub(super) target: &'a target::BuildTarget,
    pub(super) coverage: bool,
    /// The absolute project directory (the coverage sidecars' home).
    pub(super) project_dir: &'a Path,
    pub(super) executables: &'a [PathBuf],
    /// The declared `TCASE` descriptions in run order.
    pub(super) cases: &'a [String],
}

/// Run the linked test driver and report the outcome: success only if every case
/// passed and the driver finished. A target this host cannot run is an error, never
/// an exit 0 that claims cases passed (bug-1688). The temp directory is removed
/// regardless of outcome.
pub(super) fn run_test_session(session: &TestSession) -> Result<(), ()> {
    let TestSession {
        dir,
        target,
        coverage,
        project_dir,
        executables,
        cases,
    } = *session;
    let status = if !target.is_host() {
        err_println!(
            "error: the test program was built for {} but cannot run on this host; no case ran",
            target.name()
        );
        Err(())
    } else {
        // The previous run's sidecars belong to another build's slot map; a run that
        // ends before the dump must not leave them to be read as this run's (bug-1744).
        if coverage {
            remove_coverage_sidecars(project_dir);
        }
        let status = match host_test_executable(executables) {
            Some(path) => {
                let runner = std::env::var("MFB_TEST_RUNNER").ok();
                run_test_binary(path, runner.as_deref(), cases)
            }
            None => {
                err_println!("error: mfb test produced no executable to run");
                Err(())
            }
        };
        if coverage {
            generate_coverage_report(project_dir);
        }
        status
    };
    let _ = std::fs::remove_dir_all(dir);
    status
}

/// A unique temporary directory for a `mfb test` executable, so the linked
/// binary never lands in the project directory. Named by process id + a
/// high-resolution timestamp; created *exclusively* (like `write_new_file`'s
/// `create_new`/`O_EXCL`) so a pre-existing or symlinked directory an attacker
/// planted at the predictable path cannot redirect where the executable is
/// written and run. Retries with a fresh suffix on `AlreadyExists`.
pub(super) fn make_temp_output_dir() -> Result<PathBuf, ()> {
    let base = std::env::temp_dir();
    let pid = std::process::id();
    for _ in 0..64 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let dir = base.join(format!("mfb-test-{pid}-{nanos}"));
        // `create_dir` (not `create_dir_all`) fails atomically on an existing
        // path, so we never adopt a directory we did not create ourselves.
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                err_println!("error: failed to create temporary test directory: {err}");
                return Err(());
            }
        }
    }
    err_println!("error: failed to create a unique temporary test directory");
    Err(())
}

/// Pick the Linux artifact matching the libc this compiler itself targets.
/// Linux builds emit both flavors, but only the host flavor is runnable.
pub(super) fn host_test_executable(paths: &[PathBuf]) -> Option<&Path> {
    #[cfg(target_os = "linux")]
    {
        let suffix = if cfg!(target_env = "musl") {
            "-musl.out"
        } else {
            "-glibc.out"
        };
        paths
            .iter()
            .find(|path| path.to_string_lossy().ends_with(suffix))
            .map(PathBuf::as_path)
    }
    #[cfg(not(target_os = "linux"))]
    {
        paths.first().map(PathBuf::as_path)
    }
}

/// What `mfb test` learned about a run from the driver's streamed report: how many
/// of the declared cases had printed their `[P]`/`[F]` line, and whether the
/// `Tests: <total>  Pass: <n>  Fail: <n>` summary — the driver's last act — came out.
///
/// A run is *complete* only if the summary was seen. The exit status alone cannot say
/// so: a case that reaches `os::exit(0)` ends the process with status 0 before the
/// later cases run (bug-1745), and a signal death leaves no status at all (bug-1686).
pub(super) struct RunProgress {
    cases: Vec<String>,
    /// Cases whose result line has been seen; the case at this index is the one that
    /// was running when the stream stopped.
    finished: usize,
    summarised: bool,
    /// The bytes of the line being read (a chunk may end mid-line).
    pending: Vec<u8>,
}

impl RunProgress {
    pub(super) fn new(cases: &[String]) -> Self {
        RunProgress {
            cases: cases.to_vec(),
            finished: 0,
            summarised: false,
            pending: Vec::new(),
        }
    }

    /// Feed the next chunk of the program's stdout.
    pub(super) fn feed(&mut self, chunk: &[u8]) {
        for &byte in chunk {
            if byte == b'\n' {
                let line = String::from_utf8_lossy(&self.pending).into_owned();
                self.pending.clear();
                self.line(&line);
            } else {
                self.pending.push(byte);
            }
        }
    }

    /// The stream ended: a final line without a newline still counts.
    pub(super) fn finish(&mut self) {
        if !self.pending.is_empty() {
            let line = String::from_utf8_lossy(&self.pending).into_owned();
            self.pending.clear();
            self.line(&line);
        }
    }

    fn line(&mut self, line: &str) {
        if let Some(description) = self.cases.get(self.finished) {
            // A multi-line description prints over several lines; the first names it.
            let first = description.lines().next().unwrap_or("");
            if line.contains(&format!("* [P] {first}")) || line.contains(&format!("* [F] {first}"))
            {
                self.finished += 1;
                return;
            }
        }
        if self.finished == self.cases.len() && self.is_summary(line) {
            self.summarised = true;
        }
    }

    /// `Tests: <total>  Pass: <passed>  Fail: <failed>` with `passed + failed == total`.
    fn is_summary(&self, line: &str) -> bool {
        let Some(at) = line.rfind("Tests: ") else {
            return false;
        };
        let numbers: Vec<&str> = line[at + "Tests: ".len()..]
            .split("  ")
            .map(|part| part.rsplit(' ').next().unwrap_or(""))
            .collect();
        let parsed: Vec<Option<usize>> = numbers.iter().map(|n| n.parse().ok()).collect();
        match parsed.as_slice() {
            [Some(total), Some(passed), Some(failed)] => {
                *total == self.cases.len() && passed + failed == *total
            }
            _ => false,
        }
    }

    pub(super) fn summarised(&self) -> bool {
        self.summarised
    }

    /// Where the stream stopped: the case that was running, or after the last case
    /// (where the driver prints its summary).
    fn running(&self) -> String {
        match self.cases.get(self.finished) {
            Some(description) => format!("during case {description:?}"),
            None => "after the last case".to_string(),
        }
    }
}

/// The name of a signal the test program can plausibly die by, for the error line.
#[cfg(unix)]
fn signal_name(signal: i32) -> Option<&'static str> {
    Some(match signal {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        4 => "SIGILL",
        5 => "SIGTRAP",
        6 => "SIGABRT",
        8 => "SIGFPE",
        9 => "SIGKILL",
        11 => "SIGSEGV",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        7 if cfg!(target_os = "linux") => "SIGBUS",
        10 if cfg!(target_os = "macos") => "SIGBUS",
        _ => return None,
    })
}

/// How the test program ended, as the clause of the error line that follows
/// "the test program ".
fn ending(status: &std::process::ExitStatus) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return match signal_name(signal) {
                Some(name) => format!("was killed by signal {signal} ({name})"),
                None => format!("was killed by signal {signal}"),
            };
        }
    }
    match status.code() {
        Some(code) => format!("exited (status {code})"),
        None => "ended abnormally".to_string(),
    }
}

/// Relay the program's stdout to ours as it arrives while `progress` watches it.
/// Write failures on our side are ignored: the program must still be drained.
fn relay_stdout(
    mut from: impl std::io::Read,
    progress: &std::sync::Mutex<RunProgress>,
    done: &std::sync::atomic::AtomicBool,
) {
    use std::io::Write;
    let mut buffer = [0u8; 8192];
    let mut out = std::io::stdout();
    loop {
        match from.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let _ = out.write_all(&buffer[..read]);
                let _ = out.flush();
                if let Ok(mut progress) = progress.lock() {
                    progress.feed(&buffer[..read]);
                }
            }
        }
    }
    if let Ok(mut progress) = progress.lock() {
        progress.finish();
    }
    done.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Run the freshly built test executable and map the run to `mfb test`'s result:
/// success only if every case passed AND the driver finished (printed its summary).
/// `cases` are the declared case descriptions in run order. The program's stdout is
/// relayed unchanged as it arrives; stderr and stdin are inherited.
pub(super) fn run_test_binary(
    path: &Path,
    runner: Option<&str>,
    cases: &[String],
) -> Result<(), ()> {
    let mut command = match runner {
        Some(runner) => {
            let mut parts = runner.split_ascii_whitespace();
            let Some(program) = parts.next() else {
                err_println!("error: MFB_TEST_RUNNER is empty");
                return Err(());
            };
            let mut command = std::process::Command::new(program);
            command.args(parts).arg(path);
            command
        }
        None => std::process::Command::new(path),
    };
    command.stdout(std::process::Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            err_println!("error: failed to run test executable: {err}");
            return Err(());
        }
    };
    let stdout = child.stdout.take().expect("piped stdout");
    let progress = std::sync::Arc::new(std::sync::Mutex::new(RunProgress::new(cases)));
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let progress = std::sync::Arc::clone(&progress);
        let done = std::sync::Arc::clone(&done);
        std::thread::spawn(move || relay_stdout(stdout, &progress, &done));
    }
    let status = child.wait();
    // A grandchild that inherited the pipe can keep it open after the program exits:
    // give the reader a moment to drain what is already buffered, then stop waiting
    // for it (it is not joined).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !done.load(std::sync::atomic::Ordering::SeqCst) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let status = match status {
        Ok(status) => status,
        Err(err) => {
            err_println!("error: failed to run test executable: {err}");
            return Err(());
        }
    };
    let progress = progress.lock().unwrap_or_else(|e| e.into_inner());
    if !progress.summarised() {
        err_println!(
            "error: the test program {} {} before the run finished",
            ending(&status),
            progress.running()
        );
        return Err(());
    }
    if status.success() {
        Ok(())
    } else {
        Err(())
    }
}

#[cfg(test)]
#[path = "test_mode/tests.rs"]
mod tests;
