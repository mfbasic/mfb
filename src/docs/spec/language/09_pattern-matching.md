# 9. Pattern Matching

`MATCH` binds concrete union member values and matches literals; exhaustiveness is checked at compile time. A call scrutinee auto-unwraps (use an inline `TRAP` for local error handling, §8.4).

```basic
FUNC area(s AS Shape) AS Float
  MATCH s
    CASE Circle(c) : RETURN 3.14159 * c.radius * c.radius
    CASE Rect(r)   : RETURN r.w * r.h
    CASE Point(p)  : RETURN 0.0
  END MATCH
END FUNC
```

Also handles values (replacing the old `SELECT CASE`):

```basic
MATCH grade
  CASE "A"      : io::print("Great")
  CASE "B", "C" : io::print("OK")
  CASE ELSE     : io::print("?")
END MATCH
```

- If the scrutinee type is a union type, each non-`ELSE` union case must bind one local: `CASE MemberType(binding)`.
- A union is not comparable (§4.11), so over a union scrutinee a value arm — a member's constructor (`CASE Sq[1.0]`, `CASE Sq[s := 1.0]`), any element of a one-of list of them, or a local of member type (`CASE lit`) — has no `=` to match by and is `TYPE_MATCH_PATTERN_MISMATCH`, reported once per arm; compare the payload with a guard on the binding form instead (`CASE Sq(q) WHEN q = lit`). [[src/ir/verify/matching.rs:check_match_patterns]]
- Every other value arm needs a comparable scrutinee type too, exactly as `=` does: over a `List`, `Set` or `Map`, or a record with a union or collection field (any type §4.11 does not make comparable), a value arm such as `CASE [1]` or `CASE Holder["a", Circle[1.0]]` is `TYPE_REQUIRES_COMPARABLE` at the arm, reported once per arm; use `CASE ELSE`, or bind the value and test it in a guard. A pattern whose type does not fit the scrutinee is the type mismatch above instead. [[src/ir/verify/matching.rs:check_match_patterns]] [[src/ir/verify/operands.rs:is_comparable]]
- The scrutinee keeps its declared union type. The bound case local has the concrete member type.
- A member that is a template instantiation is named by its template: over an `Opt OF Integer` scrutinee whose union carries `Some OF Integer`, the arm is `CASE Some(s)` and `s` has type `Some OF Integer` (§4.3).
- Literal patterns and comma-separated literal lists.
- `NOTHING`, `TRUE`, `FALSE`, strings, and numbers are literal patterns.
- An unsuffixed numeric literal pattern takes a `Fixed` or `Money` scrutinee's type, exactly as it would in a `LET` of that type, so `CASE 1.5` matches `1.5F` and `CASE 5` matches `5m`. The arm compares values of the scrutinee's type. [[src/ir/lower/statement.rs:lower_match_case]] A literal or record arm matches exactly when the scrutinee `=` the pattern, so a `Float` arm uses IEEE equality: `CASE 0.0` matches `-0.0`. [[src/codegen/memory/value/builder_value_semantics/mod.rs:lower_match_compare]]
- Enum matches use qualified enum member patterns such as `Color.Red`. An enum case parses as a member-access literal, so the `Type.Member` qualifier is required for the arm to count toward exhaustiveness — a bare `CASE Red` does not. The qualifier alone classifies the arm: an enum member that shares its name with a declared `TYPE`, a union member type, or another enum's member is still that enum's member, and over a union scrutinee a qualified enum arm is a pattern of the wrong type (`TYPE_MATCH_PATTERN_MISMATCH`), never the same-named union member [[src/ir/verify/matching.rs:check_match_patterns]]. A member access whose qualifier does not name an enum type reads a value, not an enum member: `CASE r.x` or `CASE 1, mkBox(5).v` over an `Integer` scrutinee is a value arm compared with `=`, like `CASE y` for a local `y`. [[src/codegen/memory/value/builder_value_semantics/mod.rs:match_member_key]]
- Guards: `CASE Rect(r) WHEN r.w = r.h : ...`.
- `CASE ELSE` is the catch-all fallback.
- **Exhaustiveness**: unions must cover all member types; enums must cover all members (each matched via the qualified `Type.Member` form). Open types (`Integer`, `String`, etc.) require a `CASE ELSE` or it is a compile error (`TYPE_MATCH_NOT_EXHAUSTIVE`). Guarded `CASE` arms do not contribute to compile-time coverage because the guard can fail; use an unguarded arm or `CASE ELSE` to cover the remaining values. Coverage is computed only from unguarded arms: a union arm contributes its member type name, an enum arm contributes `Type::Member`, and an unguarded `CASE ELSE` makes the match exhaustive.
- A call scrutinee auto-unwraps to its value; to handle its failure locally, use an inline `TRAP` (see §8.4). A failure is never matched, only trapped. `CASE Error(e)` names the built-in `Error` record, so over a scrutinee whose union does not carry it, it is a pattern of the wrong type (`TYPE_MATCH_PATTERN_MISMATCH`) like any other record arm. `Result`, `Ok` and `Err` are ordinary names (§8.5b): a union member a user declares as `TYPE Ok` or `TYPE Err` is matched by `CASE Ok(x)` / `CASE Err(x)` like any member. [[src/ir/shape/calls.rs:checker_binds_pattern]] (Internally, the `#Result`-typed scrutinee that only compiler-built IR can carry is not checked for exhaustiveness.) [[src/ir/verify/matching.rs:check_match_patterns]] [[src/ir/verify/matching.rs:check_match_exhaustive]]

A failed `thread::transfer` is handled by `TRAP`, not `CASE Error`. Its inline handler may reuse the resource because a failed transfer retains sender ownership (§16).

## See Also

* ./mfb spec language types — the union and enum types `MATCH` binds and checks for exhaustiveness
* ./mfb spec language error-model — why a failure is trapped, never matched
* ./mfb spec package verifier-rules — where `MATCH` exhaustiveness is enforced on the IR
