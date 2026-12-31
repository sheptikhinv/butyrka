use std::path::Path;
use std::process::Command;

use md5::{Digest, Md5};
use reqwest::Client;
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::net::TcpListener;

use butyrka_core::CoreContext;
use butyrka_db::Database;
use butyrka_server::app::{build_router, AppState};
use butyrka_server::config::ServerConfig;

#[allow(clippy::too_many_arguments)]
fn generate_audio_fixture(
    out_path: &Path,
    title: &str,
    artist: &str,
    album: &str,
    track: &str,
    year: &str,
    genre: &str,
    freq_hz: u32,
) {
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("sine=frequency={freq_hz}:duration=3"),
            "-metadata",
            &format!("title={title}"),
            "-metadata",
            &format!("artist={artist}"),
            "-metadata",
            &format!("album_artist={artist}"),
            "-metadata",
            &format!("album={album}"),
            "-metadata",
            &format!("track={track}"),
            "-metadata",
            &format!("date={year}"),
            "-metadata",
            &format!("genre={genre}"),
        ])
        .arg(out_path)
        .status()
        .expect("ffmpeg must be installed to generate audio test fixtures");
    assert!(status.success(), "ffmpeg failed generating {}", out_path.display());
}

fn generate_cover_png(out_path: &Path) {
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=0xf3c477:s=256x256:d=1",
            "-frames:v",
            "1",
        ])
        .arg(out_path)
        .status()
        .expect("ffmpeg failed generating cover png");
    assert!(status.success());
}

async fn spawn_server(data_dir: &Path) -> (String, tokio::task::JoinHandle<()>) {
    let db = Database::connect(&data_dir.join("butyrka.db")).await.unwrap();
    db.run_migrations().await.unwrap();
    let core = CoreContext::initialize(db, data_dir.to_path_buf(), "Test Archive", 2, 1)
        .await
        .unwrap();
    let cfg = ServerConfig {
        data_dir: data_dir.to_path_buf(),
        server_name: "Test Archive".into(),
        ..Default::default()
    };
    let state = AppState::new(core, cfg, "0.1.0");
    let app = build_router(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), handle)
}

fn subsonic_token_params(username: &str, password: &str, salt: &str) -> String {
    let mut hasher = Md5::new();
    hasher.update(password.as_bytes());
    hasher.update(salt.as_bytes());
    let token = hex::encode(hasher.finalize());
    format!("u={username}&t={token}&s={salt}&v=1.16.1&c=SymfoniumTest&f=json")
}

#[tokio::test]
async fn v01_standalone_release_check() {
    let tmp = TempDir::new().unwrap();
    let data_dir = tmp.path().join("data");
    let rap_dir = tmp.path().join("music_rap");
    let jp_dir = tmp.path().join("music_jp");
    std::fs::create_dir_all(&rap_dir).unwrap();
    std::fs::create_dir_all(&jp_dir).unwrap();

    // Create two albums with Cyrillic and Japanese tags plus folder cover art
    let rap_album_dir = rap_dir.join("Skriptonit").join("Dom");
    std::fs::create_dir_all(&rap_album_dir).unwrap();
    generate_cover_png(&rap_album_dir.join("cover.png"));
    generate_audio_fixture(
        &rap_album_dir.join("01 - Priton.flac"),
        "Притон",
        "Скриптонит",
        "Дом с нормальными явлениями",
        "1",
        "2015",
        "Hip-Hop",
        440,
    );
    generate_audio_fixture(
        &rap_album_dir.join("02 - Vecherinka.flac"),
        "Вечеринка",
        "Скриптонит",
        "Дом с нормальными явлениями",
        "2",
        "2015",
        "Hip-Hop",
        520,
    );

    let jp_album_dir = jp_dir.join("Hikaru").join("FirstLove");
    std::fs::create_dir_all(&jp_album_dir).unwrap();
    generate_cover_png(&jp_album_dir.join("cover.png"));
    generate_audio_fixture(
        &jp_album_dir.join("01 - Tokyo.flac"),
        "東京の夜",
        "宇多田ヒカル",
        "First Love",
        "1",
        "1999",
        "J-Pop",
        660,
    );

    let client = Client::new();
    let (base, server_handle) = spawn_server(&data_dir).await;

    // 1. Setup first admin & verify closed registration
    let status: Value = client
        .get(format!("{base}/api/v1/setup/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["needs_setup"], true);

    let admin_res: Value = client
        .post(format!("{base}/api/v1/setup/admin"))
        .json(&json!({
            "server_name": "Slava Archive",
            "username": "admin",
            "password": "admin-password-123"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let admin_token = admin_res["token"].as_str().unwrap().to_string();

    // Second setup call must fail (409)
    let dup_setup = client
        .post(format!("{base}/api/v1/setup/admin"))
        .json(&json!({
            "username": "intruder",
            "password": "password-123"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(dup_setup.status(), 409);

    // 2. Create two external libraries & scan synchronously
    let lib_rap: Value = client
        .post(format!("{base}/api/v1/libraries"))
        .bearer_auth(&admin_token)
        .json(&json!({ "name": "Russian Rap", "kind": "external", "root_path": rap_dir }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let lib_rap_id = lib_rap["library"]["id"].as_str().unwrap().to_string();

    let lib_jp: Value = client
        .post(format!("{base}/api/v1/libraries"))
        .bearer_auth(&admin_token)
        .json(&json!({ "name": "Japanese", "kind": "external", "root_path": jp_dir }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let lib_jp_id = lib_jp["library"]["id"].as_str().unwrap().to_string();

    let scan_rap: Value = client
        .post(format!("{base}/api/v1/libraries/{lib_rap_id}/scan?sync=true"))
        .bearer_auth(&admin_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(scan_rap["job"]["status"], "completed");
    assert_eq!(scan_rap["job"]["tracks_added"], 2);

    let scan_jp: Value = client
        .post(format!("{base}/api/v1/libraries/{lib_jp_id}/scan?sync=true"))
        .bearer_auth(&admin_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(scan_jp["job"]["status"], "completed");
    assert_eq!(scan_jp["job"]["tracks_added"], 1);

    // 3. Create restricted listener with access ONLY to Russian Rap
    let listener_res = client
        .post(format!("{base}/api/v1/users"))
        .bearer_auth(&admin_token)
        .json(&json!({
            "username": "listener1",
            "password": "listener-pass",
            "role": "listener",
            "library_ids": [lib_rap_id]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(listener_res.status(), 201);

    // 4. Subsonic API checks (MD5 token + salt auth)
    let admin_sub = subsonic_token_params("admin", "admin-password-123", "salt42");
    let listener_sub = subsonic_token_params("listener1", "listener-pass", "salt99");

    // Ping (JSON & XML)
    let ping: Value = client
        .get(format!("{base}/rest/ping.view?{listener_sub}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ping["subsonic-response"]["status"], "ok");
    assert_eq!(ping["subsonic-response"]["openSubsonic"], true);

    let ping_xml = client
        .get(format!(
            "{base}/rest/ping?u=listener1&p=enc:{}&v=1.16.1&c=Feishin",
            hex::encode("listener-pass")
        ))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(ping_xml.contains("status=\"ok\""));

    // Search Cyrillic & Latin transliteration as listener1
    let search_ru: Value = client
        .get(format!("{base}/rest/search3?{listener_sub}&query=skriptonit"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let songs = search_ru["subsonic-response"]["searchResult3"]["song"]
        .as_array()
        .unwrap();
    assert_eq!(songs.len(), 2);
    let track1_id = songs[0]["id"].as_str().unwrap().to_string();
    let album1_id = songs[0]["albumId"].as_str().unwrap().to_string();
    let cover1_id = songs[0]["coverArt"].as_str().unwrap().to_string();

    // Admin searches Japanese track; listener1 must NOT see it or access it by direct ID!
    let search_jp_admin: Value = client
        .get(format!("{base}/rest/search3?{admin_sub}&query=東京"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let jp_songs = search_jp_admin["subsonic-response"]["searchResult3"]["song"]
        .as_array()
        .unwrap();
    assert_eq!(jp_songs.len(), 1);
    let jp_track_id = jp_songs[0]["id"].as_str().unwrap().to_string();

    let search_jp_listener: Value = client
        .get(format!("{base}/rest/search3?{listener_sub}&query=東京"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        search_jp_listener["subsonic-response"]["searchResult3"]["song"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // Direct ID access to restricted Japanese track must fail!
    let denied_song: Value = client
        .get(format!("{base}/rest/getSong?{listener_sub}&id={jp_track_id}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(denied_song["subsonic-response"]["status"], "failed");

    // 5. Artwork (original and resized)
    let art_resp = client
        .get(format!("{base}/rest/getCoverArt?{listener_sub}&id={cover1_id}&size=128"))
        .send()
        .await
        .unwrap();
    assert_eq!(art_resp.status(), 200);
    assert!(art_resp.bytes().await.unwrap().len() > 100);

    // 6. Direct stream with byte-range seek (206 Partial Content)
    let range_resp = client
        .get(format!("{base}/rest/stream?{listener_sub}&id={track1_id}"))
        .header("Range", "bytes=0-1023")
        .send()
        .await
        .unwrap();
    assert_eq!(range_resp.status(), 206);
    assert!(range_resp.headers().get("content-range").is_some());
    assert_eq!(range_resp.bytes().await.unwrap().len(), 1024);

    // 7. Transcoded stream via FFmpeg with timeOffset seek
    let tc_resp = client
        .get(format!(
            "{base}/rest/stream?{listener_sub}&id={track1_id}&format=mp3&maxBitRate=128&timeOffset=1"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(tc_resp.status(), 200);
    assert_eq!(tc_resp.headers().get("content-type").unwrap(), "audio/mpeg");
    let mp3_bytes = tc_resp.bytes().await.unwrap();
    assert!(mp3_bytes.len() > 500, "transcoded mp3 must be non-empty");

    // 8. Save playlist (with repeated track!), star a song, report a play (scrobble)
    let pl: Value = client
        .get(format!(
            "{base}/rest/createPlaylist?{listener_sub}&name=Roadtrip&songId={track1_id}&songId={track1_id}"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let pl_id = pl["subsonic-response"]["playlist"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        pl["subsonic-response"]["playlist"]["entry"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    let star_res: Value = client
        .get(format!(
            "{base}/rest/star?{listener_sub}&id={track1_id}&albumId={album1_id}"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(star_res["subsonic-response"]["status"], "ok");

    let scrobble_res: Value = client
        .get(format!(
            "{base}/rest/scrobble?{listener_sub}&id={track1_id}&submission=true"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(scrobble_res["subsonic-response"]["status"], "ok");

    // 9. Restart server, move a file inside the library, and rescan!
    server_handle.abort();
    let moved_dir = rap_dir.join("Skriptonit").join("Dom_Moved");
    std::fs::rename(&rap_album_dir, &moved_dir).unwrap();

    let (base2, server_handle2) = spawn_server(&data_dir).await;

    // Rescan after restart & move -> BLAKE3 reconciliation must keep stable track ID!
    let rescan: Value = client
        .post(format!("{base2}/api/v1/libraries/{lib_rap_id}/scan?sync=true"))
        .bearer_auth(&admin_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rescan["job"]["status"], "completed");
    assert_eq!(rescan["job"]["tracks_added"], 0, "moved files must reconcile, not duplicate");
    assert_eq!(rescan["job"]["tracks_updated"], 2);

    // Confirm playlist, favorites, and play history survived restart & rescan!
    let pl_after: Value = client
        .get(format!("{base2}/rest/getPlaylist?{listener_sub}&id={pl_id}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let entries = pl_after["subsonic-response"]["playlist"]["entry"]
        .as_array()
        .unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["id"], track1_id);

    let starred_after: Value = client
        .get(format!("{base2}/rest/getStarred2?{listener_sub}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        starred_after["subsonic-response"]["starred2"]["song"][0]["id"],
        track1_id
    );

    // Login as listener1 via Admin API and confirm play history survived
    let login_l1: Value = client
        .post(format!("{base2}/api/v1/auth/login"))
        .json(&json!({ "username": "listener1", "password": "listener-pass" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let l1_tok = login_l1["token"].as_str().unwrap();
    let hist: Value = client
        .get(format!("{base2}/api/v1/history"))
        .bearer_auth(l1_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(hist["plays"].as_array().unwrap().len(), 1);
    assert_eq!(hist["plays"][0]["track_id"], track1_id);

    server_handle2.abort();
}
