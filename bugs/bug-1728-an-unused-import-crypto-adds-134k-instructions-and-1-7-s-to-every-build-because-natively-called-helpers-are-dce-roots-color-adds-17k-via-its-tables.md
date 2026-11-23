# bug-1728: an unused `IMPORT crypto` adds 134,338 machine instructions and 1.65 s to a hello-world build because every `always_natively_called` crypto helper is a call-graph DCE root; an unused `IMPORT color` adds 17,508 (its `nameTable`/`srgbTable` global initialisers)

> **Cause (coordinator, phase 49).** `callgraph.rs:roots` includes `natively_called_helpers()` unconditionally, so every `always_natively_called` crypto helper (30, each the entry of a large MFBASIC implementation) and the `color`/`astrings` global initialisers' tables survive DCE in a program that never uses them. Fix: include a natively-called helper as a root only when the module actually emits a lowering that branches to its symbol (derive the condition from the lowering's own use, the way the gated data objects do), keeping the by-symbol link contract; goldens of programs that import but never use these packages WILL move: list them and prove each move by differential revert.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Other (compile-time performance and executable size)

Status: Open
Regression Test: (proposed) tests/codegen/unused_import_is_free.rs — build `IMPORT io` + `IMPORT crypto` (and separately `IMPORT color`) with a `main` that only calls `io::print`; assert the `machine instructions` counter is within a small constant of the `IMPORT io`-only build (34 today), not 134,372 / 17,542

Found by: bug hunt 2026-11-11 (d6)

Call-graph DCE (`optimizer::opt1::callgraph`) removes every function no root reaches, and
for most packages that works: an unused `IMPORT compress`, `datetime`, `encoding`, `fs`,
`json`, `regex`, `strings`, … leaves the 34-instruction hello world at 34–137
instructions. Two packages do not:

- `IMPORT crypto` keeps 219 functions / 134,372 instructions (`#crypto_gfD`, `gfX`,
  `pack25519`, `keccakRound`, `chachaState`, `sha256Iv`, …) — the whole hash / AEAD /
  Ed25519 / X25519 implementation — because the roots include "every natively-called
  builtin helper" (`natively_called_helpers()`), and `crypto` declares 30
  `always_natively_called` helpers (`rg always_natively_called src/codegen/builtins` →
  30, all under `crypto/`). Those are roots whether or not the program makes a single
  `crypto::` call, and they reach the rest.
- `IMPORT color` keeps `#color_nameTable` (12,029 instructions — a `MapLiteral` of
  every named colour) and `#color_srgbTable` (5,415), because a package global's
  initialiser is a root ("every function any global's initializer value mentions") and
  the two tables are globals initialised by a call. `IMPORT astrings` carries the same
  17,542 by importing `color`.

A hello world that happens to import `crypto` (every program using `crypto::uuid` or a
hash for one call pays this too, but here it is paid for *nothing*) takes 1.67 s and
103 MB instead of 0.03 s and 24 MB, and its executable carries ~0.5 MB of unused code.

**The single correct behavior a fix produces:** an import the program never calls adds
no code: a natively-called helper is a root only when something in the module (a
builtin lowering branch the program actually emits) names it — the registry can record
which builtins' lowerings jump to which helper, and the root set is the union over the
builtins the module calls; a package global whose initialiser is pure and whose global
no surviving function reads is dropped with its initialiser (or deferred to first use).

References:

- `src/optimizer/opt1/callgraph.rs` module doc — roots: "every natively-called builtin
  helper … a `crypto` lowering branches to its bare `_mfb_ifn_crypto_…` symbol, not
  through a NIR call"; "every other package's unused helpers still go" (the stated
  intent).
- `src/codegen/registry/lookup.rs:natively_called_helpers` and
  `src/codegen/registry/descriptors.rs:RegistryHelper::always_natively_called`.
- `src/optimizer/opt1/plans/globals.rs:reachable_from` — initialiser mentions as roots.
- bugs/completed/bug-557-….md (crypto helpers must link when a *package* calls them —
  the reason the roots were widened; this bug keeps that working for programs that DO
  call them).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64, loaded host.
Program: `IMPORT io`, `IMPORT <pkg>`, `FUNC main() AS Nothing : io::print("ok") : END FUNC`.
`/usr/bin/time -l mfb build -vv .`, one package at a time:

| unused import | `user` | max RSS | machine instructions | NIR functions |
| --- | --- | --- | --- | --- |
| (none) | 0.03 s | 24 MB | 34 | 1 |
| crypto | 1.67 s | 103 MB | 134,372 | 310 before DCE, 219 lowered |
| color | 0.16 s | 47 MB | 17,542 | 4 lowered (`#color_nameTable` 12,029, `#color_srgbTable` 5,415, `#mfb_init_globals_p` 64, `main` 34) |
| astrings | 0.22 s | 47 MB | 17,542 | (via `color`) |
| regex | 0.25 s | 47 MB | 137 | |
| http | 0.25 s | 42 MB | 55 | |
| json | 0.15 s | 33 MB | 39 | |
| audio, big, bits, collections, compress, csv, datetime, encoding, errorCode, fs, math, money, net, os, process, strings, tcp, term, thread, tls, udp, vector | 0.02–0.13 s | 20–39 MB | 34 | |

All 28 non-app packages at once: 2.96 s, 168 MB, 151,964 instructions — i.e. crypto +
color + 90.

- Observed: `IMPORT crypto` alone → 134,338 extra instructions, +1.64 s, +79 MB;
  `IMPORT color` → +17,508.
- Expected: ≈ 0 extra instructions, like the 22 packages that are free.

## Root Cause

`callgraph.rs:roots` includes `natively_called_helpers()` unconditionally — every
`always_natively_called` helper of every package in the registry that the module carries.
`crypto` is the only package that declares them (30), and each is the entry of a large
MFBASIC-bodied implementation (`#crypto_*`), so the whole package survives. The doc
comment's rationale ("a `crypto` lowering branches to its bare symbol, not through a NIR
call") is right for a program that EMITS such a lowering; the root set does not check
whether one is emitted.

`color`: `#color_nameTable` / `#color_srgbTable` are reached from the globals'
initialiser values (`reachable_from(module, roots, seeds)` where `seeds` are the globals'
values), and the global-initializer function is "never removed" — so a pure table
initialiser survives even when no surviving function reads the global.

## Goal

- The three probes (`crypto`, `color`, `astrings`) build to ≤ ~100 instructions and in
  ≈ hello-world time.
- A program that calls `crypto::hash(…)` still links (bug-557's test) and one that reads
  `color::named("red")` still gets the table.

### Non-goals (must NOT change)

- The by-symbol link contract: any helper a lowering actually emits a branch to must
  survive (a missed root fails the build with "internal relocation target … is not
  defined", per the module doc — that gate stays).
- Global initialiser ORDER and side effects for impure initialisers.

## Blast Radius

- `callgraph.rs:roots` / `lookup.rs:natively_called_helpers` — fixed: root only the
  natively-called helpers whose *owning builtin* the module calls (the registry knows
  which member's lowering branches to which helper; record that on the descriptor).
- `plans/globals.rs:reachable_from` + the global-initializer root — fixed: drop a global
  (and its initialiser mention) when no surviving function reads it and the initialiser
  is a pure call/literal (`#color_nameTable` is a `MapLiteral` return).
- `canvas` whole-package roots — separate design decision, bug-1729.

## Fix Design

Two-step reachability: (1) walk from entry + impure initialisers + the natively-called
helpers of builtins the module *calls* (collect `rtcall:`/builtin call names during the
NIR walk; a `NirValue::Call` to a `crypto::` member whose lowering is marked as
branching to helper H adds H); (2) prune globals unread by survivors whose initialiser is
pure, then repeat (1) once. Rejected: making `crypto` helpers ordinary NIR calls (ABI
change); keeping the conservative roots (this bug).

## Phases

### Phase 1 — failing test + audit

- [ ] `tests/codegen/unused_import_is_free.rs` (fails today).
- [ ] List each `always_natively_called` helper and the builtin member(s) whose lowering
      names it (grep the `crypto` lowering files for the symbol).

Commit: —

### Phase 2 — the fix

- [ ] Descriptor field linking helper → owning members; root set derived from calls made.
- [ ] Pure-global pruning in `callgraph::eliminate`.

Commit: —

### Phase 3 — validation

- [ ] bug-557's link test; `tests/rt-behavior/crypto`, `color`, `astrings`;
      `scripts/artifact-gate.sh <mfb> all`.

Commit: —

## Validation Plan

- Regression test: the instruction-count test.
- Runtime proof: hello world with `IMPORT crypto` builds in ≈ 0.05 s; a program calling
  `crypto::hash` still runs correctly.
- Doc sync: `src/optimizer/opt1/callgraph.rs` module doc (roots list);
  `planning/optimizations.md` row.
- Landing gate: landing tier + crypto/color runtime fixtures + artifact gate.

## Open Decisions

- Prune unread pure globals (general) vs. special-case the two colour tables — general
  is right; the colour tables are just the visible instance.

## Summary

The roots are conservative beyond their own rationale; the fix ties each root to the
code that needs it. Risk concentrates in the helper → member map being complete, which the
link-time relocation check turns into a build failure rather than a silent miscompile.
