//! The `windows-x86_64` native backend (plan-47-B Phase 2 / plan-47-D).
//!
//! Registered and — as of the 47-D machine floor — **executable** for the
//! console runtime subset it advertises: a program using only integers, strings,
//! collections (and, as later sub-plans land, `io`/fs/…) builds to a PE32+
//! `.exe` that runs on Windows. The Win64 ABI + PE writer are plan-47-B/47-C; this
//! module wires them together and installs the Win32 machine floor
//! (`code.rs`/`plan.rs`).

use crate::ir::IrProject;
use crate::os;
use crate::target::shared::{lower, validate};
use crate::target::{BackendCapabilities, BuildTarget, NativeBackend, NativeBuildMode};
use std::path::{Path, PathBuf};

pub(crate) mod app;
pub(crate) mod code;
pub(crate) mod plan;

pub(crate) static BACKEND: Backend = Backend;

pub(crate) struct Backend;

/// The runtime-call surface this backend supports. The console-output family
/// (47-D-full) rides `emit_write` (GetStdHandle + WriteFile). Any not-yet-listed
/// `io`/fs/net/… helper is rejected at `validate_capabilities` rather than
/// building a broken `.exe`; each later sub-plan (F, G, …) adds its calls here.
const RUNTIME_CALLS: &[&str] = &[
    "io.print",
    "io.write",
    "io.printError",
    "io.writeError",
    // plan-66 A/B/C/D advertising, dropped by the same stale main→P-66 merge that
    // dropped the Phase-E fs block (the code.rs/shared impls survived, so these
    // box-proven calls were being rejected at validate_capabilities); restored.
    // Phase A — datetime.
    "datetime.monotonicNanos",
    "datetime.nowNanos",
    "datetime.localOffset",
    // Phase B — os.
    "os.name",
    "os.arch",
    "os.pid",
    "os.sleep",
    "os.cpuCount",
    "os.getEnv",
    "os.getEnvOr",
    "os.hasEnv",
    "os.setEnv",
    "os.unsetEnv",
    "os.environ",
    "os.args",
    "os.prog",
    "os.hostName",
    "os.userName",
    "os.executablePath",
    // bug-454: `os.appResourcePath` shares `os.executablePath`'s acquisition
    // (`GetModuleFileNameW` via `emit_os_wide_string`) and was the ONE call
    // macos-aarch64 and linux-* both advertise that this list omitted.
    "os.appResourcePath",
    // plan-157-B: `SHGetKnownFolderPath` via `emit_os_wide_string`.
    "os.appDataPath",
    "os.appCachePath",
    "os.userHomePath",
    "os.userDocumentsPath",
    "os.version",
    "os.uptime",
    "os.isAdmin",
    // Phase C — io console input + buffering.
    "io.input",
    "io.readLine",
    "io.readRaw",
    "io.readScalar",
    "io.readGrapheme",
    "io.readKey",
    "io.flush",
    "io.isBuffered",
    "io.setBuffered",
    // Phase D — term styling / TUI.
    "term.on",
    "term.off",
    "term.isOn",
    "term.setForeground",
    "term.setBackground",
    "term.setBold",
    "term.setUnderline",
    "term.getForeground",
    "term.getBackground",
    "term.getBold",
    "term.getUnderline",
    "term.showCursor",
    "term.hideCursor",
    "term.clear",
    "term.moveTo",
    "term.sync",
    // The draw helpers lower through the shared console cell-grid path (they only
    // mutate the back buffer; `term.sync` presents it), so console builds get them
    // for free. In app/GUI mode the GDI grid has no cell buffer, so the app backend
    // raises `ErrUnsupported` instead (see `app::emit_app_term_helper`).
    "term.drawHLine",
    "term.drawVLine",
    "term.drawBox",
    "term.fillRect",
    "term.drawText",
    "term.drawGlyph",
    // plan-98-A Phase 3 — app:: presentation mode. Windows already returned true
    // from `supports_app_mode` and built a real Win32 window, but advertised
    // neither `app.` call, so `validate_capabilities` rejected any Windows `--app`
    // program that touched `app::` ("native backend does not support runtime call
    // 'app.setMode'") — `Mode.None` and `Mode.Canvas` were both unreachable there.
    // Both members are the shared `abi_function` load/store of the presentation
    // slot; the Windows-specific part is the reconcile seam
    // (`app::emit_reconcile_seam`) that `setMode` appends.
    "app.getMode",
    "app.setMode",
    "app.setTitle",
    "app.getTitle",
    "app.setFullscreen",
    "app.getFullscreen",
    "app.shouldClose",
    // plan-98-B: the canvas:: scene surface.
    "canvas.present",
    "canvas.setGroup",
    "canvas.groupCount",
    "canvas.groupBytes",
    "canvas.groupResolve",
    "canvas.groupRevision",
    "canvas.groupItems",
    "canvas.groupItemsBlock",
    "canvas.groupBlockCount",
    "canvas.groupBlockItem",
    "canvas.groupBlockIsGroup",
    "canvas.itemImageShadow",
    "canvas.groupReclaim",
    "canvas.nextReclaimableGroup",
    "canvas.retiredItems",
    "canvas.groupSlots",
    "canvas.removeGroup",
    "canvas.presentLayers",
    "canvas.publishScene",
    "canvas.publishLayers",
    "canvas.blitSurface",
    "canvas.frameDone",
    "canvas.syncFrame",
    "canvas.setSyncMode",
    "canvas.surfaceWidth",
    "canvas.surfaceHeight",
    "canvas.displayMilliHz",
    "canvas.profileWord",
    "canvas.setDisplayOverride",
    "canvas.notePresent",
    "canvas.frameCounters",
    "canvas.pointerSnapshot",
    "canvas.publishPointer",
    "canvas.autoPublish",
    "canvas.autoWindowMs",
    "canvas.awaitPickup",
    "canvas.requireCanvasMode",
    "canvas.setGpuMode",
    "canvas.useGpu",
    "canvas.metalAvailable",
    "canvas.vulkanReady",
    "canvas.vulkanBuild",
    "canvas.vulkanDrawScene",
    "canvas.metalReady",
    "canvas.metalBuild",
    "canvas.metalDrawScene",
    "canvas.metalPresentScene",
    "canvas.vulkanPresentScene",
    "canvas.startGraphics",
    "canvas.signalRedraw",
    "canvas.waitForRedraw",
    "canvas.newSurface",
    "canvas.installedItems",
    "canvas.installedLayers",
    "canvas.publishHashes",
    "canvas.installedHashes",
    "canvas.createImage",
    "canvas.destroyImage",
    "canvas.imageHandle",
    "canvas.imageShadow",
    "canvas.imageWidthOf",
    "canvas.imageHeightOf",
    "canvas.shadowTexel",
    "canvas.fontFromBytes",
    "canvas.systemFontTable",
    "canvas.destroyFont",
    "canvas.fontHandle",
    "canvas.fontOpenHandle",
    "canvas.measureText",
    "canvas.caretStops",
    "canvas.fontRegistered",
    "canvas.fontBlobUnchecked",
    "canvas.faceAt",
    "canvas.fontByte",
    "canvas.fontLength",
    "canvas.getSize",
    "canvas.didResize",
    "canvas.frameNanos",
    "canvas.carriedHashes",
    "canvas.sceneUnchanged",
    "canvas.itemGeoHash",
    "canvas.sceneNamesGroups",
    "canvas.geoBuild",
    "canvas.geoSame",
    "canvas.itemHash",
    "canvas.sceneHashes",
    "canvas.sceneIdBits",
    "canvas.enableMouse",
    "canvas.pollMouseRaw",
    "canvas.getBytes",
    "canvas.setBytesRaw",
    "fs.exists",
    "fs.fileExists",
    "fs.directoryExists",
    // File reads (emit_open_file/read/close/seek over CreateFileW/ReadFile/
    // CloseHandle/SetFilePointerEx, open_flag_set's Windows arm, the GetLastError
    // fs error mapping). Box-verified: readText round-trips a file's exact bytes
    // and interleaves with io::print. (The read/write byte-count out-params are
    // DWORDs — emit_write/emit_read_file must zero the slot before the call.)
    "fs.readText",
    "fs.readBytes",
    "fs.writeText",
    "fs.writeBytes",
    "fs.appendText",
    "fs.appendBytes",
    "fs.deleteFile",
    "fs.createDirectory",
    "fs.setCurrentDirectory",
    "fs.currentDirectory",
    "fs.tempDirectory",
    "fs.deleteDirectory",
    "fs.listDirectory",
    "fs.canonicalPath",
    // File-resource surface.
    "fs.openFile",
    "fs.close",
    "fs.readAll",
    "fs.readAllBytes",
    "fs.readLine",
    "fs.eof",
    "fs.size",
    "fs.readBytesAt",
    "fs.seek",
    "fs.openData",
    "fs.openDataBytes",
    "fs.readLineRaw",
    "fs.writeAll",
    "fs.writeAllBytes",
    "fs.flush",
    // plan-66-E fs extras. NOTE: this block was dropped by a stale-merge conflict
    // resolution into the P-66 integration branch (the advertising vanished while
    // the plan.rs/code.rs/shared impls survived); restored here. `openFileNoFollow`
    // and `openWithin` are advertised in the no-symlink block below (they need the
    // GetFinalPathNameByHandleW verify).
    "fs.open",
    "fs.createDirectories",
    "fs.createTempFile",
    "fs.writeTextAtomic",
    "fs.writeBytesAtomic",
    "fs.setBuffered",
    "fs.isBuffered",
    "fs.isWithin",
    // plan-66-E whole-path no-symlink surface. CreateFileW follows reparse points,
    // so both enforce the no-symlink / containment guarantee AFTER the open via a
    // GetFinalPathNameByHandleW verify (emit_verify_nofollow / emit_verify_within).
    "fs.openFileNoFollow",
    "fs.openWithin",
    // Terminal queries (47-G).
    "io.isInputTerminal",
    "io.isOutputTerminal",
    "io.isErrorTerminal",
    "term.terminalSize",
    "term.measureText",
    "term.didResize",
    "term.enableMouse",
    "term.pollMouse",
    "thread.start",
    "thread.waitFor",
    "thread.send",
    "thread.receive",
    "thread.poll",
    "thread.isRunning",
    "thread.drop",
    "thread.cancel",
    "thread.isCancelled",
    "thread.emit",
    "thread.read",
    "thread.openStdIn",
    "thread.closeStdIn",
    "thread.transferResource",
    "thread.acceptResource",
    "thread.emitResource",
    "thread.readResource",
    // Networking (plan-47-I): the full net:: surface over Winsock2.
    "net.lookup",
    "tcp.connect",
    "tcp.connectAddr",
    "tcp.listen",
    "tcp.accept",
    "tcp.read",
    "tcp.write",
    "tcp.writeText",
    "tcp.poll",
    "tcp.pollList",
    "tcp.close",
    "tcp.localAddress",
    "tcp.remoteAddress",
    "tcp.setReadTimeout",
    "tcp.setWriteTimeout",
    "udp.bind",
    "udp.send",
    "udp.sendText",
    "udp.receive",
    "udp.poll",
    "udp.pollList",
    "udp.close",
    "udp.localAddress",
    "udp.setReadTimeout",
    "udp.setWriteTimeout",
    "net.ping",
    "net.pingAddr",
    // Crypto (plan-47-J): randomBytes over BCryptGenRandom, NIST-EC over CNG.
    "crypto.randomBytes",
    "crypto.generate",
    "crypto.sign",
    "crypto.verify",
    "crypto.hash",
    "big.fromInteger",
    "big.toInteger",
    "big.fromBytes",
    "big.toBytes",
    "big.compare",
    "big.equals",
    "big.isZero",
    "big.sign",
    "big.abs",
    "big.negate",
    "big.add",
    "big.subtract",
    "big.multiply",
    "big.sum",
    "big.product",
    "big.bitLength",
    "big.shiftLeft",
    "big.shiftRight",
    "big.testBit",
    "big.parse",
    "big.toString",
    "big.toRadixString",
    "big.divide",
    "big.remainder",
    "big.divMod",
    "big.pow",
    "big.gcd",
    "big.factorial",
    "big.modPow",
    "crypto.seal",
    "crypto.open",
    // TLS client + server over Schannel (plan-47-J).
    "tls.connect",
    "tls.connectAddr",
    "tls.read",
    "tls.write",
    "tls.writeText",
    "tls.poll",
    "tls.localAddress",
    "tls.localAddressListener",
    "tls.setReadTimeout",
    "tls.setWriteTimeout",
    "tls.remoteAddress",
    "tls.pollList",
    "tls.close",
    "tls.listenKey",
    "tls.accept",
    "tls.closeListener",
    // WASAPI audio (plan-66 G+H): the full audio:: surface over COM.
    "audio.devices",
    "audio.openOutput",
    "audio.openOutputDevice",
    "audio.openInput",
    "audio.openInputDevice",
    "audio.write",
    "audio.read",
    "audio.readTimeout",
    "audio.poll",
    "audio.pollTimeout",
    "audio.available",
    "audio.xruns",
    "audio.closeInput",
    "audio.closeOutput",
    // plan-90-D: the Windows process surface — lifecycle (CreateProcessA + 3 pipes),
    // I/O (WriteFile/ReadFile/PeekNamedPipe), signals & detach (TerminateProcess/
    // CloseHandle). plan-119-B adds `shell` over `cmd.exe /S /C`; plan-119-C adds
    // the four-argument `spawn` (`process.spawnEnv`) over `CreateProcessA`'s
    // `lpEnvironment`/`lpCurrentDirectory`.
    "process.spawn",
    "process.spawnEnv",
    "process.shell",
    "process.pid",
    "process.isRunning",
    "process.waitFor",
    "process.closeInput",
    "process.send",
    "process.sendTimeout",
    "process.sendBytes",
    "process.sendBytesTimeout",
    "process.receive",
    "process.receiveFrom",
    "process.receiveBytes",
    "process.receiveBytesFrom",
    "process.poll",
    "process.pollFrom",
    "process.signal",
    "process.didSignal",
    "process.detach",
    "process.__drop",
];

impl NativeBackend for Backend {
    fn target(&self) -> BuildTarget {
        BuildTarget {
            os: "windows".to_string(),
            arch: "x86_64".to_string(),
        }
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            runtime_calls: RUNTIME_CALLS,
        }
    }

    fn validate(&self, ir: &IrProject, packages: &[PathBuf]) -> Result<(), String> {
        validate::validate_project(ir, packages)
    }

    fn supports_app_mode(&self) -> bool {
        // plan-66-I/J: the Win32 transcript window (GUI-subsystem PE hosting the
        // program's console I/O).
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn write_executable(
        &self,
        project_dir: &Path,
        ir: &IrProject,
        packages: &[PathBuf],
        signing_metadata: Option<&crate::arch::image::ExecutableSigning>,
        build_mode: NativeBuildMode,
        app_icon: Option<&Path>,
        app_version: Option<&str>,
        _vendors_native_libraries: bool,
        stdin_log_cap: Option<u64>,
        debug: crate::codegen::debug::DebugOptions,
        progress: &dyn Fn(&str),
    ) -> Result<Vec<PathBuf>, String> {
        progress("lowering module");
        let module = lower_validated_module(
            ir,
            &self.target(),
            packages,
            build_mode,
            stdin_log_cap,
            debug,
        )?;
        progress("planning + regalloc");
        let native_plan = plan::lower_module(&module)?;
        native_plan.validate()?;
        os::windows::validate_native_object_plan(&native_plan)?;
        progress("emitting native code");
        let mut native_code = code::lower_module(&module, &native_plan, packages)?;
        native_code.validate()?;
        // plan-171-K: each label branch's rel8/rel32 form, chosen before the
        // position-independent two-pass encoder sizes it.
        crate::arch::x86_64::encode::relax_x86_branches(&mut native_code)?;
        progress("encoding image");
        let mut image = crate::arch::x86_64::encode::encode_win64(&native_code)?;
        image.signing_metadata = signing_metadata.cloned();
        image.debug_symbols = debug.enabled;
        progress("linking executable");
        // plan-66-I: app mode emits a GUI-subsystem PE; icon/version are threaded
        // toward the writer for the plan-66-K `.rsrc` resource section.
        let path = os::windows::write_linked_executable(
            project_dir,
            &ir.name,
            &image,
            build_mode.is_app(),
            app_icon,
            app_version,
        )?;
        Ok(vec![path])
    }

    fn write_nir(
        &self,
        project_dir: &Path,
        ir: &IrProject,
        packages: &[PathBuf],
        build_mode: NativeBuildMode,
        debug: crate::codegen::debug::DebugOptions,
    ) -> Result<PathBuf, String> {
        let module = lower_validated_module(ir, &self.target(), packages, build_mode, None, debug)?;
        let path = project_dir.join(format!("{}.nir", ir.name));
        std::fs::write(&path, module.to_json())
            .map_err(|err| format!("failed to write '{}': {err}", path.display()))?;
        Ok(path)
    }

    fn write_native_plan(
        &self,
        project_dir: &Path,
        ir: &IrProject,
        packages: &[PathBuf],
        build_mode: NativeBuildMode,
        debug: crate::codegen::debug::DebugOptions,
    ) -> Result<PathBuf, String> {
        let module = lower_validated_module(ir, &self.target(), packages, build_mode, None, debug)?;
        let native_plan = plan::lower_module(&module)?;
        native_plan.validate()?;
        let path = project_dir.join(format!("{}.nplan", ir.name));
        std::fs::write(&path, native_plan.to_json())
            .map_err(|err| format!("failed to write '{}': {err}", path.display()))?;
        Ok(path)
    }

    fn write_native_object_plan(
        &self,
        project_dir: &Path,
        ir: &IrProject,
        packages: &[PathBuf],
        build_mode: NativeBuildMode,
        debug: crate::codegen::debug::DebugOptions,
    ) -> Result<PathBuf, String> {
        let module = lower_validated_module(ir, &self.target(), packages, build_mode, None, debug)?;
        let native_plan = plan::lower_module(&module)?;
        os::windows::write_native_object_plan(project_dir, &ir.name, &native_plan)
    }

    fn write_native_code_plan(
        &self,
        project_dir: &Path,
        ir: &IrProject,
        packages: &[PathBuf],
        build_mode: NativeBuildMode,
        debug: crate::codegen::debug::DebugOptions,
    ) -> Result<PathBuf, String> {
        let module = lower_validated_module(ir, &self.target(), packages, build_mode, None, debug)?;
        let native_plan = plan::lower_module(&module)?;
        native_plan.validate()?;
        let native_code = code::lower_module(&module, &native_plan, packages)?;
        native_code.validate()?;
        let path = project_dir.join(format!("{}.ncode", ir.name));
        std::fs::write(&path, native_code.to_json())
            .map_err(|err| format!("failed to write '{}': {err}", path.display()))?;
        Ok(path)
    }

    fn write_mir(
        &self,
        project_dir: &Path,
        ir: &IrProject,
        packages: &[PathBuf],
        build_mode: NativeBuildMode,
        debug: crate::codegen::debug::DebugOptions,
    ) -> Result<PathBuf, String> {
        let module = lower_validated_module(ir, &self.target(), packages, build_mode, None, debug)?;
        let native_plan = plan::lower_module(&module)?;
        native_plan.validate()?;
        let mir = code::lower_module_mir(&module, &native_plan, packages)?;
        let path = project_dir.join(format!("{}.mir", ir.name));
        std::fs::write(&path, mir.to_json())
            .map_err(|err| format!("failed to write '{}': {err}", path.display()))?;
        Ok(path)
    }
}

fn lower_validated_module(
    ir: &IrProject,
    target: &BuildTarget,
    packages: &[PathBuf],
    build_mode: NativeBuildMode,
    stdin_log_cap: Option<u64>,
    debug: crate::codegen::debug::DebugOptions,
) -> Result<crate::target::shared::nir::NirModule, String> {
    validate::validate_target(target)?;
    validate::validate_project(ir, packages)?;
    // plan-66-I: Windows supports Console and its own app mode (the Win32
    // transcript window). Any other mode (macOS/Linux toolkits) is a misroute.
    if !matches!(
        build_mode,
        NativeBuildMode::Console | NativeBuildMode::WindowsApp
    ) {
        return Err(format!(
            "windows-x86_64 native targets do not support the {} build mode",
            build_mode.as_str()
        ));
    }
    let module = lower::lower_project(
        ir,
        target.name(),
        packages,
        build_mode,
        stdin_log_cap,
        debug,
    )?;
    validate::validate_nir(&module)?;
    validate::validate_capabilities(&module, &BACKEND.capabilities())?;
    Ok(module)
}
