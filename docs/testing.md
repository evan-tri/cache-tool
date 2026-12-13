# Testing

```bash
cargo test                                    # 42 tests
cargo build --release && scripts/e2e.sh       # 26 end-to-end checks
```

## What is covered

- **Unit tests** (`src/main.rs`, 18) check the hashing rules: renaming a file
  changes the key, moving bytes between files changes it, a declared output
  doesn't, inputs come back sorted. Four of them are `proptest` properties
  over generated file trees (24 cases each): tar+zstd pack then unpack
  reproduces every file and empty directory, the local store step keeps the
  archive byte for byte, the key is the same wherever the tree lives and in
  whatever order it was written, and changing any one file changes the key.
- **Integration tests** (`tests/server.rs`, 21) start a real `cache-server` and
  talk to it over gRPC. They cover uploads bigger than one frame, malformed
  streams, path traversal attempts, LRU eviction order, rebuilding the index
  after `metadata.db` is deleted, auth on every call, and TLS (trusted cert
  works, untrusted self-signed cert is rejected, plaintext is rejected by a
  TLS-only server), and that the metrics counters move with traffic.
- **Property test** (`tests/properties.rs`, 1) stores generated blobs (empty,
  small, and straddling the 64 KiB chunk size, uploaded in several chunk sizes)
  on a real server and checks each comes back identical (16 cases).
- **Crash tests** (`tests/crash.rs`, 2) interrupt an upload partway, after
  the server has written 512 KiB of a 1 MiB blob to its temp file, and assert
  that happened before interrupting. In one the client cancels the RPC while
  four readers loop on Check and Get; every read must be a miss or the full
  byte-identical blob, and the temp file must be cleaned up. In the other the
  server process is hard-killed (SIGKILL or TerminateProcess) and restarted on
  the same storage: the key is a miss, nothing in `tmp/` survives, and the key
  can be uploaded again. They wait on observed file sizes, not fixed delays.
  These tests found one bug, fixed in the server: a cancelled upload dropped the
  handler without running its cleanup and leaked the temp file until the next
  restart. Readers were never affected.
  Limits: they show readers never observe a partial blob, not that data
  survives power loss (the server `sync_all`s the temp file but not the
  directory). The local cache uses the same temp file and rename, covered by a
  property test, but there is no kill test for the client.
- **End-to-end** (`scripts/e2e.sh`, 26) runs the real client binary through
  local hit, remote hit and build, exit code passthrough, what happens when the
  server is unreachable or the key is wrong, and the same again over TLS.

## Mutation testing

I also tried breaking the design on purpose (16 mutations) to see whether the
tests would notice. 13 were caught. The three that weren't:

- Deleting the input sort isn't noticed on Windows, because NTFS already
  returns entries in name order. Reversing the sort is caught. The deletion
  only matters on ext4 and network filesystems, which is why CI also runs Linux
  and macOS.
- Removing either one of the two write-once checks alone isn't noticed, since
  the other still stops an overwrite. Removing both is caught.
