# bug-1038: an imported return-type overload set cannot be selected by the expected type

Last updated: 2026-11-01
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness

Status: Fixed (bug-staging-28)
Regression Test: `tests/runtime/rt_imported_return_type_overload.rs` (`cargo test --release --test rt_imported_return_type_overload -- imported_return_type_overload`)

A package exports two functions that differ only in return type. Inside the package an
annotated binding selects one. From an importer the same call is `TYPE_OVERLOAD_AMBIGUOUS`.

**Correct behavior:** the binding's annotation selects the overload, as it does for a
same-project call; the importer prints `text TRUE`.


## Cause (coordinator, bug-staging-28)

- Rule: an expected type selects among return-type overloads the same way for an imported overload set as for a same-project one (the importer's `LET s AS String = rp::pick(1)` picks the `String` overload).
- Where: the imported-overload resolution path (the `TYPE_OVERLOAD_AMBIGUOUS` "matches N imported overloads" report) decides on argument types only and never consults the expected type the same-project path uses.
- Fix: imported sets go through the same selection (arguments, then expected type) as local sets: one selection function, not a parallel imported variant.

## Failing Reproduction

Measured 2026-10-10 with main's compiler (`/tmp/main-dbg-target/release/mfb`, main at
a236fdd44), `mfb build -q .` in `/tmp/b912/rt`.

Package `rp`, `src/lib.mfb`:
```
EXPORT FUNC pick(x AS Integer) AS String
  RETURN "text"
END FUNC

EXPORT FUNC pick(x AS Integer) AS Boolean
  RETURN x > 0
END FUNC
```
Importer `src/main.mfb`:
```
IMPORT io
IMPORT rp

FUNC main AS Integer
  LET s AS String = rp::pick(1)
  LET b AS Boolean = rp::pick(1)
  io::print(s & " " & toString(b))
  RETURN 0
END FUNC
```
- Observed: `./src/main.mfb:5 error[2-203-0101 TYPE_OVERLOAD_AMBIGUOUS]: … Call to `rp.pick` matches 2 imported overloads; annotate the argument types …` (and the same at line 6).
- Expected: builds; prints `text TRUE`.

## What is known

Not traced. Related: bug-870 (a return-type overload loses its expected type under an
inline TRAP) and bug-914 (imported-overload resolution keyed by alias).

Found by the bug-912 agent (batch 20).

## Fix (bug-staging-28)

Traced: `resolve_imported_overload` (`src/monomorph/lower/resolve.rs`) filtered the
imported set by argument types and reported any count above one as ambiguous; it never
received the call's expected type, which `resolve_overload` (the same-project path) uses
to select among a return-type overload set.

Both paths now go through ONE selection function, `select_call_overload`: keep the
candidates whose parameters accept the arguments; a sole one wins; otherwise the expected
type selects the one returning it; otherwise `TYPE_OVERLOAD_AMBIGUOUS`. The callers
differ only in the type comparison they pass (`param_type_matches` — `params_match`'s
per-parameter rule — for a project set; `types_compatible` over `normalize_type` for an
imported set) and how they map the chosen index to a symbol. The ambiguity message is
chosen by the set, not the caller: survivors sharing their parameter types get the
"differ only by return type; supply the expected type" text (unchanged for a local set,
now also an imported return-type set), survivors with different parameter lists get the
"annotate the argument types" text (an imported `f([])`; it no longer says "imported").

Tests (RED with main's compiler, `MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb`, 3/3
failed; GREEN with this tree, 3/3 passed): the bug's importer (`text TRUE`), the
enclosing `RETURN` type as the expected type (`text FALSE`), and a no-expected-type call
that stays `TYPE_OVERLOAD_AMBIGUOUS` with the return-type wording.

Expected golden moves: none. The local message text is byte-identical
(`tests/syntax/functions/func_return_overload_ambiguous_invalid`,
`bug107_multifile_diag_attribution`, `encoding/func_encoding_utf8Encode_ambiguous_invalid`
pin it), and the imported path changes only for a call that used to fail with
`TYPE_OVERLOAD_AMBIGUOUS`; no golden holds the old imported wording
(`grep -rln "imported overloads" tests` → no match).

Spec: `architecture monomorphization` (Overload resolution, Imported overloads),
`architecture type-inference` (Overload resolution), `language functions` (Overloading).
