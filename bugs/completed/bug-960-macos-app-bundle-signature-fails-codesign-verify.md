# bug-960: `mfb build --app` bundles fail `codesign --verify` ("code has no resources but signature indicates they must be present")

Last updated: 2026-10-05
Effort: medium (1h–2h)
Severity: LOW
Class: Correctness (owner-confirmed: bundles must be signable and verify)

Status: Fixed (bs35-agent-a)
Regression Test: `cli_macho_apple_tools::codesign_verifies_an_app_bundle_and_its_executable`; unit `os::macos::link::tests::bundles_and_debug::{a_written_bundle_is_sealed_and_resealed, the_seal_classifies_files_by_codesigns_default_rules}`

**Owner decision (2026-10-05):** `.app` bundles must be signable and must pass verification. `mfb build --app`
produces a bundle whose signature is a proper bundle signature: the code directory
covers the bundle's resources (`_CodeSignature/CodeResources`) and `Info.plist`, so that
`codesign --verify --deep --strict <name>.app` succeeds. The bundle can also be re-signed
with a real identity (`codesign --force --sign <identity> <name>.app`, and the
`mfb build --sign` path if it applies to bundles) and still verify. Console outputs keep
passing as today.

The macOS linker gives every executable an ad-hoc, linker-signed CodeDirectory with no special
slots (`nspecial=0`). That is a valid signature for the console `build/<project>.out`
(`codesign -v` passes, measured). But once the same Mach-O is written to
`build/<project>.app/Contents/MacOS/<project>` it is the main executable of a bundle, and
`codesign` then requires the CodeDirectory to bind `Info.plist` and a `_CodeSignature/CodeResources`
seal. Both the bundle and the inner executable fail verification:

```
codesign -v app1/build/app1.app
app1/build/app1.app: code has no resources but signature indicates they must be present   (rc=1)
codesign -dvvv app1/build/app1.app  ->  Info.plist=not bound, Sealed Resources=none
```

The bundle still launches locally (measured: `open app1.app` rc=0, executable exits 0), so this
is not a load failure today. It is classed UNCLEAR because the spec never states what a bundle's
signature must satisfy: `mfb spec linker macos-aarch64` says "arm64 macOS refuses to run an
unsigned binary, so the linker always emits an ad-hoc code signature" and, for signed builds,
"so the ad-hoc signature covers the sealed blob and `codesign -v` passes" — a reader expects
`codesign -v` to pass for every output, and it does not for `.app`. Consequences (hypotheses,
not measured): `spctl --assess` fails (measured: `spctl -a -vv app1.app` → `invalid API object
reference`), and TCC/LaunchServices treat the bundle as having an invalid signature, which
matters because the generated Info.plist carries `NSDocumentsFolderUsageDescription` (a TCC prompt).

Owner decision needed: either (a) sign bundles as bundles (bind Info.plist in special slot -1,
emit `Contents/_CodeSignature/CodeResources` and hash it in slot -3, `Info.plist` hash), or
(b) document that `--app` bundles are intentionally not bundle-signed and that `codesign -f -s -
<name>.app` must be run before distribution (measured: re-signing with
`codesign -f -s - resigned.app` makes `codesign -v` pass).

References:

- `mfb spec linker macos-aarch64` ("Ad-hoc code signing", "App-mode bundle", "Bundle
  generation contract")


## Cause (coordinator, bug-staging-35)

- Rule: an `--app` bundle is signed as a bundle, so `codesign --verify` passes on the `.app` and the inner executable (owner decision above = option (a)): Info.plist bound in its special slot, a `_CodeSignature/CodeResources` seal over every bundle resource including `Contents/Frameworks/*`.
- Where: `src/os/macos/link/commands.rs:code_signature` signs the Mach-O alone before the bundle exists; `src/os/macos/link/mod.rs:write_app_bundle` adds Info.plist/icons afterwards, so nothing binds them.
- Fix: assemble the bundle's contents first, then sign the executable with the Info.plist and CodeResources hashes in their special slots (one signing path; console `.out` signature bytes must not change).

## Failing Reproduction

```
cd /tmp && /tmp/hardening/mfb-head init app1 && /tmp/hardening/mfb-head build -q --app app1
codesign -v app1/build/app1.app; echo rc=$?
codesign -v app1/build/app1.app/Contents/MacOS/app1; echo rc=$?
```

- Observed: both print `code has no resources but signature indicates they must be present`, rc=1.
- Expected (per (a)): both rc=0.

Contrast: console `build/app1.out` → `codesign -v` rc=0; same bundle after
`codesign -f -s -` → rc=0.

## Root Cause

`src/os/macos/link/commands.rs:code_signature` builds a single CodeDirectory (identifier
`mfb.<project>`, `nspecial = 0`, `flags = adhoc|linker-signed`) over the Mach-O alone;
`src/os/macos/link/mod.rs:write_app_bundle` writes that same bytes into the bundle and adds
`Info.plist`/`AppIcon.icns` afterwards, so nothing binds them and no `CodeResources` exists.

## Goal

- Owner picks (a) or (b); for (a) `codesign -v` passes on the `.app` and on the inner executable.

### Non-goals (must NOT change)

- Console-output signature bytes and the two-pass size-settle encode.

## Blast Radius

- `write_app_bundle` (+ vendored `Contents/Frameworks/*` libraries, which a bundle seal must
  also cover) — fixed by this bug.
- Console `.out` — unaffected (measured valid).

## Resolution (bs35-agent-a, 2026-11-07)

- One signature encoder, `commands.rs:signature_superblob`: `code_signature` (console: identifier `mfb.<name>`,
  `adhoc|linker-signed`, no special slots, one blob — byte-identical output) and `bundle_code_signature` (the shape
  `codesign -s -` gives a bundle executable: identifier `dev.mfbasic.<name>`, `adhoc`, special slots -1 Info.plist,
  -2 empty requirements, -3 CodeResources, plus the requirements blob and an empty CMS wrapper). Measured against
  `codesign -f -s -` on the same bundle with `/tmp/bs35a-960/sigdump.py`: same slot count (`hashes=26+3`), flags,
  identifier, blob set.
- `macho.rs:ExecutableShape::Bundle` sizes `LC_CODE_SIGNATURE` for the bundle signature (its length depends only on
  the image length and identifier) with a placeholder seal.
- `bundle_seal.rs:seal_app_bundle` seals the bundle as it stands: writes `Contents/_CodeSignature/CodeResources`
  (`files`/`rules` v1 by SHA-1 — `codesign` refuses a seal without them, measured — and `files2`/`rules2` v2 by
  SHA-256, nested Mach-O under `Frameworks/` etc. by its arm64 SHA-256 cdhash with requirement `cdhash H"…"`), then
  rewrites the executable's signature in place. `write_app_bundle` seals after writing the executable, Info.plist
  and icon; the macOS backend's `finalize_app_bundle` seals again after the build copies vendored libraries and
  declared resources in. Nested code with no such signature (an unsigned dylib, a non-Mach-O file under
  `Frameworks/`) fails the build naming the file: `codesign -f -s -` refuses the same bundle ("code object is not
  signed at all ... In subcomponent"), measured.
- New dependency: `sha1 = "0.10"` (already in `Cargo.lock` as a transitive dependency, 0.10.7).
- Measured (macOS aarch64): `mfb init app1 && mfb build -q --app app1`: `codesign -v` on the `.app` and on
  `Contents/MacOS/app1` rc=0 (main: rc=1, "code has no resources..."), `codesign -v --deep --strict` rc=0,
  `open -W -n app1.app` rc=0, `codesign -f -s -` then verify rc=0; a bundle vendoring libsndfile verifies, its
  files2 cdhash equals the one `codesign` writes; changing a sealed resource or adding a file fails verification
  ("a sealed resource is missing or invalid"). Console `build/app1.out` is byte-identical to main's (`cmp`).
  `spctl -a` rejects the ad-hoc bundle exactly as it rejects one `codesign -s -` signed (no identity, not notarized).
- The unit test `a_vendoring_bundle_differs_from_the_console_binary_by_exactly_the_rpath` asserted the bundle
  executable byte-identical to the console `.out` (plan-46-D, 2820fd390). The owner ruling above disproves that line:
  the bundle executable must bind `Info.plist`, which the console one cannot, so their signatures (and the
  `LC_CODE_SIGNATURE`/`__LINKEDIT` sizes holding them) differ. Only those assertions changed (it and the same line in
  `writes_and_launches_app_bundle`): the images are compared with the signature and its two size fields set aside.
- Spec `linker macos-aarch64` ("Ad-hoc code signing", "Bundle generation contract") updated.

Expected golden moves: none known. The bundle executable's bytes change (signature only); acceptance goldens of
`--app` fixtures are `build.log`/`.ast`/`.ir` (no bundle bytes).
