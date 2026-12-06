//! The Linux-invariant native-plan material (bug-321).
//!
//! Every Linux backend answers the same question — *which libc symbols does this
//! runtime helper reference?* — and the answer is a property of Linux plus the
//! backend's raw-syscall policy, not of the ISA. Before this module the answer
//! was written out three times ([`runtime_imports`] alone was ~320 lines per
//! backend) and had already drifted in comment content.
//!
//! Per-arch input reduces to [`LinuxAbi`]: the musl soname, the target name, the
//! glibc pthread soname, and the three raw-syscall flags. Everything else is
//! shared.

use crate::os::linux::flavor::LinuxFlavor;
use crate::target::shared::nir::NirModule;
use crate::target::shared::plan::{self, PlatformImport};
use crate::target::shared::runtime::{self, RuntimeHelperSpec};

/// The per-arch facts the shared plan lowering needs.
///
/// The three boolean fields are the **raw-syscall policy**: a primitive a
/// backend reaches through a bare `syscall` instruction is never a libc PLT
/// call, so importing its libc wrapper would leave a dead entry in the dynamic
/// symbol table (bug-79.4, bug-71). Only `linux-x86_64` raw-syscalls anything
/// today; aarch64 and riscv64 route every primitive through libc.
pub(crate) struct LinuxAbi {
    /// The `BuildTarget` name this backend plans for (`linux-aarch64`, ...).
    pub(crate) target: &'static str,
    /// The musl C-library soname. glibc's is `libc.so.6` on every ISA, so only
    /// the musl name is per-arch.
    pub(crate) musl_libc: &'static str,
    /// Where the `pthread_*` entry points live in the **glibc** world. glibc
    /// ≥ 2.34 folds them into libc, but the aarch64/riscv64 backends still
    /// declare the historical `libpthread.so.0` and the x86-64 backend declares
    /// libc; the two are not interchangeable in the emitted import table, so
    /// this stays an explicit per-backend value rather than a shared constant.
    /// In the musl world pthread is always in libc.
    pub(crate) glibc_libpthread: &'static str,
    /// `write` is emitted as a raw syscall (`emit_write`), so no libc `write`
    /// import is ever referenced (bug-79.4).
    pub(crate) raw_write: bool,
    /// The program terminates through a raw `exit_group`, so libc `_exit` is
    /// never called and must not be imported (bug-71).
    pub(crate) raw_exit: bool,
    /// `emit_random_bytes` is a raw `getrandom` syscall, so the entropy-drawing
    /// helpers must not import libc `getentropy` (bug-71). Note this does *not*
    /// cover `crypto.randomBytes`, which calls libc `getentropy` directly on
    /// every backend.
    pub(crate) raw_getrandom: bool,
}

/// A Linux native-plan platform: one [`LinuxAbi`] bound to one libc flavor.
///
/// Each backend's `Platform` holds one of these and forwards its
/// [`plan::NativePlanPlatform`] methods here. `app_mode_imports` is deliberately
/// **not** implemented on this type — it is the one plan method that is genuinely
/// per-backend (riscv64 has no app mode at all), so hoisting it would be exactly
/// the mistake bug-321 warns about.
pub(crate) struct LinuxPlan<'a> {
    pub(crate) abi: &'a LinuxAbi,
    pub(crate) flavor: LinuxFlavor,
}

impl LinuxPlan<'_> {
    pub(crate) fn target(&self) -> &'static str {
        self.abi.target
    }

    pub(crate) fn libc(&self) -> &'static str {
        match self.flavor {
            LinuxFlavor::Glibc => "libc.so.6",
            LinuxFlavor::Musl => self.abi.musl_libc,
        }
    }

    pub(crate) fn libpthread(&self) -> &'static str {
        match self.flavor {
            LinuxFlavor::Glibc => self.abi.glibc_libpthread,
            LinuxFlavor::Musl => self.libc(),
        }
    }

    pub(crate) fn libc_import(&self, symbol: &str, required_by: &str) -> PlatformImport {
        PlatformImport {
            library: self.libc().to_string(),
            symbol: symbol.to_string(),
            required_by: required_by.to_string(),
        }
    }

    /// `getrusage` for the `--debug` report's peak resident set size. Every Linux
    /// target calls it through libc: a `--debug` entry already links libc
    /// (`clock_gettime`, the arena registry's mutex), so no static-ELF property is at
    /// stake.
    pub(crate) fn peak_rss_imports(&self, required_by: &str) -> Vec<PlatformImport> {
        vec![self.libc_import("getrusage", required_by)]
    }

    pub(crate) fn entry_imports(&self, module: &NirModule) -> Vec<PlatformImport> {
        if module.entry.is_none() {
            return Vec::new();
        }
        let mut imports = Vec::new();
        // The program terminates through libc `_exit` unless the backend
        // raw-syscalls `exit_group` (x86-64).
        if !self.abi.raw_exit {
            imports.push(self.libc_import("_exit", "_main"));
        }
        // The program entry always captures the arena start time (`clock_gettime`).
        // `getentropy` is not an entry import: the arena fill is a zero fill and needs
        // no seed, and every call that does want OS entropy (`math.rand`/`math.seed`,
        // `crypto.randomBytes`, `fs.createTempFile`) declares its own.
        imports.push(self.libc_import("clock_gettime", "_main"));
        // `signal` installs the SIGINT/SIGTERM handlers that run `_mfb_shutdown`
        // and, since bug-467, the process-wide `SIGPIPE -> SIG_IGN` disposition
        // that stops a socket peer from being able to kill the process. App mode
        // (plan-05-linux-app.md §6.1) keeps its window-driven finish path and
        // registers no console signal handlers, but owns sockets just the same, so
        // the import is now unconditional.
        imports.push(self.libc_import("signal", "_main"));
        // bug-902: reserve each closed standard descriptor with `/dev/null` at
        // startup (`emit_reserve_standard_fds`), aborting if even that fails.
        for base in ["fcntl", "open", "abort"] {
            imports.push(self.libc_import(base, "_main"));
        }
        // plan-179-B: the arena memory cap's startup check reads the RAM (`sysinfo`)
        // and the cgroup limit files (`open`, above, then `read`/`close`).
        if crate::codegen::runtime::arena_cap::arena_cap_enabled(module) {
            for base in ["sysinfo", "read", "close"] {
                imports.push(self.libc_import(base, "_main"));
            }
        }
        // bug-1786: the terminal stop and continue handlers.
        if plan::installs_term_job_control(module) {
            for base in ["raise", "tcgetattr", "tcsetattr", "__errno_location"] {
                imports.push(self.libc_import(base, "_main"));
            }
            if !self.abi.raw_write {
                imports.push(self.libc_import("write", "_main"));
            }
            imports.push(PlatformImport {
                library: self.libpthread().to_string(),
                symbol: "pthread_sigmask".to_string(),
                required_by: "_main".to_string(),
            });
        }
        imports
    }

    pub(crate) fn entry_error_imports(&self, module: &NirModule) -> Vec<PlatformImport> {
        if module.entry.is_none() || self.abi.raw_write {
            return Vec::new();
        }
        vec![self.libc_import("write", "_main")]
    }

    pub(crate) fn program_exit_imports(&self, required_by: &str) -> Vec<PlatformImport> {
        if self.abi.raw_exit {
            // bug-71: a backend that exits via the raw `exit_group` syscall in
            // `emit_program_exit` emits no `bl _exit` and no relocation, so
            // importing libc `_exit` would declare a dead dynamic symbol.
            return Vec::new();
        }
        vec![self.libc_import("_exit", required_by)]
    }

    pub(crate) fn link_imports(&self, required_by: &str) -> Vec<PlatformImport> {
        // glibc ≥ 2.34 folds `dlopen`/`dlsym` into libc (plan-linker.md §3.1).
        vec![
            self.libc_import("dlopen", required_by),
            self.libc_import("dlsym", required_by),
        ]
    }

    pub(crate) fn native_call_imports(
        &self,
        target: &str,
        required_by: &str,
    ) -> Vec<PlatformImport> {
        // toString needs no import: every formatter (Integer, Fixed, and the
        // Float `%.*f` renderer, `float_format.rs`) is in-tree.
        // Every Float `math::` transcendental, `pow`, `atan2`, `tan`, and the
        // `Float MOD` (`fmod`) now lower to in-tree NEON/GPR kernels
        // (plan-01-libm-kernels), so no `math.*` row imports libm any more — a
        // Linux executable can drop `libm.so` from its needed-library set.
        // The PCG64 RNG seeds itself from the OS entropy pool at program startup;
        // `getentropy` lives in libc, not libm.
        //
        // This arm is unconditional — every Linux backend declares the import,
        // including x86-64, and that is the pre-refactor behavior on all three.
        // Note the seed itself is drawn by the program entry's `seed_rng` block
        // through `platform.emit_random_bytes` (`entry_and_arena.rs`), which on
        // x86-64 is the raw `getrandom` syscall — so whether this particular
        // import is actually referenced there is a pre-existing question in the
        // bug-71 family, deliberately left unchanged here: bug-321 is a pure
        // reorganization and may not alter a single emitted byte.
        if matches!(target, "math.rand" | "math.seed") {
            return vec![self.libc_import("getentropy", required_by)];
        }
        Vec::new()
    }

    pub(crate) fn runtime_imports(&self, spec: &RuntimeHelperSpec) -> Vec<PlatformImport> {
        // Every import in this table is attributed to the helper's code unit
        // by its runtime symbol, derived once here (bug-329).
        let required_by = runtime::symbol_for_call(spec.helper, spec.call);
        let required_by = required_by.as_str();
        // plan-15: the stdin broadcast log helpers are shared by every stdin
        // builtin and reference these libc symbols; every triggering spec pulls
        // them in so the merged import table always resolves them.
        let stdin_broadcast_imports = |imports: &mut Vec<PlatformImport>| {
            for name in [
                "read",
                "__errno_location",
                "malloc",
                "free",
                "pthread_mutex_lock",
                "pthread_mutex_unlock",
                "pthread_cond_wait",
                "pthread_cond_broadcast",
                "pthread_mutex_init",
                "pthread_cond_init",
            ] {
                imports.push(self.libc_import(name, required_by));
            }
        };
        // `write` is a libc PLT call on aarch64/riscv64 and a raw syscall on
        // x86-64 (bug-79.4); every helper that writes consults this.
        let write_import = |imports: &mut Vec<PlatformImport>| {
            if !self.abi.raw_write {
                imports.push(self.libc_import("write", required_by));
            }
        };
        // bug-467: every helper below whose emission contains a write to the
        // process's own stdout/stderr — the `io::` write family directly, and
        // every call that pulls in the shared stdout drain (`uses_stdout_buffer`
        // in `engine::builder`) — classifies its own `EPIPE` and restores
        // SIGPIPE's default disposition before re-raising it, so that
        // `prog | head` still ends the way a CLI is expected to end despite the
        // process-wide `SIG_IGN` the entry now installs. Those blocks reference
        // `signal`/`raise`, and (except where `write` is a raw syscall returning
        // `-errno`) the errno accessor that classifies the failure. Attributed
        // here so the merged table always resolves them and no arm declares a
        // symbol its code unit never references.
        let mut sigpipe_imports = Vec::new();
        if matches!(
            spec.call,
            "io.print"
                | "io.write"
                | "io.printError"
                | "io.writeError"
                | "io.flush"
                | "io.setBuffered"
                | "io.readLine"
                | "io.input"
                | "io.readRaw"
                | "io.readScalar"
                | "io.readGrapheme"
                | "io.readKey"
        ) {
            sigpipe_imports.push(self.libc_import("signal", required_by));
            sigpipe_imports.push(self.libc_import("raise", required_by));
            if !self.abi.raw_write {
                sigpipe_imports.push(self.libc_import("__errno_location", required_by));
            }
        }
        let mut imports = sigpipe_imports;
        imports.extend(match spec.call {
            "crypto.randomBytes" => vec![self.libc_import("getentropy", required_by)],
            // `canvas.frameNanos` (plan-155-B): the same clock body as monotonicNanos.
            "datetime.nowNanos" | "datetime.monotonicNanos" | "canvas.frameNanos" => {
                vec![self.libc_import("clock_gettime", required_by)]
            }
            "datetime.localOffset" => vec![
                self.libc_import("tzset", required_by),
                self.libc_import("localtime_r", required_by),
            ],
            // The `app` title members: the title lock around the process-global
            // title pointer, and (setTitle) the heap copy of the new title.
            "app.setTitle" => [
                "malloc",
                "free",
                "pthread_mutex_lock",
                "pthread_mutex_unlock",
            ]
            .iter()
            .map(|name| self.libc_import(name, required_by))
            .collect(),
            // bug-965: `setMode`'s GTK reconcile handshake — the worker waits on an
            // unnamed semaphore the main-loop idle posts. pthread-family, so it
            // resolves where this backend's glibc puts pthread (`libpthread`).
            "app.setMode" => ["sem_init", "sem_wait", "sem_post", "sem_destroy"]
                .iter()
                .map(|symbol| PlatformImport {
                    library: self.libpthread().to_string(),
                    symbol: (*symbol).to_string(),
                    required_by: required_by.to_string(),
                })
                .collect(),
            "app.getTitle" => ["pthread_mutex_lock", "pthread_mutex_unlock"]
                .iter()
                .map(|name| self.libc_import(name, required_by))
                .collect(),
            "os.getEnv" | "os.getEnvOr" | "os.hasEnv" => {
                vec![self.libc_import("getenv", required_by)]
            }
            "os.setEnv" => vec![
                self.libc_import("setenv", required_by),
                self.libc_import("__errno_location", required_by),
            ],
            "os.unsetEnv" => vec![self.libc_import("unsetenv", required_by)],
            "os.environ" => vec![self.libc_import("environ", required_by)],
            "os.pid" => vec![self.libc_import("getpid", required_by)],
            "os.cpuCount" => vec![self.libc_import("sysconf", required_by)],
            "os.version" => vec![self.libc_import("uname", required_by)],
            "os.uptime" => vec![self.libc_import("sysinfo", required_by)],
            "os.isAdmin" => vec![self.libc_import("geteuid", required_by)],
            "os.hostName" => vec![self.libc_import("gethostname", required_by)],
            "os.userName" => vec![
                self.libc_import("getuid", required_by),
                self.libc_import("getpwuid", required_by),
            ],
            // plan-157-B/C: `HOME`/`XDG_*` through `getenv`, then the `passwd`
            // fallback; each call's internal `*Base` twin needs the same.
            "os.appDataPath"
            | "os.appCachePath"
            | "os.appDataPathBase"
            | "os.appCachePathBase"
            | "os.userHomePath"
            | "os.userHomePathBase" => vec![
                self.libc_import("getenv", required_by),
                self.libc_import("getuid", required_by),
                self.libc_import("getpwuid", required_by),
            ],
            // plan-157-C: the Documents lookup also reads `user-dirs.dirs`.
            "os.userDocumentsPath" | "os.userDocumentsPathBase" => vec![
                self.libc_import("getenv", required_by),
                self.libc_import("getuid", required_by),
                self.libc_import("getpwuid", required_by),
                self.libc_import("open", required_by),
                self.libc_import("read", required_by),
                self.libc_import("close", required_by),
                self.libc_import("__errno_location", required_by),
            ],
            // plan-55-B: `os.appResourcePath` reuses the `readlink("/proc/self/exe")`
            // acquisition, so it needs the same import.
            "os.executablePath" | "os.appResourcePath" => {
                vec![self.libc_import("readlink", required_by)]
            }
            "io.print" | "io.write" | "io.printError" | "io.writeError" => {
                let mut imports = Vec::new();
                write_import(&mut imports);
                imports
            }
            // `io.flush` is drain-only since plan-14-A (`lower_io_flush_helper`
            // calls STDOUT_DRAIN and never fsyncs / reads errno), so it needs no
            // libc import of its own — the drain's `write` comes from the
            // io.print arm. The old `fsync`+`__errno_location` imports were dead
            // (bug-71, bug-117).
            "io.flush" => Vec::new(),
            "io.input" | "io.readLine" | "io.readRaw" | "io.readScalar" | "io.readGrapheme"
            | "io.readKey" => {
                let mut imports = vec![self.libc_import("read", required_by)];
                // bug-699: the timed wait (`poll` until a monotonic deadline) every
                // reader runs before each source read.
                imports.push(self.libc_import("poll", required_by));
                imports.push(self.libc_import("clock_gettime", required_by));
                if spec.call == "io.input" {
                    // The prompt echo.
                    write_import(&mut imports);
                    imports.push(self.libc_import("fsync", required_by));
                    imports.push(self.libc_import("__errno_location", required_by));
                    // bug-1114: `io::input` configures the terminal for its read
                    // (`IUTF8`, so Backspace erases a whole character) and restores
                    // it; bug-149: with `term::` active it also restores cooked
                    // mode for the read then re-enters raw. Both are libc calls on
                    // every backend, unlike `write`.
                    imports.push(self.libc_import("tcgetattr", required_by));
                    imports.push(self.libc_import("tcsetattr", required_by));
                    // bug-699: every keystroke reader asks once what standard
                    // input is (a keyboard or data).
                    imports.push(self.libc_import("isatty", required_by));
                } else {
                    imports.push(self.libc_import("isatty", required_by));
                    imports.push(self.libc_import("tcgetattr", required_by));
                    imports.push(self.libc_import("tcsetattr", required_by));
                    // bug-62: the read helpers' EINTR guard re-reads errno through
                    // the accessor to retry a blocking read interrupted by a signal.
                    // `read` goes through libc on every backend (only `write` is
                    // ever a raw syscall), so the guard needs the accessor here
                    // too; without it a pure-`io::` program (no fs/net) could not
                    // distinguish EINTR and would hard-error on it.
                    imports.push(self.libc_import("__errno_location", required_by));
                }
                stdin_broadcast_imports(&mut imports);
                imports
            }
            "io.isInputTerminal" | "io.isOutputTerminal" | "io.isErrorTerminal" => {
                vec![self.libc_import("isatty", required_by)]
            }
            // `term::on` also drives stdin into single-key (cbreak) mode and
            // `term::off` restores the saved cooked discipline (bug-149), so both
            // pull in the terminal-control libc symbols on top of `write`. Those
            // `isatty`/`tcgetattr`/`tcsetattr`/`ioctl` calls are libc calls on
            // every backend; only `write` is ever a raw syscall (bug-79.4).
            // plan-35-B: `term::on` also sizes the shadow grid via the TIOCGWINSZ
            // ioctl; the drawing calls now mutate the in-memory grid (no ANSI, no
            // write); only `term::sync`'s batched present writes to stdout.
            "term.on" => {
                let mut imports = Vec::new();
                write_import(&mut imports);
                imports.extend([
                    self.libc_import("isatty", required_by),
                    self.libc_import("tcgetattr", required_by),
                    self.libc_import("tcsetattr", required_by),
                    self.libc_import("ioctl", required_by),
                ]);
                imports
            }
            "term.off" => {
                let mut imports = Vec::new();
                write_import(&mut imports);
                imports.push(self.libc_import("tcsetattr", required_by));
                imports
            }
            // The drawing calls mutate the in-memory shadow grid only — no ANSI,
            // no syscall, nothing to import. Spelled out rather than left to the
            // catch-all so the shadow-grid contract is visible here.
            "term.setForeground" | "term.setBackground" | "term.setBold" | "term.setUnderline"
            | "term.showCursor" | "term.hideCursor" | "term.clear" | "term.moveTo"
            | "term.drawHLine" | "term.drawVLine" | "term.drawBox" | "term.fillRect"
            | "term.drawText" | "term.drawGlyph" => Vec::new(),
            // `term::sync` presents the grid with `write` and re-reads the
            // terminal size via libc `ioctl` to detect a resize.
            "term.sync" => {
                let mut imports = Vec::new();
                write_import(&mut imports);
                imports.push(self.libc_import("ioctl", required_by));
                // bug-410: the present-write loop retries EINTR (a signal mid-frame)
                // by re-reading `errno` through the accessor — exactly as the read
                // helpers do (bug-62). A libc `write` backend (aarch64/riscv64) needs
                // the import to classify EINTR; x86-64's raw `svc` write returns
                // `-errno` directly, so it needs no accessor (mirrors `write_import`).
                // `symbols.rs` force-pulls this arm whenever any `term::` helper is
                // used, so `term::off`/auto-restore's reuse of the present is covered.
                if !self.abi.raw_write {
                    imports.push(self.libc_import("__errno_location", required_by));
                }
                imports
            }
            "term.terminalSize" => vec![self.libc_import("ioctl", required_by)],
            // plan-94-B. `write` for the 1000/1002/1006 mode set/reset,
            // `clock_gettime` for the ring's event stamp, `getenv` for the
            // `MFB_MOUSE_INJECT` test affordance. `pollMouse` reads the clock too
            // (it measures every candidate against one "now") but emits no ANSI
            // and reads no environment.
            //
            // bug-669: `poll` on every mouse member, because a mouse program's
            // `io::` reads carry the decoder's escape-delay wait, and a program
            // may read keys without a timeout.
            "term.enableMouse" => vec![
                self.libc_import("write", required_by),
                self.libc_import("clock_gettime", required_by),
                self.libc_import("getenv", required_by),
                self.libc_import("poll", required_by),
            ],
            // bug-1015: `pollMouse` decodes the input already waiting before it
            // dequeues, through the readers' source read (`read`, EINTR-checked).
            //
            // bug-1099: a console `term.pollMouse` is a stdin reader like an `io`
            // reader, so it also carries the broadcast log's imports.
            "term.pollMouse" | "canvas.pollMouseRaw" => {
                let mut imports = vec![
                    self.libc_import("clock_gettime", required_by),
                    self.libc_import("poll", required_by),
                    self.libc_import("read", required_by),
                    self.libc_import("__errno_location", required_by),
                ];
                if spec.call == "term.pollMouse" {
                    stdin_broadcast_imports(&mut imports);
                }
                imports
            }
            // plan-94-D: the canvas members reach the same ring and clock.
            "canvas.enableMouse" => vec![
                self.libc_import("clock_gettime", required_by),
                self.libc_import("getenv", required_by),
                self.libc_import("poll", required_by),
            ],
            // plan-148-C: fontconfig arrives through `dlopen`/`dlsym`, never a
            // DT_NEEDED — a canvas program must still start without it.
            "canvas.systemFontTable" => ["dlopen", "dlsym", "strlen", "strcmp", "memcpy"]
                .into_iter()
                .map(|symbol| self.libc_import(symbol, required_by))
                .collect(),
            "fs.exists" => vec![self.libc_import("access", required_by)],
            "fs.fileExists" | "fs.directoryExists" => vec![self.libc_import("stat", required_by)],
            "fs.currentDirectory" => vec![self.libc_import("getcwd", required_by)],
            "fs.tempDirectory" => vec![self.libc_import("getenv", required_by)],
            "fs.setCurrentDirectory" => vec![
                self.libc_import("chdir", required_by),
                self.libc_import("__errno_location", required_by),
            ],
            "fs.deleteFile" => vec![
                self.libc_import("unlink", required_by),
                self.libc_import("__errno_location", required_by),
            ],
            "fs.createDirectory" => vec![
                self.libc_import("mkdir", required_by),
                self.libc_import("__errno_location", required_by),
            ],
            // bug-694 C5: `stat` tells an existing final directory from a file.
            "fs.createDirectories" => vec![
                self.libc_import("mkdir", required_by),
                self.libc_import("__errno_location", required_by),
                self.libc_import("stat", required_by),
            ],
            "fs.deleteDirectory" => vec![
                self.libc_import("rmdir", required_by),
                self.libc_import("__errno_location", required_by),
            ],
            "fs.listDirectory" => vec![
                self.libc_import("opendir", required_by),
                self.libc_import("readdir", required_by),
                self.libc_import("closedir", required_by),
                self.libc_import("__errno_location", required_by),
            ],
            "fs.open"
            | "fs.openFile"
            | "fs.openFileNoFollow"
            | "fs.openWithin"
            | "fs.createTempFile"
            | "fs.readText"
            | "fs.readBytes"
            | "fs.writeText"
            | "fs.writeBytes"
            | "fs.writeTextAtomic"
            | "fs.writeBytesAtomic"
            | "fs.appendText"
            | "fs.appendBytes"
            | "fs.readAll"
            | "fs.readAllBytes"
            | "fs.writeAll"
            | "fs.writeAllBytes"
            | "fs.close"
            | "fs.setBuffered"
            | "fs.isBuffered"
            | "fs.flush"
            | "fs.eof"
            | "fs.size"
            | "fs.readBytesAt"
            | "fs.seek"
            | "fs.readLineRaw"
            | "fs.openData"
            | "fs.openDataBytes" => {
                let mut imports = vec![
                    self.libc_import("open", required_by),
                    self.libc_import("read", required_by),
                ];
                write_import(&mut imports);
                imports.extend([
                    self.libc_import("close", required_by),
                    self.libc_import("fsync", required_by),
                    self.libc_import("lseek", required_by),
                    self.libc_import("__errno_location", required_by),
                ]);
                // `fs.createTempFile` draws its random suffix through
                // `platform.emit_random_bytes` — libc `getentropy` on
                // aarch64/riscv64, the raw `getrandom` syscall on x86-64, where
                // the import would be dead (bug-71).
                if matches!(spec.call, "fs.createTempFile") && !self.abi.raw_getrandom {
                    imports.push(self.libc_import("getentropy", required_by));
                }
                if matches!(spec.call, "fs.openData" | "fs.openDataBytes") {
                    // bug-809: openData's backing is `memfd_create`, issued through
                    // the libc `syscall` wrapper (glibc and musl both export it).
                    imports.push(self.libc_import("syscall", required_by));
                }
                if matches!(spec.call, "fs.openFileNoFollow" | "fs.openWithin") {
                    // bug-260/bug-259: openFileNoFollow/openWithin use openat2 via the libc
                    // `syscall` wrapper to reject symlinks (RESOLVE_NO_SYMLINKS).
                    imports.push(self.libc_import("syscall", required_by));
                }
                if matches!(spec.call, "fs.openWithin") {
                    // bug-259: openWithin canonicalizes its trusted root via realpath.
                    imports.push(self.libc_import("realpath", required_by));
                }
                if matches!(spec.call, "fs.writeTextAtomic" | "fs.writeBytesAtomic") {
                    imports.push(self.libc_import("mkstemps", required_by));
                    imports.push(self.libc_import("rename", required_by));
                    // bug-63: the atomic-write failure tails unlink the leftover
                    // temp file, so the helper needs the `unlink` wrapper too.
                    imports.push(self.libc_import("unlink", required_by));
                }
                imports
            }
            "fs.canonicalPath" | "fs.isWithin" => vec![
                self.libc_import("realpath", required_by),
                self.libc_import("__errno_location", required_by),
            ],
            // bug-176 C: the resource-plane ops (transfer/accept/emitResource/
            // readResource) run on the pthread mutex/cond queues just like send/
            // receive, so they must declare the full pthread import set too. They
            // were omitted here; only masked because any transfer/accept program
            // also calls thread.start (which pulled them in, deduplicated).
            "thread.openStdIn" | "thread.closeStdIn" => {
                let mut imports = Vec::new();
                stdin_broadcast_imports(&mut imports);
                imports
            }
            // plan-99: `os::sleep` carries BOTH sleep branches in one body — the
            // main-thread relative `nanosleep` and the worker's cancellation-aware
            // condvar wait — so it declares the libc sleep AND the subset of the
            // pthread set that wait touches. The rest of the thread set is pulled
            // by `thread.start` in any program that actually spawns a worker.
            "os.sleep" => {
                let mut imports = vec![self.libc_import("nanosleep", required_by)];
                imports.extend(
                    [
                        "pthread_mutex_lock",
                        "pthread_mutex_unlock",
                        "pthread_cond_timedwait",
                        "clock_gettime",
                    ]
                    .into_iter()
                    .map(|symbol| PlatformImport {
                        library: self.libpthread().to_string(),
                        symbol: symbol.to_string(),
                        required_by: required_by.to_string(),
                    }),
                );
                imports
            }
            // plan-98-D Phase 2: the graphics thread. A smaller set than `thread::`'s
            // — the render loop has no message queue, no timed wait and no detach.
            "canvas.startGraphics"
            | "canvas.signalRedraw"
            | "canvas.waitForRedraw"
            | "canvas.frameDone"
            | "canvas.notePresent"
            | "canvas.frameCounters"
            | "canvas.awaitPickup"
            | "canvas.syncFrame"
            | "canvas.setSyncMode"
            | "canvas.setGpuMode"
            | "canvas.metalAvailable"
            | "canvas.vulkanReady"
            | "canvas.vulkanBuild"
            | "canvas.vulkanDrawScene"
            | "canvas.metalReady"
            | "canvas.metalBuild"
            | "canvas.metalDrawScene"
            | "canvas.useGpu"
            | "canvas.surfaceWidth"
            | "canvas.surfaceHeight" => [
                "pthread_create",
                "pthread_attr_init",
                "pthread_attr_setstacksize",
                "pthread_join",
                "pthread_mutex_init",
                "pthread_mutex_lock",
                "pthread_mutex_unlock",
                "pthread_cond_init",
                "pthread_cond_wait",
                "pthread_cond_signal",
                "pthread_cond_broadcast",
                // plan-155-C: `canvas::awaitPickup`'s display floor is a timed wait.
                "pthread_cond_timedwait",
                // bug-996: the Vulkan builder thread is never joined.
                "pthread_detach",
            ]
            .into_iter()
            .map(|symbol| PlatformImport {
                library: self.libpthread().to_string(),
                symbol: symbol.to_string(),
                required_by: required_by.to_string(),
            })
            // ... on a deadline read from `CLOCK_REALTIME`.
            .chain(std::iter::once(
                self.libc_import("clock_gettime", required_by),
            ))
            .chain(
                // plan-98-F: the Vulkan loader arrives through `dlopen`/`dlsym`, never
                // a DT_NEEDED on libvulkan — a canvas program must still exec on a
                // machine with no Vulkan installed, the same rule `audio` follows for
                // libasound (plan-33-C §3.1). Declared for the whole canvas-graphics
                // set rather than only for `vulkanReady`: the merged table dedups,
                // and scoping it tighter would mean re-deriving which member reaches
                // the loader every time the renderer grows.
                ["dlopen", "dlsym"]
                    .into_iter()
                    .map(|symbol| self.libc_import(symbol, required_by)),
            )
            .collect(),
            "thread.start"
            | "thread.isRunning"
            | "thread.waitFor"
            | "thread.cancel"
            | "thread.drop"
            | "thread.send"
            | "thread.poll"
            | "thread.read"
            | "thread.receive"
            | "thread.emit"
            | "thread.isCancelled"
            | "thread.transferResource"
            | "thread.acceptResource"
            | "thread.emitResource"
            | "thread.readResource" => [
                "pthread_create",
                "pthread_attr_init",
                "pthread_attr_setstacksize",
                "pthread_detach",
                "pthread_join",
                "pthread_mutex_init",
                "pthread_mutex_lock",
                "pthread_mutex_unlock",
                "pthread_cond_init",
                "pthread_cond_wait",
                "pthread_cond_timedwait",
                "pthread_cond_signal",
                "pthread_cond_broadcast",
                "clock_gettime",
            ]
            .into_iter()
            .map(|symbol| PlatformImport {
                library: self.libpthread().to_string(),
                symbol: symbol.to_string(),
                required_by: required_by.to_string(),
            })
            // plan-156-A: the control block, its block-arena state, the worker's
            // arena-state block and the thread table's slot array live in the heap.
            .chain(
                ["malloc", "free"]
                    .into_iter()
                    .map(|symbol| self.libc_import(symbol, required_by)),
            )
            .collect(),
            call if call.starts_with("audio.") => {
                // The Linux audio backend resolves libasound.so.2 at first use
                // via dlopen/dlsym (never a DT_NEEDED — plan-33-C §3.1), so a
                // binary that mentions `audio` still execs where alsa-lib is
                // absent. `free` releases device-hint strings; `clock_gettime`
                // bounds a timed read; the state page is mmap/munmap'd.
                ["dlopen", "dlsym", "free", "clock_gettime", "mmap", "munmap"]
                    .into_iter()
                    .map(|symbol| self.libc_import(symbol, required_by))
                    .collect()
            }
            call if crate::codegen::registry::registry().owning_package(call)
                == Some("process")
                || call == "process.__drop" =>
            {
                // plan-90: fork/exec/pipe/wait + the errno accessor. Over-importing
                // is harmless (the merged table dedups). `_exit` is spelled without
                // the leading underscore macOS uses.
                // The process helpers call libc `write` directly (the exec-failure
                // self-pipe report), so `write` is NOT filtered here the way the
                // raw-syscall net write path filters it. `pipe2` (not `pipe`): the
                // stdio pipes are created O_CLOEXEC (bug-499).
                let mut imports = [
                    "pipe2", "fork", "dup2", "execvp", "close", "waitpid", "kill", "read", "write",
                    "fcntl", "poll", "signal", "_exit", "chdir", "setenv", "unsetenv",
                ]
                .iter()
                .map(|base| self.libc_import(base, required_by))
                .collect::<Vec<_>>();
                imports.push(self.libc_import("__errno_location", required_by));
                // `environ` (a data global): spawnEnv's parent reads it to build the
                // child's environment, and its fork child repoints it (bug-1608).
                imports.push(self.libc_import("environ", required_by));
                // bug-1613: every spawn blocks the handled signals around its
                // `fork` with `pthread_sigmask` (libpthread on glibc, which also
                // exports it from libc only from 2.32; libc on musl).
                imports.push(PlatformImport {
                    library: self.libpthread().to_string(),
                    symbol: "pthread_sigmask".to_string(),
                    required_by: required_by.to_string(),
                });
                // bug-474: `detach` alone spawns the per-child reaper thread
                // (`_mfb_rt_process_reaper`), so only it pulls pthread — the rest of
                // the package stays libc-only. On musl these resolve out of libc.
                if call == "process.detach" {
                    imports.extend(["pthread_create", "pthread_detach"].into_iter().map(
                        |symbol| PlatformImport {
                            library: self.libpthread().to_string(),
                            symbol: symbol.to_string(),
                            required_by: required_by.to_string(),
                        },
                    ));
                }
                imports
            }
            // plan-110-B: `tcp` lowers through net's emitters, so it needs the same
            // libc symbols and the same errno accessor.
            call if matches!(
                crate::codegen::registry::registry().owning_package(call),
                Some("net") | Some("tcp") | Some("udp")
            ) =>
            {
                // bug-300 E10: where `emit_write` is a raw syscall the net write
                // helper derives errno from the negated raw return (bug-109), so
                // the libc `write` PLT symbol is never referenced and importing
                // it would leave an unreferenced dynsym entry. The shared symbol
                // list is right for the libc-`write` backends, so filter here
                // rather than there.
                // bug-499: Linux accepts with `accept4(..., SOCK_CLOEXEC)`, so the
                // shared list's `accept` is rewritten to the symbol actually
                // referenced (macOS keeps `accept` + an fcntl fallback).
                let mut imports = plan::net_libc_symbols(call)
                    .iter()
                    .filter(|base| !(self.abi.raw_write && **base == "write"))
                    .map(|base| if *base == "accept" { "accept4" } else { base })
                    .map(|base| self.libc_import(base, required_by))
                    .collect::<Vec<_>>();
                if let Some(receive) = plan::net_ping_receive_symbol(call, false) {
                    imports.push(self.libc_import(receive, required_by));
                }
                imports.push(self.libc_import("__errno_location", required_by));
                imports
            }
            call if call == "crypto.generate"
                || call == "crypto.sign"
                || call == "crypto.verify" =>
            {
                // The clean-room NIST-EC `crypto.generate`/`sign`/`verify` AbiFunctions
                // resolve libcrypto at load time via dlopen/dlsym (no deprecated OpenSSL
                // calls on any version).
                vec![
                    self.libc_import("dlopen", required_by),
                    self.libc_import("dlsym", required_by),
                ]
            }
            // `resolve_func` sees only surface member names, so every `os_alias`
            // code form has to be named here explicitly.
            call if crate::codegen::registry::registry().owning_package(call) == Some("tls")
                || call == "tls.closeListener"
                || call == "tls.localAddressListener" =>
            {
                // The TLS backend resolves OpenSSL at load time via dlopen/dlsym;
                // tls.connect/listen also open the TCP socket themselves, and
                // every helper can report errno-derived failures.
                let mut imports = vec![
                    self.libc_import("dlopen", required_by),
                    self.libc_import("dlsym", required_by),
                    self.libc_import("__errno_location", required_by),
                ];
                if matches!(
                    call,
                    "tls.connect"
                        | "tls.close"
                        | "tls.listenKey"
                        | "tls.accept"
                        | "tls.closeListener"
                ) {
                    imports.push(self.libc_import("close", required_by));
                }
                // plan-110-D: the endpoint queries reuse the `net` address emitter
                // (the TLS record keeps the fd in the canonical handle slot), so
                // they need its syscalls and the numeric-host formatter.
                if matches!(
                    call,
                    "tls.localAddress" | "tls.localAddressListener" | "tls.remoteAddress"
                ) {
                    imports.extend([
                        self.libc_import("getsockname", required_by),
                        self.libc_import("getpeername", required_by),
                        self.libc_import("inet_ntop", required_by),
                    ]);
                }
                // plan-110-D: the timeout setters likewise reuse `net`'s emitter,
                // which is a plain SO_RCVTIMEO/SO_SNDTIMEO setsockopt on the
                // descriptor the TLS record already holds.
                if matches!(call, "tls.setReadTimeout" | "tls.setWriteTimeout") {
                    imports.push(self.libc_import("setsockopt", required_by));
                }
                if call == "tls.connect" {
                    // getaddrinfo..connect open the socket; fcntl/poll/getsockopt
                    // bound the TCP connect by timeoutMs (non-blocking connect +
                    // poll); setsockopt sets SO_*TIMEO to bound the handshake.
                    for base in [
                        "getaddrinfo",
                        "freeaddrinfo",
                        "socket",
                        "connect",
                        "fcntl",
                        "poll",
                        "getsockopt",
                        "setsockopt",
                    ] {
                        imports.push(self.libc_import(base, required_by));
                    }
                }
                if call == "tls.listenKey" {
                    // Resolve, bind, and listen the server socket
                    // (SO_REUSEADDR via setsockopt), mirroring net::listenTcp.
                    for base in [
                        "getaddrinfo",
                        "freeaddrinfo",
                        "socket",
                        "bind",
                        "listen",
                        "setsockopt",
                    ] {
                        imports.push(self.libc_import(base, required_by));
                    }
                }
                if call == "tls.accept" {
                    // accept4(SOCK_CLOEXEC) the inbound connection (bug-499); poll
                    // bounds the wait when timeoutMs > 0. A bounded handshake runs
                    // non-blocking (fcntl) against a clock_gettime deadline, polling
                    // for the time left (bug-739).
                    for base in ["accept4", "poll", "fcntl", "clock_gettime"] {
                        imports.push(self.libc_import(base, required_by));
                    }
                }
                if call == "tls.poll" {
                    // plan-76-B: SSL_pending fast-path (dlsym, above) + poll(fd) for
                    // the raw-readable fallback and its EINTR retry. bug-1606: a
                    // readable fd is probed with one non-blocking SSL_peek (fcntl),
                    // and a positive timeout resumes against a clock_gettime deadline.
                    for base in ["poll", "fcntl", "clock_gettime"] {
                        imports.push(self.libc_import(base, required_by));
                    }
                }
                imports
            }
            _ => Vec::new(),
        });
        // bug-701: the path classifier (`gen_classify`) the host-error mapping
        // calls; it is emitted as its own code unit wherever such a member is.
        if spec
            .call
            .strip_prefix("fs.")
            .is_some_and(crate::codegen::builtins::fs::gen_classify::member_classifies_paths)
        {
            imports.push(self.libc_import("stat", required_by));
            imports.push(self.libc_import("access", required_by));
        }
        imports
    }
}
