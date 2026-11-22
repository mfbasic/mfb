# bug-1808: registry version ordering is not semantic-version precedence — `2.0.0-beta.2` outranks `2.0.0-beta.10`, a floating dependency on stable `1.0.0` resolves onto a pre-release, and `3.1`/`3.1.0` tie so one of them is never selectable

> **Cause (coordinator, phase 42).** `src/cli/resolve/mod.rs:compare_versions` orders registry versions as dotted text/number segments, not semver precedence: a pre-release tag compares as text (`beta.2 > beta.10`), a floating dependency ranks pre-releases with stables, and `3.1`/`3.1.0` tie. Fix: implement semver precedence once in that comparator (numeric identifiers numerically, pre-release below its release, dot-separated pre-release identifiers pairwise, build metadata ignored) and make floating resolution skip pre-releases unless the floor is one. 1807 uses this comparator: do 1808 first.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness

Status: Fixed (bug-staging-61, agent A)
Regression Test: `src/cli/resolve/tests/mod.rs` — `compare_versions_follows_semver_precedence`, `is_prerelease_reads_the_tag_not_build_metadata`, `floating_resolution_skips_prereleases_unless_the_floor_is_one`; `src/cli/pkg/tests/mod.rs` — `select_update_version_skips_prereleases_unless_declared_is_one`

Found by: bug hunt 2026-11-11 (h6)

Registry versions are free-form strings (`mfb_wire::validation::validate_version` allows
ASCII letters, digits, `.`, `-`, `+`, `_`), and the compiler itself treats a `-` as "a
semantic-version pre-release tag" (`mfb spec package container-format`, flags bit 3). The
one comparator every selection uses, `src/cli/resolve/mod.rs:compare_versions`, gets
semantic-version precedence wrong in three measured ways:

1. **Pre-release identifiers compare as one string.** `beta.2` vs `beta.10` is a byte
   compare, so `2.0.0-beta.2` > `2.0.0-beta.10` (SemVer 2.0.0 §11.4: numeric identifiers
   compare numerically). A floating dependency resolves to the *older* beta.
2. **Floating resolution selects pre-releases.** With `1.0.0` stable and only
   `2.0.0-beta.*` above it, `pkg add alice#ver@1.0.0 --no-pin` installs
   `2.0.0-beta.2`. Under `pin: false` the declared version is an ABI floor, and every
   superset release is a candidate — pre-releases included — so a project that asked for
   a stable line silently moves onto a beta as soon as one is published (ABI superset is
   the only gate).
3. **Distinct versions compare equal.** Missing components are padded with zero, so `3.1`
   and `3.1.0` are the same version to the comparator while the registry stores them as
   two releases with different content. The resolver's stable sort keeps index order, so
   `3.1` (published second) can never be selected by floating resolution. `+build`
   metadata is not split off at all: `1.0.0+b` parses its last component as `0+b`, a
   "malformed" component that ranks below every number (read from the code, not run).

**Correct behavior:** one comparator with SemVer 2.0.0 precedence for pre-releases
(dot-separated identifiers, numeric ones numerically, numeric < alphanumeric, shorter set
lower when equal), build metadata either rejected at publish or ignored for precedence
with a deterministic tie-break, versions that compare equal but are distinct either
refused at publish or totally ordered; and floating resolution that does not move a
dependency onto a pre-release unless its floor is itself one (or the owner decides
otherwise and the spec says so).

References:

- `mfb spec package container-format` (flags): "the package `version` string contains a
  `-` (a semantic-version pre-release tag)".
- `mfb spec tooling lockfile`: "The resolver picks, for every dependency, the highest
  install-eligible version".
- `mfb spec tooling cli-reference`, "Version selection and the ABI advisory" (stage 2,
  strictly greater).
- bug-30 (completed): made malformed numeric components total-ordered; left pre-release
  ordering as is.

## Failing Reproduction

mfb and mfb-repo at HEAD f9945411b3, loopback registry (`MFB_REPO_URL=http://127.0.0.1:47731`,
`MFB_HOME=/tmp/bughunt/registry/home`). `mfb init-pkg ver`, then publish, one second
apart, `1.0.0`, `2.0.0-beta.10`, `2.0.0-beta.2` with `mfb repo publish alice .`:

```
mfb init app3 && cd app3
mfb pkg add 'alice#ver@1.0.0' --no-pin
grep selected mfb.lock
```

- Observed:

  ```
  Resolution:
    + ver 2.0.0-beta.2 (available)
  Installed ver 2.0.0-beta.2 (available)
  Added package ver 1.0.0 from alice#ver to ./project.json (floating, floor 1.0.0)
        "selected": "2.0.0-beta.2",
  ```

- Expected: `ver 1.0.0` (stable floor, no pre-release taken); if pre-releases are taken,
  `2.0.0-beta.10`, which SemVer ranks above `2.0.0-beta.2`.

Equal-version case (same registry, later): publish `alice#ver` `3.1.0` and then `3.1`, and
run `mfb pkg update` in a project that floats on `alice#ver` from `3.0.0`:

```
  ~ ver 3.0.0 -> 3.1.0 (available)
Installed ver 3.1.0 (available)
```

`3.1` is newer by publish time and distinct content
(`5bdbf5e4…` vs `c8002ee3…`), yet no floating update can ever select it.

## Root Cause

`src/cli/resolve/mod.rs:compare_versions`:

```rust
let (release, pre) = match version.split_once('-') { … };     // '+' never split
let left = a_nums.get(index).copied().unwrap_or("0");          // 3.1 == 3.1.0
…
(Some(left), Some(right)) => left.cmp(right),                  // "beta.2" > "beta.10"
```

`src/cli/resolve/mod.rs:select_node` filters candidates by state and ABI superset and
sorts with `compare_versions` (stable sort, so ties keep index order); nothing excludes
pre-releases. `src/cli/pkg/update.rs:select_update_version` uses the same comparator.

## Goal

- `compare_versions` implements SemVer 2.0.0 §11 for pre-releases; `3.1` vs `3.1.0` and
  build metadata have one documented rule.
- Floating resolution and `pkg update <ident>` skip pre-release candidates unless the
  floor is a pre-release (recommended rule, see Open Decisions).

### Non-goals (must NOT change)

- Numeric release ordering (`1.10.0 > 1.9.0`) and bug-30's malformed-component total order.
- Exact `@version` pins, which take any version as given.

## Blast Radius

- `src/cli/resolve/mod.rs:compare_versions` — fixed by this bug; callers `select_node`,
  `src/cli/pkg/update.rs:select_update_version`, and bug-1807's fix.
- `mfb_wire::validation::validate_version` / publish validation — where equal-but-distinct
  versions would be refused if that is the chosen rule.

## Open Decisions

- Pre-releases in floating resolution — recommended: excluded unless the floor is a
  pre-release of the same release (npm/cargo practice) vs. included (today).
- `3.1` vs `3.1.0` — recommended: refuse at publish a version equal under precedence to an
  existing one; alternative: tie-break by the version string.

## Summary

The comparator is small; the risk is in choosing the pre-release selection rule and in
writing it into `cli-reference` and the lockfile spec, which today never say how versions
are ordered.

## Fix (bug-staging-61, agent A)

`compare_versions` (`src/cli/resolve/mod.rs`) now implements SemVer 2.0.0 precedence once:
`+build` is dropped before anything else, release components compare numerically
(bug-30's malformed-component order unchanged), a pre-release ranks below its release,
and pre-release tags compare identifier by identifier through `compare_prerelease_tags`
(all-digit identifiers numerically by length-then-digits so no integer width applies,
numeric below alphanumeric, shorter tag lower). Precedence ties (`3.1`/`3.1.0`,
`1.0.0+a`/`1.0.0+b`) are broken by the version string: the order is total, no distinct
release is unselectable (the Open Decision's "tie-break by the version string"
alternative; refusing at publish would be a registry contract change and would not fix
versions already published).

`is_prerelease` is the one predicate. `select_node` filters pre-release candidates out
unless the project's declared floor (`Node.requested`) is itself a pre-release;
`select_update_version` does the same against the declared version. Exact pins are
untouched.

Existing test line edited, with the four answers: `version_comparison_orders_releases_and_prereleases`
asserted `compare_versions("1.2", "1.2.0") == Equal` ("Missing trailing components are
implicit zeroes"). (1) written with the original comparator (carried through the plan-176
code motion); (2) it protects zero-padding of missing components; (3) nothing else
depends on `Equal` for distinct strings (grep of `compare_versions` in src/ and tests/:
`select_node`, `select_update_version`, `select_index_version`); (4) the bug's repro:
`3.1` published second is never selectable because the stable sort ties it with `3.1.0`,
and the lockfile spec says the resolver picks the highest version of distinct content.
Only that one assertion moved (to `Less` / `Greater`, the precedence tie broken by the
string); padding itself is still how precedence is computed (`1.2.1 > 1.2`).

Goldens expected to move: none (no fixture resolves against a registry with pre-releases;
unit tests only).

Spec: `mfb spec tooling lockfile` gains "Version ordering"; `mfb spec tooling cli-reference`
stage 2 of the update advisory.
