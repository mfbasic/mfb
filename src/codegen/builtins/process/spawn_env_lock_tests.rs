//! bug-2051: every POSIX spawn form holds the runtime env lock across `fork`.
//!
//! The fork child of `process::spawn(args)` and `process::shell` finds the program with
//! `execvp` (`posix_spawnp` on macOS), which reads the child's copy of `environ` taken at
//! the fork. The copy is only consistent if no `os::setEnv`/`os::unsetEnv` is mid-update at
//! that instant, and those hold the env lock, so the spawn tail takes it before the fork and
//! the parent releases it right after. The child never touches the lock: it holds a copy of
//! the mutex in whatever state the parent left it, and it execs. A race this narrow does not
//! show on the boxes (`tests/rt-behavior/process/spawn-plain-while-setenv-churns-rt` passed
//! 3/3 on glibc and musl before the fix), so the order is pinned here on every POSIX backend.

use std::collections::HashMap;

use super::func_shell::lower_process_shell_helper_posix;
use super::func_spawn::lower_process_spawn_helper_posix;
use super::gen_shared::ProcBodyParts;
use crate::arch::ops::CodeOp;
use crate::codegen::engine::mir;
use crate::codegen::engine::types::CodegenPlatform;
use crate::os::linux::flavor::LinuxFlavor;
use crate::target::linux_aarch64::code::Aarch64;
use crate::target::linux_common::code::Platform as LinuxPlatform;
use crate::target::linux_riscv64::code::Riscv64;
use crate::target::linux_x86_64::code::X86_64;

type Lowered = Result<ProcBodyParts, String>;

/// Lower with a real target platform, which refuses an import the plan did not declare: declare
/// each one it names (the library is irrelevant to the instruction order under test).
fn declaring_imports(mut lower: impl FnMut(&HashMap<String, String>) -> Lowered) -> Lowered {
    let mut imports: HashMap<String, String> = HashMap::new();
    loop {
        match lower(&imports) {
            Err(e) => match e
                .split_once(" requires ")
                .and_then(|(_, r)| r.strip_suffix(" import"))
            {
                Some(name) => {
                    assert!(
                        imports
                            .insert(name.to_string(), "lib.so".to_string())
                            .is_none(),
                        "{name} was already declared: {e}"
                    );
                }
                None => return Err(e),
            },
            done => return done,
        }
    }
}

/// The libc routines the body calls, in stream order, with the index of the call, and the index
/// of its `_child` label.
fn calls_and_child(parts: &ProcBodyParts, symbol: &str) -> (Vec<(usize, String)>, usize) {
    let (ins, _, _) = parts;
    let calls = ins
        .iter()
        .enumerate()
        .filter(|(_, i)| i.op == CodeOp::BranchLink)
        .filter_map(|(at, i)| {
            let target = i.get("target")?;
            Some((at, target.trim_start_matches('_').to_string()))
        })
        .collect();
    let child = ins
        .iter()
        .position(|i| {
            i.op == CodeOp::Label && i.get("name").as_deref() == Some(&format!("{symbol}_child"))
        })
        .unwrap_or_else(|| panic!("no `{symbol}_child` label"));
    (calls, child)
}

fn check(what: &str, symbol: &str, parts: Lowered) {
    let parts = parts.unwrap_or_else(|e| panic!("{what}: {e}"));
    let (calls, child) = calls_and_child(&parts, symbol);
    let names: Vec<&str> = calls.iter().map(|(_, n)| n.as_str()).collect();
    let fork = calls
        .iter()
        .position(|(_, n)| n == "fork")
        .unwrap_or_else(|| panic!("{what}: no fork in {names:?}"));
    let mutex = |at: usize| calls[at].1.starts_with("pthread_mutex_");
    let before = (0..fork).rev().find(|&at| mutex(at));
    assert!(
        before.is_some_and(|at| calls[at].1 == "pthread_mutex_lock"),
        "{what}: the last mutex call before `fork` must be the env lock being taken: {names:?}"
    );
    let after = (fork + 1..calls.len()).find(|&at| mutex(at));
    assert!(
        after.is_some_and(|at| calls[at].1 == "pthread_mutex_unlock" && calls[at].0 < child),
        "{what}: the parent must release the env lock right after `fork`, before the child path: {names:?}"
    );
    assert!(
        calls
            .iter()
            .all(|(at, n)| *at < child || !n.starts_with("pthread_mutex_")),
        "{what}: the fork child must not touch the env lock: {names:?}"
    );
}

fn check_platform(what: &str, platform: &dyn CodegenPlatform) {
    for (call, symbol) in [
        ("process.spawn", "t_spawn"),
        ("process.spawnEnv", "t_spawn_env"),
    ] {
        check(
            &format!("{what} {call}"),
            symbol,
            declaring_imports(|imports| {
                lower_process_spawn_helper_posix(call, symbol, imports, platform, false)
            }),
        );
    }
    check(
        &format!("{what} process.shell"),
        "t_shell",
        declaring_imports(|imports| {
            lower_process_shell_helper_posix("process.shell", "t_shell", imports, platform, false)
        }),
    );
}

#[test]
fn every_posix_spawn_form_holds_the_env_lock_across_the_fork() {
    mir::set_backend(&crate::arch::aarch64::backend::AARCH64_BACKEND);
    check_platform(
        "macOS aarch64",
        &crate::target::macos_aarch64::code::Platform,
    );
    check_platform(
        "Linux aarch64 glibc",
        &LinuxPlatform::for_test(Aarch64, LinuxFlavor::Glibc),
    );
    check_platform(
        "Linux aarch64 musl",
        &LinuxPlatform::for_test(Aarch64, LinuxFlavor::Musl),
    );
    mir::set_backend(&crate::arch::x86_64::backend::X86_64_BACKEND);
    check_platform(
        "Linux x86_64 glibc",
        &LinuxPlatform::for_test(X86_64, LinuxFlavor::Glibc),
    );
    mir::set_backend(&crate::arch::riscv64::backend::RISCV64_BACKEND);
    check_platform(
        "Linux riscv64 glibc",
        &LinuxPlatform::for_test(Riscv64, LinuxFlavor::Glibc),
    );
}
