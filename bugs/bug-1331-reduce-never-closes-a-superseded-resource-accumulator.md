# bug-1331: `collections::reduce`/`reduceRight` never close the resource of a superseded resource-union accumulator

Last updated: 2026-11-07
Effort: medium (1h–2h)
Severity: LOW-MEDIUM
Class: Correctness (descriptor leak)

Status: Open
Regression Test: (proposed) a `rt_resource_union_box_owner`-style `check` case over the program below: no live-byte
growth, and 300 iterations under `ulimit -n 64`

Found by bs35-agent-a while fixing bug-1029 (bug-staging-35).

A fold whose accumulator is a resource union, over a list of more than one element, with a reducer that returns a
NEW resource each step, never closes the resource of the accumulator each step supersedes. Each such resource stays
open (descriptor leak) and its 112-byte record stays live.


## Cause (coordinator, bug-staging-36)

- Rule: the owner of a resource closes it (`mfb spec language resource-management`, rule 5, "The owner of a resource"). A reducer's superseded accumulator is owned by the reduce and is not in its result, so the reduce closes the resource it names when the next step replaces it, exactly once; the final accumulator goes to the result.
- Where: `src/codegen/builtins/collections/gen_memory.rs:lower_collection_reduce_impl` tracks a superseded accumulator's ownership (`reduce_acc_owned`) and frees its String, block or union box, but never closes the resource inside.
- Fix: release a superseded accumulator through the same path the statement uses for a resource it owns (close, then free its storage), for every accumulator type that holds a resource: a concrete `RES` type as well as a union. Measure both. `reduceRight` uses the same code.

## Failing Reproduction

Measured 2026-11-07 with main's compiler (`/tmp/main-dbg-target/release/mfb`, main at bfa6f8a02, macOS aarch64),
`build --debug -q .`, `/tmp/g933/data.txt` a 6-byte file:

```
IMPORT io
IMPORT os
IMPORT fs
IMPORT tcp
IMPORT collections

UNION Handle
  fs::File
  tcp::Socket
END UNION

FUNC openOne AS RES fs::File
  RETURN fs::openFile("/tmp/g933/data.txt")
END FUNC
FUNC which(label AS String, h AS Handle) AS Integer
  MATCH h
    CASE fs::File(f)
      RETURN 1
    CASE tcp::Socket(s)
      RETURN 2
  END MATCH
  RETURN 0
END FUNC
FUNC mkH AS RES Handle
  RETURN openOne()
END FUNC
FUNC pick(acc AS Handle, h AS Handle) AS RES Handle
  RETURN mkH()
END FUNC
FUNC once() AS Integer
  LET three AS List OF RES Handle = [mkH(), mkH(), mkH()]
  RETURN which("c", collections::reduce(three, mkH(), pick))
END FUNC
FUNC main AS Integer
  MUT t AS Integer = 0
  FOR i = 1 TO toInt(os::getEnvOr("N", "10"))
    t = t + once()
  NEXT
  io::print(toString(t))
  RETURN 0
END FUNC
```

- main: `N=10` `arena.0.live_bytes 2720`, `N=20` `5440` (272 B per call: two 112 B records and three 16 B boxes);
  `ulimit -n 64; N=300` exits 255 with `7-702-0001` (descriptors exhausted). `reduceRight` measures the same.
- With bug-1029's fix (bs35-agent-a) the boxes are freed: 224 B per call remain (`N=10` 2240), the two superseded
  accumulators' records, and the `N=300` run still exits 255.
- A reducer that hands back its accumulator (`RETURN acc`) is balanced and survives `N=300`; so is a one-element list.

## What is known

`src/codegen/builtins/collections/gen_memory.rs:lower_collection_reduce_impl` tracks ownership of a superseded
accumulator (`reduce_acc_owned`) and frees a String, a block, and (bug-1029) a resource-union box, but nothing closes
the resource a superseded accumulator names: the reducer's `RETURN` released it, and nothing takes it before the
next step replaces it. Rule 5 (`mfb spec language resource-management`, "The owner of a resource") has the statement
take what a callback's `RETURN` releases into the result; a superseded accumulator is not in the result. Not traced
further; whether a concrete `RES fs::File` accumulator leaks the same way was not measured.
