//! The built-in `os` package (plan-31 / plan-55-B).
//!
//! `os` reaches the host process: it reads, tests, sets, unsets, and enumerates
//! environment variables, and reports read-only facts about the running process
//! and platform (command-line arguments, process id, executable path, OS family,
//! CPU architecture, host and user names, and CPU count).
//!
//! Migrated onto the clean-room registry (`crate::codegen::registry`) and onto the
//! `Body::abi_function` clean-room shape (crypto/io/fs/net). Each member owns its
//! `abi_function` body in its own `func_*.rs` (`lower_<name>`, branching on
//! `platform.family()` internally); genuinely-shared emitters live in `gen_env`,
//! `gen_introspect`, `gen_paths`, and `gen_shared` and are called by those bodies.
//! `os` owns **no** resource handle — `os::appResourcePath` merely *returns* a
//! `String`; the substring "resource" names no `RegistryResource`.
//!
//! `os::appResourcePath` is the one member that consumes per-compilation build
//! context: [`func_app_resource_path::lower_app_resource_path`] reads the real
//! `build_mode`/`module_name` off the `AbiCtx` (the strip/suffix selection baked
//! into the resource-base offset). Every other member accepts and ignores them.
//!
//! `os` is a fully data-only package: each call's return type is fixed per name,
//! no overload uses an argument union, and it contributes no builtin value type or
//! source companion — the registry's generic overload/return resolution answers
//! arity/return/validation with no custom resolver.

use crate::codegen::registry::{Registry, RegistryPackage};

mod gen_env;
mod gen_host_base;
mod gen_host_paths;
mod gen_introspect;
mod gen_paths;
mod gen_user_dirs;
pub(crate) use gen_host_base::BASE_ILL_FORMED;
pub(crate) use gen_paths::resource_base_offset;
mod gen_shared;
pub(crate) use gen_env::{
    emit_env_lock, emit_env_unlock, module_uses_env_lock, os_env_lock_init_hex,
};
pub(crate) use gen_shared::{
    env_lock_calls, OS_ARGC_GLOBAL_SYMBOL, OS_ARGV_GLOBAL_SYMBOL, OS_ENV_LOCK_SIZE,
    OS_ENV_LOCK_SYMBOL,
};

mod func_app_cache_path;
mod func_app_data_path;
mod func_app_resource_path;
mod func_arch;
mod func_args;
mod func_cpu_count;
mod func_environ;
mod func_executable_path;
mod func_exit;
mod func_get_config_or;
mod func_get_env;
mod func_get_env_or;
mod func_has_env;
mod func_host_name;
pub(crate) mod func_is_admin;
mod func_name;
mod func_pid;
mod func_prog;
mod func_set_env;
mod func_sleep;
mod func_unset_env;
pub(crate) mod func_uptime;
mod func_user_documents_path;
mod func_user_home_path;
mod func_user_name;
pub(crate) mod func_version;

const MODULE_INTRO: &str = r#"Process environment and platform introspection"#;
const MODULE_DESC: &str = r#"The `os` package reaches the host process: it reads, tests, sets, unsets, and
enumerates environment variables, and reports read-only facts about the running
process and platform (command-line arguments, process id, executable path, OS
family, CPU architecture, host and user names, and CPU count). `os` is a
built-in package, so `IMPORT os` needs no manifest dependency.

The introspection calls are all nullary and read-only. `os::name` and `os::arch`
are compile-time constants selected by the build target (`"macos"`/`"linux"`;
`"aarch64"`/`"x86_64"`/`"riscv64"`). `os::args` returns the command-line
arguments **after** the program name (element 0 is the first real argument, not
the executable). `os::prog` returns the invocation spelling from `argv[0]`,
while `os::executablePath` returns the resolved executable path.
`os::pid` and `os::cpuCount` return an `Integer`; `os::hostName`, `os::userName`,
and `os::executablePath` return a `String` and raise `ErrUnsupported` if the host
lookup fails.

The path calls return absolute directory paths for the running program, each
taking an optional `relative` path that is joined on with `/`:
`os::appResourcePath` (the resources the build shipped: beside the executable in
a console build, `Contents/Resources` in a macOS `--app`, `usr/share/<name>` in a
Linux `--app`), `os::appDataPath` (this app's per-user data directory),
`os::appCachePath` (its per-user cache directory), `os::userHomePath` (the user's
home folder) and `os::userDocumentsPath` (the user's Documents folder). They only
work out a path —
nothing is created — and raise `ErrInvalidPath` for a `.`/`..` component in
`relative` and `ErrUnsupported` if the host cannot answer.

Variable names and values are UTF-8 `String` values passed to and from the host
C library (`getenv`, `setenv`, `unsetenv`, and the platform environ accessor).
A name must be non-empty and, like a value, may not contain an embedded NUL byte
or, for a name, an `=` — the host requires NUL-terminated strings and uses `=`
to separate a name from its value.

Reads observe the live environment: `os::getEnv`, `os::getEnvOr`, `os::hasEnv`,
and `os::environ` all reflect both variables inherited from the host and any
changes a prior `os::setEnv`/`os::unsetEnv` made earlier in the same process. A
missing variable is a first-class outcome: `os::getEnv` raises `ErrNotFound`,
while `os::getEnvOr` returns a caller-supplied fallback and `os::hasEnv` reports
presence as a `Boolean`, so a program can choose whether absence is an error.

`os::environ` returns a `Map OF String TO String` snapshot built by walking the
process environment array and splitting each `NAME=VALUE` entry at its first `=`;
an `=` inside a value is preserved as part of the value. The map is an ordinary
value taken at the moment of the call and does not track later mutations.

`os::setEnv` and `os::unsetEnv` change process-global state. The `os`
environment calls take turns: an `os::getEnv`, `os::hasEnv`, or `os::environ` in
another `thread::` worker sees the environment either before or after a change,
never halfway through. A map returned by `os::environ` is a snapshot. All returned `String`, `Boolean`, and
`Map OF String TO String` values behave like any other value; the
package holds no resource handles."#;

/// Register the `os` package on the clean-room registry.
pub(crate) fn register(r: &mut Registry) {
    let mut pkg = RegistryPackage::new("os", MODULE_INTRO, MODULE_DESC);

    func_get_env::register(&mut pkg);
    func_get_env_or::register(&mut pkg);
    func_get_config_or::register(&mut pkg);
    func_has_env::register(&mut pkg);
    func_set_env::register(&mut pkg);
    func_unset_env::register(&mut pkg);
    func_environ::register(&mut pkg);
    func_args::register(&mut pkg);
    func_prog::register(&mut pkg);
    func_pid::register(&mut pkg);
    func_executable_path::register(&mut pkg);
    func_app_resource_path::register(&mut pkg);
    func_app_data_path::register(&mut pkg);
    func_app_cache_path::register(&mut pkg);
    func_user_home_path::register(&mut pkg);
    func_user_documents_path::register(&mut pkg);
    func_name::register(&mut pkg);
    func_arch::register(&mut pkg);
    func_host_name::register(&mut pkg);
    func_user_name::register(&mut pkg);
    func_cpu_count::register(&mut pkg);
    func_version::register(&mut pkg);
    func_uptime::register(&mut pkg);
    func_is_admin::register(&mut pkg);
    func_sleep::register(&mut pkg);
    func_exit::register(&mut pkg);

    r.add_package(pkg);
}

#[cfg(test)]
mod tests {
    use crate::codegen::registry::{self, registry};

    #[test]
    fn os_registered_on_the_clean_room_registry() {
        let pkg = registry().resolve_package("os").expect("os package");
        assert_eq!(pkg.functions().len(), 30);
        // os contributes no builtin value type and owns no resource.
        assert!(!registry().is_builtin_type("os"));
    }

    #[test]
    fn generic_dispatch_reaches_os() {
        assert!(registry().is_member("os.getEnv"));
        assert!(registry().is_member("os.prog"));
        assert!(registry().is_member("os.appResourcePath"));
        assert!(!registry().is_member("os.nope"));
        // Native members carry no rewrite target (they lower through Body::abi_function).
        assert_eq!(registry::rewrite_target("os.getEnv", &[]), None);
        // Fixed per-name return types.
        assert_eq!(
            registry::call_return_type_typed("os.getEnv")
                .map(|t| t.name().into_owned())
                .as_deref(),
            Some("String")
        );
        assert_eq!(
            registry::call_return_type_typed("os.hasEnv")
                .map(|t| t.name().into_owned())
                .as_deref(),
            Some("Boolean")
        );
        assert_eq!(
            registry::call_return_type_typed("os.setEnv")
                .map(|t| t.name().into_owned())
                .as_deref(),
            Some("Nothing")
        );
        assert_eq!(
            registry::call_return_type_typed("os.pid")
                .map(|t| t.name().into_owned())
                .as_deref(),
            Some("Integer")
        );
        assert_eq!(
            registry::call_return_type_typed("os.cpuCount")
                .map(|t| t.name().into_owned())
                .as_deref(),
            Some("Integer")
        );
        assert_eq!(
            registry::call_return_type_typed("os.version")
                .map(|t| t.name().into_owned())
                .as_deref(),
            Some("String")
        );
        assert_eq!(
            registry::call_return_type_typed("os.uptime")
                .map(|t| t.name().into_owned())
                .as_deref(),
            Some("Integer")
        );
        assert_eq!(
            registry::call_return_type_typed("os.isAdmin")
                .map(|t| t.name().into_owned())
                .as_deref(),
            Some("Boolean")
        );
        assert_eq!(
            registry::call_return_type_typed("os.environ")
                .map(|t| t.name().into_owned())
                .as_deref(),
            Some("Map OF String TO String")
        );
        assert_eq!(
            registry::call_return_type_typed("os.args")
                .map(|t| t.name().into_owned())
                .as_deref(),
            Some("List OF String")
        );
        assert_eq!(
            registry::call_return_type_typed("os.prog")
                .map(|t| t.name().into_owned())
                .as_deref(),
            Some("String")
        );
        assert_eq!(
            registry::call_return_type_typed("os.appResourcePath")
                .map(|t| t.name().into_owned())
                .as_deref(),
            Some("String")
        );
    }

    /// plan-99: `os::sleep(ms)` is handle-free — one `Integer` in, `Nothing` out.
    /// This is the descriptor half the deleted `thread::sleep` overload pair used to
    /// own (`resolve_sleep_both_handle_sides`): there is no handle argument to split
    /// on any more, so a single implementation answers every call site, and the
    /// worker/main-thread split moved entirely into the body (arena+8).
    #[test]
    fn sleep_resolves_handle_free() {
        fn rt(call: &str, args: &[&str]) -> Option<String> {
            let types: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            registry::resolve_call(call, &types, false)
        }
        assert!(registry().is_member("os.sleep"));
        assert_eq!(rt("os.sleep", &["Integer"]), Some("Nothing".into()));
        // Arity negatives: no nullary form, no second argument (the old handle side).
        assert_eq!(rt("os.sleep", &[]), None);
        assert_eq!(rt("os.sleep", &["Integer", "Integer"]), None);
        // Type negatives: `ms` is an Integer, and a thread handle is NOT accepted —
        // passing one is the `thread::sleep`-shaped call this member replaced.
        assert_eq!(rt("os.sleep", &["String"]), None);
        assert_eq!(rt("os.sleep", &["Float"]), None);
        // Strict (validation) resolution also rejects a thread handle in the `ms`
        // slot — the `thread::sleep`-shaped call this member replaced. Lenient
        // resolution deliberately does not: an opaque handle type is a wildcard
        // there, exactly as it is for every other one-Integer builtin.
        assert_eq!(
            registry::resolve_call("os.sleep", &["Thread OF String TO Integer".into()], true),
            None
        );
        assert_eq!(
            registry::call_return_type_typed("os.sleep")
                .map(|t| t.name().into_owned())
                .as_deref(),
            Some("Nothing")
        );
        assert_eq!(
            registry::expected_arguments("os.sleep"),
            Some("Integer"),
            "the one-argument phrasing renders from the descriptor"
        );
    }

    #[test]
    fn niladic_calls_render_no_arguments() {
        // The bespoke "no arguments" phrasing rides on each niladic member's
        // descriptor `expected_arguments` field (the per-position render would
        // otherwise decline for a zero-parameter member).
        assert_eq!(
            crate::codegen::registry::expected_arguments("os.pid"),
            Some("no arguments")
        );
        assert_eq!(
            crate::codegen::registry::expected_arguments("os.environ"),
            Some("no arguments")
        );
        // The argument-taking calls render per-position from the registry.
        assert_eq!(
            crate::codegen::registry::expected_arguments("os.getEnv"),
            Some("String")
        );
        assert_eq!(
            crate::codegen::registry::expected_arguments("os.setEnv"),
            Some("String, String")
        );
    }

    #[test]
    fn os_owns_no_resource() {
        assert_eq!(
            crate::codegen::builtins::resource_close_function(
                &crate::types::ParameterType::declared("os")
            ),
            None
        );
        assert!(registry()
            .resolve_package("os")
            .expect("os")
            .resources()
            .is_empty());
    }
}
