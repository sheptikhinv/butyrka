# Stage 1: Build Svelte 5 Admin UI
FROM oven/bun:1-alpine AS web-builder
WORKDIR /app/web
COPY web/package.json web/bun.lock* ./
RUN bun install --frozen-lockfile || bun install
COPY web/ ./
RUN bun run build

# Stage 2: Build Rust server binary (embeds web/dist via rust-embed)
FROM rust:1.86-bookworm AS rust-builder
WORKDIR /app
COPY Cargo.toml Cargo.lock* ./
COPY crates/ ./crates/
COPY migrations/ ./migrations/
COPY --from=web-builder /app/web/dist ./web/dist
RUN cargo build --release --bin butyrka

# Stage 3: Minimal runtime with FFmpeg packaged
FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates ffmpeg \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home butyrka

COPY --from=rust-builder /app/target/release/butyrka /usr/local/bin/butyrka
COPY workers/metadata/butyrka_metadata_worker.py /usr/local/lib/butyrka/butyrka_metadata_worker.py

RUN mkdir -p /data /music && chown -R butyrka:butyrka /data
USER butyrka

ENV BUTYRKA_BIND=0.0.0.0:4533
ENV BUTYRKA_DATA_DIR=/data
EXPOSE 4533

VOLUME ["/data", "/music"]
ENTRYPOINT ["/usr/local/bin/butyrka"]
