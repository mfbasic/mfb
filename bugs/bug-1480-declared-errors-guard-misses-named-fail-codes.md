# bug-1480: the `Body::Mfb` declared-errors guard does not see `FAIL error(errorCode::<Name>, …)`

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Test tooling (guard blind spot)

Status: Open
Regression Test: — (proposed: a unit test of `source_scan::fail_codes` on `FAIL error(errorCode::ErrInvalidFormat, "x")`
that must yield the code of `ErrInvalidFormat`)

Found while fixing bug-1308 (bug-staging-42, agent A). Not fixed: filed for a later phase.

`every_body_mfb_member_declares_exactly_the_errors_its_source_can_raise`
(`src/codegen/builtins/tests/mfb_body_declared_errors/mod.rs`) derives what a `Body::Mfb` member can raise by
scanning its source text. `source_scan::fail_codes` (`src/codegen/builtins/tests/mfb_body_declared_errors/source_scan.rs`)
only collects `FAIL error(<digits>` — a literal code. A `FAIL error(errorCode::ErrInvalidFormat, …)` site yields
nothing, so the guard treats it as raising no error at all.

Measured: bug-1308 first wrote `FAIL error(errorCode::ErrConnectionClosed, …)` in `__http_parseResponse` and declared
`ErrConnectionClosed` on `http::finish`; the guard then reported `http::finish: declared but never raised
["ErrConnectionClosed"]`. With the literal `77070004` it passes. So the reverse also holds: a member whose helper
raises an undeclared code through the named form passes the guard silently.

`grep -rn "FAIL error(errorCode::" src/codegen/builtins --include='*.rs'` finds 24 such sites (23 in `http` helpers:
`helper_parse_request.rs` 6, `helper_request_framing.rs` 5, `helper_request_header_map.rs` 4, `helper_dechunk_bytes.rs`
2, `helper_validate_pattern.rs` 2, `helper_add_part.rs`, `helper_chunked_scan.rs`, `helper_parse_multipart.rs`,
`helper_serialize_head.rs`; plus `general/func_error.rs`'s doc text). Their codes are currently covered only because
the members happen to declare them for other reasons (guess, not measured per member).

## Goal

- `fail_codes` maps `errorCode::<Name>` to its value through the same `codes_by_value()` table, so a named-form `FAIL`
  counts exactly like a literal one. An unknown name fails the guard, as an unregistered literal does.
- Then fix whatever declarations the widened scan reports.
