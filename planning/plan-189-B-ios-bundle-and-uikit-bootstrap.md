# plan-189-B: iOS `.app` bundle and the UIKit bootstrap

Last updated: 2026-11-11
Effort: large (3h–1d)
Depends on: plan-189-A

The first runnable iOS output. `mfb build -app -target iossim-aarch64` (and
`ios-aarch64`) writes a flat iOS `.app` — executable, `Info.plist`, icons,
`Resources/`, `Frameworks/`, sealed with an ad-hoc bundle signature — whose
executable boots through `UIApplicationMain` with a **runtime-registered** app
delegate and scene delegate, builds a `UIWindow` with a scrolling transcript, runs
the MFBASIC program on a worker pthread, and appends its `io::` output to the
transcript. `MFB_HEADLESS` runs the same worker with no UIKit, the way the macOS
runtime tests do. The capability list is enabled for every runtime call whose macOS
implementation is Darwin-shared (165 calls, §4.5).

The single behavioral outcome: on a booted iOS 17.4 and 26.2 simulator, a program
that prints and exits with code 3 (a) prints and returns 3 under
`SIMCTL_CHILD_MFB_HEADLESS=1 xcrun simctl spawn`, and (b) installed and launched
as an app, shows the output in its window (the `--debug` transcript dump, captured
through `simctl launch --console-pty`, contains it).

References:

- plan-189-A (targets, `IosApp`, `MachPlatform`, verified properties **A-V2, A-V6, A-V9, A-V10, A-V14**)
- `src/target/macos_aarch64/app/` — `mod.rs` (`emit_app_program_entry`, `app_mode_data_objects`),
  `bootstrap.rs` (`emit_main_bootstrap`, `emit_worker_shim`, `emit_finish_helper`,
  `emit_format_exit_code`, `emit_transcript_dump_helper`), `app_io.rs`
  (`emit_app_io_write`, `emit_app_io_flush`, `emit_app_io_is_terminal`)
- `src/target/macos_aarch64/plan.rs` (`app_mode_imports`), `code.rs` (the app seam methods)
- `src/os/macos/link/mod.rs` (`write_app_bundle`, `bundle_identifier`, `app_info_plist`),
  `src/os/macos/link/bundle_seal.rs` (`seal_app_bundle`, `classify`), `src/os/macos/mod.rs`
  (`write_linked_app_bundle`), `src/os/icon/mod.rs:render_png`, `src/os/mod.rs`
  (`MACHO_APP_VENDOR_RPATH`, `MACOS_APP_FRAMEWORKS_DIR`, `MACOS_APP_RESOURCES_DIR`)
- `src/cli/build/native_libs.rs` (vendor/resource dirs per build mode), `src/cli/build/resources.rs`,
  `src/codegen/builtins/os/gen_paths.rs:resource_base_offset`
- `src/codegen/engine/builder/module_layout.rs` (which app seams are emitted when)
- `mfb spec app macos-runtime` (`src/docs/spec/app/01_macos-runtime.md`) — headless path,
  program-finish path, transcript append; `mfb spec app console-io`
- `.ai/compiler.md`, `.ai/arch-abi.md` (macOS AArch64 — `objc_msgSend` typing), `.ai/resources-packages.md`

## Prerequisites

See plan-189-A §Prerequisites (re-run its commands), plus:

| Must be true | Command | Status |
|---|---|---|
| plan-189-A complete | `ls planning/plan-189-A-* 2>/dev/null` → no output (archived) | NOT MET |

## 1. Goal

- `mfb build -app -target iossim-aarch64|ios-aarch64` writes `build/<name>.app/`
  laid out per §4.1 and sealed; `codesign --verify --strict` passes on it.
- The executable's `_main` follows §4.2: headless → worker inline; otherwise
  delegate classes registered at run time and `UIApplicationMain`.
- `io::print`/`write`/`printError`/`writeError`/`flush` reach the transcript from the
  worker; a release build `_exit`s with the program's code when the program ends;
  a `--debug` build keeps the transcript open and honours `MFB_TRANSCRIPT_DUMP`.
- `os::appResourcePath` resolves `<name>.app/Resources/…`; vendored native
  libraries load from `<name>.app/Frameworks/`.

### Non-goals (explicit constraints)

- macOS app output stays byte-identical: Phase 1's extraction is provably neutral.
- No keyboard input, `term::`, window members, presentation modes, canvas, touch, or
  audio/TLS-server/`os::version` here (E, F, G, I, D). Those runtime calls stay out of
  the capability list, so a program using one gets the existing build-time capability
  error — never a stubbed runtime.
- No Swift, no static Objective-C, no external tool in the build: every UIKit call is
  hand-emitted `objc_msgSend`, as on macOS.
- No device signing beyond ad-hoc (plan-189-I).

## 2. Current State

- macOS bundle: `write_app_bundle` (`src/os/macos/link/mod.rs`) writes
  `<name>.app/Contents/{MacOS/<name>, Info.plist, Resources/AppIcon.icns}` and calls
  `seal_app_bundle(bundle, project_name)` (`bundle_seal.rs`), which walks `Contents/`,
  writes `Contents/_CodeSignature/CodeResources`, and re-signs the executable binding
  `Info.plist` (special slot −1) and CodeResources (slot −3).
  `finalize_app_bundle` re-seals after vendored libraries/resources are copied (bug-960).
- `app_info_plist(project_name, app_version)` emits the macOS key set;
  `bundle_identifier` maps the project name to `dev.mfbasic.<name>` (bug-1132 charset).
- Vendored dylibs: macOS app rpath `@executable_path/../Frameworks`
  (`MACHO_APP_VENDOR_RPATH`), dir `Contents/Frameworks` (`native_libs.rs`, `MacApp` arm);
  resources `Contents/Resources`; `resource_base_offset(MacApp)` = `(2, "Resources")`
  (strip `MacOS/<name>`, append `Resources`).
- Bootstrap (`emit_main_bootstrap`): `getenv("MFB_HEADLESS")` gates the GUI; GUI builds
  `NSApplication`, an `NSWindow`, an `MFBTextView` (`NSTextView` subclass registered
  at run time, `bootstrap.rs` `objc_allocateClassPair(NSTextView, "MFBTextView", 0)`),
  associates the view on `NSApp` under `ASSOC_KEY`, spawns `_mfb_macapp_worker`, runs
  `[NSApp run]`. `app_io.rs` finds the view with
  `objc_getAssociatedObject([NSApplication sharedApplication], &ASSOC_KEY)` and
  `performSelectorOnMainThread:@selector(mfbWriteString:)…`; nil → file-descriptor sink.
- Which seams every app build reaches (`module_layout.rs`): `emit_app_program_entry`,
  `app_mode_data_objects`, `app_close_data_object` — always; `app_mode_reconcile_data_objects`
  only when the initial mode is `None` or the program uses canvas; window data only when
  a window member is used; `emit_app_io_*` from the `io::` lowerings; term/canvas/mode/window
  seams only from their packages' lowerings.

### Measured populations

| What | Count | Command |
|---|---|---|
| macOS app runtime source | 20,527 lines in 9 files | `cat src/target/macos_aarch64/app/*.rs \| wc -l` |
| `NS*` identifiers in `app_io.rs` (toolkit coupling of the io emitters) | 23 | `grep -oE "NS[A-Z][A-Za-z]+" src/target/macos_aarch64/app/app_io.rs \| wc -l` — all `NSApplication`/`NSString` anchor/marshal uses |
| macOS app-mode goldens (the byte-identity guard for Phase 1) | 15 files, 5 fixtures | `find tests -name "*macos-aarch64.app*" \| wc -l` → 15; fixtures under `tests/syntax/app/` |
| Runtime calls enabled on iOS by this letter | 165 of 331 | §4.5 rule; `sed -n '/fn capabilities/,/^    }/p' src/target/ios_common/mod.rs \| grep -cE '^\s*"[a-z]+\.'` → 165 after Phase 3 |

### Verified properties

- A-V6: runtime-registered `UIResponder` delegate + `UIWindowSceneDelegate` named in
  `UIApplicationSceneManifest` boot on 17.4 and 26.2 (`scene/app.c`); the scene's
  `window` getter can be backed by an associated object instead of an ivar (the probe
  used an ivar; `objc_setAssociatedObject` is what macOS already uses for the view).
- A-V9 / A-V10: `simctl spawn` is the headless runner (exit status, streams, env);
  `simctl launch --console-pty` captures the app's fd 1/2 but not its exit status.
- A-V14: loose PNG icons via `CFBundleIcons` work on 17.4 and 26.2.
- `UITextView.textStorage` is an `NSTextStorage` (`appendAttributedString:` exists),
  and `UIFont monospacedSystemFontOfSize:weight:` is `ios(13.0)` (read in the 26.2
  SDK `UIKit.framework/Headers/UITextView.h`, `UIFont.h`).

## 3. Design Overview

1. **Extract the toolkit-neutral app emitters** (Phase 1, byte-identical for macOS).
   Move the parts of `app_io.rs`/`bootstrap.rs` that are pure objc-runtime + libc —
   the io write/flush/is-terminal emitters, the worker shim, the finish helper's
   exit-code formatting and park/exit logic, the transcript-dump helper — into
   `src/target/darwin_app/`, parameterized by an `AppToolkit` value holding the
   anchor class (`NSApplication`/`UIApplication`), its library (`AppKit`/`UIKit`), and
   the symbol prefix (`_mfb_macapp_`/`_mfb_iosapp_`). macOS passes today's values, so
   its emitted symbols and instructions are unchanged.
2. **iOS bundle writer** (Phase 2). Parameterize the bundle writer and sealer by a
   `BundleLayout` (macOS: contents dir `Contents`, executable `MacOS/<n>`; iOS: contents
   dir = bundle root, executable `<n>`), add `ios_info_plist`, and PNG icons.
3. **UIKit bootstrap + transcript** (Phase 3) in `src/target/ios_common/app/`.
4. **Capabilities + runtime proof** (Phase 4).

**Where the risk is.** Phase 3: hand-emitted calls into UIKit with C-ABI struct
arguments (`CGRect` by value to `initWithFrame:` — four `double`s in `d0–d3`) and the
delegate method type encodings. It is de-risked by A-V6 (the exact class/method
shape, already run on both OS versions) and proven first headless, then windowed.

**Rejected alternatives.**
- *`UIApplicationMain` with a nil delegate and no scene manifest* (plan-30): works on
  17.4 today but UIKit logs that the scene lifecycle will be required; the scene path
  is proven on both runtimes (A-V6) and is what F's per-scene title needs.
- *Resources at the bundle root*: collides with reserved names (`Info.plist`,
  `_CodeSignature`, `Frameworks`, the executable, icon files); `Resources/` cannot.
- *`.icns` on iOS*: iOS ignores it; it reads PNGs named by `CFBundleIcons` (A-V14).

## 4. Detailed Design

### 4.1 Bundle layout

```
<name>.app/
  <name>                       ad-hoc bundle-signed Mach-O, 0o755
  Info.plist
  AppIcon60x60@2x.png          120 px   ┐ iPhone
  AppIcon60x60@3x.png          180 px   ┘
  AppIcon76x76@2x~ipad.png     152 px   ┐ iPad
  AppIcon83.5x83.5@2x~ipad.png 167 px   ┘
  Resources/…                  declared resources (only when the project declares any)
  Frameworks/…                 vendored native libraries (only when any)
  _CodeSignature/CodeResources
```

Icons come from `render_png(app_icon, size)` (the manifest `icon` or the default),
composited onto opaque white (iOS draws alpha inconsistently — A-V14 — and the App
Store rejects icons with alpha). Vendored rpath: `@executable_path/Frameworks`
(new `os::IOS_APP_VENDOR_RPATH`). `resource_base_offset(IosApp)` = `(1, "Resources")`.
`native_libs.rs`: `IosApp` vendor dir `build/<name>.app/Frameworks`, resource dir
`build/<name>.app/Resources`.

### 4.2 `Info.plist`

`ios_info_plist(project_name, app_version, platform)`: `CFBundleName`,
`CFBundleDisplayName`, `CFBundleExecutable` = project name; `CFBundleIdentifier` =
`bundle_identifier(name)`; `CFBundlePackageType` `APPL`; `CFBundleShortVersionString`
and `CFBundleVersion` = `app_version`; `CFBundleInfoDictionaryVersion` `6.0`;
`CFBundleSupportedPlatforms` `[iPhoneSimulator]`/`[iPhoneOS]`; `DTPlatformName`
`iphonesimulator`/`iphoneos`; `DTPlatformVersion` `26.2`; `DTSDKName`
`iphonesimulator26.2`/`iphoneos26.2`; `MinimumOSVersion` `17.0`; `LSRequiresIPhoneOS`
true; `UIDeviceFamily` `[1, 2]`; `UILaunchScreen` `{}`;
`UISupportedInterfaceOrientations` (portrait, landscape-left, landscape-right) and
`UISupportedInterfaceOrientations~ipad` (all four); `UIApplicationSceneManifest` =
`{UIApplicationSupportsMultipleScenes: false, UISceneConfigurations:
{UIWindowSceneSessionRoleApplication: [{UISceneConfigurationName: Default,
UISceneDelegateClassName: MFBSceneDelegate}]}}`; `CFBundleIcons` and
`CFBundleIcons~ipad` naming the §4.1 icon files. D adds usage-description keys.

### 4.3 Bootstrap (`src/target/ios_common/app/bootstrap.rs`)

`_main(argc, argv)`:
1. `headless = getenv("MFB_HEADLESS")`. If set: the shared worker shim runs the
   program inline and the finish helper `_exit`s — no UIKit call (A-V9's runner).
2. Register classes (all with `objc_allocateClassPair` / `class_addMethod` /
   `class_addProtocol` / `objc_registerClassPair`):
   - `MFBAppDelegate : UIResponder` — `application:didFinishLaunchingWithOptions:`
     (`"c@:@@"`) returns YES; protocol `UIApplicationDelegate`.
   - `MFBSceneDelegate : UIResponder` — `scene:willConnectToSession:options:`
     (`"v@:@@@"`), `window` (`"@@:"`, returns the associated window); protocol
     `UIWindowSceneDelegate`.
   - `MFBTextView : UITextView` — `mfbWriteString:` (`"v@:@"`): append an attributed
     string (monospaced font, the macOS transcript's colours) to `textStorage`, then
     `scrollRangeToVisible:` the end.
3. `UIApplicationMain(argc, argv, nil, @"MFBAppDelegate")` (never returns).

`scene:willConnectToSession:options:` (main thread): `UIWindow initWithWindowScene:`;
a `UIViewController`; `MFBTextView initWithFrame:` the root view's bounds,
`autoresizingMask` flexible width|height, `editable` NO; `addSubview:`;
`objc_setAssociatedObject([UIApplication sharedApplication], &ASSOC_KEY, textView, RETAIN)`
(the anchor the shared io emitters read); store the window on the scene delegate;
`makeKeyAndVisible`; `pthread_create` the shared worker shim.

Finish path: shared helper (Phase 1) — release `_exit(code)`; `--debug` appends
`Program exited with code N`, honours `MFB_TRANSCRIPT_DUMP` (fd 1), then parks.

### 4.4 Seams

`ios_common` implements `emit_app_program_entry`, `app_mode_data_objects`,
`emit_app_io_write`, `emit_app_io_flush`, `emit_app_io_is_terminal` (shared emitters,
UIKit toolkit), `app_default_window_title` (the project name) and
`app_mode_imports(uses_mouse, uses_canvas)` (UIKit classes `UIApplication`,
`UIResponder`, `UIWindow`, `UIViewController`, `UITextView`, `UIFont`, `UIColor`;
`_UIApplicationMain`; libobjc `_class_addProtocol`, `_objc_getProtocol` beside the
macOS objc set; Foundation as on macOS). The seams for E–I (`emit_app_io_input`,
`emit_app_raw_input_mode`, `emit_app_term_helper`, `emit_app_mode_reconcile`,
`app_mode_reconcile_data_objects`, `emit_app_window_sync`, `app_window_data_objects`,
`emit_canvas_blit`, `emit_metal_init`, `emit_metal_draw`) return
`Err("internal error: <seam> lands in plan-189-<letter>")`; their only callers are the
lowerings of runtime calls this letter leaves out of the capability list (§2), which
`validate_capabilities` rejects first.

### 4.5 Capability list

`ios_common::CAPABILITIES` = the macOS list minus: `process.*` (16, never), `term.*`
(27, F), `canvas.*` (91, I), `audio.*` (14, D), `app.*` (7: five window members G,
`getMode`/`setMode` I), `tls.listenKey` (D), `os.version` (D), the `io` read family
`io.input io.readLine io.readRaw io.readScalar io.readGrapheme io.readKey
io.isInputTerminal` (7, E), and `thread.openStdIn thread.closeStdIn` (2, E).
331 − 166 = 165. Excluding the read family does not break printing programs:
unreachable calls are pruned before the check (`IMPORT io` + `io::print` only → the
NIR names exactly one runtime call, `io.print`; `mfb build -nir`, 2026-11-11). Both backends
return it and `supports_app_mode()` true.

## Compatibility / Format Impact

New output shape `build/<name>.app` (flat) for the two iOS targets. New NIR metadata
already added in A. macOS bundle bytes unchanged (Phase 1 and the sealer
parameterization are byte-identical).

## Phases

> **NOTE — keep the checkboxes current as you go** (see plan-189-A). **An unticked box means NOT DONE.**

### Phase 1 — Extract `src/target/darwin_app/` (byte-identical for macOS)

- [ ] Create `src/target/darwin_app/{mod.rs,io.rs,worker.rs,finish.rs}` with `AppToolkit`; move the io write/flush/is-terminal emitters, the worker shim, the finish helper (exit-code formatting, park, `_exit`, transcript dump) out of `src/target/macos_aarch64/app/{app_io,bootstrap}.rs`, parameterized by `AppToolkit`.
- [ ] macOS calls them with `AppToolkit::APPKIT` (`NSApplication`, `AppKit`, `_mfb_macapp_`).
- [ ] Respect `cargo test --test file_size_budget` (each new file ≤ 1000 code lines; ceilings in `tests/guards/file_size_ceilings.txt` only go down — re-tighten the shrunk macOS files with `MFB_LOC_TIGHTEN=1`).

Acceptance: macOS app output unchanged.
  Check: `scripts/test-accept.sh target/debug/mfb target/accept-actual 'app-*' 'macos-app-mode-*'` → all pass, no golden diff (est. 5 min).
  Check: `bash scripts/test-macapp.sh target/debug/mfb` → pass (est. 4 min; the GUI path is not covered by goldens).
Commit: —

### Phase 2 — Flat bundle, Info.plist, icons, sealing, vendor/resources

- [ ] `src/os/macos/link/bundle_seal.rs`: `BundleLayout` (§3.2); `seal_app_bundle(bundle, layout)`; macOS passes `BundleLayout::MACOS`; `classify` keyed on the layout's relative paths.
- [ ] `src/os/ios/` (new): `write_linked_ios_app_bundle(project_dir, name, image, app_icon, app_version, platform)` writing §4.1 and calling the sealer with `BundleLayout::IOS`; `ios_info_plist` (§4.2); icons via `render_png` + white composite.
- [ ] `src/os/mod.rs`: `IOS_APP_VENDOR_RPATH`; `src/cli/build/native_libs.rs` `IosApp` vendor/resource dirs; `gen_paths.rs:resource_base_offset(IosApp)` → `(1, "Resources")`; `ios_common` `finalize_app_bundle` re-seals with `BundleLayout::IOS`.
- [ ] Tests (`src/os/ios/tests.rs`): plist round-trips through a parser and holds every §4.2 key with the platform's values; icon files exist at the four sizes with no alpha; `seal_app_bundle` on a macOS fixture yields byte-identical `CodeResources` to today (existing `bundle_seal` tests unmodified and green); an iOS fixture yields `_CodeSignature/CodeResources` at the root that lists `Info.plist` and the icons; `resource_base_offset(IosApp)` = `(1,"Resources")`.

Acceptance: the unit-test iOS bundle fixture (a fixed Mach-O image written by `write_linked_ios_app_bundle` into a temp dir) seals and verifies, and macOS sealing is unchanged.
  Check: `cargo test --bin mfb os::ios os::macos::link` → pass; the iOS fixture test also runs `plutil -lint` and `codesign --verify --strict` on the temp bundle when on macOS and asserts both exit 0 (est. 2 min).
Commit: —

### Phase 3 — UIKit bootstrap, transcript, worker

- [ ] `src/target/ios_common/app/{mod.rs,bootstrap.rs,transcript.rs}` per §4.3; seams per §4.4 in `src/target/ios_common/code.rs`; imports in `ios_common/plan.rs`.
- [ ] `ios_common::write_executable`: `IosApp` → lower, plan, encode with the target's `MachPlatform`, `write_linked_ios_app_bundle`; rpath `IOS_APP_VENDOR_RPATH` when vendoring; every other mode → internal error.
- [ ] Spec: new `src/docs/spec/app/08_ios-runtime.md` (bootstrap, classes and type encodings, scene manifest, headless path, finish path, bundle layout, Info.plist keys) with `[[…]]` citations; `app/spec.md` overview and reading order; `01_macos-runtime.md` points at `darwin_app` for the shared emitters.

Acceptance: headless and windowed runs both produce the program's output on both OS versions.
  Check (headless, per runtime 17.4 and 26.2): `mfb build -app -target iossim-aarch64 <fixture>`; `SIMCTL_CHILD_MFB_HEADLESS=1 xcrun simctl spawn <udid> <fixture>/build/<n>.app/<n>` → stdout `hello\nworld\n`, exit 3 (fixture: `io::print("hello")`, `io::print("world")`, exit 3) (est. 3 min).
  Check (windowed): `mfb build -app --debug -target iossim-aarch64 <fixture>`; `xcrun simctl install <udid> …app`; `SIMCTL_CHILD_MFB_TRANSCRIPT_DUMP=1 xcrun simctl launch --console-pty <udid> dev.mfbasic.<n>` → output contains `hello\nworld` (est. 3 min).
  Check: `plutil -lint build/<n>.app/Info.plist && codesign --verify --strict build/<n>.app` on the fixture → OK (est. 1 min).
  Check: `xcrun simctl io <udid> screenshot /tmp/b.png` of a release build that sleeps 5 s after printing → transcript text visible (est. 2 min; the only check that the view is on screen, not just in the text storage).
Commit: —

### Phase 4 — Capabilities, `supports_app_mode`, CLI test

- [ ] `ios_common::CAPABILITIES` per §4.5; both backends report it and `supports_app_mode()` true.
- [ ] `tests/cli/cli_ios_target_identity.rs`: `-app` now builds (exit 0, `build/<n>.app/<n>` is a Mach-O with `LC_BUILD_VERSION` platform 7 / 2); a program calling `process::spawn` → `native backend does not support runtime call 'process.spawn'`; one calling `term::on` → the same error for `term.on`.
- [ ] `src/target/tests/`: the iOS capability list is exactly the macOS list minus the §4.5 exclusions (computed, not hand-listed).

Acceptance: §1 holds; excluded calls fail at build time with the capability error.
  Check: `cargo test --test cli_ios_target_identity && cargo test --bin mfb target::tests` → pass (est. 4 min).
Commit: —

## Validation Plan

- Tests: `src/os/ios/tests.rs`, the bundle-seal tests, the capability-list test, `cli_ios_target_identity`.
- Coverage check: Phase 1's macOS goldens + `test-macapp.sh` prove the extraction kept macOS; the iOS path's coverage is the simulator runs here and C's harness.
- Runtime proof: Phase 3's headless and windowed runs on 17.4 and 26.2.
- Doc sync: `mfb spec app ios-runtime` (new), `mfb spec app macos-runtime` (shared emitters), `mfb spec linker ios-aarch64` (bundle layout section), `mfb man os appResourcePath` (iOS path).
- Final gate (once): `scripts/test-accept.sh target/debug/mfb target/accept-actual` (est. 30 min), `scripts/artifact-gate.sh target/debug/mfb all` (est. 25 min), `bash scripts/test-macapp.sh target/debug/mfb`.

## Decisions

- Scene-based lifecycle with runtime-registered `MFBAppDelegate` + `MFBSceneDelegate` (author) — proven on 17.4 and 26.2 (A-V6); needed by F's scene title.
- `UIDeviceFamily [1, 2]` — owner, 2026-11-11 (iPhone + iPad).
- Program finish mirrors macOS (author): release builds exit with the program's code; `--debug` keeps the transcript open.
- Resources live in `<name>.app/Resources/` (author) — no collision with reserved bundle names.
- Icons are flattened onto white (author) — iOS renders alpha inconsistently (A-V14).

## Corrections

## Summary

The new risk is the hand-emitted UIKit bootstrap; its exact shape already ran on both
target OS versions (A-V6), and it is proven headless before windowed. Everything that
is the same as macOS — io marshalling, worker, finish path — is shared code behind a
byte-identity gate, not a copy.
