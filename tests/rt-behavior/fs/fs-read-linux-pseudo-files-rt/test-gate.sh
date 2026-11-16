#!/usr/bin/env bash
# Environment gate for fs-read-linux-pseudo-files-rt (consumed by scripts/test-accept.sh).
#
# bug-1604: the fixture reads Linux `/proc` and `/sys` files, which exist only on a
# Linux host. Its run is proved on a Linux box (scripts/linux-runtime-proof.sh, which
# compares the golden build.log's run tail); elsewhere it is skipped.
set -u

if [ "$(uname -s)" = Linux ] && [ -r /proc/self/limits ] && [ -r /sys/devices/system/cpu/online ]; then
  exit 0
fi

echo "needs a Linux host with /proc and /sys (reads Linux pseudo-files)"
exit 1
