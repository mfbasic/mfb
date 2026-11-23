# bug-1789: N lambdas in one function compile in O(N²) time — every lambda clones the enclosing function's whole locals map in the typer, the shape walker and the monomorphizer (4,000 lambdas: 51 s `user`, 665 MB; 4,000 plain locals: under 2 s)

> **Cause (coordinator, phase 48).** The `HirExpression::Lambda` arms in `ir/shape/expressions.rs:walk_expecting`, `ir/lower/typing.rs:expression_type` and `monomorph/lower/body.rs` copy the enclosing scope's whole locals map (`locals.clone()`) to add the lambda's parameters, so N lambdas cost O(N × locals). Fix: a scope that layers the lambda's parameters over the parent (parent chain or persistent map) instead of cloning, used by all three walkers. Pure performance fix: the compiler's output must stay byte-identical (every `.ir`/`.ncode` golden, artifact gate 0 diffs); measure scaling by doubling N (not absolute seconds, the machine is loaded) with a RED test that fails before and passes after; do not add size cut-offs.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Other (compile-time and memory performance)

Status: Fixed (bug-staging-67); the `emit ops` share is bug-2131, block scopes are bug-2461
Regression Test: tests/codegen/codegen_lambda_count_compile_linear.rs (`cargo test --release --test codegen_lambda_count_compile_linear`) — a `main` holding N `LET fI = LAMBDA(x AS Integer) -> x + k + I` / `t = t + fI(I)` pairs for N = 500 and 2,000; via `tests/common/scaling.rs:assert_spans_linear` the `monomorphize`, `lower to IR` and `shape` spans (`mfb build -vv`) are capped at x8 for the 4x step (before: `monomorphize` x15.2 at 500 -> 2,000; `lower to IR` x14.6 and `shape` x14 measured at 250 -> 1,000; after, at 500 -> 2,000: x4.3 / x4.2 / x3.7). `emit ops` is not asserted: see below

Found by: bug hunt 2026-11-11 (e8)

A function that builds many lambdas compiles in time that grows with the square of the
lambda count. The same function with plain `LET` locals instead of lambdas stays linear,
and so do the same lambdas spread over many small functions. So the cost depends on how
many lambdas share one enclosing function, not on how many lambdas the program has.
Generated code (state machines, dispatch tables, test tables, UI callback wiring) hits
this first. 1,000 lambdas in one function already take 3.7 s, and 4,000 take 51 s and
665 MB.

**The single correct behavior a fix produces:** compile time and memory for one function
grow linearly with the number of lambdas it contains: each front-end span (`monomorphize`,
`lower to IR`, `shape`) and `emit ops` grows ≤ ~2.2× per doubling of N, as it does today
for N plain locals.

References:

- bugs/bug-1726-last-use-and-handover-liveness-materialize-a-live-set-per-op-and-run-four-times-so-compile-memory-is-quadratic-in-live-locals.md
  and bugs/bug-1730-register-allocation-linear-scan-run-is-superlinear-in-statements-per-function-16000-x-equals-x-plus-i-statements-take-3-4-s-and-382-mb.md
  cover codegen superlinearity in plain locals and statements. This one is separate: the
  plain-locals control below is linear through all four spans, and most of the cost here is
  in the front end, which those two bugs never touch.
- bugs/completed/bug-1035-emitted-code-quadratic-in-fallible-statements-and-compiler-memory-per-instruction.md
  sets the "compile cost grows linearly" contract this breaks.

## Failing Reproduction

Measured with mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`) on a loaded macOS
aarch64 host. Generator (`N` lambdas in `main`):

```
gen() { n=$1; { echo "IMPORT io"; echo "FUNC main() AS Nothing"; echo "  LET k = 1"; \
  echo "  MUT t AS Integer = 0"; for i in $(seq 1 $n); do \
  echo "  LET f$i = LAMBDA(x AS Integer) -> x + k + $i"; echo "  t = t + f$i($i)"; done; \
  echo "  io::print(toString(t))"; echo "END FUNC"; } > src/main.mfb; }
gen 4000 && /usr/bin/time -l mfb build -vv .
```

All builds succeed and every program prints the right sum (`n(n+1)+n`: 1002000 for
N = 1,000, 4004000 for N = 2,000).

| N lambdas in `main` | `user` | monomorphize | lower to IR | shape | emit ops | `main` machine instrs |
| --- | --- | --- | --- | --- | --- | --- |
| 1,000 | 3.67 s | 229 ms | 468 ms | 352 ms | 1,358 ms | 89,097 |
| 2,000 | 13.56 s | 1,744 ms | 3,480 ms | 1,365 ms | 5,914 ms | 178,097 |
| 4,000 | 51.11 s (665 MB max RSS) | 5,137 ms | 8,430 ms | 4,862 ms | 20,392 ms | — |

Contrast cases. These work today and become the regression guards:

| Shape | `user` | notes |
| --- | --- | --- |
| 4,000 plain locals in `main` (`LET fI = k + I` / `t = t + fI + I`) | ~2 s | monomorphize 18.8 ms, lower to IR 14.1 ms, shape 3.0 ms, emit ops 204 ms, `main` 80,108 instrs |
| 1,000 → 2,000 lambdas spread 10 per function | 1.63 s → 3.62 s | linear (×2.2) |
| 1,000 → 2,000 top-level FUNCs called from `main` | 0.54 s → 1.13 s | linear |
| 1,000 → 2,000 lambdas with **no** capture in `main` | 2.81 s → 9.07 s | still ×3.2, so the cost does not come from captures |

`main` grows linearly in machine code (89 k → 178 k instructions), so the extra time is
not spent emitting more code. The same amount of code costs more per instruction the more
lambdas the function holds.

## Root Cause

Front end (confirmed by reading the code and by a `sample` of the N = 4,000 build, where
`hashbrown::RawTable::clone` → `ParameterType::clone` under
`ir::shape::Walker::walk_expecting` is the hottest stack after malloc/free). Each of these
Lambda arms copies the enclosing scope's full locals map to add the lambda's parameters:

- `src/ir/shape/expressions.rs:Walker::walk_expecting`, the `HirExpression::Lambda` arm:
  `let mut nested = locals.clone();`
- `src/ir/lower/typing.rs:expression_type`, the `HirExpression::Lambda` arm:
  `let mut nested = locals.clone();`. `expression_type` is a query that runs many times per
  expression, so each lambda pays for this clone repeatedly.
- `src/monomorph/lower/body.rs`, the `HirExpression::Lambda` arm of the body lowerer:
  `let mut nested = context.clone();`, which clones `bound` and `locals`.

The locals map of a function holding N lambdas has about 2N entries by the time the last
lambda is reached, so N clones cost O(N²). Plain locals never clone the map, so the
contrast case stays linear.

`emit ops` (codegen) grows ×4.3 and ×3.4 per doubling while the code size stays linear.
Its cause is not identified. Hypotheses, most likely first:

1. A per-closure analysis rescans the function or the module. The N = 4,000 `sample`
   shows `codegen::engine::analysis::module_analysis::value_uses_call`/`module_uses_call`
   and `function_lowering::trap_analysis::unboxed_trap_result_candidates` walking the
   NIR. Confirm by counting calls per closure value in `lower_function`.
2. The pending-temporary or error-exit bookkeeping (`builder_values::pending_temps`,
   `control::builder_exits`, both present in the sample) scans every closure that is
   still live at each call through a function value. Each `fI(I)` is a fallible indirect
   call, and the function holds N closures that stay live until it returns.

## Goal

- With the generator above, `mfb build -vv` shows `monomorphize`, `lower to IR`, `shape` and
  `emit ops` each growing ≤ ~5× from N = 1,000 to N = 4,000, and `user` time at N = 4,000
  is within ~3× of the 4,000-plain-locals control.
- All three program outputs stay byte-identical.

### Non-goals (must NOT change)

- Lambda parameter scoping. A lambda parameter must still be rejected when it reuses an
  enclosing local (`SYMBOL_DUPLICATE_LOCAL`) or a visible top-level binding
  (`SYMBOL_SHADOWS_TOP_LEVEL_BINDING`), and the body must still see the parameters. The
  fix must replace the clone with a cheap overlay (a scope stack, or an insert followed by
  a remove), not with a map that drops the enclosing names.
- The emitted code.

## Blast Radius

- `src/ir/shape/expressions.rs:Walker::walk_expecting`: fixed by this bug.
- `src/ir/lower/typing.rs:expression_type`: fixed by this bug.
- `src/monomorph/lower/body.rs` (Lambda arm of the body lowerer): fixed by this bug.
- Any other `locals.clone()` taken per nested scope may be latent but has not been
  measured. Grep `locals.clone()` and `context.clone()` under `src/ir` and `src/monomorph`
  when fixing.
- The cause in codegen `emit ops` is unknown (see Root Cause). It must be found and fixed
  here, because the Goal covers that span.

## Fix (bug-staging-67)

The Cause note's rule, restored where it lives: a lambda's parameters are bound in a layer over the enclosing scope, not in a copy of it.

- `src/scope.rs` (new): `Scope<V>` (`get`, `contains_key`, `to_map`; a `HashMap` is one) and `ScopeLayer`, a few names over a parent scope.
- `ir::lower::expression_type` and every function it reaches that reads locals (`ir/lower/{call_args,captures,concat_fold,construct,expression}.rs`) and the shape
  walker's expression-level functions (`ir/shape/{expressions,calls}.rs`, `check_foreign_record_field`, `walk_handler`) take `&dyn Scope<ParameterType>`; the two
  Lambda arms layer. An inline `TRAP` handler inside an expression flattens the scope once (`Scope::to_map`), as it copied before.
- The resolver's expression walk takes `&dyn Scope<Symbol>`; its Lambda arm layers.
- The monomorphizer's body lowerer inserts the lambda's parameters into the context it was given and removes them again after the body
  (lowering an expression never leaves a name in the context it is handed: nested handlers and lambdas work in their own scope);
  its type query (`Monomorphizer::expression_type`, `&FunctionContext`) pushes them on `FunctionContext::lambda_params`, which
  `FunctionContext::local_type` reads before `locals`.
- The resource escape analysis (`resource_escape.rs`) built a `HashSet` of every visible name per lambda (O(locals) each);
  `lambda_captured_names` now takes a `NameSet` and the analysis answers from its own tables.

The Cause note named three arms; the profile of the fixed build showed four more per-lambda O(locals) costs of the same class (the resolver's
Lambda arm, the monomorphizer's `expression_type` Lambda arm, `lambda_captured_names`' map built from a set, the escape analysis's visible-name set), fixed here.

Measured (`mfb build -vv`, ms, `main` holding N lambdas), before the fix at N = 500 / 1,000: `monomorphize` 55 / 215, `lower to IR` 82 / 317, `shape` 60 / 229 (x3.8 to x3.9
per doubling; x15.2 for the 4x step 500 -> 2,000 in the test). After, N = 500 / 1,000 / 2,000 / 4,000: `monomorphize` 4.1 / 6.0 / 12.5 / 26.8, `lower to IR` 5.3 / 8.2 / 16.8 / 39.7,
`shape` 2.4 / 2.9 / 5.3 / 10.6, `resolve_project` 8.7 / 11.9 / 26.8 / 54.7: about x2.1 per doubling. (The original report: `shape` 352 / 1,365 / 4,862 ms at 1,000 / 2,000 / 4,000.)

**Not in this fix.** The Goal also names `emit ops` (x3.7 per doubling, 3.3 s at N = 2,000, 13.4 s at 4,000). Its cause is not in the front end: a `sample` of the
N = 2,000 build puts its largest single self time (1,110 samples, next 262) in `CodeBuilder::emit_error_return_through_pad` (`codegen/engine/control/builder_exits.rs`), the function
bug-2131 names for the same growth in a function's owned locals (each lambda is an owned closure local with its own error exit). It is that bug's cause and
that bug's fix, so it is not fixed here. `verify rules` grows about x2.3 to x2.7 per doubling on this probe (70 / 136 / 322 / 865 ms for the whole verify phase).

Byte-identity: the host executable and the `--ir --ncode` dumps for macos-aarch64, linux-x86_64 and windows-x86_64, and the build's stdout/stderr (diagnostics), are
identical against the pre-change compiler for 161 fixtures (`/tmp` sweep: every fixture mentioning `LAMBDA`, `tests/syntax/{monomorph,functions,scope}`,
`tests/rt-behavior/{functions,scope,generics}`, `tests/acceptance`, `examples/{canvas-demo,audio}`). One mistake of this fix was caught by that comparison:
the monomorphizer's `Identifier` arm read `context.locals` directly, so a lambda parameter vanished from the type query and `generic-hof-lambda-body-error-invalid` lost one
diagnostic; it reads `local_type` now.

Existing goldens expected to move: none.
