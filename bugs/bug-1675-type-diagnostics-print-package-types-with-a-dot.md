# bug-1675: type-mismatch diagnostics spell a package type with the internal dot (`net.Url`, `tls.Socket`) instead of the source spelling `net::Url`

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (diagnostics quality)

Status: Open
Regression Test: tests/syntax (suggested: a `_invalid` fixture with a `net::Url` binding, call-argument and RECOVER mismatch; golden text must read `net::Url`)
Found by: bug hunt 2026-11-11 (I)

`ParameterType::name()` is the internal spelling (`net.Url`); `ParameterType::display()` is the
source spelling (`net::Url`), and `src/types.rs` says "Anything a user reads … uses
`display()`, never `name()` (bug-605)". bug-605 fixed the man pages; the type checker's
messages still use the internal form. In MFBASIC source `net.Url` means *field access*, so the
message names something the user cannot write.

The single correct behavior: every diagnostic that names a type spells a package qualifier
`::` — `expected net::Url`, `RECOVER must supply a net::Url value`.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64:

```
IMPORT io
IMPORT net

FUNC f(u AS net::Url) AS String
  RETURN u.host
END FUNC

FUNC main() AS Nothing
  LET u AS net::Url = 5
  LET s AS String = net::toUrl("http://h/")
  io::print(f(7))
END FUNC
```

```
./src/main.mfb:11 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: …
               Argument 1 for `f` has type Integer, expected net.Url.
./src/main.mfb:9 error[2-203-0007 TYPE_BINDING_MISMATCH]: …
               Binding `u` has initializer type Integer, expected net.Url.
./src/main.mfb:10 error[2-203-0007 TYPE_BINDING_MISMATCH]: …
               Binding `s` has initializer type net.Url, expected String.
```

and, with `LET u AS net::Url = net::toUrl("http://h/") TRAP(e) RECOVER END TRAP` /
`… RECOVER 5 …`:

```
./src/main.mfb:6 error[2-203-0067 TYPE_RECOVER_TYPE_MISMATCH]: …
               RECOVER must supply a net.Url value for the trapped expression.
./src/main.mfb:9 error[2-203-0067 TYPE_RECOVER_TYPE_MISMATCH]: …
               RECOVER has type Integer, expected net.Url.
```

(Also seen as `RECOVER must supply a tls.Socket value` for a `tls::accept` trap.) Note the
`a Integer` article in the same template for scalar types.

Contrast: `TYPE_UNKNOWN_VALUE` already says "Field `port` belongs to `net::Address`".

## Root Cause

- `src/ir/shape/statements.rs` — the valueless-RECOVER arm formats `recover_type.name()`.
- `src/ir/verify/ops.rs` (RECOVER value form, state assignment) and the binding / call-argument
  mismatch messages format types inferred by `src/ir/verify/env.rs:infer_type` — their
  internal strings. Hypothesis: the shared fix is to render through `display()` (or the same
  `.replace('.', "::")`) at the message boundary; grep every `format!` in `src/ir/verify/` and
  `src/ir/shape/` that embeds a type.

## Goal

- The five messages above read `net::Url`; goldens under `tests/syntax/**` that pin the dotted
  form are re-baselined only for this spelling (they are the bug, per this doc).
