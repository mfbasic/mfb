# bug-1132: the macOS `--app` `CFBundleIdentifier` is the project name unsanitized, so a project name containing `_` gives an invalid bundle ID

Last updated: 2026-11-07
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Fixed
Regression Test: `app_info_plist_sanitizes_bundle_identifier` in
`src/os/macos/link/tests/bundles_and_debug.rs`

A macOS `--app` build writes `CFBundleIdentifier` as `dev.mfbasic.<name>` with the
project `name` copied in verbatim. The manifest accepts names matching
`[A-Za-z0-9_][A-Za-z0-9_.-]*`, but an Apple bundle ID may contain only
`A-Z a-z 0-9 - .`. A project named `my_app`, a valid MFB name, therefore ships
`dev.mfbasic.my_app`, which is not a valid bundle ID. `plutil -lint` passes because
the plist is well-formed; the failure shows up only later, when an App ID with that
identifier cannot be registered on developer.apple.com, so the build cannot be signed
for the App Store.

**The correct behavior a fix produces:** the default macOS bundle ID is
`dev.mfbasic.<name>` with every character outside `A-Z a-z 0-9 - .` replaced by `-`
(so `my_app` → `dev.mfbasic.my-app`), and the plist's `CFBundleIdentifier` always
passes Apple's character rule.

References:

- `planning/app.md` — the `bundleId` item specifies this sanitization and the
  optional `bundleId` override; this bug is that item's first step.
- `src/docs/spec/linker/06_macos-aarch64.md` (`dev.mfbasic.<project>`) and
  `src/docs/spec/app/02_linux-runtime.md`, which already records that macOS
  interpolates the name "verbatim, with no sanitization".
- Found during the 2026-10-31 review of `planning/app.md`.
- Related: bug-960 (`--app` bundles fail `codesign --verify`).


## Cause (coordinator, bug-staging-36)

- Rule: the default `CFBundleIdentifier` passes Apple's character rule: `dev.mfbasic.<name>` with every character outside `A-Z a-z 0-9 - .` replaced by `-`.
- Where: `src/os/macos/link/mod.rs:app_info_plist` formats the name with only `plist_escape`; bug-960 moved the identifier into one `bundle_identifier` function, which the signature also uses.
- Fix: map the name in `bundle_identifier` (one function for the plist and the code signature); `codesign --verify` still passes.

## Failing Reproduction

```
mkdir -p /tmp/bug-bundleid/src && cd /tmp/bug-bundleid
cat > project.json <<'EOF'
{
  "name": "my_app",
  "version": "0.1.0",
  "mfb": "1.0",
  "kind": "executable",
  "mode": "app",
  "sources": [ { "root": "src", "role": "main", "include": ["**/*.mfb"] } ]
}
EOF
printf 'IMPORT io\n\nFUNC main() AS Integer\n  io::print("hi")\n  RETURN 0\nEND FUNC\n' > src/main.mfb
mfb build
grep -A1 CFBundleIdentifier build/my_app.app/Contents/Info.plist
```

- Observed (release `mfb` at `9494e20a3`, macOS aarch64, 2026-10-31):
  `<string>dev.mfbasic.my_app</string>`
- Expected: `<string>dev.mfbasic.my-app</string>`

Contrast: a name that is only `A-Z a-z 0-9 - .` (`hello`, `my-app`) already
produces a valid ID (the existing `app_info_plist` tests use `hello` and `demo`).

## Root Cause

`src/os/macos/link/mod.rs:app_info_plist` formats `dev.mfbasic.{name}` with
`name = plist_escape(project_name)`. `plist_escape` escapes only the XML entities;
nothing maps the name onto the bundle-ID character set. `src/manifest/fields.rs:validate_name`
deliberately allows `_` because the name is used as a path component, so the
manifest check does not stop it.

## Goal

- `app_info_plist("my_app", ..)` contains `<string>dev.mfbasic.my-app</string>`, and
  for any name `validate_name` accepts, the bundle ID matches `^[A-Za-z0-9.-]+$`.

### Non-goals (must NOT change)

- `validate_name` stays as it is: the name is a path component, and narrowing it would
  reject existing projects.
- `CFBundleName` and `CFBundleExecutable` keep the unmodified name, since the
  executable path is `Contents/MacOS/<name>`.
- The Linux GTK application ID (`src/target/linux_gtk/mod.rs:gtk_app_id`) keeps its own
  `[A-Za-z0-9_]` rule. GTK/D-Bus need it, and it maps `-` to `_`, the reverse of what
  macOS needs. Making the two platforms agree is not this bug.
- Rejecting the name at build time instead of sanitizing it is the wrong fix: the name
  is legal and the build should just work.

## Blast Radius

Found with `grep -rn "dev\.mfbasic" src`:

- `src/os/macos/link/mod.rs:app_info_plist`: fixed by this bug.
- `src/target/linux_gtk/mod.rs:gtk_app_id` and `src/os/linux/appdir.rs` (`.desktop`
  entry): unaffected. They already sanitize to the GTK rule.
- `src/docs/spec/app/02_linux-runtime.md`: the "macOS interpolates … verbatim"
  paragraph must be updated to the new macOS rule in the same change.
- `src/docs/spec/linker/06_macos-aarch64.md`: update `dev.mfbasic.<project>` to say
  the name is sanitized.

## Fix

1. **Test first.** Add `app_info_plist_sanitizes_bundle_identifier` to
   `src/os/macos/link/tests/bundles_and_debug.rs`, asserting `my_app` →
   `dev.mfbasic.my-app`. It must fail at HEAD.
   Commit:
2. **Fix.** Sanitize the name in `app_info_plist` (outside `A-Z a-z 0-9 - .` → `-`)
   and update both spec paragraphs. Landing tier: the new test, the macOS link tests,
   and the macOS artifact gate (`scripts/artifact-gate.sh <mfb> all`). App-mode
   fixtures with `_` in their names do exist (for example
   `tests/syntax/app/app_window_invalid`). `grep -rl CFBundleIdentifier tests` finds
   no golden that records the plist, so no golden diff is expected; any diff
   is a bug-hunt trigger.
   Commit:

## Resolution (2026-11-07)

`src/os/macos/link/mod.rs:bundle_identifier` maps every character of the name outside
`A-Z a-z 0-9 - .` to `-`. It is the one function both the `Info.plist`
(`app_info_plist`) and the bundle code signature (`macho.rs:ExecutableShape::sign`,
`bundle_seal.rs`) read, so the plist and the signed identifier agree.

- RED at HEAD: `cargo test --release --bin mfb -- app_info_plist_sanitizes_bundle_identifier`
  failed on the `dev.mfbasic.my-app` assertion; GREEN after the fix.
- The reproduction above, built with the fixed compiler: `grep -A1 CFBundleIdentifier`
  prints `<string>dev.mfbasic.my-app</string>`; `codesign --verify --strict --verbose=2
  build/my_app.app` prints "valid on disk" and "satisfies its Designated Requirement";
  `codesign -dv` reports `Identifier=dev.mfbasic.my-app`.
- Goldens expected to move: none. `grep -rl CFBundleIdentifier tests` finds no golden that
  records the plist, and `grep -rl "dev\.mfbasic" tests` finds only
  `tests/cli/cli_macho_apple_tools.rs` and `tests/cli/cli_linux_app_mode.rs` (no golden
  records the signed identifier). Any diff is a bug-hunt trigger.
- Spec: `src/docs/spec/app/02_linux-runtime.md` (the "verbatim" paragraph now states the
  macOS rule) and `src/docs/spec/linker/06_macos-aarch64.md` (`Info.plist` keys and the
  escaping paragraph).
- Deleted: nothing.

