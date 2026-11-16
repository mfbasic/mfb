#!/usr/bin/env bash
# Environment gate for tls-poll-after-half-close-rt (consumed by
# scripts/test-accept.sh).
#
# This fixture needs no network, but it needs two host tools: the `openssl` CLI to
# mint a throwaway server certificate/key pair (a committed pair expires, and
# macOS refuses one valid for more than ~398 days, `.ai/net-tls.md`), and
# `python3`, whose `ssl` module is the FOREIGN peer that half-closes: it sends
# close_notify with `unwrap()` and keeps the TCP connection open. `openssl
# s_client` cannot be that peer: at end of input the OpenSSL 3 one closes the TCP
# connection as well. Using `tls::connect` as the peer would only prove that our
# client and our server agree with each other.
set -u

missing=""
command -v openssl >/dev/null 2>&1 || missing="$missing openssl"
command -v python3 >/dev/null 2>&1 || missing="$missing python3"
if [ -z "$missing" ]; then
  exit 0
fi

echo "not found on PATH:$missing (this fixture mints a throwaway TLS identity and uses a python3 ssl client as the half-closing peer)"
exit 1
