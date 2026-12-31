# Butyrka

Butyrka is a self-hosted music server for people who own a music collection and
want to share selected libraries with close friends.

## What it does

- **Standalone playback (v0.1)** — Index read-only music directories, search
  across scripts (Latin, Cyrillic, Japanese) with SQLite FTS5, transcode on the
  fly with FFmpeg, manage local accounts and per-library permissions, and stream
  to existing Subsonic / OpenSubsonic players (Symfonium, Feishin, Tempo, DSub).
- **Trusted federation (v0.2)** — Connect friends' servers over HTTPS (or a
  private overlay network) with Ed25519-signed requests, single-use invitations,
  directional non-transitive library grants, cursor-based catalog sync, proxied
  byte-range playback and an optional bounded cache with online grant checks.
- **Managed libraries (v0.3)** — Grant curators upload and review rights on
  managed libraries, detect exact-hash and recording duplicates, match releases
  via an optional JSON Lines Python metadata worker (beets-compatible), compare
  candidates side by side, and publish crash-safe organized files without losing
  originals.

## Getting started

### Docker

```bash
docker compose up --build -d
```

Mount your persistent data at `/data` and external music read-only under
`/music`, then open `http://localhost:4533` to create the first administrator.

### Native build

Requirements: Rust (edition 2024), [Bun](https://bun.sh), FFmpeg (for
transcoding) and Python 3 (optional metadata worker).

```bash
bun install --cwd web
bun run --cwd web build
cargo build --release --bin butyrka
./target/release/butyrka --data-dir ./data --bind 0.0.0.0:4533
```

See [butyrka.example.toml](butyrka.example.toml) for configuration options and
`BUTYRKA_*` environment variables.

### Verification checks

```bash
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
bun run --cwd web check && bun run --cwd web build
python3 -m unittest discover -s workers/metadata -v
```

## Documentation

- [Release plan](docs/roadmap.md) — v0.1, v0.2 and v0.3 milestones.
- [Architecture](docs/architecture.md) — Workspace crates, catalog model and performance targets.
- [Federation](docs/federation.md) and [Federation protocol](docs/federation-protocol.md) — Trust model, wire signatures, sync and cache policy.
- [Library management](docs/libraries.md) and [Metadata worker](workers/metadata/README.md) — External mounts, managed imports and beets adapter.
- [Admin interface](docs/ui-design.md) — Visual identity, tokens and workflows.
- [Release checks](docs/release-checks.md) — Verified test coverage for v0.1–v0.3.
- [Contributing conventions](AGENTS.md) — Language, branches, commits and PR workflow.
