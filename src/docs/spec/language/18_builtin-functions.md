# 18. Built-in Functions

There are exactly **two scoping tiers** of built-in. This section is about the
**language-level always-in-scope** tier; the import-gated standard packages are
catalogued only for orientation (their full surface lives in their own
documentation, e.g. `mfb man <package>`).

## 18.1 Always-in-scope general built-ins

These **eighteen** names are the *only* callables a program may use with no
`IMPORT` and no package qualifier. The resolver treats exactly this set as
always-in-scope unqualified callables, whitelisting exactly the general built-in set: [[src/resolver/resolution/body.rs:resolve_callable]] [[src/codegen/builtins/general/mod.rs:is_general_call]]

| Name | Arity | Result | Accepted argument types |
| --- | --- | --- | --- |
| `error(code, message)` | 2 | `Error` | `(Integer, String)` — builds the read-only `Error` record |
| `len(value)` | 1 | `Integer` | `String`, `List OF T`, `Set OF T`, `Map OF K TO V` |
| `typeName(value)` | 1 | `String` | any `T` (never reads the value); an enum member literal `Color.Green` is of type `Color`, so `typeName(Color.Green)` is `"Color"`; an instance of a template is spelled as the source writes it, at any depth and at every `-O` level (`Box OF Integer`, `Duo OF (Integer, String)`, `List OF Box OF String`), never as the compiler's mangled symbol [[src/codegen/memory/data/data_objects/static_names.rs:type_name_spelling]] |
| `toString(value[, precision])` | 1–2 | `String` | `Integer`/`Float`/`Fixed`/`Money`/`Boolean`/`String`/`Byte`/`Scalar`/`List OF Byte` (decoded as UTF-8), any enum (the bare member name); optional `Integer` `precision` (alias `decimals`, default 2) in 0..32 for `Float`/`Fixed`/`Money` — a constant outside it is `TYPE_ARGUMENT_OUT_OF_RANGE`, any other value outside it raises `ErrInvalidArgument` at the call [[src/codegen/builtins/general/mod.rs:argument_range]] [[src/codegen/string/repr/builder_strings/to_string.rs:emit_argument_range_check]] |
| `toInteger(value[, base])` | 1–2 | `Integer` | `String`, `Byte`, `Float`, `Fixed`, `Money`, `Scalar`, any enum (the member's 0-based declaration index; infallible); optional `Integer` `base` (2–36) for `String` radix parsing |
| `toFloat(value)` | 1 | `Float` | `String`, `Integer`, `Fixed`, `Money` |
| `toFixed(value)` | 1 | `Fixed` | `String`, `Integer`, `Float`, `Money` |
| `toByte(value)` | 1 | `Byte` | `Integer`, `Money`, `Scalar` |
| `toMoney(value)` | 1 | `Money` | `String`, `Integer`, `Float`, `Fixed`, `Byte` |
| `toScalar(value)` | 1 | `Scalar` | `Integer` code point, one-scalar `String`, `Byte` |
| `isNumeric(value)` | 1 | `Boolean` | `String` |
| `isEven(value)` / `isOdd(value)` | 1 | `Boolean` | `Integer` |
| `isPositive` / `isNegative` / `isZero` | 1 | `Boolean` | `Integer`, `Float`, `Fixed` |
| `isEmpty(value)` / `isNotEmpty(value)` | 1 | `Boolean` | `String`, `List OF T`, `Set OF T`, `Map OF K TO V` |

> `toString` of a `Fixed` renders `precision` places (default 2) of the exact
> Q32.32 value rounded half away from zero, at every precision 0..32: the digits
> are the exact binary fraction's (a Q32.32 fraction has at most 32 decimal
> digits, so 32 places is the exact value), and the place after the last one
> decides the rounding against the true half, not a pre-rounding bias. `1.005F`
> is stored as `1.004999999888241291046142578125`, so `toString(1.005F)` is
> `1.00`; `toString(toFixed(1) / toFixed(3), 10)` is `0.3333333333`; the exact
> tie `0.125F` is `0.13`. The rounding is applied to the unsigned magnitude, so it
> holds at every magnitude including the range ends: `toString(2147483647.996F)`
> is `2147483648.00`. A folded constant renders identically: the fold and the
> emitted renderer run the same algorithm (scan the digits to find the remainder,
> carry into the integer part when every digit is 9, else add one to the last
> digit). A `Fixed` literal whose spelling is not exact draws the warning
> `TYPE_FIXED_LITERAL_INEXACT`.
> [[src/codegen/string/repr/builder_strings/numeric_text.rs:emit_fixed_to_string_value]]
> [[src/numeric.rs:fixed_to_string_text]]
>
> The Integer conversion is named `toInteger`, after the type it produces, like every
> other `to*` conversion; `toInt` is not a builtin name, so a call to it is
> `SYMBOL_UNKNOWN_IDENTIFIER` like any undeclared name. [[src/codegen/builtins/general/mod.rs:TO_INTEGER]]
>
> String concatenation `&` is a
> binary **operator**, not a built-in
> function — it is not in this set. [[src/lexer/mod.rs:TokenKind]]
>
> The `is*` predicates are lowered **inline** at a direct call site and **out of
> line** where one is named as a function value, [[src/codegen/builtins/general/mod.rs:builtin_function_id]] so they may be passed as a
> predicate anywhere an ordinary `FUNC` may be. The inlining is an optimization,
> not a restriction on the surface. A value-position reference resolves against
> the type **expected** at that position — a `FUNC(T) AS Boolean` annotation, or
> the element type a higher-order call has already bound — because a bare name
> such as `isPositive` is defined over `Integer`, `Float` and `Fixed` and the
> reference alone does not choose one.

**Raise sets.** Each general built-in's `errors` — the Errors table of
`mfb man general <name>` — is the union of what its overloads raise, measured by
lowering one call per overload on every backend, which also
pins each overload's own set. [[src/codegen/builtins/tests/general_declared_errors.rs:OVERLOADS]] `toString` raises `ErrOutOfMemory` on every form
(it always builds a new `String`) and `ErrEncoding` only on `List OF Byte`;
`toInteger` raises `ErrInvalidFormat`/`ErrOverflow` on its `String` forms,
`ErrOverflow` on `Float`, and nothing on `Fixed`, `Money`, `Byte`, `Scalar` or an
enum; `error` raises `ErrOutOfMemory` (building the record), never anything about
its arguments; `toFixed` raises `ErrOverflow` on every numeric source and
`ErrInvalidFormat`/`ErrOverflow` on `String`; `toMoney` raises `ErrOverflow` on
`Integer`/`Float` and `ErrInvalidFormat`/`ErrOverflow` on `String`, and nothing on
`Fixed` (always below ±2³¹) or `Byte`; `len`, `typeName` and the `is*` predicates
raise nothing. A `Float` argument of `toInteger`, `toFixed`, `toMoney`, `isZero`,
`isPositive` or `isNegative` is an observation boundary like any call argument
(./mfb spec language types), so a non-finite arithmetic argument fails with
`ErrFloatOverflow`/`ErrFloatNaN` at the call and never reaches the conversion —
which is why no `Float` overload lists `ErrInvalidFormat` (bug-807; before it,
`toInteger(1.0 / 0.0)` reported `ErrInvalidFormat` and `isNegative(0.0 / 0.0)`
answered `TRUE`). [[src/codegen/engine/convert/builder_conversions/to_int.rs:lower_to_int]]

All eighteen except `error` are **overridable** (see §18.3). Every other built-in
member named below lives in an **import-gated standard package** and is *not*
in scope without its `IMPORT`. The package set the resolver recognizes is fixed:
`app`, `astrings`, `audio`, `big`, `bits`, `canvas`, `collections`, `color`, `compress`,
`crypto`, `csv`, `datetime`, `encoding`, `errorCode`, `fs`, `http`, `io`, `json`, `math`,
`money`, `net`, `os`, `process`, `regex`, `strings`, `tcp`, `term`, `thread`,
`tls`, `udp`, `vector`. [[src/codegen/builtins/mod.rs:is_builtin_import]] A bare unqualified `find`, `get`, `append`, `print`,
… is a `SYMBOL_UNKNOWN_IDENTIFIER` error; a qualified `io::print` without
`IMPORT io` is a `SYMBOL_UNKNOWN_IMPORT` error. The `app` and `canvas` packages
are additionally gated to `--app` builds: importing either in a plain console
build is a compile-time error.

## 18.2 Import-gated standard packages (orientation only)

Each row requires the named `IMPORT`. (`find`/`mid`/`replace` and the
collection accessors share resolver logic but are
reached only through their `strings::`/`collections::` qualifiers — never as
bare names.) [[src/codegen/builtins/general/mod.rs]] The member lists below are **non-exhaustive orientation
snapshots**: each package's authoritative surface is its own call matcher
(and the rendered `mfb man <package>` pages). Where a package's full set is
large, only a representative subset is shown.

**Argument types.** Every package member's call is checked against its registry
overloads by strict matching; `TYPE_CALL_ARGUMENT_MISMATCH` when no overload
accepts the arguments. A parameter naming a built-in value type is a nominal
identity, exactly as for a user function: a **record** or **enum** parameter
accepts only that type (`datetime::toMillis` takes a `datetime::Instant`, so a
`datetime::DateTime`, a `datetime::Duration` or a user `TYPE Instant` is
rejected), and a **union** parameter accepts the union or any of its variants,
transitively (`json::stringify(json::JsonStr["hi"])`). A resource parameter
accepts its own base resource, `STATE` ignored. The same rule holds for the
nominal leaves of a callback parameter's `FUNC` type, which the registry
package-qualifies like any other signature type. A nominal the registry does not
declare (`Scalar`, `AttributedString`, the only two a parameter names) is an
identity too: `io::print`'s and `io::write`'s `AttributedString` overload and every
`astrings::` member accept only an `AttributedString`, so a `Scalar`, a record, a
union, an enum, a `List` or an `Error` argument is `TYPE_CALL_ARGUMENT_MISMATCH`.
Overload dispatch and return inference stay coarse; only argument validation is
strict.
[[src/codegen/registry/unify.rs:leaf_matches]] [[src/codegen/registry/unify.rs:value_type_accepts]]
[[src/codegen/registry/qualify.rs:qualify_type_leaves_inner]] [[src/codegen/builtins/mod.rs:checks_call_arguments]]
The general (unqualified) built-ins are matched against one table of accepted
argument lists per member, and the `TYPE_CALL_ARGUMENT_MISMATCH` message renders the
same table — each list, an optional argument in brackets, joined with "or" (`toString`:
"expected Integer, Float[, Byte], Fixed[, Byte], Money[, Byte], Boolean, String, Byte,
Scalar, AttributedString, List OF Byte, or an enum") — so it names exactly what the call
accepts. `error`'s one list is in the same table, so a mismatched `error(...)` says
"expected Integer, String".
[[src/codegen/builtins/general/mod.rs:signature]] [[src/codegen/builtins/general/mod.rs:expected_arguments]] [[src/codegen/builtins/general/mod.rs:resolve_call]]

Terminal and standard-stream I/O (`IMPORT io`): `io::print`, `io::write`, `io::printError`, `io::writeError`, `io::flush`, `io::isBuffered`, `io::setBuffered`, `io::input`, `io::readLine`, `io::readRaw`, `io::readScalar`, `io::readGrapheme`, `io::readKey`, `io::isInputTerminal`, `io::isOutputTerminal`, `io::isErrorTerminal`. [[src/codegen/builtins/io/mod.rs:register]]

Unbuffered `io::print` and `io::printError` issue one call as one `write` whenever the line is at most 2047 bytes: the text and its line feed are copied side by side into a staging buffer in the helper's frame and written by the one loop (which still resumes a short write and retries `EINTR`). Another thread's write therefore cannot land between a line and its newline, and a pipe takes a line up to its atomic-write size whole. A longer line is written as its text and then its line feed. Buffered mode (`io::setBuffered(TRUE)`) appends both to the per-thread buffer and is unchanged. [[src/codegen/builtins/io/gen_write_family.rs:emit_fd_write_all]] [[src/codegen/builtins/io/gen_write_family.rs:FD_WRITE_STAGE_BYTES]]

Structured terminal / TUI control (`IMPORT term`): `term::on`, `term::off`, `term::isOn`, `term::setForeground`, `term::setBackground`, `term::setBold`, `term::setUnderline`, `term::showCursor`, `term::hideCursor`, `term::clear`, `term::sync`, `term::moveTo`, `term::drawHLine`, `term::drawVLine`, `term::drawBox`, `term::fillRect`, `term::drawText`, `term::drawGlyph`, `term::getForeground`, `term::getBackground`, `term::getBold`, `term::getUnderline`, `term::terminalSize`, `term::didResize`, `term::enableMouse`, `term::pollMouse`. [[src/codegen/builtins/term/mod.rs:register]] `term::sync` is the only operation that presents a frame. Every positioned member takes its coordinates **row before column** (`term::moveTo(row, column)`, `term::drawText(row, column, text)`, `term::drawBox(line, rowA, columnA, rowB, columnB)`, …); the surface is measured in character cells, never pixels (see `mfb spec app term-backend`). The mouse surface is **opt-in**: `term::enableMouse(enabled AS Boolean)` asks the terminal to report mouse activity and `term::pollMouse() AS term::MouseEvent` takes the next event it reported, never blocking — with nothing pending it reports `term::MouseKind.None`, which is also what every call reports before `enableMouse(TRUE)` and on a terminal that does not report mouse activity at all. `term::MouseEvent` carries `kind` (`term::MouseKind`), `button` (`term::MouseButton`), the `row`/`column` cell, and the `shift`/`ctrl`/`alt` modifier flags; `None` is the **first** variant of both enums, so the zero record reads as "nothing pending". `canvas::enableMouse`/`canvas::pollMouse` mirror them for the pixel surface, with a `position AS vector::Float2` in place of `row`/`column` and one more field, `overID AS String` — the id path of the topmost drawn item under that pixel (`mfb spec app canvas`, *Hit-testing*), for which `canvas::pollMouse` is MFBASIC over a native `canvas::pollMouseRaw` that returns the event with `overID` empty; the two packages carry independent type sets because `term::` requires `Mode.Console` and `canvas::` requires `Mode.Canvas`, so a canvas program never has to `IMPORT term`. [[src/codegen/builtins/canvas/mod.rs:register]]
Filesystem and file I/O (`IMPORT fs`): `fs::fileExists`, `fs::directoryExists`, `fs::exists`, `fs::readBytes`, `fs::readText`, `fs::writeBytes`, `fs::writeText`, `fs::writeBytesAtomic`, `fs::writeTextAtomic`, `fs::appendBytes`, `fs::appendText`, `fs::open`, `fs::openFile`, `fs::openFileNoFollow`, `fs::createTempFile`, `fs::tempDirectory`, `fs::readLine`, `fs::readAll`, `fs::readAllBytes`, `fs::readBytesAt`, `fs::size`, `fs::writeAll`, `fs::writeAllBytes`, `fs::setBuffered`, `fs::isBuffered`, `fs::flush`, `fs::close`, `fs::eof`, `fs::canonicalPath`, `fs::isWithin`, `fs::pathJoin`, `fs::pathDirName`, `fs::pathBaseName`, `fs::pathExtension`, `fs::pathNormalize`, `fs::deleteFile`, `fs::createDirectory`, `fs::createDirectories`, `fs::deleteDirectory`, `fs::listDirectory`, `fs::currentDirectory`, `fs::setCurrentDirectory`.
Process environment and introspection (`IMPORT os`): `os::getEnv`, `os::getEnvOr`, `os::hasEnv`, `os::setEnv`, `os::unsetEnv`, `os::environ`, `os::args`, `os::name`, `os::arch`, `os::pid`, `os::cpuCount`, `os::hostName`, `os::userName`, `os::executablePath`, `os::sleep`, and the path family `os::appResourcePath`, `os::appDataPath`, `os::appCachePath`, `os::userHomePath`, `os::userDocumentsPath` (each `(relative = "") AS String`; see `mfb spec stdlib os`). [[src/codegen/builtins/os/mod.rs:register]] `os::getEnv` raises `ErrNotFound` for an unset variable; `os::getEnvOr`/`os::hasEnv` are the non-raising alternatives; `os::environ` returns a `Map OF String TO String` snapshot of the live environment. The introspection calls are nullary and read-only: `os::args` is a `List OF String` of the arguments after the program name; `os::name`/`os::arch` are build-target constants; `os::hostName`/`os::userName`/`os::executablePath` raise `ErrUnsupported` if the host lookup fails.
Network (`IMPORT net`, `IMPORT tcp`, `IMPORT udp`, `IMPORT tls`): `net::lookup`, `net::ping`, `net::toUrl`, `net::percentDecode`, `net::parseQuery`; [[src/codegen/builtins/net/mod.rs:register]] `tcp::connect`, `tcp::listen`, `tcp::accept`, `tcp::read`, `tcp::write`, `tcp::poll`, `tcp::close`, `tcp::localAddress`, `tcp::remoteAddress`, `tcp::setReadTimeout`, `tcp::setWriteTimeout`; [[src/codegen/builtins/tcp/mod.rs:register]] `udp::bind`, `udp::send`, `udp::receive`, `udp::poll`, `udp::close`, `udp::localAddress`, `udp::setReadTimeout`, `udp::setWriteTimeout`; [[src/codegen/builtins/udp/mod.rs:register]] `tls::connect`, `tls::listen`, `tls::accept`, `tls::read`, `tls::write`, `tls::poll`, `tls::close`, `tls::localAddress`, `tls::remoteAddress`, `tls::setReadTimeout`, `tls::setWriteTimeout` (the additional `tls::closeListener` member is an internal listener-close dispatch target, not a user-callable surface — `tls::close` over a `tls::Listener` rewrites to it during IR lowering). [[src/codegen/builtins/tls/mod.rs:register]] `read` returns bytes and `write` also accepts a `String` overload. There is no `tls::wrap` member; TLS connections are created through `tls::connect` or `tls::accept`.
Strings (`IMPORT strings`, representative subset — full set in the strings call matcher [[src/codegen/registry/mod.rs:is_member]]): `strings::find`, `strings::mid`, `strings::replace`, `strings::trim`, `strings::trimStart`, `strings::trimEnd`, `strings::trimChars`, `strings::upper`, `strings::lower`, `strings::caseFold`, `strings::normalizeNfc`, `strings::graphemes`, `strings::graphemeAt`, `strings::graphemesCount`, `strings::startsWith`, `strings::endsWith`, `strings::startsWithAny`, `strings::endsWithAny`, `strings::stripPrefix`, `strings::stripSuffix`, `strings::contains`, `strings::count`, `strings::left`, `strings::right`, `strings::repeat`, `strings::padLeft`, `strings::padRight`, `strings::split`, `strings::join`, `strings::byteLen`. (`len`, `toString`, `toInteger`, `toFloat`, `toFixed`, `toByte`, `isNumeric` are general always-in-scope built-ins, §18.1; `&` is the concatenation operator.)
Regex (`IMPORT regex`): `regex::match`, `regex::find`, `regex::findAll`, `regex::findMatch`, `regex::findAllMatches`, `regex::replace`. The last two return the package's only exported types, `regex::MatchInfo` and `regex::Group`, carrying each match's span, its text and its capture groups; the index-only `find`/`findAll` locate the same matches.
Collections (`IMPORT collections`): the native accessors `collections::forEach`, `collections::transform`, `collections::filter`, `collections::reduce`, `collections::sum`, `collections::get`, `collections::getOr`, `collections::find`, `collections::mid`, `collections::replace`, `collections::set`, `collections::append`, `collections::prepend`, `collections::insert`, `collections::removeAt`, `collections::removeKey`, `collections::keys`, `collections::values`, `collections::hasKey`, `collections::contains`, [[src/codegen/builtins/collections/mod.rs:register]] plus the MFBASIC-source generics `collections::sort`, `sortBy`, `take`, `drop`, `reduceRight`, `any`, `all`, `findIndex`, `findLastIndex`, `groupBy`, `mapValues`, `flatten`, `zip`, `chunks`, `window`, `distinct`, `merge`, `partition`. (`len` of a `List`/`Map` is the general built-in, §18.1.)
Threads (`IMPORT thread`) [[src/codegen/builtins/thread/mod.rs:is_thread_call]]: `thread::start`, `thread::isRunning`, `thread::waitFor`, `thread::cancel`, `thread::send`, `thread::poll`, `thread::receive`, `thread::isCancelled`, and the resource/value transfer-plane members `thread::transfer` and `thread::accept`. Internal transfer dispatch names are not public members.
Math (`IMPORT math`): the call members `math::abs`, `math::min`, `math::max`, `math::clamp`, `math::floor`, `math::ceil`, `math::round`, `math::sqrt`, `math::pow`, `math::exp`, `math::log`, `math::log10`, `math::sin`, `math::cos`, `math::tan`, `math::asin`, `math::acos`, `math::atan`, `math::atan2`, `math::rand`, `math::seed`, [[src/codegen/builtins/math/mod.rs:is_math_call]] and the compile-time constants `math::pi`, `math::piFixed`, `math::e`, `math::eFixed` (which fold to literals like the `errorCode::Err*` registry — not callables). [[src/codegen/builtins/math/mod.rs:is_math_constant]]

**Array (SIMD) overloads.** Most `math::` members also accept a homogeneous numeric **list** and return a freshly allocated list, using the target's vector lowering where available (`./mfb spec architecture math-kernels`). Selection is by argument type (a `List OF …` argument picks the array overload):

| Member | Array overload(s) | Per-lane error |
|---|---|---|
| `abs` | `Integer[]→Integer[]`, `Fixed[]→Fixed[]`, `Float[]→Float[]` | `ErrOverflow` (Integer/Fixed min value) |
| `floor`/`ceil`/`round` | `Float[]→Integer[]`, `Fixed[]→Integer[]` | `ErrOverflow` (Float out of `Integer` range) |
| `min`/`max` | `(T[],T[])→T[]` for `T∈{Integer,Float,Fixed}` | `ErrInvalidArgument` (lengths differ) |
| `clamp` | `(T[],T,T)→T[]` for `T∈{Integer,Float,Fixed}` | `ErrInvalidArgument` (low > high) |
| `sqrt` | `Float[]→Float[]`, `Fixed[]→Fixed[]` | negative lane → `ErrFloatDomain` (Float) / `ErrInvalidArgument` (Fixed) |
| `log`/`log10` | `Float[]→Float[]`, `Fixed[]→Fixed[]` | lane ≤ 0 → `ErrFloatDomain` (Float) / `ErrInvalidArgument` (Fixed) |
| `exp` | `Float[]→Float[]` | `ErrFloatInf` (overflow), `ErrFloatNaN` (NaN input) |
| `sin`/`cos`/`tan`/`atan` | `Float[]→Float[]` | `ErrFloatNaN` (NaN result) |
| `asin`/`acos` | `Float[]→Float[]` | lane outside `[-1,1]` → `ErrFloatDomain` |
| `pow`/`atan2` | `(Float[],Float[])→Float[]` | `ErrInvalidArgument` (lengths differ), `ErrFloatNaN` (NaN result) |

The per-lane error codes deliberately match the scalar `math::` overloads (the
`mfb man math` pages): the `Float` overloads use the float-specific
`ErrFloatDomain`/`ErrFloatInf`/`ErrFloatNaN`, and `Fixed` uses `ErrInvalidArgument`,
so `math::f(x)` and `math::f([x])[0]` fail identically.

Scalar and list overloads share the in-tree math kernels. Their numerical
accuracy, range reduction, target lowering, and failure contracts are specified
in `./mfb spec architecture math-kernels`; a list result is discarded if a lane
fails. [[src/codegen/builtins/vector/builder_simd_float_math/trig_reduction.rs:emit_rem_pio2_large_lane]]

JSON (`IMPORT json`): `json::parse`, `json::stringify`, `json::get`, `json::getOr`.
Error codes (`IMPORT errorCode`): `errorCode::ErrInvalidArgument`, `errorCode::ErrNotFound`, and the other constants listed in the built-in error-code registry. These are compile-time `Integer` constants, not callables. [[src/codegen/builtins/errorcode/mod.rs]]

> CSV (`IMPORT csv`), HTTP (`IMPORT http`), and datetime (`IMPORT datetime`)
> are additional import-gated packages; see their own documentation.

Fallible built-ins (`fs::openFile`, `toInteger`, `collections::get`, …) can fail and auto-propagate like any call.

## 18.3 Overriding general built-ins

The **general (unqualified) built-ins** — `toString`, `len`, `typeName`, the `to*` conversions (`toInteger`, `toFloat`, `toFixed`, `toByte`), and the `is*` predicates (`isNumeric`, `isEven`, `isOdd`, `isPositive`, `isNegative`, `isZero`, `isEmpty`, `isNotEmpty`) — are **overridable**: a program or package may declare, e.g., `FUNC toString(value AS Point) AS String` or `FUNC len(value AS Grid) AS Integer`, and a plain `toString(p)` / `len(g)` call binds to that declaration when its argument types match. Resolution is **gap-fill**: the scalar/collection built-in stays authoritative for the types it already supports (a user overload can never shadow `toString(42)`), and an override is consulted only when the built-in rejects the argument types. The override is selected by argument type like any overload. Enums are among the types the built-in `toInteger` and `toString` support, so a `toInteger` or `toString` override over an enum is never selected. A built-in **package**'s override (`toString(color::Color)`, `toString(net::Url)`, the nine `toString(vector::VecN)` renderers) is keyed by that type's package-qualified identity, so it is never selected for a user type that merely shares its bare name: a program's own `TYPE Color` is a `TYPE_CALL_ARGUMENT_MISMATCH` at the call, exactly as a `TYPE Colour` is. [[src/codegen/registry/lookup.rs:general_override_target]] The reverse holds too: a program's own top-level `ENUM` (or other type) named like a package's record never changes how the package-qualified value is classified, so beside an `ENUM Color` the general built-ins still see `color::Color` as the package's record — `toString(color::rgb(1, 2, 3))` takes the package's override and prints `#010203ff`, and `toInteger` of it is the argument mismatch it is beside any other enum name. [[src/ir/lower/mod.rs:TypeIndex]] [[src/ir/shape/mod.rs:ShapeKinds]] `error` is **not** overridable — it is a reserved primitive that builds the read-only `Error` record (`FUNC error(…)` is a `SYMBOL_RESERVED_BUILTIN_NAME` error).

Implementation: every general name except `error` is overridable; [[src/codegen/builtins/general/mod.rs:is_overridable]] the gap-fill routing consults a user
override **only** when the built-in's own resolution rejects the argument
types, so a user overload can never shadow a type the built-in already handles. [[src/monomorph/lower/resolve.rs:resolve_general_builtin_override]]
`toInteger` accepts an enum argument through the resolver's kind oracle, [[src/codegen/builtins/general/mod.rs:resolve_call]]
and lowers it to a register move of the value, which already is the member's
0-based declaration index. [[src/codegen/engine/convert/builder_conversions/to_int.rs:lower_to_int]]
`toString` of an enum selects the member's name by comparing that index against
each member in declaration order, and returns a fresh copy of the name.
[[src/codegen/string/repr/builder_strings/to_string.rs:lower_to_string]] The names become
string data only for an enum a program passes to `toString`, chosen by one
predicate the string pre-pass shares with the lowering's member order.
[[src/codegen/engine/types/type_utils.rs:to_string_enum_members]]
The reserved check covers exactly the set `{ error }`,
enforced when the resolver inserts a function. [[src/codegen/builtins/general/mod.rs:reserved_builtin_name]] [[src/resolver/mod.rs:insert_function]]

## 18.4 Timeout convention

Every built-in that can **wait** takes an optional trailing `timeoutMs AS Integer`
and interprets it **identically**. This is the one normative rule; a family's only
freedom is whether a given function is a *readiness query* or a *producing call*
(defined below). There is no per-package variation in the meaning of the value.

| `timeoutMs` | Meaning | Readiness query returns | Producing call does |
|---|---|---|---|
| omitted | unbounded — block until the event or a terminal condition (closed / cancelled / EOF / OS refusal) | (n/a — waits) | (n/a — waits) |
| `0` | one immediate, non-blocking attempt | current-state value (`FALSE` / `-1`) | the event if already available, else `ErrTimeout` |
| `> 0` | wait up to that many ms, clamped to `2147483647` where the host takes a C `int` | not-ready value on the deadline | `ErrTimeout` on the deadline |
| `< 0` | rejected | `ErrInvalidArgument` (77050002) | `ErrInvalidArgument` (77050002) |

- A **readiness query** has a not-ready value to return (`FALSE` for a
  `Boolean` poll, `-1`, etc.): the scalar `Socket → Boolean` form of `tcp::poll`,
  `udp::poll` and `tls::poll`; `audio::poll`; `process::poll`; `thread::poll`;
  `net::ping`, whose not-ready value is a result with status `PingStatus.Timeout`.
- A **producing call** yields a resource, message, connection, or bytes and has
  no not-ready value, so an unmet deadline is an error: `tcp::accept`,
  `tcp::connect`, the multiplex `List OF RES <pkg>::Socket → <pkg>::Socket` form of
  `tcp::poll`/`udp::poll`/`tls::poll` (which yields the first ready socket),
  `tcp::read`/`write`, `udp::receive`/`send`, `tls::read`/`write`
  (all under a socket read/write timeout), `tls::connect`, `tls::accept`, `audio::read`,
  `thread::send`, `thread::receive`, `thread::transfer`, `thread::accept`,
  `process::send`, `process::sendBytes`.
- **Expiry raises exactly one error, `ErrTimeout` (77050008)**, for every
  producing call. There is no family-specific expiry code.
- The **socket-option setters** `setReadTimeout`/`setWriteTimeout` (on `tcp`,
  `udp` and `tls` alike) bind
  a socket's subsequent read/write deadline rather than waiting themselves: `0`
  makes those operations non-blocking (immediate `ErrTimeout` when not ready),
  `> 0` bounds them, `< 0` is `ErrInvalidArgument`. A fresh socket is unbounded;
  the setter can only bound, so unbounded is not restorable through it.

A **thread wait** (`thread::send`, `thread::receive`, `thread::transfer`,
`thread::accept`, `thread::poll` and a worker's `os::sleep`) turns a positive
`timeoutMs` into the absolute deadline `now + timeoutMs` for the host's timed
condition wait, and clamps the distance to `4611686018427` ms (`2^62` ns, about 146
years). Darwin's `pthread_cond_timedwait` reduces `deadline - now` to a 64-bit
nanosecond count that wraps past `2^64` ns, so before the clamp a `timeoutMs` of
`18446744073710` or `9223372036854776` expired at once on macOS (`ErrTimeout`, `FALSE`,
or a returned sleep). A longer timeout waits the clamped time, which no program
outlives. [[src/codegen/runtime/thread/runtime_helpers_thread/mod.rs:THREAD_TIMEOUT_MAX_MS]]

Omitting the argument is implemented by padding it with the internal
"wait unbounded" sentinel (the `i64::MIN` bit pattern); each family's wait helper
routes that sentinel to its block-forever path and rejects every other negative
value. [[src/codegen/error/constants/error_constants.rs:TIMEOUT_UNBOUNDED_SENTINEL]]

**Conforming functions** (every waiting built-in obeys the table above):
`tcp::connect`, `tcp::accept`, `tcp::poll`, `tcp::read`, `tcp::write`,
`tcp::setReadTimeout`, `tcp::setWriteTimeout`, `udp::poll`, `udp::receive`,
`udp::send`, `udp::setReadTimeout`, `udp::setWriteTimeout`, `tls::connect`,
`tls::accept`, `tls::poll`, `tls::read`, `tls::write`, `tls::setReadTimeout`,
`tls::setWriteTimeout`, `audio::poll`, `audio::read`, `io::input`, `io::readLine`,
`io::readRaw`, `io::readScalar`, `io::readGrapheme`, `io::readKey`,
`thread::send`, `thread::receive`, `thread::transfer`, `thread::accept`,
`thread::poll`, `process::poll` (both forms, `poll(p, timeoutMs?)` and
`poll(p, from, timeoutMs?)`), `process::send`, `process::sendBytes`, `net::ping`
(whose optional `ttl` and `size` follow the timeout).

The wait helpers share one normalization of the value: `route_timeout` sends the
sentinel to the unbounded path and every other negative to the
`ErrInvalidArgument` exit, and `clamp_timeout_to_c_int` bounds a value for a host
call that takes a C `int`. (`audio`'s timed helpers clamp through the same routine;
an omitted timeout selects its untimed helper instead, so they only reject `< 0`.)
[[src/codegen/os/timeout.rs:route_timeout]]
[[src/codegen/os/timeout.rs:clamp_timeout_to_c_int]]

A registry census holds every public member to this section: a parameter that bounds a wait is named `timeoutMs`,
is an `Integer`, is omittable (its own default, or a sibling form without it; the
socket-option setters excepted), has no required parameter after it, pads an
omission with the sentinel, and its member is named in the list above.
`os::sleep(ms)` is a duration, not a bound, and is outside the convention.
[[src/codegen/registry/tests/timeout_convention.rs:every_waiting_member_takes_the_conventional_timeout_ms]]

## 18.5 Index and range convention

Every built-in that names a **position inside a value** — an index into a `List`
or a `String`, or a bound of a range within one — draws that parameter's name
from one vocabulary and gives it one meaning. As with the timeout convention
above, this is normative and there is no per-package variation.

| Shape | Spelling | Meaning |
|---|---|---|
| offset + length | `start` + `count` | begin at `start` and take `count` items |
| a bounded range | `start` + `end`*Noun* | run from `start` to the bound, whose page states whether it is inclusive or exclusive |
| a scan origin | `start` | where a search begins, whether it runs forward or backward |
| a plain quantity | `count`, `length`, `size` | how many, not where — not a position, and not covered by this section |

`end` is a reserved word (`./mfb spec language lexical-structure`), so an
end-of-range parameter cannot be called `end`. It is spelled `end` followed by
the noun for what the bound is: `endIndex` for an index
(`astrings::addAttribute`, `astrings::removeAttribute`, `collections::findLastIndex`,
`regex::Group`, `regex::MatchInfo`), `endTime` for an instant
(`datetime::between`), `endPoint` for a point and `endAngle` for an angle
(`canvas::Gradient`, `canvas::DrawItem`). `stop`, `finish` and `last` are not
used for a range bound. A bound never appears without its `start`; a bare
`start` with no bound is a scan origin. [[src/codegen/registry/tests/mod.rs:range_and_index_parameters_use_the_documented_vocabulary]]

**Inclusivity is a per-member fact, stated on the member's page** — the name
says the parameter is a bound, not which end it stops at.
`astrings::addAttribute`'s `[start, endIndex]` is **inclusive**;
`regex::Group`'s and `regex::MatchInfo`'s is **exclusive**, so
`endIndex - start` is the match length. Both spellings are correct under this
section; a page that leaves the question unanswered is not.

**A negative index is out of range.** Every index and every range bound rejects
a negative value — with `ErrIndexOutOfRange` (`77050001`), or with
`ErrInvalidArgument` (`77050002`) where the member reports a malformed range
rather than a bad position (`astrings::addAttribute`). A negative value is
never an offset from the end of the value, in any built-in: `-1` does not mean
"the last element". This holds for `collections::findIndex`,
`collections::findLastIndex`, `collections::mid`, `collections::get`,
`collections::set`, `collections::insert`, `collections::removeAt`,
`strings::find`, `strings::mid`, `strings::graphemeAt`, `regex::find`,
`regex::findAll`, `regex::count`, `astrings::addAttribute`,
`astrings::removeAttribute` and `astrings::getAttributes` alike.

A member that needs to say "from the end" says it by **omitting** an optional
argument, not by passing a negative one. `collections::findLastIndex(xs, pred)`
scans backward from the last element; `collections::findLastIndex(xs, pred, -1)`
raises `ErrIndexOutOfRange`. (The two forms are separate signatures — see
`./mfb man collections findLastIndex` — because no `Integer` value can mean
"the last element" without also being writable by a caller, which is the `-1`
this rule removes.) [[src/codegen/builtins/collections/func_find_last_index.rs:register]]

## See Also

* ./mfb spec language types — the numeric conversions (`toInteger`/`toFloat`/`toFixed`/…) these built-ins perform
* ./mfb spec language modules-and-packages — the `IMPORT` gating for the standard packages catalogued here
* ./mfb man collections — a representative import-gated package surface
* ./mfb man strings — another representative import-gated package surface
