# bug-1002: `TYPE_COLLECTION_OWNERSHIP_VIOLATION` is reported twice for one collection declaration that holds a thread worker

Last updated: 2026-10-06
Effort: small (<1h)
Severity: LOW
Class: Other (duplicated diagnostic)

Status: Fixed (bs36-agent-a)
Regression Test: `tests/syntax/threads/bug1002_collection_ownership_reported_once_invalid` (acceptance; ten BAD lines, one report each)

A single declaration of a collection whose element is a `ThreadWorker` produces the same
`TYPE_COLLECTION_OWNERSHIP_VIOLATION` twice.

**Correct behavior:** one diagnostic per offending declaration.

Cause (from bs17-agent-h's reading; not traced): two checks both fire. The declared-type check in
the bind arm (`check_map_key_comparable`, `src/ir/verify/ops.rs`) and the `ListLiteral` arm
(`src/ir/verify/values.rs`) each report it, and `check_map_key_comparable` can also report a
nested worker more than once on its own. A fix must decide which check owns the report.


## Cause (coordinator, bug-staging-36)

- Rule: each diagnostic is raised by one check, the one that judges the thing it names. `TYPE_COLLECTION_OWNERSHIP_VIOLATION` judges a declaration's declared collection type, so the declaration's type check owns it, and a nested worker is reported once.
- Where: the bind arm's `check_map_key_comparable` (`src/ir/verify/ops.rs`) and the `ListLiteral` arm (`src/ir/verify/values.rs`) both report it; `check_map_key_comparable` can also report one nested worker more than once.
- Fix: the value arm stops reporting what the declared-type check owns (it keeps reporting a literal with no declared type, if that path exists; measure), and the type walk reports each offending type once. Never deduplicate rendered diagnostics after the fact.

## Failing Reproduction

Measured by the coordinator on 2026-10-06 with main 468ff0f94 (`/tmp/main-dbg-target/release/mfb`).

```
IMPORT io
IMPORT thread
ISOLATED FUNC spin(t AS ThreadWorker OF String TO Integer, n AS Integer) AS Integer
  LET xs AS List OF RES ThreadWorker OF String TO Integer = []
  RETURN n * 2
END FUNC
FUNC main AS Integer
  RES t = thread::start(spin, 21)
  io::print("thread=" & toString(thread::waitFor(t)))
  RETURN 0
END FUNC
```

`mfb build -q p11 2>&1 | grep -c TYPE_COLLECTION_OWNERSHIP_VIOLATION` → `2`. Expected `1`.

Found by bs17-agent-h while resolving the bug-975/bug-843 capture-rule integration.


## Resolution (bs36-agent-a, 2026-11-07)

- One judge per collection type (`src/ir/verify/values.rs`). The declaration's type walk
  (`check_map_key_rules`, now with independent `comparable` / `ownership` halves) owns the ownership rule for a
  declared type, and reports a `ThreadWorker` at the collection that holds it: a `List` element or `Map` value that
  is itself a collection the walk descends into (`walk_descends_into`) reports nothing at the outer level. That
  removes the walk's own repeat for nested collections.
- A collection literal whose type IS a declaration's — the initializer of an explicitly typed local or top-level
  binding, or a parameter default — is recorded by `mark_declared_literal` before its value is checked
  (`ops.rs` Bind arm, `verify/mod.rs` top-level binding and parameter default), and the `ListLiteral`, `SetLiteral`
  and `MapLiteral` arms leave the ownership half to the declaration (`literal_ownership_judged`). A judged literal
  records its own literal elements as judged too (their types are reached by the same walk), and a literal no
  declaration types (`LET e = [t]`, `len([t])`, `[[t]]`) judges its own type once. The record lives only for one
  `check_value` walk. No diagnostic is filtered after it is raised.
- Comparability (`TYPE_REQUIRES_COMPARABLE`) is unchanged: it stays the literal's on the local path (bug-832).
- RED: main reports the fixture's rule 22 times over its 10 BAD lines
  (`/tmp/main-dbg-target/release/mfb build -ast -ir tests/syntax/threads/bug1002_collection_ownership_reported_once_invalid 2>&1 | grep -c TYPE_COLLECTION_OWNERSHIP_VIOLATION`); GREEN: once per line.
- Unit test corrected: `ir::verify::tests::cbuffers_and_thread_messages::rejects_a_resource_in_a_set_literal`
  asserted the duplicate (count 2, "as the front end did", written by plan-107-B's relocation, ee663b1ce0, to keep
  parity with the retired checker). It protects that a resource in a set literal is rejected, which still holds; the
  count is the behaviour this bug proves wrong (its "Correct behavior: one diagnostic per offending declaration" and
  the coordinator's Cause). Only that line changed (2 → 1). Nothing else depends on it
  (`grep -rn TYPE_COLLECTION_OWNERSHIP_VIOLATION src/ir/verify/tests`).
- Spec `language threads` (the `ThreadWorker` collection sentence) updated.
- Found and filed, not fixed: bug-1351 (a top-level `AS Map OF <incomparable> TO V = Map … {}` reports
  `TYPE_REQUIRES_COMPARABLE` twice; bug-832's split exists only on the local path).

### Expected golden moves (coordinator)

Each loses the second `TYPE_COLLECTION_OWNERSHIP_VIOLATION` of its one declaration (the literal's repeat of the
declared map key), and nothing else (`build_replay::replay_shard_16`/`_21` fail on exactly these):

- `tests/syntax/resources/resource-collection-map-key-invalid/golden/build.log` (line 5)
- `tests/syntax/resources/record-res-field-map-key-invalid/golden/build.log` (line 24)
- `tests/syntax/resources/bug231_resource_union_map_key_invalid/golden/build.log` (line 15)
