#!/usr/bin/env bash
# Environment gate for tls-poll-zero-timeout-sees-arrived-data-rt (consumed by scripts/test-accept.sh).
#
# bug-1304: this fixture needs no network. Its TLS peer is a server it starts
# itself on an OS-chosen loopback port, and that server needs a certificate and
# key, which the fixture mints at run time with the `openssl` CLI. Committing a
# pair instead would turn the fixture red on a DATE: every certificate expires,
# and macOS refuses a server certificate valid for more than ~398 days
# (`.ai/net-tls.md`). The same reasoning as `tls-write-peer-closed-raises-rt`.
set -u

if command -v openssl >/dev/null 2>&1; then
  exit 0
fi

echo "openssl not found on PATH (this fixture mints a throwaway TLS identity for its own loopback peer)"
exit 1
