use std::net::SocketAddr;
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
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("sine=frequency={freq_hz}:duration=2"),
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
        .expect("ffmpeg required");
    assert!(status.success());
}

async fn spawn_server_on(
    data_dir: &Path,
    name: &str,
    bind_addr: &str,
    cache_max_bytes: u64,
) -> (String, SocketAddr, tokio::task::JoinHandle<()>) {
    let db = Database::connect(&data_dir.join("butyrka.db")).await.unwrap();
    db.run_migrations().await.unwrap();
    let core = CoreContext::initialize(db, data_dir.to_path_buf(), name, 2, 1)
        .await
        .unwrap();

    let listener = TcpListener::bind(bind_addr).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}");

    let cfg = ServerConfig {
        data_dir: data_dir.to_path_buf(),
        server_name: name.into(),
        public_url: Some(base_url.clone()),
        allow_insecure_federation_http: true,
        federation_cache_max_bytes: cache_max_bytes,
        ..Default::default()
    };
    let state = AppState::new(core, cfg, "0.2.0");
    let app = build_router(state);
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base_url, addr, handle)
}

fn subsonic_params(username: &str, password: &str) -> String {
    let salt = "fedsalt";
    let mut hasher = Md5::new();
    hasher.update(password.as_bytes());
    hasher.update(salt.as_bytes());
    let token = hex::encode(hasher.finalize());
    format!("u={username}&t={token}&s={salt}&v=1.16.1&c=SymfoniumFed&f=json")
}

#[tokio::test]
async fn v02_trusted_federation_release_check() {
    let tmp = TempDir::new().unwrap();
    let data_a = tmp.path().join("data_a");
    let data_b = tmp.path().join("data_b");
    let music_a = tmp.path().join("music_a");
    let music_b = tmp.path().join("music_b");
    std::fs::create_dir_all(&music_a).unwrap();
    std::fs::create_dir_all(&music_b).unwrap();

    // Server A owns Russian Rap; Server B owns Japanese City Pop
    generate_audio(
        &music_a.join("01 - Priton.flac"),
        "Притон",
        "Скриптонит",
        "Дом",
        "1",
        "2015",
        "Rap",
        440,
    );
    generate_audio(
        &music_b.join("01 - Night Train.flac"),
        "Night Train",
        "Yuki Ensemble",
        "Pacific",
        "1",
        "1978",
        "City Pop",
        580,
    );

    let client = Client::builder().no_proxy().build().unwrap();

    let (base_a, addr_a, handle_a) = spawn_server_on(&data_a, "Slava Archive", "127.0.0.1:0", 0).await;
    let (base_b, _addr_b, handle_b) =
        spawn_server_on(&data_b, "Yuki Archive", "127.0.0.1:0", 50 * 1024 * 1024).await;

    // 1. Setup admins & scan local libraries on both servers
    let tok_a = client
        .post(format!("{base_a}/api/v1/setup/admin"))
        .json(&json!({ "username": "admin_a", "password": "password-a" }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    let tok_b = client
        .post(format!("{base_b}/api/v1/setup/admin"))
        .json(&json!({ "username": "admin_b", "password": "password-b" }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    let lib_a_id = client
        .post(format!("{base_a}/api/v1/libraries"))
        .bearer_auth(&tok_a)
        .json(&json!({ "name": "Russian Rap", "kind": "external", "root_path": music_a }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["library"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let lib_b_id = client
        .post(format!("{base_b}/api/v1/libraries"))
        .bearer_auth(&tok_b)
        .json(&json!({ "name": "City Pop", "kind": "external", "root_path": music_b }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["library"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    client
        .post(format!("{base_a}/api/v1/libraries/{lib_a_id}/scan?sync=true"))
        .bearer_auth(&tok_a)
        .send()
        .await
        .unwrap();
    client
        .post(format!("{base_b}/api/v1/libraries/{lib_b_id}/scan?sync=true"))
        .bearer_auth(&tok_b)
        .send()
        .await
        .unwrap();

    // 2. Server A creates single-use invitation offering Russian Rap with bounded caching
    let inv_res: Value = client
        .post(format!("{base_a}/api/v1/federation/invitations"))
        .bearer_auth(&tok_a)
        .json(&json!({
            "offers": [{ "library_id": lib_a_id, "cache": "bounded" }],
            "ttl_secs": 900
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let invite_token = inv_res["token"].as_str().unwrap().to_string();
    assert!(invite_token.starts_with("bty1."));

    // Preview on Server B without dialing A
    let preview: Value = client
        .post(format!("{base_b}/api/v1/federation/invitations/preview"))
        .bearer_auth(&tok_b)
        .json(&json!({ "token": invite_token }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(preview["issuer"]["name"], "Slava Archive");
    assert_eq!(preview["offers"][0]["cache"], "bounded");

    // 3. Server B accepts invitation and reciprocally shares City Pop (cache: deny)
    let accept_res = client
        .post(format!("{base_b}/api/v1/federation/invitations/accept"))
        .bearer_auth(&tok_b)
        .json(&json!({
            "token": invite_token,
            "reciprocal": [{ "library_id": lib_b_id, "cache": "deny" }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(accept_res.status(), 201);
    let peer_b: Value = accept_res.json().await.unwrap();
    let conn_id = peer_b["peer"]["connection_id"].as_str().unwrap().to_string();

    // Single-use check: re-accepting the same token must fail!
    let replay_accept = client
        .post(format!("{base_b}/api/v1/federation/invitations/accept"))
        .bearer_auth(&tok_b)
        .json(&json!({ "token": invite_token }))
        .send()
        .await
        .unwrap();
    assert!(!replay_accept.status().is_success());

    // Fetch remote library ID on Server B and verify non-transitivity (B CANNOT re-share A's library!)
    let peers_b: Value = client
        .get(format!("{base_b}/api/v1/federation/peers"))
        .bearer_auth(&tok_b)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let remote_lib_on_b = peers_b["peers"][0]["inbound_grants"][0]["local_library_id"]
        .as_str()
        .unwrap()
        .to_string();
    let grant_a_to_b = peers_b["peers"][0]["inbound_grants"][0]["grant_id"]
        .as_str()
        .unwrap()
        .to_string();

    let reshare_attempt = client
        .post(format!("{base_b}/api/v1/federation/invitations"))
        .bearer_auth(&tok_b)
        .json(&json!({ "offers": [{ "library_id": remote_lib_on_b, "cache": "deny" }] }))
        .send()
        .await
        .unwrap();
    assert_eq!(reshare_attempt.status(), 403, "remote libraries must never be re-shared");

    // 4. Home listener on Server B (no account on Server A!) browses, searches & plays mixed playlist
    let create_home_user = client
        .post(format!("{base_b}/api/v1/users"))
        .bearer_auth(&tok_b)
        .json(&json!({
            "username": "yuki_home",
            "password": "home-password",
            "role": "listener",
            "library_ids": [lib_b_id, remote_lib_on_b]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(create_home_user.status(), 201);

    let sub_b = subsonic_params("yuki_home", "home-password");

    // Search Russian Rap track (from A) and City Pop track (from B) locally on Server B!
    let search_rap: Value = client
        .get(format!("{base_b}/rest/search3?{sub_b}&query=skriptonit"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let rap_songs = search_rap["subsonic-response"]["searchResult3"]["song"]
        .as_array()
        .unwrap();
    assert_eq!(rap_songs.len(), 1);
    let remote_track_local_id = rap_songs[0]["id"].as_str().unwrap().to_string();

    let search_jp: Value = client
        .get(format!("{base_b}/rest/search3?{sub_b}&query=Night"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let jp_songs = search_jp["subsonic-response"]["searchResult3"]["song"]
        .as_array()
        .unwrap();
    assert_eq!(jp_songs.len(), 1);
    let local_track_id = jp_songs[0]["id"].as_str().unwrap().to_string();

    // Mixed playlist combining local + peer tracks!
    let pl: Value = client
        .get(format!(
            "{base_b}/rest/createPlaylist?{sub_b}&name=MixedFriends&songId={local_track_id}&songId={remote_track_local_id}"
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

    // 5. Proxied playback + byte-range seek + bounded cache fill & hit!
    let range_resp = client
        .get(format!("{base_b}/rest/stream?{sub_b}&id={remote_track_local_id}"))
        .header("Range", "bytes=0-1023")
        .send()
        .await
        .unwrap();
    assert_eq!(range_resp.status(), 206);
    assert_eq!(range_resp.headers().get("x-butyrka-delivery").unwrap(), "proxied");
    assert_eq!(range_resp.bytes().await.unwrap().len(), 1024);

    // Second request for the same range hits bounded cache (after verifying grant with origin A!)
    let cached_resp = client
        .get(format!("{base_b}/rest/stream?{sub_b}&id={remote_track_local_id}"))
        .header("Range", "bytes=0-1023")
        .send()
        .await
        .unwrap();
    assert_eq!(cached_resp.status(), 206);
    assert_eq!(cached_resp.headers().get("x-butyrka-delivery").unwrap(), "cached");
    assert_eq!(cached_resp.bytes().await.unwrap().len(), 1024);

    // 6. Peer outage & recovery: stop Server A -> cached playback MUST fail (strict v0.2 default!), playlist survives
    handle_a.abort();
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;

    let outage_resp = client
        .get(format!("{base_b}/rest/stream?{sub_b}&id={remote_track_local_id}"))
        .header("Range", "bytes=0-1023")
        .send()
        .await
        .unwrap();
    let outage_text = outage_resp.text().await.unwrap();
    assert!(
        outage_text.contains("failed"),
        "cached playback must fail when origin cannot verify grant: {outage_text}"
    );

    // Restart Server A on the exact same address -> playback recovers!
    let (_base_a2, _addr_a2, handle_a2) =
        spawn_server_on(&data_a, "Slava Archive", &addr_a.to_string(), 0).await;

    let recovered = client
        .get(format!("{base_b}/rest/stream?{sub_b}&id={remote_track_local_id}"))
        .header("Range", "bytes=0-1023")
        .send()
        .await
        .unwrap();
    assert_eq!(recovered.status(), 206);
    assert_eq!(recovered.headers().get("x-butyrka-delivery").unwrap(), "cached");

    // 7. Incremental sync: add a second track on A, rescan A, sync B!
    generate_audio(
        &music_a.join("02 - Vecherinka.flac"),
        "Вечеринка",
        "Скриптонит",
        "Дом",
        "2",
        "2015",
        "Rap",
        510,
    );
    client
        .post(format!("{base_a}/api/v1/libraries/{lib_a_id}/scan?sync=true"))
        .bearer_auth(&tok_a)
        .send()
        .await
        .unwrap();
    client
        .post(format!("{base_b}/api/v1/federation/peers/{conn_id}/sync"))
        .bearer_auth(&tok_b)
        .send()
        .await
        .unwrap();

    let search_rap2: Value = client
        .get(format!("{base_b}/rest/search3?{sub_b}&query=Вечеринка"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        search_rap2["subsonic-response"]["searchResult3"]["song"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // 8. Revoke A -> B grant! Confirm B hides catalog, clears cache, blocks playback, while B -> A stays intact!
    let revoke_res: Value = client
        .delete(format!(
            "{base_a}/api/v1/federation/peers/{conn_id}/grants/{grant_a_to_b}"
        ))
        .bearer_auth(&tok_a)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(revoke_res["revoked"], true);
    assert_eq!(revoke_res["peer_notified"], true);

    // Remote track is now hidden from search on B and cannot stream (even cached!)
    let search_after_revoke: Value = client
        .get(format!("{base_b}/rest/search3?{sub_b}&query=skriptonit"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        search_after_revoke["subsonic-response"]["searchResult3"]["song"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    let play_after_revoke = client
        .get(format!("{base_b}/rest/stream?{sub_b}&id={remote_track_local_id}"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(play_after_revoke.contains("failed"));

    // Verify cache was purged on B
    let cache_stats: Value = client
        .get(format!("{base_b}/api/v1/federation/cache"))
        .bearer_auth(&tok_b)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cache_stats["used_bytes"], 0);

    // Verify opposite direction (B -> A City Pop) STILL works on A!
    client
        .post(format!("{base_a}/api/v1/federation/peers/{conn_id}/sync"))
        .bearer_auth(&tok_a)
        .send()
        .await
        .unwrap();
    let sub_a = subsonic_params("admin_a", "password-a");
    let search_on_a: Value = client
        .get(format!("{base_a}/rest/search3?{sub_a}&query=Night"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        search_on_a["subsonic-response"]["searchResult3"]["song"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Verify mixed playlist on B still exists and keeps local track playable
    let pl_after: Value = client
        .get(format!("{base_b}/rest/getPlaylist?{sub_b}&id={pl_id}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pl_after["subsonic-response"]["status"], "ok");

    handle_a2.abort();
    handle_b.abort();
}
