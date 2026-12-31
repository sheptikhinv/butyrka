"""Comprehensive unit and subprocess tests for butyrka_metadata_worker."""

from __future__ import annotations

import hashlib
import json
import os
import stat
import subprocess
import sys
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

WORKER_DIR = Path(__file__).resolve().parent
WORKER_SCRIPT = WORKER_DIR / "butyrka_metadata_worker.py"

if str(WORKER_DIR) not in sys.path:
    sys.path.insert(0, str(WORKER_DIR))

import butyrka_metadata_worker as worker  # noqa: E402


def _make_file(
    item_id: str,
    path: str = "/music/Artist/2020 - Album/01 - Track.flac",
    relative_path: str = "Artist/2020 - Album/01 - Track.flac",
    duration_ms: int = 210000,
    content_hash: str = "deadbeef",
    **tags: object,
) -> dict[str, object]:
    base_tags: dict[str, object] = {
        "title": "Opening",
        "artist": "Kuroi Sora",
        "album_artist": "Kuroi Sora",
        "album": "Midnight Echoes",
        "track_number": 1,
        "disc_number": 1,
        "year": 2020,
        "genre": "Ambient",
        "musicbrainz_recording_id": None,
        "musicbrainz_album_id": None,
        "musicbrainz_artist_id": None,
    }
    base_tags.update(tags)
    return {
        "item_id": item_id,
        "path": path,
        "relative_path": relative_path,
        "content_hash": content_hash,
        "duration_ms": duration_ms,
        "tags": base_tags,
    }


def _run_worker_subprocess(
    lines: list[str],
    env_overrides: dict[str, str] | None = None,
) -> tuple[int, list[dict[str, object]], str]:
    env = os.environ.copy()
    env.pop("BUTYRKA_WORKER_FIXTURES", None)
    if env_overrides:
        env.update(env_overrides)

    proc = subprocess.run(
        [sys.executable, str(WORKER_SCRIPT)],
        input="\n".join(lines) + "\n",
        text=True,
        capture_output=True,
        env=env,
        timeout=15,
        check=False,
    )
    responses = [
        json.loads(line)
        for line in proc.stdout.splitlines()
        if line.strip()
    ]
    return proc.returncode, responses, proc.stderr


class TestTaggedAlbumStrongMatch(unittest.TestCase):
    def test_clean_album_produces_single_strong_candidate(self) -> None:
        req = {
            "job_id": "job-strong-1",
            "files": [
                _make_file(
                    "item-1",
                    relative_path="Kuroi Sora/2020 - Midnight Echoes/01 - Opening.flac",
                    title="Opening",
                    track_number=1,
                    duration_ms=210000,
                    musicbrainz_album_id="mb-album-1",
                    musicbrainz_recording_id="mb-rec-1",
                ),
                _make_file(
                    "item-2",
                    relative_path="Kuroi Sora/2020 - Midnight Echoes/02 - Drift.flac",
                    title="Drift",
                    track_number=2,
                    duration_ms=245000,
                    musicbrainz_album_id="mb-album-1",
                    musicbrainz_recording_id="mb-rec-2",
                ),
            ],
            "options": {"use_beets": False, "use_chroma": False},
        }

        rc, responses, stderr = _run_worker_subprocess([json.dumps(req)])
        self.assertEqual(rc, 0, msg=f"stderr: {stderr}")
        self.assertEqual(len(responses), 1)
        resp = responses[0]

        self.assertEqual(resp["job_id"], "job-strong-1")
        self.assertEqual(resp["provider"], "local_matcher")
        self.assertEqual(resp["recommendation"], "strong")
        self.assertEqual(resp["errors"], [])

        candidates = resp["candidates"]
        self.assertEqual(len(candidates), 1)
        cand = candidates[0]
        self.assertEqual(cand["source"], "local_matcher")
        self.assertEqual(cand["recommendation"], "strong")
        self.assertGreaterEqual(cand["distance"], 0.04)
        self.assertLessEqual(cand["distance"], 0.09)
        self.assertEqual(cand["release_title"], "Midnight Echoes")
        self.assertEqual(cand["album_artist"], "Kuroi Sora")
        self.assertEqual(cand["year"], 2020)
        self.assertEqual(cand["musicbrainz_release_id"], "mb-album-1")
        self.assertEqual(cand["missing_tracks_count"], 0)
        self.assertEqual(cand["extra_tracks_count"], 0)

        mappings = cand["track_mappings"]
        self.assertEqual(len(mappings), 2)
        self.assertEqual(mappings[0]["item_id"], "item-1")
        self.assertEqual(mappings[0]["track_number"], 1)
        self.assertEqual(mappings[0]["duration_diff_ms"], 0)
        self.assertEqual(mappings[0]["musicbrainz_recording_id"], "mb-rec-1")
        self.assertEqual(mappings[1]["item_id"], "item-2")
        self.assertEqual(mappings[1]["track_number"], 2)


class TestAmbiguousAndMissingTags(unittest.TestCase):
    def test_unknown_artist_and_album_returns_ranked_candidates(self) -> None:
        req = {
            "job_id": "job-unknown-1",
            "files": [
                _make_file(
                    "item-1",
                    path="/inbox/Boards/01 - Track01.flac",
                    relative_path="Boards/01 - Track01.flac",
                    title="Track 01",
                    artist="Unknown Artist",
                    album_artist="Unknown Artist",
                    album="Unknown Album",
                    track_number=None,
                    year=None,
                ),
                _make_file(
                    "item-2",
                    path="/inbox/Boards/02 - Track02.flac",
                    relative_path="Boards/02 - Track02.flac",
                    title="",
                    artist="",
                    album_artist="",
                    album="",
                    track_number=None,
                    year=None,
                ),
            ],
            "options": {"use_beets": False, "use_chroma": False},
        }

        resp = worker.process_request(req)
        self.assertEqual(resp["provider"], "local_matcher")
        self.assertIn(resp["recommendation"], ("medium", "low"))
        self.assertEqual(len(resp["candidates"]), 2)

        c1, c2 = resp["candidates"]
        self.assertLess(c1["distance"], c2["distance"])
        self.assertGreaterEqual(c1["distance"], 0.14)
        self.assertLessEqual(c2["distance"], 0.32)
        self.assertIn(c1["recommendation"], ("medium", "low"))
        self.assertIn(c2["recommendation"], ("medium", "low"))
        self.assertEqual(len(c1["track_mappings"]), 2)
        self.assertEqual(len(c2["track_mappings"]), 2)

    def test_remaster_edition_keyword_triggers_manual_review(self) -> None:
        req = {
            "job_id": "job-remaster-1",
            "files": [
                _make_file(
                    "item-1",
                    relative_path="Kuroi Sora/Midnight Echoes (Deluxe Remaster)/01 - Opening.flac",
                    album="Midnight Echoes (Deluxe Remaster)",
                    title="Opening",
                    track_number=1,
                    year=2022,
                ),
                _make_file(
                    "item-2",
                    relative_path="Kuroi Sora/Midnight Echoes (Deluxe Remaster)/02 - Drift.flac",
                    album="Midnight Echoes (Deluxe Remaster)",
                    title="Drift",
                    track_number=2,
                    year=2022,
                ),
            ],
            "options": {"use_beets": False, "use_chroma": False},
        }

        resp = worker.process_request(req)
        self.assertEqual(resp["recommendation"], "medium")
        self.assertEqual(len(resp["candidates"]), 2)
        c1, c2 = resp["candidates"]
        self.assertLess(c1["distance"], c2["distance"])
        self.assertEqual(c1["edition"], "Original Release")
        self.assertIn("Remaster", c2["edition"])
        self.assertNotEqual(c1["release_title"], c2["release_title"])

    def test_conflicting_albums_and_missing_year_triggers_review(self) -> None:
        req = {
            "job_id": "job-conflict-1",
            "files": [
                _make_file("item-1", album="Album A", track_number=1, year=None),
                _make_file("item-2", album="Album B", track_number=2, year=None),
            ],
            "options": {"use_beets": False, "use_chroma": False},
        }

        resp = worker.process_request(req)
        self.assertIn(resp["recommendation"], ("medium", "low"))
        self.assertEqual(len(resp["candidates"]), 2)
        c1, c2 = resp["candidates"]
        self.assertNotEqual(c1["release_title"], c2["release_title"])
        self.assertLess(c1["distance"], c2["distance"])


class TestFixtureMultiEditionMatching(unittest.TestCase):
    def test_multi_edition_catalog_with_missing_and_extra_tracks(self) -> None:
        catalog = {
            "releases": [
                {
                    "release_title": "Midnight Echoes",
                    "album_artist": "Kuroi Sora",
                    "year": 2020,
                    "country": "JP",
                    "edition": "Original JP Press",
                    "medium": "CD",
                    "musicbrainz_release_id": "mbid-jp-2020",
                    "tracks": [
                        {
                            "disc_number": 1,
                            "track_number": 1,
                            "title": "Opening",
                            "artist": "Kuroi Sora",
                            "duration_ms": 210000,
                            "musicbrainz_recording_id": "rec-jp-1",
                        },
                        {
                            "disc_number": 1,
                            "track_number": 2,
                            "title": "Drift",
                            "artist": "Kuroi Sora",
                            "duration_ms": 240000,
                            "musicbrainz_recording_id": "rec-jp-2",
                        },
                    ],
                },
                {
                    "release_title": "Midnight Echoes (Deluxe Edition)",
                    "album_artist": "Kuroi Sora",
                    "year": 2022,
                    "country": "US",
                    "edition": "Deluxe Remaster",
                    "medium": "Digital Media",
                    "musicbrainz_release_id": "mbid-us-2022",
                    "tracks": [
                        {
                            "disc_number": 1,
                            "track_number": 1,
                            "title": "Opening",
                            "artist": "Kuroi Sora",
                            "duration_ms": 210500,
                            "musicbrainz_recording_id": "rec-us-1",
                        },
                        {
                            "disc_number": 1,
                            "track_number": 2,
                            "title": "Drift",
                            "artist": "Kuroi Sora",
                            "duration_ms": 241000,
                            "musicbrainz_recording_id": "rec-us-2",
                        },
                        {
                            "disc_number": 1,
                            "track_number": 3,
                            "title": "Bonus Demo",
                            "artist": "Kuroi Sora",
                            "duration_ms": 195000,
                            "musicbrainz_recording_id": "rec-us-3",
                        },
                    ],
                },
            ]
        }

        with tempfile.TemporaryDirectory() as tmp:
            fixture_file = Path(tmp) / "fixtures.json"
            fixture_file.write_text(json.dumps(catalog), encoding="utf-8")

            # 2-track album matches both editions (JP exact, US missing 1 bonus track)
            req = {
                "job_id": "job-fixture-multi",
                "files": [
                    _make_file("item-1", title="Opening", track_number=1, duration_ms=210000),
                    _make_file("item-2", title="Drift", track_number=2, duration_ms=240000),
                ],
                "options": {"use_beets": True, "use_chroma": False},
            }

            rc, responses, stderr = _run_worker_subprocess(
                [json.dumps(req)],
                env_overrides={"BUTYRKA_WORKER_FIXTURES": str(fixture_file)},
            )
            self.assertEqual(rc, 0, msg=stderr)
            resp = responses[0]
            self.assertEqual(resp["provider"], "fixture")
            self.assertEqual(len(resp["candidates"]), 2)

            jp_cand, us_cand = resp["candidates"]
            self.assertEqual(jp_cand["source"], "fixture")
            self.assertEqual(jp_cand["country"], "JP")
            self.assertEqual(jp_cand["edition"], "Original JP Press")
            self.assertEqual(jp_cand["missing_tracks_count"], 0)
            self.assertEqual(jp_cand["extra_tracks_count"], 0)
            self.assertEqual(jp_cand["musicbrainz_release_id"], "mbid-jp-2020")

            self.assertEqual(us_cand["country"], "US")
            self.assertEqual(us_cand["missing_tracks_count"], 1)
            self.assertEqual(us_cand["extra_tracks_count"], 0)
            self.assertEqual(us_cand["track_mappings"][0]["duration_diff_ms"], -500)
            self.assertLess(jp_cand["distance"], us_cand["distance"])

            # 3-track upload against 2-track JP edition reports 1 extra track
            req_extra = {
                "job_id": "job-fixture-extra",
                "files": [
                    _make_file("item-1", title="Opening", track_number=1, duration_ms=210000),
                    _make_file("item-2", title="Drift", track_number=2, duration_ms=240000),
                    _make_file("item-3", title="Bonus Demo", track_number=3, duration_ms=195000),
                ],
                "options": {"use_beets": True, "use_chroma": False},
            }
            rc2, responses2, stderr2 = _run_worker_subprocess(
                [json.dumps(req_extra)],
                env_overrides={"BUTYRKA_WORKER_FIXTURES": str(fixture_file)},
            )
            self.assertEqual(rc2, 0, msg=stderr2)
            by_mbid = {
                c["musicbrainz_release_id"]: c for c in responses2[0]["candidates"]
            }
            self.assertEqual(by_mbid["mbid-jp-2020"]["extra_tracks_count"], 1)
            self.assertEqual(by_mbid["mbid-us-2022"]["missing_tracks_count"], 0)
            self.assertEqual(by_mbid["mbid-us-2022"]["extra_tracks_count"], 0)

    def test_invalid_fixture_file_records_error_and_falls_back(self) -> None:
        req = {
            "job_id": "job-bad-fixture",
            "files": [_make_file("item-1", track_number=1)],
            "options": {"use_beets": False, "use_chroma": False},
        }
        rc, responses, _ = _run_worker_subprocess(
            [json.dumps(req)],
            env_overrides={"BUTYRKA_WORKER_FIXTURES": "/nonexistent/fixtures.json"},
        )
        self.assertEqual(rc, 0)
        resp = responses[0]
        self.assertEqual(resp["provider"], "local_matcher")
        self.assertEqual(resp["recommendation"], "strong")
        self.assertEqual(len(resp["errors"]), 1)
        self.assertIn("failed to load fixture file", resp["errors"][0])


class TestReadOnlyGuarantee(unittest.TestCase):
    def test_input_files_sha256_and_mtime_unchanged(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            f1 = tmp_path / "01 - Opening.flac"
            f2 = tmp_path / "02 - Drift.flac"
            f1.write_bytes(b"fLaC\x00\x00\x00\x22dummy-audio-bytes-1" * 100)
            f2.write_bytes(b"fLaC\x00\x00\x00\x22dummy-audio-bytes-2" * 100)
            # Mark second file strictly read-only at filesystem level
            os.chmod(f2, stat.S_IRUSR | stat.S_IRGRP | stat.S_IROTH)

            try:
                before = {}
                for fp in (f1, f2):
                    st = fp.stat()
                    before[fp] = (
                        hashlib.sha256(fp.read_bytes()).hexdigest(),
                        st.st_mtime_ns,
                        st.st_size,
                    )

                req = {
                    "job_id": "job-readonly-check",
                    "files": [
                        _make_file("item-1", path=str(f1), relative_path=f1.name, track_number=1),
                        _make_file("item-2", path=str(f2), relative_path=f2.name, track_number=2),
                    ],
                    "options": {"use_beets": True, "use_chroma": True},
                }

                rc, responses, stderr = _run_worker_subprocess([json.dumps(req)])
                self.assertEqual(rc, 0, msg=stderr)
                self.assertEqual(len(responses), 1)

                for fp in (f1, f2):
                    self.assertTrue(fp.exists(), f"{fp} must not be deleted or moved")
                    st = fp.stat()
                    after = (
                        hashlib.sha256(fp.read_bytes()).hexdigest(),
                        st.st_mtime_ns,
                        st.st_size,
                    )
                    self.assertEqual(before[fp], after, f"{fp} was modified")
            finally:
                os.chmod(f2, stat.S_IRUSR | stat.S_IWUSR)


class TestMalformedJsonHandling(unittest.TestCase):
    def test_malformed_lines_do_not_crash_worker_loop(self) -> None:
        valid_req_1 = json.dumps(
            {
                "job_id": "job-before",
                "files": [_make_file("item-1", track_number=1)],
                "options": {"use_beets": False},
            }
        )
        valid_req_2 = json.dumps(
            {
                "job_id": "job-after",
                "files": [_make_file("item-2", track_number=1, album="Second Album")],
                "options": {"use_beets": False},
            }
        )

        lines = [
            valid_req_1,
            "{not valid json",
            "[1, 2, 3]",
            "   ",
            valid_req_2,
        ]
        rc, responses, stderr = _run_worker_subprocess(lines)
        self.assertEqual(rc, 0, msg=stderr)
        self.assertEqual(len(responses), 4)

        self.assertEqual(responses[0]["job_id"], "job-before")
        self.assertEqual(responses[0]["recommendation"], "strong")

        self.assertEqual(responses[1]["recommendation"], "none")
        self.assertEqual(responses[1]["candidates"], [])
        self.assertTrue(responses[1]["errors"])
        self.assertIn("invalid JSON", responses[1]["errors"][0])

        self.assertEqual(responses[2]["recommendation"], "none")
        self.assertTrue(responses[2]["errors"])
        self.assertIn("expected a JSON object", responses[2]["errors"][0])

        self.assertEqual(responses[3]["job_id"], "job-after")
        self.assertEqual(responses[3]["recommendation"], "strong")


class TestBeetsIntegrationAdapter(unittest.TestCase):
    def test_beets_read_only_config_and_candidate_extraction(self) -> None:
        """Verify beets adapter enforces read-only settings and extracts matches."""
        fake_config_store: dict[str, object] = {"import": {}, "plugins": []}

        class FakeConfig(dict):
            def clear(self) -> None:
                self["import"] = {}
                self["plugins"] = []

            def read(self, user: bool = False, defaults: bool = True) -> None:
                self["import"] = {}
                self["plugins"] = []

        fake_config = FakeConfig(fake_config_store)
        loaded_plugins: list[str] = []

        fake_beets = types.ModuleType("beets")
        fake_beets.config = fake_config  # type: ignore[attr-defined]

        fake_plugins = types.ModuleType("beets.plugins")

        def load_plugins(names: list[str]) -> None:
            loaded_plugins.extend(names)

        fake_plugins.load_plugins = load_plugins  # type: ignore[attr-defined]
        fake_plugins.find_plugins = lambda: []  # type: ignore[attr-defined]

        fake_library = types.ModuleType("beets.library")

        class FakeLibrary:
            def __init__(self, path: str, directory: str) -> None:
                self.path = path
                self.directory = directory

        class FakeItem:
            def __init__(self, **kwargs: object) -> None:
                for k, v in kwargs.items():
                    setattr(self, k, v)

        fake_library.Library = FakeLibrary  # type: ignore[attr-defined]
        fake_library.Item = FakeItem  # type: ignore[attr-defined]

        fake_importer = types.ModuleType("beets.importer")

        class FakeAction:
            SKIP = "SKIP"

        class FakeImportSession:
            def __init__(self, lib: object, loghandler: object, paths: object, query: object) -> None:
                self.lib = lib
                self.paths = paths

            def run(self) -> None:
                pass

        fake_importer.action = FakeAction  # type: ignore[attr-defined]
        fake_importer.ImportSession = FakeImportSession  # type: ignore[attr-defined]

        fake_autotag = types.ModuleType("beets.autotag")
        fake_match_mod = types.ModuleType("beets.autotag.match")

        class FakeDistance:
            def __init__(self, d: float) -> None:
                self.distance = d

        class FakeRec:
            name = "strong"

        def fake_tag_album(items: list[FakeItem]) -> object:
            # Verify stdout redirection does not break JSONL
            print("beets noisy log line")
            tr1 = types.SimpleNamespace(
                title="Opening",
                artist="Kuroi Sora",
                medium=1,
                medium_index=1,
                index=1,
                length=210.0,
                track_id="mb-rec-1",
            )
            tr2 = types.SimpleNamespace(
                title="Drift",
                artist="Kuroi Sora",
                medium=1,
                medium_index=2,
                index=2,
                length=240.0,
                track_id="mb-rec-2",
            )
            album_info = types.SimpleNamespace(
                album="Midnight Echoes",
                artist="Kuroi Sora",
                year=2020,
                country="JP",
                albumdisambig="First Press",
                media="CD",
                album_id="mb-rel-1",
            )
            album_match = types.SimpleNamespace(
                distance=FakeDistance(0.06),
                info=album_info,
                mapping={items[0]: tr1, items[1]: tr2},
                extra_items=[],
                extra_tracks=[],
            )
            return types.SimpleNamespace(
                candidates=[album_match],
                recommendation=FakeRec(),
            )

        fake_match_mod.tag_album = fake_tag_album  # type: ignore[attr-defined]
        fake_autotag.match = fake_match_mod  # type: ignore[attr-defined]

        fake_beets.plugins = fake_plugins  # type: ignore[attr-defined]
        fake_beets.library = fake_library  # type: ignore[attr-defined]
        fake_beets.importer = fake_importer  # type: ignore[attr-defined]
        fake_beets.autotag = fake_autotag  # type: ignore[attr-defined]

        modules = {
            "beets": fake_beets,
            "beets.plugins": fake_plugins,
            "beets.library": fake_library,
            "beets.importer": fake_importer,
            "beets.autotag": fake_autotag,
            "beets.autotag.match": fake_match_mod,
        }

        req = {
            "job_id": "job-beets-mock",
            "files": [
                _make_file("item-1", path="/nonexistent/01.flac", track_number=1, duration_ms=210000),
                _make_file("item-2", path="/nonexistent/02.flac", track_number=2, duration_ms=240500),
            ],
            "options": {"use_beets": True, "use_chroma": True},
        }

        with mock.patch.dict(sys.modules, modules):
            resp = worker.process_request(req)

        self.assertEqual(resp["provider"], "beets")
        self.assertEqual(resp["recommendation"], "strong")
        self.assertEqual(resp["errors"], [])
        self.assertEqual(loaded_plugins, ["chroma"])

        imp_cfg = fake_config["import"]
        self.assertFalse(imp_cfg["write"])
        self.assertFalse(imp_cfg["copy"])
        self.assertFalse(imp_cfg["move"])
        self.assertFalse(imp_cfg["delete"])

        cand = resp["candidates"][0]
        self.assertEqual(cand["source"], "beets")
        self.assertEqual(cand["distance"], 0.06)
        self.assertEqual(cand["country"], "JP")
        self.assertEqual(cand["edition"], "First Press")
        self.assertEqual(cand["musicbrainz_release_id"], "mb-rel-1")
        self.assertEqual(len(cand["track_mappings"]), 2)
        self.assertEqual(cand["track_mappings"][1]["duration_diff_ms"], 500)

    def test_beets_provider_error_falls_back_cleanly(self) -> None:
        fake_beets = types.ModuleType("beets")
        fake_beets.config = {"import": {}, "plugins": []}  # type: ignore[attr-defined]
        fake_plugins = types.ModuleType("beets.plugins")
        fake_library = types.ModuleType("beets.library")
        fake_importer = types.ModuleType("beets.importer")
        fake_autotag = types.ModuleType("beets.autotag")
        fake_match_mod = types.ModuleType("beets.autotag.match")

        def exploding_lib(*args: object, **kwargs: object) -> object:
            raise RuntimeError("MusicBrainz API unreachable")

        fake_library.Library = exploding_lib  # type: ignore[attr-defined]
        fake_beets.plugins = fake_plugins  # type: ignore[attr-defined]
        fake_beets.library = fake_library  # type: ignore[attr-defined]
        fake_beets.importer = fake_importer  # type: ignore[attr-defined]
        fake_beets.autotag = fake_autotag  # type: ignore[attr-defined]
        fake_autotag.match = fake_match_mod  # type: ignore[attr-defined]

        modules = {
            "beets": fake_beets,
            "beets.plugins": fake_plugins,
            "beets.library": fake_library,
            "beets.importer": fake_importer,
            "beets.autotag": fake_autotag,
            "beets.autotag.match": fake_match_mod,
        }

        req = {
            "job_id": "job-beets-err",
            "files": [_make_file("item-1", track_number=1)],
            "options": {"use_beets": True, "use_chroma": False},
        }

        with mock.patch.dict(sys.modules, modules):
            resp = worker.process_request(req)

        self.assertEqual(resp["provider"], "local_matcher")
        self.assertEqual(resp["recommendation"], "strong")
        self.assertEqual(len(resp["errors"]), 1)
        self.assertIn("MusicBrainz API unreachable", resp["errors"][0])

    def test_beets_import_session_skips_application(self) -> None:
        """Verify ReadOnlyImportSession captures candidates and returns SKIP."""
        fake_beets = types.ModuleType("beets")
        fake_beets.config = {"import": {}, "plugins": []}  # type: ignore[attr-defined]
        fake_plugins = types.ModuleType("beets.plugins")
        fake_library = types.ModuleType("beets.library")
        fake_importer = types.ModuleType("beets.importer")
        fake_autotag = types.ModuleType("beets.autotag")
        fake_match_mod = types.ModuleType("beets.autotag.match")

        chosen_actions: list[object] = []

        class FakeLibrary:
            def __init__(self, path: str, directory: str) -> None:
                self.path = path

        class FakeAction:
            SKIP = "SKIP_ACTION"

        class FakeSessionItem:
            def __init__(self, path: bytes) -> None:
                self.path = path

        with tempfile.TemporaryDirectory() as tmp:
            audio_file = Path(tmp) / "01 - Opening.flac"
            audio_file.write_bytes(b"fLaC-readonly-test")

            item_obj = FakeSessionItem(path=str(audio_file).encode("utf-8"))
            tr_info = types.SimpleNamespace(
                title="Opening",
                artist="Kuroi Sora",
                medium=1,
                medium_index=1,
                index=1,
                length=210.0,
                track_id="rec-session-1",
            )
            alb_info = types.SimpleNamespace(
                album="Midnight Echoes",
                artist="Kuroi Sora",
                year=2020,
                country="JP",
                albumdisambig="Original",
                media="CD",
                album_id="rel-session-1",
            )
            alb_match = types.SimpleNamespace(
                distance=types.SimpleNamespace(distance=0.05),
                info=alb_info,
                mapping={item_obj: tr_info},
                extra_items=[],
                extra_tracks=[],
            )

            class FakeImportSession:
                def __init__(self, lib: object, loghandler: object, paths: object, query: object) -> None:
                    self.paths = paths

                def run(self) -> None:
                    task = types.SimpleNamespace(
                        candidates=[alb_match],
                        rec=types.SimpleNamespace(name="strong"),
                    )
                    chosen_actions.append(self.choose_match(task))  # type: ignore[attr-defined]

            fake_library.Library = FakeLibrary  # type: ignore[attr-defined]
            fake_importer.action = FakeAction  # type: ignore[attr-defined]
            fake_importer.ImportSession = FakeImportSession  # type: ignore[attr-defined]
            fake_beets.plugins = fake_plugins  # type: ignore[attr-defined]
            fake_beets.library = fake_library  # type: ignore[attr-defined]
            fake_beets.importer = fake_importer  # type: ignore[attr-defined]
            fake_beets.autotag = fake_autotag  # type: ignore[attr-defined]
            fake_autotag.match = fake_match_mod  # type: ignore[attr-defined]

            modules = {
                "beets": fake_beets,
                "beets.plugins": fake_plugins,
                "beets.library": fake_library,
                "beets.importer": fake_importer,
                "beets.autotag": fake_autotag,
                "beets.autotag.match": fake_match_mod,
            }

            req = {
                "job_id": "job-beets-session",
                "files": [
                    _make_file("item-1", path=str(audio_file), relative_path=audio_file.name, track_number=1),
                ],
                "options": {"use_beets": True, "use_chroma": False},
            }

            with mock.patch.dict(sys.modules, modules):
                resp = worker.process_request(req)

            self.assertEqual(chosen_actions, ["SKIP_ACTION"])
            self.assertEqual(resp["provider"], "beets")
            self.assertEqual(resp["recommendation"], "strong")
            self.assertEqual(resp["candidates"][0]["musicbrainz_release_id"], "rel-session-1")
            self.assertEqual(resp["candidates"][0]["track_mappings"][0]["item_id"], "item-1")


class TestDirectExecutableInvocation(unittest.TestCase):
    def test_shebang_executable_invocation(self) -> None:
        req = {
            "job_id": "job-shebang",
            "files": [_make_file("item-1", track_number=1)],
            "options": {"use_beets": False},
        }
        proc = subprocess.run(
            [str(WORKER_SCRIPT)],
            input=json.dumps(req) + "\n",
            text=True,
            capture_output=True,
            timeout=15,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        resp = json.loads(proc.stdout.strip())
        self.assertEqual(resp["job_id"], "job-shebang")
        self.assertEqual(resp["recommendation"], "strong")


if __name__ == "__main__":
    unittest.main()
