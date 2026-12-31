use std::collections::BTreeMap;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, Response, StatusCode, Uri};
use chrono::{TimeZone, Utc};
use serde_json::{json, Value};
use tracing::warn;

use butyrka_core::auth::{authenticate_subsonic, list_users};
use butyrka_core::catalog::{
    get_album_for_user, get_artist_for_user, get_artwork_for_user, get_random_songs_for_user,
    get_songs_by_genre_for_user, get_track_for_user, list_albums_for_user, list_artists_for_user,
    list_genres_for_user, list_libraries_for_user, resolve_playable_source, search_for_user,
    PlayableSource,
};
use butyrka_core::userdata::{
    create_playlist, delete_playlist, get_play_queue, get_playlist, get_starred_items,
    list_playlists, record_play, replace_playlist_songs, save_play_queue, star_items, unstar_items,
    update_playlist,
};
use butyrka_core::CoreError;
use butyrka_db::models::UserRow;
use butyrka_media::{
    load_artwork_resized, open_range_stream, parse_range_header, spawn_transcode_stream,
    TranscodeRequest,
};

use crate::params::{ResponseFormat, SubsonicParams};
use crate::response::{
    album_json, album_xml, artist_json, artist_xml, playlist_summary_json, playlist_summary_xml,
    song_json, song_xml, subsonic_error, subsonic_ok, user_json, user_xml, XmlNode,
};
use crate::{extract_range_header, SubsonicState};

pub async fn dispatch_endpoint(
    State(state): State<SubsonicState>,
    Path(raw_endpoint): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    let endpoint = raw_endpoint.strip_suffix(".view").unwrap_or(&raw_endpoint);
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok());
    let params = SubsonicParams::from_uri_and_body(&uri, content_type, &body);
    let format = params.format();

    // Authenticate user
    let user = match authenticate_request(&state, &params).await {
        Ok(u) => u,
        Err(e) => {
            let (code, msg) = map_error(&e);
            return subsonic_error(&format, &state.server_version, code, &msg);
        }
    };

    let result = match endpoint {
        "ping" => Ok(subsonic_ok(&format, &state.server_version, None, None)),
        "getLicense" => Ok(handle_get_license(&format, &state.server_version)),
        "getOpenSubsonicExtensions" => Ok(handle_extensions(&format, &state.server_version)),
        "getMusicFolders" => handle_music_folders(&state, &user, &format).await,
        "getIndexes" | "getArtists" => {
            let is_id3 = endpoint == "getArtists";
            handle_artists(&state, &user, &params, &format, is_id3).await
        }
        "getArtist" => handle_get_artist(&state, &user, &params, &format).await,
        "getAlbum" => handle_get_album(&state, &user, &params, &format).await,
        "getMusicDirectory" => handle_music_directory(&state, &user, &params, &format).await,
        "getSong" => handle_get_song(&state, &user, &params, &format).await,
        "getGenres" => handle_get_genres(&state, &user, &format).await,
        "getAlbumList" | "getAlbumList2" => {
            let is_id3 = endpoint == "getAlbumList2";
            handle_album_list(&state, &user, &params, &format, is_id3).await
        }
        "getRandomSongs" => handle_random_songs(&state, &user, &params, &format).await,
        "getSongsByGenre" => handle_songs_by_genre(&state, &user, &params, &format).await,
        "getArtistInfo" | "getArtistInfo2" => Ok(handle_empty_info(
            &format,
            &state.server_version,
            if endpoint == "getArtistInfo2" {
                "artistInfo2"
            } else {
                "artistInfo"
            },
        )),
        "getAlbumInfo" | "getAlbumInfo2" => Ok(handle_empty_info(
            &format,
            &state.server_version,
            "albumInfo",
        )),
        "search2" | "search3" => {
            let is_id3 = endpoint == "search3";
            handle_search(&state, &user, &params, &format, is_id3).await
        }
        "stream" => handle_stream(&state, &user, &params, &headers, false).await,
        "download" => handle_stream(&state, &user, &params, &headers, true).await,
        "getCoverArt" => handle_cover_art(&state, &user, &params).await,
        "star" => handle_star(&state, &user, &params, &format, true).await,
        "unstar" => handle_star(&state, &user, &params, &format, false).await,
        "getStarred" | "getStarred2" => {
            let is_id3 = endpoint == "getStarred2";
            handle_get_starred(&state, &user, &params, &format, is_id3).await
        }
        "getPlaylists" => handle_get_playlists(&state, &user, &format).await,
        "getPlaylist" => handle_get_playlist(&state, &user, &params, &format).await,
        "createPlaylist" => handle_create_playlist(&state, &user, &params, &format).await,
        "updatePlaylist" => handle_update_playlist(&state, &user, &params, &format).await,
        "deletePlaylist" => handle_delete_playlist(&state, &user, &params, &format).await,
        "scrobble" => handle_scrobble(&state, &user, &params, &format).await,
        "getUser" => Ok(handle_get_user(&user, &format, &state.server_version)),
        "getUsers" => handle_get_users(&state, &user, &format).await,
        "getPlayQueue" => handle_get_play_queue(&state, &user, &format).await,
        "savePlayQueue" => handle_save_play_queue(&state, &user, &params, &format).await,
        "getScanStatus" | "startScan" => handle_scan_status(&state, &user, &format).await,
        other => Ok(subsonic_error(
            &format,
            &state.server_version,
            0,
            &format!("unsupported Subsonic endpoint '{other}'"),
        )),
    };

    match result {
        Ok(resp) => resp,
        Err(err) => {
            let (code, msg) = map_error(&err);
            subsonic_error(&format, &state.server_version, code, &msg)
        }
    }
}

async fn authenticate_request(
    state: &SubsonicState,
    params: &SubsonicParams,
) -> Result<UserRow, CoreError> {
    let username = params
        .get("u")
        .ok_or_else(|| CoreError::Unauthorized("missing required parameter 'u'".into()))?;
    authenticate_subsonic(
        &state.core.db,
        &state.core.instance.secret_key_hex,
        username,
        params.get("p"),
        params.get("t"),
        params.get("s"),
    )
    .await
}

fn map_error(err: &CoreError) -> (u32, String) {
    match err {
        CoreError::Unauthorized(m) => (40, m.clone()),
        CoreError::Forbidden(m) => (50, m.clone()),
        CoreError::NotFound(m) => (70, m.clone()),
        CoreError::InvalidInput(m) => (10, m.clone()),
        CoreError::Unavailable(m) => (0, m.clone()),
        other => (0, other.to_string()),
    }
}

fn handle_get_license(format: &ResponseFormat, ver: &str) -> Response<Body> {
    let j = json!({ "valid": true, "email": "selfhosted@butyrka.local" });
    let x = XmlNode::new("license")
        .attr("valid", "true")
        .attr("email", "selfhosted@butyrka.local");
    subsonic_ok(format, ver, Some(("license", j)), Some(x))
}

fn handle_extensions(format: &ResponseFormat, ver: &str) -> Response<Body> {
    let j = json!([
        { "name": "formPost", "versions": [1] },
        { "name": "transcodeOffset", "versions": [1] },
    ]);
    let x = XmlNode::new("openSubsonicExtensions")
        .child(XmlNode::new("openSubsonicExtensions").attr("name", "formPost").child(XmlNode::new("versions").text("1")))
        .child(XmlNode::new("openSubsonicExtensions").attr("name", "transcodeOffset").child(XmlNode::new("versions").text("1")));
    subsonic_ok(format, ver, Some(("openSubsonicExtensions", j)), Some(x))
}

fn handle_empty_info(format: &ResponseFormat, ver: &str, name: &str) -> Response<Body> {
    subsonic_ok(format, ver, Some((name, json!({}))), Some(XmlNode::new(name)))
}

async fn handle_music_folders(
    state: &SubsonicState,
    user: &UserRow,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    let libs = list_libraries_for_user(state.core.db.pool(), user).await?;
    let folders_json: Vec<Value> = libs
        .iter()
        .map(|l| json!({ "id": l.library.id, "name": l.library.name }))
        .collect();
    let mut xml = XmlNode::new("musicFolders");
    for l in &libs {
        xml = xml.child(
            XmlNode::new("musicFolder")
                .attr("id", &l.library.id)
                .attr("name", &l.library.name),
        );
    }
    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some(("musicFolders", json!({ "musicFolder": folders_json }))),
        Some(xml),
    ))
}

async fn handle_artists(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    format: &ResponseFormat,
    is_id3: bool,
) -> Result<Response<Body>, CoreError> {
    let lib_id = params.get("musicFolderId");
    let artists = list_artists_for_user(state.core.db.pool(), user, lib_id).await?;

    let mut buckets: BTreeMap<String, Vec<butyrka_core::catalog::ArtistWithCounts>> =
        BTreeMap::new();
    for ar in artists {
        let first = ar
            .artist
            .sort_name
            .chars()
            .next()
            .map(|c| {
                if c.is_alphabetic() {
                    c.to_uppercase().to_string()
                } else {
                    "#".to_string()
                }
            })
            .unwrap_or_else(|| "#".to_string());
        buckets.entry(first).or_default().push(ar);
    }

    let container = if is_id3 { "artists" } else { "indexes" };
    let mut xml = XmlNode::new(container).attr("ignoredArticles", "The El La Los Las Le Les");
    let mut idx_json = Vec::new();
    for (letter, items) in &buckets {
        let mut ix = XmlNode::new("index").attr("name", letter);
        let mut arr = Vec::new();
        for item in items {
            ix = ix.child(artist_xml(item));
            arr.push(artist_json(item));
        }
        xml = xml.child(ix);
        idx_json.push(json!({ "name": letter, "artist": arr }));
    }

    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some((
            container,
            json!({ "ignoredArticles": "The El La Los Las Le Les", "index": idx_json }),
        )),
        Some(xml),
    ))
}

async fn handle_get_artist(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    let id = params
        .get("id")
        .ok_or_else(|| CoreError::InvalidInput("missing 'id'".into()))?;
    let (artist, albums) = get_artist_for_user(state.core.db.pool(), user, id).await?;

    let mut obj = match artist_json(&artist) {
        Value::Object(m) => m,
        _ => Default::default(),
    };
    obj.insert(
        "album".into(),
        Value::Array(albums.iter().map(album_json).collect()),
    );

    let mut xml = artist_xml(&artist);
    for a in &albums {
        xml = xml.child(album_xml("album", a));
    }

    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some(("artist", Value::Object(obj))),
        Some(xml),
    ))
}

async fn handle_get_album(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    let id = params
        .get("id")
        .ok_or_else(|| CoreError::InvalidInput("missing 'id'".into()))?;
    let (album, tracks) = get_album_for_user(state.core.db.pool(), user, id).await?;

    let mut obj = match album_json(&album) {
        Value::Object(m) => m,
        _ => Default::default(),
    };
    obj.insert(
        "song".into(),
        Value::Array(tracks.iter().map(song_json).collect()),
    );

    let mut xml = album_xml("album", &album);
    for t in &tracks {
        xml = xml.child(song_xml("song", t));
    }

    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some(("album", Value::Object(obj))),
        Some(xml),
    ))
}

async fn handle_music_directory(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    let id = params
        .get("id")
        .ok_or_else(|| CoreError::InvalidInput("missing 'id'".into()))?;

    // Try album first
    if let Ok((album, tracks)) = get_album_for_user(state.core.db.pool(), user, id).await {
        let children_json: Vec<Value> = tracks.iter().map(song_json).collect();
        let mut xml = XmlNode::new("directory")
            .attr("id", &album.album.id)
            .attr("name", &album.album.title)
            .opt_attr("parent", album.album.album_artist_id.as_deref());
        for t in &tracks {
            xml = xml.child(song_xml("child", t));
        }
        return Ok(subsonic_ok(
            format,
            &state.server_version,
            Some((
                "directory",
                json!({
                    "id": album.album.id,
                    "name": album.album.title,
                    "parent": album.album.album_artist_id,
                    "child": children_json,
                }),
            )),
            Some(xml),
        ));
    }

    // Try artist next
    let (artist, albums) = get_artist_for_user(state.core.db.pool(), user, id).await?;
    let children_json: Vec<Value> = albums
        .iter()
        .map(|a| {
            json!({
                "id": a.album.id,
                "parent": artist.artist.id,
                "isDir": true,
                "title": a.album.title,
                "album": a.album.title,
                "artist": a.album.album_artist_name,
                "year": a.album.year,
                "genre": a.album.genre,
                "coverArt": a.album.cover_art_id,
                "created": a.album.created_at,
            })
        })
        .collect();
    let mut xml = XmlNode::new("directory")
        .attr("id", &artist.artist.id)
        .attr("name", &artist.artist.name);
    for a in &albums {
        xml = xml.child(
            XmlNode::new("child")
                .attr("id", &a.album.id)
                .attr("parent", &artist.artist.id)
                .attr("isDir", "true")
                .attr("title", &a.album.title)
                .attr("album", &a.album.title)
                .attr("artist", &a.album.album_artist_name)
                .opt_attr("year", a.album.year)
                .opt_attr("genre", a.album.genre.as_deref())
                .opt_attr("coverArt", a.album.cover_art_id.as_deref()),
        );
    }

    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some((
            "directory",
            json!({
                "id": artist.artist.id,
                "name": artist.artist.name,
                "child": children_json,
            }),
        )),
        Some(xml),
    ))
}

async fn handle_get_song(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    let id = params
        .get("id")
        .ok_or_else(|| CoreError::InvalidInput("missing 'id'".into()))?;
    let track = get_track_for_user(state.core.db.pool(), user, id).await?;
    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some(("song", song_json(&track))),
        Some(song_xml("song", &track)),
    ))
}

async fn handle_get_genres(
    state: &SubsonicState,
    user: &UserRow,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    let genres = list_genres_for_user(state.core.db.pool(), user).await?;
    let arr: Vec<Value> = genres
        .iter()
        .map(|g| {
            json!({
                "value": g.name,
                "songCount": g.song_count,
                "albumCount": g.album_count,
            })
        })
        .collect();
    let mut xml = XmlNode::new("genres");
    for g in &genres {
        xml = xml.child(
            XmlNode::new("genre")
                .attr("songCount", g.song_count)
                .attr("albumCount", g.album_count)
                .text(&g.name),
        );
    }
    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some(("genres", json!({ "genre": arr }))),
        Some(xml),
    ))
}

async fn handle_album_list(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    format: &ResponseFormat,
    is_id3: bool,
) -> Result<Response<Body>, CoreError> {
    let list_type = params.get("type").unwrap_or("alphabeticalByName");
    let size = params.get_i64("size").unwrap_or(20);
    let offset = params.get_i64("offset").unwrap_or(0);
    let from_year = params.get_i64("fromYear");
    let to_year = params.get_i64("toYear");
    let genre = params.get("genre");
    let lib_id = params.get("musicFolderId");

    let albums = list_albums_for_user(
        state.core.db.pool(),
        user,
        list_type,
        size,
        offset,
        from_year,
        to_year,
        genre,
        lib_id,
    )
    .await?;

    let container = if is_id3 { "albumList2" } else { "albumList" };
    let arr: Vec<Value> = albums.iter().map(album_json).collect();
    let mut xml = XmlNode::new(container);
    for a in &albums {
        xml = xml.child(album_xml("album", a));
    }

    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some((container, json!({ "album": arr }))),
        Some(xml),
    ))
}

async fn handle_random_songs(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    let size = params.get_i64("size").unwrap_or(10);
    let genre = params.get("genre");
    let from_year = params.get_i64("fromYear");
    let to_year = params.get_i64("toYear");
    let lib_id = params.get("musicFolderId");

    let tracks = get_random_songs_for_user(
        state.core.db.pool(),
        user,
        size,
        genre,
        from_year,
        to_year,
        lib_id,
    )
    .await?;

    let arr: Vec<Value> = tracks.iter().map(song_json).collect();
    let mut xml = XmlNode::new("randomSongs");
    for t in &tracks {
        xml = xml.child(song_xml("song", t));
    }
    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some(("randomSongs", json!({ "song": arr }))),
        Some(xml),
    ))
}

async fn handle_songs_by_genre(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    let genre = params
        .get("genre")
        .ok_or_else(|| CoreError::InvalidInput("missing 'genre'".into()))?;
    let count = params.get_i64("count").unwrap_or(20);
    let offset = params.get_i64("offset").unwrap_or(0);
    let lib_id = params.get("musicFolderId");

    let tracks =
        get_songs_by_genre_for_user(state.core.db.pool(), user, genre, count, offset, lib_id)
            .await?;

    let arr: Vec<Value> = tracks.iter().map(song_json).collect();
    let mut xml = XmlNode::new("songsByGenre");
    for t in &tracks {
        xml = xml.child(song_xml("song", t));
    }
    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some(("songsByGenre", json!({ "song": arr }))),
        Some(xml),
    ))
}

async fn handle_search(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    format: &ResponseFormat,
    is_id3: bool,
) -> Result<Response<Body>, CoreError> {
    let query = params.get("query").unwrap_or("");
    let artist_count = params.get_i64("artistCount").unwrap_or(20);
    let artist_offset = params.get_i64("artistOffset").unwrap_or(0);
    let album_count = params.get_i64("albumCount").unwrap_or(20);
    let album_offset = params.get_i64("albumOffset").unwrap_or(0);
    let song_count = params.get_i64("songCount").unwrap_or(20);
    let song_offset = params.get_i64("songOffset").unwrap_or(0);
    let lib_id = params.get("musicFolderId");

    let res = search_for_user(
        state.core.db.pool(),
        user,
        query,
        artist_count,
        artist_offset,
        album_count,
        album_offset,
        song_count,
        song_offset,
        lib_id,
    )
    .await?;

    let container = if is_id3 { "searchResult3" } else { "searchResult2" };
    let mut xml = XmlNode::new(container);
    for ar in &res.artists {
        xml = xml.child(artist_xml(ar));
    }
    for al in &res.albums {
        xml = xml.child(album_xml("album", al));
    }
    for tr in &res.tracks {
        xml = xml.child(song_xml("song", tr));
    }

    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some((
            container,
            json!({
                "artist": res.artists.iter().map(artist_json).collect::<Vec<_>>(),
                "album": res.albums.iter().map(album_json).collect::<Vec<_>>(),
                "song": res.tracks.iter().map(song_json).collect::<Vec<_>>(),
            }),
        )),
        Some(xml),
    ))
}

async fn handle_stream(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    headers: &HeaderMap,
    is_download: bool,
) -> Result<Response<Body>, CoreError> {
    let id = params
        .get("id")
        .ok_or_else(|| CoreError::InvalidInput("missing 'id'".into()))?;
    let playable = resolve_playable_source(state.core.db.pool(), user, id).await?;

    let req_format = if is_download {
        None
    } else {
        params
            .get("format")
            .filter(|f| !f.is_empty() && !f.eq_ignore_ascii_case("raw"))
            .map(str::to_string)
    };
    let max_bitrate = if is_download {
        None
    } else {
        params.get_u32("maxBitRate").filter(|b| *b > 0)
    };
    let time_offset = if is_download {
        None
    } else {
        params.get_u32("timeOffset").filter(|t| *t > 0)
    };
    let range_header = extract_range_header(headers);

    match playable {
        PlayableSource::Remote {
            track,
            source,
            peer_id,
            remote_track_id,
        } => {
            state
                .remote_hook
                .stream_remote(
                    user.clone(),
                    track,
                    source,
                    peer_id,
                    remote_track_id,
                    range_header,
                    req_format,
                    max_bitrate,
                    time_offset,
                )
                .await
        }
        PlayableSource::Local {
            track,
            source,
            full_path,
        } => {
            let needs_transcode = !is_download
                && (req_format.is_some()
                    || time_offset.is_some()
                    || max_bitrate
                        .map(|mb| source.bitrate_kbps.map(|br| br > mb as i64).unwrap_or(true))
                        .unwrap_or(false));

            if needs_transcode {
                let target_fmt = req_format.unwrap_or_else(|| "mp3".into());
                let (mime, stream) = spawn_transcode_stream(
                    &state.core.transcode_limiter,
                    TranscodeRequest {
                        input_path: full_path,
                        format: target_fmt,
                        max_bitrate_kbps: max_bitrate,
                        time_offset_secs: time_offset,
                    },
                )
                .await?;
                return Ok(Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, mime)
                    .header(header::ACCEPT_RANGES, "none")
                    .header(header::CACHE_CONTROL, "no-store")
                    .body(Body::from_stream(stream))
                    .unwrap());
            }

            let file_meta = tokio::fs::metadata(&full_path)
                .await
                .map_err(|e| CoreError::Unavailable(format!("cannot read audio file: {e}")))?;
            let total_size = file_meta.len();
            let parsed_range = match range_header.as_deref() {
                Some(h) => match parse_range_header(h, total_size) {
                    Ok(r) => r,
                    Err(_) => {
                        return Ok(Response::builder()
                            .status(StatusCode::RANGE_NOT_SATISFIABLE)
                            .header(header::CONTENT_RANGE, format!("bytes */{total_size}"))
                            .body(Body::empty())
                            .unwrap());
                    }
                },
                None => None,
            };

            let (content_len, stream) = open_range_stream(&full_path, parsed_range).await?;
            let mut builder = Response::builder()
                .header(header::CONTENT_TYPE, &source.mime_type)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_LENGTH, content_len.to_string())
                .header(header::ETAG, format!("\"{}\"", source.source_version));

            if is_download {
                let safe_name = format!(
                    "{} - {}.{}",
                    track.artist_name.replace('"', ""),
                    track.title.replace('"', ""),
                    source.container
                );
                builder = builder.header(
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{safe_name}\""),
                );
            }

            if let Some(r) = parsed_range {
                builder = builder
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(
                        header::CONTENT_RANGE,
                        format!("bytes {}-{}/{}", r.start, r.end, r.total),
                    );
            } else {
                builder = builder.status(StatusCode::OK);
            }

            Ok(builder.body(Body::from_stream(stream)).unwrap())
        }
    }
}

async fn handle_cover_art(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
) -> Result<Response<Body>, CoreError> {
    let id = params
        .get("id")
        .ok_or_else(|| CoreError::InvalidInput("missing 'id'".into()))?;
    let max_size = params.get_u32("size").filter(|s| *s > 0);

    let art = get_artwork_for_user(state.core.db.pool(), user, id).await?;

    // Check if local file exists; if remote artwork isn't cached locally yet, fetch via remote hook
    let full_path = state.core.artwork_dir.join(&art.file_path);
    if !full_path.is_file() {
        if let (Some(origin_id), Some(remote_art_id)) =
            (art.origin_instance_id.clone(), art.remote_artwork_id.clone())
        {
            let (bytes, mime) = state
                .remote_hook
                .fetch_remote_artwork(origin_id, remote_art_id, max_size)
                .await?;
            return Ok(Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, mime)
                .header(header::CACHE_CONTROL, "public, max-age=86400")
                .body(Body::from(bytes))
                .unwrap());
        }
        return Err(CoreError::NotFound("artwork file not found".into()));
    }

    let artwork_dir = state.core.artwork_dir.clone();
    let rel_path = art.file_path.clone();
    let (bytes, mime) = tokio::task::spawn_blocking(move || {
        load_artwork_resized(&artwork_dir, &rel_path, max_size)
    })
    .await
    .map_err(|e| CoreError::Internal(format!("artwork join error: {e}")))??;

    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "public, max-age=604800")
        .body(Body::from(bytes))
        .unwrap())
}

async fn handle_star(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    format: &ResponseFormat,
    star: bool,
) -> Result<Response<Body>, CoreError> {
    let track_ids = params.get_all("id");
    let album_ids = params.get_all("albumId");
    let artist_ids = params.get_all("artistId");
    if star {
        star_items(state.core.db.pool(), user, &track_ids, &album_ids, &artist_ids).await?;
    } else {
        unstar_items(state.core.db.pool(), user, &track_ids, &album_ids, &artist_ids).await?;
    }
    Ok(subsonic_ok(format, &state.server_version, None, None))
}

async fn handle_get_starred(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    format: &ResponseFormat,
    is_id3: bool,
) -> Result<Response<Body>, CoreError> {
    let lib_id = params.get("musicFolderId");
    let starred = get_starred_items(state.core.db.pool(), user, lib_id).await?;
    let container = if is_id3 { "starred2" } else { "starred" };

    let mut xml = XmlNode::new(container);
    for ar in &starred.artists {
        xml = xml.child(artist_xml(ar));
    }
    for al in &starred.albums {
        xml = xml.child(album_xml("album", al));
    }
    for tr in &starred.tracks {
        xml = xml.child(song_xml("song", tr));
    }

    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some((
            container,
            json!({
                "artist": starred.artists.iter().map(artist_json).collect::<Vec<_>>(),
                "album": starred.albums.iter().map(album_json).collect::<Vec<_>>(),
                "song": starred.tracks.iter().map(song_json).collect::<Vec<_>>(),
            }),
        )),
        Some(xml),
    ))
}

async fn handle_get_playlists(
    state: &SubsonicState,
    user: &UserRow,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    let playlists = list_playlists(state.core.db.pool(), user).await?;
    let arr: Vec<Value> = playlists.iter().map(playlist_summary_json).collect();
    let mut xml = XmlNode::new("playlists");
    for p in &playlists {
        xml = xml.child(playlist_summary_xml(p));
    }
    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some(("playlists", json!({ "playlist": arr }))),
        Some(xml),
    ))
}

async fn handle_get_playlist(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    let id = params
        .get("id")
        .ok_or_else(|| CoreError::InvalidInput("missing 'id'".into()))?;
    let detail = get_playlist(state.core.db.pool(), user, id).await?;

    let mut obj = match playlist_summary_json(&detail.summary) {
        Value::Object(m) => m,
        _ => Default::default(),
    };
    obj.insert(
        "entry".into(),
        Value::Array(detail.tracks.iter().map(song_json).collect()),
    );

    let mut xml = playlist_summary_xml(&detail.summary);
    for t in &detail.tracks {
        xml = xml.child(song_xml("entry", t));
    }

    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some(("playlist", Value::Object(obj))),
        Some(xml),
    ))
}

async fn handle_create_playlist(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    let song_ids = params.get_all("songId");
    let detail = if let Some(pl_id) = params.get("playlistId") {
        replace_playlist_songs(state.core.db.pool(), user, pl_id, params.get("name"), &song_ids)
            .await?
    } else {
        let name = params
            .get("name")
            .ok_or_else(|| CoreError::InvalidInput("missing 'name' or 'playlistId'".into()))?;
        create_playlist(state.core.db.pool(), user, name, None, false, &song_ids).await?
    };

    let mut obj = match playlist_summary_json(&detail.summary) {
        Value::Object(m) => m,
        _ => Default::default(),
    };
    obj.insert(
        "entry".into(),
        Value::Array(detail.tracks.iter().map(song_json).collect()),
    );
    let mut xml = playlist_summary_xml(&detail.summary);
    for t in &detail.tracks {
        xml = xml.child(song_xml("entry", t));
    }

    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some(("playlist", Value::Object(obj))),
        Some(xml),
    ))
}

async fn handle_update_playlist(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    let id = params
        .get("playlistId")
        .ok_or_else(|| CoreError::InvalidInput("missing 'playlistId'".into()))?;
    let songs_to_add = params.get_all("songIdToAdd");
    let indexes_to_remove: Vec<usize> = params
        .get_all("songIndexToRemove")
        .into_iter()
        .filter_map(|s| s.parse::<usize>().ok())
        .collect();
    update_playlist(
        state.core.db.pool(),
        user,
        id,
        params.get("name"),
        params.get("comment"),
        params.get_bool("public"),
        &songs_to_add,
        &indexes_to_remove,
    )
    .await?;

    Ok(subsonic_ok(format, &state.server_version, None, None))
}

async fn handle_delete_playlist(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    let id = params
        .get("id")
        .ok_or_else(|| CoreError::InvalidInput("missing 'id'".into()))?;
    delete_playlist(state.core.db.pool(), user, id).await?;
    Ok(subsonic_ok(format, &state.server_version, None, None))
}

async fn handle_scrobble(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    let ids = params.get_all("id");
    if ids.is_empty() {
        return Err(CoreError::InvalidInput("missing 'id'".into()));
    }
    let submission = params.get_bool("submission").unwrap_or(true);
    let times = params.get_all("time");
    let client_name = params.get("c");

    if submission {
        for (idx, track_id) in ids.iter().enumerate() {
            let played_at = times
                .get(idx)
                .and_then(|t| t.parse::<i64>().ok())
                .and_then(|ms| Utc.timestamp_millis_opt(ms).single())
                .map(|dt| dt.to_rfc3339());
            if let Err(e) = record_play(
                state.core.db.pool(),
                user,
                track_id,
                client_name,
                None,
                played_at.as_deref(),
            )
            .await
            {
                warn!(track_id = %track_id, error = %e, "scrobble record_play failed");
            }
        }
    }

    Ok(subsonic_ok(format, &state.server_version, None, None))
}

fn handle_get_user(user: &UserRow, format: &ResponseFormat, ver: &str) -> Response<Body> {
    subsonic_ok(format, ver, Some(("user", user_json(user))), Some(user_xml(user)))
}

async fn handle_get_users(
    state: &SubsonicState,
    user: &UserRow,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    if !user.is_admin() {
        return Err(CoreError::Forbidden("admin role required".into()));
    }
    let users = list_users(&state.core.db).await?;
    let arr: Vec<Value> = users.iter().map(user_json).collect();
    let mut xml = XmlNode::new("users");
    for u in &users {
        xml = xml.child(user_xml(u));
    }
    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some(("users", json!({ "user": arr }))),
        Some(xml),
    ))
}

async fn handle_get_play_queue(
    state: &SubsonicState,
    user: &UserRow,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    let Some(q) = get_play_queue(state.core.db.pool(), user).await? else {
        return Ok(subsonic_ok(format, &state.server_version, None, None));
    };
    let entries: Vec<Value> = q.tracks.iter().map(song_json).collect();
    let mut xml = XmlNode::new("playQueue")
        .opt_attr("current", q.current_track_id.as_deref())
        .attr("position", q.position_ms)
        .attr("username", &user.username)
        .attr("changed", &q.updated_at)
        .opt_attr("changedBy", q.changed_by.as_deref());
    for t in &q.tracks {
        xml = xml.child(song_xml("entry", t));
    }
    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some((
            "playQueue",
            json!({
                "current": q.current_track_id,
                "position": q.position_ms,
                "username": user.username,
                "changed": q.updated_at,
                "changedBy": q.changed_by,
                "entry": entries,
            }),
        )),
        Some(xml),
    ))
}

async fn handle_save_play_queue(
    state: &SubsonicState,
    user: &UserRow,
    params: &SubsonicParams,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    let ids = params.get_all("id");
    let current = params.get("current");
    let position = params.get_i64("position").unwrap_or(0);
    let client = params.get("c");
    save_play_queue(state.core.db.pool(), user, &ids, current, position, client).await?;
    Ok(subsonic_ok(format, &state.server_version, None, None))
}

async fn handle_scan_status(
    state: &SubsonicState,
    user: &UserRow,
    format: &ResponseFormat,
) -> Result<Response<Body>, CoreError> {
    let stats = butyrka_core::userdata::get_catalog_stats(state.core.db.pool(), user).await?;
    let scanning = butyrka_core::scanner::is_scanning(state.core.db.pool()).await?;
    Ok(subsonic_ok(
        format,
        &state.server_version,
        Some((
            "scanStatus",
            json!({ "scanning": scanning, "count": stats.track_count }),
        )),
        Some(
            XmlNode::new("scanStatus")
                .attr("scanning", scanning)
                .attr("count", stats.track_count),
        ),
    ))
}
