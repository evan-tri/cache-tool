# Monitoring

Prometheus scrape config and a Grafana dashboard for `cache-server`.

1. Start the server with metrics on a loopback or private address:
   `cache-server --metrics-addr 127.0.0.1:9100 ...`
   The endpoint has no authentication and no TLS. Do not expose it publicly.
2. Start Prometheus and Grafana: `docker compose -f monitoring/docker-compose.yml up`
   (edit the target in `prometheus.yml` if the server is not on the Docker host).
3. Open http://127.0.0.1:3000 and the "cache-server" dashboard.

The dashboard shows hit rate (from `Check` requests), requests by method and result, bytes served
and received, fetch time p50/p99 (`histogram_quantile` over
`cache_fetch_duration_seconds`), stored size and blob count, and evictions.

Fetch duration is measured on the server, from the Get request to the last
chunk handed to the transport. It is not client-observed latency, and it does
not include network time beyond transport backpressure.

## Screenshot

TODO (owner): a Grafana screenshot taken while real traffic is flowing goes
here as `monitoring/dashboard.png`. It has not been taken yet.
