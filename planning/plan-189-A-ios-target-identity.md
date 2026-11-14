# plan-189-A: iOS target identity, platform family and Mach-O platform

Last updated: 2026-11-11
Overall Effort: huge (>3d across A–J)
Effort: large (3h–1d)
Depends on: nothing (see Prerequisites)

**plan-189 overall.** Two new native targets, `iossim-aarch64` (the iOS Simulator)
and `ios-aarch64` (an iPhone/iPad), brought to feature parity with `macos-aarch64`.
iOS has no console, so both targets build **apps only** (`-app`), through a UIKit
runtime that is the sibling of the AppKit one in `src/target/macos_aarch64/app/`.
Supersedes plan-30 (archived as outdated in `planning/completed/plan-30-*`).

| Letter | Delivers | Effort |
|---|---|---|
| **A** | Target identity: `PlatformFamily::Ios`, both backends registered, Mach-O platform/SDK/dylib table, CLI gating, `os::name` | large |
| B | Flat `.app` bundle + UIKit bootstrap (scene lifecycle, worker thread, headless path) + transcript output | large |
| C | Simulator runner: `mfb test`, `scripts/test-iosapp.sh`, per-target goldens, debugger on the simulator | large |
| D | Platform services: `os::version`, `audio::*` (AVAudioSession), `tls::listenKey`, Info.plist privacy keys, `process::` message | large |
| E | Keyboard input: soft keyboard (`UIKeyInput`), hardware keys (`pressesBegan`), `io::` reads, `thread::openStdIn` | large |
| F | The `term::` backend on UIKit (`TermView`), including touch → `term::MouseEvent` | large |
| G | Window members (`app::setTitle`…`shouldClose`), safe area, rotation, background/foreground | medium |
| H | Extract the canvas presentation runtime (Metal renderer, software blit, pointer/key plumbing) into shared Darwin code — byte-identical for macOS | large |
| I | iOS canvas: `CAMetalLayer` view, `CADisplayLink`, resize/rotation, touch pointer, keys, `canvas::systemFontTable`, `app::getMode`/`setMode` | large |
| J | Device target end to end: `scripts/ios-sign.sh` (identity + provisioning profile + `.ipa`), on-device proof | medium |

Letter order is implementation order. A runtime-call family is enabled all at once by one letter — never split, because packages inject helpers that reference a family's calls (a bare `IMPORT canvas` program's NIR names 120+ `canvas.*` calls, `systemFontTable` among them: `mfb build -app -nir` of `IMPORT canvas` + one `io::print`, 2026-11-11). Every runtime call the macOS backend supports
is either enabled on iOS by the letter that ports it, or permanently excluded
(`process.*` only — §Decisions); until its letter lands, a program using it gets
the existing build-time error `native backend does not support runtime call '<call>'`
(`src/target/shared/validate/capabilities.rs:validate_capabilities`).

**This sub-plan** makes the two targets *exist*: parseable names, registered
backends, a platform family every codegen site handles, the Mach-O `LC_BUILD_VERSION`
platform/minos/sdk, `LC_ENCRYPTION_INFO_64` on the device, an iOS dylib install-name
table, the CLI's refusal of console builds, and `os::name` = `"ios"`. Like
`win_x86_64` after plan-47-B, the backends are registered but not yet app-capable
(`supports_app_mode` = false, empty capability list) — B makes them buildable. The
single behavioral outcome: `mfb build -target iossim-aarch64 .` and `-target
ios-aarch64` stop with `error: iOS does not support console applications`, every
existing target's codegen is byte-identical, and the Mach-O encoder emits the
oracle's iOS load commands (unit-tested).

References:

- `src/target.rs` (`BuildTarget`, `BuildTarget::parse`, `NativeBuildMode`, `NATIVE_BACKENDS`, `registered_target_oses`, `backend_for`, `target_supports_app_mode`)
- `src/target/macos_aarch64/mod.rs` (`BACKEND`, `capabilities`, `write_executable`), `plan.rs`, `code.rs`
- `src/target/win_x86_64/mod.rs` (the registered-but-non-executable precedent, plan-47-B)
- `src/codegen/engine/types/types.rs:platform_family`, `PlatformFamily`
- `src/os/macos/link/commands.rs:build_version`, `src/os/macos/link/macho.rs:encode_unsigned_mach_o`,
  `src/os/macos/object.rs:dylib_for_library` and its `LC_BUILD_VERSION` `LoadEntryPlan`,
  `src/os/macos/link/mod.rs:dylib_path`
- `src/cli/build/mod.rs` (app-mode gate and the `-app` build-mode match)
- `src/manifest/locator_check.rs:check_locator`, `src/codegen/link/locator/link_locator.rs`
- `src/debugger/mod.rs` (`image_of`), `src/codegen/debug/arena/mod.rs:family_of`
- `src/codegen/builtins/os/gen_shared.rs:os_family`, `func_name.rs`
- `mfb spec linker macos-aarch64` (`src/docs/spec/linker/06_macos-aarch64.md`), `mfb spec linker`
- `.ai/compiler.md`, `.ai/arch-abi.md` (macOS AArch64), `.ai/codegen-invariants.md`,
  `.ai/testing-gates.md`, `.ai/specifications.md`, `.ai/build-tooling.md`

## Prerequisites

Stated once for the whole plan-189 family. Later letters add their own rows and point here.

| Must be true | Command | Status |
|---|---|---|
| Xcode with the iPhoneOS + iPhoneSimulator 26.2 SDKs (oracle install names, simulator runtime) | `xcrun --sdk iphonesimulator --show-sdk-version; xcrun --sdk iphoneos --show-sdk-version` → `26.2` twice | MET (2026-11-11) |
| iOS 17.x and 26.x simulator runtimes installed (the minimum and the current OS) | `xcrun simctl list runtimes \| grep -E 'iOS (17\|26)'` → two lines | MET (17.4, 26.2) |
| plan-30 archived, not live | `ls planning/plan-30-* 2>/dev/null` → no output | MET |
| No other live plan owns iOS | `grep -rli '\bios\b' planning/*.md \| grep -v plan-189` → no output | MET |

Everything below is written against the world where these hold.

> **NOTE — the Status column is a snapshot; the Command column is the truth.**
> Re-run every command and update every status before you continue, and again
> before you decide to stop. **If you stop, report the current status of *all*
> prerequisites.**

## 1. Goal

- `BuildTarget::parse("iossim-aarch64")` and `("ios-aarch64")` succeed, and both
  appear in `mfb build -target` diagnostics' registered-target lists.
- `PlatformFamily` gains `Ios`; every codegen site that branches on the family
  handles it, and the Darwin-common behavior is shared through one predicate.
- `NativeBuildMode` gains `IosApp`; the CLI maps `-app` on an iOS target to it, and
  maps a console build on an iOS target to the error
  `error: iOS does not support console applications (build with -app)`.
- The Mach-O encoder takes the platform (`1` macOS, `7` iOS Simulator, `2` iOS),
  minos and sdk from the target; iOS targets get minos 17.0 and sdk 26.2; the
  device target also gets `LC_ENCRYPTION_INFO_64` with `cryptid 0`; iOS install
  names come from an iOS table (flat frameworks, no AppKit, plus `UIKit`, `AVFAudio`).
- `os::name` returns `"ios"` on both iOS targets.

### Non-goals (explicit constraints)

- **macOS, Linux and Windows codegen and linked bytes do not change.** Phase 1 is a
  provably-neutral refactor gated on byte-identity; Phase 3's macOS path passes the
  constants it writes today (`platform 1`, `minos 11<<16`, `sdk 0`).
- No runnable iOS output in this letter: `supports_app_mode` stays false and the
  capability list stays empty until B. No stub runtime, no placeholder bootstrap.
- No language-surface, value layout, copy/move/transfer or diagnostics-code change.
- `BuildTarget::parse` is not changed: the two names fit its `os-arch` rule as is.

## 2. Current State

- `BuildTarget` is `{ os, arch }`; `parse` splits at the first `-` and rejects an
  arch containing `-` (`src/target.rs:BuildTarget::parse`). So `ios-sim-aarch64`
  (plan-30's name) is rejected; `iossim-aarch64` parses as os `iossim`, arch `aarch64`.
- Five backends are registered: `macos_aarch64`, `linux_aarch64`, `linux_x86_64`,
  `linux_riscv64`, `win_x86_64` (`sed -n '/static NATIVE_BACKENDS/,/];/p' src/target.rs`).
  `registered_target_oses()` derives the locator `os` vocabulary from them, so
  registering `ios`/`iossim` widens it automatically (plan-46-A §4.1).
- `platform_family(target)` matches `linux`/`macos`/`windows` prefixes and
  `unreachable!`s otherwise (`src/codegen/engine/types/types.rs:platform_family`) —
  an `iossim-aarch64` module would panic in codegen today.
- The CLI's `-app` build-mode match is `"linux" => LinuxApp, "windows" => WindowsApp,
  _ => MacApp` (`src/cli/build/mod.rs`, after the `target_supports_app_mode` gate) —
  any new OS silently gets the AppKit runtime.
- `build_version()` writes `cmd 0x32, size 32, platform 1, minos 11<<16, sdk 0,
  ntools 1, tool 3 (ld), version 0` (`src/os/macos/link/commands.rs:build_version`);
  the object plan names the entry `"macos"` (`src/os/macos/object.rs`, the
  `LC_BUILD_VERSION` `LoadEntryPlan`).
- The install-name table has 13 entries in both mirrors
  (`sed -n '/^fn dylib_for_library/,/^}/p' src/os/macos/object.rs | grep -cE '^\s*"[A-Za-z]+" =>'` → 13;
  same for `dylib_path` in `src/os/macos/link/mod.rs` → 13). Metal, CoreText,
  QuartzCore and CoreGraphics use macOS-only `Versions/A/` paths; AppKit is present.
- `os::name` is `os_family(family)` (`src/codegen/builtins/os/gen_shared.rs:os_family`).
- `check_locator` rejects a `libc` field only when `os == "macos"`
  (`src/manifest/locator_check.rs:check_locator`); `link_locator.rs` prints the libc
  axis for every `os != "macos"`. `image_of` maps `"macos"` → `"Mach-O"`
  (`src/debugger/mod.rs`); `family_of` treats anything not macOS/Windows as Linux
  (`src/codegen/debug/arena/mod.rs:family_of`).
- `src/testutil.rs` has a target enum whose `app_mode()` maps each registered
  target to its build mode; tests iterate it.

### Measured populations

| What | Count | Command |
|---|---|---|
| `PlatformFamily::MacOS` codegen sites (non-test) | 60 in 36 files | `grep -rn "PlatformFamily::MacOS" src --include='*.rs' \| grep -v /tests \| wc -l` → 60; `… \| cut -d: -f1 \| sort -u \| wc -l` → 36 |
| Other macOS-by-string sites | 5 | `grep -rn 'starts_with("macos")\|os == "macos"\|"macos" =>' src --include='*.rs' \| grep -v /tests` → types.rs, debug/arena, locator_check, debugger/mod.rs, link_locator.rs |
| Family sites whose iOS behavior differs (not Darwin-shared) | 5 | read each (census below): `os_family`, `func_version.rs:lower_version`, `audio/func_devices.rs:lower_devices`, `canvas/func_system_fonts.rs:lower_system_font_table`, `tls/gen_shared.rs:lower_tls_listen_helper` |
| macOS runtime calls (capability list) | 331 | `sed -n '/fn capabilities/,/^    }/p' src/target/macos_aarch64/mod.rs \| grep -cE '^\s*"[a-z]+\.[A-Za-z_]+",'` → 331 |
| Install-name table entries | 13 | above |

**Census of the 60 sites** (read 2026-11-11; file → what the macOS arm selects).
Darwin-shared (iOS takes the macOS arm unchanged), 55 sites: arena resource-slot
transfer (`transfer.rs`), `CLOCK_MONOTONIC` id 6 (`io/mouse/clock.rs`,
`datetime/func_monotonic_nanos.rs`, `perf/perf.rs`), `TIOCGWINSZ` (`term/core/term/*`),
Metal availability (`runtime/canvas/metal.rs` ×2), pthread naming/creation
(`runtime/thread/runtime_helpers.rs` ×2), Security.framework EC keys via `dlopen`
(`crypto/func_{verify,sign,generate}/mod.rs`, `crypto/gen_cert.rs`), ICMP ping
(`net/gen_ping/mod.rs`), `sysctl KERN_BOOTTIME` (`os/func_uptime.rs`), AudioQueue
stream/io/close/backend select (`audio/gen_shared.rs` ×3, `func_{read,write,close}.rs`),
Network.framework TLS client and connection ops (`tls/gen_shared.rs`, 10 of 11),
`O_CLOEXEC`/`O_NOFOLLOW_ANY` open flags (`fs/gen_open.rs` ×5, `fs/gen_open_data.rs` ×4,
`fs/gen_temp_file.rs`), the static mutex initializer (`os/gen_env.rs`), `pw_dir`
offset and `HOME` (`os/gen_host_paths.rs` ×2), `sysconf` CPU count, `fcntl` CLOEXEC
fallback (`os/socket/shared/mod.rs`), TLS data objects (`engine/builder/module_layout.rs`),
`_NSGetExecutablePath` (`os/gen_paths.rs`), `getrusage` (`debug/process.rs` ×2),
`platform_family` itself. The remaining 5 are the family-specific rows above.

### Verified properties (probes run 2026-11-11; sources under `/tmp/ios189/`)

These are the facts every plan-189 letter rests on. Later letters cite them as **A-V1…A-V14**.

| # | Claim | How verified |
|---|---|---|
| A-V1 | The Apple oracle stamps `LC_BUILD_VERSION` platform 7 (sim) / 2 (device), minos 17.0, sdk 26.2, ntools 1, tool 3 | `xcrun clang -target arm64-apple-ios17.0-simulator …` and `-target arm64-apple-ios17.0`; `otool -l` → `platform 7 / minos 17.0 / sdk 26.2` and `platform 2 / …` |
| A-V2 | **mfb's existing Mach-O runs on the simulator with only those three fields changed** | `mfb build` (console) `examples/hello_world`; patched `LC_BUILD_VERSION` to `(7, 17<<16, 26.2)`; `codesign -s - -f`; `xcrun simctl spawn <26.2 device> mfb_sim` → full expected output, rc 0; same on the 17.4 device |
| A-V3 | `sdk 0` is also accepted by the simulator | clang oracle with `sdk` zeroed + re-signed launched on 17.4 → `didFinish` reached |
| A-V4 | iOS install names are flat: `/System/Library/Frameworks/<F>.framework/<F>` for Network, AudioToolbox, CoreAudio, CoreFoundation, UIKit, Metal, CoreText, QuartzCore, CoreGraphics, Foundation, Security, AVFAudio; `/usr/lib/libSystem.B.dylib`, `libobjc.A.dylib`, `libz.1.dylib`, `libsqlite3.dylib`; **no AppKit** | `otool -L` of a sim oracle linking all of them with `-needed_framework`; `.tbd` `install-name` in both SDKs; `ls …/AppKit.framework/*.tbd` → no match in either SDK |
| A-V5 | The device oracle carries `LC_ENCRYPTION_INFO_64` (`cmdsize 24, cryptoff 16384, cryptsize 16384, cryptid 0`) right after `LC_MAIN`; the sim oracle does not | `otool -l hello_dev` / `hello_sim` command lists |
| A-V6 | A `UIResponder` subclass registered at run time (`objc_allocateClassPair`/`class_addMethod`/`objc_registerClassPair`) works as the `UIApplicationMain` delegate, and as a `UIWindowSceneDelegate` named in `UIApplicationSceneManifest` | C probe `scene/app.c` on 17.4 and 26.2 → `appDidFinish`, `sceneWillConnect … keyWindow=1` |
| A-V7 | A runtime view class gets the software keyboard **only** with `class_addProtocol(cls, UIKeyInput)`; implementing the selectors is not enough | probe `probe/app.c`: without → `conforms=0 requiresKeyboard=0`; with → `conforms=1 requiresKeyboard=1` (`_requiresKeyboardWhenFirstResponder`) |
| A-V8 | A runtime `UIView` subclass whose metaclass `+layerClass` returns `CAMetalLayer` gets a Metal layer; `MTLCreateSystemDefaultDevice` is non-nil; `CADisplayLink` ticks | scene probe → `metalLayer=1 device=1`, `displayLink ticks=3` on 17.4 and 26.2 |
| A-V9 | `xcrun simctl spawn <udid> <exe>` propagates exit status, stdout, stderr and stdin, and passes `SIMCTL_CHILD_<NAME>` as `<NAME>` | `_exit(7)` probe → `rc=7`, both streams; `echo hello-stdin \| simctl spawn … /bin/cat` → echoed; `SIMCTL_CHILD_FOO=bar … env` → `FOO=bar` |
| A-V10 | `simctl launch` does **not** propagate exit status (returns 0 for `exit(3)`); a sim app can write a host path | `launch --console-pty` → `launch_rc=0`; status file written to `/tmp/ios189/status` → `3` |
| A-V11 | `sysctlbyname("kern.osproductversion")` returns the **host macOS** version in the simulator; `NSProcessInfo.operatingSystemVersion` returns the iOS version | spawn probes → `15.8.1` (host) vs `17.4.0` / `26.2.0` |
| A-V12 | `task_for_pid` succeeds on a sim app started with `simctl launch --wait-for-debugger`, from a host binary signed with `com.apple.security.cs.debugger` (the `scripts/sign-debugger.sh` entitlement) | `tfp` probe → `kr=0` |
| A-V13 | `codesign --force --sign "Apple Development: …"` re-signs an mfb-emitted bundle and it verifies | `mfb build -app examples/hello_world` copy → `valid on disk`, `satisfies its Designated Requirement` |
| A-V14 | Loose PNG icons named by `CFBundleIcons → CFBundlePrimaryIcon → CFBundleIconFiles = [AppIcon60x60]` (`AppIcon60x60@2x.png` 120 px, `@3x` 180 px) show on the home screen without an asset catalog | install + `simctl io screenshot` on 17.4 and 26.2 (fresh bundle id) → icon drawn; alpha is composited onto black (17.4) / white (26.2) |

API availability, read from the iPhoneOS/iPhoneSimulator 26.2 SDK headers (used by D, G, H):
`fork`/`execvp` carry only `__WATCHOS_PROHIBITED __TVOS_PROHIBITED`, `posix_spawnp` is
`ios(2.0)` — declared, but iOS forbids an app spawning processes (§Decisions);
`AudioObjectGetPropertyData` is exported by iOS `CoreAudio.tbd` but `CoreAudio/AudioHardware.h`
does not exist in the iOS SDK (private API); `SecItemImport` is `API_AVAILABLE(macos(10.7), ios(NA))`
(the simulator still exports it: `dlsym` → non-NULL); `SecIdentityCreate` is `ios(11.2)`;
`CTFontManagerCopyAvailableFontURLs` is `CT_UNAVAILABLE(ios…)` while
`CTFontCollectionCreateFromAvailableFonts`/`CreateMatchingFontDescriptors` and
`kCTFontURLAttribute` are `ios(3.2)`; `AudioQueueNewInput` is `ios(2.0)`.
`dlopen` of `/System/Library/Frameworks/{Security,Network,CoreFoundation}.framework/…`
succeeds in the simulator (`dl` probe).

## 3. Design Overview

Four pieces, lowest risk first:

1. **`PlatformFamily::Ios` + `is_darwin()`** (Phase 1, provably neutral). Add the
   variant and `PlatformFamily::is_darwin(self) -> bool` (`MacOS | Ios`). The 55
   Darwin-shared sites change `== PlatformFamily::MacOS` / `PlatformFamily::MacOS =>`
   to `is_darwin()` / `MacOS | Ios =>`. The 5 family-specific sites get an explicit
   `Ios` arm: `os_family` → `"ios"`; the other four return
   `Err("internal error: <call> is not enabled on iOS until plan-189-<letter>")` —
   unreachable because `validate_capabilities` rejects their runtime calls first,
   the same shape as `write_executable`'s `LinuxApp | WindowsApp => Err(internal error)`
   arm. **Byte-identity is the gate for this phase**: no existing target's family
   changes, so every `.ncode`/`.ncodesum` golden must be untouched.
2. **Backends** (Phase 2). A shared module `src/target/ios_common/` (precedent:
   `linux_common` shared by three Linux backends) holds the lowering, which
   delegates to the macOS plan/code lowering with the target string, and two
   registered backends `src/target/ios_aarch64/` and `src/target/iossim_aarch64/`
   with `os` `ios`/`iossim`, arch `aarch64`. Both: `supports_app_mode()` false and an
   empty capability list in this letter (B fills them), exactly the win_x86_64
   plan-47-B shape.
3. **Mach-O platform** (Phase 3). A `MachPlatform { platform: u32, minos: u32, sdk: u32,
   encryption_info: bool }` value chosen per target (`macos`: `1, 11<<16, 0, false`;
   `iossim`: `7, 17<<16, 26<<16|2<<8, false`; `ios`: `2, 17<<16, 26<<16|2<<8, true`)
   is threaded into `build_version`, the object-plan `LC_BUILD_VERSION` entry
   (name `"macos"`/`"iossim"`/`"ios"`), and a new `encryption_info` load command
   emitted after `LC_MAIN` for the device. The install-name table becomes a function
   of the platform: macOS keeps today's 13 rows; iOS gets A-V4's rows.
4. **CLI and tooling identity** (Phase 4). Console builds on `ios`/`iossim` are
   refused before lowering; `-app` maps `"macos" => MacApp`, `"ios" | "iossim" => IosApp`,
   and the old `_ =>` fallthrough becomes an internal error naming the OS. Locator
   check: `ios`/`iossim` reject a `libc` field like macOS. Debugger `image_of` maps
   both to `Mach-O`; arena `family_of` handles `ios`/`iossim` as Darwin.

**Where the risk is.** Phase 1 touches 60 sites in 36 files and is the only phase
that can change existing output; its byte-identity gate catches a mistranslated
arm (a diff = root-cause one fixture with `objdump`, fix, re-run — never a reason to
abandon the design). Phase 3's correctness is pinned to the oracle bytes (A-V1, A-V5).

**Rejected alternatives.**
- *Treat iOS as `PlatformFamily::MacOS`.* Then `os::name` cannot return `"ios"` and
  the four divergent services cannot branch; every later letter would re-split it.
- *One target with a `--simulator` flag* (owner rejected): locators and goldens would
  need a new axis; two `os` tokens give device-vs-simulator library slices for free.
- *`sdk 0`* (A-V3 shows it boots): rejected because the App Store and UIKit's
  linked-SDK compatibility switches read `sdk`; 26.2 is the SDK every install name
  here was verified against.
- *Shelling out to `xcrun` for the SDK path* (plan-30): mfb writes install names
  itself and reads no SDK files; `xcrun` would make a user build depend on Xcode.

## 4. Detailed Design

### 4.1 `PlatformFamily`

`src/codegen/engine/types/types.rs`: add `Ios` to `PlatformFamily`; `platform_family`
gains `else if target.starts_with("ios")` (covers `ios-` and `iossim-`) before the
`unreachable!`; add `pub(crate) fn is_darwin(self) -> bool`. `os_family(Ios)` →
`"ios"` (`gen_shared.rs`). `func_name.rs` `DESC` lists `"ios"`.

### 4.2 Backends

`src/target/ios_common/mod.rs`: `pub(crate) struct IosBackend { os: &'static str }`
helpers for `target()`, `validate`, the five `write_*` dump methods (delegating to
`crate::target::macos_aarch64::{lower, plan, code}` the way `macos_aarch64::write_nir`
etc. do, with the iOS `BuildTarget`), and `write_executable` returning
`Err("internal error: iOS app output lands in plan-189-B")` — unreachable because the
CLI refuses console builds and `-app` (`supports_app_mode` false) before it.
`src/target/ios_aarch64/mod.rs` and `src/target/iossim_aarch64/mod.rs` each define a
`BACKEND` and are appended to `NATIVE_BACKENDS` (after `win_x86_64`, so existing
registry order — and `registered_target_oses()` order — is unchanged for the old five).

### 4.3 Mach-O

- `src/os/macos/link/commands.rs`: `build_version(bytes, platform: &MachPlatform)`;
  new `encryption_info(bytes, cryptoff, cryptsize)` writing `LC_ENCRYPTION_INFO_64`
  (`cmd 0x2C, cmdsize 24, cryptoff, cryptsize, cryptid 0, pad 0`).
  `cryptoff` = file offset of the first byte after the Mach-O header+load commands
  page in `__TEXT` (the oracle's 16384 = one 16 KiB page), `cryptsize` = remaining
  `__TEXT` file size — computed from the same layout values `encode_unsigned_mach_o`
  already has for `__TEXT`.
- `src/os/macos/object.rs`: the `LC_BUILD_VERSION` `LoadEntryPlan` name comes from the
  platform; an `LC_ENCRYPTION_INFO_64` entry is planned after `LC_MAIN` when
  `encryption_info`; `dylib_for_library(library, platform)`.
- `src/os/macos/link/mod.rs:dylib_path(library, platform)` mirrors it. iOS rows:
  `libSystem`, `libobjc`, `libz`, `Network`, `AudioToolbox`, `CoreAudio`,
  `CoreFoundation`, `Foundation`, `Metal`, `CoreText`, `QuartzCore`, `CoreGraphics`,
  `Security`, `UIKit`, `AVFAudio` with A-V4 paths; `AppKit` on iOS →
  `Err("library 'AppKit' does not exist on iOS")`.
- The platform reaches the encoder through `EncodedImage` (one new field set by the
  backend before linking, like `image.rpaths`).

### 4.4 CLI

`src/cli/build/mod.rs`: immediately after `app_mode` is computed, if
`target.os` is `ios` or `iossim` and `!app_mode`:
`eprintln!("error: iOS does not support console applications (build with -app)")`, `Err(())`.
The build-mode match becomes `"macos" => MacApp, "linux" => LinuxApp, "windows" =>
WindowsApp, "ios" | "iossim" => IosApp, other => { eprintln!("internal error: no app
toolkit for OS '{other}'"); return Err(()) }`. `NativeBuildMode::IosApp` →
`as_str` `"ios-app"`, `is_app` true. Every exhaustive `match` on `NativeBuildMode`
gains an `IosApp` arm (`native_libs.rs` vendor/resource dirs and `gen_paths.rs`
`resource_base_offset` → `Err("internal error: …plan-189-B")` until B; macOS/Linux/Windows
backends' `write_executable` add `IosApp` to their internal-error arm).

## Compatibility / Format Impact

- New `mfb build -target` values `ios-aarch64`, `iossim-aarch64`; new manifest
  locator `os` values `ios`, `iossim` (derived from the registry).
- New NIR/plan metadata build-mode string `"ios-app"`.
- No change to any existing target's output bytes, `.mfp` format, or diagnostics codes.

## Phases

> **NOTE — keep the checkboxes current as you go.** Tick `- [x]` in the same commit
> as the work; `- [~]` for partial with what remains; mark moot tasks with
> `- [x] ~~text~~ — moot: <evidence>`; fill `Commit:` the moment a phase lands.
> **An unticked box means NOT DONE.**

### Phase 1 — `PlatformFamily::Ios` and `is_darwin()` (byte-identical)

Adds the family and routes all 60 sites through it with no output change on the existing five targets.

- [ ] `src/codegen/engine/types/types.rs`: `Ios` variant, `is_darwin()`, `platform_family` `ios` prefix arm; unit test `platform_family("iossim-aarch64") == Ios`, `("ios-aarch64") == Ios`.
- [ ] Rewrite the 55 Darwin-shared sites listed in §2's census to `is_darwin()` / `MacOS | Ios`.
- [ ] The 5 family-specific sites: `os_family(Ios)` → `"ios"`; `lower_version`, `lower_devices`, `lower_system_font_table`, `lower_tls_listen_helper` get an `Ios` arm returning the internal error naming plan-189-D (version, devices, listen) / plan-189-I (font table).
- [ ] `src/codegen/debug/arena/mod.rs:family_of`: `starts_with("macos") || starts_with("ios")` → Darwin path.
- [ ] Tests: the `platform_family` unit test above; `os_family(PlatformFamily::Ios) == "ios"` in `gen_shared.rs` tests.

Acceptance: no existing native artifact changes.
  Check: `scripts/artifact-gate.sh target/debug/mfb all` → 0 diffs (est. 25 min; this is
  the only gate covering every family site on every target — a scoped run could miss
  a site that only one fixture's target reaches).
  Check: `grep -rn "PlatformFamily::MacOS" src --include='*.rs' | grep -v /tests | wc -l` → 5.
Commit: —

### Phase 2 — Register `ios-aarch64` and `iossim-aarch64`

- [ ] `src/target/ios_common/mod.rs` (shared lowering delegation, §4.2), `src/target/ios_aarch64/mod.rs`, `src/target/iossim_aarch64/mod.rs`; `pub mod` lines in `src/target.rs`; append both to `NATIVE_BACKENDS`.
- [ ] `src/testutil.rs`: add `IosAarch64`/`IossimAarch64` to the target enum; `app_mode()` → `Some(IosApp)` for both.
- [ ] Tests: `src/target/tests/`: `BuildTarget::parse("iossim-aarch64")` → `{os:"iossim",arch:"aarch64"}`; `registered_target_oses()` ends with `["ios","iossim"]` and starts with the old order; `target_supports_app_mode` false for both; `BuildTarget::parse("ios-sim-aarch64")` still errors.

Acceptance: both targets resolve; old registry order unchanged.
  Check: `cargo test --bin mfb target::tests` → pass (est. 2 min).
Commit: —

### Phase 3 — Mach-O platform, encryption info, iOS install names

- [ ] `MachPlatform` (§4.3) in `src/os/macos/link/commands.rs`; `build_version` takes it; `encryption_info` added.
- [ ] Object plan (`src/os/macos/object.rs`): platform-named `LC_BUILD_VERSION`, `LC_ENCRYPTION_INFO_64` after `LC_MAIN` for `ios`, `dylib_for_library(library, platform)`.
- [ ] Linker (`src/os/macos/link/mod.rs:dylib_path`, `macho.rs:encode_unsigned_mach_o`): same platform parameter; `EncodedImage` carries it; macOS backend sets `MachPlatform::MACOS`.
- [ ] Tests in `src/os/macos/link/tests/` and `src/os/macos/object/tests/`: (a) encoding a fixed image with `MACOS` produces bytes equal to today's (existing tests stay green unmodified); (b) `IOSSIM` → `LC_BUILD_VERSION` words `(0x32, 32, 7, 0x110000, 0x1A0200, 1, 3, 0)`, no `LC_ENCRYPTION_INFO_64`; (c) `IOS` → platform 2 and an `LC_ENCRYPTION_INFO_64` immediately after `LC_MAIN` with `cryptid 0` and `cryptoff + cryptsize` = end of `__TEXT`; (d) `dylib_for_library("UIKit", IOS)` = `/System/Library/Frameworks/UIKit.framework/UIKit`, `("Metal", IOS)` has no `Versions/A`, `("AppKit", IOS)` errors, `("UIKit", MACOS)` errors.

Acceptance: macOS bytes unchanged; iOS load commands match A-V1/A-V4/A-V5.
  Check: `cargo test --bin mfb os::macos` → pass (est. 2 min).
  Check: `scripts/artifact-gate.sh target/debug/mfb all` → 0 diffs (est. 25 min; the encoder change sits under every macOS golden).
Commit: —

### Phase 4 — CLI gating, build mode, locators, debugger identity, docs

- [ ] `NativeBuildMode::IosApp` (`src/target.rs`: variant, `as_str` `"ios-app"`, `is_app`), and an `IosApp` arm in every exhaustive match (`cargo build` lists them).
- [ ] `src/cli/build/mod.rs`: console refusal and the explicit build-mode match (§4.4).
- [ ] `src/manifest/locator_check.rs:check_locator` and `src/codegen/link/locator/link_locator.rs`: `ios`/`iossim` have no libc axis (same rule and message shape as macOS: "iOS has no libc axis").
- [ ] `src/debugger/mod.rs:image_of`: `"ios" | "iossim" => "Mach-O"`.
- [ ] `src/codegen/builtins/os/func_name.rs` `DESC`: `"macos"`, `"linux"`, `"windows"` or `"ios"`.
- [ ] Tests: `tests/cli/cli_ios_target_identity.rs` (new `[[test]]` in `Cargo.toml`): `mfb build -target iossim-aarch64 <hello>` and `-target ios-aarch64` → exit 1, stderr exactly `error: iOS does not support console applications (build with -app)`; `-app` → the existing "app mode is not supported on iossim-aarch64 (app-mode targets: …)" error (until B); a manifest locator `{"os":"ios","libc":"glibc"}` → the no-libc-axis error.
- [ ] Spec: new `src/docs/spec/linker/14_ios-aarch64.md` (target names, `MachPlatform` values with `[[src/os/macos/link/commands.rs:build_version]]`, `LC_ENCRYPTION_INFO_64`, iOS install-name table, "AppKit absent"); `linker/spec.md` overview + reading order; `06_macos-aarch64.md` points at it for the platform field; `mfb spec tooling` CLI topic lists the two targets and the console refusal.

Acceptance: the CLI behaves as §1 says on both targets.
  Check: `cargo test --test cli_ios_target_identity` → pass (est. 3 min).
  Check: `target/debug/mfb spec linker ios-aarch64 | grep -c '\[\['` → 0.
Commit: —

## Validation Plan

- Tests: `platform_family`/`os_family` unit tests; target-registry tests; Mach-O
  encoder tests (§Phase 3); `tests/cli/cli_ios_target_identity.rs`.
- Coverage check: Phase 1's byte-identity gate is what proves the 55 rewritten sites
  kept their macOS behavior; `cargo test --test file_size_budget` for the new files.
- Runtime proof: none in this letter (no runnable output by design); A-V2 already
  proved the Mach-O premise on a real simulator.
- Doc sync: `mfb spec linker ios-aarch64` (new), linker overview, tooling CLI topic,
  `mfb man os name`.
- Final gate (once, after Phase 4): `scripts/artifact-gate.sh target/debug/mfb all`
  and `scripts/test-accept.sh target/debug/mfb target/accept-actual` → unchanged
  (est. 25 + 30 min); `cargo test --test scripts_index_is_complete`.

## Decisions

- Targets are **simulator + device** — owner, 2026-11-11. Two backends.
- Names `ios-aarch64` / `iossim-aarch64` — owner, 2026-11-11. Fit `BuildTarget::parse` unchanged; `os::name` is `"ios"` for both.
- Minimum iOS **17.0** — owner, 2026-11-11. `minos` 17.0, Info.plist `MinimumOSVersion` 17.0.
- **iOS builds apps only**: a console build on either target stops with
  "iOS does not support console applications" — owner, 2026-11-11 (applies to the simulator too).
- `sdk` field 26.2 (author): the SDK every install name was verified against (A-V4).
- `process.*` (16 runtime calls) is **never** enabled on iOS (author): iOS forbids an
  app spawning processes, so the existing capability error is the honest answer; the
  `mfb man process` pages say so (D).
- In-app purchase is out of scope entirely — owner, 2026-11-11 (plan-30-D/E dropped).

## Corrections

## Summary

Low-risk identity work with one wide but mechanical refactor (Phase 1, held
byte-identical by the artifact gate). The Mach-O premise — that mfb's existing
image runs on iOS with only the platform stamp changed — was proven on the 17.4
and 26.2 simulators before this plan was written (A-V2), so the real work and risk
live in the runtime letters B–H, not here.
