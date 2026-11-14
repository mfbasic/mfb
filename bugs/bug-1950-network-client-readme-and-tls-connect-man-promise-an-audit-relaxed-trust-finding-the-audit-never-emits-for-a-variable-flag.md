# bug-1950: `examples/network-client` README and `mfb man tls connect` promise `AUDIT-TLS-RELAXED-TRUST` for "every call that passes" `allowSelfSigned`, but `mfb audit` reports nothing for the example (the flag is a variable)

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Spec/man drift (documentation promises a security finding that the tool, by design, does not produce)

Status: Open
Regression Test: (proposed) tests/cli/audit_examples.rs — `mfb audit examples/network-client` output is asserted against the README's claim once the two agree (either a finding appears, or the README/man stop claiming one)

Found by: bug hunt 2026-11-11 (d8)

Three documents say the audit flags any `tls::connect` that passes `allowSelfSigned`:

- `mfb man tls connect`: "It defaults to FALSE, it must be written at the call site, and
  **mfb audit reports every call that passes it** as AUDIT-TLS-RELAXED-TRUST."
- `examples/network-client/README.md` / `src/main.mfb` header: "`mfb audit` reports its
  use as AUDIT-TLS-RELAXED-TRUST."
- `./mfb spec tooling audit-format` row: "a `tls::connect` call passes `allowSelfSigned
  := TRUE`".

The audit implements the third, literally: `src/audit/collect/source.rs:relaxes_certificate_trust`
reports only a **named** argument whose value is the literal `TRUE`
(`matches!(value, Expression::Boolean(true))`); the unit test
`relaxed_trust_is_reported_only_when_the_flag_is_literally_true` and open bug-918 (which
extends it to a positional literal `TRUE`) both record "non-literal values stay
unreported" as the design. `examples/network-client` passes a Boolean **variable**
(`tls::connect(host, port, connectTimeoutMs(), serverName, allowSelfSigned)`, set from
`--allow-self-signed`), so `mfb audit examples/network-client` prints `warnings: 0` and no
`AUDIT-TLS-RELAXED-TRUST` line — the opposite of what its own README tells the reader to
expect, and of what the man page promises for "every call".

This is distinct from bug-918 (positional literal `TRUE`, a detector gap the audit agrees
is a bug): here the detector is behaving as designed and the prose over-promises. The
contract should be made consistent one way or the other; this doc recommends keeping the
audit's literal-only rule (a runtime-chosen flag cannot be judged statically) and
correcting the prose, plus — optionally — a weaker `info` finding when the argument bound
to `allowSelfSigned` is not a literal, so a reviewer at least sees that the trust level is
decided at run time.

**Correct behavior:** the man page says what the audit does ("a call that passes a
literal `TRUE`"); the network-client README either shows the finding the audit actually
emits for its code or stops claiming one; optionally the audit emits an `info` for a
non-literal `allowSelfSigned`.

References:

- `mfb man tls connect` (descriptor prose in `src/codegen/builtins/tls/func_connect.rs`
  line ~42): "mfb audit reports every call that passes it as AUDIT-TLS-RELAXED-TRUST".
- `./mfb spec tooling audit-format` `AUDIT-TLS-RELAXED-TRUST` row (literal `:= TRUE`).
- `src/audit/collect/source.rs:relaxes_certificate_trust`;
  `src/audit/collect/source/tests/mod.rs:relaxed_trust_is_reported_only_when_the_flag_is_literally_true`.
- bugs/bug-918-audit-tls-relaxed-trust-missed-when-positional.md ("Non-literal values stay
  unreported, as the comment documents").
- examples/network-client/README.md (`--allow-self-signed` bullet) and
  examples/network-client/src/main.mfb lines 25–37, 160.

## Failing Reproduction

mfb at HEAD 57f6705b0e (`/tmp/bughunt-target/release/mfb`), macOS aarch64:

```
rsync -a --exclude build examples/network-client/ /tmp/bughunt/examples/src_copy/network-client/
mfb audit /tmp/bughunt/examples/src_copy/network-client 2>&1 | grep -i 'RELAX\|warnings:'
```

- Observed:
  ```
    warnings: 0
  ```
  (no `AUDIT-TLS-RELAXED-TRUST` line anywhere in the report; the call is listed only as
  `tls.connect at src/main.mfb:160` under the network capability.)
- Expected (per the README and man): a `warning AUDIT-TLS-RELAXED-TRUST` line for
  `src/main.mfb:160` — or, if the literal-only design stands, prose that does not promise
  one.

Contrast (measured): the same call with the named literal, `tls::connect("127.0.0.1",
7199, 2000, "localhost", allowSelfSigned := TRUE)` (`/tmp/bughunt/examples/tlsnamed`),
reports `warnings: 1` and `warning AUDIT-TLS-RELAXED-TRUST `tls.connect` passes
`allowSelfSigned := TRUE`: ...`. The positional literal (`/tmp/bughunt/examples/tlsref`)
reports nothing — that is bug-918.

## Root Cause

Prose written from the intent ("every call that passes it") rather than from the
detector, which can only see a literal. `relaxes_certificate_trust` has no arm for an
`Expression::Identifier`/non-literal bound to `allowSelfSigned`.

## Goal

- `mfb man tls connect`, the network-client README and the audit agree.

### Non-goals (must NOT change)

- Do not make the audit report a `FALSE` literal or an omitted argument (bug-477's
  negative half).
- Do not change `tls::connect` semantics.

## Blast Radius

- `src/codegen/builtins/tls/func_connect.rs` descriptor prose — fixed by this bug.
- examples/network-client/README.md and src/main.mfb header comment — fixed by this bug.
- `./mfb spec tooling audit-format` row — already literal-only; unchanged unless the
  optional `info` finding is added (then a new row).
- bug-918 — independent; land either first.

## Fix Design

Reword the man sentence to "mfb audit reports every call that passes a literal TRUE for
it"; reword the README to say the example's flag is runtime-chosen so the audit shows the
call under the network capability but not as a relaxed-trust warning (or hard-code the
flag in a second documented call site that the audit does flag). Optional: add
`AUDIT-TLS-RELAXED-TRUST-DYNAMIC` (info) for a non-literal argument bound to
`allowSelfSigned`, with a spec row and a unit test.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add a cli test that audits `examples/network-client` and asserts the README's
      claim; confirm it fails.

Acceptance: red for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Correct the man prose and the README (and optionally add the info finding).

Acceptance: test green; `mfb man tls connect` renders the corrected sentence.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Man render check; landing tier.

Acceptance: green.
Commit: —

## Validation Plan

- Regression test(s): the cli test above.
- Runtime proof: `mfb audit examples/network-client` output matches the README.
- Doc sync: man prose + README (+ spec row if the info finding is added).
- Landing gate: `cargo test --test cli_*`; man-content checks.
- Full tier: scheduled background run.

## Summary

A documentation promise the audit was deliberately built not to keep. Fix the words (and
optionally add a weaker dynamic-flag finding); the detector's literal rule is untouched.
