# bug-1850: a PRIVATE TYPE on a thread's message plane (`ThreadWorker OF Hid TO …`, `Thread OF Hid TO …`) is `SYMBOL_UNKNOWN_TYPE` for the whole thread type

> **Cause (coordinator, phase 36).** Rule: the same file-scope rename (`scope_privates.rs`) rewrites a type string by identifier token; every later consumer of a type string must then treat a mangled name `#<16 hex>$Name` as ONE identifier.
> Place: `src/types.rs:type_prefix_len` (and its callers that split `ThreadWorker OF Msg TO Out`, around `src/types.rs:1344`): it measures a type prefix by parse constructor and does not measure a mangled private name, so the whole thread spelling is "unknown".
> Fix: `type_prefix_len` measures a mangled name as one identifier, bare and under `List OF`/`Thread OF`; extend its guard `type_prefix_len_measures_every_parse_constructor`. If measurement shows the scanner is fine and another place is wrong, say so and fix that place under the same rule.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected)

Status: Fixed (bug-staging-55, agent A)
Regression Test: tests/rt-behavior/threads/private-message-type-rt (prints `3`, `105`, `17`); unit test src/types/tests/more.rs `type_prefix_len_measures_a_mangled_private_name`, the mangled-name half of bug-463's guard `type_prefix_len_measures_every_parse_constructor` (moved out of `src/types/tests/mod.rs`, which it would push past the 1000-line test-file budget; mangled spellings bare, under `List OF`/`Map OF`/`FUNC(`/`RES … STATE`/user generics/`Thread OF … RES … TO`, plus a `thread_parts_full` split)

Found by: bug hunt 2026-11-11 (e7)

A record declared `PRIVATE TYPE Hid` in a file may be used by that file everywhere a
type is written — including as a thread's **output** plane (`ThreadWorker OF Integer TO
Hid` builds and runs) and as a `Map`/`Set`/`List` element or key. But naming it on the
**message** plane of a thread type fails the build:

```
Type `ThreadWorker OF Hid TO Integer` is not a built-in or top-level project type.
Type `Thread OF Hid TO Integer` is not a built-in or top-level project type.
```

The diagnostic names the whole thread spelling, not `Hid`, which is the tell that the
type string was never decomposed. Making `Hid` PUBLIC is the only workaround, which
defeats the file-scoping the spec promises. The spec puts no visibility restriction on a
message type: any sendable record is a valid `Msg`.

**Correct behavior:** `ThreadWorker OF Hid TO Integer` / `Thread OF Hid TO Integer`
resolve with a PRIVATE `Hid` exactly as with a PUBLIC one; the program below prints `3`.

References:

- `./mfb spec language modules-and-packages` Visibility — a PRIVATE declaration is
  file-local and "the compiler renames each to a file-unique internal name before
  resolution"; nothing restricts where in its own file it may be named.
- `./mfb spec language threads` — "A thread entry point must have type ISOLATED
  FUNC(ThreadWorker OF Msg TO Out, …)"; `Msg` is any sendable type.
- bug-463 (the same scanner failing on `RES` collections on the message plane) and its
  guard `type_prefix_len_measures_every_parse_constructor`; bug-1847 and bug-1971 (other
  positions the PRIVATE rename does not survive).

## Failing Reproduction

mfb at HEAD 57f6705b0e (`/tmp/bughunt-target/release/mfb`), macOS aarch64,
`/tmp/bughunt/multifile/pos5/src/a.mfb` (excerpt; `main.mfb` prints `runThread()`):

```
IMPORT thread
PRIVATE TYPE Hid
  x AS Integer
END TYPE
PRIVATE ISOLATED FUNC worker(w AS ThreadWorker OF Hid TO Integer, seed AS Hid) AS Integer
  LET m = thread::receive(w)
  RETURN seed.x + m.x
END FUNC
FUNC runThread() AS Integer
  RES h AS Thread OF Hid TO Integer = thread::start(worker, Hid[x := 1])
  thread::send(h, Hid[x := 2])
  RETURN thread::waitFor(h)
END FUNC
```

- Observed (`mfb build -q .`, exit 1):
  ```
  ./src/a.mfb:19 error[2-201-0015 SYMBOL_UNKNOWN_TYPE]: type name could not be resolved
                 Type `ThreadWorker OF Hid TO Integer` is not a built-in or top-level project type.
  ./src/a.mfb:24 error[2-201-0015 SYMBOL_UNKNOWN_TYPE]: type name could not be resolved
                 Type `Thread OF Hid TO Integer` is not a built-in or top-level project type.
  ```
- Expected: builds; prints `3`.

Contrast cases (all measured today):

- `/tmp/bughunt/multifile/pos5b` — the same program with `TYPE Hid` (PUBLIC) builds and
  prints `3`.
- `/tmp/bughunt/multifile/pos6` — with the same `PRIVATE TYPE Hid` and `PRIVATE ENUM
  Color`: `ThreadWorker OF Integer TO Hid` (output plane), `Map OF Color TO Integer`,
  `Map OF String TO Hid`, `Set OF Color`, `List OF Hid` (pos1) all build and run.
- With a PUBLIC `TYPE Hid` in another file as a decoy (`/tmp/bughunt/multifile/pos5c`)
  the error is the same — the spelling is not resolved against anything, so there is no
  silent misbinding, only a rejection.

## Root Cause

`src/ast/scope_privates.rs:rewrite_type_str` correctly turns the annotation into
`ThreadWorker OF #<hash>$Hid TO Integer`. The thread type parser
(`src/types.rs:thread_parts_full` → `split_thread_types`) then measures the message
element with `src/types.rs:type_prefix_len`, whose base-name scan accepts only
`is_ascii_alphanumeric() || '_' || ':' || '.'`. The mangled name begins with the
internal sigil `#` and contains `$` (`crate::internal_name::mangle_private`), so the
scan stops at index 0, `base_end == 0` returns `None`, `split_thread_types` returns
`None`, and the whole spelling stays an opaque `ParameterType::Named(...)`. The resolver's
compound arms never see a thread type, so `src/resolver/resolution/types.rs:resolve_leaf`
looks the full string up as a nominal and reports it unknown (rendered through
`display_text`, which is why the message shows `Hid`, not the mangled form).

The output plane is immune because `split_thread_types` takes "everything after the
last ` TO `" without measuring it — the asymmetry `type_prefix_len`'s own doc comment
describes. `List OF`/`Map OF` annotations are immune because their element/value is
likewise a trailing, unmeasured position (and `Map`'s key splitter does not use this
scan). `type_prefix_len` already special-cases one sigil-spelled name (`#Result OF T`),
so the mangled PRIVATE shape is simply the second sigil spelling it was never taught.

## Goal

- `type_prefix_len` measures a mangled PRIVATE name (`#<16 hex>$Name`) as one base
  identifier wherever a plain identifier is accepted, so `ThreadWorker OF Hid TO Integer`
  and `Thread OF Hid TO Integer` parse structurally with a PRIVATE `Hid` (also as a
  user-generic argument on the message plane, `Thread OF Box OF Hid TO Integer`).
- pos5 builds and prints `3`; pos5b/pos6 output unchanged.

### Non-goals (must NOT change)

- Accepting user-typed `#`/`$` in source — the lexer already refuses them; this is only
  the internal post-rename spelling.
- The output-plane and `List`/`Map` behavior (already correct).

## Blast Radius

- `src/types.rs:type_prefix_len` base-name scan — fixed by this bug (accept the mangled
  prefix, e.g. by delegating to `internal_name::strip_private_hash`-style recognition, as
  it already does for `RESULT_TYPE`).
- `src/types.rs:resource_element_len` — the `RES` plane's measurement; a PRIVATE
  `RESOURCE` on a thread's `RES` plane is the same hazard. Latent, not observed to fail
  here (requires a user RESOURCE with a LINK close op); fix together.
- `type_prefix_len`'s `func_body_len` / user-generic argument loop — any leading
  position inside a thread message type that holds a mangled name (`Thread OF FUNC(Hid)
  AS Integer TO Integer`, `Thread OF Box OF Hid TO Integer`) — same fix covers them once
  the base scan accepts the shape; add to the unit test.
- `src/ast/scope_privates.rs:rewrite_type_str` — correct; unaffected.

## Fix Design

Teach the base-name scan one more shape: if the input starts with `INTERNAL_SIGIL`,
consume the sigil, the `FILE_HASH_HEX_LEN` hex digits and the `$`, then the identifier
tail, as one base token. Add the mangled spellings to
`type_prefix_len_measures_every_parse_constructor` (bug-463's guard), which is exactly
the gate meant to catch "a spelling that works on the output plane and fails on the
message plane".

Rejected: demangling before parsing — would lose the file-scoping and collide with a
PUBLIC type of the same name.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the rt-behavior fixture (pos5) and the `types.rs` unit assertions; confirm
      they fail.
- [ ] Audit every measured (leading) position in `type_prefix_len` for the mangled shape.

Acceptance: fixture fails with the two `SYMBOL_UNKNOWN_TYPE` above; unit test fails on
the mangled spellings.
Commit: —

### Phase 2 — the fix

- [ ] Extend the base-name scan; re-run the unit guard.

Acceptance: fixture prints `3`; guard green.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Run the threads rt-behavior tier and `cargo test types::`; no golden shifts
      expected (no existing fixture names a PRIVATE type on a message plane).

Acceptance: landing tier green.
Commit: —

## Validation Plan

- Regression test(s): the fixture and unit assertions above.
- Runtime proof: `mfb build -q /tmp/bughunt/multifile/pos5 && ./build/pos5.out` prints
  `3`, `105`, `Blue`, `limit other`.
- Doc sync: none expected.
- Landing gate: `scripts/test-accept.sh` rt-behavior threads tier; `cargo test --release types`.
- Full tier: scheduled background run.

## Open Decisions

- None.

## Summary

The thread type scanner never learned the PRIVATE rename's `#<hash>$` spelling; every
other container tolerates it only because their user-type positions are trailing and
unmeasured. One scan arm plus the existing bug-463 guard closes it.

## Fix

The Cause note held when measured: `src/types.rs:type_prefix_len`'s base-name scan
stopped at the `#` of `#<16 hex>$Hid`, so `split_thread_types` returned `None` and the
whole thread spelling stayed one nominal.

- `src/internal_name.rs:private_prefix_len` is now the one recognizer of the
  `#<16 hex>$` prefix of a mangled PRIVATE name (it was a closure inside
  `display_text`, which now calls it).
- `type_prefix_len` consumes that prefix as part of the base identifier and then scans
  the identifier tail. Every measured position goes through the base scan
  (`resource_element_len`, the `List`/`Set`/`Map` arms, `func_body_len`, the user-generic
  argument loop, `thread_body_len`), so they all take the mangled name with this one
  change.

Measured (macOS aarch64): the unit assertions were RED before (`#0fd20d0660c720e8$Hid is one
complete type but did not measure to its own length`), GREEN after (`cargo test
--release --bin mfb -- types::tests internal_name`: 43 passed). The probe (pos5 plus
`Thread OF Box OF Hid TO Integer` and `Thread OF List OF Hid TO Integer`) reported six
`SYMBOL_UNKNOWN_TYPE` before and prints `3`, `105`, `17` after; it is the new fixture.

Spec: `mfb spec architecture type-name-encoding` (thread splitting measures a mangled
PRIVATE name as one identifier) and `mfb spec language modules-and-packages` Visibility
(a thread type's planes are type positions that follow the rename).

### Goldens expected to move

None. `type_prefix_len` answers differently only for an input that starts with a
mangled PRIVATE prefix, where it used to return `None` and fail the build; the
`display_text` refactor is behaviour-neutral (same predicate, now named).

