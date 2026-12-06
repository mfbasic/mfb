#!/usr/bin/env bash
# Environment gate for tls-read-corrupt-record-rt (consumed by
# scripts/test-accept.sh).
#
# This fixture needs no network. It needs two CLIs on PATH: `openssl`, to mint a
# throwaway server certificate/key pair (a committed pair would turn the fixture
# red on a DATE: every certificate expires, and macOS refuses a server
# certificate valid for more than ~398 days, `.ai/net-tls.md`), and `python3`,
# for the FOREIGN TLS peer that forges a record on the raw socket -- something
# `tls::connect` cannot do, and a peer that is itself MFBASIC would only prove
# our client and our server agree with each other.
set -u

for tool in openssl python3; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "$tool not found on PATH (this fixture mints a throwaway TLS identity with openssl and forges a record with a python3 peer)"
    exit 1
  fi
done
exit 0
