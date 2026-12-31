use std::path::Path;
use std::process::Command;

use reqwest::Client;
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::net::TcpListener;

use butyrka_core::managed::apply_import_job;
use butyrka_core::CoreContext;
use butyrka_db::Database;
use butyrka_server::app::{build_router, AppState};
use butyrka_server::config::ServerConfig;

#[allow(clippy::too_many_arguments)]
fn generate_audio(
    out_path: &Path,
    title: &str,
    artist: &str,
    album: &str,
    track: &str,
    year: &str,
    genre: &str,
    freq_hz: u32,
) {
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        &format!("sine=frequency={freq_hz}:duration=2"),
    ]);
    if !title.is_empty() {
        cmd.args(["-metadata", &format!("title={title}")]);
    }
    if !artist.is_empty() {
        cmd.args(["-metadata", &format!("artist={artist}")]);
        cmd.args(["-metadata", &format!("album_artist={artist}")]);
    }
    if !album.is_empty() {
        cmd.args(["-metadata", &format!("album={album}")]);
    }
    if !track.is_empty() {
        cmd.args(["-metadata", &format!("track={track}")]);
    }
    if !year.is_empty() {
        cmd.args(["-metadata", &format!("date={year}")]);
    }
    if !genre.is_empty() {
        cmd.args(["-metadata", &format!("genre={genre}")]);
    }
    let status = cmd.arg(out_path).status().expect("ffmpeg required");
    assert!(status.success());
}

fn build_multipart(fields: &[(&str, &str)], files: &[(&str, &str, Vec<u8>)]) -> (String, Vec<u8>) {
    let boundary = "----ButyrkaTestBoundary987654321";
    let mut body = Vec::new();
    for (name, val) in fields {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n{val}\r\n").as_bytes(),
        );
    }
    for (name, filename, bytes) in files {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!(
                "Content-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: audio/flac\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

#[tokio::test]
async fn v03_managed_libraries_release_check() {
    let tmp = TempDir::new().unwrap();
    let data_dir = tmp.path().join("data");
    let managed_root = tmp.path().join("managed_music");
    let inbox_dir = tmp.path().join("inbox");
    let staging_inputs = tmp.path().join("inputs");
    std::fs::create_dir_all(&managed_root).unwrap();
    std::fs::create_dir_all(&inbox_dir).unwrap();
    std::fs::create_dir_all(&staging_inputs).unwrap();

    let db = Database::connect(&data_dir.join("butyrka.db")).await.unwrap();
    db.run_migrations().await.unwrap();
    let core = CoreContext::initialize(db, data_dir.clone(), "Curated Archive", 2, 1)
        .await
        .unwrap();
    let cfg = ServerConfig {
        data_dir: data_dir.clone(),
        server_name: "Curated Archive".into(),
        ..Default::default()
    };
    let state = AppState::new(core.clone(), cfg, "0.3.0");
    let app = build_router(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = Client::builder().no_proxy().build().unwrap();

    // 1. Setup admin, managed library, curator & unrelated listener
    let admin_tok = client
        .post(format!("{base}/api/v1/setup/admin"))
        .json(&json!({ "username": "admin", "password": "admin-password" }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    let lib_res: Value = client
        .post(format!("{base}/api/v1/libraries"))
        .bearer_auth(&admin_tok)
        .json(&json!({
            "name": "Managed Vinyl",
            "kind": "managed",
            "root_path": managed_root
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let lib_id = lib_res["library"]["id"].as_str().unwrap().to_string();

    // Configure managed settings (enable Python metadata worker, opt-in tag writing OFF by default)
    let settings_res: Value = client
        .put(format!("{base}/api/v1/managed/libraries/{lib_id}/settings"))
        .bearer_auth(&admin_tok)
        .json(&json!({
            "inbox_path": inbox_dir,
            "path_template": "{album_artist}/{year} - {album}/{track} - {title}.{ext}",
            "write_tags": false,
            "enable_metadata_worker": true,
            "enable_chroma": false
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(settings_res["settings"]["enable_metadata_worker"], true);
    assert_eq!(settings_res["settings"]["write_tags"], false);

    // Create curator with curate permission on Managed Vinyl + unrelated listener
    let curator_create = client
        .post(format!("{base}/api/v1/users"))
        .bearer_auth(&admin_tok)
        .json(&json!({
            "username": "curator1",
            "password": "curator-password",
            "role": "curator",
            "library_ids": [lib_id]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(curator_create.status(), 201);

    client
        .post(format!("{base}/api/v1/users"))
        .bearer_auth(&admin_tok)
        .json(&json!({
            "username": "listener1",
            "password": "listener-password",
            "role": "listener",
            "library_ids": []
        }))
        .send()
        .await
        .unwrap();

    let curator_tok = client
        .post(format!("{base}/api/v1/auth/login"))
        .json(&json!({ "username": "curator1", "password": "curator-password" }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    let listener_tok = client
        .post(format!("{base}/api/v1/auth/login"))
        .json(&json!({ "username": "listener1", "password": "listener-password" }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    // Unrelated listener must be denied access to managed inbox
    let denied = client
        .get(format!("{base}/api/v1/managed/jobs"))
        .bearer_auth(&listener_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), 403);

    // 2. Import #1: Cleanly tagged album via web multipart upload by curator1
    let clean_track1 = staging_inputs.join("01 - Opening.flac");
    let clean_track2 = staging_inputs.join("02 - Night Train.flac");
    generate_audio(
        &clean_track1,
        "Opening",
        "Studio Ensemble",
        "Pacific",
        "1",
        "1978",
        "Jazz Fusion",
        440,
    );
    generate_audio(
        &clean_track2,
        "Night Train",
        "Studio Ensemble",
        "Pacific",
        "2",
        "1978",
        "Jazz Fusion",
        520,
    );

    let (ct1, body1) = build_multipart(
        &[("group_name", "Pacific 1978")],
        &[
            ("files", "01 - Opening.flac", std::fs::read(&clean_track1).unwrap()),
            ("files", "02 - Night Train.flac", std::fs::read(&clean_track2).unwrap()),
        ],
    );

    let upload1: Value = client
        .post(format!("{base}/api/v1/managed/libraries/{lib_id}/upload"))
        .bearer_auth(&curator_tok)
        .header("Content-Type", ct1)
        .body(body1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let job1_id = upload1["job"]["summary"]["id"].as_str().unwrap().to_string();
    assert_eq!(upload1["job"]["summary"]["status"], "needs_review");
    assert!(!upload1["job"]["candidates"].as_array().unwrap().is_empty());

    // Apply job1 -> verify organized files on disk AND originals still untouched!
    let apply1: Value = client
        .post(format!("{base}/api/v1/managed/jobs/{job1_id}/apply"))
        .bearer_auth(&curator_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(apply1["job"]["summary"]["status"], "published");
    let expected_file = managed_root.join("Studio Ensemble/1978 - Pacific/01 - Opening.flac");
    assert!(expected_file.is_file(), "organized file must exist at template path");
    // Original uploaded file in inbox must NOT be deleted!
    let orig_inbox_path = apply1["job"]["items"][0]["source_path"].as_str().unwrap();
    assert!(Path::new(orig_inbox_path).is_file(), "original inbox file must stay intact");

    // 3. Import #2: Duplicate upload (exact same bytes!) -> detected before publish, curator chooses prefer_existing
    let (ct_dup, body_dup) = build_multipart(
        &[],
        &[("files", "01 - Opening Copy.flac", std::fs::read(&clean_track1).unwrap())],
    );
    let upload_dup: Value = client
        .post(format!("{base}/api/v1/managed/libraries/{lib_id}/upload"))
        .bearer_auth(&curator_tok)
        .header("Content-Type", ct_dup)
        .body(body_dup)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let dup_job_id = upload_dup["job"]["summary"]["id"].as_str().unwrap().to_string();
    let dup_item_id = upload_dup["job"]["items"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(upload_dup["job"]["items"][0]["duplicate_kind"], "exact_hash");
    assert!(upload_dup["job"]["items"][0]["duplicate_track"].is_object());

    // Curator chooses "skip" on duplicate -> publish produces ZERO duplicate tracks!
    let dec_dup: Value = client
        .put(format!("{base}/api/v1/managed/jobs/{dup_job_id}/decision"))
        .bearer_auth(&curator_tok)
        .json(&json!({
            "decision_mode": "as_is",
            "items": [{ "item_id": dup_item_id, "duplicate_action": "skip" }]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dec_dup["job"]["items"][0]["duplicate_action"], "skip");

    client
        .post(format!("{base}/api/v1/managed/jobs/{dup_job_id}/apply"))
        .bearer_auth(&curator_tok)
        .send()
        .await
        .unwrap();

    // Verify still only 2 tracks total in Pacific album (no duplicate track published!)
    let search_pacific: Value = client
        .get(format!("{base}/api/v1/catalog/search?q=Pacific"))
        .bearer_auth(&curator_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(search_pacific["tracks"].as_array().unwrap().len(), 2);

    // 4. Import #3: Ambiguous release (missing tags / remaster) + interrupted import after files_placed + idempotent retry!
    let ambig_dir = inbox_dir.join("Ambiguous_Remaster_Edition");
    std::fs::create_dir_all(&ambig_dir).unwrap();
    generate_audio(
        &ambig_dir.join("01 - Mystery Remaster.flac"),
        "Mystery (Remaster)",
        "",
        "",
        "1",
        "",
        "",
        620,
    );

    let scan_res: Value = client
        .post(format!("{base}/api/v1/managed/libraries/{lib_id}/scan-inbox"))
        .bearer_auth(&curator_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ambig_job_id = scan_res["created_jobs"][0]["summary"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let ambig_candidates = scan_res["created_jobs"][0]["candidates"].as_array().unwrap();
    assert!(
        ambig_candidates.len() >= 2,
        "ambiguous release should yield multiple ranked candidates for review"
    );

    // Curator selects candidate #2 (or edits manually)
    let chosen_cand_id = ambig_candidates[1]["id"].as_str().unwrap().to_string();
    client
        .put(format!("{base}/api/v1/managed/jobs/{ambig_job_id}/decision"))
        .bearer_auth(&curator_tok)
        .json(&json!({
            "decision_mode": "candidate",
            "selected_candidate_id": chosen_cand_id,
            "items": []
        }))
        .send()
        .await
        .unwrap();

    // Simulate crash right after files_placed!
    let interrupted = apply_import_job(&core, &ambig_job_id, Some("files_placed")).await;
    assert!(interrupted.is_err());
    let mid_state: Value = client
        .get(format!("{base}/api/v1/managed/jobs/{ambig_job_id}"))
        .bearer_auth(&curator_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(mid_state["job"]["summary"]["status"], "failed");
    assert_eq!(mid_state["job"]["summary"]["apply_stage"], "files_placed");

    // Retry import as curator -> must reconcile placed file and publish ONCE with zero duplicates!
    let retry_res: Value = client
        .post(format!("{base}/api/v1/managed/jobs/{ambig_job_id}/apply"))
        .bearer_auth(&curator_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(retry_res["job"]["summary"]["status"], "published");
    assert_eq!(retry_res["job"]["summary"]["apply_stage"], "published");
    assert!(ambig_dir.join("01 - Mystery Remaster.flac").is_file(), "original must remain intact");

    // Verify exactly 1 published track for Mystery (not duplicated by retry!)
    let search_myst: Value = client
        .get(format!("{base}/api/v1/catalog/search?q=Mystery"))
        .bearer_auth(&curator_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(search_myst["tracks"].as_array().unwrap().len(), 1);
    let myst_track_id = search_myst["tracks"][0]["id"].as_str().unwrap().to_string();

    // 5. Curator metadata override survives rescan!
    let ov_res: Value = client
        .patch(format!("{base}/api/v1/catalog/tracks/{myst_track_id}/override"))
        .bearer_auth(&curator_tok)
        .json(&json!({ "title": "Curated Mystery Title", "year": 1984 }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_res["track"]["title"], "Curated Mystery Title");

    // Trigger rescan of managed library -> curator override must survive!
    client
        .post(format!("{base}/api/v1/libraries/{lib_id}/scan?sync=true"))
        .bearer_auth(&admin_tok)
        .send()
        .await
        .unwrap();
    let after_rescan: Value = client
        .get(format!("{base}/api/v1/catalog/tracks/{myst_track_id}"))
        .bearer_auth(&curator_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after_rescan["track"]["title"], "Curated Mystery Title");

    // Curator without delete_originals cannot delete originals!
    let del_denied = client
        .delete(format!("{base}/api/v1/managed/jobs/{ambig_job_id}/originals"))
        .bearer_auth(&curator_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(del_denied.status(), 403);

    handle.abort();
}

#[tokio::test]
async fn multi_artist_splitting_in_external_and_managed_libraries() {
    let dir = TempDir::new().unwrap();
    let data_dir = dir.path().join("data");
    let ext_root = dir.path().join("external");
    let managed_root = dir.path().join("managed");
    let inbox_dir = dir.path().join("inbox");
    std::fs::create_dir_all(&ext_root).unwrap();
    std::fs::create_dir_all(&managed_root).unwrap();
    std::fs::create_dir_all(&inbox_dir).unwrap();

    // External library track with semicolon-separated artists
    std::fs::create_dir_all(ext_root.join("Duo")).unwrap();
    let ext_file = ext_root.join("Duo/01 - Summer.flac");
    generate_audio(
        &ext_file,
        "Summer",
        "Host; slavagm",
        "Unreleased",
        "1",
        "2025",
        "Rap",
        440,
    );
    butyrka_media::write_tags(
        &ext_file,
        &butyrka_media::TagWriteSpec {
            title: Some("Summer".into()),
            artists: Some(vec!["Host".into(), "slavagm".into()]),
            album_artists: Some(vec!["Host".into(), "slavagm".into()]),
            album: Some("Unreleased".into()),
            track_number: Some(1),
            year: Some(2025),
            ..Default::default()
        },
    )
    .unwrap();

    // Managed inbox FLAC with multiple Vorbis ARTIST tags and ALBUMARTIST
    let inbox_release = inbox_dir.join("SLAANG");
    std::fs::create_dir_all(&inbox_release).unwrap();
    let inbox_track = inbox_release.join("02 - CULTURE.flac");
    generate_audio(
        &inbox_track,
        "CULTURE",
        "Aarne",
        "SLAANG",
        "2",
        "2025",
        "Hip-Hop/Rap",
        520,
    );
    butyrka_media::write_tags(
        &inbox_track,
        &butyrka_media::TagWriteSpec {
            title: Some("CULTURE".into()),
            artists: Some(vec!["Aarne".into(), "Markul".into(), "Toxi$".into()]),
            album_artists: Some(vec!["Aarne".into(), "Toxi$".into()]),
            album: Some("SLAANG".into()),
            track_number: Some(2),
            year: Some(2025),
            ..Default::default()
        },
    )
    .unwrap();

    let db = Database::connect(&data_dir.join("butyrka.db")).await.unwrap();
    db.run_migrations().await.unwrap();
    let core = CoreContext::initialize(db, data_dir.clone(), "Multi-Artist Test", 2, 1)
        .await
        .unwrap();
    let cfg = ServerConfig {
        data_dir: data_dir.clone(),
        server_name: "Multi-Artist Test".into(),
        ..Default::default()
    };
    let state = AppState::new(core.clone(), cfg, "0.3.0");
    let app = build_router(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let client = Client::builder().no_proxy().build().unwrap();

    let setup: Value = client
        .post(format!("{base}/api/v1/setup/admin"))
        .json(&json!({
            "username": "admin",
            "password": "password123"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let admin_tok = setup["token"].as_str().unwrap().to_string();

    // Create and scan external library
    let ext_lib: Value = client
        .post(format!("{base}/api/v1/libraries"))
        .bearer_auth(&admin_tok)
        .json(&json!({
            "name": "External",
            "kind": "external",
            "root_path": ext_root.to_string_lossy()
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ext_lib_id = ext_lib["library"]["id"].as_str().unwrap();
    client
        .post(format!("{base}/api/v1/libraries/{ext_lib_id}/scan?sync=true"))
        .bearer_auth(&admin_tok)
        .send()
        .await
        .unwrap();

    // Create managed library with write_tags = true and import SLAANG
    let mgd_lib: Value = client
        .post(format!("{base}/api/v1/libraries"))
        .bearer_auth(&admin_tok)
        .json(&json!({
            "name": "Managed",
            "kind": "managed",
            "root_path": managed_root.to_string_lossy()
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mgd_lib_id = mgd_lib["library"]["id"].as_str().unwrap();
    client
        .put(format!("{base}/api/v1/managed/libraries/{mgd_lib_id}/settings"))
        .bearer_auth(&admin_tok)
        .json(&json!({
            "inbox_path": inbox_dir.to_string_lossy(),
            "write_tags": true,
            "enable_metadata_worker": false
        }))
        .send()
        .await
        .unwrap();

    let scan_inbox: Value = client
        .post(format!("{base}/api/v1/managed/libraries/{mgd_lib_id}/scan-inbox"))
        .bearer_auth(&admin_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let job_id = scan_inbox["created_jobs"][0]["summary"]["id"]
        .as_str()
        .unwrap();
    let applied: Value = client
        .post(format!("{base}/api/v1/managed/jobs/{job_id}/apply"))
        .bearer_auth(&admin_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(applied["job"]["summary"]["status"], "published");

    // Verify placed FLAC preserved multi-valued Vorbis comments when write_tags = true
    let placed_rel = applied["job"]["items"][0]["dest_relative_path"]
        .as_str()
        .unwrap();
    let placed_meta = butyrka_media::probe_and_read_tags(&managed_root.join(placed_rel)).unwrap();
    assert_eq!(placed_meta.artists, vec!["Aarne", "Markul", "Toxi$"]);
    assert_eq!(placed_meta.album_artists, vec!["Aarne", "Toxi$"]);

    // Verify artist index has ONLY individual artists (no combined comma-joined rows!)
    let artists_res: Value = client
        .get(format!("{base}/api/v1/catalog/artists"))
        .bearer_auth(&admin_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let artists = artists_res["artists"].as_array().unwrap();
    let mut names: Vec<&str> = artists
        .iter()
        .map(|a| a["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, vec!["Aarne", "Host", "Markul", "Toxi$", "slavagm"]);

    // Every individual artist (including featured artist Markul and co-artist slavagm) has 1 album!
    for ar in artists {
        let name = ar["name"].as_str().unwrap();
        let id = ar["id"].as_str().unwrap();
        assert_eq!(ar["album_count"], 1, "expected 1 album for artist {name}");
        let detail: Value = client
            .get(format!("{base}/api/v1/catalog/artists/{id}"))
            .bearer_auth(&admin_tok)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            detail["albums"].as_array().unwrap().len(),
            1,
            "artist detail for {name} should list their album"
        );
    }

    // Triggering a rescan of the managed library must keep artists cleanly split!
    client
        .post(format!("{base}/api/v1/libraries/{mgd_lib_id}/scan?sync=true"))
        .bearer_auth(&admin_tok)
        .send()
        .await
        .unwrap();
    let artists_after: Value = client
        .get(format!("{base}/api/v1/catalog/artists"))
        .bearer_auth(&admin_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut names_after: Vec<&str> = artists_after["artists"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["name"].as_str().unwrap())
        .collect();
    names_after.sort();
    assert_eq!(
        names_after,
        vec!["Aarne", "Host", "Markul", "Toxi$", "slavagm"]
    );

    handle.abort();
}
