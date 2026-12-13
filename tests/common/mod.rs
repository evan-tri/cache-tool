#![allow(dead_code)]

use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use cache_tool::cache::cache_client::CacheClient;
use tonic::codegen::InterceptedService;
use tonic::metadata::{Ascii, MetadataValue};
use tonic::service::Interceptor;
use tonic::transport::{Certificate, Channel, ClientTlsConfig};

pub type TestClient = CacheClient<InterceptedService<Channel, AuthInterceptor>>;

/// The test fixture cert is self-signed for 127.0.0.1 / localhost with a
/// 10-year expiry — see tests/data/tls/ — regenerate with:
///   openssl req -x509 -newkey rsa:2048 -keyout server.key -out server.pem \
///     -days 3650 -nodes -subj "/CN=cache-tool-test" \
///     -addext "subjectAltName=IP:127.0.0.1,DNS:localhost" \
///     -addext "basicConstraints=critical,CA:FALSE" \
///     -addext "keyUsage=critical,digitalSignature,keyEncipherment" \
///     -addext "extendedKeyUsage=serverAuth"
/// CA:FALSE is load-bearing: rustls refuses a CA-flagged certificate in the
/// end-entity slot of a handshake, so a CA:TRUE leaf fails for the server
/// even though it is otherwise a valid, if unconventional, trust anchor for
/// the client's own ca_certificate().
pub fn tls_fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/tls")
}

#[derive(Clone)]
pub struct AuthInterceptor(pub Option<String>);

impl Interceptor for AuthInterceptor {
    fn call(
        &mut self,
        mut request: tonic::Request<()>,
    ) -> Result<tonic::Request<()>, tonic::Status> {
        if let Some(key) = &self.0 {
            let value: MetadataValue<Ascii> = format!("Bearer {key}")
                .parse()
                .map_err(|_| tonic::Status::invalid_argument("bad key"))?;
            request.metadata_mut().insert("authorization", value);
        }
        Ok(request)
    }
}

pub struct TestServer {
    child: Option<Child>,
    api_key: Option<String>,
    max_size_gb: Option<f64>,
    tls: bool,
    metrics_port: Option<u16>,
    pub port: u16,
    pub storage: PathBuf,
}

impl TestServer {
    pub fn start() -> Self {
        Self::start_with(None, None)
    }

    pub fn start_with(api_key: Option<&str>, max_size_gb: Option<f64>) -> Self {
        Self::start_full(api_key, max_size_gb, false)
    }

    pub fn start_tls() -> Self {
        Self::start_full(None, None, true)
    }

    pub fn start_with_metrics() -> Self {
        let mut server = Self::build(None, None, false);
        server.metrics_port = Some(free_port());
        server.start_again();
        server
    }

    fn start_full(api_key: Option<&str>, max_size_gb: Option<f64>, tls: bool) -> Self {
        let mut server = Self::build(api_key, max_size_gb, tls);
        server.start_again();
        server
    }

    fn build(api_key: Option<&str>, max_size_gb: Option<f64>, tls: bool) -> Self {
        let port = free_port();
        let storage = std::env::temp_dir().join(format!("cache-tool-test-{port}-{}", now_nanos()));
        std::fs::create_dir_all(&storage).expect("create storage dir");

        TestServer {
            child: None,
            api_key: api_key.map(str::to_owned),
            max_size_gb,
            tls,
            metrics_port: None,
            port,
            storage,
        }
    }

    /// Fetches /metrics over plain HTTP and returns the body.
    pub fn scrape_metrics(&self) -> String {
        use std::io::{Read, Write};
        let port = self.metrics_port.expect("server started without metrics");
        let mut sock = TcpStream::connect(("127.0.0.1", port)).expect("connect to metrics");
        sock.write_all(b"GET /metrics HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
            .expect("send request");
        let mut out = String::new();
        sock.read_to_string(&mut out).expect("read response");
        assert!(
            out.starts_with("HTTP/1.1 200"),
            "unexpected response: {out}"
        );
        out
    }

    pub fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn start_again(&mut self) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cache-server"));
        command
            .arg("--addr")
            .arg(format!("127.0.0.1:{}", self.port))
            .arg("--storage")
            .arg(&self.storage)
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        if let Some(key) = &self.api_key {
            command.arg("--api-key").arg(key);
        }
        if let Some(gb) = self.max_size_gb {
            command.arg("--max-size-gb").arg(format!("{gb:.12}"));
        }
        if self.tls {
            let fixtures = tls_fixture_dir();
            command
                .arg("--tls-cert")
                .arg(fixtures.join("server.pem"))
                .arg("--tls-key")
                .arg(fixtures.join("server.key"));
        }

        if let Some(port) = self.metrics_port {
            command
                .arg("--metrics-addr")
                .arg(format!("127.0.0.1:{port}"));
        }

        command.env_remove("CACHE_SERVER_API_KEY");

        self.child = Some(command.spawn().expect("spawn cache-server"));
        self.wait_until_listening();
        if let Some(port) = self.metrics_port {
            wait_for_port(port);
        }
    }

    pub fn url(&self) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        format!("{scheme}://127.0.0.1:{}", self.port)
    }

    pub fn blobs(&self) -> PathBuf {
        self.storage.join("blobs")
    }

    pub fn tmp(&self) -> PathBuf {
        self.storage.join("tmp")
    }

    pub fn blob_count(&self) -> usize {
        count_entries(&self.blobs())
    }

    pub fn tmp_count(&self) -> usize {
        count_entries(&self.tmp())
    }

    pub fn has_blob(&self, hash: &str) -> bool {
        self.blobs().join(hash).exists()
    }

    pub fn blob_bytes(&self, hash: &str) -> Vec<u8> {
        std::fs::read(self.blobs().join(hash)).expect("read blob")
    }

    pub fn delete_index(&self) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(self.storage.join(format!("metadata.db{suffix}")));
        }
    }

    pub async fn client(&self) -> TestClient {
        self.client_with_key(None).await
    }

    pub async fn client_with_key(&self, api_key: Option<&str>) -> TestClient {
        let channel = Channel::from_shared(self.url())
            .expect("valid url")
            .connect()
            .await
            .expect("connect to test server");

        CacheClient::with_interceptor(channel, AuthInterceptor(api_key.map(str::to_owned)))
    }

    /// Connects trusting the fixture cert's own CA, as `--ca-cert` would.
    pub async fn client_tls_trusted(&self) -> TestClient {
        let ca = std::fs::read(tls_fixture_dir().join("server.pem")).expect("read fixture cert");
        let tls = ClientTlsConfig::new().ca_certificate(Certificate::from_pem(ca));

        let channel = Channel::from_shared(self.url())
            .expect("valid url")
            .tls_config(tls)
            .expect("valid tls config")
            .connect()
            .await
            .expect("connect over tls");

        CacheClient::with_interceptor(channel, AuthInterceptor(None))
    }

    /// Connects the way a client with no --ca-cert and a self-signed server
    /// would: nothing is trusted, so the handshake must fail.
    pub async fn connect_tls_untrusted(&self) -> Result<TestClient, tonic::transport::Error> {
        let tls = ClientTlsConfig::new().with_native_roots();

        let channel = Channel::from_shared(self.url())
            .expect("valid url")
            .tls_config(tls)
            .expect("valid tls config")
            .connect()
            .await?;

        Ok(CacheClient::with_interceptor(
            channel,
            AuthInterceptor(None),
        ))
    }

    fn wait_until_listening(&self) {
        wait_for_port(self.port);
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.storage);
    }
}

pub fn test_hash(label: &str) -> String {
    blake3::hash(label.as_bytes()).to_hex().to_string()
}

/// Converts a byte budget into the --max-size-gb value the server expects.
pub fn gb(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0 * 1024.0)
}

fn wait_for_port(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("cache-server did not start listening on port {port}");
}

fn count_entries(dir: &PathBuf) -> usize {
    std::fs::read_dir(dir)
        .map(|entries| entries.flatten().count())
        .unwrap_or(0)
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral port")
        .local_addr()
        .expect("read local addr")
        .port()
}

fn now_nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}
