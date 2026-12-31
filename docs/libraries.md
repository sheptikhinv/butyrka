# Library management

## Ownership and roles

A library is the unit of access. An admin can keep one collection private,
offer a second to local listeners and share a third with a friend.
Granting access to a peer and granting access to a local account are
separate decisions.

| Role | Intended permissions |
| --- | --- |
| Listener | Browse and play granted libraries, manage personal playlists and favorites. Default for new accounts. |
| Admin | Manage accounts, libraries, permissions, server settings and future peer connections. |
| Curator (managed libraries) | Upload and correct metadata in assigned libraries. Deleting originals requires a separate permission. |

Start with admin and listener access. Introduce curation when uploads arrive.
Keep ordinary listener accounts read-only with respect to the collection.

## External libraries — v0.1

The owner arranges files on disk. Butyrka reads the collection in place
and stores catalog data and extracted covers in its own data directory.

1. Discover files under configured library roots. Record path, size,
   modification time and scan state.
2. Read tags, duration, format and embedded artwork for new or changed files.
   Preserve usable metadata even if some fields are missing.
3. Use cheap file attributes to skip unchanged files. Compute a content hash
   when needed to detect byte-identical copies or reconcile a move.
4. Bound concurrent disk work and update the catalog and search index in
   batches. Keep existing identities where a match is reliable.
5. Distinguish an unavailable mount or failed scan from confirmed removal.
   Preserve user references when a scan cannot finish.

The server should work entirely from local files and tags. External metadata
lookups are optional. Keep user corrections separate from scanned values so
a rescan can preserve them.

## Managed libraries — v0.3 proposal

Admins and curators can import through an inbox or web upload. Butyrka
owns the destination layout and records import decisions. A library may
use a template such as `{album_artist}/{year} - {album}/{track} - {title}.{ext}`.
Writing corrected tags to files is a separate opt-in setting.

### Matching and review

1. Inspect tags, filenames and folder structure. Check exact file hashes
   before performing remote lookups.
2. Group likely albums. Support individual tracks and split mixed folders
   when the evidence allows it.
3. Ask the optional metadata worker for candidates. Use MusicBrainz IDs
   where available. With the chroma plugin enabled, compute Chromaprint
   fingerprints locally and send fingerprints and durations to AcoustID.
4. Compare release candidates using track mappings, titles, credits,
   durations, ordering and other tracks in the folder. A recording can
   appear on an original album, a reissue and a compilation.
5. Allow automatic acceptance of strong recommendations under an explicit
   policy. Show ambiguous candidates side by side with their proposed changes.
   Offer preview, manual correction, import as-is and skip. Treat the beets
   distance as a ranking signal, not a calibrated probability.
6. Recheck the source before applying a decision. Stage changes, record
   progress and reconcile unfinished work on retry. Publish only completed
   imports to the catalog and later to peers.

Different encodings, masters and editions can sound similar. Offer to keep
multiple sources, prefer one or skip a duplicate. Never delete an original
solely because an automatic match scored well.

## Proposed beets integration

A short-lived Python worker would process an import queue via JSON Lines
over stdin and stdout. Send file references and a job ID. Return candidate
releases, recording IDs, per-file track mappings, distances, recommendations
and errors. Persist review decisions in Butyrka so the worker can exit
while a curator considers a match.

The worker proposes metadata. Butyrka controls the catalog, permissions,
file operations and publication. Keep the worker optional so a standalone
installation can index and play music without Python.

The adapter remains unproven. Validate it against a pinned beets release.

- Inspect [autotag matching](https://github.com/beetbox/beets/blob/master/beets/autotag/match.py)
  for album and single-track proposals.
- Prototype a custom [import session](https://github.com/beetbox/beets/blob/master/beets/importer/session.py)
  that captures choices and skips application. Exercise the
  [import stages](https://github.com/beetbox/beets/blob/master/beets/importer/stages.py)
  so plugins such as [chroma](https://github.com/beetbox/beets/blob/master/beetsplug/chroma.py)
  receive their expected events.
- Verify that analysis works with read-only inputs and leaves originals
  untouched. Test missing tags, unknown recordings, unavailable providers
  and multiple editions. The [CLI preview](https://beets.readthedocs.io/en/stable/reference/cli.html)
  only lists files, which is insufficient for the review screen.

Possible later additions include fetching cover art, alternative metadata
providers, genre enrichment and reusing trusted peer metadata for identical
files. Evaluate each provider separately before enabling external queries.
