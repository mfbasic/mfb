# macOS app packaging: bundle ID, Info.plist, entitlements, signing

Windows counterpart: `planning/app-win.md`. Both files share the project.json
changes below.

## project.json changes (shared by every target)

### `version` becomes an object

```json
"version": { "major": 1, "minor": 2, "patch": 3, "build": 4 }
```

* All four fields are required, and each is a whole number from 0 to 65535 (the
  Windows limit for one version part). Anything else, including the old string
  form, is a project.json error.
* `major.minor.patch` is the version users see. `build` is a counter that only
  ever goes up: it is never reset, not even when `patch`, `minor` or `major` goes
  up. Every upload to any store raises it. The compiler can't check this (it has
  no record of earlier uploads); the man page states it.
* Applies to every project, not just app mode. Every `project.json` in the tree
  moves to the object form: 1,917 files at the time of writing, counted with
  `grep -rlE '"version": *"[0-9]+\.[0-9]+\.[0-9]+"' --include=project.json . | wc -l`.
  Every golden and test that records a version moves with them.
* Code that reads the project version (`manifest::project_version`, the `.mfp`
  package metadata, `mfb info`, signing, publish/verify, audit) reads the object.
  Where a single string is still needed (the `.mfp` header, package resolution in
  `compare_versions`), it is `major.minor.patch.build`.
    - Already-published `.mfp` packages carry three-part versions.
      `compare_versions` pads a missing part with `0`, so `1.2.3` and `1.2.3.0`
      are equal and old and new packages order correctly. A test pins this.
    - The `-prerelease` suffix `compare_versions` accepts has no place in the
      object form. No project uses one
      (`grep -rhoE '"version": *"[0-9.]+-' --include=project.json .` is empty);
      the object form drops it.
* A dependency entry's `version` (what this project requires of a package, edited
  by `json_edit.rs`) is a separate field and stays as it is.
* How each target uses the four numbers:

| Target | Field | Value |
| --- | --- | --- |
| macOS | `CFBundleShortVersionString` | `major.minor.patch` |
| macOS | `CFBundleVersion` | `build` (digits only, no dot) |
| Windows | `Identity/@Version` | `major.minor.patch.0` (see `planning/app-win.md`) |
| Windows | `.exe` `VS_VERSIONINFO` | `major.minor.patch.build` |

Every number shown is the number written in project.json; there is no formula.

### Target-specific keys go under a `<target>` object

Anything that only one target uses lives under an object named for that target,
using the `os::name` spelling (`macos`, `linux`, `windows`). Shared keys stay at
the top level.

```json
{
  "name": "weather",
  "version": { "major": 1, "minor": 0, "patch": 0, "build": 1 },
  "bundleId": "com.example.weather",
  "grants": { "downloads": "readWrite" },
  "macos": {
    "provisioningProfile": "Test_Weather.provisionprofile",
    "microphoneUsageDescription": "Records audio for voice notes.",
    "encryptionExportComplianceCode": "..."
  },
  "windows": {
    "publisher": "CN=Contoso"
  }
}
```

Top level (shared):

| Key | Type | Used for |
| --- | --- | --- |
| `version` | Object | above |
| `bundleId` | String | macOS `CFBundleIdentifier`, Windows `Identity/@Name` |
| `grants` | Object | file-access grants (below) |

`macos` object:

| Key | Type | Used for |
| --- | --- | --- |
| `provisioningProfile` | String (path) | App Store provisioning profile; also the source of the team ID |
| `microphoneUsageDescription` | String | `NSMicrophoneUsageDescription` |
| `encryptionExportComplianceCode` | String | `ITSEncryptionExportComplianceCode` |

`windows` object: see `planning/app-win.md`.

* Every `<target>` object is validated on every build, whatever the target, so a
  typo in `windows` is caught on a macOS build. Unknown keys and wrong types are
  project.json errors.
* Only the object for the target being built is used.

### `bundleId`

* Not present: the bundle ID is `dev.mfbasic.<name>`, with `<name>` sanitized.
  Bundle IDs may only contain `A-Z a-z 0-9 - .`; replace anything else with `-`.
  Today the name is copied in unsanitized (bug-1132), so `my_app` ships
  `dev.mfbasic.my_app`.
* Present: the bundle ID is `<bundleId>`. It is validated, not sanitized: only
  `A-Z a-z 0-9 - .`, at least two dot-separated parts, no empty part. Anything
  else is a project.json error.
* The project `name` already matches `[A-Za-z][A-Za-z0-9_.-]*` (`is_valid_name`
  in `src/manifest/config.rs`), so it is safe to put in the generated shell and
  batch scripts without escaping.
* Linux keeps its own GTK app ID rule (`gtk_app_id`, `[A-Za-z0-9_]`). Not changed here.

### Team ID (no `teamId` key)

* The team ID comes from `macos.provisioningProfile`. The profile is a CMS-signed
  plist; its `TeamIdentifier` array holds the team ID. Take the bytes from the
  first `<?xml` to the first `</plist>` after it, parse them with the plist
  parser, and read `TeamIdentifier[0]`. (`security cms -D` isn't used: the
  compiler may run on a machine without it.)
* The compiler extracts data from the profile; it does **not** verify the CMS
  signature or that Apple will accept the profile. `codesign` and App Store
  Connect do that.
* Each of these falls back to the `TEAM_ID` placeholder with a post-compile
  message naming the cause, which breaks store signing on purpose:
    - the profile file is missing or unreadable (`<path>: <errno text>`)
    - no `<?xml … </plist>` in it, or the plist doesn't parse
    - no `TeamIdentifier`, or it is empty
* `ExpirationDate` in the past: post-compile message (signing still runs; the
  upload will fail).
* `Entitlements/application-identifier` doesn't match `<teamId>.<bundleId>`:
  post-compile message (the profile was made for a different App ID). A wildcard
  profile matches by prefix: `TEAM.*` matches any bundle ID,
  `TEAM.com.example.*` matches `com.example.weather`.
* Only the store entitlements file uses the team ID.

### `macos.provisioningProfile`

* A path relative to the project directory. On every macOS app build the compiler
  copies it to `build/embedded.provisionprofile`, beside `sign-store.sh`.
* It has to be re-copied on every build because the compiler empties `build/`
  first (`clear_build_dir`), so a profile placed there by hand is deleted.
* Not present: show a post-compile message saying `sign-store.sh` needs it.

## Info.plist

* `LSMinimumSystemVersion` is always `"12.0"`.
    - Also raise the Mach-O `LC_BUILD_VERSION` `minos` to 12.0 to match. Today
      `build_version` in `src/os/macos/link/commands.rs` writes 11.0. Anything
      below 12 would need x86 fat apps.
* `CFBundleShortVersionString` is `major.minor.patch`.
* `CFBundleVersion` is `build`: digits only, **no `.`, ever.**
* Example: `{ "major": 1, "minor": 2, "patch": 3, "build": 40 }` →
  `CFBundleShortVersionString` `1.2.3`, `CFBundleVersion` `40`.
* macOS requires `CFBundleVersion` to go up on every upload across all versions;
  `build` never resetting gives that.
* Crypto
    - Default `ITSAppUsesNonExemptEncryption` to `NO`.
    - If `macos.encryptionExportComplianceCode` is present:
        - set `ITSEncryptionExportComplianceCode` to it
        - set `ITSAppUsesNonExemptEncryption` to `YES`
    - If the program calls any `crypto::*` function **outside** the exempt set:
        - set `ITSAppUsesNonExemptEncryption` to `YES`
        - if `macos.encryptionExportComplianceCode` is not present, show a
          post-compile message
    - Exempt set: `crypto::hash`, `crypto::hmac`, `crypto::shake256`,
      `crypto::hkdf`, `crypto::pbkdf2`, `crypto::argon2id`, `crypto::sign`,
      `crypto::verify`, `crypto::constantTimeEqual`, `crypto::randomBytes`,
      `crypto::randomInt`, `crypto::uuid4`, `crypto::uuid7`, `crypto::ulid`.
      So `seal`, `open`, `encrypt`, `decrypt`, `exchange`, `generate` and
      `convert` set `YES`.
    - `tls::connect` and `tls::listen` are exempt. macOS TLS is Network.framework
      (`mfb man tls`), the system's own encryption. This also covers `http::*`,
      which is built on `tls`.
* Microphone
    - If `audio::openInput` is used and `macos.microphoneUsageDescription` is not
      present, show a post-compile message (worded as a warning).
    - `macos.microphoneUsageDescription` is written to `NSMicrophoneUsageDescription`.
    - Without it the app **crashes** on first mic access under the sandbox; it
      does not just fail quietly.
* `NSDocumentsFolderUsageDescription` stays as it is (plan-157-C). The non-store
  build is not sandboxed and reads the real `~/Documents`, which needs the prompt.

## Detecting what the program uses

Every "if X is used" rule in this plan means X is reachable in the whole program
after monomorphization, packages included (e.g. `packages/jwt` calling
`crypto::hmac`). An `IMPORT` alone does not count. Today the link stage does not
know which calls are made (the comment on `app_info_plist` says so), so this set
has to be built from the IR and passed to the bundle writer.

* Built from the monomorphized IR, walking the call graph from the entry point,
  **before** any optimization pass, so inlining or rewriting can't hide a call.
* A built-in counts when it is called or referenced as a function value, directly
  or through a wrapper, a generic instance or a package function.
* When in doubt, count it. Counting too much only declares more (macOS, Windows)
  or allows more (Linux); counting too little breaks the app at run time.
* Tests: an unused `IMPORT` adds nothing; a call reached only through a package
  function counts; a call inside a wrapper counts; a built-in passed as a value
  counts; a call in an unreachable function does not.

## os::userDocumentsPath → os::appDocumentsPath

macOS gives a sandboxed app no way to reach the user's real Documents folder. The
only entitlement that does is a temporary exception, and App Review does not
accept those. So rename the function to say what it returns:

* Rename `os::userDocumentsPath` to `os::appDocumentsPath`, including the
  internal `os.userDocumentsPathBase`. About 41 files mention it
  (`grep -rln userDocumentsPath src tests examples packages repository`).
* What it returns (same code as today; only the name and the docs change):

| Build | Folder |
| --- | --- |
| macOS, store-signed (sandboxed) | the app container's Documents, `~/Library/Containers/<bundleId>/Data/Documents`, because the sandbox sets `$HOME` to the container |
| macOS, non-store-signed or console | `~/Documents` |
| Linux | the desktop's Documents folder from `user-dirs.dirs` (always the user's; the Linux sandbox grants it, see `planning/app-linux.md`) |
| Windows | the user's Documents known folder, following OneDrive (no per-package Documents; see `planning/app-win.md`) |

* The same binary gives either macOS answer: the sandbox comes from the
  entitlements used at signing, and `$HOME` is read at run time.
* Update the man page to state exactly this. Bundled files are already reached
  with `os::appResourcePath` (`Contents/Resources` in a macOS `--app`).

## Entitlements

When the target is macOS and the build is `app` mode (`--app`), write **two** files:

### `entitlements-store.plist` (Mac App Store, sandboxed)

* Always set `com.apple.security.app-sandbox` to true.
* Always set `com.apple.application-identifier` to `<teamId>.<bundleId>` and
  `com.apple.developer.team-identifier` to `<teamId>`, with the team ID from the
  provisioning profile (above). Both are required for App Store submission.
* `com.apple.security.network.client` is true if any of these is used:
  `tcp::connect`, `tls::connect`, `udp::send`, `udp::receive`, `http::read`,
  `http::write`, `http::startRead`, `net::lookup`, `net::ping`.
* `com.apple.security.network.server` is true if any of these is used:
  `tcp::listen`, `tls::listen`, `udp::bind`, `http::server`, `http::serverSSL`.
* `com.apple.security.device.audio-input` is true if `audio::openInput` is used
  and `macos.microphoneUsageDescription` is present. Without the description,
  input won't work, and the microphone post-compile message already covers that.
* File access comes only from `grants`. The compiler never guesses.

### `entitlements-nonstore.plist` (Developer ID, not sandboxed)

* No `app-sandbox`, `application-identifier` or `team-identifier`. Those two
  identifier keys are restricted: they need an embedded provisioning profile, and
  a Developer ID app without one is killed at launch.
* `com.apple.security.device.audio-input` follows the same rule as the store file.
  The hardened runtime needs it.
* No network or file keys: an app that isn't sandboxed doesn't need them.

### `grants`

A target-neutral list of the user folders the app may use beyond its own
directories. It is set by the developer; the compiler does not infer it.

```json
"grants": {
  "downloads": "readWrite",
  "pictures": "read",
  "music": "read",
  "movies": "read"
}
```

* Keys: `downloads`, `pictures`, `music`, `movies`. Values: `read` or `readWrite`.
  An unknown key or value is a project.json error.
* macOS, store file only:

| Grant | `read` | `readWrite` |
| --- | --- | --- |
| `downloads` | `com.apple.security.files.downloads.read-only` | `com.apple.security.files.downloads.read-write` |
| `pictures` | `com.apple.security.assets.pictures.read-only` | `com.apple.security.assets.pictures.read-write` |
| `music` | `com.apple.security.assets.music.read-only` | `com.apple.security.assets.music.read-write` |
| `movies` | `com.apple.security.assets.movies.read-only` | `com.apple.security.assets.movies.read-write` |

* Windows: each grant becomes an MSIX library capability (`planning/app-win.md`).
  For a full-trust app those are declarations, not a sandbox.
* Linux: each grant becomes a `whitelist` line in the generated
  `profile.sandbox`, enforced at startup with Landlock (`planning/app-linux.md`).
* `user-selected.*` is left out on purpose: MFB has no open/save panel, so it
  could never take effect.
* With no `grants`, a store build can still read and write
  `os::appDataPath`, `os::appCachePath`, `os::appDocumentsPath`,
  `fs::tempDirectory` and read `os::appResourcePath`. Any other path fails.

## Post-compile messages

These are information messages, not diagnostics: no error codes, and they never
stop the build. Some are worded as warnings, but they are still only display
text. The compiler collects them in a queue during the build and prints them all
as the last thing it outputs.

* No `macos.provisioningProfile`: `sign-store.sh` needs it, and the team ID falls
  back to the `TEAM_ID` placeholder, so signing will fail.
* The profile's `application-identifier` doesn't match `<teamId>.<bundleId>`.
* Non-exempt `crypto::*` used and no `macos.encryptionExportComplianceCode`.
* `audio::openInput` used and no `macos.microphoneUsageDescription`: the app
  crashes on first mic access.
* `fs::*` used in a macOS app build: the store build is sandboxed. List the
  directories that work (above) and point to `grants`.
* `process::*` used in a macOS app build: in the store build, processes the app
  starts inherit its sandbox and cannot reach anything the app cannot.

## Signing scripts

After building a macOS `app` mode (`--app`):

* create `sign-store.sh` in the build folder along with the entitlements and .app
* create `sign-nonstore.sh` in the build folder along with the entitlements and .app
* both scripts resolve paths relative to their own location, so they can be run
  from anywhere
* each script signs its own copy of the app (`store/<name>.app`,
  `nonstore/<name>.app`) and never touches `build/<name>.app`, so they can run in
  either order, any number of times: no store profile ends up in the Developer ID
  app, and no staple ticket ends up in the store app
* macOS target only; Windows has `sign.bat` (`planning/app-win.md`).
* Each `ENTITLEMENTS` line names its own file from the split above.

**sign-store.sh:** `<name>` is replaced with the project.json `name` prop

```sh
#!/bin/bash
set -euo pipefail

if [ $# -ne 2 ]; then
  echo "usage: $0 <'3rd Party Mac Developer Application: ...'> <'3rd Party Mac Developer Installer: ...'>" >&2
  exit 1
fi

DIR="$(cd "$(dirname "$0")" && pwd)"
OUT="$DIR/store"
APP="$OUT/<name>.app"
PKG="$OUT/<name>.pkg"
IDENTITY="$1"
INSTALLER="$2"
ENTITLEMENTS="$DIR/entitlements-store.plist"
PROFILE="$DIR/embedded.provisionprofile"

# App Store builds must embed the Mac App Store provisioning profile.
if [ ! -f "$PROFILE" ]; then
  echo "missing $PROFILE (set macos.provisioningProfile in project.json)" >&2
  exit 1
fi

# Sign a fresh copy, never the compiler's output.
rm -rf "$OUT"
mkdir -p "$OUT"
ditto "$DIR/<name>.app" "$APP"
cp "$PROFILE" "$APP/Contents/embedded.provisionprofile"

# Sign nested Mach-O files first. -depth lists children before parents.
find "$APP/Contents" -depth -type f -print0 | while IFS= read -r -d '' f; do
  [ "$f" = "$APP/Contents/MacOS/<name>" ] && continue
  if file -b "$f" | grep -q "Mach-O"; then
    codesign --force --timestamp --sign "$IDENTITY" "$f"
  fi
done

# Sign the app bundle last, with entitlements.
codesign --force --timestamp --sign "$IDENTITY" \
  --entitlements "$ENTITLEMENTS" "$APP"
codesign --verify --strict --deep --verbose=2 "$APP"

# Build the signed installer for App Store Connect / Transporter.
productbuild --component "$APP" /Applications --sign "$INSTALLER" "$PKG"
```

**sign-nonstore.sh:** Developer ID distribution outside the App Store

```sh
#!/bin/bash
set -euo pipefail

if [ $# -ne 2 ]; then
  echo "usage: $0 <'Developer ID Application: ...'> <notarytool-keychain-profile>" >&2
  exit 1
fi

DIR="$(cd "$(dirname "$0")" && pwd)"
OUT="$DIR/nonstore"
APP="$OUT/<name>.app"
ZIP="$OUT/<name>.zip"
IDENTITY="$1"
NOTARY_PROFILE="$2"
ENTITLEMENTS="$DIR/entitlements-nonstore.plist"

# Sign a fresh copy, never the compiler's output.
rm -rf "$OUT"
mkdir -p "$OUT"
ditto "$DIR/<name>.app" "$APP"

find "$APP/Contents" -depth -type f -print0 | while IFS= read -r -d '' f; do
  [ "$f" = "$APP/Contents/MacOS/<name>" ] && continue
  if file -b "$f" | grep -q "Mach-O"; then
    codesign --force --timestamp --options runtime --sign "$IDENTITY" "$f"
  fi
done

# Hardened runtime is required for notarization.
codesign --force --timestamp --options runtime --sign "$IDENTITY" \
  --entitlements "$ENTITLEMENTS" "$APP"
codesign --verify --strict --deep --verbose=2 "$APP"

ditto -c -k --keepParent "$APP" "$ZIP"
xcrun notarytool submit "$ZIP" --keychain-profile "$NOTARY_PROFILE" --wait
xcrun stapler staple "$APP"

# Re-zip the stapled app: this ZIP is what gets distributed.
rm -f "$ZIP"
ditto -c -k --keepParent "$APP" "$ZIP"
echo "wrote $ZIP"
```

* Note: if the .app ever embeds `.framework` bundles, they must be signed as
  bundles (`codesign ... Foo.framework`), not just their inner Mach-O files.
* Related: bug-960 (an `--app` bundle as the compiler writes it fails
  `codesign --verify`; both scripts re-sign with `--force`).

## Man pages

* `mfb man store`: overview of shipping an `--app` build to a store. Covers the
  `version` object, `bundleId`, `grants`, the `<target>` objects, and the
  post-compile messages.
* `mfb man store macos`:
    - how to create an App ID and a Mac App Store provisioning profile, and how to
      point `macos.provisioningProfile` at it (the team ID comes from it)
    - which certificates are needed
        - App Store: `3rd Party Mac Developer Application` and
          `3rd Party Mac Developer Installer`
        - Outside the store: `Developer ID Application`, plus a notarytool
          keychain profile (`xcrun notarytool store-credentials`)
    - how to get them (Xcode → Settings → Accounts → Manage Certificates, or
      developer.apple.com → Certificates)
    - `sign-store.sh` vs `sign-nonstore.sh`, and the sandbox difference between them
      (including what `os::appDocumentsPath` returns in each)
    - version numbers: the shown version is `major.minor.patch`, the build number
      is `build`; `build` goes up on every upload and is never reset
    - export compliance: when `ITSAppUsesNonExemptEncryption` is `YES`, and
      `macos.encryptionExportComplianceCode`
    - how to upload the `.pkg` (Transporter app or `xcrun altool` / App Store Connect)

## Spec topics to update (same change, Hard Completion Gate)

* `src/docs/spec/tooling/01_project-manifest.md`: the `version` object, `bundleId`,
  `grants`, and the `<target>` objects with their keys and validation.
* `src/docs/spec/linker/06_macos-aarch64.md`: Info.plist keys, `minos` 12.0,
  bundle ID sanitization, team ID from the profile, the entitlements files, the
  signing scripts.
* `src/docs/spec/app/02_linux-runtime.md`: the "macOS interpolates the name
  verbatim" paragraph (bug-1132).
* `src/docs/spec/stdlib/14_os.md`: the `appDocumentsPath` rename and its per-target table.

## Acceptance tests

* Version: the old string form is an error; each field's 0 and 65535 pass and
  65536 fails; a three-part `.mfp` version and its `.0` form compare equal in
  `compare_versions`; every target writes the numbers in the table above.
* Target objects: an unknown key in `windows` fails a macOS build, and the reverse.
* `bundleId`: an invalid explicit value is an error; the default is sanitized.
* Provisioning profile: missing, unreadable, no plist, no `TeamIdentifier`,
  expired, wrong App ID, and wildcard App ID each give their message (or none,
  for a matching wildcard).
* Reachability: the cases listed under "Detecting what the program uses".
* Signing, on a real Mac: `sign-store.sh` then `sign-nonstore.sh`, and the
  reverse order, each pass `codesign --verify --strict --deep`; the Developer ID
  app has no `embedded.provisionprofile`; `nonstore/<name>.zip` holds a stapled
  app (`xcrun stapler validate`); the `.pkg` passes App Store Connect validation;
  microphone input works in both builds when declared.
