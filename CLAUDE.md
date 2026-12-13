# cache-tool

A language-agnostic distributed build cache in Rust: hash the inputs (BLAKE3), skip the build on a hit, restore the outputs. Local cache plus a remote gRPC cache server, with LRU eviction, API-key auth and TLS. Status: v0.1 is feature-complete (V0.1–V0.9) and publish-ready. Nothing has been pushed or published.

## Layout

```
build.rs                  protox + tonic-build codegen
proto/cache.proto         Check / Get / Put service definition
src/lib.rs                generated gRPC types, shared by both binaries
src/main.rs               cache-tool client
src/bin/cache-server.rs   cache-server
tests/server.rs           gRPC integration tests
tests/common/mod.rs       test harness (spawns a real server)
tests/data/tls/           self-signed fixture cert/key for TLS tests (see its README)
scripts/e2e.sh            CLI end-to-end checks
scripts/bench.sh          benchmark harness (loopback only)
.github/workflows/ci.yml  test matrix + fmt/clippy gates
```

`README.md` is the user-facing doc and the authority on flags and behaviour. Where docs and code disagree, the code wins.

## Checks (all must pass before committing)

```
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test                                  # 34 tests (14 unit + 20 integration)
cargo build --release && scripts/e2e.sh     # 26 checks
cargo publish --dry-run                     # packages 21 files, no --allow-dirty
```

If a test or check count changes, update the numbers here and in `README.md`.

## Constraints

- Do not change the cache-key scheme or the on-disk/wire formats.
- Do not add server-side blob-content verification.
- Keep changes minimal: no new features or dependency upgrades unless needed to pass the checks, or unless an item in the hardening roadmap below calls for them.
- CI targets Linux, macOS and Windows. Avoid Windows-only assumptions in code and scripts.
- Tone in docs: plain, precise, honest about limitations.
- Do not add co-author trailers to commits.

## Agents

`.claude/agents/phase0-worker.md` (local, not committed) defines the roadmap worker: Sonnet, one worktree and branch per agent, commits only after the checks pass. Launch few agents, each with a group of related items, so merges stay small. `CLAUDE.md`, `.claude/` and local planning notes are excluded from the crate package.

## TLS fixture

`tests/data/tls/server.pem` and `server.key` must stay `CA:FALSE` with `serverAuth`. `tests/data/tls/README.md` has the exact `openssl` command to regenerate them. The cert expires on 2036-09-13.

## Needs the owner (do not do without being asked)

- `cargo publish` (needs `cargo login` with a crates.io token)
- `git push`, tags, releases, PRs, making the repo public
- Rewriting history, or running `cache-server` on a non-loopback address
- Deploying to a cloud VM, measuring from another network, taking the Grafana screenshot

## Hardening roadmap

Authorized work. It overrides "no new features" above; every other constraint still applies. Numbers in docs must be measured, never guessed.

- [ ] **Unit and property tests.** `cargo test` for unit tests and `proptest` for properties (for example, store then retrieve returns identical bytes; tar+zstd round trips for arbitrary inputs).
- [ ] **CI.** The GitHub Actions workflow runs `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`, and `criterion` benchmarks. Status badge in the README.
- [ ] **Docker.** The server in a Docker image with a small base image and a documented run command.
- [ ] **Cloud deploy.** One instance on a small VM (AWS free tier or Fly.io), TLS if possible, a documented setup script. The deploy itself is done by the owner.
- [ ] **Remote-hit timing.** p50 and p99 fetch time for 1 MB, 10 MB and 100 MB artifacts, from a client on a different network than the server.
- [ ] **Metrics.** Prometheus metrics: hit rate, bytes served, p50/p99 fetch time. A Grafana dashboard, with a screenshot in the README.
- [ ] **Crash test.** Kill an upload midway and prove no reader ever sees a partial file (exercises the atomic-write design). Kept as an automated test.

Done means: CI is green, the server runs somewhere public, the README has a benchmark table (local and remote), and the crash test passes.
