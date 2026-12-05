# bug-2501: a project file whose path is an injected builtin label (`builtins/astrings.mfb`) is treated as the builtin's own source

Last updated: 2026-12-05
Severity: LOW
Class: Correctness (a project's file gains a builtin package's scope)

Status: Open

Found by: bug-1980's fix (phase 50, agent A), while deciding whose source a function is.

The registry injects builtin source as files labelled `builtins/<package-or-helper>.mfb`, and a
project whose `sources` root is `builtins` gives its own files the same project-relative paths.
Several decisions are keyed on the path alone:

- `ir::package::home_declarations` homes every declaration of such a file in the builtin package
  (bug-1153), so the project's code sees that builtin's non-`EXPORT` declarations;
- `monomorph/lower/mod.rs` (`toolchain_origin`), `monomorph/lower/resolve.rs` (`builtin_set`) and
  `monomorph/lower/instantiate.rs` (the instantiation site) ask `internal_files.contains(path)`.

Measured with main's compiler: the same four-line program that names `astrings::AttributedString`
is refused as `src/astrings.mfb` (`SYMBOL_UNKNOWN_IDENTIFIER`: "Built-in package `astrings` does
not export `astrings.AttributedString`") and resolves the type as `builtins/astrings.mfb`
(failing later at `.spans` with `TYPE_UNKNOWN_VALUE`).

Expected: a project file is the project's whatever its path — either decided from the file's
`internal` flag everywhere, with the injected labels made impossible for a project to produce, or
the manifest refusing a source path under `builtins/`. A compiled package carries only the file
label, so the `.mfp` form needs the same answer.

bug-1980 does not depend on the path for a function's origin: a source build uses the `internal`
flag, and a decoded package also requires a builtin-internal name in the file.
