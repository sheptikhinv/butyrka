# Release verification log

This record tracks the automated and protocol-level release checks defined in
the [release plan](roadmap.md).

## Running checks

```bash
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
bun run --cwd web check && bun run --cwd web build
python3 -m unittest discover -s workers/metadata -v
```

## v0.1 — Standalone server

Covered by `crates/server/tests/v01_standalone.rs`, `crates/media` unit tests
and `crates/db` FTS5 tests:

- **Subsonic / OpenSubsonic endpoints verified** — `ping`, `ping.view`,
  `getOpenSubsonicExtensions`, `getMusicFolders`, `getArtists`, `getArtist`,
  `getAlbum`, `getSong`, `getGenres`, `getAlbumList`, `getAlbumList2`,
  `getRandomSongs`, `getSongsByGenre`, `search2`, `search3`, `stream`,
  `download`, `getCoverArt`, `star`, `unstar`, `getStarred`, `getStarred2`,
  `getPlaylists`, `getPlaylist`, `createPlaylist`, `updatePlaylist`,
  `deletePlaylist`, `scrobble`, `getUser`, `getUsers`, `getPlayQueue`,
  `savePlayQueue`.
- **Auth & wire formats** — Salted MD5 token (`t`/`s`), hex-encoded password
  (`p=enc:...`), plaintext `p=`, JSON (`f=json`), XML (`f=xml`) and JSONP.
- **Playback & media** — Direct byte-range streaming (`206 Partial Content`),
  FFmpeg transcoding (`format=mp3&maxBitRate=128&timeOffset=1`) with bounded
  concurrency and process termination on drop, folder and embedded artwork
  extraction + aspect-preserving resize cache.
- **Persistence & permissions** — First-admin bootstrap with closed
  registration, per-library listener restrictions enforced on search and direct
  ID lookups, Cyrillic / Latin transliteration / Japanese CJK FTS5 search,
  playlists with repeated tracks, favorites, play history (`scrobble`), and
  BLAKE3 move reconciliation surviving restart and rescan.

## v0.2 — Trusted federation

Covered by `crates/server/tests/v02_federation.rs` and `crates/federation` unit
tests:

- **Trust & protocol** — Ed25519 request (`butyrka-request-v1`) and response
  (`butyrka-response-v1`) signatures, ±60 s clock skew & persistent replay
  nonce table, single-use `bty1.*` invitations, directional grants and strict
  non-transitivity (remote libraries rejected with `403` if re-shared).
- **Sync & playback** — Snapshot and cursor-based incremental sync
  (`/libraries/{id}/changes?since=...`), mixed local + peer playlist using only
  a home Subsonic account, byte-range proxying, bounded half-open interval disk
  cache with LRU eviction and strict online grant verification
  (`/grants/check`).
- **Outage & revocation** — Peer outage blocks cached playback while preserving
  indexed references and playlists, recovery restores playback cleanly, and
  single-direction revocation hides catalog entries, purges cache and leaves
  the opposite direction intact.

## v0.3 — Managed libraries

Covered by `crates/server/tests/v03_managed.rs` and
`workers/metadata/test_worker.py`:

- **Curation & permissions** — Managed library settings (`path_template`,
  `inbox_path`, opt-in `write_tags`, `enable_metadata_worker`, `enable_chroma`),
  `curator` role scoped per library, separate `can_delete_originals` guard, and
  `403` denial for unrelated listeners.
- **Import & review** — Web multipart upload and inbox scanning, exact BLAKE3
  and recording duplicate detection before external lookups, short-lived JSONL
  Python metadata worker (read-only verified by SHA-256 + mtime, beets
  `ReadOnlyImportSession` adapter + zero-dependency fallback), multi-candidate
  ambiguous release review, crash interruption after `files_placed` with
  idempotent retry publishing a single release while keeping originals intact,
  and curator metadata overrides preserved across rescans.
