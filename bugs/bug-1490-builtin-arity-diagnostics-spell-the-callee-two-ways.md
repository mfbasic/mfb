# bug-1490: builtin call diagnostics spell the same callee two ways (`collections.sort` and `collections::sort`)

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Diagnostics quality

Status: Open
Regression Test: (proposed) a syntax fixture with one bad call per emitter, pinning one spelling

The shape pass's builtin call rules (`check_builtin_arity`, `check_builtin_call`,
`src/ir/shape/calls.rs` / `expressions.rs`) print the callee's canonical dotted
name; the monomorphizer's template-binding diagnostics (`report_binding_failure`,
`src/monomorph/lower/instantiate.rs`) print the source spelling. One build can show
both forms for the same member.

Found by bs42-agent-b while fixing bug-936 (which keeps a wrong-arity call's
public name; which spelling to use is outside that doc).

## Failing Reproduction

Measured with the bs42-agent-b compiler (after bug-936), `mfb build -q .` on two
one-call programs:

```
IMPORT collections
FUNC main() AS Integer
  LET xs AS List OF Integer = [1, 2]
  LET s = collections::sort(xs, 1, 2)
  RETURN 0
END FUNC
```

→ ``Call to `collections.sort` has 3 argument(s), expected 1.``

```
IMPORT collections
FUNC main() AS Integer
  LET c AS List OF Integer = collections::sort("not a list")
  RETURN 0
END FUNC
```

→ ``Call to `collections::sort` cannot infer template arguments from `String`.``

## Correct behavior

One spelling for a builtin callee in every diagnostic, presumably the one the source
writes (`collections::sort`). Owner to confirm; many existing `build.log` goldens
carry the dotted form.
