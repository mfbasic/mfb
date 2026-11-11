# bug-828: json::parse depth cap admits 257 nested containers when the innermost is empty

Last updated: 2026-11-08
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Fixed (bs37-agent-b)
Regression Test: `tests/rt-behavior/json/bug828-json-parse-depth-counts-containers-rt` (new: the 256/257 boundary for
arrays, objects and a mix, empty and non-empty innermost; `json-parse-deep-nesting-rt` is left as it was)

The structural depth guard is documented as "256 levels of arrays and objects
combined", rejecting anything deeper with `77050024`. In fact the guard fires on
the *value parsed* at depth 257, not on entering the 257th container: 257 nested
arrays (or objects) whose innermost container is empty parse successfully, while
the same 257 containers with any value inside are rejected. The accepted depth
therefore depends on the content of the innermost container. The stack-safety
purpose is not threatened (one extra level), but the documented boundary is wrong
by one for this shape. Correct behaviour: exactly 256 nested containers are
accepted and the 257th container is rejected with `77050024` regardless of its
contents (or the spec states the limit as "257 for an empty innermost container").

References:

- src/docs/spec/stdlib/04_json.md §"Parse acceptance grammar": "caps structural
  nesting at an explicit fixed depth (256 levels of arrays and objects combined) and
  rejects anything deeper with `77050024`"; error table row "well-formed but nested
  deeper than 256 levels".
- `mfb man json parse`: "nested beyond a fixed structural depth (256 levels …)".
- bugs/completed/bug-422-json-parse-structural-recursion-sigsegv.md ("Measured
  boundary: ~257 nested levels parse").

## Failing Reproduction

```
IMPORT io
IMPORT json
IMPORT strings

FUNC tryParse(s AS String) AS String
  LET v AS json::Json = json::parse(s)
  RETURN "ok"
TRAP(e)
  RETURN "err:" & toString(e.code)
END TRAP
END FUNC

FUNC main() AS Nothing
  io::print("257 empty-innermost arrays: " & tryParse(strings::repeat("[", 257) & strings::repeat("]", 257)))
  io::print("257 arrays around a 1:      " & tryParse(strings::repeat("[", 257) & "1" & strings::repeat("]", 257)))
  io::print("257 arrays, innermost [1]:  " & tryParse(strings::repeat("[", 256) & "[1]" & strings::repeat("]", 256)))
  io::print("256 arrays around a 1:      " & tryParse(strings::repeat("[", 256) & "1" & strings::repeat("]", 256)))
  io::print("258 empty-innermost arrays: " & tryParse(strings::repeat("[", 258) & strings::repeat("]", 258)))
  io::print("257 objects, innermost {}:  " & tryParse(strings::repeat("{\"a\":", 256) & "{}" & strings::repeat("}", 256)))
END FUNC
```
`/tmp/hardening/mfb build /tmp/hardening/B02/min2 && /tmp/hardening/B02/min2/build/min2.out`

- Observed:
```
257 empty-innermost arrays: ok
257 arrays around a 1:      err:77050024
257 arrays, innermost [1]:  err:77050024
256 arrays around a 1:      ok
258 empty-innermost arrays: err:77050024
257 objects, innermost {}:  ok
```
- Expected: lines 1 and 6 are `err:77050024` (257 containers > 256).

## Root Cause

`src/codegen/builtins/json/helper_parse_value.rs:__json_parseValue` checks
`IF depth > __JSON_DEPTH_LIMIT` at its own entry and passes `depth + 1` into
`__json_parseArray`/`__json_parseObject`. A container at depth 257 is entered without
a check; only a `parseValue` call for one of its items (depth 257) trips the guard.
An empty container never calls `parseValue`, so it is never checked. Fix: check
`depth + 1 > __JSON_DEPTH_LIMIT` before descending into `[`/`{` (or check in
parseArray/parseObject).

## Goal

- `[`×257 `]`×257 and `{"a":`×256 `{}` `}`×256 raise `77050024`; 256 levels of any
  shape still parse.

### Non-goals (must NOT change)

- The limit value 256, the error code, scalar/sibling handling.

## Blast Radius

- `__json_parseValue` → `__json_parseArray` / `__json_parseObject` — fixed by this bug.

## Cause (coordinator, bug-staging-37)

Rule: the json depth guard counts containers: the 257th nested array or object is rejected with `77050024`
whatever it contains (`mfb spec stdlib json`, "256 levels of arrays and objects combined"). It lives in
`__json_parseValue` (`src/codegen/builtins/json/helper_parse_value.rs`), which checks depth on every value's
entry, so a container is never checked itself and an empty innermost one slips through. The fix moves the
check to entering a container (`[`/`{`), where the depth increases, and deletes it from the value entry
(a scalar does not nest).

## Fix (bs37-agent-b, bug-staging-37)

`__json_parseValue` (`src/codegen/builtins/json/helper_parse_value.rs`) checks the limit where the depth increases:
after reading the value's first byte, `IF (code = 91 OR code = 123) AND depth >= __JSON_DEPTH_LIMIT THEN FAIL
error(77050024, ...)`. `depth` counts the containers enclosing the value (`json::parse` starts at 0), so the 257th
nested `[`/`{` is refused whatever it holds and a scalar never trips the guard. Deleted: the `IF depth >
__JSON_DEPTH_LIMIT` at the value's entry. The rationale is a Rust comment above `BODY`, not MFBASIC comment lines, so
the assembled `builtins/json.mfb` keeps its line count: only `__json_parseValue`'s own statements move (an earlier
draft with the comment in the body shifted every later helper's `ErrorLoc` line by 4). Spec: `mfb spec stdlib json`
"Parse acceptance grammar" now says the count is of containers.

Measured (`target/release/mfb build -q`, the new fixture's program): on the pre-fix compiler `257 arrays, empty
innermost`, `256 objects around {}` and `129 arrays in 128 objects` printed `ok`; after, all three print
`err:77050024`, and the six 256-level shapes and the scalar still print `ok`.

Expected golden moves (measured: `bash scripts/test-fast.sh --artifact json --accept 'bug828-*'`, whose `tests` step's
`build_replay` shards and `artifact-json` step fail on exactly these, and nothing else): the `.ir` of the nine
fixtures whose program carries `__json_parseValue` (`rt-behavior/json/json-behavior`, `json-number-rendering-rt`,
`json-number-roundtrip-rt`, `json-parse-deep-nesting-rt`, `json-parse-deep-scalar-scan-rt`,
`json-parse-reviver-isolated-rt`, `rt-behavior/scope/global-init-calls-builtin-tables-valid`,
`rt-behavior/trap/inline-trap-union-bind-rt`, `rt-error/json/func_json_stringify_invalid_runtime`) and
`byte-identity/json`'s `.ir` and five `.ncode` sha256s. Reason: `__json_parseValue`'s body (the guard moved below the
`code` binding; `json-parse-deep-nesting-rt`'s `.ir` diff, inspected, is 16 lines, all inside that function). Any
`.ncodesum` of those nine fixtures moves for the same reason (guess: not checked by the run). No program output
changes for them (`json-parse-deep-nesting-rt`'s 5000- and 200-level cases are unaffected).
