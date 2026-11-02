#!/bin/bash
# tools/x86-pool-check/run.sh — plan-171-I: execute every x86-64 pool-register
# expansion under Rosetta 2 (Apple-silicon macOS) and check its meaning.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
work=$(mktemp -d)
clang -arch x86_64 -O1 -o "$work/check" "$here/check.c" "$here/run.S"
(cd "$root" && MFB_X86_POOL_CASES="$work/cases.txt" cargo test -q --bin mfb \
  x86_64::encode::tests::pool_registers::every_expansion_encodes_on_every_pool_register >/dev/null)
"$work/check" "$work/cases.txt"
