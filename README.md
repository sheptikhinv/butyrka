# Butyrka

Butyrka is a self-hosted music server for people who own a music collection and
want to share selected libraries with close friends.

## What it does

- **Stream your collection** — Index read-only music folders, search across
  Latin, Cyrillic, and Japanese scripts, transcode on the fly with FFmpeg, and
  listen from existing Subsonic / OpenSubsonic players (Symfonium, Feishin,
  Tempo, DSub). Accounts, per-library permissions, playlists, favorites, and
  listening history stay on your server.
- **Share libraries with friends** — Pair servers with single-use invitations
  and directional, non-transitive library grants. Search both collections and
  mix tracks in one playlist while your player talks only to your home server;
  each owner keeps their own files.
- **Curate managed libraries** — Let curators upload or drop releases into an
  inbox, review duplicates and metadata matches side by side (with an optional
  beets-compatible Python worker), and publish organized files without losing
  originals.

## Getting started

### Docker

```bash
docker compose up --build -d
```

By default, [docker-compose.yml](docker-compose.yml) mounts
`${BUTYRKA_RUNTIME_DIR:-~/butyrka-data}` into `/data`, `/music` (read-only),
`/managed`, and `/inbox`, and exposes port `4533`. Open `http://localhost:4533`
to create the first administrator, add a library, and connect your player.

For a local two-server federation setup, layer
[docker-compose.federation.yml](docker-compose.federation.yml):

```bash
docker compose -f docker-compose.yml -f docker-compose.federation.yml up -d
```

### Native build

Requirements: Rust (edition 2024), [Bun](https://bun.sh), FFmpeg (for
transcoding), and Python 3 (optional metadata worker).

```bash
bun install --cwd web
bun run --cwd web build
cargo build --release --bin butyrka
./target/release/butyrka --data-dir ./data --bind 0.0.0.0:4533
```

See [butyrka.example.toml](butyrka.example.toml) for configuration options and
`BUTYRKA_*` environment variables.
