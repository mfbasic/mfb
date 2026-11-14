# bug-1746: `mfb man debug values` and `mfb spec tooling debugger` say `show type string` names a literal `mfb_str_2`; on macOS it prints `_mfb_str_11` (the symbol unchanged)

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (man/spec drift)

Status: Open
Regression Test: (proposed) a src/debugger/values test pinning the `(the literal …)` suffix, and the man example text checked against it

Found by: bug hunt 2026-11-11 (M)

When `show type string <where>` reads a String literal from the executable's data, it
appends ` (the literal <name>)`. The man page and the spec both give the name as the
symbol "less one '_'", with the example `(the literal mfb_str_2)`. On macOS the
debugger prints the symbol as `list func` and `dis` show it, `_mfb_str_11`, with
nothing removed. The man example therefore cannot be reproduced. The spec's rule
("less one '_'") and the code (`plain_name`, which keeps any `_mfb…` name whole)
disagree.

Correct behavior (the side I believe is right): the code. The name shown should
match the one `dis` prints next to the `adrp/add` that loads the literal
(`; _mfb_str_1`), so a user can match the two. The man page and the spec should say
`(the literal _mfb_str_2)` and drop "less one '_'". If the Linux backends print the
name differently (ELF symbols carry no extra leading underscore), the spec should
state each host's form. Not measured on Linux: the remote boxes were out of scope.

References:

- `mfb man debug values` (src/docs/man/debug/06_values.md): "show type string reads
  it there too and says which literal it is: Length: 17 Value: "function handler "
  (the literal mfb_str_2)".
- `mfb spec tooling debugger` § show type (src/docs/spec/tooling/10_debugger.md):
  "adds ` (the literal <symbol less one '_'>)`: … (the literal mfb_str_2)".

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`, a signed copy), macOS
aarch64. Project `v1`, where `probeA`'s fourth argument is the literal
`"naïve 🎉 \"q\" \\ end"`:

```
$ mfb build --debug -O0 -q .
$ printf 'bp probeA\nrun\nshow type string x3\nq\n' | mfb dbg build/v1.out
...
DBG> show type string x3
Length: 21 Value: "naïve 🎉 \"q\" \\ end" (the literal _mfb_str_11)
```

- Observed: `(the literal _mfb_str_11)`.
- Expected by the man page and spec: `(the literal mfb_str_11)`.

## Root Cause

`src/debugger/values/mod.rs:show_literal` names the literal with
`src/debugger/names.rs:plain_name`, which returns any symbol that starts with `_mfb`
unchanged. The doc text describes a stripping step that the code does not do.

## Goal

- The man example and the spec rule match what `show type string` prints on each
  host.

### Non-goals (must NOT change)

- The `Length: … Value: "…"` part of the line.

## Blast Radius

- src/docs/man/debug/06_values.md and src/docs/spec/tooling/10_debugger.md: the only
  two places with the example (`grep -rn "the literal" src/docs`).
