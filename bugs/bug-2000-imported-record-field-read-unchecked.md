# bug-2000: a field read off an imported `.mfp` record is never checked: no `TYPE_UNKNOWN_FIELD`, only a cascade

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (diagnostic missing)

Status: Open
Regression Test: (proposed) flip `codegen::builtins::tests::imported_types::an_imported_records_fields_are_checked`
to expect `TYPE_UNKNOWN_FIELD` for the imported record, as the source-declared one gets

Found by bs43-agent-a while working bug-937 (bug-staging-43).

## Failing Reproduction

`src/codegen/builtins/tests/imported_types.rs` `an_imported_records_fields_are_checked`: a package table declares
`shapes.Point` with fields `x`, `y`; `RETURN p.z` reports only `TYPE_UNKNOWN_VALUE` ("RETURN value does not have a
known type"), naming no field, where a source-declared `TYPE Point` reports `TYPE_UNKNOWN_FIELD`. The test documents
the gap as measured. With bug-937's cascade gate the read is reported by nothing at all (the test fails, "the checker
accepted it"), and `toString(p.z)` is reported only as the builtin's `(Unknown)` argument mismatch.

## Cause

`TypeEnv::record_fields` (`src/ir/verify/env.rs`) reads `self.records` (plus `builtin_type_fields`); the imported-type
loop in `collect_diagnostics_with` (`src/ir/verify/mod.rs`, `ImportedTypeKind::Record`) seeds `record_decls` and
`field_types` but not `records`, so `check_member_access` finds no field set and leaves the read unchecked.

## Correct behavior

An imported record's complete field set is known (the `.mfp` table carries it): a read of an absent field is
`TYPE_UNKNOWN_FIELD` at the read, as for a source record. Blocks bug-937 (a clean `Unknown` reaching a builtin).
