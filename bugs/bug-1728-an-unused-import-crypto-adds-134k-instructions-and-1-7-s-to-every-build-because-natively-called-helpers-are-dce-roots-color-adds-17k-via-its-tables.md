# bug-1728: an unused `IMPORT crypto` adds 134,338 machine instructions and 1.65 s to a hello-world build because every `always_natively_called` crypto helper is a call-graph DCE root; an unused `IMPORT color` adds 17,508 (its `nameTable`/`srgbTable` global initialisers)

> **Cause (coordinator, phase 49).** `callgraph.rs:roots` includes `natively_called_helpers()` unconditionally, so every `always_natively_called` crypto helper (30, each the entry of a large MFBASIC implementation) and the `color`/`astrings` global initialisers' tables survive DCE in a program that never uses them. Fix: include a natively-called helper as a root only when the module actually emits a lowering that branches to its symbol (derive the condition from the lowering's own use, the way the gated data objects do), keeping the by-symbol link contract; goldens of programs that import but never use these packages WILL move: list them and prove each move by differential revert.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Other (compile-time performance and executable size)

Status: Open — the natively-called-helper half is fixed (bug-staging-68): an unused `IMPORT crypto` drops from 131,247 to 11,649 instructions; the global-table half (crypto 11,649, color/astrings 17,508) is stopped for an owner decision, see "Fix (bug-staging-68)"
Regression Test: tests/codegen/unused_import_is_free.rs (`an_unused_crypto_import_keeps_no_natively_called_helper`, `a_crypto_call_keeps_the_natively_called_set_it_always_had`, `every_crypto_member_still_links_the_helpers_its_lowering_names`; the instruction-count form below is for the table half) — original proposal: build `IMPORT io` + `IMPORT crypto` (and separately `IMPORT color`) with a `main` that only calls `io::print`; assert the `machine instructions` counter is within a small constant of the `IMPORT io`-only build (34 today), not 134,372 / 17,542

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

## Fix (bug-staging-68): the natively-called helpers

Re-measured first, `/usr/bin/time`-free, `mfb build -vv`, macOS aarch64, `IMPORT io` + the import + `io::print("ok")`: the Cause note's numbers hold (`machine instructions` 33 / crypto 131,247 / color 17,508 at `-O1`; the default level is 1,
`-O2` 8,793 and 111,462, `-O3` 8,245 and 152,588: the L2 dead-global row does not finish the job).

`callgraph::eliminate` no longer roots `natively_called_helpers()`. `RegistryHelper::always_natively_called(name, body)` (a flag) became `RegistryHelper::called_natively_by(name, body, members)`
(the field `natively_called_by: &[&str]`, the qualified builtin members whose lowering branches to the helper: `crypto.hash` for the 18 SHA cores, `crypto.seal`/`crypto.open`, `crypto.generate`,
`crypto.sign`, `crypto.verify`), declared on the 30 helpers where the body lives; every other `RegistryHelper` literal says `natively_called_by: &[]`. `registry::natively_called_helpers_for(called)` returns the natively-called
helpers of every package some member in `called` belongs to, and `eliminate` loops reachability: roots = entry, canvas, the initializer's mentions; call targets of the survivors (bodies, parameter defaults, global
initializer values) name the members; the helpers of each package they name join the roots; repeat until none is new. A package's natively-called helpers stay a SET: the lowerings dispatch on a run-time ordinal (`hash` on
the algorithm), and the coordinator's brief for this fix requires a program that calls `crypto::hash` to stay byte-identical, which a per-helper rule cannot give (it would drop the Ed25519 cores from a hash-only program).
Measured: a hash-using hello world is the same 131,464 instructions before and after, and its NIR keeps `#crypto_ed25519Sign` and `#crypto_aes256GcmSeal`.

The unit test `by_symbol_callees_are_roots` in `optimizer/opt1/callgraph/tests.rs` asserted the OLD contract (a natively-called helper survives with no caller at all). Its protected behaviour, "a by-symbol callee survives with what it
reaches", is unchanged: `main` now calls `crypto.hash` in it. It was wrong for the bug in exactly that one input (git log -S `natively_called_helpers` in `callgraph.rs`: the unconditional root is the bug's cause) and two new tests pin the new rule.
`registry::tests::natively_called_by_names_registered_members` makes a misspelt member a failure instead of a silently unrooted helper. Spec `architecture/13_native-ir.md` and `planning/optimizations.md`'s row updated.

The by-symbol link contract stays: `every_crypto_member_still_links_the_helpers_its_lowering_names` builds each of hash/generate/sign/verify/seal/open ALONE for all five targets.

Existing goldens expected to move: none. The sweep (`mfb build -q -ast -ir -ncode -target linux-x86_64` plus diagnostics, the tree before this commit against after) over 1,904 projects of `tests/syntax`,
`tests/rt-behavior`, `tests/rt-error`, `tests/byte-identity` and the 22 `examples/*` differs in exactly six places, all `.ncode` of a program that imports `crypto` and never calls a member with a native lowering (smaller:
13.8 MB -> 4.5 MB of dump and so on): `rt-behavior/crypto/crypto-argon2id-valid`, `rt-behavior/crypto/crypto-kdf-invalid`, `rt-behavior/crypto/crypto-randomint-wide-range-rt`,
`rt-behavior/crypto/identifier-generators`, `syntax/security/bug96_audit_tls_http_crypto`, `examples/network-server`; none of them carries a native golden (their `golden/` holds `.ast`/`.ir`, which did not move), and
`byte-identity/crypto` (`crypto_codegen_cover_rt`, which calls the lowerings) is unchanged.

## STOPPED: the global-table half needs an owner decision

What remains after the fix above (`-vv`, `IMPORT crypto` only, 11,649 instructions; `IMPORT color` / `astrings` 17,508) is the package constant tables: `LET __CRYPTO_K256 = __crypto_sha256Ktable()` and 12 more, `LET __COLOR_NAMES = __color_nameTable()`,
`LET __COLOR_SRGB = __color_srgbTable()`. They are global initializers, which are roots twice over (`#mfb_init_globals_*` is a root and stores every global; every global's value is a seed), and the L2 dead-global row never runs at the
default level and refuses a `public` global. The doc's design ("prune globals unread by survivors whose initialiser is pure, then repeat (1)") is not settled enough to implement without changing what a program observes:

1. What is "pure"? `__color_nameTable` / `__color_srgbTable` are `RETURN <literal>` (pure by any definition), but the crypto tables are `encoding::hexDecode("...")` + `__crypto_beWords` or a `collections::append` loop: calls that can raise, so dropping them
   drops a startup failure the program could have had. No effect analysis for builtins exists (`dce.rs:pure_non_trapping` treats every call and every allocation as impure). Options: (a) strict literal purity (fixes color/astrings, not crypto);
   (b) a declaration on the table (a package constant that cannot fail, trusted); (c) lazy initialisation on first read (changes the initialisation-order contract in `mfb spec language modules-and-packages`).
2. The coordinator's brief requires a program that calls `color::named` to be byte-identical, but pruning an unread SIBLING table (`__COLOR_SRGB`) changes it (`color::named` keeps `#color_srgbTable` today and would lose it). Either that requirement
   is relaxed for the table rule, or the rule must be package-level (drop a package's tables only when none of its functions survives), which needs a package identity on a global that the NIR does not carry (only a name prefix).

Not implemented, so the Goal's `crypto`/`color`/`astrings` <= ~100 instructions is NOT met and the doc stays open for those two rows.
