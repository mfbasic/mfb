# bug-1710: a crafted `.mfp` whose IR type string nests deeply aborts the importer's build with a stack overflow (300 000 levels, 2.4 MB file) and costs quadratic time/memory well below that (8 000 levels: 30 s, 1.5 GB)

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Security (crash / resource exhaustion on untrusted package input)

Status: Open
Regression Test: (proposed) `src/ir/binary/tests/` — decoding an IR payload whose parameter type string is `"List OF " * 300_000 + "Integer"` (and `"RES " * 300_000 + …`, `"(" * N + "Integer" + ")" * N`) returns a `PACKAGE_BINARY_REPRESENTATION_DECODE_FAILED` error naming a nesting cap instead of aborting; plus a timing guard that a 257-level type is rejected in O(length)

Found by: bug hunt 2026-11-11 (b6)

The Binary Representation decoder caps statement/expression nesting at 256
(`MAX_DECODE_DEPTH`, "a crafted package can nest expressions/statements arbitrarily deep;
each level is one native stack frame, so an unbounded tree overflows the stack and aborts the
compiler before any structural check runs"), and the source parser caps type annotations at
`MAX_TYPE_DEPTH = 256` ("Type annotation nesting is too deep."). Type *strings* inside the IR
(parameter, return, local, field types — `ParameterType::parse(&r.string()?)`) have no cap at
all. `ParameterType::parse` and the merged-IR verifier both recurse one native frame per
nesting level, so a crafted package can:

- abort the importer's `mfb build` with `thread 'mfb' has overflowed its stack` / SIGABRT
  (exit -6) — 300 000 levels of `List OF ` or `RES ` (a 2.4 MB package);
- burn quadratic time and memory long before that: `ir::verify`'s `check_map_key_rules`
  calls `resource_base_type` (a full deep clone of the remaining type) at every level, so
  2 000 / 4 000 / 8 000 levels cost 1.3 / 5.7 / 30 s user and 115 MB / 411 MB / 1.59 GB RSS
  — 8 000 levels is a 64 KB string;
- 200 000 levels of parentheses (`(((…Integer…)))`) did not finish in 60 s
  (`strip_type_group` re-scans the remainder at every level).

`mfb pkg info`, `pkg doc` and `pkg validate` on the same files exit 0 (they never parse IR
type strings); only the importer's build is hit.

**The single correct behavior a fix produces:** decoding a package IR type string deeper than
the source cap (256) fails cleanly with a structural decode error
(`PACKAGE_BINARY_REPRESENTATION_DECODE_FAILED: type nesting exceeds 256`, reported as
`IMPORT_PACKAGE_INVALID`), in time linear in the string length — never a stack overflow,
never super-linear work.

References:

- `mfb spec package verifier-rules` — "Expression depth — every value expression is bounded to
  256 levels of IR nesting, the same cap the decoder imposes"; the IR payload must decode
  structurally ("truncation or invalid UTF-8 anywhere in the payload is an error").
- `src/ir/binary/mod.rs:MAX_DECODE_DEPTH` doc comment (quoted above) — the same threat,
  answered for ops/values but not types.
- `src/ast/expr/mod.rs:MAX_TYPE_DEPTH` — the source-side cap (a 300-level `List OF` parameter
  in source is rejected with "Type annotation nesting is too deep.").

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64),
`MFB_HOME=/tmp/bughunt/mfpfuzz/home`. `geo.mfp` is a normal unsigned package exporting
`total(xs AS List OF Integer) AS Integer`; `app1` imports it and calls
`geo::total([1, 2, 3])`. `/tmp/bughunt/mfpfuzz/tools/resect.py:replace_in_section` replaces the
IR (section 16) string `List OF Integer` with the crafted type, fixes the section length,
the following sections' offsets and `packageBinaryHash`; `deeptry.py` builds each variant:

```
$ python3 deeptry.py
RES*100k exit 1 7.6  RES RES RES … RES Integer. |
RES*300k exit -6 0.0 uses geo - [Unsigned] |  | thread 'mfb' (224245199) has overflowed its stack | fatal runtime error: stack overflow, aborting |
paren200k TIMEOUT
ListOF300k exit -6 0.0 uses geo - [Unsigned] |  | thread 'mfb' (224267210) has overflowed its stack | fatal runtime error: stack overflow, aborting |
```

Quadratic growth (`/usr/bin/time -l mfb build -q .`, `"List OF " * n + "Integer"`):

| n | user | max RSS |
| --- | --- | --- |
| 2000 | 1.27 s | 115 376 128 |
| 4000 | 5.70 s | 410 828 800 |
| 8000 | 30.25 s | 1 586 053 120 |

(the build finally fails with `TYPE_CALL_ARGUMENT_MISMATCH … expected List OF List OF …` —
the merged verifier's correct refusal, reached only after the quadratic walk). A
`sample` of the n=8000 build shows 1814/1826 samples in
`<mfb::types::ParameterType as Clone>::clone` under
`mfb::ir::verify::operands::TypeEnv::check_map_key_rules`.

- Observed: SIGABRT stack overflow / multi-second, multi-GB work from a tens-of-KB input.
- Expected: immediate `IMPORT_PACKAGE_INVALID` decode error.

Contrast: deep *expression* nesting is already capped by `MAX_DECODE_DEPTH`; the same type in
source is capped at 256 by the parser.

## Root Cause

- `src/types.rs:ParameterType::parse` recurses per `List OF`/`Map OF`/`Set OF`/`RES `/`(…)`/
  thread/function layer with no depth bound; it is called on attacker-controlled strings by
  `src/ir/binary/mod.rs` (returns, params, locals, fields).
- `src/ir/verify/operands.rs:TypeEnv::check_map_key_rules` calls
  `src/ir/verify/mod.rs:resource_base_type` → `strip_res(..).without_state()`, which clones the
  whole remaining type at every recursion level (O(n²) time and live memory).
- `src/types.rs:strip_type_group` is applied at each level of the parenthesized form (guess:
  O(n) scan per level → O(n²)).

## Goal

- All four `deeptry.py` variants exit 1 with a decode error in < 1 s; n=8000 likewise.

### Non-goals (must NOT change)

- Real packages (type depth ≤ 256) decode identically.

## Blast Radius

- `src/ir/binary/mod.rs` every `ParameterType::parse(&r.string()?)` site — fixed by a depth
  check at decode (e.g. a cheap pre-scan counting nesting tokens, or a depth-limited parse).
- `src/ir/binary/link_codec.rs` — LINK trailer `ParameterType::parse` of ctypes/param types
  (same hazard, not measured).
- `src/binary_repr/reader/type_decode.rs` type-table decode — type ids, not strings; bug-153
  already bounded its graph recursion — unaffected.

## Fix Design

Reject at decode: before `ParameterType::parse`, bound the nesting depth of the string
(count of nested `OF`/`TO`/`RES `/`(` layers) to `MAX_TYPE_DEPTH` and fail
`PACKAGE_BINARY_REPRESENTATION_DECODE_FAILED`. Separately consider making
`check_map_key_rules` borrow instead of cloning (`resource_base_type` returning a reference)
— the quadratic clone is also reachable from source types up to 256 levels, harmlessly.

## Validation Plan

- Regression test(s): the decode test above.
- Runtime proof: rerun `deeptry.py` and the n=8000 timing.
- Doc sync: `mfb spec package verifier-rules` — add type-string nesting to the decoder caps.
