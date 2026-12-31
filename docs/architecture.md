# Standalone architecture

The proposed v0.1 design is a modular Rust application with one server
process and one SQLite database. Tokio handles concurrent I/O. Rust gives
us control over buffering and memory use on small home servers. Validate
those choices with measurements on constrained hardware.

## Proposed repository layout

Create components as their first use cases land. This tree describes
responsibilities, not files that already exist.

```text
Cargo.toml           Cargo workspace
crates/
  server/            Binary, configuration, HTTP routing, admin API, jobs, UI assets
  core/              Catalog, library scans, permissions, playback, user data
  db/                SQLx queries, SQLite connections, migrations and search
  media/             Tags, artwork, probing, hashing, range reads and FFmpeg
  subsonic/          Client authentication, endpoints, wire types and errors
web/                 Svelte admin SPA
migrations/          Versioned SQLite schema changes
tests/               Fixtures and end-to-end scenarios
docs/                Product and architecture decisions
```

Add `crates/federation/` in v0.2 and consider `workers/metadata/` in v0.3.
Keep future transports and optional import tools out of the standalone build.

## Request flow

```mermaid
flowchart TD
    Player[Subsonic player] --> Sub[Subsonic adapter]
    Admin[Admin SPA] --> API[Management API]
    Sub --> Core[Core services]
    API --> Core
    Jobs[Scan jobs] --> Core
    Core --> DB[SQLite and FTS5]
    Core --> Media[Media operations]
    Media --> Files[Music directories]
    Media --> FFmpeg[FFmpeg process]
```

The server composes dependencies and owns startup, shutdown and job limits.
The Subsonic adapter translates XML or JSON responses, request parameters,
authentication and errors. Both HTTP interfaces use the same access checks
in core, including direct requests by ID. Core uses the database and media
crates. Media operations have no knowledge of accounts or client protocols.

## Technology choices

| Area | Proposed tools |
| --- | --- |
| HTTP and async I/O | Axum, Tokio, Tower, Reqwest for outgoing HTTP |
| Storage | SQLite in WAL mode, SQLx, FTS5 |
| Serialization | Serde and quick-xml |
| Media | Lofty for tags, BLAKE3 for file hashes, FFmpeg for transcoding, Symphonia if additional probing is needed |
| Runtime | clap, TOML configuration, tracing, rust-embed |
| Admin UI | Svelte 5, TypeScript, Vite, Bun, Tailwind CSS and shadcn-svelte |
| Development | Cargo workspace, mise, rustfmt, Clippy, GitHub Actions |

## Catalog and identity

- A library groups files under an owner and an access policy. Begin with
  local libraries. Later, scope imported identities by origin instance and
  remote ID to prevent collisions.
- Artists can have multiple credits on albums and tracks. A track represents
  a position on a release. A recording may appear on several releases.
- Give each track a stable local ID. Playlists, favorites and history refer
  to that ID. A path or file hash can change when a file moves or is retagged.
- A source describes where to read audio and its codec, duration and bitrate.
  Start with local files. A later remote source can reference a peer and its
  track ID. Keep authorization attached to the originating library.
- Keep playlist order and repeated entries. Preserve references across
  temporary unavailability. Cross-instance deduplication can wait until
  matching quality is understood.

## Storage and search

Keep the database, configuration, instance identity and artwork under
`/data`. Store disposable audio and transcode caches separately from
originals. Mount external collections under `/music` read-only. Embed the
compiled admin SPA in the executable. Target Linux x86_64 and ARM64.

Use short batched writes, bounded read concurrency and a local FTS5 index.
Apply library permissions before pagination and counts. Test search with
Cyrillic, Japanese text, mixed scripts and Unicode normalization. Evaluate
tokenization and transliteration against those examples.

## Playback

Resolve a permitted source before opening it. Prefer direct playback.
Stream requested byte ranges with bounded buffers and backpressure.
Cancel reads and stop associated FFmpeg work when the client disconnects.
Limit concurrent transcodes so a busy server can still serve direct streams.
Treat seeking in transcoded output separately from byte offsets in the original.

## Initial performance targets

These are hypotheses for a release build on an SSD-backed host. Record CPU,
RAM, collection size, concurrency, cache state and the measurement method
with each run. Include a small machine with 2 GB RAM in the test plan.

| Metric | Target |
| --- | ---: |
| Idle server RSS, excluding optional workers | < 50 MB |
| Cold startup with an existing catalog | < 1 s |
| Search across 100,000 tracks, p95 | < 50 ms |
| Album lookup, p95 | < 10 ms |
| Local direct playback, server time to first byte | < 20 ms |
| Additional memory per direct stream | < 1 MB |
| Compressed executable including admin assets | < 30 MB |

Measure direct playback separately from transcoding and remote streaming.
Repeat under concurrent scans to expose disk contention and database stalls.
