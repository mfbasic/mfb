//! bug-1728: an `IMPORT` the program never calls keeps none of the package's natively-called helpers.
//!
//! Call-graph DCE rooted every natively-called builtin helper unconditionally, and the 30 `crypto`
//! ones (`#crypto_sha256_text`, `#crypto_ed25519Sign`, ...) are each the entry of a large MFBASIC
//! implementation, so `IMPORT crypto` without one `crypto::` call kept about 120,000 machine
//! instructions. A package's natively-called helpers are roots now only when a surviving function calls
//! a member whose lowering branches to one of them (`RegistryHelper::natively_called_by`), and then all
//! of them, as before: the lowerings dispatch on a run-time ordinal, so a program that calls
//! `crypto::hash` is byte-identical to what it was.
//!
//! Not covered here (still open in bug-1728): the package's constant tables are global initializers,
//! which stay roots (an unused `IMPORT crypto` still builds about 11,600 instructions of them, `color`
//! 17,500).
//!
//! The by-symbol link contract: a lowering branches to a helper by its bare symbol, so a member that
//! declares too few helpers fails the build ("internal relocation target ... is not defined") on the
//! target whose lowering names the missing one. Each member is built alone for every target.

#[path = "../common/mod.rs"]
mod common;

use std::path::Path;
use std::process::Command;

/// A program that imports `imports` and only prints `body`.
fn program(imports: &[&str], body: &str) -> String {
    let mut s = String::from("IMPORT io\n");
    for import in imports {
        s.push_str(&format!("IMPORT {import}\n"));
    }
    s.push_str(&format!("FUNC main() AS Nothing\n  {body}\nEND FUNC\n"));
    s
}

/// The function names of the NIR (`-nir`) `mfb build` writes for `project` (named `name`).
fn nir_functions(project: &Path, name: &str) -> Vec<String> {
    let output = Command::new(common::mfb_exe())
        .args(["build", "-q", "-nir"])
        .arg(project)
        .output()
        .expect("run mfb build -nir");
    assert!(
        output.status.success(),
        "build failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let nir =
        std::fs::read_to_string(project.join(format!("{name}.nir"))).expect("read the NIR dump");
    let json: serde_json::Value = serde_json::from_str(&nir).expect("NIR is JSON");
    json["functions"]
        .as_array()
        .expect("NIR functions")
        .iter()
        .map(|function| function["name"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// A prefix of every natively-called `crypto` helper's NIR name (`#crypto_sha256_text`,
/// `#crypto_ed25519Sign`, ...): the hash cores, the curves' sign/verify/generate, the AEAD cores. Not the
/// constant tables (`#crypto_sha256Iv`): those are global initializers.
const NATIVE_PREFIXES: &[&str] = &[
    "#crypto_sha1_",
    "#crypto_sha224_",
    "#crypto_sha256_",
    "#crypto_sha384_",
    "#crypto_sha512_",
    "#crypto_sha3_",
    "#crypto_ed25519Sign",
    "#crypto_ed25519Verify",
    "#crypto_ed448Sign",
    "#crypto_ed448Verify",
    "#crypto_generate",
    "#crypto_aes256Gcm",
    "#crypto_chacha20Poly1305",
];

fn native_helpers(functions: &[String]) -> Vec<&String> {
    functions
        .iter()
        .filter(|name| {
            NATIVE_PREFIXES
                .iter()
                .any(|prefix| name.starts_with(prefix))
        })
        .collect()
}

#[test]
fn an_unused_crypto_import_keeps_no_natively_called_helper() {
    let project = common::temp_project("b1728_unused", &program(&["crypto"], "io::print(\"ok\")"));
    let functions = nir_functions(&project, "b1728_unused");
    let kept = native_helpers(&functions);
    assert!(
        kept.is_empty(),
        "`IMPORT crypto` with no `crypto::` call keeps natively-called helpers (they are DCE roots \
         again): {kept:?}"
    );
}

/// The other side: one `crypto::hash` call keeps the package's whole native set, exactly as before
/// (the lowering dispatches on a run-time ordinal, so which helper runs is not known statically).
#[test]
fn a_crypto_call_keeps_the_natively_called_set_it_always_had() {
    let project = common::temp_project(
        "b1728_used",
        &program(
            &["crypto"],
            "io::print(toString(len(crypto::hash(crypto::Hash.SHA2_256, \"abc\"))))",
        ),
    );
    let functions = nir_functions(&project, "b1728_used");
    for helper in [
        "#crypto_sha256_text",
        "#crypto_ed25519Sign",
        "#crypto_aes256GcmSeal",
    ] {
        assert!(
            functions.iter().any(|name| name == helper),
            "`crypto::hash` no longer keeps `{helper}`: {functions:?}"
        );
    }
}

/// What each member's program calls, with the imports it needs. Every one reaches the helpers its
/// lowering branches to by bare symbol.
const MEMBERS: &[(&str, &str)] = &[
    (
        "hash",
        "io::print(toString(len(crypto::hash(crypto::Hash.SHA2_256, \"abc\"))))",
    ),
    (
        "generate",
        "LET kp AS crypto::KeyPair = crypto::generate(crypto::Certificate.Ed25519)\n  io::print(toString(len(kp.publicKey)))",
    ),
    (
        "sign",
        "LET seed AS List OF Byte = encoding::hexDecode(\"9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60\")\n  io::print(toString(len(crypto::sign(crypto::Certificate.Ed25519, seed, []))))",
    ),
    (
        "verify",
        "LET key AS List OF Byte = encoding::hexDecode(\"d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a\")\n  io::print(toString(crypto::verify(crypto::Certificate.Ed25519, key, [], [])))",
    ),
    (
        "seal",
        "LET key AS List OF Byte = encoding::hexDecode(\"feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308\")\n  LET nonce AS List OF Byte = encoding::hexDecode(\"cafebabefacedbaddecaf888\")\n  LET box AS crypto::Sealed = crypto::seal(crypto::SymmetricCipher.AES256GCM, key, nonce, [1b])\n  io::print(toString(len(box.tag)))",
    ),
    (
        "open",
        "LET key AS List OF Byte = encoding::hexDecode(\"feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308\")\n  LET nonce AS List OF Byte = encoding::hexDecode(\"cafebabefacedbaddecaf888\")\n  io::print(toString(len(crypto::open(crypto::SymmetricCipher.CHACHA20POLY1305, key, nonce, [1b], []))))",
    ),
];

const TARGETS: &[&str] = &[
    "macos-aarch64",
    "linux-x86_64",
    "linux-aarch64",
    "linux-riscv64",
    "windows-x86_64",
];

#[test]
fn every_crypto_member_still_links_the_helpers_its_lowering_names() {
    for (member, body) in MEMBERS {
        let project = common::temp_project(
            &format!("b1728_{member}"),
            &program(&["crypto", "encoding"], body),
        );
        for target in TARGETS {
            let output = Command::new(common::mfb_exe())
                .args(["build", "-q", "-target", target])
                .arg(&project)
                .output()
                .expect("run mfb build");
            assert!(
                output.status.success(),
                "`crypto::{member}` alone no longer builds for {target} (a natively-called helper its \
                 lowering names is not rooted):\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let _ = std::fs::remove_dir_all(&project);
    }
}
