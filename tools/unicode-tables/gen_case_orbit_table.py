#!/usr/bin/env python3
"""Generate src/codegen/string/unicode/unicode_case_orbit_ranges.txt — the case-equivalence
orbits behind regex `(?i)` character classes (bug-1501).

Two scalars are case-equivalent when `strings::caseFold` gives them the same folding, the
relation the regex literal path (`__regex_charEq`) already compares by. Its classes are the
*orbits*: for each folding target, the scalars that fold to it, plus the target itself when
it is one scalar. Most orbits are an upper/lower pair; the ones that matter are those a
`lower`/`upper` probe cannot reach, e.g. `{K, k, U+212A KELVIN}`, `{S, s, U+017F}`,
`{Σ, σ, ς}`, `{Θ, θ, ϑ, ϴ}`, `{Ι, ι, U+0345, U+1FBE}`. (The simple C+S folding gives the
same 1,454 orbits over 2,938 scalars; the full C+F folding is used because it is what
`caseFold` and the literal path compute.)

The table answers one question for a scalar: *the next scalar of its orbit*. The orbit's
scalars, ascending, form a cycle (the last one points back at the first), so a reader
enumerates the whole orbit from any member by following `next` until it returns to the
start. A scalar in no orbit answers 0. The only input is the vendored, pinned
`third_party/unicode/CaseFolding-16.0.0.txt`, so the output is reproducible under any
Python 3 and `scripts/check-generated.sh` verifies it.

One line per run, ascending and contiguous over 0 .. 0x10FFFF:
`<last codepoint of the run, decimal> <next scalar, decimal>`. Read by the `regex::caseNext`
internal member through the rodata run table (`src/unicode/range_tables.rs`).

    python3 tools/unicode-tables/gen_case_orbit_table.py > src/codegen/string/unicode/unicode_case_orbit_ranges.txt
"""
import os
from collections import defaultdict

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
SOURCE = os.path.join(ROOT, "third_party", "unicode", "CaseFolding-16.0.0.txt")


def foldings():
    out = {}
    with open(SOURCE, encoding="utf-8") as f:
        for line in f:
            line = line.split("#", 1)[0].strip()
            if not line:
                continue
            code, status, target, _ = [p.strip() for p in line.split(";")]
            if status not in ("C", "F"):
                continue
            out[int(code, 16)] = tuple(int(t, 16) for t in target.split())
    return out


def next_scalars():
    fold = foldings()
    groups = defaultdict(set)
    for cp, target in fold.items():
        groups[target].add(cp)
    for target, members in groups.items():
        if len(target) == 1:
            members.add(target[0])  # a folding target is its own fold
    nxt = {}
    for members in groups.values():
        if len(members) < 2:
            continue
        ordered = sorted(members)
        for i, cp in enumerate(ordered):
            assert cp not in nxt, f"U+{cp:04X} is in two orbits"
            nxt[cp] = ordered[(i + 1) % len(ordered)]
    return nxt


def main():
    nxt = next_scalars()
    runs = []  # (last codepoint, value)
    for cp in range(0x110000):
        value = nxt.get(cp, 0)
        if runs and runs[-1][1] == value:
            runs[-1] = (cp, value)
        else:
            runs.append((cp, value))
    print("# GENERATED FILE - do not edit by hand.")
    print("# Source: tools/unicode-tables/gen_case_orbit_table.py")
    print("# Pinned Unicode version: 16.0.0")
    print("# Data: third_party/unicode/CaseFolding-16.0.0.txt (status C and F).")
    print("# One line per run, ascending and contiguous over 0 .. 0x10FFFF:")
    print("# `<last codepoint of the run, decimal> <next scalar of the case orbit, decimal; 0 = none>`.")
    print("# runs: %d" % len(runs))
    for end, value in runs:
        print("%d %d" % (end, value))


if __name__ == "__main__":
    main()
