# bug-1706: an unsigned `.mfp` satisfies a dependency whose `project.json` pins an `identKey` — stripping the signature bypasses the trust anchor (`uses <name> - [Unsigned]`, build succeeds)

Last updated: 2026-11-11
Effort: small (<1h)
Severity: HIGH
Class: Security

Status: Open
Regression Test: (proposed) `src/cli/build/tests/signing.rs` — `classify_installed_package_refuses_unsigned_when_an_ident_key_is_pinned`, plus a CLI case in `tests/cli/` that builds an importer whose `packages[]` entry carries `identKey` while `packages/<name>.mfp` is unsigned and asserts exit 1 with a 6-605 refusal

Found by: bug hunt 2026-11-11 (b6)

`mfb pkg add` of a signed package pins its `identKey` into the dependency entry
("Trust-on-first-use (plan-23 §3.5): adding a SIGNED package pins its identKey in the
dependency entry. From then on the pin — never the file-embedded key — is the trust anchor
every build verifies against", `src/cli/pkg/add.rs:add_package_from_file`). The build gate
enforces that pin only when the installed file is *signed*. If the installed
`packages/<name>.mfp` is replaced by an **unsigned** container (signatureType 0, empty trust
chain) the classifier returns `Unsigned` before it ever looks at the pin, and the build,
`mfb pkg verify` and `mfb pkg validate` all accept it. A signed replacement made with any
other key is refused (`PACKAGE_IDENT_KEY_UNTRUSTED`), so the pin defends against exactly the
attack that does not need it and is skipped by the trivial one: strip the signature.

For a `file://` dependency nothing else stands in the way (local sources may be unsigned).
For a registry dependency the only remaining barrier is the global `--unsigned` flag — a
user who passes it for one genuinely unsigned remote dependency silently drops the pin of
every signed one.

**The single correct behavior a fix produces:** a dependency entry that carries a non-empty
`identKey` is satisfied only by a signed package whose chain verifies to that key; an
unsigned installed file for such an entry classifies `Tampered` (a 6-605 refusal, e.g.
`PACKAGE_IDENT_KEY_UNTRUSTED` "the project pins an identKey but the installed package is
unsigned"), regardless of source or `--unsigned`. `mfb pkg verify` and `mfb pkg validate
<name>` report the same failure.

References:

- `mfb spec package verifier-rules` — "Build-time trust verification": "The anchors are the
  identKey pinned in the importing project's project.json (never the file-embedded key)".
- `mfb spec package container-format` — "Signature types": `signatureType = 0` means
  unsigned; unsigned is allowed for local sources — the spec never says an unsigned file may
  stand in for a pinned signed dependency.
- `src/cli/pkg/add.rs:add_package_from_file` — the TOFU comment quoted above.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64),
`MFB_HOME=/tmp/bughunt/mfpfuzz/home`. `geo.mfp` is an ordinary unsigned package (`mfb build`
of a `kind: package` project); `app1` is an `mfb init` project that `mfb pkg add
file:///tmp/bughunt/mfpfuzz/pkgA/geo.mfp`'d it and calls `geo::add`.

Make the dependency entry look like a signed TOFU pin (what `pkg add` writes for a signed
package): set `packages[0].identKey` to a real Ed25519 public key in metadata form.

```
$ grep -n identKey project.json
33:      "identKey": "ed25519:VKN9Z_lJyYPYUd3X5-SSm7ccFikEODSXy8yA_qvHHP4"
$ mfb build -q . ; echo "exit=$?"
uses geo - [Unsigned]
Wrote executable to ./build/app1.out
exit=0
$ mfb pkg verify ; echo "verify exit=$?"
geo @ 1.2.3 : OK (1.2.3) [Unsigned]
verify exit=0
$ mfb pkg validate geo ; echo "validate exit=$?"
Package validation report for ./packages/geo.mfp:
  container: OK (v1.0)
  ...
  signature type: unsigned
  payload hash: OK
  trust chain: <none> (unsigned package)
  result: valid
validate exit=0
```

Registry-source variant (same pin, `"source": "alice#geo"`):

```
$ mfb build -q .
uses geo - [Unsigned]
error[6-605-0007 PACKAGE_UNSIGNED_REMOTE]: unsigned package from a non-local source requires --unsigned
$ mfb build -q --unsigned . ; echo exit=$?
uses geo - [Unsigned]
Wrote executable to ./build/app1.out
exit=0
```

- Observed: the pinned `identKey` is ignored; the build succeeds and `pkg verify` says OK.
- Expected: `Tampered` refusal, build exit 1, because the pinned anchor cannot be reached
  from an unsigned file.

Contrast (works today): the same project with `packages/geo.mfp` replaced by a container
signed (signatureType 1, full chain) under a *different* identKey:

```
uses geo - [Tampered]
error[6-605-0003 PACKAGE_IDENT_KEY_UNTRUSTED]: package identKey does not match the pinned trust anchor
               package `geo` failed verification (the package identKey does not match the identKey pinned in project.json); refusing to build
exit=1
```

## Root Cause

`src/cli/build/packages.rs:classify_installed_package` returns
`PackageClassification::ok(PackageVerification::Unsigned)` as soon as
`package.signature_type == 0`, *before* the `trust_anchor` (the pinned `identKey`) is
consulted; `verify_and_report_packages` then only applies the `source_is_local` /
`--unsigned` policy to `Unsigned`. `src/cli/pkg/verify.rs:validate_package_file` has the same
shape: the `ident pin` check lives inside the `signature_type != 0` branch, so an unsigned
file prints `trust chain: <none>` and `result: valid` even when `project_pinned_ident_key`
returns a pin. `mfb pkg verify` reuses the classifier.

## Goal

- With a non-empty pinned `identKey`, an unsigned installed file is `Tampered` in the build
  gate, `pkg verify` and `pkg validate`, for every source kind and with or without
  `--unsigned`.

### Non-goals (must NOT change)

- An entry with no / empty `identKey` and an unsigned local file stays `Unsigned` and builds.
- The signed-chain order and its diagnostics.

## Blast Radius

- `src/cli/build/packages.rs:classify_installed_package` — fixed by this bug (build gate and
  `pkg verify`).
- `src/cli/pkg/verify.rs:validate_package_file` — same hazard (pin check only in the signed
  branch) — fixed by this bug.
- `src/cli/pkg/verify.rs` (`mfb pkg verify`, line ~207) calls the same classifier — fixed by
  the classifier fix.
- `src/cli/mod.rs:install_verified_package` — also calls the classifier but requires
  `Verified`, so an unsigned registry blob is already refused there — unaffected.

## Fix Design

Check the anchor first: if `trust_anchor` is `Some(non-empty)` and the file is unsigned,
return `Tampered("PACKAGE_IDENT_KEY_UNTRUSTED", "the project pins an identKey for this
package but the installed package is unsigned")`. Mirror it in `validate_package_file`.

## Validation Plan

- Regression test(s): the unit test above plus the CLI case.
- Runtime proof: the reproduction above exits 1 with the refusal.
- Doc sync: `mfb spec package verifier-rules` "Build-time trust verification" — state that a
  pinned entry requires a signed package.
