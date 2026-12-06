> **Cause (coordinator, phase 54).** A template's `AS RES T` return is checked per instantiation, so `TYPE_RES_REQUIRES_RESOURCE` is reported once per concrete type. Rule: a diagnostic on a template is reported once, at the declaration (bug-1032's rule). Fix: check at the template, naming `T`; suppress the per-instantiation copies.

# bug-1460: a template's `AS RES T` return gets `TYPE_RES_REQUIRES_RESOURCE` once per instantiation, naming each concrete type

Last updated: 2026-11-09
Effort: small (≤1h)
Severity: LOW
Class: Diagnostics

Status: Open
Regression Test: (proposed) a syntax fixture with `FUNC r OF T(x AS T) AS RES T` called as `r(1)` and `r(2.0)`,
expecting one `TYPE_RES_REQUIRES_RESOURCE` at the declaration naming `T`

Found by bs41-agent-a while fixing bug-1032 (bug-staging-41). Not fixed: it waits for a later phase.

## Failing Reproduction

Measured with main's compiler (`/tmp/main-dbg-target/release/mfb`) and with bs41-agent-a's tree after bug-1032,
macOS aarch64, `mfb build -q .` of (`/tmp/bs41a/r1460`):

```
IMPORT io
TYPE Cur
  n AS Integer
END TYPE

FUNC r OF T(x AS T) AS RES T
  RETURN x
END FUNC

FUNC main AS Integer
  LET v = r(1)
  LET w = r(2.0)
  RETURN 0
END FUNC
```

- Observed: two `TYPE_RES_REQUIRES_RESOURCE` at the declaration line, "Function `r` return is marked `RES` but
  `Float` is not a resource type" and the same for `Integer`; an uncalled template gets none.
- Expected: one diagnostic at the declaration, naming the declared `T`. A template parameter is never a resource
  (spec `language resource-management`: a parameter cannot be declared `RES`, there is no generic resource type), so
  `RES T` is refused by the declaration, not by what each call binds.

## What is known

- The `RES` marker rule (`ir::verify`'s `check_res_marker`) runs on the IR of each instantiation, where `T` is
  already substituted. bug-1032 fixed the same shape for a `STATE` clause on `T` (decided on the generic HIR in
  `hir::resource_params::take_stray_state`, reported once per declaration by `ir::shape`); the `RES` marker on a
  type variable has no such generic-HIR decision.
