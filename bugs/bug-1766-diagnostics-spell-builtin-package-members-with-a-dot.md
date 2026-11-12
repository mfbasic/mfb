# bug-1766: diagnostics spell a built-in package *member* with the internal dot (`collections.concat`, `thread.start`, `collections.repeat`) instead of `collections::concat`

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (diagnostics quality)

Status: Open
Regression Test: (proposed) tests/syntax/diagnostics/builtin-member-spelling-invalid — an unknown member (`collections::concat`), an arity mismatch (`collections::repeat(xs, 3)`) and an argument mismatch (`collections::sum("x")`); golden text must read `collections::…`

Found by: bug hunt 2026-11-11 (N)

bug-1675 covers package *types* printed as `net.Url`. Package *members* have the same
defect, in at least three messages. In MFBASIC source `collections.concat` means a
field access on a binding named `collections`, so the message names something the
user cannot write. The unknown-member message also repeats the package
(`Built-in package `collections` does not export `collections.concat``).

**The correct behavior a fix produces:** every diagnostic that names a package member
spells it `pkg::member` (`Call to `collections::repeat` has 2 argument(s) …`). The
unknown-member message names the member once: "Built-in package `collections` does not
export `concat`", or "… does not export `collections::concat`".

References:

- `src/types.rs` (quoted in bug-1675): "Anything a user reads … uses `display()`, never
  `name()` (bug-605)".
- bugs/bug-1675-type-diagnostics-print-package-types-with-a-dot.md (the type-name half
  of the same rule).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64):

```
IMPORT io
IMPORT collections

FUNC main AS Integer
  LET xs AS List OF Integer = [1, 2]
  LET n AS Integer = len(xs) + len(collections::concat(xs, xs))
  io::print(toString(n))
  RETURN 0
END FUNC
```

- Observed: `./src/main.mfb:6 error[2-201-0011 SYMBOL_UNKNOWN_IDENTIFIER]: … Built-in
  package `collections` does not export `collections.concat`.`
- Expected: `… does not export `concat`.` (or `collections::concat`).

With line 6 changed to `… len(collections::repeat(xs, 3))` and line 7 to
`io::print(toString(n) & toString(collections::sum("x")))`:

- `error[2-203-0022 TYPE_CALL_ARITY_MISMATCH]: … Call to `collections.repeat` has 2
  argument(s), expected 3 to 4.`
- `error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: … Call to `collections.sum` has
  argument type(s) (String), expected List OF Integer, List OF Float, or List OF Fixed.`

The same spelling shows up in this hunt's other repros: `Call to `thread.start` …`,
`Call to `thread.waitFor` …` (bug-1761), and `Built-in package `datetime` does not
export `datetime.sleep``.

## Root Cause

- `src/resolver/resolution/types.rs` (the built-in member gate) formats
  `qualified_name` from `qualify_package_name(name, root, package)`, which is the
  internal `package.member` id, straight into the message.
- The type checker's call messages (`TYPE_CALL_ARITY_MISMATCH`,
  `TYPE_CALL_ARGUMENT_MISMATCH`) print the canonical call target (`collections.repeat`).
  Guess: they come from the registry/verify call checks
  (`src/ir/verify/calls.rs:check_call_argument_types` and the arity check beside it).
  They need the same source-spelling conversion `display()` gives types.

## Goal

- No user-facing diagnostic spells a built-in package member with `.`. The three
  messages above read `collections::…`.

### Non-goals (must NOT change)

- Rule codes and the rest of the message text. Internal ids in IR dumps.

## Blast Radius

- `resolver/resolution/types.rs` built-in member gate — fixed by this bug.
- The verify-time call-mismatch messages — fixed by this bug.
- The user-package branch of the same gate (bug-480) — not measured.
