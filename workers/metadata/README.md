# Butyrka Metadata Worker

Optional short-lived Python worker that proposes release candidates and per-file
track mappings for Butyrka v0.3 managed library imports.

- **Read-only**: never writes, renames, moves, or deletes audio files.
- **Zero required dependencies**: falls back to a stdlib `local_matcher` when
  `beets` is not installed.
- **Optional beets + Chromaprint**: when `beets` (and optionally `pyacoustid`)
  is installed, runs a non-applying `ImportSession` (`write=False`, `copy=False`,
  `move=False`, `delete=False`) and `beets.autotag.match` to gather candidates.

## Usage

Run directly with Python 3.10+ (no dependencies required):

```bash
python3 workers/metadata/butyrka_metadata_worker.py < request.jsonl
```

To install optional `beets` and AcoustID (`chroma`) support:

```bash
pip install -e "./workers/metadata[all]"
```

## JSON Lines Protocol

The worker reads one JSON object per line from `stdin`, emits one JSON object
per line to `stdout`, and flushes immediately. Malformed lines return a
structured error object without terminating the loop.

### Request

```json
{
  "job_id": "uuid",
  "files": [
    {
      "item_id": "uuid",
      "path": "/abs/path/to/01 - Track.flac",
      "relative_path": "01 - Track.flac",
      "content_hash": "blake3hex",
      "duration_ms": 210000,
      "tags": {
        "title": "Track",
        "artist": "Artist",
        "album_artist": "Artist",
        "album": "Album",
        "track_number": 1,
        "disc_number": 1,
        "year": 2020,
        "genre": "Electronic",
        "musicbrainz_recording_id": null,
        "musicbrainz_album_id": null,
        "musicbrainz_artist_id": null
      }
    }
  ],
  "options": {
    "use_beets": true,
    "use_chroma": false
  }
}
```

### Response

```json
{
  "job_id": "uuid",
  "provider": "local_matcher",
  "recommendation": "strong",
  "candidates": [
    {
      "source": "local_matcher",
      "distance": 0.07,
      "recommendation": "strong",
      "release_title": "Album",
      "album_artist": "Artist",
      "year": 2020,
      "country": null,
      "edition": "Original Release",
      "medium": "Digital Media",
      "musicbrainz_release_id": null,
      "missing_tracks_count": 0,
      "extra_tracks_count": 0,
      "track_mappings": [
        {
          "item_id": "uuid",
          "disc_number": 1,
          "track_number": 1,
          "title": "Track",
          "artist": "Artist",
          "duration_ms": 210000,
          "duration_diff_ms": 0,
          "musicbrainz_recording_id": null
        }
      ]
    }
  ],
  "errors": []
}
```

## Offline Fixtures (`BUTYRKA_WORKER_FIXTURES`)

Set `BUTYRKA_WORKER_FIXTURES` to a JSON file path to deterministically test
multi-edition releases, missing/extra tracks, and strong matches offline.

Two top-level layouts are supported:

- `{"releases": [...]}`: release catalog matched by album, artist, MusicBrainz
  album ID, `match_filenames`, or explicit per-release `match` filters.
- `{"rules": [{"match": {...}, "recommendation": "...", "candidates": [...]}]}`:
  ordered match rules returning pre-configured candidate lists.

## Tests

```bash
python3 -m unittest discover -s workers/metadata -v
```
