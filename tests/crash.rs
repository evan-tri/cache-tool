// Crash tests: an upload that dies partway must never be visible to a reader.
//
// The server writes each Put to tmp/<uuid> and renames it into blobs/<hash>
// only after the whole stream arrives, so a reader can see a miss or the
// complete blob and nothing in between. These tests check that against real
// aborted and killed uploads. They wait on observed state (bytes on disk),
// never on a fixed delay, and assert that the interruption really landed
// mid-upload before they interrupt it.
#![allow(clippy::result_large_err)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::{TestClient, TestServer};

use cache_tool::cache::{CheckRequest, GetRequest, PutRequest, put_request};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::Code;

const CHUNK: usize = 64 * 1024;
const SENT_CHUNKS: usize = 8; // 512 KiB reach the server before the interruption
const TOTAL_CHUNKS: usize = 16; // the full blob is 1 MiB

fn blob() -> Vec<u8> {
    // Non-repeating so a spliced or truncated read cannot compare equal.
    (0..CHUNK * TOTAL_CHUNKS)
        .map(|i| (i.wrapping_mul(31).wrapping_add(i >> 8)) as u8)
        .collect()
}

fn chunk_msg(data: &[u8]) -> PutRequest {
    PutRequest {
        data: Some(put_request::Data::Chunk(data.to_vec())),
    }
}

fn header(hash: &str) -> PutRequest {
    PutRequest {
        data: Some(put_request::Data::Hash(hash.to_string())),
    }
}

/// Polls `condition` until it holds, failing the test after 30 s.
async fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Size of the largest file in the server's tmp dir (0 if none).
fn tmp_bytes(server: &TestServer) -> u64 {
    std::fs::read_dir(server.tmp())
        .map(|entries| {
            entries
                .flatten()
                // Not DirEntry::metadata: on Windows that can report a stale length
                // for a file another process is still writing.
                .filter_map(|e| std::fs::metadata(e.path()).ok())
                .map(|m| m.len())
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0)
}

/// Starts a Put that sends the header and the first SENT_CHUNKS chunks, then
/// stalls with the stream still open. Returns once the server has written all
/// of those bytes to its temp file, so the upload is provably partway through.
async fn start_stalled_put(
    server: &TestServer,
    hash: &str,
    data: &[u8],
) -> (
    mpsc::Sender<PutRequest>,
    tokio::task::JoinHandle<Result<(), tonic::Status>>,
) {
    let mut client = server.client().await;
    let (tx, rx) = mpsc::channel(TOTAL_CHUNKS + 1);

    tx.send(header(hash)).await.unwrap();
    for piece in data.chunks(CHUNK).take(SENT_CHUNKS) {
        tx.send(chunk_msg(piece)).await.unwrap();
    }

    let task = tokio::spawn(async move { client.put(ReceiverStream::new(rx)).await.map(|_| ()) });

    let partial = (CHUNK * SENT_CHUNKS) as u64;
    wait_for("the server to receive the partial upload", || {
        tmp_bytes(server) >= partial
    })
    .await;

    assert!(
        !server.has_blob(hash),
        "the blob must not be published while the upload is incomplete"
    );
    assert!(tmp_bytes(server) < (CHUNK * TOTAL_CHUNKS) as u64);

    (tx, task)
}

#[derive(Default)]
struct ReaderStats {
    checks_hit: AtomicUsize,
    gets_miss: AtomicUsize,
    gets_full: AtomicUsize,
    violations: AtomicUsize,
}

/// Concurrent readers that Check and Get `hash` in a loop. Any Get that
/// succeeds must return exactly `expected`; NotFound is a clean miss; any
/// other outcome counts as a violation.
fn spawn_readers(
    server: &TestServer,
    hash: &str,
    expected: Arc<Vec<u8>>,
    stop: Arc<AtomicBool>,
    stats: Arc<ReaderStats>,
    count: usize,
) -> Vec<tokio::task::JoinHandle<()>> {
    (0..count)
        .map(|_| {
            let hash = hash.to_string();
            let expected = expected.clone();
            let stop = stop.clone();
            let stats = stats.clone();
            let url = server.url();
            tokio::spawn(async move {
                let channel = tonic::transport::Channel::from_shared(url)
                    .unwrap()
                    .connect()
                    .await
                    .unwrap();
                let mut client: TestClient =
                    cache_tool::cache::cache_client::CacheClient::with_interceptor(
                        channel,
                        common::AuthInterceptor(None),
                    );
                while !stop.load(Ordering::Relaxed) {
                    if let Ok(r) = client.check(CheckRequest { hash: hash.clone() }).await
                        && r.into_inner().exists
                    {
                        stats.checks_hit.fetch_add(1, Ordering::Relaxed);
                    }

                    match client.get(GetRequest { hash: hash.clone() }).await {
                        Err(status) if status.code() == Code::NotFound => {
                            stats.gets_miss.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(_) => {
                            stats.violations.fetch_add(1, Ordering::Relaxed);
                        }
                        Ok(response) => {
                            let mut stream = response.into_inner();
                            let mut bytes = Vec::new();
                            let mut ok = true;
                            loop {
                                match stream.message().await {
                                    Ok(Some(m)) => bytes.extend_from_slice(&m.chunk),
                                    Ok(None) => break,
                                    Err(_) => {
                                        ok = false;
                                        break;
                                    }
                                }
                            }
                            if ok && bytes == *expected {
                                stats.gets_full.fetch_add(1, Ordering::Relaxed);
                            } else {
                                stats.violations.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                    tokio::task::yield_now().await;
                }
            })
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_aborted_upload_is_never_visible_to_concurrent_readers() {
    let server = TestServer::start();
    let data = Arc::new(blob());
    let hash = common::test_hash("aborted upload");

    let stop = Arc::new(AtomicBool::new(false));
    let stats = Arc::new(ReaderStats::default());
    let readers = spawn_readers(&server, &hash, data.clone(), stop.clone(), stats.clone(), 4);

    // Readers are running before, during and after the interrupted upload.
    wait_for("readers to observe a miss", || {
        stats.gets_miss.load(Ordering::Relaxed) > 0
    })
    .await;

    let (tx, task) = start_stalled_put(&server, &hash, &data).await;

    // The client dies mid-stream: cancel the RPC, then drop the sender.
    task.abort();
    let _ = task.await;
    drop(tx);

    // The server notices, discards the partial temp file, and publishes nothing.
    wait_for("the server to discard the partial upload", || {
        server.tmp_count() == 0
    })
    .await;
    assert_eq!(server.blob_count(), 0, "an aborted upload left a blob");

    // Readers keep running against the post-abort state.
    let misses = stats.gets_miss.load(Ordering::Relaxed);
    wait_for("readers to observe the post-abort miss", || {
        stats.gets_miss.load(Ordering::Relaxed) > misses
    })
    .await;
    assert_eq!(stats.checks_hit.load(Ordering::Relaxed), 0);
    assert_eq!(stats.gets_full.load(Ordering::Relaxed), 0);

    // A retry of the same key succeeds and readers then see the whole blob.
    let mut client = server.client().await;
    let mut messages = vec![header(&hash)];
    messages.extend(data.chunks(CHUNK).map(chunk_msg));
    client.put(tokio_stream::iter(messages)).await.unwrap();

    wait_for("readers to observe the complete blob", || {
        stats.gets_full.load(Ordering::Relaxed) > 0
    })
    .await;

    stop.store(true, Ordering::Relaxed);
    for reader in readers {
        reader.await.unwrap();
    }
    assert_eq!(
        stats.violations.load(Ordering::Relaxed),
        0,
        "a reader saw something other than a miss or the complete blob"
    );
    assert_eq!(server.blob_bytes(&hash), *data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_killed_mid_upload_serves_nothing_after_restart() {
    let mut server = TestServer::start();
    let data = Arc::new(blob());
    let hash = common::test_hash("killed server");

    let (tx, task) = start_stalled_put(&server, &hash, &data).await;
    assert_eq!(
        server.tmp_count(),
        1,
        "the partial upload should be on disk"
    );

    // Hard kill (SIGKILL / TerminateProcess): no cleanup code runs.
    server.stop();
    let _ = task.await;
    drop(tx);

    // The partial file survived the kill, and the blob was never published.
    assert!(
        server.tmp_count() >= 1,
        "the kill did not land mid-upload: no temp file remained"
    );
    assert!(!server.has_blob(&hash));
    assert_eq!(server.blob_count(), 0);

    server.start_again();

    // Restart discards temp leftovers and the key is a clean miss.
    assert_eq!(server.tmp_count(), 0, "temp leftovers survived a restart");
    let mut client = server.client().await;
    let exists = client
        .check(CheckRequest { hash: hash.clone() })
        .await
        .unwrap()
        .into_inner()
        .exists;
    assert!(!exists);
    let err = client
        .get(GetRequest { hash: hash.clone() })
        .await
        .unwrap_err();
    assert_eq!(err.code(), Code::NotFound);

    // The key is usable afterwards: a full upload is stored and served intact.
    let mut messages = vec![header(&hash)];
    messages.extend(data.chunks(CHUNK).map(chunk_msg));
    client.put(tokio_stream::iter(messages)).await.unwrap();

    let mut stream = client
        .get(GetRequest { hash: hash.clone() })
        .await
        .unwrap()
        .into_inner();
    let mut bytes = Vec::new();
    while let Some(m) = stream.message().await.unwrap() {
        bytes.extend_from_slice(&m.chunk);
    }
    assert_eq!(bytes, *data);
}
