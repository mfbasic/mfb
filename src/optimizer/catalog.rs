//! The landed-row catalog: the single code-level description of every
//! optimization pass the compiler ships, in pipeline order.
//!
//! Two consumers render from it, so the pass list can never fork: the build
//! CLI's `-v` fire-count lines (`Reporter::opt_stats`) and the
//! `mfb man optimizations` guide page, whose pass table is substituted from
//! [`render_markdown_table`] at display time (the `{{optimizer-catalog}}`
//! marker in `src/docs/man/optimizations/package.md`). The forward-looking
//! design catalog — every row considered, landed or not — stays in
//! `planning/optimizations.md`; this module describes only what ships.

use std::sync::atomic::{AtomicU64, Ordering};

use super::stats;

/// One landed dial row.
pub(crate) struct Row {
    /// The catalog row name (matches `planning/optimizations.md`).
    pub(crate) name: &'static str,
    /// The dial level that enables the row (`level_enabled`).
    pub(crate) level: u8,
    /// Where the pass runs: `NIR` (structured native IR, before storage
    /// planning), `MIR` (selected stream, before register allocation),
    /// `machine` (after register allocation).
    pub(crate) stage: &'static str,
    /// One-line user-facing description for the man page table.
    pub(crate) summary: &'static str,
    /// The row's process-wide fire counter (`optimizer::stats`).
    counter: &'static AtomicU64,
}

impl Row {
    /// How many times the row has fired so far in this process.
    pub(crate) fn fired(&self) -> u64 {
        self.counter.load(Ordering::Relaxed)
    }
}

/// Every landed dial row, in pipeline order.
pub(crate) fn rows() -> &'static [Row] {
    static ROWS: &[Row] = &[
        Row {
            name: "Literal `LET` folding",
            level: 1,
            stage: "NIR",
            summary: "Replaces a read of a module-level `LET` whose value is a \
                      number or Boolean literal with that literal, so the value \
                      is an immediate instead of a memory load. Code that can \
                      run while module-level bindings are still being \
                      initialized keeps its reads.",
            counter: &stats::LETS_FOLDED,
        },
        Row {
            name: "Leaf function inlining",
            level: 1,
            stage: "NIR",
            summary: "Replaces a call to a one-line numeric or Boolean helper \
                      (`RETURN <expression>`, calling no function of the \
                      program) with the helper's expression when every argument \
                      is a plain variable or literal. An error inside it still \
                      reports the helper's own line and column. A helper that \
                      computes a `Float` result keeps its call, so that result is \
                      still checked where the helper returns it.",
            counter: &stats::LEAF_CALLS_INLINED,
        },
        Row {
            name: "Constant folding",
            level: 1,
            stage: "NIR + MIR",
            summary: "Evaluates constant expressions at compile time — only when \
                      provably non-trapping. A constant that would trap at runtime \
                      (`MAX + 1`, `1 / 0`) is left in place so the trap still fires \
                      exactly as written.",
            counter: &stats::CONSTANT_FOLDING,
        },
        Row {
            name: "Algebraic simplification",
            level: 1,
            stage: "NIR",
            summary: "Identity rewrites: `x * 1`, `x + 0`, `x / 1`, `x ^ 1`, \
                      `s & \"\"`, `b AND TRUE`, `NOT NOT b`, and the exact-IEEE \
                      Float subset (`x * 1.0`, `x / 1.0`, `x - 0.0`).",
            counter: &stats::ALGEBRAIC_SIMPLIFICATION,
        },
        Row {
            name: "Strength reduction (non-loop)",
            level: 1,
            stage: "NIR",
            summary: "Replaces an expensive checked operation with a cheaper one \
                      raising the identical error: `x * 2` becomes `x + x`, \
                      `x ^ 2` becomes `x * x`.",
            counter: &stats::STRENGTH_REDUCTION,
        },
        Row {
            name: "Division-by-constant lowering",
            level: 1,
            stage: "MIR",
            summary: "Replaces an integer division or `MOD` by a constant with a \
                      multiply by a precomputed reciprocal and shifts, giving the \
                      identical quotient and remainder for every value. A literal \
                      divisor other than `0` or `-1` also drops the divide-by-zero \
                      and overflow checks, which can never fail. A division by `0` \
                      or `-1` is left as written, so its error still happens.",
            counter: &stats::DIVISIONS_BY_CONSTANT,
        },
        Row {
            name: "Constant propagation",
            level: 2,
            stage: "MIR",
            summary: "Replaces registers proven (on SSA) to hold the same \
                      constant on every path — across branches and joins the \
                      block-local folder cannot see past.",
            counter: &stats::CONSTANT_PROPAGATION,
        },
        Row {
            name: "Copy propagation",
            level: 2,
            stage: "MIR",
            summary: "Rewrites uses of a copied register to read the copy's \
                      original source directly, when it provably still holds \
                      the same value; the bypassed copies then die as dead code.",
            counter: &stats::COPY_PROPAGATION,
        },
        Row {
            name: "Loop-invariant code motion (LICM)",
            level: 3,
            stage: "NIR",
            summary: "Moves a binding whose (provably pure, non-trapping) \
                      initializer computes the same value every iteration out \
                      in front of the loop, so it runs once.",
            counter: &stats::LICM_HOISTS,
        },
        Row {
            name: "Loop unswitching",
            level: 3,
            stage: "NIR",
            summary: "Splits a loop testing a loop-invariant condition every \
                      iteration into one up-front test selecting between two \
                      specialized loop copies.",
            counter: &stats::LOOP_UNSWITCHES,
        },
        Row {
            name: "Loop fusion (jamming)",
            level: 3,
            stage: "NIR",
            summary: "Merges adjacent FOR loops over the identical range into \
                      one loop, when their bodies are provably independent, \
                      pure, and trap-free.",
            counter: &stats::LOOPS_FUSED,
        },
        Row {
            name: "Loop fission (distribution)",
            level: 3,
            stage: "NIR",
            summary: "Splits one FOR loop into two over the same range when \
                      its body separates into independent, pure, trap-free \
                      phases.",
            counter: &stats::LOOPS_SPLIT,
        },
        Row {
            name: "Loop peeling",
            level: 3,
            stage: "NIR",
            summary: "Splits a small WHILE loop's first iteration out in \
                      front so later passes can specialize it; evaluation \
                      order and counts are preserved exactly.",
            counter: &stats::LOOPS_PEELED,
        },
        Row {
            name: "Loop rotation",
            level: 3,
            stage: "NIR",
            summary: "Converts a head-tested WHILE into the guarded \
                      bottom-tested form (`IF c THEN DO … LOOP UNTIL NOT c`), \
                      saving a branch per iteration; evaluation order and \
                      counts are preserved exactly.",
            counter: &stats::LOOPS_ROTATED,
        },
        Row {
            name: "Sparse conditional constant propagation (SCCP)",
            level: 3,
            stage: "MIR",
            summary: "Propagates constants and reachability together: a branch \
                      decided by constants makes its untaken path dead, and a \
                      value merging only on live paths stays constant.",
            counter: &stats::SCCP_REWRITES,
        },
        Row {
            name: "Induction variable simplification",
            level: 3,
            stage: "MIR",
            summary: "Merges duplicate loop counters — two variables starting \
                      equal and stepping by the same amount in lockstep become \
                      one.",
            counter: &stats::INDUCTION_VARS_MERGED,
        },
        Row {
            name: "Store-to-load forwarding",
            level: 3,
            stage: "MIR",
            summary: "Reads a value from the register that stored it instead of \
                      from the stack, when every path to the load leaves the \
                      slot untouched.",
            counter: &stats::STORES_FORWARDED,
        },
        Row {
            name: "Redundant load elimination",
            level: 3,
            stage: "MIR",
            summary: "Drops a reload of a stack slot an earlier load already \
                      brought into a register, when nothing in between can have \
                      written it.",
            counter: &stats::REDUNDANT_LOADS_REMOVED,
        },
        Row {
            name: "Tail duplication",
            level: 3,
            stage: "MIR",
            summary: "Copies a small shared tail into each block that jumps to \
                      it, so the passes that must forget their facts at a merge \
                      see straight-line code instead.",
            counter: &stats::TAILS_DUPLICATED,
        },
        Row {
            name: "Local value numbering",
            level: 3,
            stage: "MIR",
            summary: "Rewrites a computation repeated within a block — same \
                      operation over operands holding the same values — into a \
                      copy of the earlier result.",
            counter: &stats::LOCAL_VALUE_NUMBERING,
        },
        Row {
            name: "Global value numbering (GVN)",
            level: 3,
            stage: "MIR",
            summary: "Whole-function form of the same idea, on SSA values: a \
                      computation already performed on every path leading here \
                      (a dominating block) becomes a copy of that result.",
            counter: &stats::GLOBAL_VALUE_NUMBERING,
        },
        Row {
            name: "Branch simplification / folding",
            level: 1,
            stage: "NIR + MIR",
            summary: "Folds a branch whose outcome is known at compile time — \
                      `IF TRUE`/`IF FALSE` keeps only its taken arm, \
                      `WHILE FALSE` vanishes, and a compare of known constants \
                      turns its conditional branch into straight-line flow.",
            counter: &stats::BRANCH_SIMPLIFICATION,
        },
        Row {
            name: "Jump threading",
            level: 3,
            stage: "MIR",
            summary: "Redirects a branch that lands on an unconditional jump \
                      straight to the final destination, collapsing \
                      jump-to-jump chains.",
            counter: &stats::JUMP_THREADING,
        },
        Row {
            name: "Dead-code elimination (DCE, NIR)",
            level: 1,
            stage: "NIR",
            summary: "Removes *dead* code: reachable but unused, and provably pure \
                      and trap-free — an unused scalar binding whose value is a \
                      plain variable, literal, comparison of two values of one \
                      type, or Boolean expression. An unused `x + y` stays: it \
                      can still raise `ErrOverflow`, and so can a `Fixed` compared \
                      with an `Integer` or `Float`.",
            counter: &stats::DEAD_CODE_ELIMINATION_NIR,
        },
        Row {
            name: "Interprocedural / global DCE (call-graph)",
            level: 1,
            stage: "NIR",
            summary: "Removes every function the program can never call: \
                      nothing reachable from the entry point, the module-level \
                      initializers or a function value names it. Mutually \
                      recursive functions nothing else calls go too. Unused \
                      built-in package helpers are the bulk of what it removes.",
            counter: &stats::FUNCTIONS_ELIMINATED,
        },
        Row {
            name: "Dead-code elimination (DCE, MIR)",
            level: 2,
            stage: "MIR",
            summary: "The precise form of dead-code elimination, on the \
                      selected instruction stream: a pure instruction whose \
                      result no live use reaches is removed. Instructions that \
                      can raise an error are never candidates.",
            counter: &stats::DEAD_CODE_ELIMINATION,
        },
        Row {
            name: "Object / aggregate copy propagation",
            level: 3,
            stage: "NIR",
            summary: "Removes a whole-block copy of a record, String or collection \
                      when neither the copy nor its source is ever written, \
                      address-taken, captured, or a resource owner — so one block \
                      does the work of two and one cleanup frees it.",
            counter: &stats::AGGREGATE_COPIES_FORWARDED,
        },
        Row {
            name: "Place copy forwarding",
            level: 1,
            stage: "NIR",
            summary: "Removes a whole-block copy `LET b = <place>` of a local, a \
                      global, a field or a `STATE` field when every read of `b` \
                      comes before the next write of the place's owner, so an \
                      update written through `b` runs in place.",
            counter: &stats::PLACE_COPIES_FORWARDED,
        },
        Row {
            name: "Recovery-region simplification",
            level: 3,
            stage: "NIR",
            summary: "Removes a `TRAP` handler whose guarded region provably cannot \
                      enter the error path — no call, no checked arithmetic, no \
                      `FAIL`, no closing resource — so nothing can ever branch to it.",
            counter: &stats::RECOVERY_REGIONS_SIMPLIFIED,
        },
        Row {
            name: "String concat / rope fusion",
            level: 3,
            stage: "codegen",
            summary: "Lowers a whole `a & b & c` chain into one pre-sized allocation \
                      and one pass of writes. `&` is left-associative, so the \
                      pairwise form allocates and fills an intermediate String per \
                      operator and copies it again into the next one.",
            counter: &stats::STRING_CONCATS_FUSED,
        },
        Row {
            name: "Codepoint `len()` caching",
            level: 3,
            stage: "NIR",
            summary: "Scans a String's codepoints once and reuses the count. A \
                      String's byte length is an O(1) header read, but `len()` is \
                      the codepoint count and lowers to a loop over every byte, so \
                      two `len(s)` in one run scan the whole string twice.",
            counter: &stats::LEN_CACHES,
        },
        Row {
            name: "Store PRE / Load PRE",
            level: 3,
            stage: "MIR",
            summary: "Completes a stack-slot read that is already in a register on \
                      every path into a join but one, then rewrites the join's own \
                      read as a copy - one load placed for one removed.",
            counter: &stats::MEMORY_PRE,
        },
        Row {
            name: "Partial dead-store elimination",
            level: 3,
            stage: "MIR",
            summary: "Sinks a store that is dead on one branch and live on the other \
                      into the branch that needs it, so the dead path stops writing. \
                      Only where the receiving branch is reachable no other way.",
            counter: &stats::PARTIAL_DEAD_STORES,
        },
        Row {
            name: "Loop-nest invariant code motion",
            level: 3,
            stage: "MIR",
            summary: "Hoists an invariant computation to the shallowest enclosing \
                      loop it is still invariant at, over the loops the machine \
                      actually has — the desugared and inlined ones the structured \
                      NIR pass cannot see. Never a trapping operation.",
            counter: &stats::LOOP_NEST_HOISTS,
        },
        Row {
            name: "Partial redundancy elimination (PRE)",
            level: 3,
            stage: "MIR",
            summary: "Completes an expression already computed on some paths into a \
                      join by computing it on the one path that lacked it, then \
                      deletes the join's own copy. Fires only when the insertion \
                      and the deletion cancel, so the program never grows.",
            counter: &stats::PARTIAL_REDUNDANCIES,
        },
        Row {
            name: "Code sinking",
            level: 3,
            stage: "MIR",
            summary: "Moves a computation down into the single branch that uses it, \
                      so the other path stops paying for it. Only where that branch \
                      is reachable no other way, which makes the move free of any \
                      trip-count guess.",
            counter: &stats::CODE_SINKS,
        },
        Row {
            name: "Load/store hoisting and sinking",
            level: 3,
            stage: "MIR",
            summary: "Moves a stack-slot access into the one branch that uses it, and \
                      the mirror: an identical access leading both arms of a branch \
                      moves up above it, so it is stored once instead of twice.",
            counter: &stats::MEMORY_MOTIONS,
        },
        Row {
            name: "Check fusion with existing comparisons",
            level: 2,
            stage: "MIR",
            summary: "Deletes a comparison the condition flags already reflect, so a \
                      guarded region's second test reuses the guard's own compare \
                      instead of recomputing it. The branch is untouched.",
            counter: &stats::CHECK_FUSIONS,
        },
        Row {
            name: "Correlated value propagation",
            level: 3,
            stage: "MIR",
            summary: "Refines a value from the branch conditions that dominate it, \
                      then uses the refinement: a comparison the dominating \
                      conditions already settle becomes unconditional flow, and a \
                      value they pin to one number becomes that number.",
            counter: &stats::CORRELATED_VALUE_PROPAGATION,
        },
        Row {
            name: "Overflow-check elimination",
            level: 3,
            stage: "MIR",
            summary: "Drops a checked add or subtract's overflow guard when the \
                      operands' proven ranges cannot sum past the 64-bit range. A \
                      guard without such a proof is left exactly where it is, so \
                      every trap that can fire still fires as written.",
            counter: &stats::OVERFLOW_CHECKS_ELIDED,
        },
        Row {
            name: "Division / modulo-check elimination",
            level: 3,
            stage: "MIR",
            summary: "Drops the divisor-is-zero and `MIN / -1` guards when the \
                      divisor's proven range excludes those values.",
            counter: &stats::DIVISION_CHECKS_ELIDED,
        },
        Row {
            name: "Bounds-check elimination",
            level: 3,
            stage: "MIR",
            summary: "Removes an index test whose failing edge raises \
                      `ErrIndexOutOfRange` when a dominating condition already \
                      proves the index in range.",
            counter: &stats::BOUNDS_CHECKS_ELIDED,
        },
        Row {
            name: "Range-check widening / narrowing",
            level: 3,
            stage: "MIR",
            summary: "Carries one proven range through arithmetic to discharge the \
                      checks on values derived from it — a single `i < n` also \
                      settling `i + 1` and `i * 2` — without moving any trap.",
            counter: &stats::RANGE_CHECKS_DERIVED,
        },
        Row {
            name: "Redundant union-tag / error-tag check elimination",
            level: 3,
            stage: "MIR",
            summary: "Removes a discriminant or fallible-result test that an \
                      equivalent dominating test already settled.",
            counter: &stats::TAG_CHECKS_ELIDED,
        },
        Row {
            name: "Dead error-handler / fallible-branch elimination",
            level: 3,
            stage: "MIR",
            summary: "When a guard is proven never to fail, its raise path and \
                      handler are unreachable and the unreachable-code row sweeps \
                      them.",
            counter: &stats::DEAD_ERROR_HANDLERS_REMOVED,
        },
        Row {
            name: "Aggressive DCE (ADCE)",
            level: 3,
            stage: "MIR",
            summary: "Control-dependence-based elimination: removes the dead \
                      *control structure* (a conditional branch guarding only dead \
                      code) that plain DCE leaves behind. Trap-capable regions \
                      always keep their guarding branches.",
            counter: &stats::AGGRESSIVE_DCE,
        },
        Row {
            name: "Unreachable code elimination",
            level: 1,
            stage: "NIR + MIR",
            summary: "Removes *unreachable* code — statements after a RETURN/FAIL \
                      or an always-terminating IF/MATCH, and CFG blocks nothing \
                      jumps to. No trap gate applies: code that never executes \
                      can never raise.",
            counter: &stats::UNREACHABLE_ELIMINATION,
        },
        Row {
            name: "Dead-store elimination",
            level: 2,
            stage: "MIR",
            summary: "Removes a stack-slot store fully overwritten before any \
                      possible read, with only provably memory-free instructions \
                      in between.",
            counter: &stats::DEAD_STORE_ELIMINATION,
        },
        Row {
            name: "Hot/cold splitting",
            level: 1,
            stage: "MIR",
            summary: "Moves the code that runs only when something fails — \
                      building a check's error, leaving after a call that \
                      failed — out of the way, to the end of the function, \
                      and flips the branch in front of it, so the path that \
                      normally runs goes straight on instead of jumping over \
                      it. Errors, their codes and their locations are \
                      unchanged.",
            counter: &stats::COLD_EXITS_PLACED,
        },
        Row {
            name: "Machine block reordering + fall-through inversion",
            level: 1,
            stage: "MIR",
            summary: "A conditional branch around a single jump becomes the \
                      opposite conditional branch to the jump's destination: \
                      one instruction and one taken branch fewer.",
            counter: &stats::FALLTHROUGHS_INVERTED,
        },
        Row {
            name: "Basic block merging",
            level: 1,
            stage: "MIR",
            summary: "Fuses single-predecessor/single-successor block pairs \
                      back into straight-line code: a branch to the very next \
                      block and a label nothing references both vanish.",
            counter: &stats::BLOCK_MERGING,
        },
        Row {
            name: "Alignment optimization",
            level: 2,
            stage: "Plan1",
            summary: "Orders constant and writable data so each object lands \
                      already-aligned behind the previous one, removing the \
                      padding a narrow-then-wide order wastes.",
            counter: &stats::ALIGNMENT_BYTES_SAVED,
        },
        Row {
            name: "CFG simplification (simplifycfg)",
            level: 1,
            stage: "MIR",
            summary: "Structural control-flow tidying: a conditional branch \
                      whose two edges land in the same place, a jump to a \
                      block that only returns, and duplicate labels naming one \
                      point.",
            counter: &stats::CFG_SIMPLIFICATIONS,
        },
        Row {
            name: "Known-bits simplification",
            level: 2,
            stage: "MIR",
            summary: "Uses what is provably known about each bit of a value to \
                      replace an operation with its constant result, or with a \
                      copy when it cannot change its input.",
            counter: &stats::KNOWN_BITS_SIMPLIFICATIONS,
        },
        Row {
            name: "Narrowing / bit-width reduction",
            level: 2,
            stage: "MIR",
            summary: "Drops a mask whose bits the value provably already \
                      satisfies — the value was already narrow.",
            counter: &stats::VALUES_NARROWED,
        },
        Row {
            name: "Sign/zero extension elimination",
            level: 2,
            stage: "MIR",
            summary: "Drops a widening whose high bits are provably already \
                      clear, so the extension cannot change the value.",
            counter: &stats::EXTENSIONS_REMOVED,
        },
        Row {
            name: "Logical-immediate combining",
            level: 1,
            stage: "MIR + machine",
            summary: "Turns a constant loaded into a register and then used by \
                      `and`, `or` or `xor` into one instruction that carries the \
                      constant, when the target can encode it there: AArch64 \
                      bitmask immediates, x86-64 32-bit immediates, riscv64 \
                      12-bit immediates (`andi`/`ori`/`xori`). The constant's own \
                      load goes when nothing else reads it.",
            counter: &stats::LOGICAL_IMMEDIATES,
        },
        Row {
            name: "Conditional set/select (cset/csel) formation",
            level: 0,
            stage: "codegen",
            summary: "Computes an integer comparison used as a value, and \
                      `math::min`, `max`, `abs` and `clamp` on `Integer`, `Fixed` \
                      and `Money`, without a branch: AArch64 `cset`/`csel`, x86-64 \
                      `setcc` + `movzx` / `cmovcc`, riscv64 `slt`/`sltu` and a \
                      branch-free mask select. `NOT`, `isEmpty`, `isZero` and \
                      similar Boolean results take the same form. A `Float` \
                      comparison stays a branch, and so do `AND`/`OR`, whose \
                      right side runs only when it decides the result. Runs at \
                      every level, `-O0` included.",
            counter: &stats::CONDITIONAL_SETS,
        },
        Row {
            name: "Jump table generation (dense MATCH)",
            level: 0,
            stage: "codegen",
            summary: "Dispatches a `MATCH` on an `Integer`, `Byte`, enum or \
                      union scrutinee through one bounds check and an indirect \
                      jump through a table, instead of testing each `CASE` in \
                      turn, when every arm is an unguarded literal, enum-member \
                      or union-member pattern and at least 4 distinct keys fill \
                      at least 40% of their range. Keys the table does not name \
                      go to `CASE ELSE`. A guarded or sparse match, and one on \
                      any other type, keeps the compare chain. Runs at every \
                      level, `-O0` included.",
            counter: &stats::JUMP_TABLES,
        },
        Row {
            name: "Switch lowering strategies",
            level: 1,
            stage: "codegen",
            summary: "Dispatches a `MATCH` the jump table does not take — the \
                      same unguarded literal, enum-member or union-member arms, \
                      but keys too sparse for one table — by a binary search \
                      over the sorted keys instead of testing each `CASE` in \
                      turn. Inside the search, a dense run of keys gets its own \
                      jump table, and several keys that share one or a few arms \
                      within a 64-value window are tested at once against a bit \
                      mask. Applies to a match with at least 4 keys, or one \
                      whose keys form a bit test. Keys no `CASE` names go to \
                      `CASE ELSE`.",
            counter: &stats::SWITCH_LOWERINGS,
        },
        Row {
            name: "Multi-way select / CSEL-chain formation",
            level: 2,
            stage: "MIR",
            summary: "Turns an `IF`/`ELSEIF` ladder or a small `MATCH` of three \
                      or four branches that each only assign one integer value \
                      to the same variable into its comparisons and a chain of \
                      selects with no branch: AArch64 `csel`/`cset`, x86-64 \
                      `cmovcc`/`setcc`. Only plain copies and constants are \
                      converted. Not on riscv64.",
            counter: &stats::SELECT_CHAINS,
        },
        Row {
            name: "If-conversion (predication)",
            level: 3,
            stage: "MIR",
            summary: "Turns an `IF` whose branches each only assign one integer \
                      value to the same variable (`IF a < b THEN m = a ELSE m = b`, \
                      or a lone `IF x THEN s = 1`) into the compare and one \
                      select, with no branch: AArch64 `csel`/`cset`, x86-64 \
                      `cmovcc`/`setcc`. Only plain copies and constants are \
                      converted, never a branch that loads, stores, calls or can \
                      raise an error. Not on riscv64, whose select is several \
                      instructions.",
            counter: &stats::IF_CONVERSIONS,
        },
        Row {
            name: "Dead global elimination",
            level: 2,
            stage: "NIR",
            summary: "Removes a private global nothing in the program ever \
                      reads or writes.",
            counter: &stats::GLOBALS_ELIMINATED,
        },
        Row {
            name: "Global localization / constification",
            level: 2,
            stage: "NIR",
            summary: "Replaces reads of a private global that is never written \
                      with its constant initializer, turning a memory load into \
                      an immediate the folding rows can see through.",
            counter: &stats::GLOBALS_LOCALIZED,
        },
        Row {
            name: "Read-only memory inference",
            level: 2,
            stage: "NIR",
            summary: "Proves a private global is never written after \
                      initialization and marks it immutable, so storage \
                      planning may place it in read-only memory.",
            counter: &stats::GLOBALS_READ_ONLY,
        },
        Row {
            name: "Spill-code optimization",
            level: 2,
            stage: "regalloc",
            summary: "Deletes a reload whose value is already sitting in the \
                      target register — the redundancy that arises from \
                      emitting a reload before every use independently.",
            counter: &stats::SPILL_CODE_REMOVED,
        },
        Row {
            name: "Register coalescing",
            level: 1,
            stage: "regalloc",
            summary: "Gives a copy's source and destination the same register \
                      when they never hold different values, so the copy \
                      disappears entirely.",
            counter: &stats::REGISTERS_COALESCED,
        },
        Row {
            name: "Rematerialization",
            level: 2,
            stage: "regalloc",
            summary: "Recomputes a spilled constant at each use instead of \
                      storing it to the stack and loading it back.",
            counter: &stats::VALUES_REMATERIALIZED,
        },
        Row {
            name: "Stack slot coloring",
            level: 2,
            stage: "regalloc",
            summary: "Shares one stack slot between spilled values whose \
                      lifetimes do not overlap, shrinking the stack frame.",
            counter: &stats::SPILL_SLOTS_SHARED,
        },
        Row {
            name: "Live-range splitting",
            level: 2,
            stage: "regalloc",
            summary: "Keeps a value in registers for its whole life by giving \
                      it one register for the first part and another for the \
                      rest, instead of spilling it to memory throughout.",
            counter: &stats::LIVE_RANGES_SPLIT,
        },
        Row {
            name: "Stack slot promotion",
            level: 1,
            stage: "regalloc",
            summary: "Keeps a local or temporary that is only ever stored and \
                      reloaded whole in a register instead of a stack slot, \
                      leaving register allocation to decide where it lives.",
            counter: &stats::SLOTS_PROMOTED,
        },
        Row {
            name: "Stack allocation merging / frame compaction",
            level: 2,
            stage: "regalloc",
            summary: "Lets the stack slots of locals and temporaries that are \
                      never needed at the same time share one place in the \
                      stack frame, and gives no room to a slot nothing uses \
                      any more, shrinking the frame. A function that hands \
                      out the address of one of its slots, other than to the \
                      runtime's own cleanup helpers, keeps its layout.",
            counter: &stats::FRAME_OBJECTS_MERGED,
        },
        Row {
            name: "Boolean materialization elimination",
            level: 1,
            stage: "MIR",
            summary: "Where a true/false value is tested only by the branch \
                      that follows it, a path that already knows the value \
                      — a constant, as at the end of a short-circuit `AND`/\
                      `OR` or a builtin that answers yes or no, or a fresh \
                      integer comparison — jumps straight to where the test \
                      would send it, so the value is never put in a register \
                      and tested again. On riscv64 the comparison becomes the \
                      branch's own compare. All targets.",
            counter: &stats::BOOLEANS_THREADED,
        },
        Row {
            name: "Peephole optimization (store-to-load forwarding)",
            level: 1,
            stage: "machine",
            summary: "Rewrites a stack reload into a register move when the storing \
                      register provably still holds the value.",
            counter: &stats::PEEPHOLE_FORWARDS,
        },
        Row {
            name: "Machine copy propagation / redundant-move elimination",
            level: 1,
            stage: "machine",
            summary: "Folds a float value's general-register shuttle pair (`fmov` + \
                      store, or load + `fmov`) into one FP memory operation when \
                      the shuttle register is dead.",
            counter: &stats::FP_SHUTTLES_FOLDED,
        },
        Row {
            name: "Load/store pair formation (ldp/stp)",
            level: 1,
            stage: "machine",
            summary: "On AArch64, merges two adjacent 8-byte loads or stores through \
                      one base register, 8 bytes apart, into one `ldp`/`stp`. Only \
                      instructions already next to each other are merged; nothing \
                      is reordered, and two loads stay single when one of them \
                      reads a value stored just before (the processor passes a \
                      stored value on to a single load faster). (Function \
                      prologues and epilogues save and restore callee-saved \
                      registers in pairs at every level.)",
            counter: &stats::LOAD_STORE_PAIRS,
        },
        Row {
            name: "Aggregate load/store combining",
            level: 2,
            stage: "machine",
            summary: "On AArch64, also merges two 8-byte loads or stores through one \
                      base register, 8 bytes apart, that up to eight instructions \
                      separate, by moving one access to the other: only across \
                      register-only instructions and accesses through the same \
                      base at other offsets, never across a call, branch or label, \
                      and only when its register is not used in between. Stack \
                      slots, and accesses reloaded or stored again right after, \
                      stay single.",
            counter: &stats::DISTANT_PAIRS,
        },
        Row {
            name: "Shared out-of-line trap stubs",
            level: 1,
            stage: "codegen",
            summary: "Every place that raises the same error from the same \
                      source file calls one shared stub that fills in the \
                      error's code, message and file name and builds the \
                      error, instead of carrying those steps itself, making \
                      the program smaller. Each raise still passes its own \
                      line and column, so every error reports its own \
                      location. A `--debug` build keeps every raise inline.",
            counter: &stats::RAISE_STUB_SITES,
        },
        Row {
            name: "Shared function exits",
            level: 1,
            stage: "machine",
            summary: "Keeps one copy of each run of instructions that ends a \
                      function the same way in several places (the epilogue, \
                      and in front of it the call that builds and parks an \
                      error) and turns every other copy into a branch to it. \
                      The code and location of a raised error are loaded in \
                      front of the shared part, so every error still reports \
                      its own line. AArch64 and x86-64.",
            counter: &stats::SHARED_EXITS,
        },
        Row {
            name: "Checked-operation fusion",
            level: 2,
            stage: "MIR + machine",
            summary: "A checked addition or subtraction already sets the \
                      processor's condition flags to detect overflow, so a \
                      comparison that only asks the same question again goes. \
                      The check that a size addition did not wrap (every list, \
                      set, map and string growth makes one) uses the add's own \
                      carry instead of comparing the sum with an addend; and \
                      past the overflow check, a test of the result against \
                      zero (`n - 1 < 0`, an index guard) reads the operation's \
                      own sign and zero flags, as does a comparison of the two \
                      values a checked subtraction just subtracted. AArch64 and \
                      x86-64. An overflow still raises the same error from the \
                      same place.",
            counter: &stats::CHECKED_OPS_FUSED,
        },
        Row {
            name: "Compare elimination / flag reuse",
            level: 2,
            stage: "MIR + machine",
            summary: "Leaves out a comparison whose answer the condition flags \
                      already hold, or that nothing reads. On x86-64 a bitwise \
                      and, or or exclusive or already sets the flags a test of \
                      its result against zero would, so the test goes; an \
                      addition or subtraction that sets flags answers a later \
                      equal-to-zero or sign test of its result; and a \
                      comparison left behind when the branch it fed was \
                      removed is deleted. AArch64 and x86-64; riscv64 has no \
                      condition flags.",
            counter: &stats::COMPARES_ELIMINATED,
        },
        Row {
            name: "Instruction combining (machine)",
            level: 1,
            stage: "machine",
            summary: "On AArch64, turns two adjacent instructions into the one \
                      the processor has for the pair, when the register between \
                      them is not used again: an address computed and then \
                      dereferenced becomes the load or store's own offset or \
                      register index; a shift feeding an add or subtract \
                      becomes a shifted operand; a multiply feeding an add or \
                      subtract becomes `madd`/`msub`; a shift and a mask, in \
                      either order, become a bitfield extract (`ubfx`, `sbfx`, \
                      `ubfiz`, `sbfiz`); and a branch around one increment or negation, \
                      or a select of one, becomes `csinc`/`csneg`. On x86-64 \
                      the address forms are the same (any 32-bit offset, and an \
                      index scaled by the access size), a shift by 1 to 3 \
                      feeding an add becomes one `lea`, and a value reloaded \
                      from memory only to feed an add, subtract, multiply or \
                      logical operation is read by that operation directly. \
                      Only instructions already next to each other are \
                      combined. AArch64 and x86-64.",
            counter: &stats::COMBINED_FORMS,
        },
        Row {
            name: "Bit-field insert (machine)",
            level: 1,
            stage: "machine",
            summary: "On AArch64, turns a field written into a value with \
                      separate steps (clear the field's bits, shift and mask the \
                      new bits into place, combine the two with an or, add or \
                      exclusive or) into one bit-field insert, `bfi` for a field \
                      anywhere in the value or `bfxil` for one taken from \
                      another value's bits into the bottom, when the cleared \
                      bits are exactly the field and the steps' results are not \
                      used again. When the result goes to a third register a \
                      `mov` copies the value first. AArch64 only: x86-64 and \
                      riscv64 have no such instruction.",
            counter: &stats::BITFIELD_INSERTS,
        },
        Row {
            name: "Frame layout by use (x86)",
            level: 1,
            stage: "machine",
            summary: "Lays a function's stack frame out by how often its code \
                      uses each part, per byte: the busiest (usually the \
                      register allocator's spill slots) nearest the stack \
                      pointer, where the shortest x86-64 displacement reaches \
                      them. Each spill slot, and each run of the compiler's \
                      other stack slots as one block, moves whole and every \
                      reference moves with it; a function that uses the stack \
                      pointer any other way keeps its layout. x86-64 only.",
            counter: &stats::FRAMES_ORDERED,
        },
        Row {
            name: "Compare-with-zero branch (cbz/cbnz) formation",
            level: 1,
            stage: "machine",
            summary: "Turns a compare with zero followed by a branch into the \
                      target's compare-and-branch form when nothing reads the \
                      condition flags afterwards: `cbz`/`cbnz` on AArch64, and a \
                      test of one bit (`and` with a power of two, then a zero \
                      test) into `tbz`/`tbnz` (AArch64), `test`/`bt` + jump \
                      (x86-64) or `andi`/`slli` + branch (riscv64). A compare \
                      against a register that holds zero becomes a compare with \
                      the immediate, and the zeroing instruction goes when \
                      nothing else reads it. (x86-64 encodes every compare with \
                      zero as `test r, r` at every level.)",
            counter: &stats::COMPARE_BRANCHES,
        },
        Row {
            name: "Carry / borrow chain formation",
            level: 1,
            stage: "machine",
            summary: "Multi-word additions (128-bit sums in the random number \
                      generator and the clock, the large-argument sine and cosine \
                      reduction, big::Int multiplication) pass a carry from one \
                      word to the next. When the next step is the only reader of \
                      that carry and nothing in between changes the processor's \
                      carry flag, it reads the flag directly instead of \
                      re-deriving it, and the carry is stored as a value only \
                      where something else still needs it. AArch64 and x86-64.",
            counter: &stats::CARRY_CHAINS,
        },
        Row {
            name: "Pre/post-index addressing formation",
            level: 1,
            stage: "machine",
            summary: "On AArch64, folds the step that moves an address register \
                      forward or back into the load next to it \
                      (`ldr x1, [x9], #8`), when nothing between the two uses \
                      that register. Copy loops are the main case. Stores keep \
                      their separate step: on Apple M2 that runs faster.",
            counter: &stats::WRITEBACK_ACCESSES,
        },
        Row {
            name: "Identical code folding",
            level: 1,
            stage: "codegen",
            summary: "Keeps one copy of functions whose finished machine code \
                      is identical (the same instructions, frame and referenced \
                      symbols) and points every call and reference at that \
                      copy, making the program smaller. A `--debug` build \
                      folds nothing, so every function keeps its own name in \
                      the debugger.",
            counter: &stats::IDENTICAL_FUNCTIONS_FOLDED,
        },
        Row {
            name: "Code layout / block placement",
            level: 2,
            stage: "codegen",
            summary: "Orders the program's functions so each function sits \
                      next to the function that calls it most (a call inside \
                      a loop counts for more than one outside), and moves the \
                      functions that only run when something fails to the end. \
                      Code that runs together then sits together in the \
                      program, which the processor fetches faster. Nothing is \
                      added or removed, so the program is the same size. A `--debug` build keeps the source order.",
            counter: &stats::FUNCTIONS_ORDERED,
        },
    ];
    ROWS
}

/// The `mfb man optimizations` pass table, rendered from the catalog.
pub(crate) fn render_markdown_table() -> String {
    let mut table =
        String::from("| Pass | Level | Stage | What it does |\n| --- | --- | --- | --- |\n");
    for row in rows() {
        // The summaries are indented continuation strings; collapse the
        // multi-space runs that literal concatenation leaves behind.
        let summary = row.summary.split_whitespace().collect::<Vec<_>>().join(" ");
        table.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            row.name, row.level, row.stage, summary
        ));
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rendered table carries one line per catalog row plus the two header
    /// lines, and the substitution marker's spelling stays in sync with the
    /// man page source.
    #[test]
    fn table_renders_every_row() {
        let table = render_markdown_table();
        assert_eq!(table.lines().count(), rows().len() + 2);
        for row in rows() {
            assert!(table.contains(row.name), "missing {}", row.name);
        }
        let page = include_str!("../docs/man/optimizations/package.md");
        assert!(
            page.contains("{{optimizer-catalog}}"),
            "the man page must carry the substitution marker"
        );
    }
}
