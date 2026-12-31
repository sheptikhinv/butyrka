#!/usr/bin/env python3
"""Optional read-only JSON Lines metadata matching worker for Butyrka.

Reads one JSON request object per line from stdin, writes one JSON response
object per line to stdout, and flushes immediately.

Strictly read-only with respect to all audio files: never writes, renames,
moves, or deletes input files.
"""

from __future__ import annotations

import contextlib
import json
import os
import re
import sys
import tempfile
from difflib import SequenceMatcher
from pathlib import PurePath
from typing import Any

UNKNOWN_VALUES = frozenset(
    {
        "",
        "unknown",
        "unknown artist",
        "unknown album",
        "unknown title",
        "untitled",
        "none",
        "n/a",
        "na",
        "null",
        "track",
        "audio",
    }
)

EDITION_KEYWORDS = (
    "remaster",
    "remastered",
    "deluxe",
    "edition",
    "reissue",
    "anniversary",
    "expanded",
    "bonus",
    "special",
    "limited",
    "collector",
    "vinyl",
    "sacd",
    "japan",
    "jp press",
    "promo",
)

GENERIC_TITLE_RE = re.compile(
    r"^(?:track|audio|song|untitled|file)[\s._-]*\d*$",
    re.IGNORECASE,
)
TRACK_PREFIX_RE = re.compile(r"^(?:(\d{1,2})[-.])?(\d{1,3})\s*[-._\s]+\s*(.+)$")
YEAR_PREFIX_RE = re.compile(r"^[\[(]?((?:19|20)\d{2})[\])]?\s*[-._\s]+\s*(.+)$")
YEAR_SUFFIX_RE = re.compile(r"^(.+?)\s*[\[(]((?:19|20)\d{2})[\])]$")
EDITION_PAREN_RE = re.compile(
    r"\s*[\(\[]([^\)\]]*(?:"
    + "|".join(re.escape(k) for k in EDITION_KEYWORDS)
    + r")[^\)\]]*)[\)\]]",
    re.IGNORECASE,
)
DISC_DIR_RE = re.compile(r"^(?:disc|disk|cd)\s*0*(\d+)$", re.IGNORECASE)


def _clean_str(value: Any) -> str:
    if value is None:
        return ""
    if isinstance(value, str):
        return value.strip()
    return str(value).strip()


def _as_int(value: Any) -> int | None:
    if value is None or isinstance(value, bool):
        return None
    if isinstance(value, int):
        return value
    if isinstance(value, float):
        return int(round(value))
    if isinstance(value, str):
        s = value.strip()
        if not s:
            return None
        # Handle "1/12" style track/disc tags
        if "/" in s:
            s = s.split("/", 1)[0].strip()
        try:
            return int(s)
        except ValueError:
            return None
    return None


def _norm(value: str) -> str:
    s = re.sub(r"[^a-z0-9]+", " ", value.lower()).strip()
    return s


def _is_unknown(value: str) -> bool:
    return _norm(value) in UNKNOWN_VALUES


def _similarity(a: str, b: str) -> float:
    na, nb = _norm(a), _norm(b)
    if not na or not nb:
        return 0.0
    if na == nb:
        return 1.0
    return SequenceMatcher(None, na, nb).ratio()


def _distance_to_recommendation(
    distance: float,
    missing_tracks: int = 0,
    extra_tracks: int = 0,
) -> str:
    if distance <= 0.10 and missing_tracks == 0 and extra_tracks == 0:
        return "strong"
    if distance <= 0.25:
        return "medium"
    if distance <= 0.55:
        return "low"
    return "none"


def _overall_recommendation(candidates: list[dict[str, Any]]) -> str:
    if not candidates:
        return "none"
    top = candidates[0]
    rec = str(top.get("recommendation", "none"))
    if rec == "strong" and len(candidates) >= 2:
        second = candidates[1]
        gap = float(second.get("distance", 1.0)) - float(top.get("distance", 0.0))
        # Downgrade to medium when multiple close editions compete
        if gap < 0.08 or second.get("recommendation") == "strong":
            return "medium"
    return rec


def _parse_file_hints(file_entry: dict[str, Any]) -> dict[str, Any]:
    """Infer title/track/disc/album/artist/year hints from path strings only."""
    rel = _clean_str(file_entry.get("relative_path"))
    raw_path = _clean_str(file_entry.get("path"))
    p = PurePath(rel or raw_path or "unknown")
    stem = p.stem.replace("_", " ").strip()

    disc_hint: int | None = None
    track_hint: int | None = None
    title_hint = stem

    m = TRACK_PREFIX_RE.match(stem)
    if m:
        if m.group(1):
            disc_hint = _as_int(m.group(1))
        track_hint = _as_int(m.group(2))
        title_hint = m.group(3).strip()

    # Handle "Artist - Title" in filename if present
    artist_from_file = ""
    if " - " in title_hint:
        left, right = title_hint.split(" - ", 1)
        if left.strip() and right.strip():
            artist_from_file = left.strip()
            title_hint = right.strip()

    parts = [part for part in p.parts[:-1] if part not in ("", "/", ".", "..")]
    album_hint = ""
    artist_hint = artist_from_file
    year_hint: int | None = None

    if parts:
        # Check if immediate parent is "Disc 1" / "CD2"
        last_dir = parts[-1]
        dm = DISC_DIR_RE.match(last_dir)
        if dm:
            if disc_hint is None:
                disc_hint = _as_int(dm.group(1))
            parts = parts[:-1]

    if parts:
        album_dir = parts[-1].replace("_", " ").strip()
        ym = YEAR_PREFIX_RE.match(album_dir)
        if ym:
            year_hint = _as_int(ym.group(1))
            album_hint = ym.group(2).strip()
        else:
            ym2 = YEAR_SUFFIX_RE.match(album_dir)
            if ym2:
                album_hint = ym2.group(1).strip()
                year_hint = _as_int(ym2.group(2))
            else:
                album_hint = album_dir

        if len(parts) >= 2 and not artist_hint:
            cand_artist = parts[-2].replace("_", " ").strip()
            # Avoid taking generic filesystem roots as artist names
            if cand_artist.lower() not in (
                "tmp",
                "var",
                "home",
                "users",
                "inbox",
                "music",
                "library",
                "uploads",
                "media",
            ):
                artist_hint = cand_artist

    return {
        "disc_number": disc_hint,
        "track_number": track_hint,
        "title": title_hint,
        "album": album_hint,
        "artist": artist_hint,
        "year": year_hint,
        "filename": p.name,
        "full_text": f"{rel} {raw_path}",
    }


def _extract_file_info(file_entry: dict[str, Any], index: int) -> dict[str, Any]:
    tags = file_entry.get("tags")
    if not isinstance(tags, dict):
        tags = {}
    hints = _parse_file_hints(file_entry)

    title = _clean_str(tags.get("title"))
    artist = _clean_str(tags.get("artist"))
    album_artist = _clean_str(tags.get("album_artist"))
    album = _clean_str(tags.get("album"))
    track_number = _as_int(tags.get("track_number"))
    disc_number = _as_int(tags.get("disc_number"))
    year = _as_int(tags.get("year"))
    genre = _clean_str(tags.get("genre")) or None
    duration_ms = _as_int(file_entry.get("duration_ms"))

    return {
        "index": index,
        "item_id": _clean_str(file_entry.get("item_id")) or f"item-{index + 1}",
        "path": _clean_str(file_entry.get("path")),
        "relative_path": _clean_str(file_entry.get("relative_path")),
        "content_hash": _clean_str(file_entry.get("content_hash")),
        "duration_ms": duration_ms,
        "title": title,
        "artist": artist,
        "album_artist": album_artist,
        "album": album,
        "track_number": track_number,
        "disc_number": disc_number,
        "year": year,
        "genre": genre,
        "musicbrainz_recording_id": _clean_str(tags.get("musicbrainz_recording_id"))
        or None,
        "musicbrainz_album_id": _clean_str(tags.get("musicbrainz_album_id")) or None,
        "musicbrainz_artist_id": _clean_str(tags.get("musicbrainz_artist_id")) or None,
        "hints": hints,
    }


def _find_edition_keywords(*texts: str) -> list[str]:
    joined = " ".join(t.lower() for t in texts if t)
    found: list[str] = []
    for kw in EDITION_KEYWORDS:
        if re.search(rf"(?<![a-z0-9]){re.escape(kw)}(?![a-z0-9])", joined):
            found.append(kw)
    return found


def _strip_edition_suffix(title: str) -> str:
    cleaned = EDITION_PAREN_RE.sub("", title).strip()
    cleaned = re.sub(r"\s*[-–—]\s*(?:remaster(?:ed)?|deluxe|reissue|bonus).*$", "", cleaned, flags=re.IGNORECASE).strip()
    return cleaned or title


# ---------------------------------------------------------------------------
# Fixture catalog matcher (BUTYRKA_WORKER_FIXTURES)
# ---------------------------------------------------------------------------


def _fixture_rule_matches(
    match_spec: dict[str, Any],
    files: list[dict[str, Any]],
) -> bool:
    if not match_spec:
        return True

    if "track_count" in match_spec:
        if len(files) != _as_int(match_spec.get("track_count")):
            return False
    if "min_tracks" in match_spec:
        min_t = _as_int(match_spec.get("min_tracks"))
        if min_t is not None and len(files) < min_t:
            return False
    if "max_tracks" in match_spec:
        max_t = _as_int(match_spec.get("max_tracks"))
        if max_t is not None and len(files) > max_t:
            return False

    if "album" in match_spec and match_spec["album"]:
        target = _norm(_clean_str(match_spec["album"]))
        file_albums = {
            _norm(f["album"] or f["hints"]["album"])
            for f in files
            if f["album"] or f["hints"]["album"]
        }
        if not any(target in fa or fa in target for fa in file_albums if fa):
            return False

    if "artist" in match_spec and match_spec["artist"]:
        target = _norm(_clean_str(match_spec["artist"]))
        file_artists = {
            _norm(f["album_artist"] or f["artist"] or f["hints"]["artist"])
            for f in files
            if f["album_artist"] or f["artist"] or f["hints"]["artist"]
        }
        if not any(target in fa or fa in target for fa in file_artists if fa):
            return False

    if "filename_contains" in match_spec and match_spec["filename_contains"]:
        needle = _clean_str(match_spec["filename_contains"]).lower()
        if not any(
            needle in f["hints"]["filename"].lower()
            or needle in f["relative_path"].lower()
            or needle in f["path"].lower()
            for f in files
        ):
            return False

    if "path_contains" in match_spec and match_spec["path_contains"]:
        needle = _clean_str(match_spec["path_contains"]).lower()
        if not any(
            needle in f["relative_path"].lower() or needle in f["path"].lower()
            for f in files
        ):
            return False

    if "musicbrainz_album_id" in match_spec and match_spec["musicbrainz_album_id"]:
        target = _clean_str(match_spec["musicbrainz_album_id"])
        if not any(f["musicbrainz_album_id"] == target for f in files):
            return False

    if "content_hashes" in match_spec and isinstance(match_spec["content_hashes"], list):
        want = {_clean_str(h) for h in match_spec["content_hashes"] if h}
        got = {f["content_hash"] for f in files if f["content_hash"]}
        if want and not want.intersection(got):
            return False

    return True


def _map_files_to_fixture_tracks(
    files: list[dict[str, Any]],
    release: dict[str, Any],
) -> tuple[list[dict[str, Any]], int, int, float]:
    """Map input files onto fixture release tracks and compute mismatch metrics."""
    raw_tracks = release.get("tracks")
    if not isinstance(raw_tracks, list):
        raw_tracks = []

    release_artist = _clean_str(release.get("album_artist")) or "Unknown Artist"

    # If explicit track_mappings were supplied in the fixture, normalize them.
    if isinstance(release.get("track_mappings"), list) and release["track_mappings"]:
        mappings: list[dict[str, Any]] = []
        for idx, tm in enumerate(release["track_mappings"]):
            if not isinstance(tm, dict):
                continue
            item_id = _clean_str(tm.get("item_id"))
            if not item_id and idx < len(files):
                item_id = files[idx]["item_id"]
            file_dur = files[idx]["duration_ms"] if idx < len(files) else None
            track_dur = _as_int(tm.get("duration_ms"))
            diff = _as_int(tm.get("duration_diff_ms"))
            if diff is None and file_dur is not None and track_dur is not None:
                diff = file_dur - track_dur
            mappings.append(
                {
                    "item_id": item_id,
                    "disc_number": _as_int(tm.get("disc_number")),
                    "track_number": _as_int(tm.get("track_number")),
                    "title": _clean_str(tm.get("title")),
                    "artist": _clean_str(tm.get("artist")) or release_artist,
                    "duration_ms": track_dur if track_dur is not None else file_dur,
                    "duration_diff_ms": diff,
                    "musicbrainz_recording_id": _clean_str(
                        tm.get("musicbrainz_recording_id")
                    )
                    or None,
                }
            )
        missing = _as_int(release.get("missing_tracks_count")) or 0
        extra = _as_int(release.get("extra_tracks_count")) or 0
        return mappings, missing, extra, 0.0

    # Otherwise map files onto release["tracks"]
    used_track_indices: set[int] = set()
    mappings = []
    extra_tracks = 0
    track_penalties: list[float] = []

    for f in files:
        best_idx: int | None = None
        best_score = -1.0

        f_mbid = f["musicbrainz_recording_id"]
        f_disc = f["disc_number"] or f["hints"]["disc_number"] or 1
        f_tnum = f["track_number"] or f["hints"]["track_number"]
        f_title = f["title"] or f["hints"]["title"]

        for t_idx, tr in enumerate(raw_tracks):
            if t_idx in used_track_indices or not isinstance(tr, dict):
                continue
            score = 0.0
            tr_mbid = _clean_str(tr.get("musicbrainz_recording_id")) or None
            if f_mbid and tr_mbid and f_mbid == tr_mbid:
                score += 5.0

            tr_title = _clean_str(tr.get("title"))
            title_sim = _similarity(f_title, tr_title)
            score += title_sim * 2.0

            tr_disc = _as_int(tr.get("disc_number")) or 1
            tr_num = _as_int(tr.get("track_number")) or (t_idx + 1)
            if f_tnum is not None and f_tnum == tr_num and f_disc == tr_disc:
                score += 1.5

            tr_dur = _as_int(tr.get("duration_ms"))
            if f["duration_ms"] is not None and tr_dur is not None:
                diff_ms = abs(f["duration_ms"] - tr_dur)
                if diff_ms <= 2000:
                    score += 0.6
                elif diff_ms <= 10000:
                    score += 0.2

            if score > best_score:
                best_score = score
                best_idx = t_idx

        if best_idx is not None:
            used_track_indices.add(best_idx)
            tr = raw_tracks[best_idx]
            tr_dur = _as_int(tr.get("duration_ms"))
            diff_ms = (
                (f["duration_ms"] - tr_dur)
                if (f["duration_ms"] is not None and tr_dur is not None)
                else 0
            )
            tr_title = _clean_str(tr.get("title")) or f_title
            tr_artist = _clean_str(tr.get("artist")) or release_artist

            title_pen = (1.0 - _similarity(f_title, tr_title)) * 0.12 if f_title else 0.04
            dur_pen = min(0.10, abs(diff_ms) / 60000.0) if diff_ms else 0.0
            track_penalties.append(title_pen + dur_pen)

            mappings.append(
                {
                    "item_id": f["item_id"],
                    "disc_number": _as_int(tr.get("disc_number")) or 1,
                    "track_number": _as_int(tr.get("track_number")) or (best_idx + 1),
                    "title": tr_title,
                    "artist": tr_artist,
                    "duration_ms": tr_dur if tr_dur is not None else f["duration_ms"],
                    "duration_diff_ms": diff_ms,
                    "musicbrainz_recording_id": _clean_str(
                        tr.get("musicbrainz_recording_id")
                    )
                    or None,
                }
            )
        else:
            extra_tracks += 1
            mappings.append(
                {
                    "item_id": f["item_id"],
                    "disc_number": f["disc_number"] or 1,
                    "track_number": f["track_number"],
                    "title": f_title or f["hints"]["filename"],
                    "artist": f["artist"] or release_artist,
                    "duration_ms": f["duration_ms"],
                    "duration_diff_ms": None,
                    "musicbrainz_recording_id": f["musicbrainz_recording_id"],
                }
            )

    missing_tracks = max(0, len(raw_tracks) - len(used_track_indices))
    if release.get("missing_tracks_count") is not None:
        missing_tracks = _as_int(release.get("missing_tracks_count")) or 0
    if release.get("extra_tracks_count") is not None:
        extra_tracks = _as_int(release.get("extra_tracks_count")) or 0

    avg_track_pen = (
        sum(track_penalties) / len(track_penalties) if track_penalties else 0.0
    )
    return mappings, missing_tracks, extra_tracks, avg_track_pen


def _build_fixture_candidate(
    release: dict[str, Any],
    files: list[dict[str, Any]],
) -> dict[str, Any]:
    release_title = _clean_str(release.get("release_title") or release.get("album"))
    album_artist = _clean_str(release.get("album_artist") or release.get("artist"))
    mappings, missing, extra, track_pen = _map_files_to_fixture_tracks(files, release)

    if release.get("distance") is not None:
        distance = float(release["distance"])
    else:
        # Compute deterministic distance from album/artist/track/missing/extra
        file_albums = [f["album"] or f["hints"]["album"] for f in files if f["album"] or f["hints"]["album"]]
        file_artists = [
            f["album_artist"] or f["artist"] or f["hints"]["artist"]
            for f in files
            if f["album_artist"] or f["artist"] or f["hints"]["artist"]
        ]
        album_sim = (
            max((_similarity(a, release_title) for a in file_albums), default=0.0)
            if release_title
            else 0.0
        )
        artist_sim = (
            max((_similarity(a, album_artist) for a in file_artists), default=0.0)
            if album_artist
            else 0.0
        )
        distance = 0.04
        distance += (1.0 - album_sim) * 0.14
        distance += (1.0 - artist_sim) * 0.12
        distance += track_pen
        distance += missing * 0.05
        distance += extra * 0.07
        distance = round(min(0.95, max(0.01, distance)), 4)

    rec = _clean_str(release.get("recommendation"))
    if rec not in ("strong", "medium", "low", "none"):
        rec = _distance_to_recommendation(distance, missing, extra)

    return {
        "source": "fixture",
        "distance": round(distance, 4),
        "recommendation": rec,
        "release_title": release_title or "Unknown Album",
        "album_artist": album_artist or "Unknown Artist",
        "year": _as_int(release.get("year")),
        "country": _clean_str(release.get("country")) or None,
        "edition": _clean_str(release.get("edition")) or None,
        "medium": _clean_str(release.get("medium")) or None,
        "musicbrainz_release_id": _clean_str(release.get("musicbrainz_release_id"))
        or None,
        "missing_tracks_count": missing,
        "extra_tracks_count": extra,
        "track_mappings": mappings,
    }


def _match_fixture_catalog(
    files: list[dict[str, Any]],
    fixture_path: str,
    errors: list[str],
) -> tuple[list[dict[str, Any]], str | None] | None:
    """Match against a JSON fixture catalog if BUTYRKA_WORKER_FIXTURES is set."""
    try:
        with open(fixture_path, "r", encoding="utf-8") as fh:
            data = json.load(fh)
    except Exception as exc:
        errors.append(f"failed to load fixture file {fixture_path}: {exc}")
        return None

    if not files:
        return None

    # Format 1: {"rules": [{"match": {...}, "recommendation": ..., "candidates": [...]}]}
    rules = data.get("rules") if isinstance(data, dict) else None
    if isinstance(rules, list):
        for rule in rules:
            if not isinstance(rule, dict):
                continue
            match_spec = rule.get("match")
            if not isinstance(match_spec, dict):
                match_spec = {}
            if _fixture_rule_matches(match_spec, files):
                raw_cands = rule.get("candidates")
                if not isinstance(raw_cands, list):
                    continue
                cands = [
                    _build_fixture_candidate(c, files)
                    for c in raw_cands
                    if isinstance(c, dict)
                ]
                cands.sort(
                    key=lambda c: (
                        c["distance"],
                        c["missing_tracks_count"] + c["extra_tracks_count"],
                        c["release_title"],
                    )
                )
                explicit_rec = _clean_str(rule.get("recommendation"))
                rec = (
                    explicit_rec
                    if explicit_rec in ("strong", "medium", "low", "none")
                    else _overall_recommendation(cands)
                )
                return cands, rec

    # Format 2: {"releases": [...]} or top-level list [...]
    releases: list[Any] | None = None
    if isinstance(data, list):
        releases = data
    elif isinstance(data, dict) and isinstance(data.get("releases"), list):
        releases = data["releases"]

    if not releases:
        return None

    matched_candidates: list[dict[str, Any]] = []
    file_albums = [
        f["album"] or f["hints"]["album"]
        for f in files
        if not _is_unknown(f["album"] or f["hints"]["album"])
    ]
    file_artists = [
        f["album_artist"] or f["artist"] or f["hints"]["artist"]
        for f in files
        if not _is_unknown(f["album_artist"] or f["artist"] or f["hints"]["artist"])
    ]
    file_mb_albums = {f["musicbrainz_album_id"] for f in files if f["musicbrainz_album_id"]}
    file_names_blob = " ".join(
        f"{f['hints']['filename']} {f['relative_path']} {f['path']}".lower()
        for f in files
    )

    for rel in releases:
        if not isinstance(rel, dict):
            continue

        # Explicit match filter if provided on the release entry
        match_spec = rel.get("match")
        if isinstance(match_spec, dict):
            if not _fixture_rule_matches(match_spec, files):
                continue
            matched_candidates.append(_build_fixture_candidate(rel, files))
            continue

        rel_title = _clean_str(rel.get("release_title") or rel.get("album"))
        rel_artist = _clean_str(rel.get("album_artist") or rel.get("artist"))
        rel_mbid = _clean_str(rel.get("musicbrainz_release_id")) or None
        match_filenames = rel.get("match_filenames") or []
        rel_tracks = rel.get("tracks") if isinstance(rel.get("tracks"), list) else []

        hit = False
        if rel_mbid and rel_mbid in file_mb_albums:
            hit = True
        elif isinstance(match_filenames, list) and any(
            _clean_str(pat).lower() in file_names_blob
            for pat in match_filenames
            if _clean_str(pat)
        ):
            hit = True
        else:
            title_sim = max(
                (
                    max(
                        _similarity(a, rel_title),
                        _similarity(_strip_edition_suffix(a), _strip_edition_suffix(rel_title)),
                    )
                    for a in file_albums
                ),
                default=0.0,
            )
            artist_sim = max(
                (_similarity(a, rel_artist) for a in file_artists),
                default=0.0,
            )
            # Also check if normalized album title appears in filenames/paths
            norm_rel = _norm(_strip_edition_suffix(rel_title))
            filename_hit = bool(norm_rel and len(norm_rel) >= 4 and norm_rel in _norm(file_names_blob))

            if title_sim >= 0.65 and (artist_sim >= 0.55 or not file_artists):
                hit = True
            elif filename_hit and (artist_sim >= 0.55 or not file_artists):
                hit = True
            elif rel_tracks and len(rel_tracks) == len(files) and artist_sim >= 0.85:
                # Match by artist + track titles when album tag is missing
                file_titles = [f["title"] or f["hints"]["title"] for f in files]
                track_titles = [_clean_str(t.get("title")) for t in rel_tracks if isinstance(t, dict)]
                title_matches = sum(
                    1
                    for ft in file_titles
                    if any(_similarity(ft, tt) >= 0.7 for tt in track_titles)
                )
                if title_matches >= max(1, len(files) // 2):
                    hit = True

        if hit:
            matched_candidates.append(_build_fixture_candidate(rel, files))

    if not matched_candidates:
        return None

    matched_candidates.sort(
        key=lambda c: (
            c["distance"],
            c["missing_tracks_count"] + c["extra_tracks_count"],
            c["release_title"],
        )
    )
    return matched_candidates, _overall_recommendation(matched_candidates)


# ---------------------------------------------------------------------------
# Optional beets integration (read-only ImportSession + autotag.match)
# ---------------------------------------------------------------------------


def _beets_rec_to_str(rec: Any) -> str:
    if rec is None:
        return "none"
    name = getattr(rec, "name", None)
    if isinstance(name, str) and name.lower() in ("strong", "medium", "low", "none"):
        return name.lower()
    s = str(rec).lower()
    for val in ("strong", "medium", "low", "none"):
        if val in s:
            return val
    return "low"


def _beets_distance_value(dist_obj: Any) -> float:
    if dist_obj is None:
        return 1.0
    if isinstance(dist_obj, (int, float)):
        return float(dist_obj)
    val = getattr(dist_obj, "distance", None)
    if isinstance(val, (int, float)):
        return float(val)
    try:
        return float(dist_obj)
    except (TypeError, ValueError):
        return 1.0


def _convert_beets_album_match(
    match: Any,
    files: list[dict[str, Any]],
    path_to_file: dict[str, dict[str, Any]],
) -> dict[str, Any]:
    info = getattr(match, "info", None)
    mapping = getattr(match, "mapping", {}) or {}
    extra_items = getattr(match, "extra_items", []) or []
    extra_tracks = getattr(match, "extra_tracks", []) or []

    distance = round(_beets_distance_value(getattr(match, "distance", None)), 4)
    missing_tracks_count = len(extra_tracks)
    extra_tracks_count = len(extra_items)
    rec = _distance_to_recommendation(distance, missing_tracks_count, extra_tracks_count)

    release_title = _clean_str(getattr(info, "album", "")) or "Unknown Album"
    album_artist = _clean_str(getattr(info, "artist", "")) or "Unknown Artist"

    track_mappings: list[dict[str, Any]] = []
    mapped_item_ids: set[str] = set()

    for item, track_info in mapping.items():
        file_entry = getattr(item, "_butyrka_file", None)
        if file_entry is None:
            raw_item_path = getattr(item, "path", b"")
            if isinstance(raw_item_path, bytes):
                raw_item_path = raw_item_path.decode("utf-8", errors="replace")
            file_entry = path_to_file.get(str(raw_item_path))
        if file_entry is None:
            continue

        mapped_item_ids.add(file_entry["item_id"])
        length_sec = getattr(track_info, "length", None)
        tr_dur_ms = (
            int(round(float(length_sec) * 1000))
            if isinstance(length_sec, (int, float)) and length_sec > 0
            else file_entry["duration_ms"]
        )
        diff_ms = (
            (file_entry["duration_ms"] - tr_dur_ms)
            if (file_entry["duration_ms"] is not None and tr_dur_ms is not None)
            else None
        )
        disc_num = _as_int(getattr(track_info, "medium", None)) or 1
        track_num = (
            _as_int(getattr(track_info, "medium_index", None))
            or _as_int(getattr(track_info, "index", None))
        )

        track_mappings.append(
            {
                "item_id": file_entry["item_id"],
                "disc_number": disc_num,
                "track_number": track_num,
                "title": _clean_str(getattr(track_info, "title", ""))
                or file_entry["title"],
                "artist": _clean_str(getattr(track_info, "artist", ""))
                or album_artist,
                "duration_ms": tr_dur_ms,
                "duration_diff_ms": diff_ms,
                "musicbrainz_recording_id": _clean_str(
                    getattr(track_info, "track_id", None)
                )
                or None,
            }
        )

    # Include unmapped extra items so every input file has a representation
    for f in files:
        if f["item_id"] not in mapped_item_ids:
            track_mappings.append(
                {
                    "item_id": f["item_id"],
                    "disc_number": f["disc_number"] or 1,
                    "track_number": f["track_number"],
                    "title": f["title"] or f["hints"]["title"],
                    "artist": f["artist"] or album_artist,
                    "duration_ms": f["duration_ms"],
                    "duration_diff_ms": None,
                    "musicbrainz_recording_id": f["musicbrainz_recording_id"],
                }
            )

    return {
        "source": "beets",
        "distance": distance,
        "recommendation": rec,
        "release_title": release_title,
        "album_artist": album_artist,
        "year": _as_int(getattr(info, "year", None)),
        "country": _clean_str(getattr(info, "country", None)) or None,
        "edition": _clean_str(getattr(info, "albumdisambig", None)) or None,
        "medium": _clean_str(getattr(info, "media", None)) or None,
        "musicbrainz_release_id": _clean_str(getattr(info, "album_id", None)) or None,
        "missing_tracks_count": missing_tracks_count,
        "extra_tracks_count": extra_tracks_count,
        "track_mappings": track_mappings,
    }


def _convert_beets_track_match(
    match: Any,
    file_entry: dict[str, Any],
) -> dict[str, Any]:
    info = getattr(match, "info", None)
    distance = round(_beets_distance_value(getattr(match, "distance", None)), 4)
    rec = _distance_to_recommendation(distance, 0, 0)

    length_sec = getattr(info, "length", None)
    tr_dur_ms = (
        int(round(float(length_sec) * 1000))
        if isinstance(length_sec, (int, float)) and length_sec > 0
        else file_entry["duration_ms"]
    )
    diff_ms = (
        (file_entry["duration_ms"] - tr_dur_ms)
        if (file_entry["duration_ms"] is not None and tr_dur_ms is not None)
        else None
    )

    title = _clean_str(getattr(info, "title", "")) or file_entry["title"]
    artist = _clean_str(getattr(info, "artist", "")) or file_entry["artist"] or "Unknown Artist"
    album = _clean_str(getattr(info, "album", "")) or file_entry["album"] or title or "Single"

    return {
        "source": "beets",
        "distance": distance,
        "recommendation": rec,
        "release_title": album,
        "album_artist": artist,
        "year": _as_int(getattr(info, "year", None)) or file_entry["year"],
        "country": _clean_str(getattr(info, "country", None)) or None,
        "edition": None,
        "medium": _clean_str(getattr(info, "media", None)) or None,
        "musicbrainz_release_id": _clean_str(getattr(info, "album_id", None)) or None,
        "missing_tracks_count": 0,
        "extra_tracks_count": 0,
        "track_mappings": [
            {
                "item_id": file_entry["item_id"],
                "disc_number": _as_int(getattr(info, "medium", None))
                or file_entry["disc_number"]
                or 1,
                "track_number": _as_int(getattr(info, "medium_index", None))
                or _as_int(getattr(info, "index", None))
                or file_entry["track_number"]
                or 1,
                "title": title,
                "artist": artist,
                "duration_ms": tr_dur_ms,
                "duration_diff_ms": diff_ms,
                "musicbrainz_recording_id": _clean_str(
                    getattr(info, "track_id", None)
                )
                or None,
            }
        ],
    }


def _run_beets_matcher(
    files: list[dict[str, Any]],
    use_chroma: bool,
    errors: list[str],
) -> tuple[list[dict[str, Any]], str] | None:
    """Attempt read-only metadata matching via beets if installed."""
    try:
        import beets  # type: ignore[import-not-found]
        from beets import importer, library, plugins  # type: ignore[import-not-found]
        from beets.autotag import match as autotag_match  # type: ignore[import-not-found]
    except ImportError:
        return None

    if not files:
        return [], "none"

    # Never let beets print to stdout (stdout is reserved for JSON Lines).
    with contextlib.redirect_stdout(sys.stderr):
        try:
            config = beets.config
            if hasattr(config, "clear") and hasattr(config, "read"):
                config.clear()
                config.read(user=False, defaults=True)

            # Enforce strict read-only operation
            imp_cfg = config["import"]
            imp_cfg["write"] = False
            imp_cfg["copy"] = False
            imp_cfg["move"] = False
            imp_cfg["delete"] = False
            imp_cfg["autotag"] = True
            imp_cfg["quiet"] = True
            imp_cfg["timid"] = False
            imp_cfg["incremental"] = False
            imp_cfg["resume"] = False
            imp_cfg["singletons"] = len(files) == 1

            requested_plugins: list[str] = []
            if use_chroma:
                requested_plugins.append("chroma")
            config["plugins"] = requested_plugins

            if requested_plugins and hasattr(plugins, "load_plugins"):
                try:
                    plugins.load_plugins(requested_plugins)
                    if hasattr(plugins, "find_plugins"):
                        plugins.find_plugins()
                except Exception as plugin_exc:
                    errors.append(f"beets chroma plugin unavailable: {plugin_exc}")

            path_to_file = {f["path"]: f for f in files if f["path"]}
            existing_paths = [f["path"] for f in files if f["path"] and os.path.isfile(f["path"])]

            captured_album_matches: list[Any] = []
            captured_track_matches: list[Any] = []
            captured_rec: Any = None

            with tempfile.TemporaryDirectory(prefix="butyrka-beets-") as tmp_dir:
                db_path = os.path.join(tmp_dir, "library.db")
                lib = library.Library(db_path, directory=tmp_dir)

                # Prototype custom non-applying ImportSession that captures
                # candidates during lookup stages and skips file application.
                ImportSessionBase = getattr(importer, "ImportSession", None)
                action_enum = getattr(importer, "action", None)
                skip_action = getattr(action_enum, "SKIP", None)

                if ImportSessionBase is not None and existing_paths:
                    parent_dirs = sorted({os.path.dirname(p) for p in existing_paths})

                    class ReadOnlyImportSession(ImportSessionBase):  # type: ignore[misc,valid-type]
                        def should_resume(self, path: Any) -> bool:
                            return False

                        def choose_match(self, task: Any) -> Any:
                            nonlocal captured_rec
                            cands = getattr(task, "candidates", None) or []
                            captured_album_matches.extend(cands)
                            captured_rec = getattr(task, "rec", None)
                            return skip_action

                        def choose_item(self, task: Any) -> Any:
                            nonlocal captured_rec
                            cands = getattr(task, "candidates", None) or []
                            captured_track_matches.extend(cands)
                            captured_rec = getattr(task, "rec", None)
                            return skip_action

                        def resolve_duplicate(
                            self, task: Any, found_duplicates: Any
                        ) -> Any:
                            return skip_action

                    session = ReadOnlyImportSession(
                        lib=lib,
                        loghandler=None,
                        paths=parent_dirs,
                        query=None,
                    )
                    if hasattr(session, "run"):
                        session.run()

                # Direct autotag.match fallback when session produced no tasks
                # (e.g., synthetic paths or single-item invocation).
                if not captured_album_matches and not captured_track_matches:
                    items = []
                    ItemCls = getattr(library, "Item", None)
                    for f in files:
                        item = None
                        if (
                            ItemCls is not None
                            and f["path"]
                            and os.path.isfile(f["path"])
                            and hasattr(ItemCls, "from_path")
                        ):
                            try:
                                item = ItemCls.from_path(f["path"])
                            except Exception:
                                item = None
                        if item is None and ItemCls is not None:
                            item = ItemCls(
                                title=f["title"] or f["hints"]["title"],
                                artist=f["artist"] or f["hints"]["artist"],
                                albumartist=f["album_artist"],
                                album=f["album"] or f["hints"]["album"],
                                track=f["track_number"] or 0,
                                disc=f["disc_number"] or 1,
                                year=f["year"] or 0,
                                length=(f["duration_ms"] or 0) / 1000.0,
                                path=f["path"].encode("utf-8"),
                            )
                        if item is not None:
                            setattr(item, "_butyrka_file", f)
                            items.append(item)

                    if len(items) == 1 and hasattr(autotag_match, "tag_item"):
                        proposal = autotag_match.tag_item(items[0])
                        captured_track_matches.extend(
                            getattr(proposal, "candidates", None) or []
                        )
                        captured_rec = getattr(proposal, "recommendation", None)
                    elif items and hasattr(autotag_match, "tag_album"):
                        proposal = autotag_match.tag_album(items)
                        captured_album_matches.extend(
                            getattr(proposal, "candidates", None) or []
                        )
                        captured_rec = getattr(proposal, "recommendation", None)

            candidates: list[dict[str, Any]] = []
            if captured_album_matches:
                for m in captured_album_matches:
                    candidates.append(
                        _convert_beets_album_match(m, files, path_to_file)
                    )
            elif captured_track_matches and len(files) >= 1:
                for m in captured_track_matches:
                    candidates.append(_convert_beets_track_match(m, files[0]))

            if not candidates:
                return None

            candidates.sort(key=lambda c: c["distance"])
            rec = (
                _beets_rec_to_str(captured_rec)
                if captured_rec is not None
                else _overall_recommendation(candidates)
            )
            return candidates, rec
        except Exception as exc:
            errors.append(f"beets matching failed: {exc}")
            return None


# ---------------------------------------------------------------------------
# Stdlib-only local_matcher fallback
# ---------------------------------------------------------------------------


def _most_common_non_empty(values: list[str]) -> str:
    counts: dict[str, tuple[int, str]] = {}
    for v in values:
        if _is_unknown(v):
            continue
        k = _norm(v)
        prev_count, prev_orig = counts.get(k, (0, v))
        counts[k] = (prev_count + 1, prev_orig)
    if not counts:
        return ""
    return max(counts.values(), key=lambda x: x[0])[1]


def _run_local_matcher(files: list[dict[str, Any]]) -> tuple[list[dict[str, Any]], str]:
    """Deterministic stdlib-only matcher using tags, folders, tracks, and MBIDs."""
    if not files:
        return [], "none"

    raw_albums = [f["album"] for f in files]
    raw_artists = [f["artist"] for f in files]
    raw_album_artists = [f["album_artist"] or f["artist"] for f in files]
    raw_years = [f["year"] for f in files if f["year"] is not None and f["year"] > 0]
    raw_mb_albums = [f["musicbrainz_album_id"] for f in files if f["musicbrainz_album_id"]]

    distinct_albums = {_norm(a) for a in raw_albums if not _is_unknown(a)}
    distinct_album_artists = {_norm(a) for a in raw_album_artists if not _is_unknown(a)}
    distinct_years = set(raw_years)
    distinct_mb_albums = set(raw_mb_albums)

    missing_album = any(_is_unknown(a) for a in raw_albums)
    missing_artist = any(_is_unknown(a) for a in raw_album_artists)
    conflicting_albums = len(distinct_albums) > 1
    conflicting_artists = len(distinct_album_artists) > 1
    missing_year = len(raw_years) == 0
    conflicting_years = len(distinct_years) > 1

    missing_titles = any(
        _is_unknown(f["title"]) or bool(GENERIC_TITLE_RE.match(f["title"]))
        for f in files
    )

    # Check track numbering consistency per disc
    disc_tracks: dict[int, list[int]] = {}
    missing_track_nums = False
    duplicate_track_nums = False
    track_gaps = 0
    for f in files:
        tn = f["track_number"]
        dn = f["disc_number"] or 1
        if tn is None or tn <= 0:
            missing_track_nums = True
        else:
            disc_tracks.setdefault(dn, []).append(tn)

    for nums in disc_tracks.values():
        if len(nums) != len(set(nums)):
            duplicate_track_nums = True
        if len(nums) > 1:
            expected = set(range(1, max(nums) + 1))
            track_gaps += len(expected - set(nums))

    # Detect edition / reissue / remaster hints in paths or album names
    edition_hits = _find_edition_keywords(
        *(f["album"] for f in files),
        *(f["relative_path"] for f in files),
        *(f["path"] for f in files),
    )

    ambiguous_reasons: list[str] = []
    if missing_album:
        ambiguous_reasons.append("missing_album")
    if missing_artist:
        ambiguous_reasons.append("missing_artist")
    if conflicting_albums:
        ambiguous_reasons.append("conflicting_albums")
    if conflicting_artists:
        ambiguous_reasons.append("conflicting_artists")
    if missing_year:
        ambiguous_reasons.append("missing_year")
    if conflicting_years:
        ambiguous_reasons.append("conflicting_years")
    if missing_titles:
        ambiguous_reasons.append("missing_titles")
    if len(files) > 1 and (missing_track_nums or duplicate_track_nums or track_gaps > 0):
        ambiguous_reasons.append("track_numbering")
    if edition_hits:
        ambiguous_reasons.append("edition_keyword")

    # Resolve primary metadata values (tags first, then folder/filename hints)
    primary_album = _most_common_non_empty(raw_albums)
    hint_album = _most_common_non_empty([f["hints"]["album"] for f in files])
    if not primary_album:
        primary_album = hint_album or "Unknown Album"

    primary_artist = _most_common_non_empty(raw_album_artists)
    hint_artist = _most_common_non_empty([f["hints"]["artist"] for f in files])
    if not primary_artist:
        primary_artist = hint_artist or "Unknown Artist"

    primary_year: int | None = None
    if raw_years:
        primary_year = max(set(raw_years), key=raw_years.count)
    else:
        hint_years = [f["hints"]["year"] for f in files if f["hints"]["year"]]
        if hint_years:
            primary_year = max(set(hint_years), key=hint_years.count)

    primary_mb_album = (
        next(iter(distinct_mb_albums)) if len(distinct_mb_albums) == 1 else None
    )

    def build_mappings(
        fallback_artist: str,
        use_hints: bool,
        title_suffix: str = "",
    ) -> list[dict[str, Any]]:
        mappings: list[dict[str, Any]] = []
        for idx, f in enumerate(files):
            disc_n = f["disc_number"] or f["hints"]["disc_number"] or 1
            track_n = (
                f["track_number"]
                or (f["hints"]["track_number"] if use_hints else None)
                or (idx + 1)
            )
            raw_t = f["title"]
            if use_hints and (_is_unknown(raw_t) or GENERIC_TITLE_RE.match(raw_t)):
                t = f["hints"]["title"] or raw_t or f"Track {track_n:02d}"
            else:
                t = raw_t or f["hints"]["title"] or f"Track {track_n:02d}"
            if title_suffix and title_suffix.lower() not in t.lower():
                t = f"{t} ({title_suffix})"

            art = f["artist"]
            if _is_unknown(art):
                art = (
                    (f["hints"]["artist"] if use_hints else "")
                    or fallback_artist
                    or "Unknown Artist"
                )
            mappings.append(
                {
                    "item_id": f["item_id"],
                    "disc_number": disc_n,
                    "track_number": track_n,
                    "title": t,
                    "artist": art,
                    "duration_ms": f["duration_ms"],
                    "duration_diff_ms": 0 if f["duration_ms"] is not None else None,
                    "musicbrainz_recording_id": f["musicbrainz_recording_id"],
                }
            )
        return mappings

    # Clean, consistent metadata -> single strong match (distance 0.04..0.09)
    if not ambiguous_reasons:
        distance = 0.07
        if primary_mb_album:
            distance -= 0.02
        if all(f["musicbrainz_recording_id"] for f in files):
            distance -= 0.01
        if any(f["duration_ms"] is None or f["duration_ms"] <= 0 for f in files):
            distance += 0.01
        if any(f["disc_number"] is None for f in files):
            distance += 0.01
        distance = round(min(0.09, max(0.04, distance)), 4)

        candidate = {
            "source": "local_matcher",
            "distance": distance,
            "recommendation": "strong",
            "release_title": primary_album,
            "album_artist": primary_artist,
            "year": primary_year,
            "country": None,
            "edition": "Original Release",
            "medium": "Digital Media",
            "musicbrainz_release_id": primary_mb_album,
            "missing_tracks_count": 0,
            "extra_tracks_count": 0,
            "track_mappings": build_mappings(primary_artist, use_hints=False),
        }
        return [candidate], "strong"

    # Ambiguous metadata -> 2 ranked candidates in 0.14..0.32 (medium or low)
    severe = (
        (missing_album and missing_artist)
        or (missing_album and missing_titles)
        or len(ambiguous_reasons) >= 4
    )

    if severe:
        dist1 = 0.26
        dist2 = 0.31
    else:
        # Scale gently within 0.14..0.24 for candidate 1 and +0.05..0.07 for candidate 2
        dist1 = round(min(0.24, 0.14 + 0.025 * (len(ambiguous_reasons) - 1)), 4)
        dist2 = round(min(0.32, dist1 + 0.06), 4)

    rec1 = _distance_to_recommendation(dist1, missing_tracks=0, extra_tracks=0)
    rec2 = _distance_to_recommendation(dist2, missing_tracks=track_gaps, extra_tracks=0)
    if rec1 == "strong":
        rec1 = "medium"
    if rec2 == "strong":
        rec2 = "medium"

    # Construct 2 meaningful competing candidates
    base_title = _strip_edition_suffix(primary_album)

    if edition_hits:
        edition_label = " / ".join(kw.title() for kw in edition_hits[:2]) + " Edition"
        cand1 = {
            "source": "local_matcher",
            "distance": dist1,
            "recommendation": rec1,
            "release_title": base_title,
            "album_artist": primary_artist,
            "year": primary_year,
            "country": None,
            "edition": "Original Release",
            "medium": "Digital Media",
            "musicbrainz_release_id": primary_mb_album,
            "missing_tracks_count": track_gaps,
            "extra_tracks_count": 0,
            "track_mappings": build_mappings(primary_artist, use_hints=True),
        }
        cand2 = {
            "source": "local_matcher",
            "distance": dist2,
            "recommendation": rec2,
            "release_title": (
                primary_album
                if _norm(primary_album) != _norm(base_title)
                else f"{base_title} ({edition_label})"
            ),
            "album_artist": primary_artist,
            "year": primary_year,
            "country": None,
            "edition": edition_label,
            "medium": "CD",
            "musicbrainz_release_id": None,
            "missing_tracks_count": track_gaps,
            "extra_tracks_count": 0,
            "track_mappings": build_mappings(
                primary_artist,
                use_hints=True,
                title_suffix="Remaster" if "remaster" in " ".join(edition_hits) else "",
            ),
        }
    else:
        # Pick an alternate album/artist if conflicting tags exist
        alt_album = primary_album
        if conflicting_albums:
            other_albums = [
                a for a in raw_albums if not _is_unknown(a) and _norm(a) != _norm(primary_album)
            ]
            if other_albums:
                alt_album = other_albums[0]
        elif hint_album and _norm(hint_album) != _norm(primary_album):
            alt_album = hint_album

        alt_artist = primary_artist
        if conflicting_artists:
            other_artists = [
                a
                for a in raw_album_artists
                if not _is_unknown(a) and _norm(a) != _norm(primary_artist)
            ]
            if other_artists:
                alt_artist = other_artists[0]
        elif hint_artist and _norm(hint_artist) != _norm(primary_artist):
            alt_artist = hint_artist

        cand1 = {
            "source": "local_matcher",
            "distance": dist1,
            "recommendation": rec1,
            "release_title": primary_album,
            "album_artist": primary_artist,
            "year": primary_year,
            "country": None,
            "edition": "Cleaned Tags",
            "medium": "Digital Media",
            "musicbrainz_release_id": primary_mb_album,
            "missing_tracks_count": track_gaps,
            "extra_tracks_count": 0,
            "track_mappings": build_mappings(primary_artist, use_hints=True),
        }
        cand2 = {
            "source": "local_matcher",
            "distance": dist2,
            "recommendation": rec2,
            "release_title": alt_album,
            "album_artist": alt_artist,
            "year": None if primary_year is not None and missing_year else primary_year,
            "country": None,
            "edition": "Alternate / Reissue",
            "medium": "CD",
            "musicbrainz_release_id": None,
            "missing_tracks_count": track_gaps,
            "extra_tracks_count": 0,
            "track_mappings": build_mappings(alt_artist, use_hints=False),
        }

    candidates = [cand1, cand2]
    return candidates, rec1


# ---------------------------------------------------------------------------
# Request dispatcher and JSON Lines loop
# ---------------------------------------------------------------------------


def process_request(request: dict[str, Any]) -> dict[str, Any]:
    """Process a single decoded JSON request dict and return a response dict."""
    job_id = _clean_str(request.get("job_id"))
    raw_files = request.get("files")
    options = request.get("options")
    if not isinstance(options, dict):
        options = {}

    errors: list[str] = []
    if not isinstance(raw_files, list):
        errors.append("invalid request: 'files' must be a list")
        return {
            "job_id": job_id,
            "provider": "local_matcher",
            "recommendation": "none",
            "candidates": [],
            "errors": errors,
        }

    files = [
        _extract_file_info(entry, idx)
        for idx, entry in enumerate(raw_files)
        if isinstance(entry, dict)
    ]

    # 1. Fixture catalog check (deterministic offline integration tests)
    fixture_path = os.environ.get("BUTYRKA_WORKER_FIXTURES", "").strip()
    if fixture_path:
        fixture_result = _match_fixture_catalog(files, fixture_path, errors)
        if fixture_result is not None:
            candidates, recommendation = fixture_result
            return {
                "job_id": job_id,
                "provider": "fixture",
                "recommendation": recommendation,
                "candidates": candidates,
                "errors": errors,
            }

    # 2. Optional beets integration (strictly read-only)
    use_beets = bool(options.get("use_beets", True))
    use_chroma = bool(options.get("use_chroma", False))
    if use_beets:
        beets_result = _run_beets_matcher(files, use_chroma=use_chroma, errors=errors)
        if beets_result is not None:
            candidates, recommendation = beets_result
            return {
                "job_id": job_id,
                "provider": "beets",
                "recommendation": recommendation,
                "candidates": candidates,
                "errors": errors,
            }

    # 3. Zero-dependency stdlib fallback
    candidates, recommendation = _run_local_matcher(files)
    return {
        "job_id": job_id,
        "provider": "local_matcher",
        "recommendation": recommendation,
        "candidates": candidates,
        "errors": errors,
    }


def process_json_line(line: str) -> dict[str, Any]:
    """Decode one JSONL line and process it, never raising on malformed input."""
    try:
        payload = json.loads(line)
    except json.JSONDecodeError as exc:
        return {
            "job_id": "",
            "provider": "local_matcher",
            "recommendation": "none",
            "candidates": [],
            "errors": [f"invalid JSON request: {exc}"],
        }

    if not isinstance(payload, dict):
        return {
            "job_id": "",
            "provider": "local_matcher",
            "recommendation": "none",
            "candidates": [],
            "errors": ["invalid request: expected a JSON object"],
        }

    try:
        return process_request(payload)
    except Exception as exc:  # pragma: no cover - defensive guard
        return {
            "job_id": _clean_str(payload.get("job_id")),
            "provider": "local_matcher",
            "recommendation": "none",
            "candidates": [],
            "errors": [f"worker error: {exc}"],
        }


def main() -> int:
    """Run the stdin -> stdout JSON Lines worker loop."""
    for raw_line in sys.stdin:
        stripped = raw_line.strip()
        if not stripped:
            continue
        response = process_json_line(stripped)
        sys.stdout.write(json.dumps(response, ensure_ascii=False) + "\n")
        sys.stdout.flush()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
