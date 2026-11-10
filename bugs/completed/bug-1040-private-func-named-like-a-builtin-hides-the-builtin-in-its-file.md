# bug-1040: a `PRIVATE FUNC` named like a built-in (`len`) hides the built-in in its file, and the error prints the mangled name

Last updated: 2026-10-10
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Fixed (bug-staging-41, agent b)
Regression Test: tests/rt-behavior/functions/bug1040_private_builtin_overload_gap_fill, tests/syntax/functions/bug1040_private_builtin_overload_invalid

## Cause (coordinator, bug-staging-41)

Same rule as bug-924: a file-scoped (`PRIVATE`) name is an internal spelling, and it must not change what a call
can resolve to or what a message prints. `src/ast/scope_privates.rs:scope_privates` rewrites every in-file
reference to `len` to the mangled private name before types are known. That removes the built-in from the
candidate set, so a PRIVATE overload of a built-in name cannot fill gaps the way a PUBLIC one does. The fix
keeps the declared name through overload resolution. The candidate set for an in-file call is the file's private
overloads plus everything a PUBLIC overload would see. The private spelling is applied to the chosen function, not
to the call site's name beforehand. Diagnostics print the declared name (`len`), never `#<hash>$len`. Compare
against the PUBLIC case on the same program first and report what it does.

A `PUBLIC` function that overloads a built-in name fills a gap: the built-in still answers
the argument types the user function does not take. A `PRIVATE` one does not: inside its
file every call of that name goes to the file-scoped function.

**Correct behavior:** the same gap-fill rule as for a `PUBLIC` overload; the program prints
`43`. At the least, no `#<hash>$len` in a diagnostic.

## Failing Reproduction

Measured 2026-10-10 with main's compiler (`/tmp/main-dbg-target/release/mfb`, main at
a236fdd44), `mfb build -q .` in `/tmp/b912/pb`:

```
IMPORT io
TYPE Tag
  id AS Integer
END TYPE
PRIVATE FUNC len(t AS Tag) AS Integer
  RETURN t.id
END FUNC
FUNC main AS Integer
  io::print(toString(len(Tag[4])) & toString(len("abc")))
  RETURN 0
END FUNC
```
- Observed: `./src/main.mfb:9 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: … Argument 1 for `#c2515768f1aa7dc6$len` has type String, expected Tag.`
- Expected: prints `43`.

## What is known

`src/ast/scope_privates.rs:scope_privates` rewrites every in-file reference to `len` to the
file-scoped name before types are known, so the built-in is no longer a candidate. Whether
the `PUBLIC` case was compared on the same program was not checked by the coordinator (the
bug-912 agent's statement).

Found by the bug-912 agent (batch 20).

## Fix (bug-staging-41, agent b)

PUBLIC compared first, same program, main's compiler (`/tmp/main-dbg-target/release/mfb build -q .` in
`/tmp/bs41b/l1040-PUBLIC`): prints `43`. PRIVATE: `TYPE_CALL_ARGUMENT_MISMATCH … for `#c2515768f1aa7dc6$len``.

The rule restored where it lives: whether a callee overloads a built-in is decided by its declared name.
`ast::scope_privates` keeps rewriting in-file references to the file-scoped spelling (that is what makes a PRIVATE
name file-local), but the monomorphizer's four built-in-override decisions (`resolve_general_builtin_override`,
`resolve_overload`'s gate, `resolve_function_reference`'s gate, `resolve_builtin_override_reference`) now ask
`overridden_builtin(name)`, which reads the declared name through `internal_name::private_name_parts`. When the
built-in accepts the types, the call (or function value) is rewritten to the built-in's bare name, the spelling a
PUBLIC override's call already has; otherwise the file-scoped overload set fills the gap. Deleted: the four
`is_overridable(name)` tests on the internal spelling. Diagnostics: `rules::show_diagnostic`, the one render
boundary, now passes every message through `internal_name::display_text`, so no `#<hash>$` reaches a user
(`ir::verify`'s own `display_text` stays: `testutil::check_src_details` reads its `PendingDiagnostic`s directly).

Measured (macOS aarch64, this branch's compiler):
- `/tmp/bs41b/l1040-PRIVATE` → `43` (PUBLIC `43`).
- Matrix `/tmp/bs41b/m2` (two PRIVATE overloads, built-in String and List, a `FUNC(Tag)` value): PRIVATE and PUBLIC
  both print `450327`. A `FUNC(String)` value of `len` is "Built-in `len` is not a value" in both.
- `/tmp/bs41b/m1` (`len(3.5)`): "Argument 1 for `len` has type Float, expected Tag." (HEAD: `#c2515768f1aa7dc6$len`).
- `/tmp/bs41b/m3` (PRIVATE `len` in another file): `len("abcd")` is the built-in; `len(Tag[4])` is rejected, as
  file scoping requires.
- New fixtures: `tests/rt-behavior/functions/bug1040_private_builtin_overload_gap_fill` (prints `450327`; HEAD:
  SYMBOL_UNKNOWN_IDENTIFIER) and `tests/syntax/functions/bug1040_private_builtin_overload_invalid` (names `len`;
  HEAD: the mangled name). `bash scripts/test-accept.sh target/release/mfb /tmp/bs41b-accept 'bug1040_*'` → passed.

Expected golden movement: none (`grep -rlE '#[0-9a-f]{16}\$' tests` outside `.ir/.ast/.n*` → no file).
