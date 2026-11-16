use crate::arch;
use crate::ir::IrProject;
use crate::os;
use crate::target::shared::{lower, validate};
use crate::target::{BackendCapabilities, BuildTarget, NativeBackend, NativeBuildMode};
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) mod app;
pub(crate) mod code;
pub(crate) mod io_chunk;
pub(crate) mod plan;
pub(crate) mod tls;

pub(crate) static BACKEND: Backend = Backend;

pub(crate) struct Backend;

impl NativeBackend for Backend {
    fn target(&self) -> BuildTarget {
        BuildTarget {
            os: "macos".to_string(),
            arch: "aarch64".to_string(),
        }
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            runtime_calls: &[
                // plan-62-B: the app:: presentation-mode helpers (app builds only;
                // the CLI gate keeps them out of console builds).
                "app.getMode",
                "app.setMode",
                "app.setTitle",
                "app.getTitle",
                "app.setFullscreen",
                "app.getFullscreen",
                "app.shouldClose",
                // plan-98-B: the canvas:: scene surface (app builds only, and gated
                // on Mode.Canvas at runtime).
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
                "datetime.nowNanos",
                "datetime.monotonicNanos",
                "datetime.localOffset",
                "os.getEnv",
                "os.getEnvOr",
                "os.hasEnv",
                "os.setEnv",
                "os.unsetEnv",
                "os.environ",
                "os.args",
                "os.prog",
                "os.pid",
                "os.executablePath",
                "os.appResourcePath",
                "os.appDataPath",
                "os.appCachePath",
                "os.userHomePath",
                "os.userDocumentsPath",
                "os.name",
                "os.arch",
                "os.hostName",
                "os.userName",
                "os.cpuCount",
                "os.version",
                "os.uptime",
                "os.isAdmin",
                "os.sleep",
                "io.print",
                "io.write",
                "io.printError",
                "io.writeError",
                "io.flush",
                "io.isBuffered",
                "io.setBuffered",
                "io.input",
                "io.readLine",
                "io.readRaw",
                "io.readScalar",
                "io.readGrapheme",
                "io.readKey",
                "io.isInputTerminal",
                "io.isOutputTerminal",
                "io.isErrorTerminal",
                "term.on",
                "term.off",
                "term.isOn",
                "term.measureText",
                "term.setForeground",
                "term.setBackground",
                "term.setBold",
                "term.setUnderline",
                "term.showCursor",
                "term.hideCursor",
                "term.clear",
                "term.sync",
                "term.moveTo",
                "term.drawHLine",
                "term.drawVLine",
                "term.drawBox",
                "term.fillRect",
                "term.drawText",
                "term.drawGlyph",
                "term.getForeground",
                "term.getBackground",
                "term.getBold",
                "term.getUnderline",
                "term.terminalSize",
                "term.didResize",
                "term.enableMouse",
                "term.pollMouse",
                "fs.fileExists",
                "fs.directoryExists",
                "fs.exists",
                "fs.currentDirectory",
                "fs.tempDirectory",
                "fs.setCurrentDirectory",
                "fs.deleteFile",
                "fs.createDirectory",
                "fs.createDirectories",
                "fs.deleteDirectory",
                "fs.listDirectory",
                "fs.open",
                "fs.openFile",
                "fs.openFileNoFollow",
                "fs.openWithin",
                "fs.createTempFile",
                "fs.close",
                "fs.writeAll",
                "fs.setBuffered",
                "fs.isBuffered",
                "fs.flush",
                "fs.writeAllBytes",
                "fs.readText",
                "fs.readBytes",
                "fs.writeText",
                "fs.writeTextAtomic",
                "fs.writeBytes",
                "fs.writeBytesAtomic",
                "fs.appendText",
                "fs.appendBytes",
                "fs.readLine",
                "fs.readAll",
                "fs.readAllBytes",
                "fs.eof",
                "fs.size",
                "fs.readBytesAt",
                "fs.seek",
                "fs.openData",
                "fs.openDataBytes",
                "fs.readLineRaw",
                "fs.canonicalPath",
                "fs.isWithin",
                "thread.start",
                "thread.isRunning",
                "thread.waitFor",
                "thread.cancel",
                "thread.send",
                "thread.poll",
                "thread.receive",
                "thread.transferResource",
                "thread.acceptResource",
                "thread.isCancelled",
                "thread.openStdIn",
                "thread.closeStdIn",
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
                "tls.connect",
                "tls.connectAddr",
                "tls.listenKey",
                "tls.accept",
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
                "tls.closeListener",
                "audio.devices",
                "audio.openInput",
                "audio.openInputDevice",
                "audio.openOutput",
                "audio.openOutputDevice",
                "audio.read",
                "audio.readTimeout",
                "audio.write",
                "audio.poll",
                "audio.pollTimeout",
                "audio.available",
                "audio.xruns",
                "audio.closeInput",
                "audio.closeOutput",
                "process.spawn",
                "process.spawnEnv",
                "process.shell",
                "process.pid",
                "process.isRunning",
                "process.waitFor",
                "process.closeInput",
                "process.send",
                "process.sendBytes",
                "process.receive",
                "process.receiveBytes",
                "process.poll",
                "process.signal",
                "process.didSignal",
                "process.detach",
                "process.__drop",
            ],
        }
    }

    fn supports_app_mode(&self) -> bool {
        true
    }

    fn validate(&self, ir: &IrProject, packages: &[PathBuf]) -> Result<(), String> {
        validate::validate_project(ir, packages)
    }

    fn write_executable(
        &self,
        project_dir: &Path,
        ir: &IrProject,
        packages: &[PathBuf],
        signing_metadata: Option<&crate::arch::image::ExecutableSigning>,
        build_mode: NativeBuildMode,
        app_icon: Option<&Path>,
        app_version: Option<&str>,
        vendors_native_libraries: bool,
        stdin_log_cap: Option<u64>,
        debug: crate::codegen::debug::DebugOptions,
        progress: &dyn Fn(&str),
    ) -> Result<Vec<PathBuf>, String> {
        write_executable(
            project_dir,
            ir,
            &self.target(),
            packages,
            signing_metadata,
            build_mode,
            app_icon,
            app_version,
            vendors_native_libraries,
            stdin_log_cap,
            debug,
            progress,
        )
    }

    /// bug-960: seal the `.app` again now the build has copied the vendored
    /// libraries and declared resources in, so its signature covers them. The
    /// bundle stays the artifact `write_executable` reported.
    fn finalize_app_bundle(
        &self,
        project_dir: &Path,
        project_name: &str,
        _keep_intermediate: bool,
    ) -> Result<Vec<PathBuf>, String> {
        crate::os::macos::seal_app_bundle(project_dir, project_name)?;
        Ok(Vec::new())
    }

    fn write_nir(
        &self,
        project_dir: &Path,
        ir: &IrProject,
        packages: &[PathBuf],
        build_mode: NativeBuildMode,
        debug: crate::codegen::debug::DebugOptions,
    ) -> Result<PathBuf, String> {
        write_nir(project_dir, ir, &self.target(), packages, build_mode, debug)
    }

    fn write_native_plan(
        &self,
        project_dir: &Path,
        ir: &IrProject,
        packages: &[PathBuf],
        build_mode: NativeBuildMode,
        debug: crate::codegen::debug::DebugOptions,
    ) -> Result<PathBuf, String> {
        write_native_plan(project_dir, ir, &self.target(), packages, build_mode, debug)
    }

    fn write_native_object_plan(
        &self,
        project_dir: &Path,
        ir: &IrProject,
        packages: &[PathBuf],
        build_mode: NativeBuildMode,
        debug: crate::codegen::debug::DebugOptions,
    ) -> Result<PathBuf, String> {
        write_native_object_plan(project_dir, ir, &self.target(), packages, build_mode, debug)
    }

    fn write_native_code_plan(
        &self,
        project_dir: &Path,
        ir: &IrProject,
        packages: &[PathBuf],
        build_mode: NativeBuildMode,
        debug: crate::codegen::debug::DebugOptions,
    ) -> Result<PathBuf, String> {
        write_native_code_plan(project_dir, ir, &self.target(), packages, build_mode, debug)
    }

    fn write_mir(
        &self,
        project_dir: &Path,
        ir: &IrProject,
        packages: &[PathBuf],
        build_mode: NativeBuildMode,
        debug: crate::codegen::debug::DebugOptions,
    ) -> Result<PathBuf, String> {
        write_mir(project_dir, ir, &self.target(), packages, build_mode, debug)
    }
}

#[allow(clippy::too_many_arguments)]
fn write_executable(
    project_dir: &Path,
    ir: &IrProject,
    target: &BuildTarget,
    packages: &[PathBuf],
    signing_metadata: Option<&crate::arch::image::ExecutableSigning>,
    build_mode: NativeBuildMode,
    app_icon: Option<&Path>,
    app_version: Option<&str>,
    vendors_native_libraries: bool,
    stdin_log_cap: Option<u64>,
    debug: crate::codegen::debug::DebugOptions,
    progress: &dyn Fn(&str),
) -> Result<Vec<PathBuf>, String> {
    validate::validate_target(target)?;
    validate::validate_project(ir, packages)?;
    progress("lowering module");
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
    progress("planning + regalloc");
    let native_plan = plan::lower_module(&module)?;
    native_plan.validate()?;
    os::macos::validate_native_object_plan(&native_plan)?;
    progress("emitting native code");
    let mut native_code = code::lower_module(&module, &native_plan, packages)?;
    native_code.validate()?;
    // bug-445: relax any conditional branch whose target is farther than the
    // AArch64 imm19 ±1 MiB reach into a trampoline hop, so a large function
    // compiles instead of being rejected by the encoder. A no-op for every
    // function whose branches already fit (i.e. every realistic program).
    arch::aarch64::encode::relax_conditional_branches(&mut native_code)?;
    progress("encoding image");
    let mut image = arch::aarch64::encode::encode(&native_code)?;
    image.signing_metadata = signing_metadata.cloned();
    image.debug_symbols = debug.enabled;
    // plan-46-D §4.4: point the loader at wherever this output shape puts its
    // vendored dylibs — `build/vendor/` beside a console `.out`, or the
    // platform-standard `Contents/Frameworks/` inside a `.app`. This one string is
    // the *entire* difference between the two shapes; `dlopen` stays a
    // bare-filename call in both.
    //
    // It is also the one thing that makes the bundled Mach-O differ from the
    // console `.out` — and only for a vendoring build, which is why the
    // byte-identity invariant is qualified rather than abandoned (see
    // `write_app_bundle`).
    if vendors_native_libraries {
        image.rpaths = vec![match build_mode {
            NativeBuildMode::MacApp => os::MACHO_APP_VENDOR_RPATH.to_string(),
            _ => os::MACHO_CONSOLE_VENDOR_RPATH.to_string(),
        }];
    }
    progress("linking executable");
    match build_mode {
        // App mode (plan-04-macos-app.md §5.2) emits a `.app` bundle whose AppKit
        // `_main` bootstrap targets a window; console mode emits a plain `.out`.
        // The optional `app_icon` (plan-22-A/B) renders into `AppIcon.icns`.
        // `app_version` fills the bundle's mandatory version keys (bug-248); the
        // manifest requires a non-empty `version`, so `None` is a caller bug
        // rather than a bundle we may silently version for the user.
        NativeBuildMode::MacApp => {
            let app_version = app_version.ok_or_else(|| {
                "internal error: app mode requires the project version".to_string()
            })?;
            os::macos::write_linked_app_bundle(project_dir, &ir.name, &image, app_icon, app_version)
                .map(|path| vec![path])
        }
        NativeBuildMode::Console => {
            os::macos::write_linked_executable(project_dir, &ir.name, &image).map(|path| vec![path])
        }
        // `LinuxApp`/`WindowsApp` are other-toolkit selections; they never reach
        // the macOS backend (the CLI picks the build mode from the target OS).
        NativeBuildMode::LinuxApp | NativeBuildMode::WindowsApp => {
            Err("internal error: macOS backend received a non-macOS app build mode".to_string())
        }
    }
}

fn write_nir(
    project_dir: &Path,
    ir: &IrProject,
    target: &BuildTarget,
    packages: &[PathBuf],
    build_mode: NativeBuildMode,
    debug: crate::codegen::debug::DebugOptions,
) -> Result<PathBuf, String> {
    validate::validate_target(target)?;
    validate::validate_project(ir, packages)?;
    let module = lower::lower_project(ir, target.name(), packages, build_mode, None, debug)?;
    validate::validate_nir(&module)?;
    validate::validate_capabilities(&module, &BACKEND.capabilities())?;
    let nir_path = project_dir.join(format!("{}.nir", ir.name));
    fs::write(&nir_path, module.to_json())
        .map_err(|err| format!("failed to write '{}': {err}", nir_path.display()))?;
    Ok(nir_path)
}

fn write_native_plan(
    project_dir: &Path,
    ir: &IrProject,
    target: &BuildTarget,
    packages: &[PathBuf],
    build_mode: NativeBuildMode,
    debug: crate::codegen::debug::DebugOptions,
) -> Result<PathBuf, String> {
    validate::validate_target(target)?;
    validate::validate_project(ir, packages)?;
    let module = lower::lower_project(ir, target.name(), packages, build_mode, None, debug)?;
    validate::validate_nir(&module)?;
    validate::validate_capabilities(&module, &BACKEND.capabilities())?;
    let native_plan = plan::lower_module(&module)?;
    native_plan.validate()?;
    let plan_path = project_dir.join(format!("{}.nplan", ir.name));
    fs::write(&plan_path, native_plan.to_json())
        .map_err(|err| format!("failed to write '{}': {err}", plan_path.display()))?;
    Ok(plan_path)
}

fn write_native_object_plan(
    project_dir: &Path,
    ir: &IrProject,
    target: &BuildTarget,
    packages: &[PathBuf],
    build_mode: NativeBuildMode,
    debug: crate::codegen::debug::DebugOptions,
) -> Result<PathBuf, String> {
    validate::validate_target(target)?;
    validate::validate_project(ir, packages)?;
    let module = lower::lower_project(ir, target.name(), packages, build_mode, None, debug)?;
    validate::validate_nir(&module)?;
    validate::validate_capabilities(&module, &BACKEND.capabilities())?;
    let native_plan = plan::lower_module(&module)?;
    native_plan.validate()?;
    os::macos::write_native_object_plan(project_dir, &ir.name, &native_plan)
}

fn write_native_code_plan(
    project_dir: &Path,
    ir: &IrProject,
    target: &BuildTarget,
    packages: &[PathBuf],
    build_mode: NativeBuildMode,
    debug: crate::codegen::debug::DebugOptions,
) -> Result<PathBuf, String> {
    validate::validate_target(target)?;
    validate::validate_project(ir, packages)?;
    let module = lower::lower_project(ir, target.name(), packages, build_mode, None, debug)?;
    validate::validate_nir(&module)?;
    validate::validate_capabilities(&module, &BACKEND.capabilities())?;
    let native_plan = plan::lower_module(&module)?;
    native_plan.validate()?;
    os::macos::validate_native_object_plan(&native_plan)?;
    let native_code = code::lower_module(&module, &native_plan, packages)?;
    native_code.validate()?;
    let code_path = project_dir.join(format!("{}.ncode", ir.name));
    fs::write(&code_path, native_code.to_json())
        .map_err(|err| format!("failed to write '{}': {err}", code_path.display()))?;
    Ok(code_path)
}

fn write_mir(
    project_dir: &Path,
    ir: &IrProject,
    target: &BuildTarget,
    packages: &[PathBuf],
    build_mode: NativeBuildMode,
    debug: crate::codegen::debug::DebugOptions,
) -> Result<PathBuf, String> {
    validate::validate_target(target)?;
    validate::validate_project(ir, packages)?;
    let module = lower::lower_project(ir, target.name(), packages, build_mode, None, debug)?;
    validate::validate_nir(&module)?;
    validate::validate_capabilities(&module, &BACKEND.capabilities())?;
    let native_plan = plan::lower_module(&module)?;
    native_plan.validate()?;
    os::macos::validate_native_object_plan(&native_plan)?;
    let mir = code::lower_module_mir(&module, &native_plan, packages)?;
    let mir_path = project_dir.join(format!("{}.mir", ir.name));
    fs::write(&mir_path, mir.to_json())
        .map_err(|err| format!("failed to write '{}': {err}", mir_path.display()))?;
    Ok(mir_path)
}
