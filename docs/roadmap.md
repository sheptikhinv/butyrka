# Release plan

These milestones describe intended behavior. Versions indicate sequencing.
The first implementation should deliver a complete local listening workflow
before introducing any dependency on another instance.

## v0.1 — Standalone server

- Run a single server with SQLite, a bundled admin UI and persistent storage.
  Support Docker and a native executable. Package FFmpeg for Docker.
- Create the first admin, manage local accounts and grant access per library.
  Keep registration closed by default.
- Index multiple read-only music directories, extract tags and covers,
  rescan incrementally and search across accessible libraries.
- Support existing players through the Subsonic API and OpenSubsonic
  extensions. Prioritize login, browsing, search, artwork, playback, seeking,
  playlists, favorites and playback reporting.
- Stream original files and transcode with FFmpeg when required.
- Preserve stable track identities, separate audio locations from metadata
  and keep library ownership explicit for future federation.

**Release check** — Mount a real collection read-only, scan it and connect
an existing player such as Symfonium or Feishin. Find an album, seek in a
track, play a transcoded stream, save a playlist and favorite a song.
Restart and rescan. Confirm that the playlist, favorites and reported plays
survive and that a restricted account cannot access another library.
Record which clients and protocol features were actually tested.

## v0.2 — Trusted federation

Connect reachable instances over HTTP(S). Add invitations, directional
library grants, initial and incremental catalog sync, proxied playback and
an optional bounded cache. See [Federation](federation.md).

**Release check** — With only a home account, use the same player to search
a friend's shared library and play a mixed playlist. Verify seeking, peer
outage and recovery, then revoke access and check cached playback too.

## v0.3 — Managed libraries

Add web uploads for authorized curators, an import inbox, optional beets
matching, manual review, duplicate handling and configurable file organization.
See [Library management](libraries.md).

**Release check** — Import a tagged album, an ambiguous release and a
duplicate. Review uncertain matches and retry an interrupted import without
losing originals or publishing duplicate tracks.

## Longer-term ideas

- Evaluate built-in NAT traversal only after testing federation on real networks.
- Start recommendations with listening history, favorites, genres and artists.
  A small group may have too few listeners for collaborative filtering.
  Later, evaluate local audio embeddings for track radio, mixes and queue
  continuation. Compare vectors only within a compatible model and version.
- Explore personal listening statistics and yearly summaries. Store reported
  plays from v0.1, including time, user, track and source. Keep client and
  played duration optional. A byte-range request alone cannot establish
  that someone listened to a song or skipped it.
- Revisit custom players and a dedicated client API if Subsonic limits a
  concrete feature. Social profiles, shared activity and cross-instance
  collaborative playlists remain open questions.
