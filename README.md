# cache-tool

[![CI](https://github.com/evan-tri/cache-tool/actions/workflows/ci.yml/badge.svg)](https://github.com/evan-tri/cache-tool/actions/workflows/ci.yml)

A build cache you can share between machines. You put it in front of a build
command, it hashes your source files, and if it has seen those exact inputs
before it hands back the old output instead of building again.

It doesn't know anything about your build system, only the command you give it.

```bash
cache-tool --outputs target/release/myapp -- cargo build --release
```

Run it again without changing anything and you get:

```
cache-tool: local hit 5c0abb9c7baa
```

and no build happens.

![Demo: a miss that builds, a local hit, then a remote hit on a fresh cache](https://raw.githubusercontent.com/evan-tri/cache-tool/master/docs/demo.gif)

The demo builds a small Rust program against the Google Compute Engine server
described under [Fetch timing](#fetch-timing): a miss that compiles and
uploads, a local hit, then the local cache and `target` are deleted and the same
command is a remote hit. The restored binary runs.

## Install

You need a Rust toolchain. You don't need `protoc`; the build script parses the
`.proto` file with [`protox`](https://crates.io/crates/protox).

```bash
git clone https://github.com/evan-tri/cache-tool.git
cd cache-tool
cargo install --path .
```

This installs `cache-tool` and `cache-server`.

## Sharing a cache between machines

On the machine that will hold the cache:

```bash
export CACHE_SERVER_API_KEY=pick-a-long-random-key
cache-server --addr 0.0.0.0:50051 --tls-cert server.pem --tls-key server.key
```

On each machine that builds:

```bash
export CACHE_TOOL_API_KEY=pick-a-long-random-key
cache-tool --remote https://HOST:50051 --ca-cert server.pem \
  --outputs target/release/myapp -- cargo build --release
```

`server.pem` must be a certificate that names `HOST`. With a CA-signed one you
can leave out `--ca-cert`. To try it on a single machine first, run
`cache-server` with no flags and use `--remote http://127.0.0.1:50051`.

## Usage

### Client

```bash
cache-tool --outputs <path> [--outputs <path>...] \
           [--remote <url>] [--api-key <key>] [--cache-dir <path>] \
           [--ca-cert <path>] \
           -- <build command>
```

| Flag | What it does |
|---|---|
| `--outputs` | File or directory the build produces. Repeat for more than one. |
| `--remote` | Cache server URL, like `http://10.0.0.5:50051` or `https://cache.example.com`. Leave it out to use the local cache only. |
| `--api-key` | Key for a server that needs one. Also read from `CACHE_TOOL_API_KEY`. |
| `--cache-dir` | Where local blobs are kept. Also read from `CACHE_TOOL_CACHE_DIR`. |
| `--ca-cert` | PEM certificate to trust for an `https://` remote, instead of the system trust store. Use this for a self-signed or private-CA server. |

Local blobs go in your platform's cache directory by default
(`~/.cache/cache-tool` on Linux, `%LOCALAPPDATA%\cache-tool` on Windows). In CI
you'll probably want `--cache-dir` so the cache lands somewhere the runner keeps
between jobs.

If the server has a normal CA-signed certificate you don't need anything extra.
For a self-signed one, pass `--ca-cert path/to/cert.pem` or the connection will
be refused.

### Server

```bash
cache-server [--addr 127.0.0.1:50051] \
             [--storage ./cache-storage] \
             [--max-size-gb 10] \
             [--api-key <key>] \
             [--tls-cert <path> --tls-key <path>] \
             [--metrics-addr 127.0.0.1:9100]
```

Without `--api-key` there is no authentication. That's fine on `127.0.0.1` and
a bad idea anywhere else. You can also set `CACHE_SERVER_API_KEY`, which is
better than the flag since command lines are visible to other processes.

Without `--tls-cert` and `--tls-key` the server speaks plain gRPC. Same story:
fine on localhost, and anywhere else your API key would go over the network in
the clear. The two flags have to be given together. A self-signed certificate
works (point clients at it with `--ca-cert`).

#### Metrics

`--metrics-addr` starts a separate HTTP listener serving Prometheus metrics at
`/metrics`. It is off by default. The endpoint has no authentication and no
TLS, so keep it on loopback or a private network and never open its port to the
internet. Metrics:

| Name | Type | Meaning |
| --- | --- | --- |
| `cache_requests_total{method,result}` | counter | `method` is `check`, `get` or `put`. `result` is `hit`/`miss` for check and get, `ok` for put, `error` for rejected or failed requests. Requests refused by API-key auth are not counted. |
| `cache_bytes_served_total` | counter | Blob bytes streamed out by Get |
| `cache_bytes_received_total` | counter | Blob bytes stored by Put |
| `cache_fetch_duration_seconds` | histogram | Server-side time to stream a whole blob, 1 ms to 65 s in doubling buckets |
| `cache_evictions_total` | counter | Blobs evicted by the size cap |
| `cache_stored_bytes`, `cache_stored_blobs` | gauge | Cache size and entry count, refreshed after each upload |

Hit rate is `check` hits over `check` hits plus misses. The client sends
`Check` before every `Get` and only calls `Get` on a hit, so `get` misses are
rare and the `get` counters say little about hit rate. p99 fetch time is
`histogram_quantile(0.99, sum by (le) (rate(cache_fetch_duration_seconds_bucket[5m])))`.
Fetch duration is measured on the server and is not the latency a client sees.
A Prometheus config and Grafana dashboard are in [`monitoring/`](monitoring/).
CI starts that stack and checks that Grafana provisions the dashboard and that
Prometheus accepts every panel query.

![Grafana dashboard for cache-server](monitoring/dashboard.png)

The dashboard against the Google Compute Engine server described under
[Fetch timing](#fetch-timing), during a short synthetic run: 15 rounds of one
miss (build and upload) and one remote hit, then 1 MiB and 10 MiB timing
fetches. The 50% hit rate is that mix, not a real workload.

### Docker

The server can run in a container. The image is built from the repository
root and runs as a non-root user (uid 10001), storing data in the `/data`
volume. No API key is baked in; pass it at run time.

```bash
docker build -t cache-server .

docker run -d --name cache-server \
  -p 127.0.0.1:50051:50051 \
  -v cache-data:/data \
  -e CACHE_SERVER_API_KEY=change-me \
  cache-server
```

The container listens on `0.0.0.0:50051` inside, so `-p` decides who can reach
it. The example publishes to loopback only; use a wider `-p` only together with
TLS and an API key. Extra flags go after the image name and replace the default
`--addr`, so repeat it:

```bash
# TLS from a mounted cert/key, metrics on a second port (loopback on the host)
docker run -d --name cache-server \
  -p 127.0.0.1:50051:50051 -p 127.0.0.1:9100:9100 \
  -v cache-data:/data \
  -v "$PWD/certs:/certs:ro" \
  -e CACHE_SERVER_API_KEY=change-me \
  cache-server --addr 0.0.0.0:50051 \
    --tls-cert /certs/server.pem --tls-key /certs/server.key \
    --metrics-addr 0.0.0.0:9100
```

The key file must be readable by uid 10001. Metrics are unauthenticated, so
never publish that port beyond loopback or a private network.

CI builds the image on every push and runs
[`scripts/docker-smoke.sh`](scripts/docker-smoke.sh) against it: the real
client uploads a build, wipes its local cache and must get a remote hit from the
container, and the container's metrics must count that traffic. The job log
prints the image size: 31.7 MB uncompressed (`docker image inspect`, CI run
of 2026-12-13, `debian:bookworm-slim` base).

## How it works

```mermaid
flowchart LR
    inputs["source files<br/>+ command"] --> key["cache key<br/>(BLAKE3)"]
    key --> local{"local<br/>cache?"}
    local -- hit --> restore["restore outputs"]
    local -- miss --> remote{"remote<br/>cache?"}
    remote -- "hit (also saved locally)" --> restore
    remote -- "miss or unreachable" --> build["run the build"]
    build -- success --> archive["archive outputs<br/>(tar + zstd)"]
    archive --> store["store locally,<br/>upload if remote set"]
```

```mermaid
flowchart LR
    client["cache-tool"] -- "gRPC Check / Get / Put<br/>API key, optional TLS" --> server["cache-server"]
    server --> blobs[("blob files<br/>temp file + rename")]
    server --> index[("SQLite index<br/>LRU eviction")]
    server -. "--metrics-addr" .-> prom["Prometheus"] --> grafana["Grafana"]
```

The cache key is a BLAKE3 hash of a scheme version, the build command, the
declared output paths, and then every source file (its path, its length and its
contents). Each piece is there for a reason:

- Files are sorted by path, because filesystems list entries in whatever order
  they like and the hash has to be the same on every machine.
- Paths use `/` everywhere. Windows gives you `src\main.rs` and Linux gives you
  `src/main.rs`, and the same tree needs the same key on both.
- Lengths are included so `"ab" + "c"` and `"a" + "bc"` don't hash the same.
- The command is included because `cargo build` and `cargo build --release`
  read the same files but produce different output.
- Declared outputs are left out of the inputs. Otherwise the build's own result
  would change the key every time and you'd never get a hit.

`.git`, `target`, `node_modules` and `cache-storage` are skipped.

Lookup goes local cache, then remote cache, then build. A remote hit is also
saved locally. After a successful build the outputs are archived (tar + zstd),
stored locally, and uploaded if you set a remote.

A failed build is never cached, and its exit code is passed straight through.

The cache should never be the reason a build fails. If the server is down, the
key is wrong, or a transfer dies halfway, you get a warning and a normal build.

## Tests

```bash
cargo test                                    # 42 tests
cargo build --release && scripts/e2e.sh       # 26 end-to-end checks
scripts/docker-smoke.sh                       # Docker image and monitoring stack
```

`docker-smoke.sh` needs Docker with compose, `curl` and `jq`. CI runs it on
Linux.

The tests cover the hashing rules, archive round trips, the gRPC server
(including auth, TLS and eviction), interrupted uploads and the client binary
end to end. CI runs them on Linux, Windows and macOS.
[`docs/testing.md`](docs/testing.md) says what each group checks and what it
doesn't.

## Benchmarks

This is a real build, not a synthetic one: `cargo build --release` on cache-tool
itself, with its actual dependencies (tonic, rustls, tokio, rusqlite with
bundled SQLite) producing two binaries, 11 MB uncompressed. Loopback network,
Windows 11. Run it yourself with `scripts/bench.sh [remote-url]`.

| | Time |
|---|---|
| build, uncached | 59.6 s |
| cache miss (build + archive + store) | 63.3 s |
| local hit | 0.75 s |
| remote hit (download + restore) | 0.64 s |

The difference between the first two rows, about 3.7 s here, is what cache-tool
costs you on a miss: hashing the source tree, compressing the output and
writing the blob. It stays roughly the same however long the build takes. In
return, a build of about a minute turns into under a second when nothing has
changed, whether the blob comes from disk or the network.

### Fetch timing

Time for one `Get` RPC on an open connection, from sending the request to
receiving the last byte. Artifacts are random bytes, so they don't compress.
Nothing is written to disk or unpacked.

| Artifact | Loopback p50 | Loopback p99 | Remote p50 | Remote p99 |
|---|---|---|---|---|
| 1 MiB | 5.6 ms | 20.3 ms | 69.2 ms | 81.7 ms |
| 10 MiB | 45.0 ms | 100.1 ms | 400.3 ms | 457.4 ms |
| 100 MiB | 487.3 ms | 637.0 ms | 3694.6 ms | 4858.9 ms |

N = 30 for every cell, so p99 is the slowest run.

- **Loopback:** plain HTTP, server and client on one machine (Windows 11, AMD
  Ryzen 7 3700X, 16 GB RAM). This shows the cost of the server and gRPC stack,
  not of any network.
- **Remote:** a Google Compute Engine `e2-small` VM (2 vCPU, 2 GB RAM) in
  `us-central1-f`, with a self-signed TLS certificate. The client was the same
  Windows 11 machine, at home over Wi-Fi. Measured on 2026-12-13 in one
  session, not repeated at other times of day; the VM was deleted afterwards,
  so there is no public server to try. Throughput at p50 levels off at about 26
  to 28 MB/s from 10 MiB up, so these numbers mostly reflect that Wi-Fi and
  internet path, not the server. Your numbers will depend on your own connection and distance from the
  server.

To measure it against your own server:

```bash
scripts/remote-timing.sh --remote https://HOST:50051 --api-key KEY --ca-cert ca.pem --runs 30
```

### Micro-benchmarks

`cargo bench` runs [criterion](https://crates.io/crates/criterion) benchmarks
for BLAKE3 hashing of a source tree, tar+zstd pack and unpack (1 and 10 MiB,
random and repetitive data), and a local cache hit through the real binary.
Add `-- --quick` for a short pass; CI does this on Linux to check that the
benchmarks still run. The pack and unpack benchmarks repeat the client's calls
rather than calling its code, because that code lives in the binary.

## Design notes

**Blobs are write-once.** If a `Put` arrives for a hash the server already has,
it accepts straight away without reading the upload. That makes a duplicate
upload of a big artifact cheap and makes concurrent uploads of the same thing
harmless.

**Temp file, then rename.** Client and server both write to a temp path and only
rename it into place once the bytes are complete and `sync_all`ed. A half-written
file at a final blob path would look like a valid cache entry forever, which is
the worst thing this could do. The rename makes the name appear atomically, and
`sync_all` makes the contents durable. You need both.

**The server doesn't check blob contents against the key.** This is on purpose.
In a content-addressed store the key is the hash of the value, so it can check
itself. Here the key is a hash of the build inputs and the value is the compiled
output, so there's nothing to check against. Only the machine that ran the build
knows the right answer. So write access is the trust boundary, which is what
`--api-key` is for.

**Eviction** is LRU against a size cap. SQLite stores `(hash, size, last_access)`
as an index only. The blobs on disk are the real data, and the table is rebuilt
from the directory on startup, so deleting `metadata.db` costs nothing.

Eviction can't hand a truncated blob to a download that's already running. On
Unix an unlinked file stays readable until it's closed. On Windows, deleting an
open file fails and that blob is skipped.

**TLS uses the system trust store unless you say otherwise.** An `https://`
remote with no `--ca-cert` is checked against the OS certificates (through
`rustls-native-certs`), the same ones browsers use. `--ca-cert` swaps that for
one specific certificate, which suits a self-signed server or a private CA, and
that's probably what most small deployments of `cache-server` look like.

## Limitations

- TLS is optional. `cache-server` runs plaintext unless you pass
  `--tls-cert`/`--tls-key`. Client and server warn if an API key would cross a
  plaintext, non-loopback connection, but neither refuses. A badly configured
  setup can still leak a key.
- Every input file is read on every run. There's no mtime shortcut, so the cost
  grows with the size of the tree.
- Outputs are restored whole. No partial or incremental restore.
- Eviction runs after every upload. That's fine for personal use, but a busy
  shared server would want it debounced.

## Use of AI tools

Claude Code (Anthropic's coding assistant) was used throughout development to
write code, tests, scripts and docs. Its output is held to the same gates as any
other change, and nothing is committed unless all of them pass:

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`
- `cargo test`: 42 unit, integration, property and crash tests, on Linux,
  macOS and Windows in CI
- `scripts/e2e.sh`: 26 checks that drive the real binaries
- `scripts/docker-smoke.sh`: the Docker image and monitoring stack, in CI
- `shellcheck` on every script

Performance numbers in this README come from running the benchmark scripts.
None are estimated.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in this crate by you, as defined in the Apache-2.0 license, shall
be dual licensed as above, without any additional terms or conditions.
