# Native Executable Generation

The native executable back end: lowering IR through NIR, MIR, instruction selection, encoding, and OS linking.

Native executable generation is implemented across the target layer, the shared
target support, the architecture backends, and the OS layer.[[src/target]][[src/target/shared]][[src/arch]][[src/os]]

The active native backend registry lists:[[src/target.rs:NATIVE_BACKENDS]]

- `macos-aarch64`
- `linux-aarch64`
- `linux-x86_64`
- `linux-riscv64`
- `windows-x86_64`

Each backend implements the `NativeBackend` trait. The trait exposes
capabilities and methods for executable and intermediate artifact emission.

The native executable pipeline is:

```text
IR
  -> shared IR-to-native lowering
  -> native IR (NIR)
  -> native validation
  -> per-target native plan
  -> shared planner
  -> OS object/container plan
  -> shared code generation
  -> MIR optimization
  -> instruction selection
  -> register allocation and frame finalization
  -> native code plan
  -> architecture encoding
  -> OS linking
  -> platform-specific artifacts under build/
```

## Native IR

Native IR, or NIR, is defined by the native-IR layer.[[src/target/shared/nir/]]

NIR is close to the shared IR but adds native build concerns:

- Target name.
- Final link symbols for merged functions and native `LINK` routing imports.
- Runtime helper declarations.
- Native call forms for built-ins that require runtime support.

Installed packages are decoded and merged into IR before NIR lowering; their
functions become ordinary NIR functions. NIR imports route native `LINK` calls,
and supported builtins are rewritten to runtime-call forms where needed.
[[src/target/shared/nir/lower.rs:merge_packages]]
[[src/target/shared/nir/lower.rs:link_routing_imports]]

`mfb build --nir` writes `<project>.nir`.

## Runtime Helper Selection

Runtime-helper detection is handled by the runtime-helper layer.[[src/target/shared/runtime/]]

The compiler walks IR values and resource cleanup requirements to select
runtime-helper families. `RuntimeHelper` contains `Abi`, `App`, `Audio`,
`Canvas`, `Datetime`, `Fs`, `General`, `Io`, `Math`, `Net`, `Os`, `Process`,
`Perf`, `Tcp`, `Term`, `Thread`, `Tls`, and `Udp`. `Perf` is compiler-injected
instrumentation rather than a source package.
[[src/target/shared/runtime/mod.rs:RuntimeHelper]]

Native-direct calls stay inline and do not require a runtime-call capability.
Other calls are mapped through `helper_for_call` and checked against the selected
backend's `capabilities().runtime_calls`; these tables are target-specific,
not a promise that every backend supports the same calls. `strings` has no
runtime-helper family. Source-companion functions compile through ordinary
function lowering.
[[src/target/shared/runtime/usage.rs:is_native_direct_call]]
[[src/target/shared/runtime/mod.rs:helper_for_call]]
[[src/target/shared/validate/capabilities.rs:validate_capabilities]]
[[src/target/win_x86_64/mod.rs:RUNTIME_CALLS]]

### Helper Requirement Analysis

`required_helpers` computes the exact set of `RuntimeHelper` families an IR
project needs, walking every function body and value recursively. Cleanup requirements are
not visible from plain runtime-call dispatch and are handled specially:[[src/target/shared/runtime/usage.rs:required_helpers]]

- **Resource-union binds.** A `Bind` of a resource type pulls in the helper for
  that type's close op. A `Bind` of a *resource-union* type drops by dispatching
  to each variant's close op (codegen-emitted, not a runtime call), so it pulls
  in the close helper for *every* variant of the union. The variant-close map is
  built once over all `union` types whose variants all map to a
  `resource_close_function`.
Otherwise, helpers come from `Call`/`CallResult` targets via `helper_for_call`,
skipping native-direct calls (`is_native_direct_call`).

The declared==used invariant is enforced by `validate_nir`, which is the
authoritative gate on NIR shape. It first rejects any runtime helper declared
more than once, then accumulates the set of *used* helpers while validating each
function, and finally adds the variant-close helpers for any resource-union type
that is the subject of a `Bind` (mirroring `required_helpers`). It then enforces
both directions as hard errors:[[src/target/shared/validate/mod.rs:validate_nir]]

- a used helper that is not in `module.runtime_helpers` is an
  `"NIR runtime call requires undeclared helper"` error;
- a declared helper that is not used is an
  `"NIR declares unused runtime helper"` error.

Capability gating is a separate check. `validate_capabilities` collects every
runtime call reached from the function bodies (every value an operation evaluates,
a `MATCH` `CASE` value and `WHEN` guard included), and for each non-native-direct
call rejects the build if the call is outside the backend's
`capabilities.runtime_calls` set (`"native backend does not support runtime
call"`). It additionally rejects any declared helper that is actually used by an
emitted call but has no `supported_helper_specs` entry in its family with a
non-empty return type, reporting `"native backend does not implement runtime
helper"`.[[src/target/shared/validate/capabilities.rs:validate_capabilities]]

The concrete ABI (registers, clobbers, fallibility) for each helper family is
owned by `./mfb spec memory runtime-helper-abi`.

## Native Validation

Native validation is handled by the native validator.[[src/target/shared/validate/mod.rs]]

It validates:

- Non-empty target fields.
- NIR project and function shape.
- Unique function and import names.
- Entry resolution.
- Runtime helper consistency.
- Backend runtime-call capability support.
- Native-plan and native-code-plan structural invariants.

Target-level `validate_project` is a no-op. Validation is therefore distributed
across the front-end passes, NIR validation, plan validation, code-plan
validation, and OS/linker checks rather than centralized in target project
validation.

## Native Plan

Native planning is implemented by platform-specific wrappers, one per target,
that delegate to a shared planner.[[src/target/macos_aarch64/plan.rs]][[src/target/linux_aarch64/plan.rs]][[src/target/shared/plan/]]

The native plan records:

- Target and project.
- Entry symbol.
- Required runtime symbols.
- External package symbols.
- Platform imports.
- Planned functions.
- Parameter storage.
- Stack slots.
- Labels.
- Planned operation descriptions.
- Calls and call kinds.

`mfb build --nplan` writes `<project>.nplan`.

## Native Object Plan

OS object/container planning is implemented per OS.[[src/os/macos/object.rs]][[src/os/linux/object.rs]][[src/os/windows/]]

The object plan is still a JSON planning artifact, not the final executable
container. It describes how the already planned native code will be arranged in
Mach-O, ELF, or PE terms:

- image base
- load commands or program headers
- segments
- sections
- code units
- data units
- defined symbols
- imported symbols
- symbol/string tables
- relocations

macOS object plans target a Mach-O layout; Linux object plans target an ELF
layout. The concrete segment/section regions are owned by
`./mfb spec linker object-plan`.

`mfb build --nobj` writes `<project>.nobj`.

## Native Code Plan

Native code planning is implemented by platform-specific wrappers, one per
target, that delegate to a shared code generator.[[src/target/macos_aarch64/code.rs]][[src/target/linux_aarch64/code.rs]][[src/codegen/]]

The native code plan records:

- Target and architecture.
- Project.
- Entry symbol.
- Imports.
- Data objects.
- Functions.
- Stack frames.
- Parameters and locations.
- Selected instruction operations for the target ISA.
- Relocations.
- Stack slots.

The code generator also adds:

- A program entry wrapper when an executable entry exists.
- Arena allocation and destruction helpers.
- Required runtime helper implementations.
- String data objects.
- Error string data used by entry/error paths.

`mfb build --ncode` writes `<project>.ncode`.

### MIR Boolean branch threading

At `-O1` and above, the row "Boolean materialization elimination" threads a
Boolean that meets its test through a join — the short-circuit `AND`/`OR`
value, a builtin's yes/no result, a Float comparison diamond. It runs in
`run_register_allocation` on the pre-selection stream, which every target
shares: after stack slot promotion and frame object merging (so the Boolean's
slot round trip is a register copy), after the `--mir` capture (so that dump is
the lowering's own output), and before `lower_to_mir`. The *test* is
`cmp_imm t, #0` then `b.eq|b.ne X` at the end of a run of blocks that fall into
one another holding nothing else but labels and `mov` copies into `t` (a
temporary's promoted slot, a nested join's value), where `t` and every copy's
source are integer virtual registers read by that one instruction alone in the
function and `X` is not one of the run's labels. Each block of the run is an
entry, with the register the value is in there. A predecessor of an entry that
reaches it by its own exit `b` or by falling into it is rewritten when its last
write of that register is `mov_imm 0|1|false|true` followed only by that exit —
the `mov_imm` goes and the predecessor ends in a `b` to where the test sends that
value — or a `cset v, cc` right after its own `cmp`/`cmp_imm`, reaching the
register through `mov` copies each read once and followed only by them and the
exit: the `cset` becomes `b.cc X` in place (`cc` inverted for a `b.eq` test), the
copies go, and the predecessor ends in a `b` to the instruction after the test's
branch (a fresh `bool_fall_N` label when it has none). The compare stays where it
was, adjacent to its branch, so `lower_to_mir` fuses the pair; on riscv64 it
selects to `rv.br` on the comparison's own operands. Every other predecessor
keeps entering; an entry is threaded only when each of them writes the entry's
register in its own block, and no run is threaded when one of its labels is named
by anything but a branch. Destinations are resolved through constant arms that,
rewritten, hold only their exit, and through blocks that only jump, so an
`OR`/`AND` chain leaves no `label; b` trampoline. The row repeats until nothing
is threaded: threading an outer join can leave an inner one's `cmp_imm t, #0;
cset v, eq|ne` (a `NOT`) as a new test (every round removes a `mov_imm` or a
`cset`, so it ends). Every instruction of every predecessor but the Boolean's
write and copies still executes, so the evaluation order of the condition is
unchanged; the stranded test blocks and the branches to the next instruction are
deleted by the Level-1 unreachable-code, fall-through inversion and block merging
rows after selection.
[[src/optimizer/opt2/boolbranch.rs:thread]]
[[src/codegen/engine/regalloc/builder_registers.rs:run_register_allocation]]

### MIR flag reuse

Two Level-2 rows of the MIR seam delete a compare whose answer the condition
flags already hold, by forward availability over the CFG on the SSA overlay
(one reverse-postorder sweep; a join keeps a fact only when every predecessor
carries the same one, so a loop header starts with none; only instructions
that write no flags on any backend — moves of a real register, immediate
loads, memory accesses, labels, branches — carry a fact forward). The fact is
either a compare (`lhs`, `rhs`, in order) or, on AArch64 and x86-64, an
`adds`/`subs` whose `dst` is a virtual register and whose operands are not the
zero register. "Check fusion with existing comparisons" deletes a compare equal
to the current compare fact. After `subs d, a, b` a `cmp a, b` of the same SSA
values is deleted for any reader (the flags are the subtraction's). After an
`adds`/`subs` of `d`, `cmp_imm d, 0` is deleted when every flag reader reachable
from it before the next definite flag setter (a search that declines on any path
leaving the function or any reader it cannot classify) reads only `eq`, `ne`,
`mi`, `pl` — or also `lt`, `ge`, `gt`, `le`, `vs`, `vc` once the fact has passed
the operation's own overflow branch on its not-overflowed edge (the fall-through
of `b.vs`, the target of `b.vc`), where V/OF is 0 as after the compare. No
unsigned condition qualifies: the compare's carry (AArch64 C = 1, x86-64 CF = 0)
is not the operation's. A deletion past the overflow branch counts for
"Checked-operation fusion", any other arithmetic one for "Compare elimination /
flag reuse". riscv64 has selected its compares into `rv.br` before this seam and
gets no arithmetic facts (`Backend::has_carry_flag`). What the allocator, the
frame and the later rows insert between a setter and its reader is flag-free,
and sinking does not move a flag-writing instruction into a block entered with
live flags. The branch that read the deleted compare reaches the post-frame
re-lowering either directly after the setter's own branch (a shared fused op,
which selects to the branch alone) or as a bare flag branch.
[[src/optimizer/opt2/flags.rs:fuse_with]] [[src/optimizer/opt2/flags.rs:readers_qualify]]
[[src/optimizer/opt2/sink.rs:sink]] [[src/optimizer/opt2/plans/flagslive.rs:live_before]]

### MIR block layout

The last rows of the MIR seam (`optimize_mir`, between instruction selection
and register allocation) place blocks; at `-O0` neither runs. At `-O1` and
above, the row "Hot/cold splitting" moves every *cold exit* off a conditional
branch's fall-through path. A cold exit is the label-free run between a
conditional branch and the label it targets that ends in `ret` or in a branch
to an error-return pad, and that calls an error constructor
(`_mfb_make_error_result`, `_mfb_rt_park_error`, `_mfb_build_error_loc`, or a
shared trap stub `_mfb_rt_raise_<n>`), ends
at a pad, or skips to a fallible call's success continuation (`call_ok_N`,
`call_value_ok_N`, `transform_call_ok_N`, `reduce_call_ok_N`,
`trap_route_error_N`). It moves, in stream order, behind a fresh
`cold_exit_N` label to the function's cold tail — after the body and the
builders' own out-of-line raise blocks, ahead of the error-return pads — and
the branch becomes its exact complement aimed at it, so the passing path falls
straight through. A block that branches anywhere before the tail stays where
it is: moved, that branch would point backwards, which the live-range analyses
would read as a loop. A user's early `RETURN` inside an `IF` is not cold and
stays. Then the row "Machine block reordering + fall-through inversion"
rewrites `br L1; b L2; L1:` into `br' L2; L1:`. Complements come from
`CodeOp::inverse_branch` (AArch64 condition pairs differing in bit 0, x86-64
`jcc` pairs likewise, `b.pl` the complement of `b.mi`) and, for riscv64's
`rv.br`, from its `cond` (`eq`/`ne`, `lt`/`ge`, `ltu`/`geu`). Neither row
changes what any instruction computes; output, error codes and error
locations are the same at every level.
[[src/optimizer/opt2/layout.rs:place_cold_exits]]
[[src/optimizer/opt2/layout.rs:invert_fallthroughs]] [[src/arch/ops.rs:CodeOp]]

### Register Allocation

Lowerings do not name physical temporary registers directly. `allocate_register`
mints an integer **virtual register**, carried in the instruction stream as the
sentinel `%vN`; `allocate_fp_register` mints a floating-point virtual register
`%fN`. After a function is fully lowered, a coloring pass rewrites every virtual
register to a physical
register, before the peephole pass and `finalize_frame` (which expect physical
names).[[src/codegen/engine/regalloc/mod.rs:allocate]] Before selection, after
stack slot promotion and before the Boolean branch threading row (see MIR
Boolean branch threading above), `-O2` merges frame objects with disjoint live ranges onto
shared slots and compacts the locals (row "Stack allocation merging / frame
compaction"; the contract is in `./mfb spec memory native-calling-convention`),
so the spill area and everything `finalize_frame` places start from the
compacted size.[[src/optimizer/opt2/framemerge.rs:merge]] On x86-64 at `-O1` and
above, `finalize_frame` first lays the function's stack objects out by use
density (row "Frame layout by use (x86)", plan-171-J): each allocator spill
slot, and each run of consecutive builder objects as one rigid block (a
builder may address several as one through a pointer), moves whole to a new
offset in descending order of accesses per byte, keeping its alignment, and
every `rsp` reference into it moves with it; a function with no spill slot, or
that uses `rsp` any other way, takes an address inside a spill slot or reads
across two objects keeps its layout.
[[src/codegen/engine/util/vreg_frame/frame_order.rs:order_by_use]]
`finalize_frame` ends — on
its frameless path too — in the machine finishing hook, where the rows that need
physical registers and final `sp` offsets run, in this order. First, on AArch64
at `-O1` and above, instruction combining rewrites two adjacent instructions
(three for a scaled index or a branch triangle) into the one the ISA has for
them — an address computed and then dereferenced into the access's own offset
or register index (`ldr_*_idx`), a shift feeding an add or subtract into a
shifted operand, a multiply feeding one into `madd`/`msub`, a shift and a low
mask (or two shifts) into `ubfx`/`sbfx`/`ubfiz`/`sbfiz` — the mask may come
first: `and_imm #(2^w−1)` then `lsl_imm #k` is `ubfiz #k`, and `and_imm
#((2^w−1) << k)` then `lsr_imm #k` is `ubfx #k` — and a branch around one
increment or negation, a `cset` feeding an add, or a `csel` of `x+1`/`−x`
against `x` into `csinc`/`csneg` — only where the intermediate register is dead
by the final-stream liveness (a compiled function's `ret` reads no allocatable
caller-saved register; any other `ret` or call reads every register) and never
naming `sp` where register 31 is XZR. riscv64 never receives these forms
(`Backend::combine_rules`); x86-64 runs its own rule set from the final-stream
hook (below).
[[src/optimizer/opt2/combine.rs:combine]] [[src/codegen/engine/mir/mir.rs:combine_rules]]
Then load/store pair formation merges two directly adjacent 8-byte loads or stores
through one base, 8 bytes apart and within the pair's −512…504 reach, into one
`ldp`/`stp` (never across a label, never a load into its own base or twice into
one register, never a save or restore of the frame's own save area — those stay
single, `./mfb spec memory native-calling-convention`; never two loads one of
whose words a single `str_u64` through the same base wrote within the 16
instructions before them, back to a label or an unconditional branch — a load
pair cannot take a value forwarded from a single store; never two stores either
of whose words a single `ldr_u64` through the same base reads within the 16
instructions after them, up to an unconditional branch (past a label the store
falls into) — a single load cannot take a value forwarded from a store pair;
nothing is reordered).
[[src/optimizer/opt2/machine.rs:finish]] [[src/optimizer/opt2/pairing.rs:pair_adjacent_accesses]]
[[src/optimizer/opt2/pairing.rs:reads_a_fresh_single_store]]
[[src/optimizer/opt2/pairing.rs:single_load_reads_the_pair]]
At `-O2` and above the row "Aggregate load/store combining" then pairs two such
accesses that up to eight instructions separate, by moving one of them to the
other: a store moves down to its partner (else the partner up), a load's partner
moves up (else the load down). The run between them must be straight-line code
of register-only instructions and plain `[base, #offset]` accesses — a label,
branch, call, `svc`, `ret`, `sp` adjustment, acquire/release or any other
operation ends the search — that names only identifiable registers, writes
neither the base nor the moved access's register (and, for a moved load, does
not read it either), and holds no access that could overlap the moved one: for
a moved store none at all except through the same base at a disjoint constant
byte range, for a moved load no store except that way (loads commute with
loads). No access whose data register or base is `x15`–`x18` moves (the
encoder's implicit scratch and the platform register), and no access through
`sp`: stack slots are the spills and locals a loop reloads every iteration,
and a value stored or reloaded through a pair on either side of such a round
trip loses store-to-load forwarding on Apple M2 (bug-1113). For the same reason
a pair is declined when, within 16 straight-line instructions, a load of either
half follows a `stp` or a store of either half precedes an `ldp`. The save-area
rule, the reach and the load rules are the adjacent row's. The pair then performs the
same two accesses at the same addresses with the same registers, and nothing
the run reads or writes can tell the access moved.
[[src/optimizer/opt2/pairing/distant.rs:pair_distant_accesses]]

At `-O2` and above on AArch64 and x86-64 (riscv64 has no flags), the row
"Checked-operation fusion" rewrites the unsigned-wrap check of a size addition
(`emit_checked_size_add`/`_immediate`: `add|add_imm d, …; cmp d, X; b.lo L`,
with `X` an addend and not `d`) into `adds|adds_imm d, …` and
`Backend::carry_set_branch` to the same `L` — the sum wrapped exactly when
`d < X`, which is the add's carry — when the immediate is one instruction's
(`Backend::adds_imm_encodable`), no operand is the zero register or `sp`, and
the flags are dead after the branch on both edges. Values, error codes and
raise sites are unchanged; only the flags after the branch differ.
[[src/optimizer/opt2/checkfuse.rs:fuse]]

Last in that hook, at `-O1` and above on AArch64 and x86-64 (riscv64 never),
the row "Shared function exits" keeps one copy of each repeated function exit.
A *tail* is a `ret` or `b`, with the run in front of it that holds no label, no
other block end (`b`, `ret`, `br_table`, `branch_self`), no `sub_sp`, no
pre-index access and no Win64 unwind annotation, so control enters it only at
its top and no prologue step is ever in one. The tails form a trie keyed on
instruction text (op and every field) read back from the end; a tail's share
depth is the deepest node another tail passes, at least
`Backend::shared_exit_min_length` instructions (AArch64 2; x86-64 3, since
`jmp rel32` is as long as `add rsp, imm8; ret`). Each node's kept copy is the
tail through it with the greatest share depth, then one whose run is not a
raise's (directly behind a call to an error helper or a shared trap stub), then
the latest end. Another
tail leaves for the kept copy only where the branch costs its path nothing that
matters, since a rewritten run pays a taken branch each time it runs. A label
`shared_exit_<n>` goes in front of the kept copy's instruction at the share
depth. If a conditional branch directly in front of the tail's last
share-depth instructions skips exactly them, to a label directly after them (a
failed call's propagation, `cbz x0, call_ok; <epilogue>; call_ok:`), that
branch is inverted to target `shared_exit_<n>` and the run goes, so the path
that does not exit falls through. Otherwise, if they hold a call or directly
follow one (a raise's `bl _mfb_make_error_result; bl _mfb_rt_park_error;
<epilogue>`), with only `shared_exit_<n>` labels between, they become
`b shared_exit_<n>`. Every other run stays in place,
so a success exit (result moves and the epilogue, behind no call) keeps its
own copy. Rounds repeat until one shares nothing, each new
label cutting its copy's tail. Then a branch to a `shared_exit_<n>` label
directly followed by `b X` goes to `X` instead, and the label goes once
nothing names it. Equal text does the
same thing from the same state wherever it sits — every operand is a register,
an immediate, a slot of the one frame, or a symbol or label resolved by name —
so only addresses change. On Win64 an `add_sp` stays directly before its `ret`
(the encoder's epilogue rule) and the moved code stays inside the function's
`.pdata` range, so the unwinder classifies every pc as it did in the copy it
replaced. Where the row runs, an error raise with a constant code loads its
arguments from the most site-specific to the least — line and column, then code
and message, then file — so each site keeps only its two location loads and a
branch, and one copy per function serves each error kind. Where the
shared-trap-stub row below runs, the code, message and file are the stub's, so
that copy is `bl _mfb_rt_raise_<n>` and the shared part after it is the
epilogue.
[[src/optimizer/opt2/shared_exit.rs:share_exits]] [[src/optimizer/opt2/shared_exit.rs:exit_shape]] [[src/optimizer/opt2/shared_exit.rs:thread_shared_labels]] [[src/codegen/error/emission/builder_error_emission.rs:emit_error_code_return]]

At `-O1` and above on every backend, except in a `--debug` build, the codegen
row "Shared out-of-line trap stubs" moves the part of a raise that does not
depend on the raising site into a module-level stub. A raise passes
`_mfb_make_error_result` the file (C argument 0), line (1), column (2), code (3)
and message (4) and then parks the result unless it is an out-of-memory
re-entry. Its key is (the code if it is a constant, else none; the message's
data symbol; the file's data symbol, `_mfb_str_empty` for no file; whether it
parks). Each distinct key gets one stub, `_mfb_rt_raise_<n>`, numbered in the
order raises first lower. A site loads a computed code into argument 3 first,
then its line and column into arguments 1 and 2, then calls the stub. The stub
is a synthesized error helper (allocated and framed like
`_mfb_rt_locate_error`). It loads a constant code, the message and the file,
calls `_mfb_make_error_result`, then `_mfb_rt_park_error` if the key parks, and
returns with the error `Result` in the result registers. That is the site's
former sequence in its former order, so every error keeps its own location.
The site's location registers are never written before the stub's
`_mfb_make_error_result` call reads them. The stubs are lowered with the
relocation-gated helpers ahead of the park's gate, only those some function's
relocation names; a raise lowered after that point stays inline. Final-stream
liveness treats a call to a stub as reading every register outside the
allocation pool, as it does a compiled function. Block layout treats one as an
error constructor. Check elimination attributes a stub's raise by the stub's
code. `-v` reports the sites that call a stub.
[[src/optimizer/raise_stubs.rs:intern]] [[src/codegen/error/emission/raise_stub.rs:lower_raise_stub]] [[src/codegen/engine/builder/module_finish.rs:lower_relocation_gated_helpers]]

Every function's stream — compiled and hand-written alike — is routed through
the MIR once more at the end of module lowering (`route_function_through_mir`)
and selected for the last time; the final-stream machine hook runs right after,
where nothing will select, allocate or frame the stream again. On x86-64 at
`-O1` and above, instruction combining runs there last, after the two rows
below (so it folds a reload only into an `and`/`orr`/`eor` neither a bit test
nor a logical immediate took), with the x86 rule set
(`CombineRules::X86`, plan-171-J): an `add_imm`/`sub_imm` address folded into
an access's `disp32` (0 to `i32::MAX`), an `add` address dereferenced at offset
0 into a `[base + index*size]` access, `lsl #1–3` feeding an `add` into one
`lea`, and a 64-bit reload feeding one operand of `add`/`sub`/`and`/`orr`/
`eor`/`mul` into that operation's memory operand — each only where the
intermediate register is dead by the same final-stream liveness.
[[src/optimizer/opt2/combine/memory.rs:load_fold]]
At `-O1` and above the compare-and-branch row runs there: a compare with zero and its
`b.eq`/`b.ne` become AArch64 `cbz`/`cbnz` (`b.lt`/`b.ge` a `tbnz`/`tbz` of the
sign bit), and `mov_imm m, 2^k; and t, r, m` plus a zero test become a single-bit
`tbz`/`tbnz` (x86-64 `test`/`bt` + `jcc`, riscv64 `andi`/`slli` + branch) — only
where the condition flags are dead after the branch on both edges and every
register a deleted instruction wrote is dead, by a liveness that treats any call
it cannot vouch for, a hand-written function's `ret` and a branch out of the
function as reading every register. A compare against a register holding a known
zero becomes a compare with the immediate (riscv64: the `zero` register).
[[src/optimizer/opt2/machine.rs:finish_selected]] [[src/optimizer/opt2/cbranch.rs:form]]
[[src/optimizer/opt2/plans/flagslive.rs:dead_after]] [[src/optimizer/opt2/plans/reglive.rs:analyze]]
After it, the final-stream half of logical-immediate combining turns
`mov_imm m, K` and a register `and`/`orr`/`eor` reading `m` into one
`and_imm`/`orr_imm`/`eor_imm` when the target encodes `K` and the same liveness
proves nothing else reads `m` — the hand-written bodies' masks; the builder
functions' and the vreg-built helpers' were combined before allocation, on the
SSA overlay.
[[src/optimizer/opt2/logimm.rs:combine_final]]
Then, on AArch64 at `-O1` and above, a field written into a value in base
instructions becomes one bit-field insert: `and_imm h, D, #~F`, a value with
no bit outside the field `F` (`lsl_imm`, `and_imm`+`lsl_imm`, `ubfiz`,
`add_shift … lsl` for a field that runs to bit 63; `lsr_imm`, `lsr_imm`+
`and_imm`, `ubfx`, a low-mask `and_imm` for a field at bit 0) and the
`orr`/`add`/`eor` joining them (the two share no bit, so all three are the same
value) become `bfi`/`bfxil`, with one `mov` when the result register is neither
`D`'s nor free to take it. The hole and the value's instructions (and a dead
`mov_imm` between them) are dropped only when nothing else touches their
registers before the join and the same final-stream liveness proves them dead
after it; `D` and the inserted source must reach the join unwritten. It runs
after the logical-immediate row because a hand-written body's hole is the
`and_imm` that row makes. x86-64 and riscv64 have no such instruction.
[[src/optimizer/opt2/bitinsert.rs:form]]

At `-O2` and above two more rows of "Compare elimination / flag reuse" run
there. On x86-64, before the logical-immediate and combine rows, a `cmp_imm d, 0`
directly after an `and`/`orr`/`eor` (register, immediate or memory form, no zero
register) that wrote `d` is deleted: the operation already set SF, ZF and PF from
`d` and cleared CF and OF, exactly as the `test d, d` the compare encodes as
(`Backend::logical_ops_set_flags`; AArch64 `and` writes no flags). After every
other flag row, on AArch64 and x86-64, a `cmp`, `cmp_imm`, `fcmp_d` or `fcmp_zero_d` whose
flags are dead after it on every path (`plans::flagslive`) is deleted — mostly a
compare whose branch CFG simplification removed because it targeted the next
label.
[[src/optimizer/opt2/flags/final_stream.rs:reuse_logical_flags]]
[[src/optimizer/opt2/flags/final_stream.rs:drop_dead_compares]]

At `-O1` and above, on AArch64 and x86-64 (the backends with a carry flag,
`Backend::has_carry_flag`), the carry-chain row runs after the dead-compare row:
an `add_carry`/`sub_borrow` whose carry-out register is next named by an
instruction that reads it as its own carry-in (the same op), or by a register
`add` of it and a real register, with only flag-preserving instructions between
(`plans::mark::flag_preserving`: no label, terminator, call, or flag writer),
links to that reader through the carry flag. The reader is marked `carry_flag`
`in` and its carry-in field becomes `xzr`; when the carry register is dead after
the reader (`plans::reglive`), the producer is marked `out` and its carry-out
field becomes `xzr`; an `add` reader becomes `add_carry dst, xzr, x, xzr, xzr`,
only where the flags are dead after it (`plans::flagslive`); and an `in` step
that discards its own carry becomes `through`. No flag-liveness user or
inserting row runs after it: `flagslive` sees a marked op as transparent.
[[src/optimizer/opt2/carrychain.rs:form]] [[src/arch/carry_flag.rs:CarryFlag]]

Last in the hook, on AArch64 at `-O1` and above (`Backend::supports_writeback_access`;
x86-64 memory operands and RV64GC loads never update their base), the row
"Pre/post-index addressing formation" folds an in-place address step `add_imm b, b, #k`
/ `sub_imm b, b, #k` (`k` → `−k`) into a load through `b` within eight instructions of
it, which then writes `b` back itself:

| Order | Load offset | Becomes |
|---|---|---|
| load, then step | 0 | post-index, `[b], #k` |
| load, then step | `k` | pre-index, `[b, #k]!` |
| step, then load | 0 | pre-index, `[b, #k]!` |
| step, then load | `−k` | post-index, `[b], #k` |

The load is a plain single (`ldr_u64` … `ldr_q`, which become the `ldr_*_wb` ops) or an
`offset`-addressed `ldp` (whose `addressing` becomes `pre`/`post`); it stays where it is
and the step is deleted. Stores are never folded: on Apple M2 a short loop of
post-indexed stores — the allocator's zero fill, a few-byte string copy — ran slower
than `str` + `add`. The forward scan is tried first; the first instruction
naming `b` in a register field decides, and a label, any branch or `ret`, a call, `svc`,
`sub_sp`/`add_sp` or an unrecognized register spelling ends the scan. `b` is `x0`–`x28`
but never `x15`–`x17` (the encoder's implicit scratch) or `x18` (the platform register),
so nothing between the two writes `b` without naming it; no destination is `b`
(UNPREDICTABLE with write-back) or `x29`/`x30`; the amount fits the form (a single's
signed imm9 −256…255, a pair's imm7 in multiples of its width). Because the loads that
result write their base, the row is the last statement of the hook: nothing after it
re-selects, re-allocates or reasons about registers, and a row added to the hook goes
before it. Copy loops are the main case — `emit_block_copy_advance`'s
`ldr; str; add; add` becomes `ldr …, #8; str; add`.
[[src/optimizer/opt2/writeback.rs:fold]]
[[src/codegen/engine/mir/mir.rs:supports_writeback_access]]

Once every function of a program module is assembled and its deferred
relocation libraries are bound, the Level-1 row "Identical code folding" runs
over the whole function list, before the native code plan is built (so the
`-ncode` dump and every later stage see its result). Two functions fold when
their finished code is the same: the same instructions with every field equal,
where a field naming one of the function's own labels compares by the label's
first-appearance index and a field naming the function's own symbol compares as
"self"; the same frame size and callee-saved set; the same stack slots; and the
same relocations (target, with self as "self", intent, binding and library).
Every other symbol a function names is compared by name. Of each group the
program entry `_main`, or else the earliest function in plan order, survives;
the others are removed and every instruction field and relocation that named
one names the survivor instead — never a field naming a label of the function
it is in, which may be spelled like a symbol. The rounds repeat until one folds
nothing, since a redirect can make two callers identical. Nothing can observe
the shared address: functions are not comparable (`./mfb spec language types`),
a function value is a closure descriptor in data, and data objects carry no
relocations. `-O0`, a `--debug` build and a module with no program entry fold
nothing; `-v` reports the removed functions.
[[src/optimizer/icf.rs:fold]] [[src/optimizer/icf.rs:fold_key]]
[[src/codegen/engine/builder/lower_module.rs:lower_module_for_platform]]

After folding, the Level-2 row "Code layout / block placement" orders the
program's functions; the native code plan lists them, and the image lays its
text out, in that order. Without it — at `-O0` and `-O1`, in a `--debug` build
and for a module with no program entry — functions keep lowering order. The row
reads a static call graph from the plan: every instruction field naming
another function's symbol (a call, or a callback's or thread entry's address)
is a site, and every relocation target no field names is one more. A site is
cold when its block (from a label to the next) begins with a `cold_exit_` or
error-return-pad label or calls an error constructor, or when it names one; a
site's loop depth is the number of backward branches whose span holds it,
counted to three. The entry `_main` has frequency 1; over the strongly
connected components of the hot sites, callers before callees, each hot site
from another component adds `freq(caller) × 8^depth` to its callee (capped at
`1e30`), so recursion adds nothing. A function the entry does not reach through
hot sites is cold. The hot functions are clustered by C3: visited by frequency
per instruction, highest first, each function's cluster is appended to that of
its heaviest caller unless that edge brings at most a tenth of its frequency,
the merged cluster would exceed 4,096 instructions, or the merge would leave
the caller's cluster with less than an eighth of its density. The clusters
follow by density, then every cold function in lowering order; every tie
breaks on lowering order, so the result depends only on the plan. Only whole
functions move: no function ends in anything but an unconditional terminator,
every reference between functions is a relocation resolved after layout, and
branch relaxation works within one function, so no instruction changes and
the text is the same size. The entry is found by symbol in every container
writer, and the Win64 `.pdata` records are sorted by address when written.
`-v` reports the functions placed at a new position.
[[src/optimizer/order.rs:order]] [[src/optimizer/order.rs:sites_of]]
[[src/optimizer/order.rs:frequencies]] [[src/optimizer/order.rs:cluster]]
[[src/os/windows/link/unwind.rs]]

Every virtual-register id comes from one source per compilation: `allocate_register`,
the standalone helpers' `Vregs::next` and the optimizer's GVN all draw from
`mint_vreg`, which `lower_module_for_platform` resets at the start of each module, so no
two minters can produce the same name within a stream and a module always compiles to
the same ids.[[src/codegen/engine/regalloc/mod.rs:mint_vreg]] [[src/codegen/engine/regalloc/mod.rs:reset_vreg_ids]]

A register operand is a typed `abi::Reg`, never text. It is a minted virtual register,
an ABI role (`c_arg`, `mfb_return`, …), a role token the ABI module defines (the zero,
link and stack-pointer registers, the pinned arena and current-thread registers, the
`SCRATCH`/`LOCAL` hand-allocation banks), or a physical register the allocator or a
backend chose (`Reg::physical`). It has no conversion from a string, so emission code
cannot name a register by hand; `CodeInstruction::field` rejects text in a register
field, and `physical_field` is the backends' post-allocation
entry.[[src/target/shared/abi.rs:Reg]] [[src/codegen/engine/builder/code_impl.rs:field]]

The integer and FP/SIMD classes have separate physical files that never
interfere, so each is colored by an independent linear-scan pass over its own
operands.

A `Float` value is **`d`-register-native**: its canonical
home is a `d`-register, not a general-purpose register holding the bit pattern. A
float arithmetic result, a unary negation, and a `Float` local/global load all
carry their FP virtual register (`%fN`) directly in the value, so chained
arithmetic (`fadd d, d, d`), `fcmp` comparisons, the FP-domain finiteness check
and a `Float` local store/load (`str d`/`ldr d`) all stay in the FP
domain with no `fmov`-to-GPR shuttle and no stack traffic as integer bits. A GPR
copy is materialized **lazily**, through a single choke point, only at the
consumers that genuinely need the raw bits: integer/bitwise reinterpretation,
`toString`/print formatting, `toInteger`/`toByte`/`toFixed` conversion, map-key
hashing, comparison spill, collection/record/closure-env element stores, call
arguments and returns (the `Float` arg/return ABI still travels in a GPR), and
thread marshalling. Storing a `d`-native float writes the same 8 bytes a `str x`
would (`str d`), so copy/transfer/golden output is unchanged — only the in-flight
register class differs. (`MOD`/`^` run
dedicated scalar kernels — their FP working set is allocator-placed virtual
registers plus the fixed `d0`–`d7` input/scratch bank — and stay GP-native.)

The nine `vector::` shapes (`vector.Float2` … `vector.Integer4`, matched by their
package-qualified identity — a bare `Float3` is a user type) are
**register-native** the same way. A constructor keeps one scalar value per lane
and no block, and a field read returns the lane. An inlined op (`scale`, `dot`,
`cross`, `length`, `distance`, `lerp`, `normalize`, over re-evaluation-safe
operands) builds its result from lanes. The N×8-byte block is built only at a
storage boundary: a binding the analysis could not keep in lanes, a
collection/record store, a call argument, or a return. A returned vector's block
is claimed as the function's result, so it is built once and not copied.
[[src/codegen/builtins/vector/builder_vector_inline.rs:vector_field_count]]
[[src/codegen/builtins/vector/builder_vector_inline.rs:vector_value_as_block]]
[[src/codegen/engine/control/builder_exits.rs:lower_returned_value]]

Scalar Float contraction runs before register allocation, independently of the
optimization dial. `fuse_scalar_fma` counts reads across the lowered instruction
list and scans multiplies in instruction order. A candidate must be `fmul_d`
with FP virtual-register inputs and output, distinct output/input registers,
and exactly one read of the product. That later read must be a register operand
of `fadd_d` or `fsub_d`. No multiply input or product may be redefined between
the instructions, and no label may intervene. Physical-register math kernels
are excluded from this recognizer.
[[src/codegen/compiler/opt/fma_fusion.rs:fuse_scalar_fma]]

| Consumer | Replacement | Exact expression before final rounding |
| --- | --- | --- |
| `p + c` or `c + p` | `fmadd_d` | `a*b + c` |
| `p - c` | `fmsub_d` | `a*b - c` |
| `c - p` | `fnmsub_d` | `c - a*b` |

The scan rewrites the consumer immediately and removes fused multiplies at the
end. It does not reassociate expressions or rescan a fused consumer as an add;
competing products feeding one add therefore cannot both be absorbed. These
are current selection details; source-level observation boundaries and eligible
forms are described in `./mfb spec language operators`.
[[src/codegen/compiler/opt/fma_fusion.rs:fuse_scalar_fma]]

Fused instructions perform one rounding of the combined exact expression;
there is no independently rounded product to overflow. This does not make
arbitrarily reassociated expressions equivalent. The x86-64 emitter uses FMA3
instructions directly; there is no non-FMA software path or unfused substitute
for older x86 CPUs. The RISC-V emitter uses the double-precision fused
instructions. Running the emitted instructions requires the corresponding
hardware support.
[[src/arch/x86_64/encode/emitter/instruction.rs:encode_instruction]]
[[src/arch/riscv64/encode/emitter.rs:emit_instruction]]

On AArch64, an FP value live across a call may use callee-saved `d8`–`d15`.
Call survival is determined by the selected target's register model; SysV x86-64
has no callee-saved XMM bank.
[[src/codegen/engine/regalloc/analysis.rs:caller_saved_mask]] A loop-carried float accumulator — a non-escaping `Float` local
assigned in a loop body — is **promoted** to a `d`-register held across the whole
loop: loaded from its slot once on entry, read and updated in the register each
iteration, and stored back once on exit, so the per-iteration slot round-trip
disappears. A local whose address is taken, or that is touched inside a nested
loop, is never promoted (its slot stays authoritative).

The allocator is split into two layers so every backend reuses the
core:

- **ISA-neutral core**: the virtual-register
  representation, the liveness analysis, and the linear-scan coloring.
  It names no physical registers.[[src/codegen/engine/regalloc]]
- **Per-ISA register model**: the `RegisterModel`
  trait answers every register question — the allocatable banks and their class
  (integer `x0`–`x30` vs FP/SIMD `d0`–`d31`, where `d_n` aliases the low 64 bits
  of the NEON `v_n`), the caller/callee-saved partition per class, ABI-pinned and
  scratch registers, and the per-class spill/reload emitters. FP spills are
  128-bit `str q`/`ldr q` into 16-byte slots — an FP virtual register can carry a
  SIMD vector (the `math::` kernels' working file), and a 64-bit `str d` would
  drop its high lane. All three ISAs — AArch64, x86-64, and RISC-V 64 —
  implement the trait.[[src/target/shared/regmodel.rs:RegisterModel]] [[src/arch/aarch64/regmodel.rs:Aarch64RegisterModel]]

Linear scan is the only allocation method: it computes liveness over the
lowered stream and colors the integer class by live interval, spilling to a
stack slot under pressure (so a deeply nested expression never fails — it
spills); an integer value live across an internal runtime-helper call is spilled
because that call clobbers the entire integer bank in the allocator model. User
functions, external C calls and the audited arena helpers (`_mfb_arena_alloc`,
`_mfb_arena_free`, `_mfb_rt_drop_owned_collection`) use the target's caller-saved
mask instead (`./mfb spec memory native-calling-convention`).
[[src/codegen/engine/regalloc/analysis.rs:call_clobber_mask]] Which value spills is a choice at `-O1` and above: when
no register is free for the value being colored, it takes the register of an
active value whose spill priority is lower than its own, and that value spills
instead. Priority is a value's accesses, each weighted `8^loop depth` (depth =
the CFG back edges spanning the instruction, capped at 3), divided by its
interval length — so a long-lived value touched rarely (a promoted local) goes
to memory before a loop temporary. At the same levels a value occupies its
register only over its busy runs, not the span from first to last mention:
two values whose runs never meet may share a register, which matters because
the lowering reuses one virtual register across separate loops. Every access
of a spilled value is then scheduled as a one-instruction interval that must
also get a register; when none is free, the lowest-priority value busy at that
instruction and not named by it spills to make room. At `-O0` a value holds its
register over its whole span and the value being colored always spills.
[[src/codegen/engine/regalloc/spill_costs.rs:SpillCosts]] [[src/codegen/engine/regalloc/analysis.rs:Liveness]]
A spilled value is reloaded into a free scratch register
at each use; when every allocatable register is live there, the allocator
**evicts** one the instruction does not name — saving it to an evict slot before
the instruction and restoring it after. The allocator runs after instruction
selection, so on RISC-V 64 that instruction can be a compare-and-branch (`rv.br`,
a block terminator with two successors). There the restore after the branch
covers only the fall-through edge, so the taken edge is split: the branch is
retargeted to a fresh label that restores the victim and jumps to the original
target. No flag-reading branch has a register operand, so no other target ever
evicts around a terminator.[[src/codegen/engine/regalloc/linear_scan.rs:run]]
[[src/codegen/engine/regalloc/evict_edges.rs:fresh_label]]

A call and a `ret` name no argument or result operand, so an argument register
looks free between its setup and the call. A target whose register model sets
`models_call_argument_reads` (x86-64, SysV and Win64) adds what is implicit to
the allocator's physical liveness: a forward reaching-definitions pass over the
model's `call_argument_registers` (the internal argument and result bank, the
syscall arguments and the closure environment) makes every `bl`/`blr`/`svc`, and
the last instruction of every block that leaves the function, read the argument
registers whose definitions reach it. At entry the function's own parameters
reach (a helper of unknown arity: every parameter register and the closure
environment), plus any argument register the body reads before writing. A call
kills what it destroys — a `bl`/`blr` the caller-saved registers that are not
also callee-saved, a `svc` only `syscall_clobbers` (`rax rcx r11`) — so a result
read after a call is busy only from the call; the kill marks nothing busy at the
call itself, and the clobber constraint for a value live across a call is
unchanged. A callee-saved argument register (`rbp`, `r13`) survives a call, so its
definition keeps reaching later calls. That is what lets x86-64 keep its argument
registers in the allocatable pool (`./mfb spec architecture
x86_64-instruction-set`). The allocator also reads a hand-built helper's neutral
register tokens (allocated before selection) at the register each realizes to
(`token_physical_index`). AArch64 and riscv64 do not set the flag; their
liveness is unchanged.[[src/codegen/engine/regalloc/call_reads.rs:CallReads]]
[[src/target/shared/regmodel.rs:models_call_argument_reads]]
### The CodegenPlatform Seam

The shared code generator is OS-independent.[[src/codegen/engine/builder/mod.rs]]
Platform-specific emission is exposed through the `CodegenPlatform` trait,
implemented by the target wrappers.[[src/target/macos_aarch64/code.rs]][[src/target/linux_aarch64/code.rs]][[src/codegen/engine/types/types.rs:CodegenPlatform]]

The seam carries two kinds of platform knowledge: ABI struct layouts queried as
scalar accessors, and `emit_*` methods that splice platform-specific
instructions into the helper bodies.

**`termios` layout.** Raw-input mode (used by `term`/raw console input) toggles
`ECHO`/`ICANON` and sets the `VMIN`/`VTIME` control characters directly in a
stack `termios` struct, so the generator must know that struct's per-OS shape:

| accessor | macOS | Linux |
| --- | --- | --- |
| `termios_size` | 72 | 60 |
| `termios_lflag_offset` | 24 | 12 |
| `termios_lflag_width` | 8 | 4 |
| `termios_cc_offset` | 32 | 17 |
| `termios_echo_flag` (ECHO) | 8 | 8 |
| `termios_icanon_flag` (ICANON) | 256 | 2 |
| `termios_vmin_index` (VMIN) | 16 | 6 |
| `termios_vtime_index` (VTIME) | 17 | 5 |

**`stat` mode offset.** `stat_mode_offset` gives the byte offset of `st_mode`
within the platform `stat` struct, used by file-/directory-existence checks: 4 on
macOS, 16 on Linux AArch64/RISC-V, and 24 on Linux x86-64.
[[src/target/linux_x86_64/code.rs:stat_mode_offset]]
[[src/target/linux_common/code.rs:stat_mode_offset_stays_per_arch]]

**libc call decoration.** `emit_external_call` emits a `bl` to a libc function named
by its platform-independent base (e.g. `socket`, `getaddrinfo`): macOS prepends a
leading `_` and routes through libSystem (`emit_libsystem_call`), Linux uses the
name verbatim through libc (`emit_linux_c_call`). The `net` helpers marshal
socket calls onto this seam.[[src/target/macos_aarch64/code.rs:emit_external_call]]

**`emit_*` strategies.** Beyond `emit_external_call`, the trait exposes one method
per platform-divergent operation — program exit, write/poll/terminal IO, path
existence/stat, current/temp directory, fs path operations, errno, file
open/read/close/sync/seek, rename, `mkstemps`, directory open/read/close,
`realpath`, arena map/unmap, variadic calls, and the app-mode entry/IO/term
helpers. Each implementation supplies the OS-correct syscall or libc sequence
for that operation. On macOS `realpath` binds libSystem's POSIX entry point,
`_realpath$DARWIN_EXTSN` — the symbol `<stdlib.h>` binds — never the bare legacy
`_realpath`, whose `getcwd` scans every parent directory of a relative path and
costs a directory read per call.[[src/target/macos_aarch64/code.rs:DARWIN_REALPATH_SYMBOL]]

**Windows marshalling buffers.** Every Windows path and environment seam calls a
wide (`*W`) Win32 API, converting UTF-8 to UTF-16 with `MultiByteToWideChar` and
back with `WideCharToMultiByte` through arena buffers. Each such buffer carries
an 8-byte header holding its block size, so whoever reads it last frees it
without tracking the size.[[src/target/win_x86_64/code.rs:MARSHAL_HEADER]] A
seam frees its own scratch before it returns. A UTF-8 input's UTF-16 copy is
sized to the string (`n` bytes never need more than `n + 1` UTF-16 units); a
Win32 call that writes a path or an environment value gets a 64 KiB buffer (the
32 768-wchar maximum), and the host, user and executable-name queries a 4 KiB
one (2 048 wchars).[[src/target/win_x86_64/code.rs:emit_wide_alloc_for_utf8]][[src/target/win_x86_64/code.rs:emit_os_wide_string]] Three seams
return arena memory instead of a host pointer — `emit_env_get`,
`emit_os_wide_string` and `emit_environ_pointer` — each as one block sized to
its answer (the environment's pointer array and all its strings share one). The
shared consumer releases it with `emit_release_marshalled` after copying it, at
the helper's single exit with the four result registers carried across the
call.[[src/codegen/engine/types/types.rs:emit_release_marshalled]][[src/codegen/builtins/os/gen_shared.rs:emit_release_marshalled_result]]
`emit_opendir`'s `DIR` belongs to the caller until `emit_closedir` frees it, and
`emit_opendir` frees it itself when the search cannot start. The `os::args`
vector is built once at entry and never freed.
`scripts/test-winleak.sh` checks on a Windows host that no seam's live bytes grow
with its call count.

**`random_bytes`.** `emit_random_bytes` fills a buffer with OS entropy; the macOS
and Linux backends call `getentropy` (decorated `_getentropy` on macOS via libSystem,
verbatim on Linux via libc). Windows uses `BCryptGenRandom`.
[[src/target/macos_aarch64/code.rs:emit_random_bytes]]
[[src/target/win_x86_64/code.rs:emit_random_bytes]]

## Architecture Encoding

Architecture-specific instruction encoding is handled by the selected AArch64,
x86-64, or RISC-V encoder. [[src/arch/aarch64]] [[src/arch/x86_64]] [[src/arch/riscv64]]

The encoder consumes the native code plan and produces an `EncodedImage` with:

- text bytes
- data bytes
- symbols
- relocations
- imports
- entry symbol

The encoder handles the selected ISA's instruction forms and ABI details used by the
native code plan.

## Linking and Executable Writing

The final executable writers are per OS. [[src/os/macos/link/]]
[[src/os/linux/link/]] [[src/os/windows/]] They patch relocations in the encoded text, resolve the
entry symbol to a text offset, encode the OS executable container, and write the
output. macOS emits a single Mach-O `build/<project>.out`; Linux emits one ELF
per flavor (`build/<project>-glibc.out`, `build/<project>-musl.out`) into
the one output directory, and chooses static vs. dynamic by whether external
imports are present. Windows emits `build/<project>.exe` as PE32+.
App output shapes are specified in `./mfb spec architecture artifacts`.

The container byte details — Mach-O segments and the ad hoc code signature,
`libSystem` imports and import stubs; the ELF static/dynamic split, PLT/GOT,
per-flavor `DT_NEEDED`/interpreter selection, and `0755` permissions — are owned
by the linker spec: `./mfb spec linker macos-aarch64`,
`./mfb spec linker linux-aarch64`, `./mfb spec linker static-and-dynamic-output`.

## Runtime Value Memory Model

Native code generation realizes the language's value semantics over a per-arena
heap of flat, pointer-free blocks: copies are a single `arena_alloc` + byte copy,
ownership is established by copy-insertion at long-lived store sites, and owned
non-escaping locals are freed at scope exit. A value of a recursive type is the one
exception to "pointer-free": it is a graph of separate blocks, copied at every store
by a non-recursive graph copy (or moved at its source's last read) and freed by its
owner through a non-recursive graph drop, including the elements a collection discards
in place. The `memory` spec is the authority
for the value layout, arena mechanism, and scope-drop frees —
`./mfb spec memory heap-values` and `./mfb spec memory arenas`.

## See Also

* ./mfb spec memory heap-values — the flat-block value layout
* ./mfb spec memory arenas — the arena allocator and scope-drop frees
* ./mfb spec memory runtime-helper-abi — per-helper register/clobber/fallibility ABI
* ./mfb spec linker object-plan — Mach-O/ELF object layout planning
* ./mfb spec linker macos-aarch64 — Mach-O executable encoding
* ./mfb spec linker linux-aarch64 — ELF flavors and dynamic linking
* ./mfb spec linker static-and-dynamic-output — static vs. dynamic output selection
* ./mfb spec language memory-semantics — the source-level ownership model
