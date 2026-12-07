#!/usr/bin/env bash
# Environment gate for tls-listen-keypath-nul-rt (consumed by scripts/test-accept.sh).
#
# The fixture mints a throwaway server identity with the `openssl` CLI, so the rows
# that must bind (the contrast) and the NUL rows run against a certificate that
# loads. A committed pair would turn red on a date (every certificate expires, and
# macOS refuses one valid for more than ~398 days), the same reason
# tls-server-no-resumption-rt mints its own.
set -u

if command -v openssl >/dev/null 2>&1; then
  exit 0
fi

echo "openssl not found on PATH (this fixture mints a throwaway TLS identity)"
exit 1
