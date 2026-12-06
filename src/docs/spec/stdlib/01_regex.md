# Regex Engine

The `regex` package is a pure-MFBASIC regular-expression engine: a recursive-descent
parser builds an AST of `__regex_Node` values, and an explicit-stack backtracking
matcher walks that AST in leftmost-first (greedy-by-default) preference order. The
engine is hand-written MFBASIC; the Unicode general-category and Script tables are
pinned generated data the compiler reads natively. All matching is over Unicode scalar
values.[[src/codegen/builtins/regex/mod.rs:__regex_Node]]

The scalar-keyed Unicode properties are **data, not code**: `regex::genCat` and
`regex::scriptOf` are internal native members that binary-search a read-only run table
emitted with the program (`unicode_gencat_ranges.txt`, `unicode_script_ranges.txt`, both
pinned to Unicode 16.0.0), so a category or script query costs `O(log runs)` and adds
nothing to the compiled program beyond the table. One generated MFBASIC file remains —
`unicode_script_names.mfb`, `__regex_scriptCanonName`, the canonical spelling of each
script name — injected as an always-on helper and reached only while a `\p{…}`
property name is resolved, so it runs once per pattern compile rather than per
scalar.[[src/codegen/builtins/regex/mod.rs:register]][[src/codegen/builtins/regex/helper_canon_prop.rs:BODY]]

## Public Surface

Eight built-in calls are recognized and rewritten to internal entry points during the
front end. Their signatures and return types are fixed (resolved by exact arg-type
match); `find`/`findAll`/`findMatch`/`findAllMatches`/`count` take an optional `start`
that is
padded to `0` during IR lowering.[[src/codegen/registry/unify.rs:resolve_call]][[src/codegen/registry/lookup.rs:default_argument_padding]]

| Call | Internal | Returns | Args |
|------|----------|---------|------|
| `regex.match` | `__regex_match` | `Boolean` | `value, pattern` |
| `regex.find` | `__regex_find` | `Integer` | `value, pattern[, start=0]` |
| `regex.findAll` | `__regex_findAll` | `List OF Integer` | `value, pattern[, start=0]` |
| `regex.count` | `__regex_count` | `Integer` | `value, pattern[, start=0]` |
| `regex.findMatch` | `__regex_findMatch` | `regex.MatchInfo` | `value, pattern[, start=0]` |
| `regex.findAllMatches` | `__regex_findAllMatches` | `List OF regex.MatchInfo` | `value, pattern[, start=0]` |
| `regex.split` | `__regex_split` | `List OF String` | `value, pattern` |
| `regex.replace` | `__regex_replace` | `String` | `value, pattern, replacement` |

`find` returns the scalar index of the first match at or after `start`, and
raises `ErrNotFound` when there is none.
`findAll` returns the start index of every non-overlapping match, and `count` returns
how many there are. `findMatch` and
`findAllMatches` return the same matches with their spans, text and captures attached
(see [Match Projection](#match-projection)). `split` returns the text between the
matches, and `replace` substitutes every match. There is
no separate flags argument: flags are set inline in the pattern (see [Flags](#flags)).
Per-call API detail is owned by `mfb man regex`.

`count`, `split`, `findAll`, `findAllMatches` and `replace` all walk
`__regex_matchResults`, so the match SEQUENCE — including the zero-width rule of
[Search and Captures](#search-and-captures) — is one implementation, not five. It
follows that `count(v, p, s)` is `len(findAll(v, p, s))` and that
`len(split(v, p))` is `count(v, p) + 1` for every pattern the members share, which
is every pattern but the empty one (see below).

### The empty pattern

An empty `pattern` matches, zero-width, at every position. The package splits on what
the member does with a match, mirroring the empty-needle rule of
./mfb spec unicode strings-model — a member that answers a question about a match
reports it, and a member that counts or rewrites every match refuses it.

| Member | Empty `pattern` |
|--------|-----------------|
| `match` | `TRUE` |
| `find` | `start` |
| `findAll` / `findAllMatches` | one zero-length match per position from `start` |
| `findMatch` | a `MatchInfo` with `start = endIndex = start` |
| `count` / `split` / `replace` | raise `77050002` (`ErrInvalidArgument`) |

The guard is on the empty pattern **string**, tested before the pattern is compiled;
it is not a restriction on zero-width matching. A pattern such as `a*`, `x?`, `(?:)`
or `\b` compiles, matches at every position, and is counted, split on and rewritten
like any other.[[src/codegen/builtins/regex/func_count.rs:__regex_count]][[src/codegen/builtins/regex/func_split.rs:__regex_split]]

`split` keeps every empty piece — a match at position `0` yields a leading empty
element, a match ending at `len(value)` a trailing one, and adjacent matches an empty
element between them — so the result always holds exactly one more element than the
number of matches and is never empty. There is no `limit` parameter, matching
`strings::split`, which has none either.

### Attributed text

The seven **query** members (`match`, `find`, `findAll`, `findMatch`,
`findAllMatches`, `count`, `split`) accept an `AttributedString` at the `value`
position. IR lowering rewrites that argument to `toString(a)` before the
rewrite-target split, so the call resolves to, and returns exactly what, the `String`
overload returns. This is the Tier-A half of the partition `strings` uses; `regex` has
no Tier-B, and `regex.replace` therefore rejects an `AttributedString` at build time
rather than dropping its attributes.[[src/codegen/builtins/regex/mod.rs:is_tier_a_query]]

The package exports exactly two type names, both value records; every other declaration
is `__regex_`-prefixed and package-internal. `MATCH` is a reserved keyword, so the match
record is spelled `MatchInfo`.[[src/codegen/builtins/regex/mod.rs:MatchInfo]]

| Type | Fields |
|------|--------|
| `regex.Group` | `start AS Integer`, `endIndex AS Integer`, `text AS String` |
| `regex.MatchInfo` | `start AS Integer`, `endIndex AS Integer`, `text AS String`, `groups AS List OF Group`, `names AS Map OF String TO Integer` [[src/codegen/builtins/regex/func_find.rs:__regex_find]] |

Errors use `FAIL error(code, ...)`: `77050003` invalid pattern, `77050001` `start` index
out of range, `77050002` (`ErrInvalidArgument`) raised by `count`, `split` and `replace`
on an empty pattern, `77050004` (`ErrNotFound`) raised by `find` alone when no match
exists at or after `start`.[[src/codegen/builtins/regex/func_find.rs:__regex_find]]

Absence is reported per member, and which form a member uses is decided by whether its
return type holds a value that can mean "no match": `match` returns `FALSE`, `findAll`
and `findAllMatches` return empty lists, `findMatch` returns a `MatchInfo` whose `start`
and `endIndex` are `-1` with empty `text`/`groups`/`names`, and `replace` returns `value`
unchanged. `find` returns an `Integer` index, where every value is a position some search
could legitimately report, so it has no spare value for "absent" and raises instead. That
matches `strings::find` and the `collections` find-family, which raise `77050004` on the
same condition — see ./mfb spec unicode strings-model. `regex::match` is the guard for a
caller that treats absence as ordinary; a caller wanting the old sentinel writes a `TRAP`
returning `-1`.

Consequence for the `find`/`findMatch` pair: `findMatch(value, pattern, start).start`
equals `find(value, pattern, start)` **wherever a match exists**, and only there — on
absence `find` raises while `findMatch` reports its no-match record.

## Scalar Model

A subject string is decomposed into a `__regex_Ctx`: the list of its code points
(`cps`) plus the length `n`. Positions throughout the engine are scalar offsets into
that list, **not** byte offsets, so all returned indices are scalar indices. A consumer
that needs a scalar as text builds it from the code point with `__regex_chr`.[[src/codegen/builtins/regex/helper_make_ctx.rs:__regex_makeCtx]]

Code points are derived two ways. `__regex_chr` UTF-8-encodes an `Integer` to a scalar
string, clamping out-of-range and surrogate values; `__regex_scalarToCp` recovers a code
point via the shared UTF-32 encoder (`encoding::utf32Encode`), returning the first
scalar's code point. The pattern is decomposed into scalars the same way before parsing.[[src/codegen/builtins/regex/helper_scalar_to_cp.rs:__regex_scalarToCp]]

## Pattern Grammar

Recursive descent: `parseAlt → parseConcat → (parseAtom | parseParen) → parseQuantSuffix`.
A full parse must consume the entire pattern or it is invalid.[[src/codegen/builtins/regex/helper_compile.rs:__regex_compile]]

```
alt      := concat ("|" concat)*
concat   := (item)*                  ; stops at "|" or ")"
item     := atom quant?  |  group quant?  |  directive
atom     := "."  |  "^"  |  "$"  |  class  |  escape  |  literal
quant    := ("*" | "+" | "?" | "{" m "}" | "{" m "," "}" | "{" m "," n "}") "?"?
group    := "(" alt ")"                       ; capturing
          | "(?:" alt ")"                      ; non-capturing
          | "(?<name>" alt ")" | "(?P<name>" alt ")"   ; named capture
          | "(?" flags ")"                     ; inline flag directive
          | "(?" flags ":" alt ")"             ; scoped flags
class    := "[" "^"? class-item+ "]"
escape   := "\" (literal-escape | shorthand | property | anchor-escape)
```

A bare `*`, `+`, `?`, or a counted `{m,n}` with nothing to quantify is an error.
Counted braces are only treated as a quantifier when they form a valid count
(`__regex_isCountedAt`); otherwise `{` is a literal.[[src/codegen/builtins/regex/helper_parse_concat.rs:__regex_parseConcat]] `{m}` is exact, `{m,}` is
`m..∞` (`hi = -1`), `{m,n}` requires `m ≤ n`. Counts are clamped at 7 digits.[[src/codegen/builtins/regex/helper_parse_counted.rs:__regex_parseCounted]]

### Concatenation / Alternation Folding

`parseConcat` returns the single child directly when there is exactly one part (no
`__regex_Concat` wrapper); likewise `parseAlt` returns the single branch when there is no
`|`. So trivial patterns produce a bare atom node.[[src/codegen/builtins/regex/helper_parse_alt.rs:__regex_parseAlt]]

### Groups

Capturing groups allocate the next slot (`g + 1`) and record a `__regex_Group` node;
named groups additionally register `name → slot` in a `Map`, rejecting duplicates.
`(?:...)` is non-capturing. Group `0` is the whole match. **Lookarounds
(`(?=`, `(?!`, `(?<=`, `(?<!`) and backreferences are not supported** and are parse
errors.[[src/codegen/builtins/regex/helper_parse_paren.rs:__regex_parseParen]][[src/codegen/builtins/regex/helper_parse_named_group.rs:__regex_parseNamedGroup]]

## AST Node Set

`__regex_Node` is a `UNION` of eight node types.[[src/codegen/builtins/regex/mod.rs:__regex_Node]]

| Node | Fields | Meaning |
|------|--------|---------|
| `__regex_Lit` | `ch`, `fold`, `cp` | single literal scalar; `fold` = case-insensitive |
| `__regex_Any` | `dotall` | `.`; matches `\n` only when `dotall` |
| `__regex_Class` | `neg`, `fold`, `items` | character class; `items: List OF __regex_ClassItem` |
| `__regex_Anchor` | `kind`, `ml` | zero-width assertion (kind 1..6, see below) |
| `__regex_Concat` | `parts` | sequence of nodes |
| `__regex_Alt` | `opts` | ordered alternatives |
| `__regex_Repeat` | `child`, `lo`, `hi`, `greedy` | quantifier; `hi = -1` is unbounded |
| `__regex_Group` | `child`, `slot` | capturing group writing into capture `slot` |

Class items are a separate `UNION __regex_ClassItem`: `__regex_Range` (`lo`,`hi`),
`__regex_Single` (`ch`), `__regex_Short` (`kind` 1..6 for `\d\D\w\W\s\S`), and
`__regex_Prop` (`name`, `neg`) for `\p{...}` / POSIX.[[src/codegen/builtins/regex/mod.rs:__regex_ClassItem]]

Anchor `kind` encoding: `1` = `^`, `2` = `$` (both honor `ml`); `3` = `\A`, `4` = `\z`
(absolute); `5` = `\b`, `6` = `\B` (word boundary).[[src/codegen/builtins/regex/helper_anchor_match.rs:__regex_anchorMatch]]

## Explicit-Stack Backtracking Matcher

`__regex_compile` parses the pattern into a `__regex_Node` tree and flattens it once
(`__regex_flatten`) into the program the matcher runs: parallel `List OF Integer` tables in
which an op is one index. Its kind and up to three operands are `kinds[o]`, `opA[o]`,
`opB[o]` and `opC[o]`; Concat parts and Alt options are op indices in `kids`; and the leaf
records sit in `leaves`. The root is op 0.[[src/codegen/builtins/regex/helper_flatten.rs:__regex_flatten]]

`__regex_compile` keeps the last eight successfully compiled programs, keyed by the
pattern string and replaced round-robin, so repeated calls with one pattern compile it
once; a hit returns a copy of the stored program. An invalid pattern is never stored: it
is parsed, and fails with `ErrInvalidFormat`, on every call. The cache is module-level
state, so each worker thread has its own.[[src/codegen/builtins/regex/helper_compile.rs:__regex_compile]] [[src/codegen/builtins/regex/helper_compile.rs:__regex_compileUncached]]

| Kind | Op | Operands |
|------|----|----------|
| 1 | a one-scalar leaf (`Lit`, `Any`, `Class`) | `opA` = its index in `leaves` |
| 2 | an anchor | `opA` = its index in `leaves` |
| 3 / 4 | `Concat` / `Alt` | `opA` = first entry in `kids`, `opB` = how many |
| 5 / 6 | greedy / lazy `Repeat` | `opA` = child op, `opB` = `lo`, `opC` = `hi` |
| 7 | `Group` | `opA` = child op, `opB` = capture slot |

The matcher is `__regex_run(prog, leaves, from, ctx)`: one loop over a *task* —
either "match op `node` at `pos`, then run `cont`" or "run `cont` at `pos`" — with an
explicit backtrack stack of pending choice points. Before bug-510 it was
continuation-passing recursion, one native frame per node visit, continuation step and
repeat iteration; a group repetition cost about ten frames, so a depth guard needed to
keep the process from overflowing its stack fired at sixty repetitions and `^(ab)*$`
failed on a 200-character input. The recursion is gone and the guard with it. A
continuation is an index into a table of five-integer frames, append-only while one start
position runs — a tag, three
operands and the frame below (-1 = done) — encoding "what to match after this":[[src/codegen/builtins/regex/helper_run.rs:__regex_run]]

| Frame | Role |
|-------|------|
| none (-1) | terminal success; produce `__regex_Result[TRUE, pos, caps]` |
| 1 sequence | match part `b` of Concat op `a`, then the frame below |
| 2 capture | close capture `a` (write end index `2*a+1`), then the frame below |
| 3 repeat | resume Repeat op `a` after iteration `b`, which started at `c` |

Consuming leaves (`Lit`, `Any`, `Class`) advance `pos` by one scalar and hand the task to
the continuation; anchors assert and hand it on at the same `pos`. A `Group` records the
start index (`2*slot`) immediately, then matches its child under a capture frame that
records the end index when the child succeeds. Frames are never rewritten while a start
position runs, so a choice point that saved a frame index resumes exactly that
continuation; the next start position, reached only when no choice point is pending,
starts the table over.[[src/codegen/builtins/regex/helper_run.rs:__regex_run]]

Backtracking is an explicit stack. Every point where the recursive engine "tried the
preferred branch first and fell through on failure" now pushes the *other* branch as a
choice point and runs the preferred one; a failure pops the most recent choice point and
resumes it. Four kinds exist: the next alternative of an `Alt`, "stop repeating and run
the continuation" (greedy), "one more iteration" (lazy), and "give back one scalar" (a
greedy repeat over a one-scalar child). A choice point is eight integers — kind, the `Alt`
or `Repeat` op it resumes, the continuation frame, the position, three per-kind counters —
in a table of choice points, with the capture list to restore in a snapshot table beside
it. A pop lowers the pending count and a push overwrites the slot above it. Everything the
loop holds is an integer, so a node visit or a continuation step copies no pattern
(plan-134-I: when the loop held subtrees and continuation chains by value, it made 307 M
allocations where it now makes 644). The number of pending choice points is capped by
`__REGEX_PENDING_LIMIT` (500 000), the matcher's memory bound.[[src/codegen/builtins/regex/helper_run.rs:__regex_run]]

### Preference Ordering (leftmost-first, greedy by default)

The order is exactly the recursive engine's, because the stack is LIFO and the preferred
branch always runs first:

- **Alternation**: `opts` are tried in source order; the first branch whose full
  continuation succeeds wins. This is leftmost-first (PCRE-style ordered choice), not
  leftmost-longest.[[src/codegen/builtins/regex/helper_run.rs:__regex_run]]
- **Greedy repeat**: when `greedy`, the engine first tries to consume **one more**
  iteration (through `ContRep`), having pushed "stop here and run the continuation" as
  the alternative — provided the minimum `lo` is already met. A greedy repeat over a
  one-scalar child consumes as far as it can in a loop and gives back one scalar at a
  time, longest first.[[src/codegen/builtins/regex/helper_run.rs:__regex_run]]
- **Lazy repeat**: when not greedy, the order inverts — the continuation runs first (if
  `lo` is satisfied) with "one more iteration" pushed as the alternative.[[src/codegen/builtins/regex/helper_run.rs:__regex_run]]
- **Empty-iteration guard**: `ContRep` compares the post-iteration position to the
  iteration start; if the child matched empty, it stops iterating and proceeds to `nxt`,
  preventing infinite loops on e.g. `(a*)*`.[[src/codegen/builtins/regex/helper_run.rs:__regex_run]]

### Cost Budgets

Every node visit is one step. A search may spend at most `__REGEX_STEP_BUDGET`
(2 000 000) steps, and — since bug-510 — a whole public call (`match`, `find`,
`findAll`, `replace`) may spend at most that plus one hundred steps per scalar of
subject; `__regex_makeCtx` arms the call-wide budget, so `findAll`/`replace` cannot spend
a fresh search budget on every match. Exceeding either, or the pending-choice cap,
raises `ErrInvalidFormat` ("pattern too complex for this
input").[[src/codegen/builtins/regex/helper_make_ctx.rs:__regex_makeCtx]]

A start position the first-scalar set rejects (below) is skipped, not run, and is
charged to both budgets the node visits its failed attempt makes — a count that depends
only on the program, computed at compile. A skip that would cross a budget runs the
attempt instead, so a budget fires at exactly the input it fired at when every position
ran.[[src/codegen/builtins/regex/helper_first_set.rs:__regex_firstSetKids]]

### Search and Captures

`__regex_searchFrom` resets the per-search budget and runs one unanchored search:
`__regex_run` tries each start position `from .. n` in order (so an empty match can occur
at `n`) and returns the first match. At each start it seeds the capture list, records
group-0 start, and matches the root under the capture frame for group 0, so group 0 is
closed on success. The capture list and the frame, choice and snapshot tables are built
once per search and reset, not rebuilt, at each start.[[src/codegen/builtins/regex/helper_search_from.rs:__regex_searchFrom]] [[src/codegen/builtins/regex/helper_run.rs:__regex_run]]

Start positions that cannot begin a match are skipped. When the pattern must begin with
one fixed non-folding literal, `firstCp` holds its code point and the scan skips to the
next occurrence. Otherwise `__regex_flatten` asks `__regex_firstSetKids` for a
first-scalar set — the scalars the consuming leaves reachable before any consumption
accept: 128 ASCII flags and one "any non-ASCII scalar" flag — appends it to `kids` with
the per-position visit count, and sets `firstCp` to `-2` minus its offset. There is no
set (every position runs) when the pattern can match empty, when an anchor, `.` or a
case-folded non-ASCII literal is reachable before any consumption, or when the count
saturates.[[src/codegen/builtins/regex/helper_first_set.rs:__regex_firstSetKids]] [[src/codegen/builtins/regex/helper_flatten.rs:__regex_flatten]]

Captures are a flat `List OF Integer` of `2*(groups+1)` slots: for group `k`, slot
`2k` is the start scalar index and `2k+1` the end, both `-1` when unset. The whole-match
span is group 0.[[src/codegen/builtins/regex/helper_init_caps.rs:__regex_initCaps]]

`findAll` and `replace` iterate non-overlapping matches. After a non-empty match they
resume at the match end; after an empty match they record it once and advance by one
scalar, tracking `lastMatch` to avoid emitting an empty match adjacent to a prior
non-empty one.[[src/codegen/builtins/regex/func_find_all.rs:__regex_findAll]]

### Match Projection

`findAll`, `findAllMatches` and `replace` all consume the SAME `__regex_matchResults`
walk, so the match sequence — including the zero-width rule above — is one
implementation, not three. They differ only in the projection applied to each
`__regex_Result`: `findAll` takes capture slot `0`, `replace` expands the replacement
template, and `findAllMatches` calls `__regex_makeMatch`.[[src/codegen/builtins/regex/helper_match_results.rs:__regex_matchResults]]

`__regex_makeMatch` reports what the search already computed; it never re-runs the
matcher. Group `k`'s span is capture slots `2k`/`2k+1`, sliced out of the subject with
the same `__regex_slice` call `__regex_lookupNum` uses to expand `$k`, so `groups[k].text`
and `$k` are the same text by construction. `__regex_slice` reads the scalars the context
already holds (`__regex_Ctx.cps`) and costs the length of the slice, so `replace` (the
text between matches and each `$k`), `split` (each piece) and `findAllMatches` (each match
and group text) take time linear in the subject plus the matching work, not a rescan of the
subject from its start per match.[[src/codegen/builtins/regex/helper_slice.rs:__regex_slice]] An unset slot stays at the `-1` that
`__regex_initCaps` seeded, which is how a non-participating group is reported. Slots are
scalar positions throughout, so no index conversion occurs. `names` is `prog.names`, the
compile-time name→number map.[[src/codegen/builtins/regex/helper_make_match.rs:__regex_makeMatch]]

Absence keeps the package's sentinel contract: `__regex_findMatch` returns
`__regex_noMatch()` — `start` and `endIndex` `-1`, empty `text`, empty `groups` and
`names` — rather than raising, and `__regex_findAllMatches` returns the empty
list.[[src/codegen/builtins/regex/helper_no_match.rs:__regex_noMatch]]

## Supported Syntax

### Anchors

`^` `$` (line-start/end), `\A` `\z` (absolute string start/end), `\b` `\B` (word
boundary / non-boundary). With multiline (`m`), `^`/`$` also match adjacent to a `\n`.
Word boundaries compare the word-ness of the scalars before and after `pos`.[[src/codegen/builtins/regex/helper_word_boundary.rs:__regex_wordBoundary]]

### Repeats / Quantifiers

`*` (`0..∞`), `+` (`1..∞`), `?` (`0..1`), and counted `{m}`, `{m,}`, `{m,n}`. A trailing
`?` toggles laziness (under `ungreedy`, the toggle is inverted).[[src/codegen/builtins/regex/helper_parse_quant_suffix.rs:__regex_parseQuantSuffix]]

### Escapes

Literal/control escapes: `\n \r \t \f \v \a \e \0`, `\xHH`, `\x{H..H}` (1–6 hex digits,
no surrogates), and any escaped ASCII punctuation as itself. Under verbose mode `\ ` is a
literal space. **Unknown letter escapes and backreferences are rejected.**[[src/codegen/builtins/regex/helper_parse_literal_escape.rs:__regex_parseLiteralEscape]]

### Character Classes

`[...]`, negated `[^...]`. Items: literal scalars, ranges `a-z` (low ≤ high required;
escapes are non-rangeable), shorthands `\d \D \w \W \s \S`, `\p{...}`/`\P{...}`, and
POSIX `[:name:]` / `[:^name:]`. A class must be non-empty; `&&` set intersection is a
parse error. Under `i`, a class holds a scalar when it holds any scalar case-equivalent to it —
one whose `strings::caseFold` equals the scalar's, the relation a bare literal compares by
(`__regex_charEq`) — so `(?i)[c]` matches exactly what `(?i)c` matches for one scalar `c`,
and the answer is the same with pattern and subject swapped (`[ς]` matches `Σ` and `σ`;
`[\x{212A}]` matches `k`; `[a-z]` matches `ſ` and the Kelvin sign). The scalar's
case-equivalence orbit — the scalars sharing its folding, at most four, ascending and
cyclic — is walked with the internal `regex::caseNext`, which reads a read-only run table
(`unicode_case_orbit_ranges.txt`, generated from the vendored Unicode 16.0.0
`CaseFolding.txt`) by the same binary search as the category and Script lookups; each
orbit member is asked of every item (ranges, shorthands and properties alike), and a scalar
with no case partner is asked only as itself. The ASCII bitset is built from the same
walk. A folding that expands to several scalars (`ß` → `ss`) is not a one-scalar fold: `ß`
and `ẞ` are equivalent, but a class never matches the two-scalar `ss`.
[[src/codegen/builtins/regex/helper_parse_class.rs:__regex_parseClass]][[src/codegen/builtins/regex/helper_class_match.rs:__regex_classMatch]][[src/codegen/builtins/regex/helper_ascii_class_bitset.rs:__regex_asciiClassBitset]][[src/codegen/builtins/regex/func_case_next.rs:lower]]

Shorthand semantics are Unicode-aware via general category: `\d` = `Nd`; `\w` =
letter/`Nl`/mark/`Nd`/`Pc`/ZWJ/ZWNJ; `\s` = `Z*` plus `\t..\r` and U+0085.[[src/codegen/builtins/regex/helper_shorthand_match.rs:__regex_shorthandMatch]]

POSIX names map to properties (`alpha`→`Alphabetic`, `digit`→`Nd`, `upper`→`Lu`,
`punct`→`P`, `cntrl`→`Cc`, …). Note `alnum`, `word`, `xdigit`, `blank`, `graph`, and
`print` map to special tokens (`posixAlnum`, etc.) that `__regex_propTest` does not
implement, so those POSIX classes effectively never match a scalar.[[src/codegen/builtins/regex/helper_posix_prop.rs:__regex_posixProp]]

### Unicode Properties `\p{...}`

`\p{...}`/`\P{...}` (and single-letter `\pL`/`\PL`) resolve a name through
`__regex_canonProp`. Accepted forms:[[src/codegen/builtins/regex/helper_canon_prop.rs:__regex_canonProp]]

- Top-level categories `L M N P S Z C` (and long aliases `letter`, `mark`, `number`,
  `punctuation`, `symbol`, `separator`, `other`) — prefix-tested against the scalar's
  general category.
- Two-letter general-category names (`Lu`, `Ll`, `Nd`, `Mn`, `Zs`, …) — exact match.
- Binary properties `White_Space` (alias `whitespace`) and `Alphabetic` (alias `alpha`).
- Any Unicode Script name (all 170 of Unicode 16.0.0 — `Latin`, `Greek`, `Han`,
  `Armenian`, `Thai`, `Devanagari`, …), matched against the scalar's Script
  property. `__regex_scriptTest(name, cp)` returns `regex::scriptOf(cp) = name`.[[src/codegen/builtins/regex/helper_script_test.rs:__regex_scriptTest]]
- `key=value` form with `gc`/`general_category` or `sc`/`script` keys.

Unknown property names are parse errors. The general-category lookup `regex::genCat`
maps each scalar to its two-letter category through contiguous runs over `0..0x10FFFF`,
generated from Unicode 16.0.0.[[src/codegen/string/unicode/unicode_gencat_ranges.txt]] The
Script lookup `regex::scriptOf` is the analogous run table, generated from the vendored
UCD `Scripts.txt` (Unicode 16.0.0).[[src/codegen/string/unicode/unicode_script_ranges.txt]]
Both are read from the emitted program's read-only data by a binary search over the
runs.[[src/codegen/string/unicode_props/properties.rs:emit_unicode_range_lookup]]

## Flags

Flags live in `__regex_Flags` and are set inline only — there is no flags parameter.
`(?flags)` is a directive that mutates the flags for the rest of the enclosing
concatenation; `(?flags:...)` scopes flags to a sub-expression. A leading `-` clears the
following flags. Flags are baked into nodes at parse time (e.g. `Lit.fold = flags.ci`),
so they are static per node, not consulted at match time.[[src/codegen/builtins/regex/helper_parse_flag_spec.rs:__regex_parseFlagSpec]]

| Letter | Field | Effect |
|--------|-------|--------|
| `i` | `ci` | case-insensitive (case-fold literals; class membership by case equivalence) |
| `m` | `ml` | multiline: `^`/`$` match at line boundaries |
| `s` | `dotall` | `.` matches `\n` |
| `U` | `ungreedy` | swap greedy/lazy defaults |
| `x` | `verbose` | ignore unescaped pattern whitespace and `#`-to-EOL comments |

In verbose mode `parseConcat` skips unescaped whitespace and `#` comments while building
the AST.[[src/codegen/builtins/regex/helper_parse_concat.rs:__regex_parseConcat]]

## Replacement Expansion

`replace` expands the replacement string per match via `__regex_expand`: `$$` is a literal
`$`; `$N` / `${N}` insert capture group `N`; `$name` / `${name}` insert a named group.
Unknown or unmatched references expand to empty; a dangling `$` is emitted literally.
References resolve against the capture spans, slicing the original `value` with
`strings::mid`.[[src/codegen/builtins/regex/helper_expand.rs:__regex_expand]]

## See Also

- `mfb man regex` — per-function API reference.
- `./mfb spec unicode strings-model` — scalar/grapheme string model.
- `./mfb spec stdlib csv` — another pure-MFBASIC source package.
- `./mfb spec architecture frontend` — built-in package augmentation and call resolution.
- `./mfb spec architecture monomorphization` — how internal calls are mangled and lowered.
