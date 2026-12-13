//! Remote fetch timing. See `scripts/remote-timing.sh`.
//!
//! For each size, uploads one incompressible artifact under a fresh hash, then
//! fetches it `--runs` times and reports p50 and p99 of the fetch time.
//!
//! What is timed: one `Get` RPC, from sending the request until the last chunk
//! has arrived, over a connection that is already open. The bytes are counted
//! and discarded; nothing is written to disk, decompressed or unpacked, and the
//! `Check` call the real client makes first is not included. One untimed fetch
//! runs first to warm the connection and the server's file cache.

// The interceptor closure must return tonic::Status in its Err position.
#![allow(clippy::result_large_err)]

use cache_tool::cache::cache_client::CacheClient;
use cache_tool::cache::{GetRequest, PutRequest, put_request};
use clap::Parser;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tonic::metadata::{Ascii, MetadataValue};
use tonic::transport::{Certificate, Channel, ClientTlsConfig};

#[derive(Parser)]
struct Args {
    /// Server address, e.g. http://127.0.0.1:50051 or https://host:50051
    #[arg(long)]
    remote: String,
    #[arg(long, env = "CACHE_TOOL_API_KEY", hide_env_values = true)]
    api_key: Option<String>,
    /// CA certificate (PEM) to trust for an https:// remote
    #[arg(long)]
    ca_cert: Option<PathBuf>,
    /// Timed fetches per size
    #[arg(long, default_value_t = 30)]
    runs: usize,
    /// Artifact sizes in MiB
    #[arg(long, value_delimiter = ',', default_values_t = [1usize, 10, 100])]
    sizes_mib: Vec<usize>,
}

type Error = Box<dyn std::error::Error>;

/// Nearest-rank percentile of a sorted slice.
fn percentile(sorted: &[Duration], p: f64) -> Duration {
    let rank = (p / 100.0 * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let args = Args::parse();
    if args.runs == 0 {
        return Err("--runs must be at least 1".into());
    }

    let mut endpoint = Channel::from_shared(args.remote.clone())?;
    if args.remote.starts_with("https://") {
        let tls = match &args.ca_cert {
            Some(path) => {
                ClientTlsConfig::new().ca_certificate(Certificate::from_pem(std::fs::read(path)?))
            }
            None => ClientTlsConfig::new().with_native_roots(),
        };
        endpoint = endpoint.tls_config(tls)?;
    }
    let channel = endpoint.connect().await?;
    let key = args.api_key.clone();
    let mut client = CacheClient::with_interceptor(channel, move |mut req: tonic::Request<()>| {
        if let Some(key) = &key {
            let value: MetadataValue<Ascii> = format!("Bearer {key}")
                .parse()
                .map_err(|_| tonic::Status::invalid_argument("API key is not valid ASCII"))?;
            req.metadata_mut().insert("authorization", value);
        }
        Ok(req)
    });

    let run_id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();

    println!("| artifact | runs | p50 fetch | p99 fetch | min | max | MB/s at p50 |");
    println!("|---|---|---|---|---|---|---|");
    for mib in &args.sizes_mib {
        let len = mib * 1024 * 1024;
        // Incompressible, so the server stores and sends exactly `len` bytes.
        let mut data = vec![0u8; len];
        blake3::Hasher::new()
            .update(format!("remote-timing {run_id} {mib}").as_bytes())
            .finalize_xof()
            .fill(&mut data);
        let hash = blake3::hash(&data).to_hex().to_string();

        let (tx, rx) = tokio::sync::mpsc::channel(4);
        let header_hash = hash.clone();
        tokio::spawn(async move {
            let _ = tx
                .send(PutRequest {
                    data: Some(put_request::Data::Hash(header_hash)),
                })
                .await;
            for chunk in data.chunks(64 * 1024) {
                let msg = PutRequest {
                    data: Some(put_request::Data::Chunk(chunk.to_vec())),
                };
                if tx.send(msg).await.is_err() {
                    break;
                }
            }
        });
        client
            .put(tokio_stream::wrappers::ReceiverStream::new(rx))
            .await?;

        let mut times = Vec::with_capacity(args.runs);
        for i in 0..=args.runs {
            let start = Instant::now();
            let mut stream = client
                .get(GetRequest { hash: hash.clone() })
                .await?
                .into_inner();
            let mut received = 0usize;
            while let Some(msg) = stream.message().await? {
                received += msg.chunk.len();
            }
            let elapsed = start.elapsed();
            if received != len {
                return Err(format!("got {received} bytes, expected {len}").into());
            }
            if i > 0 {
                times.push(elapsed);
            }
        }
        times.sort();
        let p50 = percentile(&times, 50.0);
        let p99 = percentile(&times, 99.0);
        let ms = |d: Duration| format!("{:.1} ms", d.as_secs_f64() * 1000.0);
        println!(
            "| {mib} MiB | {} | {} | {} | {} | {} | {:.0} |",
            args.runs,
            ms(p50),
            ms(p99),
            ms(times[0]),
            ms(*times.last().unwrap()),
            *mib as f64 * 1.048576 / p50.as_secs_f64()
        );
    }
    eprintln!(
        "timed: one Get RPC, request sent to last byte received, connection already open; \
         no disk write, no unpack, no Check; p99 is nearest-rank (with fewer than 100 runs it is the max)"
    );
    Ok(())
}
