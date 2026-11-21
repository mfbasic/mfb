# bug-1969: `.member` on an ENUM *value* (`c.Blue` where `c = C.Red`) has no root diagnostic — a cascade `TYPE_UNKNOWN_VALUE` at best, and in a comparison, MATCH scrutinee or call argument the build dies unlocated in native lowering

> **Cause (coordinator, phase 40).** Member access on an ENUM-typed value types as `Unknown` in `ir/verify/members.rs` (the record-required check covers `Integer`/`String` but the enum case never reaches it). Fix: report `TYPE_FIELD_ACCESS_REQUIRES_RECORD` for an enum value (with a `C.Blue` hint when the member exists) and suppress the cascade. Same cause-family as 1921/1986/1893: a shape yields `Unknown` with no reporting branch.

Last updated: 2026-11-21
Effort: small (<1h)
Severity: MED
Class: Correctness (invalid program reaches codegen; unlocated internal error)

Status: Fixed (bug-staging-59, agent B)
Regression Test: tests/syntax/types/field-access-on-enum-value-invalid

Found by: bug hunt 2026-11-11 (g4)

The grammar's `enumMember = ident "." ident` is disambiguated by name resolution: "type name on
left => enum member; value on left => field access". An enum value has no fields, so `c.Blue`
with `c` an enum-typed binding is a field access on a non-record. For an `Integer` or `String`
target the checker says so (`TYPE_FIELD_ACCESS_REQUIRES_RECORD: field access requires a record
value, got `Integer``); for an enum value it says nothing. The access types as `Unknown`, so a
`LET` gets only the cascade `TYPE_UNKNOWN_VALUE`, a `toString(...)` gets only the `Unknown`
argument mismatch, and in positions that accept `Unknown` (`=`, a MATCH scrutinee, an
`io::print` argument) the program passes every check and native lowering stops with
`error: native code field access target 'C' is not a record or variant while lowering …`,
with no file or line.

**The single correct behavior a fix produces:** `c.Blue` on an enum value is one located
`TYPE_FIELD_ACCESS_REQUIRES_RECORD` (ideally hinting `C.Blue` if the member exists), reported
first, with the `Unknown` cascade suppressed; nothing reaches native lowering.

References:

- `./mfb spec language grammar` — `enumMember` / the `ident.ident` disambiguation note.
- `./mfb spec architecture type-inference` and `.ai/codegen-invariants.md` ("Left unchecked in a
  type check means `Unknown`"; an `Unknown` must follow a reported error).
- Siblings fixed earlier for other fieldless types: bug-846 (collections), bug-1115
  (AttributedString), bug-1491 (thread handles) — all completed.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64). Each
program starts with

```
IMPORT io
ENUM C
  Red, Blue
END ENUM
FUNC main() AS Nothing
  LET c = C.Red
```

and ends with `END FUNC`; the line in between:

| line | observed (exit 1 in every case) |
| --- | --- |
| `IF c.Blue = C.Red THEN io::print("eq")` | `error: native code field access target 'C' is not a record or variant while lowering if` |
| `MATCH c.Blue` / `CASE ELSE : io::print("x")` / `END MATCH` | `error: native code field access target 'C' is not a record or variant while lowering match` |
| `io::print(c.Blue)` | `error: native code field access target 'C' is not a record or variant while lowering eval call io.print` |
| `LET d = c.Blue` | only `./src/main.mfb:N error[2-203-0043 TYPE_UNKNOWN_VALUE]` (no root rule) |

Contrast (same HEAD): `LET n = 5` / `LET d = n.foo` reports
`TYPE_FIELD_ACCESS_REQUIRES_RECORD … got `Integer``; `LET s = "x"` / `io::print(s.len)` reports
the same rule for `String`; `r.zz` on a record reports `TYPE_UNKNOWN_FIELD`.

Programs: `/tmp/bughunt/gfuzz/h/en1.mfb`, `en5.mfb`, `en6.mfb`, `en7.mfb`.

## Root Cause

`src/ir/verify/members.rs:fieldless_reason` returns a reason for unions, thread handles, opaque
built-ins and primitives, and `None` for every other `ParameterType::Named` ("A record, a
resource, `Error`/`ErrorLoc`, or a nominal this checker has no table for: the record lookup
after this judges the member"). An enum is a `Named` that is not a record, so it falls to the
record lookup, which has no table for it and reports nothing; the access stays `Unknown`. The
native lowering (`field access target … is not a record or variant`) is the first stage that
notices.

## Goal

- All four programs fail with one located `TYPE_FIELD_ACCESS_REQUIRES_RECORD` at the `c.Blue`
  line and no unlocated error.

### Non-goals (must NOT change)

- `C.Blue` (type name on the left) stays an enum member literal; enum `MATCH` arms unchanged.

## Blast Radius

- `src/ir/verify/members.rs:fieldless_reason` — fixed by this bug (add the enum case).
- Any other `Named` nominal without a record table (guess: imported package enums) should be
  checked by the same regression test.

## Resolution

Fixed (bug-staging-59, agent B).

Two places, one classification. `src/ir/verify/members.rs:fieldless_class` is now the one
"this type has no fields" classifier (the old `fieldless_reason` body, with the new `Enum` arm:
a union, an enum, a thread handle, an opaque built-in, or a primitive/collection/`FUNC` type);
`TypeEnv::fieldless_reason` only adds the reader-facing text, and for an enum names `C.Blue` when
the member exists (`pkg::Enum.Member` for a package enum). The verifier reports it
(`TYPE_FIELD_ACCESS_REQUIRES_RECORD`) at the access, so the comparison, MATCH scrutinee and call
argument positions no longer reach native lowering. `src/ir/shape/calls.rs:checker_types_unknown`
asks the same `fieldless_class` (exported as `ir::verify::fieldless_class`) to leave its own
`TYPE_UNKNOWN_VALUE` cascade out of `LET d = c.Blue`, so the access reports once; this also removes
the cascade that already followed a read off an `Integer` or `String`.

Existing goldens that move (expected, not edited here; measured with `scripts/test-accept.sh` over the
379 fixtures whose golden carries a type-related diagnostic): each loses exactly the `TYPE_UNKNOWN_VALUE`
cascade that followed a `TYPE_FIELD_ACCESS_REQUIRES_RECORD` on the same line, the plan working:
`tests/syntax/astrings/opacity-invalid` (main.mfb:8, `a.text`),
`tests/syntax/threads/func_thread_result_invalid` (main.mfb 5, 11, 12: `w.result`, `t.output`, `t.result`),
`tests/syntax/threads/thread-result-field-removed-invalid` (main.mfb:8, `t.result`).

Not fixed here, already open as bug-937: `LET d = p.zz` (unknown field of a known record) still
carries a `TYPE_UNKNOWN_VALUE` cascade beside `TYPE_UNKNOWN_FIELD`.

Regression test: `tests/syntax/types/field-access-on-enum-value-invalid`. Spec: `mfb spec language
types` §4.2 (field access) and §4.5.
