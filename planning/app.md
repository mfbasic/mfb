* Need to add a `bundleId` property to project.json.
    - If it is not present the Apple Bundle ID is `dev.mfbasic.<name>`
        - `<name>` must be sanitized: bundle IDs may only contain `A-Z a-z 0-9 - .`
          (replace anything else with `-`)
    - If it is present the Apple Bundle ID is `<bundleId>`
* Add an optional `teamID` to project.json
    - When not present and building a macOS app build, use a `TEAM_ID` placeholder
      and display a warning/info message post-compile (this will break signing and
      that is intended)
    - Used in entitlements.plist (see below), not Info.plist
* Info.plist updates
    - Always set `LSMinimumSystemVersion` to `"12.0"`
    - `CFBundleShortVersionString` stays the semver `version` from project.json
    - Change `CFBundleVersion` to a single integer (no `.`)
        - Default to a UTC timestamp `yyyymmddHHMM` (e.g. `202610291700`) so it is
          always increasing between uploads (App Store requirement)
        - Allow override via an optional `buildNumber` property in project.json
    - Crypto
        - Default `ITSAppUsesNonExemptEncryption` to `NO`
        - Add an `encryptionExportComplianceCode` property to project.json
            - If present set `ITSEncryptionExportComplianceCode` in Info.plist
            - If present set `ITSAppUsesNonExemptEncryption` to `YES`
        - If any `crypto::*` is used **except** the exempt set below:
            - set `ITSAppUsesNonExemptEncryption` to `YES`
            - if no `encryptionExportComplianceCode` is present in project.json,
              display a warning/info message post-compile
            - Exempt (not encryption): `crypto::randomBytes`, `crypto::randomInt`,
              `crypto::ulid`, `crypto::uuid4`, `crypto::uuid7`, and any pure
              hash/digest functions (e.g. `crypto::sha256`, `crypto::hmac`)
            - *TODO: verify `tls::connect` and `tls::listen` use the system TLS
              libraries (Security.framework / Network.framework). If they do, they
              are exempt and must be added to the exempt set.*
    - If `audio::openInput` is used, display a warning/info message post-compile if
      `microphoneUsageDescription` is not in project.json
        - The `microphoneUsageDescription` string is written to
          `NSMicrophoneUsageDescription` in Info.plist
        - Note: without it the app **crashes** on first mic access under sandbox,
          it does not just silently fail
* When the target is macOS and we are in `app` mode (`--app`) export an entitlements.plist
    - Always set `com.apple.security.app-sandbox` true
    - Always set `com.apple.application-identifier` to `<teamID>.<bundleId>`
      and `com.apple.developer.team-identifier` to `<teamID>` (required for
      App Store submission; uses the `TEAM_ID` placeholder when missing)
    - Set `com.apple.security.network.server` true if `tls::listen` or `tcp::listen` is used
    - Set `com.apple.security.network.client` true if `tls::connect` or `tcp::connect` is used
    - If any file read and no write happens set these to true (compile-time check)
        - `com.apple.security.files.user-selected.read-only`
        - `com.apple.security.files.downloads.read-only`
        - `com.apple.security.assets.pictures.read-only`
        - `com.apple.security.assets.music.read-only`
        - `com.apple.security.assets.movies.read-only`
    - If any file write happens set these to true (compile-time check)
        - `com.apple.security.files.user-selected.read-write`
        - `com.apple.security.files.downloads.read-write`
        - `com.apple.security.assets.pictures.read-write`
        - `com.apple.security.assets.music.read-write`
        - `com.apple.security.assets.movies.read-write`
    - Note: under the sandbox these only grant access to those specific locations
      (and files chosen via open/save panels). Reads/writes to arbitrary paths will
      fail. Display a post-compile info message about this when file I/O is detected.
    - Set `com.apple.security.device.audio-input` true if `audio::openInput` is used
      and `microphoneUsageDescription` is present. Without it the input won't work
      and there is a compiler warning/info message already.

* After building a macOS `app` mode (`--app`)
    - create `sign-store.sh` in the build folder along with the entitlements and .app
    - create `sign-nonstore.sh` in the build folder along with the entitlements and .app
    - both scripts resolve paths relative to their own location so they can be run
      from anywhere

    **sign-store.sh:** `<name>` is replaced with the project.json `name` prop

    ```sh
    #!/bin/bash
    set -euo pipefail

    if [ $# -ne 2 ]; then
      echo "usage: $0 <'3rd Party Mac Developer Application: ...'> <'3rd Party Mac Developer Installer: ...'>" >&2
      exit 1
    fi

    DIR="$(cd "$(dirname "$0")" && pwd)"
    APP="$DIR/<name>.app"
    PKG="$DIR/<name>.pkg"
    IDENTITY="$1"
    INSTALLER="$2"
    ENTITLEMENTS="$DIR/entitlements.plist"
    PROFILE="$DIR/embedded.provisionprofile"

    # App Store builds must embed the Mac App Store provisioning profile.
    if [ ! -f "$PROFILE" ]; then
      echo "missing $PROFILE (download from developer.apple.com)" >&2
      exit 1
    fi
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
    APP="$DIR/<name>.app"
    ZIP="$DIR/<name>.zip"
    IDENTITY="$1"
    NOTARY_PROFILE="$2"
    ENTITLEMENTS="$DIR/entitlements.plist"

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
    rm -f "$ZIP"
    ```

    - Note: if the .app ever embeds `.framework` bundles, they must be signed as
      bundles (`codesign ... Foo.framework`), not just their inner Mach-O files.

* Add a `store` section to the man page (**decision needed: yes/no**)
    - include macOS instructions
        - how to create an App ID and a Mac App Store provisioning profile, and
          where to place it (`build/embedded.provisionprofile`)
        - which certs are needed
            - App Store: `3rd Party Mac Developer Application` and
              `3rd Party Mac Developer Installer`
            - Outside the store: `Developer ID Application` plus a notarytool
              keychain profile (`xcrun notarytool store-credentials`)
        - how to get them (Xcode → Settings → Accounts → Manage Certificates, or
          developer.apple.com → Certificates)
        - how to upload the `.pkg` (Transporter app or `xcrun altool`/App Store
          Connect)

* There are several new post-compile messages; these are new in general. Add a
  post-compile message queue to the compiler that collects them during the build
  and prints them all as the last thing output by the compiler.