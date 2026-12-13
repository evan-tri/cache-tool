# Build:  docker build -t cache-server .
# Run:    see "Docker" in README.md

FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY proto ./proto
COPY src ./src
# Cargo.toml declares a [[bench]] target, and cargo refuses the manifest if its
# file is missing, so it is copied even though it is not built.
COPY benches ./benches
# Tests and fixtures are not needed to build the binary.
RUN cargo build --release --locked --bin cache-server

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 --home-dir /data --shell /usr/sbin/nologin cache \
    && mkdir -p /data && chown cache:cache /data
COPY --from=build /src/target/release/cache-server /usr/local/bin/cache-server
USER cache
VOLUME /data
# gRPC and (opt-in) metrics. Nothing is enabled by default except gRPC.
EXPOSE 50051 9100
# No API key is baked in: pass CACHE_SERVER_API_KEY at run time.
ENTRYPOINT ["cache-server", "--storage", "/data"]
CMD ["--addr", "0.0.0.0:50051"]
