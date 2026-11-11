//! Sealing a `.app` bundle the way `codesign` does (bug-960).
//!
//! A Mach-O that is the main executable of a bundle must bind the bundle: its
//! CodeDirectory carries the hash of `Contents/Info.plist` (special slot -1) and
//! of `Contents/_CodeSignature/CodeResources` (slot -3), a plist sealing every
//! other file of the bundle. Without them `codesign --verify` refuses the bundle
//! and the executable inside it ("code has no resources but signature indicates
//! they must be present"), and so does everything that judges a bundle by its
//! signature.
//!
//! [`seal_app_bundle`] is the one sealing step. It runs over the bundle as it
//! stands, so it runs again whenever the bundle gains files: once when
//! `write_app_bundle` has written the executable, `Info.plist` and the icon, and
//! once more after the build has copied the vendored libraries and declared
//! resources in (`NativeBackend::finalize_app_bundle`). Each run rewrites only the
//! executable's signature, whose length the bundle encoding already reserved
//! (`ExecutableShape::Bundle`): the pages it hashes, and the content signature
//! sealed into them, are untouched.

use super::commands::{bundle_code_signature, BundleSeal};
use super::*;

/// `LC_CODE_SIGNATURE`.
const LC_CODE_SIGNATURE: u32 = 0x1d;
/// `CPU_TYPE_ARM64`.
const CPU_TYPE_ARM64: u32 = 0x0100_000c;
/// The CodeDirectory hash type a nested signature is identified by (SHA-256).
const CS_HASHTYPE_SHA256: u8 = 2;

/// Seal the bundle at `bundle` whose main executable is
/// `Contents/MacOS/<project_name>`: write `Contents/_CodeSignature/CodeResources`
/// over its current contents and re-sign the executable to bind it and
/// `Info.plist`.
pub(crate) fn seal_app_bundle(bundle: &Path, project_name: &str) -> Result<(), String> {
    let contents = bundle.join("Contents");
    let main_executable = format!("MacOS/{project_name}");
    let mut files = Vec::new();
    collect_files(&contents, "", &mut files)?;
    files.sort();
    let mut sealed = Vec::new();
    let mut sealed_v1 = Vec::new();
    for relative in &files {
        if let Some(optional) = classify_v1(relative) {
            let bytes = read(&contents.join(relative))?;
            let hash: [u8; 20] = sha1::Sha1::digest(&bytes).into();
            sealed_v1.push((relative.clone(), hash, optional));
        }
        match classify(relative, &main_executable) {
            Sealed::Omitted => {}
            Sealed::Data { optional } => {
                let bytes = read(&contents.join(relative))?;
                sealed.push((
                    relative.clone(),
                    Entry::Data {
                        hash: Sha256::digest(&bytes).into(),
                        optional,
                    },
                ));
            }
            Sealed::Nested => {
                let path = contents.join(relative);
                let bytes = read(&path)?;
                let cdhash = nested_cdhash(&bytes).ok_or_else(|| {
                    format!(
                        "cannot seal '{}': '{}' is nested code (a Mach-O under `{}`), and it carries no arm64 SHA-256 code signature to seal; sign it before vendoring it",
                        bundle.display(),
                        path.display(),
                        relative.split('/').next().unwrap_or(relative),
                    )
                })?;
                sealed.push((relative.clone(), Entry::Nested { cdhash }));
            }
        }
    }
    let code_resources = code_resources_plist(&sealed_v1, &sealed);
    let seal_dir = contents.join("_CodeSignature");
    fs::create_dir_all(&seal_dir)
        .map_err(|err| format!("failed to create '{}': {err}", seal_dir.display()))?;
    let seal_path = seal_dir.join("CodeResources");
    fs::write(&seal_path, &code_resources)
        .map_err(|err| format!("failed to write '{}': {err}", seal_path.display()))?;

    let info_plist = read(&contents.join("Info.plist"))?;
    let seal = BundleSeal {
        info_plist: Sha256::digest(&info_plist).into(),
        code_resources: Sha256::digest(code_resources.as_bytes()).into(),
    };
    let executable = contents.join(&main_executable);
    let mut bytes = read(&executable)?;
    let (offset, size) = code_signature_range(&bytes).ok_or_else(|| {
        format!(
            "'{}' has no LC_CODE_SIGNATURE to seal the bundle into",
            executable.display()
        )
    })?;
    let signature =
        bundle_code_signature(&bytes[..offset], &bundle_identifier(project_name), &seal);
    if signature.len() != size || offset + size != bytes.len() {
        return Err(format!(
            "'{}' reserves {size} signature bytes at {offset} of {}, but its bundle signature is {} bytes",
            executable.display(),
            bytes.len(),
            signature.len()
        ));
    }
    bytes.truncate(offset);
    bytes.extend_from_slice(&signature);
    write_executable_file(&executable, &bytes)
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|err| format!("failed to read '{}': {err}", path.display()))
}

/// Every regular file under `dir`, as a `/`-separated path relative to
/// `Contents/`, skipping the seal's own `_CodeSignature/`. A symbolic link is
/// refused: the build writes none, and sealing one is not implemented.
fn collect_files(dir: &Path, prefix: &str, files: &mut Vec<String>) -> Result<(), String> {
    let entries =
        fs::read_dir(dir).map_err(|err| format!("failed to read '{}': {err}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("failed to read '{}': {err}", dir.display()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let relative = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if relative == "_CodeSignature" {
            continue;
        }
        let kind = entry
            .file_type()
            .map_err(|err| format!("failed to read '{}': {err}", entry.path().display()))?;
        if kind.is_dir() {
            collect_files(&entry.path(), &relative, files)?;
        } else if kind.is_file() {
            files.push(relative);
        } else {
            return Err(format!(
                "cannot seal '{}': it is not a regular file or directory",
                entry.path().display()
            ));
        }
    }
    Ok(())
}

/// How the seal treats one file of `Contents/`.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Sealed {
    /// Not sealed by `CodeResources`: `Info.plist` (bound in its own slot), the
    /// main executable (the signature's own subject), and what the rules omit.
    Omitted,
    /// Sealed by its SHA-256; `optional` when the rules mark it so.
    Data { optional: bool },
    /// Nested code, sealed by its own signature's CodeDirectory hash.
    Nested,
}

/// The classification [`RULES2`] gives `relative`: the matching rule of highest
/// weight decides, as `codesign` decides it.
pub(super) fn classify(relative: &str, main_executable: &str) -> Sealed {
    if relative == main_executable {
        return Sealed::Omitted;
    }
    let file_name = relative.rsplit('/').next().unwrap_or(relative);
    let in_lproj = relative
        .strip_prefix("Resources/")
        .and_then(|rest| rest.rsplit_once('/'))
        .is_some_and(|(dirs, _)| dirs.ends_with(".lproj") || dirs.contains(".lproj/"));
    // weight 2000: `^(.*/)?\.DS_Store$` omit.
    if file_name == ".DS_Store" {
        return Sealed::Omitted;
    }
    // weight 1100: `^Resources/.*\.lproj/locversion.plist$` omit.
    if in_lproj && file_name == "locversion.plist" {
        return Sealed::Omitted;
    }
    // weight 1010: `^Resources/Base\.lproj/` (sealed, required).
    if relative.starts_with("Resources/Base.lproj/") {
        return Sealed::Data { optional: false };
    }
    // weight 1000: `^Resources/.*\.lproj/` optional.
    if in_lproj {
        return Sealed::Data { optional: true };
    }
    // weight 20: `^Info\.plist$` / `^PkgInfo$` omit; `^Resources/`,
    // `^embedded\.provisionprofile$`, `^version\.plist$` sealed.
    match relative {
        "Info.plist" | "PkgInfo" => return Sealed::Omitted,
        "embedded.provisionprofile" | "version.plist" => return Sealed::Data { optional: false },
        _ => {}
    }
    if relative.starts_with("Resources/") {
        return Sealed::Data { optional: false };
    }
    // weight 11: `.*\.dSYM($|/)` sealed as data.
    if relative.split('/').any(|part| part.ends_with(".dSYM")) {
        return Sealed::Data { optional: false };
    }
    // weight 10: the nested-code locations, and any file at the top of `Contents/`.
    let nested_dirs = [
        "Frameworks/",
        "SharedFrameworks/",
        "PlugIns/",
        "Plug-ins/",
        "XPCServices/",
        "Helpers/",
        "MacOS/",
        "Library/Automator/",
        "Library/Spotlight/",
        "Library/LoginItems/",
    ];
    if !relative.contains('/') || nested_dirs.iter().any(|dir| relative.starts_with(dir)) {
        return Sealed::Nested;
    }
    // weight 1: `^.*` sealed.
    Sealed::Data { optional: false }
}

/// The classification the version-1 [`RULES`] give `relative`: `Some(optional)`
/// when it is sealed. Version 1 seals only `Resources/` and `version.plist`, by
/// SHA-1; a verifier refuses a seal that has no version-1 half, though the
/// version-2 half is the one it checks.
pub(super) fn classify_v1(relative: &str) -> Option<bool> {
    if !(relative.starts_with("Resources/") || relative == "version.plist") {
        return None;
    }
    let file_name = relative.rsplit('/').next().unwrap_or(relative);
    let in_lproj = relative
        .strip_prefix("Resources/")
        .and_then(|rest| rest.rsplit_once('/'))
        .is_some_and(|(dirs, _)| dirs.ends_with(".lproj") || dirs.contains(".lproj/"));
    if in_lproj && file_name == "locversion.plist" {
        return None;
    }
    if relative.starts_with("Resources/Base.lproj/") {
        return Some(false);
    }
    Some(in_lproj)
}

/// `codesign`'s default version-1 `rules`.
const RULES: &[(&str, &str)] = &[
    ("^Resources/", ""),
    (
        "^Resources/.*\\.lproj/",
        "<key>optional</key><true/><key>weight</key><real>1000</real>",
    ),
    (
        "^Resources/.*\\.lproj/locversion.plist$",
        "<key>omit</key><true/><key>weight</key><real>1100</real>",
    ),
    (
        "^Resources/Base\\.lproj/",
        "<key>weight</key><real>1010</real>",
    ),
    ("^version.plist$", ""),
];

/// `codesign`'s default `rules2`, written into every seal so a verifier judges
/// the bundle by the rules it was sealed under. `(pattern, attributes)`; empty
/// attributes is a plain `<true/>`.
const RULES2: &[(&str, &str)] = &[
    (".*\\.dSYM($|/)", "<key>weight</key><real>11</real>"),
    (
        "^(.*/)?\\.DS_Store$",
        "<key>omit</key><true/><key>weight</key><real>2000</real>",
    ),
    (
        "^(Frameworks|SharedFrameworks|PlugIns|Plug-ins|XPCServices|Helpers|MacOS|Library/(Automator|Spotlight|LoginItems))/",
        "<key>nested</key><true/><key>weight</key><real>10</real>",
    ),
    ("^.*", ""),
    (
        "^Info\\.plist$",
        "<key>omit</key><true/><key>weight</key><real>20</real>",
    ),
    (
        "^PkgInfo$",
        "<key>omit</key><true/><key>weight</key><real>20</real>",
    ),
    ("^Resources/", "<key>weight</key><real>20</real>"),
    (
        "^Resources/.*\\.lproj/",
        "<key>optional</key><true/><key>weight</key><real>1000</real>",
    ),
    (
        "^Resources/.*\\.lproj/locversion.plist$",
        "<key>omit</key><true/><key>weight</key><real>1100</real>",
    ),
    ("^Resources/Base\\.lproj/", "<key>weight</key><real>1010</real>"),
    (
        "^[^/]+$",
        "<key>nested</key><true/><key>weight</key><real>10</real>",
    ),
    (
        "^embedded\\.provisionprofile$",
        "<key>weight</key><real>20</real>",
    ),
    ("^version\\.plist$", "<key>weight</key><real>20</real>"),
];

/// One sealed file's `files2` entry.
enum Entry {
    Data { hash: [u8; 32], optional: bool },
    Nested { cdhash: [u8; 20] },
}

/// The `CodeResources` plist: a `files` entry per version-1 sealed file and a
/// `files2` entry per version-2 one (both sorted by path), under [`RULES`] and
/// [`RULES2`].
fn code_resources_plist(
    sealed_v1: &[(String, [u8; 20], bool)],
    sealed: &[(String, Entry)],
) -> String {
    let mut out = String::from(concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
        "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n",
        "<plist version=\"1.0\">\n",
        "<dict>\n",
        "\t<key>files</key>\n",
        "\t<dict>\n",
    ));
    for (path, hash, optional) in sealed_v1 {
        out.push_str(&format!("\t\t<key>{}</key>\n", xml_escape(path)));
        if *optional {
            out.push_str(&format!(
                "\t\t<dict>\n\t\t\t<key>hash</key>\n\t\t\t<data>{}</data>\n\t\t\t<key>optional</key>\n\t\t\t<true/>\n\t\t</dict>\n",
                base64(hash)
            ));
        } else {
            out.push_str(&format!("\t\t<data>{}</data>\n", base64(hash)));
        }
    }
    out.push_str("\t</dict>\n\t<key>files2</key>\n\t<dict>\n");
    for (path, entry) in sealed {
        out.push_str(&format!(
            "\t\t<key>{}</key>\n\t\t<dict>\n",
            xml_escape(path)
        ));
        match entry {
            Entry::Data { hash, optional } => {
                out.push_str(&format!(
                    "\t\t\t<key>hash2</key>\n\t\t\t<data>{}</data>\n",
                    base64(hash)
                ));
                if *optional {
                    out.push_str("\t\t\t<key>optional</key>\n\t\t\t<true/>\n");
                }
            }
            Entry::Nested { cdhash } => {
                let hex: String = cdhash.iter().map(|byte| format!("{byte:02x}")).collect();
                out.push_str(&format!(
                    "\t\t\t<key>cdhash</key>\n\t\t\t<data>{}</data>\n\t\t\t<key>requirement</key>\n\t\t\t<string>cdhash H&quot;{hex}&quot;</string>\n",
                    base64(cdhash)
                ));
            }
        }
        out.push_str("\t\t</dict>\n");
    }
    for (name, rules) in [("rules", RULES), ("rules2", RULES2)] {
        out.push_str(&format!("\t</dict>\n\t<key>{name}</key>\n\t<dict>\n"));
        for (pattern, attributes) in rules {
            out.push_str(&format!("\t\t<key>{}</key>\n", xml_escape(pattern)));
            if attributes.is_empty() {
                out.push_str("\t\t<true/>\n");
            } else {
                out.push_str(&format!("\t\t<dict>{attributes}</dict>\n"));
            }
        }
    }
    out.push_str("\t</dict>\n</dict>\n</plist>\n");
    out
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Standard, padded base64 — a plist `<data>` body.
pub(super) fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let word = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for index in 0..4 {
            if index <= chunk.len() {
                out.push(ALPHABET[(word >> (18 - 6 * index) & 0x3f) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn le_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn be_u64(bytes: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_be_bytes(
        bytes.get(offset..offset + 8)?.try_into().ok()?,
    ))
}

/// `(dataoff, datasize)` of a thin 64-bit Mach-O's `LC_CODE_SIGNATURE`.
pub(super) fn code_signature_range(bytes: &[u8]) -> Option<(usize, usize)> {
    if le_u32(bytes, 0)? != 0xfeed_facf {
        return None;
    }
    let count = le_u32(bytes, 16)? as usize;
    let mut offset = 32usize;
    for _ in 0..count {
        let cmd = le_u32(bytes, offset)?;
        let size = le_u32(bytes, offset + 4)? as usize;
        if cmd == LC_CODE_SIGNATURE {
            let dataoff = le_u32(bytes, offset + 8)? as usize;
            let datasize = le_u32(bytes, offset + 12)? as usize;
            return (dataoff.checked_add(datasize)? <= bytes.len()).then_some((dataoff, datasize));
        }
        if size == 0 {
            return None;
        }
        offset = offset.checked_add(size)?;
    }
    None
}

/// The arm64 image of a thin or universal Mach-O.
fn arm64_slice(bytes: &[u8]) -> Option<&[u8]> {
    if le_u32(bytes, 0)? == 0xfeed_facf {
        return (le_u32(bytes, 4)? == CPU_TYPE_ARM64).then_some(bytes);
    }
    let fat64 = match be_u32(bytes, 0)? {
        0xcafe_babe => false,
        0xcafe_babf => true,
        _ => return None,
    };
    let count = be_u32(bytes, 4)? as usize;
    let stride = if fat64 { 32 } else { 20 };
    for index in 0..count {
        let entry = 8 + index * stride;
        if be_u32(bytes, entry)? != CPU_TYPE_ARM64 {
            continue;
        }
        let (offset, size) = if fat64 {
            (
                be_u64(bytes, entry + 8)? as usize,
                be_u64(bytes, entry + 16)? as usize,
            )
        } else {
            (
                be_u32(bytes, entry + 8)? as usize,
                be_u32(bytes, entry + 12)? as usize,
            )
        };
        return bytes.get(offset..offset.checked_add(size)?);
    }
    None
}

/// The cdhash `codesign` seals nested code by: the first 20 bytes of the SHA-256
/// of its arm64 image's SHA-256 CodeDirectory. `None` when it is not a Mach-O
/// with such a signature.
pub(super) fn nested_cdhash(bytes: &[u8]) -> Option<[u8; 20]> {
    let image = arm64_slice(bytes)?;
    let (offset, size) = code_signature_range(image)?;
    let superblob = image.get(offset..offset + size)?;
    if be_u32(superblob, 0)? != 0xfade_0cc0 {
        return None;
    }
    let count = be_u32(superblob, 8)? as usize;
    for index in 0..count {
        let slot = be_u32(superblob, 12 + index * 8)?;
        // The CodeDirectory (0) and its alternates (0x1000..0x1004).
        if slot != 0 && !(0x1000..0x1005).contains(&slot) {
            continue;
        }
        let blob_offset = be_u32(superblob, 16 + index * 8)? as usize;
        let blob = superblob.get(blob_offset..)?;
        if be_u32(blob, 0)? != 0xfade_0c02 || *blob.get(37)? != CS_HASHTYPE_SHA256 {
            continue;
        }
        let length = be_u32(blob, 4)? as usize;
        let digest = Sha256::digest(blob.get(..length)?);
        return digest[..20].try_into().ok();
    }
    None
}
