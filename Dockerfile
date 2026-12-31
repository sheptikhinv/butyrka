# Stage 1: Build Svelte 5 Admin UI
FROM oven/bun:1-slim AS web-builder
WORKDIR /app/web
COPY web/package.json web/bun.lock* ./
RUN bun install --frozen-lockfile || bun install
COPY web/ ./
RUN bun run build

# Stage 2: Build Rust server binary (embeds web/dist via rust-embed)
FROM rust:bookworm AS rust-builder
WORKDIR /app
COPY Cargo.toml Cargo.lock* ./
COPY crates/ ./crates/
COPY migrations/ ./migrations/
COPY --from=web-builder /app/web/dist ./web/dist
RUN cargo build --release --bin butyrka

# Stage 3: Minimal runtime with FFmpeg and optional Python metadata worker
FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates ffmpeg python3 \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 1000 butyrka \
    && useradd --system --uid 1000 --gid 1000 --create-home butyrka

COPY --from=rust-builder /app/target/release/butyrka /usr/local/bin/butyrka
COPY workers/metadata/butyrka_metadata_worker.py /usr/local/lib/butyrka/butyrka_metadata_worker.py
RUN chmod +x /usr/local/lib/butyrka/butyrka_metadata_worker.py

RUN mkdir -p /data /music /managed /inbox \
    && chown -R butyrka:butyrka /data /music /managed /inbox
USER butyrka

ENV BUTYRKA_BIND=0.0.0.0:4533
ENV BUTYRKA_DATA_DIR=/data
ENV BUTYRKA_METADATA_WORKER=/usr/local/lib/butyrka/butyrka_metadata_worker.py
EXPOSE 4533

VOLUME ["/data", "/music", "/managed", "/inbox"]
ENTRYPOINT ["/usr/local/bin/butyrka"]
