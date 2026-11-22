# 2. Lexical Structure

- **Case-insensitive keywords**, case-sensitive identifiers. Convention: `camelCase` functions and built-in callable names, `CapitalCamelCase` types, `camelCase` bindings, `UPPERCASE` keywords. Keyword matching is case-insensitive ASCII (`eq_ignore_ascii_case`), so `func`, `FUNC`, and `Func` all lex to the same keyword.
- **Comments**: `'` to end of line. `REM` also begins a line comment, but **only when it is the first token of a statement** — that is, at the start of a line or immediately after a `:` separator. Anywhere else `REM` (and any identifier merely containing the letters `rem`) is an ordinary identifier. Both comment forms run to the end of the line; there is no block-comment syntax.
- **Statement separator**: newline (a `Newline` token), or `:` for multiple statements on one line. A newline inside an unclosed `(`, `[` or `{` is **not** a separator (§2.6).
- **Line continuation**: a trailing `_` followed only by whitespace and then a newline joins the next line; the lexer emits no `Newline` token there. A `_` that is not in trailing position lexes as (the start of) an identifier — e.g. the pipeline placeholder `_`. Inside an open bracket no `_` is needed (§2.6), but one is still accepted.
- **Identifiers**: `[A-Za-z_][A-Za-z0-9_]*`, ASCII only (`is_ascii_alphanumeric() || '_'`). Legacy sigils (`$ % !`) are removed: they are not valid in identifiers and the lexer reports `MFB_LEX_UNEXPECTED_CHARACTER` for them. `#` is treated differently — it is **reserved**, not merely removed: it is rejected in user identifiers (also `MFB_LEX_UNEXPECTED_CHARACTER`) precisely so the compiler can use it as the untypeable internal sigil (see §2.5). There is no length limit.

The full keyword set is: `AS CASE CONTINUE DO ELSE ELSEIF FALSE FAIL EXIT FOR EACH FUNC IF IN IMPORT ISOLATED LET LAMBDA LOOP DIV MOD MATCH MUT NOTHING AND OR NOT NEXT XOR RETURN TESTING THEN TRUE END ENUM EXPORT PUBLIC PRIVATE PROPAGATE RECOVER RES STEP TO TYPE TRAP UNTIL UNION WHEN WHILE WITH`. The historical BASIC terminator `WEND` is not a keyword: a `WHILE` block closes with `END WHILE`, and `wend` is an ordinary identifier. A keyword token may still be accepted in a name position (e.g. a native `LINK` function named `step`); definition and call sites both canonicalize to the keyword's lowercase lexeme so they match consistently.

```basic
LET total = 0 : LET count = 0     ' two statements, one line
LET msg = "hello " & _
          "world"                 ' continuation
LET codes AS List OF String = [
  "AED", "AFN",                   ' no _ needed inside brackets
  "ALL",
]
' this is a comment
REM so is this
```

The `:` separator is legal, but formatters and language servers should lint dense security-sensitive lines, especially lines that combine fallible calls, resource operations, native calls, permissioned filesystem/network operations, an inline `TRAP`, or `TRAP` control flow.

Identifiers are case-sensitive, so `userId` and `userid` are distinct. Tooling should lint near-collisions that differ only by case or visually minor spelling differences within the same scope or imported namespace.

## 2.1 Numeric literals

The lexer reads one or more ASCII digits, optionally followed by a single `.` and one or more ASCII digits. A `.` is consumed as a decimal point **only** when a digit follows it, so `x.0` is `x . 0` (member access) and `1.foo` is `1 . foo`. A leading `-` is the unary-minus operator, not part of the literal. Literal *typing* (untyped → `Integer`/`Float`/`Fixed`/`Money`) is resolved later from context during type inference; see §4.1.

**Leading zeros.** A decimal literal may start with any number of zeros, and they carry no meaning: `007` and `0_7` are the value `7`, and `007b` is the Byte `7`. The token keeps the digits as written, so the value — never the spelling — is what every consumer reads: `toString(007)` is `"7"`, because a `toString` constant fold renders an `Integer`/`Byte` constant from its parsed value, the run-time formatter's text [[src/numeric.rs:const_to_string_text]].

**Radix prefixes.** A literal may begin with a base prefix — `0x`/`0X` (hexadecimal), `0o`/`0O` (octal), or `0b`/`0B` (binary), the prefix letter case-insensitive — followed by one or more base digits: `0xFFF` is 4095, `0o777` is 511, `0b1010` is 10. A radix literal is an ordinary untyped-`Integer` literal (the lexer canonicalizes it to decimal), so it types, range-checks, and lowers exactly as the equivalent decimal. There are no hex/oct/bin **floats**: after `0xFFF` a `.` is member access, exactly as `1.foo` is. A prefix with no digits (`0x`), or a digit outside the base (`0o8`, `0b2`, `0xG`), is a lexer error (`MFB_LEX_MALFORMED_NUMBER`) — except that `0b`/`0B` followed by no identifier-continue character has no binary digit to prefix and is the decimal `0` with the `Byte` suffix (below) [[src/lexer/literals.rs:lex_number]]

**Magnitude.** An untyped `Integer` literal — a decimal or radix spelling with no fraction, exponent or type suffix — whose magnitude exceeds `u64::MAX` (`18446744073709551616`, `99999999999999999999999`, a 17-digit hex literal, a 65-digit binary one) is `MFB_LEX_NUMBER_OUT_OF_RANGE`, reported once at the literal; the spelling does not matter, one rule covers decimal and radix literals, so no later pass ever sees an unrepresentable integer text. `9223372036854775808` (above `i64::MAX`, within `u64`) lexes, and its `Integer` range check is `TYPE_INTEGER_LITERAL_OVERFLOW` (`mfb spec language types` §4.1). A Float, Fixed, Money or Byte literal (`1e400`, `99999999999999999999999f`, `…F`, `…m`, `…b`, or any with a fraction) is not an untyped `Integer`: its range is the type check's (`TYPE_FLOAT_LITERAL_OVERFLOW`, `TYPE_FIXED_LITERAL_OVERFLOW`, `TYPE_MONEY_LITERAL_OVERFLOW`, `TYPE_BYTE_LITERAL_OVERFLOW`). [[src/lexer/literals.rs:integer_magnitude]]

**Digit separators.** A single `_` may appear **between two digits** in any numeric run (`1_234`, `0xFF_FF`); it is stripped from the value, so `1_000_000` is `1000000`. A `_` that is not between two digits — leading (`_1` is an identifier, not a number), trailing (`1_`, unless it forms a line continuation), doubled (`1__2`), or adjacent to a prefix (`0x_1`) — is a lexer error (`MFB_LEX_MALFORMED_NUMBER`), except that a trailing `_` followed only by whitespace and a newline is the line-continuation token (§2, "Line continuation"), never a separator.

**Scientific notation.** After the integer part and optional `.`-fraction, an exponent — `e`/`E`, an optional `+`/`-`, then one or more digits (with `_` separators) — makes the literal a **Float**: `1e3`, `1e-3`, `2.5e2`, `1_0e1_0`. The `e`/`E` is consumed only when a well-formed exponent follows; otherwise it is not part of the number, so `1e` lexes as `1` then identifier `e`. Exponents are decimal only (no hex/oct/bin exponent). `1e400`, which parses to a non-finite `f64`, is `TYPE_FLOAT_LITERAL_OVERFLOW`.

**Type suffixes.** A single trailing `f` (Float), `F` (Fixed), `m`/`M` (Money), or `b`/`B` (Byte) sets the literal's type intrinsically: `2f`/`1.5f` are Float, `2F`/`1.5F` are Fixed, `2m`/`1.25m`/`1.25M` are Money, `3b`/`255B`/`0b` are Byte, and a Float, Fixed or Money suffix composes with an exponent (`1e3f` Float, `1e3F`/`2.5e2F` Fixed, `1e2m` Money). Both `m` and `M` yield `Money`, and both `b` and `B` yield `Byte` — there is one type each, so unlike `f`/`F` the case is not load-bearing. A Byte is a whole number: a `b`/`B` after a fraction or an exponent (`1.5b`, `1e2b`) is `MFB_LEX_MALFORMED_NUMBER`. The suffix is consumed only when not followed by an identifier-continue character, so `1foo`/`1motorcar`/`1bar` are `1` then an identifier but `1f`/`1m`/`1b` are suffixed literals. Suffixes are decimal only — after a `0x…` hex scan an `f`/`F`/`b`/`B` is a hex *digit*, never a suffix (`0x1b` is `27`), and a binary or octal literal followed by `b`/`B` (`0b1010b`, `0o7b`) is `MFB_LEX_MALFORMED_NUMBER`, the letter being no digit of the base. [[src/lexer/literals.rs:lex_number]] [[src/numeric.rs:classify_literal]] A `Fixed`-suffixed literal out of the Fixed range is `TYPE_FIXED_LITERAL_OVERFLOW` (and `-…F` underflow is `TYPE_FIXED_LITERAL_UNDERFLOW`); A `Money`-suffixed literal out of range is `TYPE_MONEY_LITERAL_OVERFLOW`/`UNDERFLOW`, and one with excess fractional precision warns `TYPE_MONEY_LITERAL_PRECISION`. A `Fixed` literal whose spelling is not exactly a Q32.32 value warns `TYPE_FIXED_LITERAL_INEXACT` (`./mfb spec language types`). A `Byte`-suffixed literal above `255` is `TYPE_BYTE_LITERAL_OVERFLOW` and a negated one (`-3b`, `-0b`) is `TYPE_BYTE_LITERAL_UNDERFLOW`, wherever it is written (`./mfb spec language types` §4.12).

Unlike an *untyped* numeric literal — which coerces to a `Fixed`/`Money` slot at assignment — a suffixed literal is *intrinsically* that type: the suffix always wins over the expected type, so `LET x AS Float = 2F` is a type error (a Fixed value into a Float slot), not a silent Float. A `Float` literal in a `Fixed` slot is accepted and converted as `toFixed` converts a `Float`: `LET x AS Fixed = 1.5f` stores the `Fixed` nearest the binary64 value `1.5f`, and is range-checked on that value. A `Float` or `Fixed` literal in a `Money` slot is a type error (`LET m AS Money = 5.0f`), since nothing converts into `Money` implicitly; write `5.0`, `5.0m`, or `toMoney(5.0f)`. `2F` is the only way to write an intrinsically-`Fixed` literal without an expected-type context. An untyped literal never becomes a `Byte`, in any slot: a `Byte` is data, so `LET b AS Byte = 3` is a type mismatch (its detail names `3b`) and a Byte literal is always written with the suffix — `LET b AS Byte = 3b`, `[104b, 105b]` for a `List OF Byte`. See `mfb spec architecture type-inference` (§ "Literal Coercion").

There is no sign inside a literal (`-0xFF` is `-(0xFF)`); a leading `-` is unary minus, and only the *exponent* may carry a `+`/`-` sign. There are no other suffixes beyond `f`/`F`/`m`/`M`/`b`/`B` (no `d`/`D`, no other integer-width suffixes).

## 2.2 String literals and escapes

A string literal is delimited by `"`. It may not span a line — reaching a newline or end-of-file before the closing quote is a lexer error (`MFB_LEX_UNTERMINATED_STRING`). Inside a string, `\` introduces an escape. The lexer recognizes these escapes:

| Escape | Produces |
|--------|----------|
| `\"`   | `"` (U+0022) |
| `\\`   | `\` (U+005C) |
| `\n`   | line feed (U+000A) |
| `\t`   | tab (U+0009) |
| `\r`   | carriage return (U+000D) |
| `\0`   | NUL (U+0000) |
| `\u{HEX}` | the Unicode scalar with that hex codepoint |

`\u{HEX}` takes 1–6 hex digits between the braces (case-insensitive) and produces the single Unicode scalar with that codepoint, so `"\u{41}"` is `A` and `"\u{1F600}"` is 😀 (a 4-byte UTF-8 sequence). A malformed `\u{...}` escape — a missing `{`, no digits, more than 6 digits, an out-of-range magnitude, a missing closing `}` (including a newline or the closing `"` reached first), or a value that is not a Unicode scalar (a surrogate `U+D800..U+DFFF` or a codepoint above `U+10FFFF`) — is a lexer error (`MFB_LEX_INVALID_UNICODE_ESCAPE`). There is no `\xNN` two-digit-hex or fixed-width `\U########` form, and `\0` is exactly one NUL — a following digit is a literal digit, not an octal escape.

A `\` immediately before a newline is **not** a line continuation — no in-string continuation exists — and is the same lexer error as a bare newline (`MFB_LEX_UNTERMINATED_STRING`). A `\` at end-of-file is likewise unterminated.

## 2.3 Scalar literals

A **scalar literal** is delimited by backticks and holds exactly one Unicode scalar: `` `A` ``, `` `中` ``, `` `😀` ``. It lexes to the `Scalar` type (`mfb spec language types` §4.1). The backtick is otherwise unused in the grammar, so introducing it disturbs nothing — in particular the line-comment character `'` is unchanged, and `` `'` `` is simply the apostrophe scalar. The one scalar may be a raw source scalar or an escape, reusing the string-escape machinery: `` `\n` ``, `` `\t` ``, `` `\r` ``, `` `\0` ``, `` `\\` ``, the backtick escape `` `\`` ``, and `` `\u{HEX}` `` (1–6 hex digits, e.g. `` `\u{1F600}` `` is 😀). A `\u{...}` naming a surrogate or a value above `U+10FFFF` is `MFB_LEX_INVALID_UNICODE_ESCAPE`, exactly as in a string. An **empty** literal `` `` `` is `TYPE_SCALAR_LITERAL_EMPTY`; **more than one** scalar before the close (`` `ab` ``) is `TYPE_SCALAR_LITERAL_TOO_MANY`; an unterminated literal (newline or end-of-file before the closing backtick) or an unknown escape (`` `\q` ``) is `TYPE_SCALAR_LITERAL_INVALID`. [[src/lexer/literals.rs:lex_scalar]]

For **any other string** escape, the lexer drops the backslash and keeps the following character verbatim: `"\q"` lexes to `q`. Escape handling is identical in every lexing mode — there is a single `lex_string` routine, so internal/source-package lexing decodes `\r`, `\0`, and `\u{...}` exactly as ordinary lexing does.

MFBASIC string operations use the explicit byte length and preserve embedded NUL (`\0`) payloads. Boundary behavior is member-specific: `fs::open`/`openFile` reject embedded NUL paths, and `process::spawn`/`process::shell` reject (`ErrInvalidArgument`, before any child exists) a NUL in an argv element, the shell command, the working directory or an environment name or value, while native `LINK` `CString` marshaling copies the bytes without that check and a C string reader sees only the prefix. [[src/codegen/builtins/fs/gen_shared.rs:emit_cstring_copy]] [[src/codegen/builtins/process/gen_shared.rs:emit_reject_nul_in_list]] [[src/codegen/builtins/process/gen_shared.rs:emit_reject_nul_in_string]] [[src/codegen/builtins/process/gen_shared.rs:emit_validate_env_map]] [[src/codegen/link/thunk/link_thunk/value_marshal.rs:emit_copy_string_to_cstring]]

## 2.4 `DOC` blocks

A `DOC` keyword at the start of a statement begins a documentation block whose body is captured **verbatim** as a single token, not tokenized as code, up to a matching `END DOC` line (`EXAMPLE`/`END EXAMPLE` regions inside the block are tracked so an `END DOC` inside an example is not treated as the terminator). The `DOC` keyword line may carry only whitespace-separated attribute words (e.g. `DOC INTERNAL`); if it carries anything else (`DOC = 1`, `DOC(x)`), the lexer rolls back and treats `DOC` as an ordinary identifier. An unterminated block reports `DOC_UNTERMINATED`. The full `DOC` surface and rendering are specified in §21.

## 2.5 Internal-file lexing and the `#` sigil

The lexer has an *internal* mode, selected when it lexes a file that ships as part of a built-in package's implementation (`lex_with(path, source, internal: true)`). In this mode, after an identifier is read but before it is classified, a **leading `__`** is rewritten to the reserved sigil `#`: `__json_parse` becomes `#json_parse`. (Keywords never carry a `__` prefix, so this only ever affects names; public package names with no `__` prefix — like the type `Json` — pass through untouched.)

Because `#` is rejected in every user identifier (§2.1 lists it as reserved), a user can never *author* a name containing the sigil. The internal rewrite is therefore unforgeable: an internalized name like `#json_parse` cannot collide with, or be shadowed by, anything a user writes. The sigil survives through the AST and IR and is mapped to a reserved native-symbol namespace at code generation; user-facing diagnostics map it back to the readable `__` form so the sigil never leaks into error messages. The full mechanism — internalization, sigil round-tripping, and the native-symbol mapping — is specified separately. [[src/lexer/mod.rs:lex_with]] [[src/internal_name.rs:internalize]]

## 2.6 Newlines inside brackets

The lexer keeps a stack of the `(`, `[` and `{` tokens it has not yet seen closed. While that stack is non-empty a newline is skipped like other whitespace — no `Newline` token is emitted — so the statement continues on the next line. This is the whole rule: it is lexical, not tied to any construct, so it applies equally to list, map and set literals, record constructors (`Type[ … ]`, positional or `name :=`), `WITH r { … }` updates, call arguments, parameter lists (`FUNC`, `LAMBDA`, function types, `LINK` ABI slot lists) and parenthesized expressions. The token stream for a bracket written across lines is the stream for the same bracket on one line, so the parsed program — and every value it computes — is identical. [[src/lexer/mod.rs:lex_newline]] [[src/lexer/mod.rs:OpenBracket]]

- **What counts.** Only bracket *tokens* move the depth: a bracket inside a string literal, a scalar literal or a `'` comment is part of that token or comment and does not. A closer pops the innermost opener whatever its kind; a mismatched pair (`f(a]`) or a closer with nothing open is left to the parser, which reports it at the closer. [[src/lexer/mod.rs:close_bracket]]
- **Comments and blank lines.** A `'` comment may end any line inside a bracket, and blank or comment-only lines may sit between elements; both are ignored. `REM` begins a comment only at the start of a *statement* (§2), and a line inside a bracket is not one, so there a line-leading `REM` is an identifier. A `DOC` block is likewise recognized only at the start of a line that begins a statement (§2.4).
- **`_` still works.** A trailing `_` inside a bracket joins the next line exactly as outside one; it is simply unnecessary there.
- **Commas.** Because the newline vanishes, a comma may end a line or begin the next one (`"A"⏎, "B"` is `"A", "B"`). The parser additionally accepts one trailing comma before the closer of every comma-separated bracketed list — `[1, 2,]`, `f(a, b,)`, `Pt[x := 1,]`, `Map OF K TO V { k := v, }`, `Set OF T { e, }`, `WITH r { f := v, }`, `FUNC f(a AS Integer,)`, `FUNC(Integer,) AS T` — on one line or several. A comma with no element before it (`[,]`, `[, 1]`) or a doubled comma (`[1,, 2]`) is still a parse error. [[src/ast/expr/mod.rs:parse_list_literal]] [[src/ast/expr/mod.rs:parse_argument_list]] [[src/ast/items.rs:parse_params]]

**Unclosed brackets** are reported at the **opening** bracket with `MFB_LEX_UNCLOSED_BRACKET` (`1-101-0006`), in two situations: [[src/lexer/mod.rs:report_unclosed_brackets]]

1. **End of file** with brackets still open: one diagnostic per open bracket, each at its opener ("`[` is never closed: the end of the file was reached before its closing `]`").
2. **A statement-only keyword starts a line** while brackets are open. Every line inside a bracket holds part of an expression, type or parameter list, so a line whose first word is a keyword that can only begin a statement, block clause or declaration proves the bracket was left open. Those keywords are `CASE CONTINUE DO EACH ELSE ELSEIF END ENUM EXIT EXPORT FAIL FOR IF IMPORT LET LOOP MATCH NEXT PRIVATE PROPAGATE PUBLIC RECOVER RETURN STEP TESTING THEN TRAP TYPE UNION UNTIL WHEN WHILE`. Keywords that can legitimately begin a line inside a bracket — `FUNC`/`ISOLATED` (function types), `MUT`/`RES` (parameters and `RES` value types), `WITH`, `LAMBDA`, `NOT`, `AND`/`OR`/`XOR`/`DIV`/`MOD`, `TRUE`/`FALSE`/`NOTHING`, `AS`, `TO`, `IN` — do not end the run. Every open bracket is reported at its opener, naming the keyword and its line; the stack is then cleared and the newline before that line separates statements as usual, so the rest of the file is lexed normally (and further unclosed brackets are reported too) instead of being swallowed into one statement. [[src/lexer/mod.rs:begins_statement_only]]

Either way the file fails at the lexer and is not parsed, so no parser diagnostics for it are added on top of the unclosed-bracket reports. [[src/ast/manifest.rs:parse_source_with]] `mfb fmt` applies the same depth rule and the same keyword test, so its logical lines match the lexer's statements (`./mfb spec tooling fmt`).

## See Also

* ./mfb spec architecture internal-naming — the full internalization mechanism: `__`→`#` rewrite, sigil round-tripping, and the reserved native-symbol mapping.
* ./mfb spec language grammar — the bracketed lists whose trailing comma §2.6 permits
* ./mfb spec tooling fmt — how the formatter keeps multi-line bracket layouts and moves leading commas
* ./mfb spec architecture native — the reserved `_mfb_ifn_…` native-symbol namespace that internalized `#` names lower to.
