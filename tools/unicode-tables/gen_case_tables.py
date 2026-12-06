#!/usr/bin/env python3
"""Generate src/unicode/case_mappings.txt — the Unicode full upper- and lower-case
mappings behind `strings::upper` / `strings::lower` (bug-1500).

The inputs are the vendored, pinned `third_party/unicode/UnicodeData-16.0.0.txt` (the
simple mappings) and `third_party/unicode/SpecialCasing-16.0.0.txt` (the unconditional
full mappings that replace them), the Unicode version every other pinned table uses,
so the output is reproducible under any Python 3 and `scripts/check-generated.sh`
verifies it. The conditional SpecialCasing entries (Final_Sigma, the `lt`/`tr`/`az`
language rules) are not applied: `mfb man strings` documents the mapping as
locale-independent and context-free. Titlecase is not generated.

One line per mapped scalar, sorted by kind then scalar:
`U;<hex scalar>;<hex scalar> [<hex scalar>...]` (uppercase) and `L;...` (lowercase).
A scalar a mapping leaves unchanged has no line. Both the compile-time fold
(`src/unicode/backend.rs`) and the runtime case tables (`src/unicode/runtime_tables.rs`)
read it through `src/unicode/casemap.rs`.

    python3 tools/unicode-tables/gen_case_tables.py > src/unicode/case_mappings.txt
"""
import os

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
UCD = os.path.join(ROOT, "third_party", "unicode")
UNICODE_DATA = os.path.join(UCD, "UnicodeData-16.0.0.txt")
SPECIAL_CASING = os.path.join(UCD, "SpecialCasing-16.0.0.txt")


def simple_mappings():
    """(upper, lower) dicts from UnicodeData fields 12 and 13."""
    upper, lower = {}, {}
    with open(UNICODE_DATA, encoding="utf-8") as f:
        for line in f:
            fields = line.rstrip("\n").split(";")
            cp = int(fields[0], 16)
            if fields[12]:
                upper[cp] = [int(fields[12], 16)]
            if fields[13]:
                lower[cp] = [int(fields[13], 16)]
    return upper, lower


def unconditional_special():
    """(upper, lower) dicts of the SpecialCasing entries with no condition."""
    upper, lower = {}, {}
    with open(SPECIAL_CASING, encoding="utf-8") as f:
        for line in f:
            line = line.split("#", 1)[0].strip()
            if not line:
                continue
            fields = [p.strip() for p in line.split(";")]
            code, low, _title, up = fields[:4]
            if len(fields) > 5 and fields[4]:
                continue  # conditional: Final_Sigma, lt, tr, az
            cp = int(code, 16)
            assert cp not in lower and cp not in upper, f"duplicate special {code}"
            lower[cp] = [int(t, 16) for t in low.split()]
            upper[cp] = [int(t, 16) for t in up.split()]
    return upper, lower


def main():
    upper, lower = simple_mappings()
    sp_upper, sp_lower = unconditional_special()
    upper.update(sp_upper)
    lower.update(sp_lower)
    print("# GENERATED FILE - do not edit by hand.")
    print("# Source: tools/unicode-tables/gen_case_tables.py")
    print("# Pinned Unicode version: 16.0.0")
    print("# Data: third_party/unicode/UnicodeData-16.0.0.txt (simple mappings) and")
    print("# third_party/unicode/SpecialCasing-16.0.0.txt (unconditional full mappings).")
    for kind, table in (("U", upper), ("L", lower)):
        for cp, target in sorted(table.items()):
            if target == [cp]:
                continue
            print("%s;%04X;%s" % (kind, cp, " ".join("%04X" % t for t in target)))


if __name__ == "__main__":
    main()
