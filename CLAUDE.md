# cache-tool

A language-agnostic distributed build cache in Rust: hash the inputs (BLAKE3), skip the build on a hit, restore the outputs. Local cache plus a remote gRPC cache server, with LRU eviction, API-key auth and TLS. Status: v0.1 is feature-complete (V0.1–V0.9) and publish-ready. The GitHub repo is public; the crate has not been published to crates.io.

## Layout

```
build.rs                  protox + tonic-build codegen
proto/cache.proto         Check / Get / Put service definition
src/lib.rs                generated gRPC types, shared by both binaries
src/main.rs               cache-tool client
src/bin/cache-server.rs   cache-server
tests/server.rs           gRPC integration tests (incl. metrics)
tests/properties.rs       proptest: blobs round-trip through a real server
tests/crash.rs            interrupted uploads are never visible to readers
tests/common/mod.rs       test harness (spawns a real server)
tests/data/tls/           self-signed fixture cert/key for TLS tests (see its README)
scripts/e2e.sh            CLI end-to-end checks
scripts/bench.sh          benchmark harness (loopback only)
scripts/remote-timing.sh  p50/p99 fetch timing (runs examples/remote_timing.rs)
scripts/docker-smoke.sh   Docker image + monitoring stack smoke test (CI; needs Docker)
benches/hot_paths.rs      criterion micro-benchmarks
docs/testing.md           what the tests cover and what they miss
Dockerfile                multi-stage cache-server image
monitoring/               Prometheus config, Grafana dashboard, compose file
deploy/                   VM setup script, systemd unit, GCE (run) and EC2 (not run) guide
.github/workflows/ci.yml  test matrix, e2e, docker smoke, quick bench, fmt/clippy/shellcheck gates
```

`CLAUDE.md` and `.claude/` are excluded from the crate package.

`README.md` is the user-facing doc and the authority on flags and behaviour. Where docs and code disagree, the code wins.

## Checks (all must pass before committing)

```
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test                                  # 42 tests (18 unit + 24 integration)
cargo build --release && scripts/e2e.sh     # 26 checks
cargo publish --dry-run                     # packages 23 files, no --allow-dirty
shellcheck --severity=warning scripts/*.sh deploy/setup.sh
```

`scripts/docker-smoke.sh` needs Docker, so it runs in CI only (the `docker` job). Shell scripts must be committed executable (`git update-index --chmod=+x`); Windows does not track the bit.

Benchmarks: `cargo bench --bench hot_paths` (a bare `cargo bench -- --quick` fails: the lib and bin test harnesses reject the flag).

If a test or check count changes, update the numbers here, in `README.md` and in `docs/testing.md`.

## Constraints

- Do not change the cache-key scheme or the on-disk/wire formats.
- Do not add server-side blob-content verification.
- Keep changes minimal: no new features or dependency upgrades unless needed to pass the checks, or unless an item in the hardening roadmap below calls for them.
- CI targets Linux, macOS and Windows. Avoid Windows-only assumptions in code and scripts.
- Tone in docs: plain, precise, honest about limitations.
- Do not add co-author trailers to commits.

## TLS fixture

`tests/data/tls/server.pem` and `server.key` must stay `CA:FALSE` with `serverAuth`. `tests/data/tls/README.md` has the exact `openssl` command to regenerate them. The cert expires on 2036-09-13.

## Needs the owner (do not do without being asked)

- `cargo publish` (needs `cargo login` with a crates.io token)
- `git push`, tags, releases, PRs
- Rewriting history, or running `cache-server` on a non-loopback address
- Deploying to a cloud VM, measuring from another network, taking the Grafana screenshot

## Hardening roadmap

Authorized work. It overrides "no new features" above; every other constraint still applies. Numbers in docs must be measured, never guessed.

- [x] **Unit and property tests.** `cargo test` for unit tests and `proptest` for properties (for example, store then retrieve returns identical bytes; tar+zstd round trips for arbitrary inputs).
- [x] **CI.** The GitHub Actions workflow runs `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`, and `criterion` benchmarks. Status badge in the README. All jobs green on GitHub since run 49090647850 (2026-12-13).
- [x] **Docker.** The server in a Docker image with a small base image and a documented run command. CI job `docker` builds and smoke-tests the image (`scripts/docker-smoke.sh`, 20 checks); 31.7 MB uncompressed, in the README.
- [x] **Cloud deploy.** One instance on a small VM (AWS free tier or Fly.io), TLS if possible, a documented setup script. The deploy itself is done by the owner. Deployed 2026-12-13 on a GCE `e2-small` in `us-central1-f` with `setup.sh` unchanged (self-signed TLS, 50051 open to the owner's IP only); GCE steps in `deploy/README.md`. The owner deleted the VM after measuring (2026-12-13) rather than pay to keep it running.
- [x] **Remote-hit timing.** p50 and p99 fetch time for 1 MB, 10 MB and 100 MB artifacts, from a client on a different network than the server. Measured once from a home Wi-Fi client to a GCE `e2-small` in `us-central1-f`; both columns are in the README.
- [x] **Metrics.** Prometheus metrics: hit rate, bytes served, p50/p99 fetch time. A Grafana dashboard, with a screenshot in the README. Hit rate is computed from `check` requests (the client only sends `get` after a `check` hit). Screenshot `monitoring/dashboard.png` taken against the GCE server on 2026-12-13 with synthetic traffic.
- [x] **Crash test.** Kill an upload midway and prove no reader ever sees a partial file (exercises the atomic-write design). Kept as an automated test.

Done means: CI is green, the server runs somewhere public, the README has a benchmark table (local and remote), and the crash test passes. "Runs somewhere public" was met while measuring; the owner chose not to keep a VM running, and the docs say so.

README extras (also authorized):

- [x] **Architecture diagram** in the README (two Mermaid diagrams under "How it works"; GitHub renders them, crates.io shows the source).
- [x] **Demo GIF**, 60 to 90 seconds. Recorded by the owner. `docs/demo.gif`, 16.7 s: the owner kept it short rather than pad it; it shows miss, local hit, remote hit from GCE and the restored binary running. The README embeds it by raw GitHub URL because `docs/` is excluded from the crate.
- [x] **AI coding tools disclosure.** Say in the README that Claude Code was used, and how its output is checked (every change is gated by the checks above).
