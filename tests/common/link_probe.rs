//! A `LINK` probe library a test builds from C with the host `cc`, for a program
//! whose observable is what a native function does (a close op that prints, a
//! call that counts).

use std::fs;
use std::path::Path;
use std::process::Command;

/// Build `c_source` into `root/vendor` as library `name` and return the
/// project's `libraries.<name>` locator list (the JSON array's contents).
///
/// As in `rt_link_call_args`: a Linux build resolves the library for both libc
/// worlds of the host arch, and `vendor/` is flat, so the one library the host
/// `cc` builds is copied under each locator's filename.
pub fn build_vendor_library(root: &Path, name: &str, c_source: &str) -> String {
    fs::create_dir_all(root.join("vendor")).expect("create vendor dir");
    let source = root.join(format!("{name}.c"));
    fs::write(&source, c_source).expect("write the probe source");
    let (libraries, locator): (Vec<String>, String) = if cfg!(target_os = "macos") {
        (
            vec![format!("lib{name}.dylib")],
            format!(r#"{{"os":"macos","type":"vendor","source":"lib{name}.dylib"}}"#),
        )
    } else {
        let flavors = ["glibc", "musl"];
        let locators: Vec<String> = flavors
            .iter()
            .map(|libc| {
                format!(
                    r#"{{"os":"linux","arch":"{}","libc":"{libc}","type":"vendor","source":"lib{name}-{libc}.so"}}"#,
                    std::env::consts::ARCH,
                )
            })
            .collect();
        (
            flavors
                .iter()
                .map(|libc| format!("lib{name}-{libc}.so"))
                .collect(),
            locators.join(","),
        )
    };
    let mut cc = Command::new("cc");
    if cfg!(target_os = "macos") {
        cc.arg("-dynamiclib");
    } else {
        cc.args(["-shared", "-fPIC"]);
    }
    let built = root.join("vendor").join(&libraries[0]);
    let compiled = cc
        .arg("-o")
        .arg(&built)
        .arg(&source)
        .output()
        .expect("run cc");
    assert!(
        compiled.status.success(),
        "probe library build failed: {}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    for copy in &libraries[1..] {
        fs::copy(&built, root.join("vendor").join(copy)).expect("copy the probe library");
    }
    locator
}
