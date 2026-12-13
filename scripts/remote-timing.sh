#!/usr/bin/env bash
# Remote cache-hit timing: p50/p99 fetch time for 1, 10 and 100 MiB artifacts.
#
#   scripts/remote-timing.sh --remote http://127.0.0.1:50051
#   scripts/remote-timing.sh --remote https://cache.example.com:50051 \
#       --api-key KEY --ca-cert ca.pem --runs 30
#
# Options: --remote URL (required), --api-key KEY (or CACHE_TOOL_API_KEY),
#          --ca-cert FILE, --runs N (default 30), --sizes-mib 1,10,100
#
# Uploads one random (incompressible) artifact per size under a fresh hash,
# then fetches it N times. Times one Get RPC to the last byte received; see
# examples/remote_timing.rs for exactly what is and is not included.
# Prints a markdown table. Requires only a Rust toolchain.
set -eu
cd "$(dirname "$0")/.."
exec cargo run --release --quiet --example remote_timing -- "$@"
