# bug-1200: two overloads that differ only in a parameter's `STATE` clause are rejected as duplicates

Last updated: 2026-11-01
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness (overload sets; owner ruling)

Status: Fixed (2026-11-01, bug-staging-29, bs29-agent-r)
Regression Test: `tests/runtime/rt_state_parameter_calls.rs` (the six bug-1200 tests), `monomorph::helpers` unit test `a_state_clause_is_part_of_the_overload_identity`

Raised by bs28-agent-o while fixing bug-1060/1061 (it left the duplicate check as it was, since no doc settled it);
owner ruling 2026-11-01: "the full signature should be used".


## Cause (coordinator, bug-staging-29)

- (See the Cause section below; owner ruling 2026-11-01: full signature, STATE included, is the overload identity.)

## Owner ruling (2026-11-01)

An overload's identity is its FULL signature, a parameter's `STATE` clause included. `FUNC p(x AS fs::File STATE A)` and
`FUNC p(x AS fs::File STATE B)` are two members of one overload set, selected by the argument's `STATE`.

## Failing Reproduction

```
IMPORT io
IMPORT fs
TYPE A
  n AS Integer
END TYPE
TYPE B
  s AS String
END TYPE
FUNC p(x AS fs::File STATE A) AS String
  RETURN "A"
END FUNC
FUNC p(x AS fs::File STATE B) AS String
  RETURN "B"
END FUNC
FUNC main AS Integer
  RES fa AS fs::File STATE A = fs::createTempFile()
  RES fb AS fs::File STATE B = fs::createTempFile()
  io::print(p(fa) & p(fb))
  RETURN 0
END FUNC
```

- Observed (main's compiler at fd24c3711, `mfb build -q .`):
  `./src/main.mfb:12 error[2-201-0010 SYMBOL_DUPLICATE_TOP_LEVEL]: top-level symbol is declared more than once`.
- Expected: builds; prints `AB`.

## Cause (coordinator, bug-staging-29)

- Rule (owner): overload identity = the full signature including each parameter's `STATE` clause, in every place a
  signature is keyed: the resolver's duplicate check, the overload's mangled name, and overload selection.
- Where: the resolver's duplicate-top-level check (`SYMBOL_DUPLICATE_TOP_LEVEL`) and the overload-name mangling key on a
  signature with the `STATE` clause dropped (bs28-agent-o: "allowing it would mean changing the resolver's duplicate
  check and the overload names"); bug-1060's fix made selection compare resource bases and leaves the clause check to
  the verifier, so selection must now also prefer the member whose `STATE` matches the argument's.
- Fix: one signature key that includes the `STATE` clause, used by the duplicate check, the mangling and selection; a
  call whose argument STATE matches no member is the ordinary no-match diagnostic. Spec (language functions / overloads)
  states the rule. Mangled names of existing (STATE-free or single-member) overloads must not change.

## Fix (bs29-agent-r, bug-staging-29)

One signature: `HirParam::signature_type` (the parameter's type with its `STATE` clause attached) is the parameter's slot
in an overload's identity, read by every place a signature is keyed:

- the resolver's duplicate check (`insert_function`, and a `LINK` alias's key in `LinkFnSig`);
- the overload key (`overload_key`) and the return-type-set equivalence (`param_types_eq`);
- the mangled name (`overload_concrete_name`): it spells the clause only when a sibling shares the member's parameter
  bases and differs by a clause (`param_bases_eq` && !`param_types_eq`) — the `AS <return>` precedent. Every other
  member (STATE-free, or with no such sibling, e.g. libsnd's `loadFrames` pair) keeps its name;
- selection: a same-project member's parameter meets an argument by `registry::state_param_accepts` (same resource
  base, and a stateful parameter's clause is the argument's; a bare resource accepts any state) — the verifier's
  `check_argument_state_agreement` as a relation. An imported set applies the same clause rule on qualifier-free types
  (`Monomorphizer::normalize_qualifiers`).

Consequences (each pinned by a test):

- `p(fa) & p(fb) & p(fb) & p(fa)` prints `ABBA`; the same pair `EXPORT`ed from a package selects by state in the importer.
- A `STATE` no member declares is the ordinary no-match (`SYMBOL_UNKNOWN_IDENTIFIER`, "Callable `p` is not a top-level
  function", byte-for-byte the rule `p(1.5)` gets). This changes bug-1060's overloaded `TYPE_STATE_MISMATCH` row of
  `a_disagreeing_state_is_a_state_mismatch_for_every_callee_kind`: that row was written by 023beffbf (bug-1060), it
  protected "an overloaded callee's disagreeing state is diagnosed, not an unresolved name", and it is disproved by this
  doc's owner ruling and Cause note ("a call whose argument STATE matches no member is the ordinary no-match
  diagnostic"). Only that row was removed; the plain and template rows stand.
- Selection does not rank (spec: exact, no preference), so a bare `p(x AS fs::File)` beside `p(x AS fs::File STATE A)`
  is legal; `p(fa)` matches both (`TYPE_OVERLOAD_AMBIGUOUS`), any other state selects the bare one.
- A `FUNC` type annotation cannot spell a `STATE` clause (parser: "Function type must close with `)`"), so a value
  reference to a pair differing only by `STATE` cannot select one: `LET f AS FUNC(fs::File) AS String = p` is
  `TYPE_OVERLOAD_AMBIGUOUS` (measured with the fixed compiler on /tmp/bs29r/vref).

Expected golden moves: none. Only programs that failed with `SYMBOL_DUPLICATE_TOP_LEVEL`, or an overloaded call whose
argument `STATE` disagrees with its only base-matching member (bug-1060's row), change. Mangled names of existing
overloads are unchanged by construction (above) and measured: `artifact-gate.sh fs` / `encoding` via test-fast, and the
`.ir` of every `*overload*` fixture with an IR golden (bug104_aliased_overload_import, func_overload_value_valid,
func_override_overloaded, func_return_overload_valid) is byte-identical to its golden.
