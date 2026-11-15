//! bug-1589: a `LINK` result whose C type is narrower than the 64-bit register
//! (`CInt8`/`CInt16`/`CUInt8`/`CUInt16`/`CUInt32`) surfaced the raw register or
//! OUT word: `int8_t` `-1` came back as `4294967295`, an `OUT CInt16` of `-7` as
//! `65529`, and an unsigned narrow result kept whatever the callee left in the
//! upper bits. The C ABIs define only the low N bits of an N-bit result, so every
//! narrow integer read back -- the direct return, an `OUT` slot, and the value a
//! `SUCCESS_ON`/`ERROR_ON`/`RETURN` expression reads -- is extended from its
//! declared width and signedness.
//!
//! The oracle is a real C library compiled here. `dirty`/`dirty32` return a full
//! 64-bit value and are declared narrower on the MFBASIC side, which is exactly
//! a callee leaving the upper bits undefined (legal under every ABI).

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::process::Command;

const PROBE_C: &str = r#"#include <stdint.h>
int8_t i8id(int8_t a) { return a; }
int16_t i16id(int16_t a) { return a; }
int32_t out16(int16_t *o) { *o = -7; return 0; }
int32_t out8(int8_t *o) { *o = -3; return 0; }
int32_t outu16(uint16_t *o) { *o = 65535; return 0; }
uint64_t dirty(void) { return 0xdead000001ffULL; }
uint64_t dirty32(void) { return 0xdeadfffffffeULL; }
"#;

const MAIN_MFB: &str = r#"IMPORT io

LINK "probe" AS n
  FUNC i8id(a AS Integer) AS Integer
    SYMBOL "i8id"
    ABI (a CInt8) AS r CInt8
    RETURN r
  END FUNC
  FUNC isNeg8(a AS Integer) AS Boolean
    SYMBOL "i8id"
    ABI (a CInt8) AS r CInt8
    RETURN r < 0
  END FUNC
  FUNC i16id(a AS Integer) AS Integer
    SYMBOL "i16id"
    ABI (a CInt16) AS r CInt16
    RETURN r
  END FUNC
  FUNC i16gate(a AS Integer) AS Integer
    SYMBOL "i16id"
    ABI (a CInt16) AS r CInt16
    RETURN r
    ERROR_ON r = -1
  END FUNC
  FUNC out16() AS Integer
    SYMBOL "out16"
    ABI (o OUT CInt16) AS st CInt32
    RETURN o
  END FUNC
  FUNC out8() AS Integer
    SYMBOL "out8"
    ABI (o OUT CInt8) AS st CInt32
    RETURN o
    SUCCESS_ON o = -3
  END FUNC
  FUNC outNeg8() AS Boolean
    SYMBOL "out8"
    ABI (o OUT CInt8) AS st CInt32
    RETURN o < 0
  END FUNC
  FUNC outU16() AS Integer
    SYMBOL "outu16"
    ABI (o OUT CUInt16) AS st CInt32
    RETURN o
  END FUNC
  FUNC u8g() AS Integer
    SYMBOL "dirty"
    ABI () AS r CUInt8
    RETURN r
  END FUNC
  FUNC u16g() AS Integer
    SYMBOL "dirty"
    ABI () AS r CUInt16
    RETURN r
  END FUNC
  FUNC i8g() AS Integer
    SYMBOL "dirty"
    ABI () AS r CInt8
    RETURN r
  END FUNC
  FUNC byteg() AS Byte
    SYMBOL "dirty"
    ABI () AS r CByte
    RETURN r
  END FUNC
  FUNC u32g() AS Integer
    SYMBOL "dirty32"
    ABI () AS r CUInt32
    RETURN r
  END FUNC
  FUNC u32gate() AS Boolean
    SYMBOL "dirty32"
    ABI () AS r CUInt32
    RETURN r = 4294967294
  END FUNC
END LINK

FUNC main() AS Nothing
  io::print("i8id " & toString(n::i8id(-1)))
  io::print("isNeg8 " & toString(n::isNeg8(-3)))
  io::print("i16id " & toString(n::i16id(-5)))
  io::print("i16gate " & toString(n::i16gate(4)))
  LET failed = n::i16gate(-1) TRAP(e)
    io::print("i16gate fails " & toString(e.code))
    RECOVER 0
  END TRAP
  io::print("out16 " & toString(n::out16()))
  io::print("out8 " & toString(n::out8()))
  io::print("outNeg8 " & toString(n::outNeg8()))
  io::print("outU16 " & toString(n::outU16()))
  io::print("u8g " & toString(n::u8g()))
  io::print("u16g " & toString(n::u16g()))
  io::print("i8g " & toString(n::i8g()))
  io::print("byteg " & toString(n::byteg()))
  io::print("u32g " & toString(n::u32g()))
  io::print("u32gate " & toString(n::u32gate()))
END FUNC
"#;

#[test]
fn narrow_link_integer_results_extend_from_their_declared_width() {
    let root = std::env::temp_dir().join(format!("mfb_bug1589_{}", common::unique_nonce()));
    fs::create_dir_all(root.join("src")).expect("create project");
    fs::create_dir_all(root.join("vendor")).expect("create vendor dir");
    let source = root.join("probe.c");
    fs::write(&source, PROBE_C).expect("write probe.c");
    // As in `rt_link_cfloat`: a Linux build resolves the library for both libc
    // worlds of the host arch, and `vendor/` is flat, so the one library the host
    // `cc` builds is copied under each locator's filename.
    let (libraries, locator): (Vec<String>, String) = if cfg!(target_os = "macos") {
        (
            vec!["libprobe.dylib".to_string()],
            r#"{"os":"macos","type":"vendor","source":"libprobe.dylib"}"#.to_string(),
        )
    } else {
        let flavors = ["glibc", "musl"];
        let locators: Vec<String> = flavors
            .iter()
            .map(|libc| {
                format!(
                    r#"{{"os":"linux","arch":"{}","libc":"{libc}","type":"vendor","source":"libprobe-{libc}.so"}}"#,
                    std::env::consts::ARCH,
                )
            })
            .collect();
        (
            flavors
                .iter()
                .map(|libc| format!("libprobe-{libc}.so"))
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
    fs::write(
        root.join("project.json"),
        format!(
            r#"{{"name":"narrowint","version":"0.1.0","mfb":"1.0","kind":"executable","entry":"main","sources":[{{"root":"src","role":"main","include":["**/*.mfb"]}}],"targets":["native"],"libraries":{{"probe":[{locator}]}}}}"#
        ),
    )
    .expect("write project.json");
    fs::write(root.join("src/main.mfb"), MAIN_MFB).expect("write main.mfb");

    let executable = common::build_project(&root);
    let output = common::run_with_stdin(&executable, b"");
    assert_eq!(
        output.lines().collect::<Vec<_>>(),
        vec![
            "i8id -1",
            "isNeg8 TRUE",
            "i16id -5",
            "i16gate 4",
            "i16gate fails 77030008",
            "out16 -7",
            "out8 -3",
            "outNeg8 TRUE",
            "outU16 65535",
            "u8g 255",
            "u16g 511",
            "i8g -1",
            "byteg 255",
            "u32g 4294967294",
            "u32gate TRUE",
        ]
    );
}
