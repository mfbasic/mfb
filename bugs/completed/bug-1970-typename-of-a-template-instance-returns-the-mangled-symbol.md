> **Cause (coordinator, phase 55).** `typeName` is folded at compile time from the post-monomorphization NIR type (`memory/data/data_objects/static_names.rs`), whose nominal is the mangled instance symbol; the diagnostics' template-spelling table is not consulted. Fix: one spelling function for the instance's source spelling used by both diagnostics and `typeName` (not a second table); mangled symbols themselves unchanged.

# bug-1970: `typeName` of a user template instantiation returns the compiler's mangled symbol (`Box$Integer`, `Duo$Integer$String`, `Box$Box$Float`) instead of the source spelling (`Box OF Integer`)

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (documented result wrong; compiler vocabulary leaks to program output)

Status: Fixed (bug-staging-74, agent B)
Regression Test: tests/rt-behavior/generics/typename-template-instance-spelling-rt (the program below plus a `typeName` argument folded through a call and a field read; golden: the expected column)
and tests/runtime/rt_typename_template_instance.rs (the same program at -O0, -O1, -O2 and -O3)

Found by: bug hunt 2026-11-11 (g4)

`mfb man general typeName` says the result is "spelled the way you would write it in source"
and "Its type name comes back spelled as you would write it in source" (parameter table). For
built-in containers it is (`List OF Integer`), but for any user `TYPE`/`UNION` template
instantiation it is the internal monomorphization symbol with `$` separators. The mangled form
is not even unambiguous source-wise (`Box$Box$Float`) and appears inside container spellings
(`List OF Box$String`). bug-697 / bug-1941 fixed (or track) the same leak in diagnostics, which
have a render-time rewrite table (`src/rules/mod.rs:rewrite_mangled_tokens`); program output
has none.

**The single correct behavior a fix produces:** `typeName` of a template instance returns the
source spelling: `Box OF Integer`, `Duo OF (Integer, String)`, `Opt OF Integer`,
`List OF Box OF String`, `Box OF Box OF Float`.

References:

- `./mfb man general typeName` — Description and parameter table ("spelled as you would write it
  in source").
- `./mfb spec language templates` — the `OF T` / `OF (A, B)` spelling.
- bug-1880 and bug-1883 show `Box$Unknown` / `Box$Integer` from `typeName` in passing as
  contrast output; neither files it.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
TYPE Box OF T
  v AS T
END TYPE
TYPE Duo OF (A, B)
  a AS A
  b AS B
END TYPE
UNION Opt OF T
  Box OF T
  Duo OF (T, T)
END UNION
FUNC main() AS Nothing
  LET b = Box[3]
  io::print(typeName(b))
  LET p AS Duo OF (Integer, String) = Duo[1, "x"]
  io::print(typeName(p))
  LET o AS Opt OF Integer = b
  io::print(typeName(o))
  LET l = [Box["s"]]
  io::print(typeName(l))
  LET bb = Box[Box[1.5]]
  io::print(typeName(bb))
END FUNC
```

| line | observed | expected |
| --- | --- | --- |
| `typeName(b)` | `Box$Integer` | `Box OF Integer` |
| `typeName(p)` | `Duo$Integer$String` | `Duo OF (Integer, String)` |
| `typeName(o)` | `Opt$Integer` | `Opt OF Integer` |
| `typeName(l)` | `List OF Box$String` | `List OF Box OF String` |
| `typeName(bb)` | `Box$Box$Float` | `Box OF Box OF Float` |
| `typeName(collections::zip(["a", "b"], [[1], [2]]))` (built-in prelude `Pair`) | `List OF Pair$String$List$OF$Integer` | `List OF Pair OF (String, List OF Integer)` |

Program: `/tmp/bughunt/gfuzz/k/tn.mfb` (the `zip` row: `/tmp/bughunt/gfuzz/n/dc1.mfb`). Found while probing global initializers for the grammar
fuzzer (`typeName(Box[R[1]])` printed `Box$R`, `/tmp/bughunt/gfuzz/k/g6.mfb`).

## Root Cause

`typeName` is folded at compile time from the expression's static type
(`src/codegen/memory/data/data_objects/static_names.rs:static_type_name_for_fold_with_types`
and the builder twin `static_type_name_for_fold`), rendering `ParameterType::name()` of the
**post-monomorphization** NIR type, whose nominal is the mangled instance symbol. The
template-spelling table that `src/rules/mod.rs:set_template_spellings` installs for
diagnostics is not consulted on this path (hypothesis: the fold should render through the
same spelling table, or the instance should carry its source spelling).

## Goal

- The table's expected column is printed, at every `-O` level.

### Non-goals (must NOT change)

- Mangled symbols themselves (ABI/package names) and non-template `typeName` results.

## Blast Radius

- `typeName` fold (pre-pass and builder twins) — fixed by this bug.
- Any other user-visible string built from a NIR type name (guess: `toString` of a value
  carrying a type name, runtime error messages naming a type) — not measured here.

## Fix (bug-staging-74, agent B)

Cause as the note says: the three `typeName` folds (`static_eval.rs` twice, `string_values.rs` once) rendered `ParameterType::name()` of the post-monomorph type. They now render
through `type_name_spelling` (`codegen/memory/data/data_objects/static_names.rs`), which passes the rendered name through `rules::source_spelling`: the very function
`show_diagnostic` rewrites a diagnostic's text with (renamed from `rewrite_mangled_tokens`, now `pub(crate)`; bug-697's table, bug-1941's citation updated). No second table. The
table is rewritten whole-token by token, so every depth works (`List OF Box$String` -> `List OF Box OF String`) and the row for the prelude `Pair` too. Mangled symbols are untouched
(only the string a fold interns changes).

Measured on the fixed compiler: the table's six rows print the expected column at -O0, -O1, -O2 and -O3 (`rt_typename_template_instance`). A token the table does not know (an
instantiation made by an IMPORTED package's own compilation, which has no `type_instantiations` here) stays as it is, exactly as in a diagnostic; not fixed (it needs the
package to carry its instantiations' spellings) and not measured further.

Goldens expected to move: none. `grep -rlE "typeName\(" tests examples packages` over `.mfb`, intersected with sources that declare a template `TYPE`/`UNION` or call `zip`, is empty.
