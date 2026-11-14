# plan-189-J: iOS device target end to end — signing script, install, on-device proof

Last updated: 2026-11-11
Effort: medium (1h–2h)
Depends on: plan-189-I

Makes `ios-aarch64` output usable on a real iPhone/iPad the way macOS output is used:
`mfb build -app -target ios-aarch64` writes the same ad-hoc-sealed bundle it always
has (as macOS does), and a new `scripts/ios-sign.sh` turns it into a
development-signed, provisioned `.app` and `.ipa` with the developer's own identity
and provisioning profile. Then the parity program runs on a device and its results are
checked.

The single behavioral outcome: `scripts/ios-sign.sh build/<n>.app --identity "Apple
Development: …" --profile <p>.mobileprovision --ipa build/<n>.ipa` produces a bundle
`xcrun devicectl device install app` accepts on a paired iOS 17+ device, and the
parity program launched there writes `PARITY OK` with every line passing.

References:

- plan-189-A (**A-V5** `LC_ENCRYPTION_INFO_64` on the device image, **A-V13** `codesign` re-signs an mfb bundle), plan-189-B (bundle, ad-hoc seal, `Info.plist` `iPhoneOS` keys)
- `scripts/sign-debugger.sh` (the precedent for a user-run signing script in `scripts/`), `scripts/README.md`
- `xcrun devicectl device install app`, `device process launch` (`--console`, `DEVICECTL_CHILD_*`, `--terminate-existing`), `device copy from --domain-type appDataContainer` (Xcode 26 `devicectl` 506.7 `--help`)
- `security cms -D -i <profile>` (decode a provisioning profile)
- `src/docs/man/` (user guide location), `.ai/man-content.md`

## Prerequisites

See plan-189-A §Prerequisites, plus:

| Must be true | Command | Status |
|---|---|---|
| plan-189-I complete | `ls planning/plan-189-I-* 2>/dev/null` → no output | NOT MET |
| A paired iOS 17+ device, in Developer Mode | `xcrun devicectl list devices` → a row with state `connected` and an iOS ≥ 17 | NOT MET ("No devices found.", 2026-11-11) |
| An Apple Development signing identity in the login keychain | `security find-identity -v -p codesigning \| grep "Apple Development"` → one line | MET (`Apple Development: Justin Zaun (26A22N2TGJ)`) |
| An **iOS** development provisioning profile for team 8BU2Y8C5J7 whose app id matches `dev.mfbasic.*` (or the proof app's id), including the device's UDID | `security cms -D -i <p>.mobileprovision \| plutil -extract Entitlements.application-identifier raw -` → `8BU2Y8C5J7.dev.mfbasic.*`; `… ProvisionedDevices` lists the device | NOT MET (`~/Library/MobileDevice/Provisioning Profiles` and Xcode's profile dir are empty; `examples/weather/Test_Weather.provisionprofile` is a macOS profile) |

Everything below is written against the world where these hold.

## 1. Goal

- `scripts/ios-sign.sh <app> --identity <name> --profile <file> [--ipa <out>]`:
  1. refuses a bundle that is not an `ios-aarch64` build (`Info.plist`
     `CFBundleSupportedPlatforms` must be `[iPhoneOS]`);
  2. decodes the profile (`security cms -D -i`), and refuses it unless its
     `application-identifier` (`TEAM.pattern`, `*` wildcard) matches
     `TEAM.<CFBundleIdentifier>` and it has not expired (`ExpirationDate`);
  3. copies it to `<app>/embedded.mobileprovision`;
  4. writes an entitlements plist from the profile's `Entitlements` with
     `application-identifier` = `TEAM.<CFBundleIdentifier>` (the wildcard resolved);
  5. `codesign --force --sign <identity> --entitlements <plist> --generate-entitlement-der <app>`
     (codesign rewrites `_CodeSignature/CodeResources`, replacing mfb's ad-hoc seal);
  6. `codesign --verify --strict --verbose=2 <app>`;
  7. with `--ipa`, zips `Payload/<n>.app` into `<out>` (`ditto -c -k --keepParent`).
- A parity program `tests/ios/device_parity/` exercising, on the device: `io::print`,
  `os::version` (device iOS), `os::uptime`, `fs` write/read under
  `os::userDocumentsPath()`, `crypto::generate`/`sign`/`verify` (P-256), `tls::connect`
  to `127.0.0.1` against its own `tls::listen` (RSA test identity),
  `audio::devices` + a 0.2 s output write, `canvas::listSystemFonts` + `loadSystemFont`
  of the first name (system font files readable from the app sandbox), a headless GPU
  frame (`MFB_CANVAS_GPU=1`), `term::on`/`off`. Each check prints `PASS <name>` or
  `FAIL <name> <detail>`; the program writes all lines and a final `PARITY OK` /
  `PARITY FAIL` to `Documents/parity.txt`.
- `scripts/test-iosdevice.sh <mfb> --device <udid> --identity <name> --profile <file>`:
  build `--debug -app -target ios-aarch64`, sign, install, launch with
  `--console --terminate-existing` and `DEVICECTL_CHILD_MFB_HEADLESS=1`, copy
  `Documents/parity.txt` back (`devicectl device copy from --domain-type appDataContainer
  --domain-identifier <bundle-id>`), pass iff it ends in `PARITY OK`; then one windowed
  launch whose screenshot is taken by hand (devicectl has no screenshot) — the script
  prints the instruction and waits for a `y`/`n` answer, recorded in the run log.
- `mfb man` guide topic `tooling ios` (`src/docs/man/tooling/ios.md`): targets, building,
  the simulator loop (`mfb test -target iossim-aarch64`, `MFB_IOS_SIMULATOR`, `mfb dbg`),
  signing for a device with `scripts/ios-sign.sh`, installing with `devicectl`, what is
  not available on iOS (`process::`, `MFB_CANVAS_VSYNC`), the EC TLS key rule.

### Non-goals (explicit constraints)

- mfb itself does not sign with a real identity (owner: "follow what macOS does — build
  an unsigned app, provide a signing script"); `mfb build` output is unchanged by this letter.
- No App Store submission tooling (asset catalogs, `DTXcode*` keys, upload) — macOS has none.
- No device debugging (plan-189-C decision).

## 2. Current State / Verified properties

- `mfb build -app -target ios-aarch64` (after B) writes an ad-hoc-sealed flat bundle with
  `LC_ENCRYPTION_INFO_64 cryptid 0` (A Phase 3) and `CFBundleSupportedPlatforms = [iPhoneOS]` (B).
- A-V13: `codesign --force --sign "Apple Development: …"` re-signs an mfb-emitted bundle and
  it verifies (`valid on disk`, `satisfies its Designated Requirement`) — measured on a macOS
  bundle; the iOS bundle uses the same signature writer and the flat layout `codesign`
  natively understands for iOS bundles.
- The device oracle (`clang -target arm64-apple-ios17.0`) is unsigned until Xcode signs it
  (no `LC_CODE_SIGNATURE` in `otool -l hello_dev`), i.e. the Apple toolchain's own flow is
  exactly "link, then sign with an identity" — the flow this script reproduces.
- `devicectl` 506.7: `device process launch` supports `--console`, `--terminate-existing`,
  `--start-stopped`, `DEVICECTL_CHILD_` env; `device copy from` reads an app data container.

## 3. Design Overview

A shell script plus a proof harness; no compiler change except bug fixes the proof finds.
**Where the risk is:** the first real device run is the first time `installd`/AMFI judge an
mfb image (the encryption-info offsets, the bundle layout, entitlements) and the first time
the sandbox judges mfb's file/sysctl/dlopen use — every Darwin-shared runtime call so far
ran only on the simulator, whose sandbox is the host's. The parity program is built to
name exactly which runtime area fails.

## Phases

> **NOTE — keep the checkboxes current as you go** (see plan-189-A). **An unticked box means NOT DONE.**

### Phase 1 — `scripts/ios-sign.sh`

- [ ] `scripts/ios-sign.sh` (§1 steps 1–7) and `scripts/test-iosdevice.sh` with its `--sign-only` leg; `scripts/README.md` entries; `cargo test --test scripts_index_is_complete`.
- [ ] Tests (`scripts/test-iosdevice.sh --sign-only`, no device needed): on copies of `mfb build -app -target ios-aarch64 examples/hello_world` — (a) an `iossim-aarch64` build → refused (`not an iPhoneOS bundle`); (b) a copy whose `Info.plist` `CFBundleIdentifier` is set to `com.example.other` (`plutil -replace`) → refused (`profile 8BU2Y8C5J7.<pattern> does not cover com.example.other`); (c) the unmodified copy → `codesign --verify --strict` passes and `codesign -d --entitlements - <app>` shows `application-identifier` = `8BU2Y8C5J7.dev.mfbasic.hello-world`.

Acceptance: a signed, provisioned, verifiable bundle and `.ipa`.
  Check: `bash scripts/ios-sign.sh /tmp/hw/build/hello_world.app --identity "Apple Development: Justin Zaun (26A22N2TGJ)" --profile <p> --ipa /tmp/hw.ipa && unzip -l /tmp/hw.ipa | grep -c 'Payload/hello_world.app/embedded.mobileprovision'` → exit 0, `1` (est. 2 min).
Commit: —

### Phase 2 — Install, run and prove parity on a device

- [ ] `tests/ios/device_parity/` project and the device legs of `scripts/test-iosdevice.sh` (§1); README entry.
- [ ] Fix every `FAIL` the run reports at its root (a device-sandbox difference in a Darwin-shared runtime area is a bug in this plan's parity claim — file or fix per AGENTS.md, and record it in Corrections).
- [ ] `src/docs/man/tooling/ios.md` guide; `mfb man tooling ios` renders with no `[[` leaks.

Acceptance: the parity program passes on a device.
  Check: `bash scripts/test-iosdevice.sh target/debug/mfb --device <udid> --identity "Apple Development: …" --profile <p>` → `PARITY OK`, every line `PASS`, windowed answer `y` (est. 6 min).
Commit: —

## Validation Plan

- Tests: `ios-sign.sh` self-checks; the device parity run.
- Runtime proof: Phase 2 on a physical device.
- Doc sync: `mfb man tooling ios` (new); `mfb spec linker ios-aarch64` (signing is external; `embedded.mobileprovision`); `scripts/README.md`.
- Final gate (once): `bash scripts/test-iosdevice.sh …` (est. 6 min); `MFB_IOSAPP_GUI=1 bash scripts/test-iosapp.sh target/debug/mfb` (simulator unchanged); `scripts/artifact-gate.sh target/debug/mfb all` → 0 diffs; `scripts/test-accept.sh target/debug/mfb target/accept-actual`.

## Decisions

- mfb builds an ad-hoc-sealed app; real signing is a separate script, as for macOS — owner, 2026-11-11.
- The script lives in `scripts/` (author), beside `sign-debugger.sh`, the existing user-run signing helper.
- Development signing only (author); distribution profiles work with the same script but App Store packaging is out of scope, as on macOS.

## Corrections

## Summary

Small in code, decisive in proof: the first time a real device's installer, AMFI and
sandbox judge an mfb image. The script follows Apple's own "link, then sign" flow, and
the parity program is structured to point at the failing area rather than just failing.
