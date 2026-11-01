# Windows app packaging: MSIX, AppxManifest.xml, capabilities, signing

The Windows counterpart of `planning/app.md`. Same project.json keys where the
concept is shared. Nothing here changes the console build or the existing
app-mode `.exe` resources (icon, fusion manifest and `VS_VERSIONINFO` in
`src/os/windows/link/rsrc.rs`).

## What a Windows `--app` build produces today

A single `build/<name>.exe` (PE `.rsrc`: icon, fusion manifest, version info),
with resources and vendor DLLs beside it (`os::appResourcePath` resolves beside
the executable on Windows). There is no package.

## What it adds

After a Windows `--app` build, the compiler also stages an MSIX package directory
and writes `sign.bat`:

```
build/
  <name>.exe            (unchanged)
  ...resources, DLLs    (unchanged)
  msix/                 (new: the package content, packed by sign.bat)
    <name>.exe
    ...resources, DLLs  (same relative layout as beside the .exe)
    AppxManifest.xml
    Assets/
      StoreLogo.png          50x50
      Square44x44Logo.png    44x44
      Square150x150Logo.png  150x150
  sign.bat              (new)
```

* The three logos are rendered from the project `icon` with the existing
  `os::icon::render_png`. No `icon`: use the same default the `.exe` uses.
* The staging directory exists so `makeappx` packs only the app, not `sign.bat`,
  the `.msix` or anything else in `build/`.
* The layout inside `msix/` matches `build/`, so `os::appResourcePath` resolves
  the same way installed as it does run from `build/`.

## project.json

Uses the shared keys from `planning/app.md` (the `version` object, `bundleId`,
`grants`) plus a `windows` object for the one Windows-only key:

```json
"windows": { "publisher": "CN=Contoso" }
```

| Key | Windows use |
| --- | --- |
| `version` | `Identity/@Version` and the `.exe` `VS_VERSIONINFO` (see below) |
| `bundleId` | `Identity/@Name` (see below) |
| `author` | `PublisherDisplayName` (falls back to `name`) |
| `grants` | library capabilities (see below) |
| `windows.publisher` | `Identity/@Publisher`, e.g. `CN=Contoso` |

The `macos` object is not read on Windows.

* `bundleId` → `Identity/@Name`
    - Same default and the same sanitization as macOS: `dev.mfbasic.<name>`, with
      anything outside `A-Z a-z 0-9 - .` replaced by `-` (bug-1132). The package
      name allows the same character set, so one rule serves both.
    - Package names are limited to 3–50 characters (my recollection of the
      `ST_PackageName` schema type, not checked against the schema; confirm when
      implementing). Over 50: post-compile message.
    - A Store app must use the exact name Partner Center reserved
      (e.g. `12345Contoso.MyApp`). That goes in `bundleId`.
* `windows.publisher` → `Identity/@Publisher`
    - Must match the signing certificate's subject: "The *Publisher* attribute
      must match the publisher subject information of the certificate used to
      sign a package." ([Identity element](https://learn.microsoft.com/en-us/uwp/schemas/appxpackage/uapmanifestschema/element-identity))
    - For the Store, it's the `CN=…` string Partner Center shows.
    - Not present: use a `CN=PUBLISHER` placeholder and show a post-compile
      message. This breaks signing, and that is intended.
* `version` → `Identity/@Version` is `<major>.<minor>.<patch>.0`
    - Example: `{ "major": 1, "minor": 2, "patch": 3, "build": 40 }` →
      `1.2.3.0`.
    - The fourth part must be `0`. Microsoft: "the last (fourth) section of the
      version number is reserved for Store use and must be left as 0 when you build
      your package … The other sections must be set to an integer between 0 and
      65535 (except for the first section, which cannot be 0)."
      ([package requirements](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/app-package-requirements))
      So `build` is not in the package version.
    - The Store and Windows updates require each package version to be higher
      than the last, so a new Windows upload needs a higher `major.minor.patch`;
      raising only `build` is not enough. `sign.bat` prints this every time it
      runs, and the man page says it.
    - The `.exe` `VS_VERSIONINFO` file version is `major.minor.patch.build`
      (Explorer's Details tab).
    - Each field is already limited to 0–65535 by project.json validation
      (`planning/app.md`). `major` of 0: post-compile message on Windows builds.
      The package is still written; `makeappx` or the install may refuse it.

## AppxManifest.xml

The app is packaged as a full-trust desktop app (`runFullTrust`, entry point
`Windows.FullTrustApplication`). It runs as the user, not in an AppContainer.

```xml
<?xml version="1.0" encoding="utf-8"?>
<Package
  xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
  xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10"
  xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities"
  IgnorableNamespaces="uap rescap">

  <Identity Name="{bundleId}"
            Publisher="{publisher}"
            Version="{major}.{minor}.{patch}.0"
            ProcessorArchitecture="x64" />

  <Properties>
    <DisplayName>{name}</DisplayName>
    <PublisherDisplayName>{author or name}</PublisherDisplayName>
    <Logo>Assets\StoreLogo.png</Logo>
  </Properties>

  <Dependencies>
    <TargetDeviceFamily Name="Windows.Desktop"
                        MinVersion="10.0.17763.0"
                        MaxVersionTested="10.0.22621.0" />
  </Dependencies>

  <Resources>
    <Resource Language="en-us" />
  </Resources>

  <Applications>
    <Application Id="App"
                 Executable="{name}.exe"
                 EntryPoint="Windows.FullTrustApplication">
      <uap:VisualElements DisplayName="{name}"
                          Description="{name}"
                          BackgroundColor="transparent"
                          Square150x150Logo="Assets\Square150x150Logo.png"
                          Square44x44Logo="Assets\Square44x44Logo.png" />
    </Application>
  </Applications>

  <Capabilities>
    <!-- generated, see the next section -->
  </Capabilities>
</Package>
```

* Every `{…}` value is XML-escaped, as `plist_escape` does on macOS.
* `MinVersion` 10.0.17763.0 is Windows 10 1809, the first release with MSIX.
  `MaxVersionTested` 10.0.22621.0 is Windows 11 22H2. Both are my choices; check
  them against the oldest and newest Windows the runtime is tested on.
* `ProcessorArchitecture` is `x64`, the only Windows target (`win_x86_64`).

## Capabilities (the Windows "entitlements")

Detection uses the same rule as `planning/app.md`: reachable in the whole
program, packages included.

| Trigger | Capability |
| --- | --- |
| always | `<rescap:Capability Name="runFullTrust" />` |
| `tcp::connect`, `tls::connect`, `udp::send`, `udp::receive`, `http::read`, `http::write`, `http::startRead`, `net::lookup`, `net::ping` | `<Capability Name="internetClient" />` |
| `tcp::listen`, `tls::listen`, `udp::bind`, `http::server`, `http::serverSSL` | `<Capability Name="internetClientServer" />` and `<Capability Name="privateNetworkClientServer" />` |
| `audio::openInput` | `<DeviceCapability Name="microphone" />` |
| `grants.pictures` | `<uap:Capability Name="picturesLibrary" />` |
| `grants.music` | `<uap:Capability Name="musicLibrary" />` |
| `grants.movies` | `<uap:Capability Name="videosLibrary" />` |
| `grants.downloads` | none: Windows has no Downloads capability |

* `<DeviceCapability>` elements go after all the `Capability` elements, which the
  schema requires.
* `read` vs `readWrite` in `grants` makes no difference on Windows; the
  library capabilities have no read-only form.
* **For a full-trust app these are declarations, not a sandbox.** Microsoft:
  "Medium IL apps—which are also known as *full trust apps*—don't run in an
  AppContainer", and capabilities such as `internetClient` "apply only to
  AppContainer apps". It also recommends declaring privacy-sensitive capabilities
  "*even for Medium IL apps*"
  ([capability declarations](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/app-capability-declarations)).
  So they are listed for the Store and Windows privacy settings, and the app still
  reaches the network and the file system the way the plain `.exe` does.
* `macos.microphoneUsageDescription` has no Windows equivalent, so no mic
  post-compile message on Windows. Whether Windows prompts, and when, depends on
  the user's privacy settings; the plan promises only that the capability is
  declared. Check the actual behavior on a packaged install.
* Export compliance: there is no manifest key. Partner Center asks about it
  during submission.

## os::appDocumentsPath on Windows

Checked: Windows has **no** per-package Documents container. On Windows the
function reads `FOLDERID_Documents` through `SHGetKnownFolderPath`
(`src/target/win_x86_64/code.rs`, the KNOWNFOLDERID table). That stays correct
when packaged:

* A full-trust MSIX app does not run in an AppContainer (quote above), so
  `FOLDERID_Documents` is the user's real Documents folder.
* The only per-package redirection is `AppData`: "All newly created files and
  folders in the user's `AppData` folder … are written to a private per-user,
  per-app location; but merged at runtime to appear in the real `AppData`
  location." ([behind the scenes](https://learn.microsoft.com/en-us/windows/msix/desktop/desktop-to-uwp-behind-the-scenes))
  This is invisible to the program: `os::appDataPath` and `os::appCachePath`
  return the same path, and the files are still there when read back.
* Microsoft's page states the AppData rule, but it does not mention Documents
  explicitly. "Documents is not redirected" follows from the app not being in an
  AppContainer. Confirm it on a packaged install during implementation.

So the `appDocumentsPath` table in `planning/app.md` holds for Windows
unchanged: the user's Documents folder, following OneDrive.

## sign.bat

Written to `build/` next to `msix/`. It packs the staged directory and signs the
result. Paths resolve relative to the script, so it can be run from anywhere.
`<name>` is replaced with the project.json `name`.

```bat
@echo off
setlocal

if "%~1"=="" (
  echo usage: %~nx0 ^<certificate.pfx^> [pfx-password] 1>&2
  exit /b 1
)

set "DIR=%~dp0"
set "CONTENT=%DIR%msix"
set "PKG=%DIR%<name>.msix"
set "PFX=%~1"
set "PFXPASS=%~2"

where makeappx >nul 2>nul || (
  echo makeappx not found: run from a "Developer Command Prompt" or add the Windows SDK bin folder to PATH 1>&2
  exit /b 1
)
where signtool >nul 2>nul || (
  echo signtool not found: run from a "Developer Command Prompt" or add the Windows SDK bin folder to PATH 1>&2
  exit /b 1
)

findstr /c:"CN=PUBLISHER" "%CONTENT%\AppxManifest.xml" >nul && (
  echo windows.publisher is not set in project.json: set it to your certificate's subject 1>&2
  exit /b 1
)

echo note: a new Windows upload needs a higher major.minor.patch than the last one; raising only build is not enough

rem Pack. /o overwrites an existing package. The hash must match signtool's /fd.
makeappx pack /o /h SHA256 /d "%CONTENT%" /p "%PKG%" || exit /b 1

rem Sign. signtool defaults to SHA1, which makeappx cannot use, so /fd is required.
if "%PFXPASS%"=="" (
  signtool sign /fd SHA256 /a /f "%PFX%" "%PKG%" || exit /b 1
) else (
  signtool sign /fd SHA256 /a /f "%PFX%" /p "%PFXPASS%" "%PKG%" || exit /b 1
)

echo wrote %PKG%
endlocal
```

* The two commands follow Microsoft's documented forms:
  `MakeAppx pack /v /h SHA256 /d "C:\My Files" /p MyPackage.msix` and
  `SignTool sign /fd <Hash Algorithm> /a /f <Path to Certificate>.pfx /p <Your Password> <File path>.msix`.
  "The hash algorithm used in **SignTool** must be the same algorithm you used to
  package your app."
* The certificate's subject must equal `windows.publisher`, or signing fails.
* One script, not two as on macOS. The Store re-signs whatever it receives ("The
  Microsoft Store will automatically re-sign your MSIX/AppX packages with a
  Microsoft certificate"). That one `.msix` is accepted for both sideloading and
  Store upload is a claim to **test before landing**: upload one to Partner
  Center and record what it requires of the certificate and the identity. If it
  needs more, `sign.bat` changes and this section says what.

## Post-compile messages (Windows)

Same queue and the same rules as `planning/app.md`: display text only, no codes,
printed last, never stops the build.

* `windows.publisher` missing: `CN=PUBLISHER` placeholder used, signing will fail.
* `version.major` is 0: Windows does not allow it.
* `bundleId` (sanitized) longer than 50 characters.
* `bundleId` not set: the Store needs the package name Partner Center reserved.

## Man pages

* `mfb man store`: add Windows to the overview (`bundleId`, `windows.publisher`,
  how `version` maps, `grants` → capabilities).
* `mfb man store windows`:
    - reserving the app name in Partner Center and copying its Package/Identity
      Name → `bundleId`, Publisher → `windows.publisher`, and Publisher display name → `author`
    - getting a code-signing `.pfx` for sideloading, or making a self-signed one
      whose subject equals `windows.publisher` (`New-SelfSignedCertificate`). A self-signed
      certificate must be in the machine's Trusted People store before the
      `.msix` will install.
    - installing the Windows SDK for `makeappx` and `signtool`, and running
      `sign.bat` from a Developer Command Prompt
    - how `version` maps: the package version is `major.minor.patch.0` (`major`
      not 0), so a new upload needs a higher `major.minor.patch`; the `.exe` file
      version is `major.minor.patch.build`
    - capabilities are declarations for a full-trust app, not a sandbox
    - uploading the `.msix` in Partner Center

## Acceptance tests

* The generated `AppxManifest.xml` validates against the Windows SDK schema
  (`makeappx pack` with validation on).
* On a real Windows machine: `sign.bat` packs and signs; the `.msix` installs,
  launches, finds its resources through `os::appResourcePath`, and updates
  in place from a package with a higher `patch`.
* `sign.bat` stops with its message when `windows.publisher` is the placeholder.
* One package uploads to Partner Center (the claim in "sign.bat" above).
* The 3–50 character package-name limit is checked against the schema
  (`ST_PackageName`), and the message threshold follows it.

## Spec topics to update (same change, Hard Completion Gate)

* `src/docs/spec/tooling/01_project-manifest.md`: the `windows` object
  (`publisher`); `bundleId`, `author` and `grants` now also used on Windows.
* `src/docs/spec/linker/10_windows-x86_64.md`: the `msix/` staging directory,
  AppxManifest.xml, the capability table and `sign.bat`.
* `src/docs/spec/stdlib/14_os.md`: the Windows row of `appDocumentsPath`
  (no change in behavior).
