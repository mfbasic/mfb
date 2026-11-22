# CLI Reference

The complete `mfb` command-line surface: every command, its flags, exit codes,
and the structured output of `pkg info`, plus the terminal-rendering rules shared
by the `spec` and `man` help. This topic owns the reimplementable CLI
detail; the language/architecture specs only mention these commands in passing.

The first argument is the command; `mfb help`, `mfb --help`, `mfb -h`, or no
argument prints the usage block and exits `0`. `mfb --version` (or `-V`) prints
the version/build block and exits `0`. An unknown command prints `error: unknown
command '<cmd>'` followed by the usage block to stderr and exits
`2`.[[src/main.rs:main]]

Every flag longer than one character is spelled `--flag`. The single-dash
spellings of the `build`/`test` flags (`-ast`, `-ir`, `-br`, `-nir`, `-nplan`,
`-nobj`, `-ncode`, `-mir`, `-target`, `-optimize`, `-app`) are accepted aliases of the `--` forms; they parse identically
and are not listed below.[[src/cli/build/mod.rs:from_flag]] The single-character
flags `-q`/`-v` keep their single dash (with `--quiet`/`--verbose` long forms).
The diagnostics quoted in this topic name the legacy single-dash spelling
verbatim, whichever form was typed.

Help is **per command**, not two-tier. The top-level screen groups the commands
and advertises only the common `pkg` (`add`/`update`/`install`/`verify`) and
`repo` (`register`/`auth`) members, and thirteen commands then carry a `--help`
screen of their own: `init`, `init-pkg`, `pkg`, `repo`, `build`, `test`, `fmt`,
`audit`, `info`, `dbg`, `doc`, `man`, and `spec`. Explicit `--help`/`-h` requests select these screens before argument parsing.
Usage failures in dispatch/build/test/audit, and the fmt/doc parsers, print
top-level usage; `pkg`/`repo` errors use the shared command-error renderer.
`man` errors print their error text; `spec` embeds top-level usage for an
unknown option, bare `--all`, or excess positionals, and otherwise prints a
focused error. [[src/cli/spec.rs:show_spec]]
[[src/cli/dispatch.rs:dispatch]] [[src/cli/mod.rs:dispatch_command_error]]
[[src/cli/help.rs:PKG_HELP]] [[src/cli/help.rs:BUILD_HELP]] [[src/cli/help.rs:USAGE]]

## Commands and Exit Codes

Every command dispatches from `main`.[[src/main.rs:main]] Exit codes follow one
convention: **2** for argument/usage errors, **1** for runtime failures, **0** for success. `audit` adds **3**.

**A closed output pipe is never a failure of any command.** Every command writes its
stdout and stderr through one shared helper: when the reader has gone away
(`mfb fmt proj | head -n1`, `mfb build 2>&1 | head`), the output ends quietly, the
command's work runs to completion (every `fmt` file is still rewritten, the build
still finishes), and the exit code is the one the work dictates, never the panic exit `101`.
Any other write error stays an error: it is reported as `error: failed writing output: …`
(on stderr; a failing stderr has nowhere to report) and the process exits `1`.
[[src/out.rs:tolerate_closed_pipe]] [[src/out.rs:print_stdout]] [[src/out.rs:print_stderr]]

| Command | Synopsis | Exit codes |
| --- | --- | --- |
| `help` | `mfb help`, `mfb --help`, `mfb -h` (or no args) | 0 |
| `--version` | `mfb --version` (or `-V`) | 0 |
| `init` | `mfb init <location>` | 0 ok; 2 missing/extra arg; 1 create/write failed |
| `init-pkg` | `mfb init-pkg <location>` | 0 ok; 2 missing/extra arg; 1 create/write failed |
| `build` | `mfb build [flags] [location]` | 0 ok; 2 bad flags; 1 build failed |
| `test` | `mfb test [--coverage] [--debug] [--config name] [--target os-arch] [-O level] [-v] [location]` | 0 all cases passed and the run finished; 1 a case failed, the test program ended before printing its summary (`os::exit`, a signal), `--target` is not the host (built, not run), or build error; 2 bad flags; a SIGTERM/SIGHUP/SIGALRM/SIGINT sent to `mfb test` itself terminates its driver, removes its temp directory and ends `mfb` by that signal (see `./mfb spec architecture flows`) |
| `fmt` | `mfb fmt [--check] [--indent N] [location]` | 0 ok; 2 bad flags; 1 not-formatted (`--check`) or error |
| `doc` | `mfb doc [--out file] [location]` | 0 ok; 2 bad flags; 1 invalid DOC block or error |
| `pkg add` | `mfb pkg add <file://…​.mfp or <owner>#<pkg>[@version]> [--pin\|--no-pin]` | 0 ok; 2 usage; 1 failed |
| `pkg info` | `mfb pkg info <package>` | 0 ok; 2 usage; 1 failed |
| `pkg verify` | `mfb pkg verify [--proof]` | 0 ok; 2 usage; 1 failed |
| `pkg validate` | `mfb pkg validate <package>` | 0 valid; 2 usage; 1 invalid or failed |
| `pkg update` | `mfb pkg update [<owner>#<pkg>[@version]] [--pin\|--no-pin] [--yes]` | 0 ok; 2 usage; 1 conflict or failed |
| `pkg remove` | `mfb pkg remove <owner>#<pkg> [--yes]` | 0 ok; 2 usage; 1 failed |
| `pkg install` | `mfb pkg install [location]` | 0 ok (incl. a warned ABI-floor drift); 2 usage; 1 unrecoverable lock drift or failed |
| `pkg doc` | `mfb pkg doc <name-or-path> [--out file]` | 0 ok; 2 usage; 1 failed |
| `repo register` | `mfb repo register <owner_name>` | 0 ok; 2 usage; 1 failed |
| `repo auth` | `mfb repo auth <owner_name>` | 0 ok; 2 usage; 1 failed |
| `repo link` | `mfb repo link [--start] <owner_name>` | 0 ok; 2 usage; 1 failed |
| `repo trust` | `mfb repo trust <registry-id> <root-fingerprint>` | 0 ok; 2 usage; 1 failed |
| `repo publish` | `mfb repo publish <owner_name> [path]` | 0 ok; 2 usage; 1 failed |
| `repo check-abi` | `mfb repo check-abi [location]` | 0 compatible; 2 usage; 1 breaking or failed |
| `repo release-state` | `mfb repo release-state <available\|deprecated\|yanked> [version]` | 0 ok; 2 usage; 1 failed |
| `repo transfer` | `mfb repo transfer <ident> <to-owner>` (run by the package's current owner) | 0 ok; 2 usage; 1 failed |
| `repo transfer-accept` | `mfb repo transfer-accept <owner>#<package>@<to-owner>` | 0 ok; 2 usage; 1 failed |
| `org grant` | `mfb org grant <org> <member> <role> [--as <grantor>]` | 0 ok; 2 usage; 1 failed |
| `org remove` | `mfb org remove <org> <member> [--as <grantor>]` | 0 ok; 2 usage; 1 failed |
| `token revoke` | `mfb token revoke <owner> <token-fingerprint>` | 0 ok; 2 usage; 1 failed |
| `token issue` | `mfb token issue <owner> <scope> <ttl-seconds>` | 0 ok; 2 usage; 1 failed |
| `machine revoke` | `mfb machine revoke <owner_name> <auth-fingerprint>` | 0 ok; 2 usage; 1 failed |
| `key rotate` | `mfb key rotate <owner_name>` | 0 ok; 2 usage; 1 failed |
| `audit` | `mfb audit [--format text\|json] [--locked] [path]` | 0 clean; 1 error findings; 2 bad flags; 3 validation failed |
| `info` | `mfb info <binary>` | 0 every inspection outcome (incl. not an MFBasic binary, an unverified chain, an unreadable file); 2 missing/extra arg |
| `dbg` | `mfb dbg <binary> [-- <args>...]`, `mfb dbg <pid>` | 0 session ended by quit or end of input; 2 usage; 1 unsupported host, not an MFBASIC or native binary, no such process, launch/attach failed (`./mfb spec tooling debugger`) |
| `man` | `mfb man [package] [function] [--all]` | 0 ok (also a closed output pipe); 1 other output failure; 2 invalid arguments |
| `spec` | `mfb spec [topic] [subtopic] [--all] [--width N] [--color\|--no-color]` | 0 ok (also a closed output pipe); 1 other output failure; 2 unknown topic, bad flag, or >2 positionals |

The usage block printed by `help` is the `USAGE` constant.[[src/cli/help.rs:USAGE]]
`init` writes `project.json` (kind `executable`) + a `main.mfb` under the `src`
source root; `init-pkg` writes `project.json` (kind `package`) + a `lib.mfb`
under `src`. Both refuse to overwrite
an existing file (`write_new_file`).[[src/cli/init.rs:write_new_file]] Both also
write a `.gitignore` holding `build/` and `project-local.json`, but only when the
directory has none: an existing `.gitignore`, or anything else at that path, is
left byte-for-byte as it is and does not fail the command.
[[src/cli/init.rs:write_gitignore]]

## `--version`

`mfb --version` prints exactly three lines and exits `0`:

```
MFBasic Compiler <crate version>
<UTC build date/time>
Commit: <short-hash>   |   Local Development
```

Line 1 is `CARGO_PKG_VERSION`. Line 2 is the build time as
`YYYY-MM-DD HH:MM:SS UTC`, or `unknown build date` if it was not
captured.[[src/cli/version.rs:format_version]]

Line 3 states provenance. It is `Commit: <short-hash>` **only** when the build
tree was both **clean** (`git status --porcelain` empty — no modified, staged,
or untracked path) and **pushed** (`git rev-list @{u}..HEAD` empty — no commit
the upstream lacks). Every other case is `Local Development`: a dirty tree, an
unpushed or upstream-less commit, a tree with no `.git`, or a host with no
`git`. The line can therefore understate provenance but never claim a commit a
reader could not fetch.[[build.rs:emit_build_metadata]]

The metadata is captured at **build** time (`MFB_BUILD_DATE`, `MFB_COMMIT`,
`MFB_LOCAL_DEV`), not resolved at runtime — the shipped binary may run far from
the tree it was built in, and a missing `.git` never fails the build. Because
cargo caches build-script output, the timestamp is when the build script last
re-ran rather than the instant of the final link.[[build.rs:watch_build_state]]

## `build` Flags

`parse_build_options` parses the flags.[[src/cli/build/options.rs:parse_build_options]] The
output-mode flags **combine**: any number of distinct output flags may be given
in one invocation, and every requested artifact file is written from a single
shared front-end pass, in flag order (repeating the same flag — in either
spelling — yields `mfb build got duplicate output flag `<arg>``, echoing the
argument as given). Each artifact is a `<name>.<ext>` file in
the project directory — identical byte-for-byte to the file a single-flag
invocation writes. With no output flag, `build` validates and emits the
project's primary artifact (under `build/` for an executable, or `<name>.mfp` for a package).
Console outputs are `build/<name>.out` on macOS,
`build/<name>-glibc.out` and `build/<name>-musl.out` on Linux, and
`build/<name>.exe` on Windows. App outputs are described below.
[[src/target.rs:write_executable]]

| Flag | Output mode | Artifact / effect |
| --- | --- | --- |
| (none) | full build (empty `outputs`) | `.out` (executable) or `.mfp` (package) |
| `--ast` | `Ast` | `<name>.ast` (parsed AST dump) |
| `--ir` | `Ir` | `<name>.ir` |
| `--br` | `BinaryRepr` | `<name>.hex` (hex dump of this project's MFPC binary representation) |
| `--nir` | `NativeIr` | `<name>.nir` (native IR) |
| `--nplan` | `NativePlan` | `<name>.nplan` |
| `--nobj` | `NativeObjectPlan` | `<name>.nobj` |
| `--ncode` | `NativeCodePlan` | `<name>.ncode` |
| `--mir` | `Mir` | `<name>.mir` (target-neutral machine IR, virtual registers, no `target`/`arch`) |
| `-O <0..3>` / `-O0` / `-O=0` / `--optimize <0..3>` / `--optimize=…` | — | optimization scale level, `0`–`3` (`optimizer::available_levels`); default `1`. Each level runs the catalog rows at or below it (`optimizer::catalog::rows`, rendered by `mfb man optimizations`); at `-O1` that is literal-`LET` folding, leaf-function inlining, call-graph dead-function elimination, constant folding, algebraic simplification, non-loop strength reduction, branch simplification/folding, unreachable code elimination, the NIR half of dead-code elimination, place copy forwarding, basic block merging, CFG simplification, stack slot promotion, register coalescing, the post-regalloc machine peepholes, (AArch64) load/store pair formation, compare-with-zero / single-bit-test branch formation and logical-immediate combining; `-O0` turns every row off. Every level is behavior-preserving, so the level changes only the emitted code, never a program's observable results [[src/optimizer/mod.rs:available_levels]] [[src/optimizer/catalog.rs:rows]] |
| `--target os-arch` / `--target=os-arch` | — | native target instead of host (`BuildTarget::parse`) |
| `--sign owner` / `--sign=owner` | — | sign the artifact as `owner` (one-off key + proof + attestation); at most one |
| `--app` | — | GUI app-mode runtime; at most one |
| `--app-debug` | — | app mode, keeping the intermediate `build/<name>.AppDir` (Linux); implies `--app`; at most one |
| `--debug` | — | build a program that writes the debug report to stderr as the last act of `_mfb_shutdown`, and write the program's symbol names into the executable's native symbol table (see `./mfb spec tooling debug-report`); at most one |
| `--config name` / `--config=name` | — | the named config `os::getConfigOr` calls fold from (default `release`); at most one; also accepted by `mfb test` |
| `--unsigned` | — | permit unsigned dependencies whose source is **not** local (see below) |
| `-q` / `--quiet` | — | print only the `Wrote … to` artifact line and diagnostics |
| `-v` / `--verbose` | — | additionally print a `phase <name> <N>ms` line per front-end stage |

`--target` requires a value (`mfb build -target requires os-arch`). A well-formed
`os-arch` that no registered native backend serves (for example the typo `linux-x86`) is refused first thing in `build_project`, before the manifest
is read, anything is lowered, or `build/` is cleared, with
`error: native output does not support <os-arch> yet` and exit `1`; `build/` is left
byte-for-byte unchanged. The check asks the backend registry
(`target::require_registered`), not a name list, and applies to package projects, the
dump flags and `mfb test --target` alike.[[src/cli/build/mod.rs:build_project]] [[src/target.rs:require_registered]]
`--sign`
requires a value, accepts at most one (`mfb build accepts at most one --sign
option`), and is only honored when no output flag is given (package/executable
builds); combined with any output flag it errors with `mfb build --sign is
only supported for package and executable builds`. Signing requires the
repository to be reachable: the build reads the local
**ident** key, generates a **one-off signing keypair**, fetches a server
**attestation** via `POST /signing`, mints the ident-signed **proof**, and
threads the bundle to the package writer; the one-off private key is discarded
with the build. The signed ident is the manifest `ident` (any
`<owner>#<package>` — after an ownership transfer the recipient signs the
transferred ident, and the registry attests only the package's stored owner),
else `<owner>#<name>`. See `./mfb spec package-manager signing`.
[[src/cli/build/signing.rs:load_build_signing_info]]

`--unsigned` relaxes exactly one check, and only in one direction. An unsigned
dependency whose source is local (`file:`/`local:`, or no source at all) is
**always** permitted; without this flag an unsigned dependency pulled from a
remote or registry source is refused — "package `<name>` is unsigned but its
source is not local; pass --unsigned to allow it". The flag makes that case
permitted too. It does not disable signature verification of packages that carry a signature.
[[src/cli/build/packages.rs:verify_and_report_packages]]

`--app` is **executable-only** and requires a native target that supports app mode
(`macos-aarch64`, `linux-aarch64`, or `linux-x86_64`); otherwise it errors before any lowering
(`mfb build -app requires an executable project` / `mfb build -app requires a
macOS or Linux target`).[[src/cli/build/mod.rs:build_project]] A duplicate `--app` yields
`mfb build accepts at most one -app option`. App mode selects
`NativeBuildMode::LinuxApp`/`MacApp`; console builds use `NativeBuildMode::Console`.

**Output shape per target.** A macOS `--app` build emits a single
`build/<name>.app` bundle. A Linux `--app` build emits **two** directly
executable AppImages (mode 0755) — `build/<name>-glibc.AppImage` and
`build/<name>-musl.AppImage`, one per libc world, mirroring the console build's
two flavored `.out` files — and no console `.out`; the intermediate AppDirs the
seals consume are deleted. Each AppImage is single-libc, not a fat binary: the
musl one needs a musl GTK4 host (Alpine's `gtk4.0`), the glibc one a glibc GTK4
host. `--app-debug` is the same build with both AppDirs retained beside the
AppImages, for inspecting the payloads that went in — the AppImage bytes are
identical either way. `--app-debug` **implies
`--app`**, so `--app --app-debug` is accepted and means the same thing; a
duplicate yields `mfb build accepts at most one --app-debug option`. On
`macos-aarch64` the flag is accepted and changes nothing, because a `.app` is a
directory and has no intermediate to keep — a flag that changed a build's
*validity* by target would be worse than one that changes nothing.
[[src/target.rs:finalize_app_bundle]]

`--debug` produces a program that, as the very last thing it does before exiting,
writes a versioned block of `<key> <value>` lines to stderr (`./mfb spec tooling
debug-report`). It combines with every other flag, including `--app` and the output
flags (a `--nir` dump of a `--debug` build carries `"debug": true`), changes no
exit status or program output, and a duplicate yields `mfb build accepts at most one
--debug option`. A build without it emits no debug-report helpers or data.
[[src/cli/build/options.rs:parse_build_options]]

`--config name` selects which named config in `project.json`'s `config` section
(`./mfb spec tooling project-manifest`, *Named configs*) the build's
`os::getConfigOr` calls fold from (`./mfb spec stdlib os`); without it `release` is
selected. `mfb build` and `mfb test` both take it, in both spellings. A flag with
no name, `--config` at the end or `--config=`, is `mfb build --config requires a
config name`, and a second one is `mfb build accepts at most one --config option`
(`mfb test …` in `test`'s messages); both exit 2. The selection is made for the
invoked project only, on every build path, including a package build and the
native dumps, so a name the project does not declare fails every build with
`PROJECT_JSON_CONFIG_UNKNOWN`, which lists the declared names. A source
dependency's build never selects a config.
[[src/cli/build/options.rs:parse_build_options]]
[[src/cli/build/mod.rs:select_build_config]]

The project `icon` (see `./mfb spec tooling project-manifest`) applies to Linux
app builds as well as macOS: it is rendered to the freedesktop hicolor PNG sizes
inside the AppDir, under the same "must decode and be exactly 1024×1024" rule the
`.icns` pipeline enforces.

Native intermediate outputs (`--nir`/`--nplan`/`--nobj`/`--ncode`/`--mir`) are **rejected
for package projects** with the `PACKAGE_NATIVE_OUTPUT_UNSUPPORTED` diagnostic; a
package emits only `.mfp`. A bare `-O` yields
`mfb build -O requires an optimization level`, and a level the compiler does not
implement yet yields ``unknown -O level `<n>` (available: 0, 1, 2, 3)``. An unknown
`-flag` yields `unknown build option
` `` `<arg>` `` ``; a second positional yields `mfb build accepts at most one
[location]`. The location defaults to `.`; the target defaults to the host.

`build` runs the pipeline parse → resolve → monomorphize → resolve (no DOC
re-validation) → validate entry point → shape pass + IR verifier before emitting any artifact;
any stage failure exits `1`.[[src/cli/build/mod.rs:build_project]] Build-mode and
build-flag *semantics* live in `./mfb spec architecture commands`.

**Verbosity** (`Verbosity`/`Reporter`) is orthogonal to the output mode and
never reaches codegen, so the emitted artifact bytes are identical at every
level.[[src/cli/build/mod.rs:Reporter]] The default (`Normal`) prints one
deterministic context line to **stderr** before the pipeline runs — `Building
<name> (<kind>) for <target>` — followed by the `Wrote … to` artifact line on
**stdout**. `-q`/`--quiet` suppresses the summary, restoring an artifact-line-only
output. `-v`/`--verbose` additionally prints a `phase <name> <N>ms` timing line
(integer milliseconds, stderr) for each front-end stage — `parse`, `resolve`,
`verify`, `codegen+link` — as a lightweight build profiler. Because the
`codegen+link` timing is a post-hoc total (printed only once the stage completes)
and that stage can run for a minute-plus on a large program, `-v` also streams a
live `codegen: <stage>` line (stderr) as codegen enters each `write_executable`
sub-stage — `lowering module`, `planning + regalloc`, `emitting native code`,
`encoding image`, `linking executable` — so a long build is visibly progressing
and the slow sub-stage is named rather than looking like a hang (backends that
emit one binary per libc flavor repeat the post-lowering lines per
flavor).[[src/target.rs:write_executable]]

Repeating the flag — `-vv`, `-v -v`, or `--verbose --verbose` — selects `Trace`,
the compile profiler.[[src/trace.rs]] It prints everything `-v` does, adds a
`codegen: <stage> <N>ms` completion line after each live sub-stage, and, once the
build finishes, four reports on stderr: a **span tree** of nested named regions
with total/self/count/share per row (front-end phases and their sub-steps, the
codegen sub-stages, per-function lowering, register allocation and its four
stages, and every Opt1/Opt2 pass by catalog-row name); **leaderboards** naming the
slowest individual functions and runtime helpers, the costliest builtins by
total inline-lowering time, and — measured in emitted instructions rather than
time — the **largest** individual functions; a **`costliest expansion`** tally
attributing every builder-emitted instruction to the NIR construct that produced
it (`binop:Concat`, `val:Constructor`, `op:Return`, `call:toString`, …), summed
per construct kind and **exclusive**, so a nested operand's instructions are
credited to it and not again to each enclosing level; and **counters** for the
input sizes (source files, HIR functions either side of monomorphization, IR/NIR
functions, NIR statements, the recursive NIR op count, emitted machine
instructions). Tree rows under 1ms are folded into one summary line that states
how many were folded and their total.

The two NIR counters differ on purpose. `NIR statements` is flat — it sums each
function's top-level statement count, so a loop body or an `IF` tree counts as
one — while `NIR ops (recursive)` counts every op at every nesting level. The
recursive one is the honest denominator for an instructions-per-op expansion
ratio; the flat one counts only top-level statements. The `costliest expansion` total is
smaller than the `machine instructions` counter: frame prologues, register-
allocator spill code and slot zeroing are emitted outside any construct's frame,
and the peepholes delete instructions after attribution. Like every other level it
is print-only — spans are inert unless `-vv` armed them, and the emitted artifact
bytes are unchanged.

`-q` and `-v` are mutually exclusive (`mfb build accepts at most one of -q /
-v`). Only the `println!`/`eprintln!` progress is level-gated; the timing brackets
always run so `-v` and the default take an identical path into codegen. `mfb test`, `mfb repo
publish`, and `mfb repo check-abi` run the build quietly (their own report is the
output; the summary would be noise and, via `<target>`, non-portable across
machines). `mfb test` alone takes an explicit `-v`/`--verbose` (and `-vv`) that
opts back into the full verbose build reporting; because every one of those lines
goes to stderr, the pass/fail tree on stdout — and the `.testrun` goldens that
capture it — are unaffected. `mfb test` takes no `-q` (quiet is already its
default).

## `fmt`, `doc`, `audit` Flags

`fmt` (`run_fmt_command`) takes `--check`, `--indent N` / `--indent=N` (default
`2`, parsed by `parse_indent` — an integer in `0..=256`, else exit 2), and one
optional `[location]` (file or project dir, default `.`).[[src/cli/fmt.rs:run_fmt_command]]
Without `--check` it rewrites files in place and prints `Formatted <path>` per
change; with `--check` it writes nothing, prints `Not formatted: <path>`, and on
any unformatted file emits the `FMT_CHECK_FAILED` diagnostic and exits `1`. A
second positional yields `mfb fmt accepts exactly one [location]` (exit 2). Format
rules: `./mfb spec tooling fmt`.

`doc` (`run_doc_command`) takes `--out <file>` (default `doc.html`) and one
optional `[location]` (default `.`).[[src/cli/doc.rs:run_doc_command]] It renders
HTML from project or single-file source; an invalid DOC block returns exit `1`
(diagnostics already on stderr). Rendering model: `./mfb spec tooling doc-html`.

`audit` parses with `audit::parse_options` (`--format text|json`, default text;
`--locked`; one optional `path`).[[src/audit/mod.rs:parse_options]] An invalid
`--format` or unknown flag exits `2`. `audit::run` exits **3** if project
validation fails, **1** if any finding has `Severity::Error`, else **0**.[[src/audit/mod.rs:run]]
Format/finding catalogue: `./mfb spec tooling audit-format`.

## `pkg` and `repo` Subcommands

`run_pkg_command` matches the subcommand by name.[[src/cli/pkg/mod.rs:run_pkg_command]]
`add <target> [--pin|--no-pin]` takes either a `file://` `.mfp` URL (only scheme
supported; must be absolute and end `.mfp`) or an `<owner>#<package>[@version]`
registry ident. A `file://` add copies the file into `packages/` and records a
**pinned** dependency in `project.json` — for a **signed** package the dependency
entry also pins the header `identKey` on this first add (trust-on-first-use); the
pin, never the file-embedded key, is the trust anchor every later build
verifies against.[[src/cli/pkg/add.rs:add_package]] A `file://` add of a package that
**vendors native libraries** is refused: there is no registry to fetch the
library bytes from, so it would install in a silently unusable state.

`apply_closed_manifest` resolves a proposed registry dependency set before
writing that manifest and its lock, then installs the locked packages. The
surrounding closure pass can copy local dependencies before this resolution,
and subsequent closure/install rounds can fail after earlier writes. The whole
command is therefore not an atomic transaction across `project.json`, `mfb.lock`
and `packages/`. [[src/cli/resolve/closure.rs:apply_closed_manifest]]
[[src/cli/resolve/closure.rs:close_dependency_set]]

`add` writes the new entry with `direct: true, requiredBy: []` — the package is
one the user named. If the closure already declared that package indirectly
(some other declared package imports it), the new direct entry replaces the
indirect one rather than sitting beside it.[[src/cli/pkg/add.rs:without_indirect_entry]]
Before resolving, `apply_manifest_change` **closes** the proposed manifest
(`./mfb spec tooling project-manifest`'s dependency-closure rule): it
declares every package a declared package's import table names but
`project.json` does not, drops orphaned indirect entries nothing requires any
longer, and rewrites `direct`/`requiredBy` on every entry — a source-directory
requirement's `source` is rebased onto the importing project, a compiled
dependency the requirer already has installed is copied into `packages/`, and a
registry ident is declared from the registry `/index` under the requirer's
version and pin; a needed package that is none of these is an error naming it
and telling the user to `mfb pkg add` it. After each install the closure is checked again — a
package's import table is only readable once it is installed, so each pass
learns one more layer of the dependency chain. There is no pass or round limit:
the closure stops when a pass learns nothing new, so a chain of any depth
closes. Each local compiled dependency is copied into `packages/` at most once
per closure, and the install rounds continue only while an install writes a
registry release (ident and selected version) new to this command. A round
that installs nothing new yet changes the declared packages again (a resolution
alternating between versions), or a registry ident that must be declared again
without a new install in between, is an error naming the packages
(`the dependency closure of '<project.json>' does not converge: …`).
[[src/cli/resolve/closure.rs:close_dependency_set]] [[src/cli/resolve/closure.rs:apply_manifest_change]] Each declared/dropped entry
prints `Declared package <name> (required by <requirer>)` or `Removed package
<name> (no declared package requires it)`.

`info <package>`
prints the package report (below). `verify` checks each `project.json`
dependency. `validate <package>` checks an **existing** `.mfp` — "is this
package correct?" (below). `doc <name-or-path> [--out file]` renders a compiled
package's doc section (`run_pkg_doc`, default out
`doc.html`).[[src/cli/pkg/info.rs:run_pkg_doc]] Each subcommand's arity error and the
fallthrough `unknown pkg command` exit `2`; runtime failures exit `1`.

`run_repo_command` handles `register`, `auth`, and `link` (each scoped to one
`<owner_name>`).[[src/cli/repo.rs:run_repo_command]] `register` prints
`Registered owner <o> with auth fingerprint <f> and ident fingerprint <f>`;
`auth` prints `Authenticated owner <o> until <t>`. `link --start <owner>` (old
machine, needs a session) displays a one-time pairing code; `link <owner>`
(new machine) reads the code from stdin, registers this machine's own auth
key, and installs the decrypted ident keypair — the machine is then a full
equal. `mfb machine revoke <owner> <auth-fingerprint>` revokes a lost
machine's auth key with an ident-signed request (no session needed; requires
the ident key on this machine).[[src/cli/repo.rs:run_machine_command]]
`repo publish <owner> [path]` rebuilds and signs the package, uploads any
vendored native-library blobs the registry does not already have, then uploads
the package itself; `[path]` defaults to the current directory.
`mfb key rotate <owner>` rotates the account ident: the new key is chained to
the old by an old-ident signature, consumers follow the chain via
`pkg verify`, and other linked machines must re-link.[[src/cli/repo.rs:run_key_command]]
The registry protocol, signing, and publish detail are
`./mfb spec package-manager repository-protocol`.

## `pkg add` Pin Inference

Whether a dependency is **pinned** (locked to one version) or **floating**
(free to resolve upward) is inferred from the invocation, and either flag
overrides the inference. The rule: *an explicit `@version` implies a pin; an
explicit flag always wins.*[[src/cli/pkg/add.rs:infer_pin]]

| Invocation | `version` written | `pin` written | Printed suffix |
|---|---|---|---|
| `mfb pkg add alice#shape` | highest floating-eligible | `false` | `(floating)` |
| `mfb pkg add alice#shape@1.4.0` | `1.4.0` | `true` | `(pinned)` |
| `mfb pkg add alice#shape --pin` | highest floating-eligible | `true` | `(pinned)` |
| `mfb pkg add alice#shape@1.4.0 --no-pin` | `1.4.0` | `false` | `(floating, floor 1.4.0)` |
| `mfb pkg add alice#shape --pin --no-pin` | — | — | usage error, exit `2` |

`--pin` and `--no-pin` together are a **usage error** rather than
last-flag-wins: the two orderings would otherwise mean different things with no
way to tell from the command line which was intended.

**Under `pin: false`, `version` is an ABI floor, not the version you get.** The
resolver looks the recorded version up as the *anchor*, takes that release's ABI
map as the project's requirement set, and then selects the highest eligible
version whose exported ABI is a superset of it. A `pin: true` dependency bypasses
the search entirely and takes its exact version.[[src/cli/resolve/mod.rs:select_node]]
`--no-pin` on an `@version` add is therefore meaningful rather than
contradictory: it is the one way to set the floor deliberately instead of
accepting "whatever was newest the day `add` ran".

A `file://` add is always `pin: true` and `--no-pin` on one is a usage error:
a local file has no registry version stream to float along. `--pin` on a
`file://` target is accepted as a redundant statement of the existing behavior.

## `pkg update` Targeted Form

```text
mfb pkg update                                  re-resolve everything declared
mfb pkg update <owner>#<pkg>                    raise to newest compatible
mfb pkg update <owner>#<pkg>@<version>          set exactly
        [--pin | --no-pin] [--yes]
```

The bare form always runs `apply_manifest_change` first, which
closes the dependency set exactly as `pkg add` does — declaring every package
a declared package's import table names, dropping orphaned indirect entries,
and rewriting `direct`/`requiredBy` — regardless of whether the project has
any registry dependencies.[[src/cli/resolve/mod.rs:update]] Only *after* that does
it re-resolve every declared registry dependency and rewrite `mfb.lock`. A
project that declares **no registry dependencies** — only `file://` packages,
or none at all — has nothing to resolve; the bare form still closes the
closure, then reports `No registry dependencies to resolve; mfb.lock is not
needed.`, removes a stale `mfb.lock` if present, and exits `0`.

A positional argument is an **ident**, never a path. `mfb pkg update foo` cannot
mean both, so the `[location]` form does not exist; a target that is not declared
in `project.json` is an error naming `mfb pkg add`, raised before any network
access.

**Pin state is preserved.** The targeted form never changes `pin` unless `--pin`
or `--no-pin` is passed, so raising a floating dependency's ABI floor leaves it
floating and re-versioning a pinned one leaves it pinned. `--pin` and `--no-pin`
together are a usage error, matching `pkg add`.

Moving a **pinned** dependency changes a deliberate choice, so it is confirmed
first; `--yes` bypasses the prompt, and a non-interactive session without `--yes`
is an error rather than a silent guess. Declining exits `0` having changed
nothing. A floating dependency is not prompted — its version is a floor, not a
promise.

### Version selection and the ABI advisory

With no `@version`, candidates are filtered in three stages:

1. **Eligibility** — only `available` and `deprecated` releases.
   `yanked` is selectable *only* by exact pin, so a bare update never moves a
   dependency **onto** a yanked release.[[src/cli/pkg/add.rs:state_is_floating_eligible]]
2. **Newer** — strictly greater than the currently declared version, in the
   version order of `mfb spec tooling lockfile` ("Version ordering"); a
   pre-release counts only when the declared version is itself one.
3. **ABI** — the candidate's exported symbols must be a superset of the
   currently declared version's, read from the index's per-version `abiIndex`.

Stage 3 exists because a `pin: true` dependency bypasses ABI checking entirely
during resolution — `select_node` takes the exact declared version as given.
Without a pre-flight filter, a targeted update could move a pinned dependency
onto a release that dropped a symbol the project uses: resolution would succeed
and the **build** would fail.[[src/cli/resolve/mod.rs:select_node]]

**What the advisory proves, and what it does not.** It proves the candidate still
exports everything the *currently declared version* exported. It does **not**
prove the candidate satisfies the union of every requirer's needs — that union is
assembled by the resolver from sibling packages' import tables and does not exist
until resolution runs. This is a pre-flight advisory; the resolver remains the
authority, and when it disagrees afterwards, it wins.

When the newest eligible release fails stage 3, an older compatible one is
**not** selected silently. The skipped version and the symbols it drops are
named:

```text
alice#shape 2.0.0 is available but drops symbols the currently declared 1.4.0
exports (foo, bar); selecting 1.6.0 instead. Use `@2.0.0` to take it anyway.
```

An explicit `@version` is always honored and skips the advisory entirely — the
user has named the version themselves, which is the escape hatch the message
points at.

## `pkg remove` and the Reverse-Dependency Cascade

```text
mfb pkg remove <owner>#<pkg> [--yes]
```

Removes the named package **and every package that transitively imports it**.

### Why the cascade exists

The resolver seeds nodes only from dependencies declared in `project.json`, and
an import edge naming an ident that is not declared is **silently dropped**
rather than reported.[[src/cli/resolve/mod.rs:resolve]] So removing only the named
package would leave any importer of it with a dangling import that *resolves
cleanly* and fails later, at build time, with an error pointing at the importer
rather than at the removal that caused it. Cascading is what keeps
`project.json` internally consistent.

### How the closure is computed

Entirely **offline**, from packages already on disk:

1. Collect every declared registry dependency.
2. Read each one's import table from `packages/<name>.mfp`, keeping imported
   idents that contain `#`.
3. Reverse those edges into `ident → {idents that import it}`.
4. Walk transitively from the target with a worklist and a visited set, so an
   import **cycle** terminates and a diamond yields each ident exactly once.

When the closure is larger than the named target, the full set is printed with
the *direct* importer that pulled each entry in — so a multi-level cascade reads
as a chain — and confirmation is required. `--yes` bypasses the prompt; a
non-interactive session without it is an error. Declining exits `0` having
changed nothing. Removing a package that nothing imports is not prompted.

### The not-installed gate

If a declared dependency's `packages/<name>.mfp` is missing, its imports cannot
be read, so the closure may omit a package that imports the target. This is an
**error**, and **`--yes` does not bypass it** — it is a correctness gate, not a
confirmation:

```text
error: cannot determine what depends on alice#shape — alice#widget is declared
       in project.json but not installed (packages/widget.mfp is missing).
       Run `mfb pkg install` first.
```

Proceeding would print a confident list, remove less than it should, and leave
exactly the dangling-import state the cascade exists to prevent.

`remove` writes its edit through the same `apply_manifest_change` as `add`/
`update`, so beyond dropping the cascaded packages themselves, the
closure pass also drops any *other* indirect entry the removal leaves with an
empty `requiredBy`.[[src/cli/resolve/closure.rs:apply_manifest_change]]

### File cleanup

After resolution succeeds, each removed package's `packages/<name>.mfp` and its
`packages/<name>.vendor/` directory are deleted.[[src/manifest/libraries.rs:imported_vendor_dir]]
A missing file is not an error — the goal state is "absent". A deletion *failure*
is a warning naming the path, not a command failure: `project.json` and
`mfb.lock` are already consistent by then, so failing would misreport a completed
removal. Removal cleanup runs after `apply_manifest_change` succeeds; failures inside
that operation have the partial-write behavior described above.

### Removing the last dependency

A project with no declared registry dependencies has nothing to lock. `mfb.lock`
is deleted rather than left describing a dependency set that no longer exists,
and resolution and installation are skipped — an absent lock is the same state a
freshly `mfb init`-ed project is in. `mfb pkg install` then reports `nothing to
install` and exits `0`, rather than directing the user to run `mfb pkg update`,
which would have nothing to do.

## `pkg verify` Output

`verify_packages` prints one line per declared dependency.[[src/cli/pkg/verify.rs:verify_packages]]
The status comes from `package_dependency_status`: name/ident mismatch →
`Invalid Package`, version mismatch → `Needs Update`, else `OK`; an empty
expected version always matches.[[src/cli/pkg/verify.rs:package_dependency_status]] A
dependency missing both a `packages/<name>.mfp` and a source-package
`packages/<name>/project.json` is `Invalid Package`. The line is formatted by
`package_verify_line`:[[src/cli/pkg/verify.rs:package_verify_line]]

```text
<name> @ <declared-version> : <status>
<name> @ <declared-version> : <status> (<actual-version>) [<trust-state>]
```

(the `(actual)` suffix appears only when the installed version is known). A
dependency entry that fails to parse prints `<invalid> @ <invalid> : Invalid
Package`. Compiled `.mfp` dependencies additionally get their trust state —
`[Verified]`, `[Unsigned]`, or `[Tampered]` — verified against
the dependency's pinned `identKey`; source-package dependencies get no state
suffix.[[src/cli/pkg/verify.rs:verify_packages]]

After the per-dependency lines, `verify` additionally reports the whole
declared dependency closure: every way `packages[]` disagrees with
the declared packages' import tables as a `PACKAGE_DEPENDENCIES_INCONSISTENT`
diagnostic (an undeclared needed package, a name declared under the wrong
`ident`, a missing `direct`/`requiredBy`, a stale `requiredBy`, or an orphaned
`direct: false` entry), and every
`PACKAGE_VERSION_CONFLICT` (unlike `mfb build`, which reports conflicts only
once the closure is consistent) between a declared importer's compiled expectations
and what its declared dependency's `.mfp` actually exports, each with a
per-symbol detail line (`` `sym`: `requirer` needs ABI <hash>; `dep` <version>
exports <hash> `` or `` `sym`: `requirer` needs ABI <hash>; `dep` <version>
does not export it ``). `verify` exits non-zero if either check finds
anything.[[src/cli/pkg/verify.rs:report_dependency_closure]] [[src/manifest/closure.rs:conflicts]]

With `--proof`, each Verified dependency additionally needs a
transparency-log inclusion proof for its publish entry, verified against the
signed, rollback-checked checkpoint; success appends
`(log index <n> ⊂ checkpoint size <s>)` to the line and a missing/unverifiable
proof appends `(no publish proof)` and fails the command.
`mfb repo publish` prints `Publish logged at index <n> (leaf <hex>)` followed by
`Inclusion verified against checkpoint (size <s>, root <hex>)`, refusing to
upload at all if the checkpoint fetch detects a rollback or fork
(`REGISTRY_LOG_ROLLBACK`).[[src/cli/pkg/publish.rs:publish_package_project]]

## `pkg validate` Output

`validate_package_file` resolves `<package>` like `pkg doc` (a direct `.mfp`
path, or `packages/<name>.mfp`) and prints one check line per verifiable link
of the trust chain, then `result: valid` or `result: INVALID (<n>
failed check(s))` (exit 1).[[src/cli/pkg/verify.rs:validate_package_file]]

```text
Package validation report for <path>:
  container: OK (v1.0)
  ident: <ident>
  version: <version>
  signature type: <unsigned|Ed25519>
  payload hash: OK
  package signature: OK (signingKey <fp>)
  proof: OK (identKey <fp>)
  attestation: OK (repoFingerprint <fp>)
  ident pin: OK | <not declared in project.json>
  result: valid
```

An unsigned package reports `trust chain: <none> (unsigned package)` after the
payload-hash check. The proof and package signature are checked against the
**embedded** keys (internal consistency — validate answers "is this package
correct?", not "do I trust this publisher"); the attestation requires the
pinned `server.pub`, and the `ident pin` line compares against the working
project's pinned `identKey` when the package is declared there. This command
is not a pre-publish step; nothing is uploaded.

`pkg info` decodes the `.mfp` header and binary
representation info and prints fixed sections
in order.[[src/cli/pkg/info.rs:print_package_info]][[src/binary_repr/mod.rs:read_package_info]] Every empty string renders as
`<empty>` (`empty_marker`); the content hash is the lowercase hex of the package
content hash. The layout:

```text
Package: <name>
Ident: <ident>
Version: <version>
Ident Key: <identKey>
Signing Key: <signingKey>
Proof: <proof JSON or <none>>
Attestation: <attestation JSON or <none>>
Author: <author>
URL: <url>
Path: <path>

Container:
  format: MFP
  version: <containerMajor>.<containerMinor>
  binary representation version: <brMajor>.<brMinor>
  flags: 0x<flags:08x>
  signature type: <unsigned|Ed25519|unknown (n)>
  signature length: <n>
  package binary hash: <hex>
  content hash: <hex>
  binary representation length: <n>

Manifest:
  name / ident / version / ident key / ident fingerprint
  signing fingerprint / author / url

Binary Representation:
  ABI format version: <n>
  types: <n>      constants: <n>   resources: <n>
  functions: <n>  globals: <n>
  imports: <n>    exports: <n>

Exports:
  <KIND> <name>
    sigHash: <hash>
  (or "  <none>")

Package State:
  <LET|MUT> <name> AS <type>
    visibility: <visibility>
    audit: exported mutable package state    ; only when MUT && export

Resource Close Audit:
  <function>
    audit: records secondary close failure
  (or "  <none>")

Imports:
  <package>
    ident / version / pin / flags
    used symbols:
      <name>
        sigHash: <hash>
```

`Resource Close Audit` lists, in the IR's function order, every package function whose IR holds a
resource whose `RESOURCE_TABLE` entry says its close may fail (`./mfb spec package
resource-regions`); the package format stores no cleanup table.[[src/binary_repr/builder.rs:secondary_close_functions]]
`signature type` is mapped by `signature_type_name`: `0`→`unsigned`,
`1`→`Ed25519`, other→`unknown (n)`.[[src/cli/pkg/info.rs:signature_type_name]] Export
kinds are mapped by `package_export_kind_name`: `FUNC`, `TYPE`, `UNION`,
`ENUM`.[[src/cli/pkg/info.rs:package_export_kind_name]] The `.mfp` header format
(magic, container version, signature header, length-prefixed strings) is
`./mfb spec package container-format`.

## `info` Output

`mfb info <binary>` inspects one executable file. Signed-file inspection also
contacts the registry named in its metadata, as described below. It
recognizes the file by magic — ELF (`\x7fELF`, 64-bit little-endian), Mach-O
(`0xfeedfacf`), PE (`MZ` + `PE\0\0`) — and locates the provenance marker through
that format: the `MFBasic\0` `PT_NOTE`, `LC_NOTE`, or `.mfbnote` section
(`./mfb spec linker provenance-marker`).[[src/os/inspect.rs:inspect]] A file in no
known format, a header that does not fit the file, or no marker whose descriptor
starts `MFB1` prints exactly one line:

```text
Not a MFBasic binary
```

Otherwise the report is:

```text
File: <path as given>
Format: <ELF|Mach-O|PE>
Architecture: <x86-64|aarch64|riscv64|unknown (…)>
Linking: <static|dynamic (interpreter <path>)>   ; ELF only
Libraries: none                                 ; or "Libraries:" and one
  <library>                                     ;   indented name per line
Search paths:                                   ; only when there are any
  <path>
Compiler: mfb <major>.<minor>.<patch>
Signed: no
```

`Architecture` comes from ELF `e_machine`, Mach-O `cputype`, or PE `Machine`.
`Linking` is `dynamic` when the ELF carries a `PT_INTERP`. `Libraries` lists, in
file order, the ELF `DT_NEEDED` names (resolved through `DT_STRTAB`), the Mach-O
`LC_LOAD_DYLIB`/`LC_LOAD_WEAK_DYLIB`/`LC_REEXPORT_DYLIB`/`LC_LOAD_UPWARD_DYLIB`
install names, or the PE import-directory DLL names. `Search paths` lists ELF
`DT_RUNPATH`/`DT_RPATH` and Mach-O `LC_RPATH` strings. `Compiler` reads the
descriptor; a descriptor version other than 1 prints `unknown (marker descriptor
version N)`.[[src/os/inspect.rs:compiler]][[src/os/inspect.rs:elf_dynamic_names]][[src/os/inspect.rs:pe_import_dlls]]

A binary with a `.mfbsign` section (ELF section, Mach-O `__MFB,.mfbsign`, PE
section) prints `Signed: yes` followed by the `mfb-signing-v1` blob's claims and
three verdicts:[[src/cli/info.rs:signing_lines]]

```text
Signed: yes
  owner: <owner>
  author: <author>
  registry: <registry URL | <none>>
  ident: <proof ident>
  version: <proof version>
  issued: <YYYY-MM-DD HH:MM:SS UTC>
  ident fingerprint: <hex>
  signing fingerprint: <hex>
  contents: intact
  ident key: current
  trust chain: verified (repoFingerprint <hex>)
```

`contents` is `intact` when the `contentSignature` verifies under `signingKey`
over this file's content digest; `MODIFIED (content signature does not match the
file)` when it does not — any byte changed outside the blob, or a blob copied
from another binary; `not signed (no contentSignature)`; or `unverified
(<reason>)` when the signing key or the blob's placement cannot support the
check. It is independent of the trust chain.[[src/cli/info.rs:contents_status]]

Below the verdicts, after one blank line, a signed report ends with a fixed
plain-language note: a verified trust chain means the named owner signed the
build with their own key and the named registry confirms that key belongs to the
owner's account; `contents: intact` means the file is unchanged since signing;
together they mean the file is exactly what the owner built, not that the
program is safe or correct or that the registry reviewed or approved it;
anything signed with the key comes from the same account, including whoever may
have stolen the key; and the result is only as trustworthy as the named registry.
[[src/cli/info.rs:SIGNED_NOTE]]

`ident key` is where the owner's ident stands at the registry today:
`current`; `rotated since signing (current identFingerprint <hex>)` when a chain
of links, each signed by the key it retires, leads from the signing ident to the
current one; `REPLACED without a rotation link (current identFingerprint <hex>)`
when none does; `unknown (<reason>)` when the registry cannot answer; `not
checked` when the chain failed before reaching the registry.

The chain is walked in order, and the first failure is printed as `trust chain:
NOT VERIFIED (<reason>)`:[[src/cli/info.rs:verify_chain]] `identFingerprint` and
`signingFingerprint` are the fingerprints of `identKey` and `signingKey`;
`author` equals `owner`; the proof verifies under `identKey` and names this
owner and both fingerprints, and its ident belongs to the owner — its prefix
names the owner, or (checked once the attestation's signature verifies, since it
needs the registry) the registry's signed transfer chain places the signing
ident in the owner's ownership; else `proof ident does not belong to the signing
owner`; the blob names a
`registry` (else `no registry in the signing metadata`); that registry answers
`GET /ident` (else `registry <url> is unreachable: <error>`) with the key whose
fingerprint the attestation's signed `repoFingerprint` names (else `registry <url>
holds a key other than the one that signed the attestation`); the attestation
verifies under it and names the proof's owner, ident, version and fingerprints;
and the owner's ident key was not `REPLACED without a rotation link`. A blob that
is not a `mfb-signing-v1` JSON object prints only `trust chain: NOT VERIFIED
(malformed signing metadata: <reason>)`.

The check reads no local state: no `~/.mfb`, no pinned `server.pub`, no
`MFB_REPO_URL`. The registry URL comes from the binary, is reached over https
(plain http only for a loopback host), and is trusted only as far as the signed
`repoFingerprint` binds the key it serves. Signing keys and attestations cannot
be revoked at the registry, and release state applies only to published
packages, so neither is reported. Every string from the file, the registry URL
included, is terminal-sanitized.

## `spec` and `man` Terminal Rendering

`show_spec` parses `--all`, `--color`/`--no-color`, `--width N` /
`--width=N`, then up to two positionals (topic, subtopic).[[src/cli/spec.rs:show_spec]]
An unknown `--flag` or a third positional exits `2`; `--all` requires a topic and
cannot be combined with a subtopic. With no positional it prints the topic index;
with one it prints the package overview plus a subtopic listing (or, with `--all`,
the overview followed by every subtopic page separated by a full-width `─`
rule);[[src/cli/spec.rs:print_spec_all]] with two it renders that exact topic page. Output goes through fallible writes:
a broken pipe ends it quietly with exit `0`, and any other write failure prints
`error: failed writing spec output` and exits `1`.[[src/cli/spec.rs:write_spec]]

Width resolution (`detect_terminal_width`): explicit `--width` (clamped 20..=1000)
→ env `COLUMNS` (clamped) → `TIOCGWINSZ` ioctl on stdout fd 1
(`terminal_width_from_ioctl`, macOS request `0x40087468`, Linux `0x5413`) →
classic **80** fallback (also used when stdout is piped).[[src/cli/spec.rs:detect_terminal_width]]
`parse_spec_width` clamps `--width` to `[20, 1000]` and rejects non-numeric
values.[[src/cli/spec.rs:parse_spec_width]] Color defaults to whether stdout is a
TTY. The render `Style` carries `{ width, color }`.[[src/docs/render.rs:Style]]

Index and subtopic listings are emitted as a two-column GFM table
(`| Topic | Summary |`) fed through the same Markdown renderer so the summary
column reflows to the terminal width instead of running off it; literal `|` in a
cell is escaped (`escape_spec_cell`).[[src/cli/spec.rs:print_spec_listing]]

`show_man` resolves a builtin package first, rendering its registry descriptor:
package and function prose, overload signatures, parameters, return types,
declared errors, constants and public types. If the name is not a builtin
package, it resolves a narrative guide topic from `src/docs/man/**`; a second
positional selects a guide page. [[src/cli/man.rs:show_man]]

With no arguments, `man` prints an index of importable builtin packages and
guide topics. `--all` with no positionals renders importable packages in registry
order (overview, function pages and types), followed by guide topics sorted by
name. Unqualified-global packages are omitted from this sweep. With one
positional, `--all` expands that package or guide. It cannot accompany a second
positional. [[src/cli/man.rs:render_all_markdown]]
[[src/cli/man.rs:render_index_markdown]]

The reserved `types` page renders public records, unions, enums and resources.
If the package has no public types, an actual function named `types` takes
precedence over the explanatory no-types page. A constant name has no separate
page: the command errors and points to its package overview.
[[src/cli/man.rs:has_public_types]] [[src/cli/man.rs:show_man]]

Output uses the shared Markdown renderer with detected terminal width and TTY
color. `man` has no width/color override flags. Unknown packages/pages/functions,
unknown `--` options, incompatible `--all`, and more than two positionals exit
`2`. [[src/cli/man.rs:print_markdown]] [[src/cli/man.rs:show_man]]

## See Also

* ./mfb spec architecture commands — build modes and build-flag semantics
* ./mfb spec architecture flows — the end-to-end build pipeline these commands drive
* ./mfb spec tooling project-manifest — the `project.json` schema `build`/`fmt`/`audit` validate
* ./mfb spec tooling audit-format — the `mfb audit` JSON schema and finding catalogue
* ./mfb spec tooling fmt — the `mfb fmt` normalization rules
* ./mfb spec tooling doc-html — the `mfb doc` / `pkg doc` HTML rendering model
* ./mfb spec package container-format — the `.mfp` header and signature byte encoding read by `pkg info`
* ./mfb spec diagnostics rule-codes — the diagnostics these commands emit
* ./mfb spec package-manager — registry protocol, signing, and `repo publish`/`repo` detail
