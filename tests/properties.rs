// Property tests against a real cache-server. One server is shared by every
// case in a test; each case stores a different blob.
#![allow(clippy::result_large_err)]

mod common;

use common::{TestClient, TestServer};

use cache_tool::cache::{CheckRequest, GetRequest, PutRequest, put_request};
use proptest::prelude::*;

const CHUNK_SIZE: usize = 64 * 1024;

async fn put(client: &mut TestClient, hash: &str, data: &[u8], chunk: usize) {
    let mut messages = vec![PutRequest {
        data: Some(put_request::Data::Hash(hash.to_string())),
    }];
    for piece in data.chunks(chunk) {
        messages.push(PutRequest {
            data: Some(put_request::Data::Chunk(piece.to_vec())),
        });
    }
    client
        .put(tokio_stream::iter(messages))
        .await
        .expect("put succeeds");
}

async fn get(client: &mut TestClient, hash: &str) -> Vec<u8> {
    let mut stream = client
        .get(GetRequest {
            hash: hash.to_string(),
        })
        .await
        .expect("get succeeds")
        .into_inner();
    let mut bytes = Vec::new();
    while let Some(response) = stream.message().await.expect("stream ok") {
        bytes.extend_from_slice(&response.chunk);
    }
    bytes
}

fn config() -> ProptestConfig {
    ProptestConfig {
        cases: 16,
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

// Blob sizes cross the 64 KiB chunk boundary on both the upload and the
// download side, and include the empty blob.
fn blob() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        1 => Just(Vec::new()),
        4 => prop::collection::vec(any::<u8>(), 1..4096),
        1 => prop::collection::vec(any::<u8>(), CHUNK_SIZE - 2..CHUNK_SIZE * 2 + 3),
    ]
}

// One server and one runtime for the whole test, owned here so Drop stops the
// server and removes its storage.
#[test]
fn put_then_get_returns_identical_bytes() {
    let server = TestServer::start();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let chunk_sizes = prop_oneof![Just(7usize), Just(1000), Just(CHUNK_SIZE)];
    let mut runner = proptest::test_runner::TestRunner::new(config());

    // Whatever bytes go in under a key come back identical, however the
    // client splits them into chunks, and the server reports the key present.
    runner
        .run(&(blob(), chunk_sizes), |(data, chunk)| {
            let hash = blake3::hash(&data).to_hex().to_string();

            let got = runtime.block_on(async {
                let mut client = server.client().await;
                put(&mut client, &hash, &data, chunk).await;
                let exists = client
                    .check(CheckRequest { hash: hash.clone() })
                    .await
                    .unwrap()
                    .into_inner()
                    .exists;
                assert!(exists);
                get(&mut client, &hash).await
            });

            prop_assert_eq!(got, data);
            Ok(())
        })
        .unwrap();
}
