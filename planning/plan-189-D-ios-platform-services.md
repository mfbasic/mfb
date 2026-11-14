# plan-189-D: iOS platform services — `os::version`, `audio::`, `tls::listenKey`, privacy keys

Last updated: 2026-11-11
Effort: large (3h–1d)
Depends on: plan-189-C

Ports the four macOS service implementations that are macOS-only APIs to their iOS
equivalents, enables their runtime calls, and makes the bundle declare the
privacy usage strings iOS requires. After this letter the only macOS runtime calls
still missing on iOS are the UI families (E, F, G, I) and `process.*` (never).

The single behavioral outcome: on the simulator, `os::version()` returns the iOS
version; `audio::devices()` lists the session's ports and an output stream plays
and an input stream reads; `tls::listen` serves a TLS client with an RSA and an EC
key; a program using `process::` fails to build with an iOS-specific message.

References:

- plan-189-A (**A-V11** `kern.osproductversion` is the host version in the simulator; SDK availability notes), plan-189-C (`test-iosapp.sh`, simulator runner)
- `src/codegen/builtins/os/func_version.rs:lower_version`
- `src/codegen/builtins/audio/` — `func_devices.rs:lower_devices`, `gen_macos_devices.rs`,
  `gen_shared.rs` (`dispatch_open`, `AudioBackend::select`), `gen_macos_stream/`, `gen_macos_io.rs`
- `src/codegen/builtins/tls/gen_shared.rs:lower_tls_listen_helper`, `tls/gen_macos/mod.rs`
  (`SERVER_SYMBOLS`, `MACSEC`), `tls/helper_server_key.rs` (key classification, `__tls_sec1Curve`)
- `mfb spec stdlib transports` (`src/docs/spec/stdlib/17_transports.md` — server key import rules per backend)
- `src/os/ios/` (B's `ios_info_plist`), `src/target/ios_common/` (capabilities, `validate`)
- `mfb man os version`, `mfb man audio devices`, `mfb man tls listen`, `mfb man process`
- `.ai/net-tls.md`, `.ai/compiler.md`, `.ai/man-content.md`

## Prerequisites

See plan-189-A §Prerequisites, plus:

| Must be true | Command | Status |
|---|---|---|
| plan-189-C complete | `ls planning/plan-189-C-* 2>/dev/null` → no output | NOT MET |

## 1. Goal

- `os.version` enabled: `NSProcessInfo.operatingSystemVersion` formatted
  `major.minor` (plus `.patch` when patch ≠ 0) — `17.4`, `26.2` in the simulator.
- `audio.*` (14 calls) enabled through AVAudioSession + the existing AudioQueue code.
- `tls.listenKey` enabled through `SecCertificateCreateWithData`,
  `SecKeyCreateWithData`, `SecIdentityCreate`.
- `Info.plist` carries `NSMicrophoneUsageDescription` when the program can open an
  audio input, and `NSLocalNetworkUsageDescription` when it uses the network.
- A program using any `process::` member fails to build on iOS with
  `error: process:: is not available on iOS (an iOS app cannot start processes): process.<call>`.

### Non-goals (explicit constraints)

- macOS output unchanged: every change is an `Ios` arm or iOS-only code; the shared
  AudioQueue and Network.framework paths are not touched except to call the new
  session setup from the `Ios` arm.
- No audio interruption/route-change surface (phone calls, headphones unplugged);
  macOS has none. The AudioQueue's existing error/xrun reporting is what a program sees.
- No new error codes; iOS failures map onto the codes macOS raises for the same condition.

## 2. Current State

- `os::version` = `sysctlbyname("kern.osproductversion", buf, &len=128, NULL, 0)` on
  macOS (`func_version.rs:lower_version`); in the simulator that is the **host** macOS
  version (A-V11). After plan-189-A the `Ios` arm is an internal error and `os.version`
  is not in the iOS capability list.
- `audio::devices` on macOS enumerates the CoreAudio HAL (`AudioObjectGetPropertyData`,
  `gen_macos_devices.rs`) — no public header on iOS (A §API availability). Streams
  use AudioQueue (`AudioQueueNewOutput/NewInput…`), which is `ios(2.0)`.
  `audio::AudioDevice` = `{ id, name, canInput, canOutput, isDefaultInput, isDefaultOutput }`;
  on macOS an empty enumeration raises `ErrAudioUnavailable` (`func_devices.rs` `DESC`).
- `tls::listen` on macOS imports the key with `SecItemImport` (no format hint) and
  builds the identity with `SecIdentityCreate` (`tls/gen_macos/mod.rs`, `SERVER_SYMBOLS`);
  the MFBASIC helper has already classified the key and hands the native listener the
  PKCS#8 form and the algorithm's own form (PKCS#1 for RSA, SEC1 with `[0]` curve for EC)
  (`helper_server_key.rs`, `mfb spec stdlib transports`). `SecItemImport` is `ios(NA)`.

### Measured populations

| What | Count | Command |
|---|---|---|
| `audio.*` runtime calls | 14 | `sed -n '/fn capabilities/,/^    }/p' src/target/macos_aarch64/mod.rs \| grep -c '"audio\.'` |
| `process.*` runtime calls | 16 | same with `'"process\.'` |
| macOS-only symbols this letter replaces | 3 groups | `AudioObjectGetPropertyData(Size)`; `SecItemImport`; `sysctlbyname("kern.osproductversion")` |

### Verified properties (probes 2026-11-11)

- `NSProcessInfo.operatingSystemVersion` → `17.4.0` / `26.2.0` on the two runtimes
  (A-V11). It returns a 24-byte struct, so on arm64 the caller passes the result
  buffer in `x8` to plain `objc_msgSend` (AAPCS64 indirect result; there is no
  `_stret` variant on arm64).
- `SecKeyCreateWithData` on iOS (26.2 simulator, `key/k.c`, `key/r.c`): RSA **PKCS#1**
  DER → OK; RSA PKCS#8 → FAIL; EC SEC1 DER (with or without the public key) → FAIL;
  EC **X9.63** `04‖X‖Y‖D` → OK. So the iOS EC path needs the public point, which SEC1
  carries in its optional `[1] publicKey` (OpenSSL `ecparam -genkey` writes it).
- `SecIdentityCreate` is `ios(11.2)`; `SecCertificateCreateWithData` is `ios(2.0)`
  (26.2 SDK `Security.framework/Headers/SecIdentity.h`, `SecCertificate.h`).
- `dlopen` of the absolute Security/Network/CoreFoundation paths works in the simulator
  (A §API availability) — the macOS TLS backend's loading strategy carries over.

## 3. Design Overview

Four independent ports, each its own phase, each enabling its runtime calls:

1. **`os::version`** — `Ios` arm: `[NSProcessInfo processInfo]`,
   `operatingSystemVersion` (x8 → 24-byte stack buffer), format the three integers
   with the existing integer-to-decimal emitter into a fresh `String`.
2. **`tls::listenKey`** — `Ios` arm of `lower_tls_listen_helper`: certificate via
   `SecCertificateCreateWithData(NULL, certDER)`; key via `SecKeyCreateWithData` with
   `kSecAttrKeyTypeRSA` + the PKCS#1 form, or `kSecAttrKeyTypeECSECPrimeRandom` + an
   X9.63 blob built by a new MFBASIC helper `__tls_sec1ToX963(der, outer)` (reads the
   SEC1 `privateKey` OCTET STRING and `[1] publicKey` BIT STRING); then
   `SecIdentityCreate(NULL, cert, key)` and the existing `sec_identity_create` /
   Network.framework listener path. A SEC1 key without `[1]` → `ErrTlsFailed`,
   message `EC key lacks its public key (required on iOS) (<keyPath>)`, raised where the
   macOS import failure is raised.
3. **Audio** — a shared session step `emit_ios_audio_session` run once per process
   before the first device enumeration or stream open (a process-global once-word):
   `[AVAudioSession sharedInstance]`, `setCategory:AVAudioSessionCategoryPlayAndRecord
   withOptions:(DefaultToSpeaker | MixWithOthers | AllowBluetoothA2DP) error:`,
   `setActive:YES error:`; failure → `ErrAudioUnavailable`. `audio::devices` on iOS:
   inputs = `availableInputs` (`AVAudioSessionPortDescription`: `UID` → `id`, `portName`
   → `name`, `canInput`), outputs = `currentRoute.outputs` (`canOutput`); a port present
   in both lists is one record with both flags; `isDefaultInput`/`isDefaultOutput` =
   present in `currentRoute.inputs`/`.outputs`. Empty → `ErrAudioUnavailable` (as macOS).
   `openInputDevice(id)`: `setPreferredInput:` the matching port, then the shared
   AudioQueue input path; `openOutputDevice(id)`: accepted only for an id in
   `currentRoute.outputs`, else the error macOS raises for an unknown device id.
   Streams otherwise run the unchanged AudioQueue code (`gen_macos_stream/`, `gen_macos_io.rs`).
4. **Privacy keys and `process::`** — `ios_info_plist` gains
   `NSMicrophoneUsageDescription` = `"<Name> records audio from the microphone."` when the
   module calls `audio.openInput`/`audio.openInputDevice`, and
   `NSLocalNetworkUsageDescription` = `"<Name> connects to devices on your local network."`
   when it calls any `tcp.*`, `udp.*`, `tls.*`, `net.*` runtime call (http lowers onto
   those). The iOS backend's `validate` rejects `process.*` with the §1 message before
   the generic capability check.

**Where the risk is.** Audio: session configuration on a real audio stack, called
from the worker thread (the 26.2 SDK's `AVAudioSession.h` makes no main-thread
requirement and no thread-safety statement either way, so Phase 3's simulator cases,
which make every call from the worker, are the proof — headless mode has no main run
loop to hop to). TLS is bounded: the identity is the only new part, and the
probe already proved which key forms import.

**Rejected alternatives.** *Explicit microphone permission request
(`AVAudioApplication requestRecordPermission…`)*: macOS lets the system prompt on first
use; iOS does the same when the AudioQueue starts, so a block-callback round trip
would add behavior macOS does not have. *Computing a missing EC public point*
(owner chose rejection). *`SecPKCS12Import`*: needs a PKCS#12 container mfb would have
to synthesize.

## Phases

> **NOTE — keep the checkboxes current as you go** (see plan-189-A). **An unticked box means NOT DONE.**

### Phase 1 — `os::version`

- [ ] `func_version.rs:lower_version` `Ios` arm (§3.1); `ios_common` imports `_OBJC_CLASS_$_NSProcessInfo` (Foundation) for `os.version`; add `os.version` to `ios_common::CAPABILITIES`.
- [ ] `mfb man os version` (`func_version.rs` `DESC`): the iOS source and format.
- [ ] Tests: a `scripts/test-iosapp.sh` case printing `os::version()` → equals `SIMULATOR_RUNTIME_VERSION` with a trailing `.0` dropped, on both runtimes.

Acceptance: correct version on both runtimes; the acceptance corpus's `os.mfb` passes on iOS.
  Check: `bash scripts/test-iosapp.sh target/debug/mfb` → version case passes (est. 7 min).
  Check: C's corpus check with `src/io.mfb` alone removed → host and simulator outputs identical (est. guess 10 min).
Commit: —

### Phase 2 — `tls::listenKey`

- [ ] `tls/helper_server_key.rs`: `__tls_sec1ToX963` (MFBASIC); unit coverage through a `tests/rt-behavior/tls/` fixture is host-only, so its byte logic is tested by the iOS case below plus an inline `TESTING` case on a fixed SEC1 vector.
- [ ] `tls/gen_shared.rs:lower_tls_listen_helper` `Ios` arm and a `tls/gen_ios/` module (§3.2), reusing `gen_macos`'s listener/connection code for everything after the identity; the iOS server symbol table swaps `SecItemImport` for `SecCertificateCreateWithData` + `SecKeyCreateWithData` + `kSecAttrKeyType*`/`kSecAttrKeyClass*`.
- [ ] Add `tls.listenKey` to `ios_common::CAPABILITIES`.
- [ ] Spec: `17_transports.md` server-key section — the iOS import rule and the EC-public-key requirement; `mfb man tls listen` notes it.
- [ ] Tests: `test-iosapp.sh` cases — a program that listens with the RSA identity from `scripts/gen-test-tls-identity.sh` and with an EC P-256 leaf the case issues from that script's CA (`openssl ecparam -name prime256v1 -genkey` + `openssl x509 -req -CA ca.pem -CAkey ca-key.pem`, SAN `IP:127.0.0.1`), connects to itself from a `thread::` worker with `tls::connect`, round-trips a line → prints it; a SEC1 key without its public key → `ErrTlsFailed` with the §3.2 message.

Acceptance: RSA and EC servers serve on the simulator; the no-public-key case fails cleanly.
  Check: `bash scripts/test-iosapp.sh target/debug/mfb` → the three TLS cases pass (est. 8 min).
Commit: —

### Phase 3 — Audio

- [ ] `audio/gen_ios_session.rs` (session step, once-word data object), `audio/gen_ios_devices.rs` (§3.3); `Ios` arms in `func_devices.rs`, `gen_shared.rs:dispatch_open` (session step, then the shared AudioQueue path; device selection for the `*Device` forms).
- [ ] `ios_common` imports: `AVFAudio` `_OBJC_CLASS_$_AVAudioSession`, `_AVAudioSessionCategoryPlayAndRecord`; AudioToolbox/CoreAudio as macOS minus the HAL symbols. Add all 14 `audio.*` calls to `ios_common::CAPABILITIES`.
- [ ] `mfb man audio devices` / `openInputDevice` / `openOutputDevice`: iOS id is the AVAudioSession port UID; output-device rule.
- [ ] Tests: `test-iosapp.sh` cases (simulator, with `xcrun simctl privacy <udid> grant microphone dev.mfbasic.<n>` before launch): `audio::devices()` non-empty with at least one `canOutput`; open output, write 0.5 s of a 440 Hz tone, close → exit 0; open input, `readTimeout` 4800 frames → returns 4800 frames (content not checked — the simulator mic may be silent); `openOutputDevice("not-a-port")` → the macOS unknown-device error code.

Acceptance: the audio cases pass on both runtimes.
  Check: `bash scripts/test-iosapp.sh target/debug/mfb` → audio cases pass (est. 9 min).
Commit: —

### Phase 4 — Privacy keys and the `process::` message

- [ ] `src/os/ios/`: `ios_info_plist` takes the module's privacy needs (computed in `ios_common` from the NIR runtime calls) and emits the §3.4 keys.
- [ ] `ios_common` `validate`: `process.*` → the §1 error.
- [ ] `mfb man process` package page: "not available on iOS".
- [ ] Tests: `src/os/ios/tests.rs` — plist with/without each key by module content; `tests/cli/cli_ios_target_identity.rs` — `process::spawn` program → exact §1 message, exit 1.

Acceptance: the keys appear exactly when needed; `process::` fails clearly.
  Check: `cargo test --bin mfb os::ios && cargo test --test cli_ios_target_identity` → pass (est. 4 min).
Commit: —

## Validation Plan

- Tests: `test-iosapp.sh` cases above; `os::ios` unit tests; `cli_ios_target_identity`.
- Coverage check: the iOS capability-list test (B) now expects 331 − 16 (process) − 27 (term) − 91 (canvas) − 7 (app) − 9 (io read family + stdin) = 181 calls.
- Runtime proof: Phases 1–3 on the 17.x and 26.x simulators.
- Doc sync: `mfb man os version`, `mfb man audio …`, `mfb man tls listen`, `mfb man process`, `mfb spec stdlib transports`, `mfb spec app ios-runtime` (Info.plist privacy keys).
- Final gate (once): `bash scripts/test-iosapp.sh target/debug/mfb` (est. 12 min); `scripts/artifact-gate.sh target/debug/mfb all` (est. 25 min) → 0 diffs on every non-iOS golden; `bash scripts/check-tls-loopback.sh` (macOS TLS server unchanged).

## Decisions

- An EC TLS key without its embedded public point is rejected on iOS with
  `ErrTlsFailed` — owner, 2026-11-11.
- `process::` is never available on iOS (A §Decisions); it gets a specific build error (author).
- Audio session = PlayAndRecord with DefaultToSpeaker | MixWithOthers | AllowBluetoothA2DP (author): mixing with other apps matches macOS, where an mfb program's audio never silences others.
- No explicit microphone-permission request (author): the system prompts on first use, as on macOS.
- Usage strings are fixed text naming the app (author); App Store review wording is the developer's concern and outside parity.

## Corrections

## Summary

Four small, independent ports of macOS-only APIs to their public iOS equivalents,
each proven on the simulator. The only real unknown, which EC key forms iOS imports,
was settled by probe before writing.
