use axum::body::Body;
use axum::http::{header, Response, StatusCode};
use serde_json::{json, Map, Value};

use butyrka_core::catalog::{AlbumWithCounts, ArtistWithCounts};
use butyrka_core::userdata::PlaylistSummary;
use butyrka_db::models::{TrackView, UserRow};

use crate::params::ResponseFormat;

pub const SUBSONIC_API_VERSION: &str = "1.16.1";

#[derive(Debug, Clone)]
pub struct XmlNode {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub text: Option<String>,
    pub children: Vec<XmlNode>,
}

impl XmlNode {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            attrs: Vec::new(),
            text: None,
            children: Vec::new(),
        }
    }

    pub fn attr(mut self, k: impl Into<String>, v: impl ToString) -> Self {
        self.attrs.push((k.into(), v.to_string()));
        self
    }

    pub fn opt_attr<T: ToString>(mut self, k: impl Into<String>, v: Option<T>) -> Self {
        if let Some(val) = v {
            self.attrs.push((k.into(), val.to_string()));
        }
        self
    }

    pub fn text(mut self, t: impl Into<String>) -> Self {
        self.text = Some(t.into());
        self
    }

    pub fn child(mut self, node: XmlNode) -> Self {
        self.children.push(node);
        self
    }

    pub fn render(&self, out: &mut String) {
        out.push('<');
        out.push_str(&self.name);
        for (k, v) in &self.attrs {
            out.push(' ');
            out.push_str(k);
            out.push_str("=\"");
            escape_xml_attr(v, out);
            out.push('"');
        }
        if self.children.is_empty() && self.text.is_none() {
            out.push_str("/>");
            return;
        }
        out.push('>');
        if let Some(ref t) = self.text {
            escape_xml_text(t, out);
        }
        for c in &self.children {
            c.render(out);
        }
        out.push_str("</");
        out.push_str(&self.name);
        out.push('>');
    }
}

fn escape_xml_attr(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
}

fn escape_xml_text(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

pub fn subsonic_ok(
    format: &ResponseFormat,
    server_version: &str,
    json_payload: Option<(&str, Value)>,
    xml_child: Option<XmlNode>,
) -> Response<Body> {
    match format {
        ResponseFormat::Json => {
            let mut inner = Map::new();
            inner.insert("status".into(), json!("ok"));
            inner.insert("version".into(), json!(SUBSONIC_API_VERSION));
            inner.insert("type".into(), json!("butyrka"));
            inner.insert("serverVersion".into(), json!(server_version));
            inner.insert("openSubsonic".into(), json!(true));
            if let Some((k, v)) = json_payload {
                inner.insert(k.to_string(), v);
            }
            let body = serde_json::to_string(&json!({ "subsonic-response": Value::Object(inner) }))
                .unwrap_or_default();
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
                .body(Body::from(body))
                .unwrap()
        }
        ResponseFormat::Jsonp(cb) => {
            let mut inner = Map::new();
            inner.insert("status".into(), json!("ok"));
            inner.insert("version".into(), json!(SUBSONIC_API_VERSION));
            inner.insert("type".into(), json!("butyrka"));
            inner.insert("serverVersion".into(), json!(server_version));
            inner.insert("openSubsonic".into(), json!(true));
            if let Some((k, v)) = json_payload {
                inner.insert(k.to_string(), v);
            }
            let raw = serde_json::to_string(&json!({ "subsonic-response": Value::Object(inner) }))
                .unwrap_or_default();
            let body = format!("{cb}({raw});");
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/javascript; charset=utf-8")
                .body(Body::from(body))
                .unwrap()
        }
        ResponseFormat::Xml => {
            let mut root = XmlNode::new("subsonic-response")
                .attr("xmlns", "http://subsonic.org/restapi")
                .attr("status", "ok")
                .attr("version", SUBSONIC_API_VERSION)
                .attr("type", "butyrka")
                .attr("serverVersion", server_version)
                .attr("openSubsonic", "true");
            if let Some(child) = xml_child {
                root = root.child(child);
            }
            let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
            root.render(&mut out);
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
                .body(Body::from(out))
                .unwrap()
        }
    }
}

pub fn subsonic_error(
    format: &ResponseFormat,
    server_version: &str,
    code: u32,
    message: &str,
) -> Response<Body> {
    let err_json = json!({ "code": code, "message": message });
    let err_xml = XmlNode::new("error")
        .attr("code", code)
        .attr("message", message);

    match format {
        ResponseFormat::Json => {
            let body = serde_json::to_string(&json!({
                "subsonic-response": {
                    "status": "failed",
                    "version": SUBSONIC_API_VERSION,
                    "type": "butyrka",
                    "serverVersion": server_version,
                    "openSubsonic": true,
                    "error": err_json,
                }
            }))
            .unwrap_or_default();
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
                .body(Body::from(body))
                .unwrap()
        }
        ResponseFormat::Jsonp(cb) => {
            let raw = serde_json::to_string(&json!({
                "subsonic-response": {
                    "status": "failed",
                    "version": SUBSONIC_API_VERSION,
                    "type": "butyrka",
                    "serverVersion": server_version,
                    "openSubsonic": true,
                    "error": err_json,
                }
            }))
            .unwrap_or_default();
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/javascript; charset=utf-8")
                .body(Body::from(format!("{cb}({raw});")))
                .unwrap()
        }
        ResponseFormat::Xml => {
            let root = XmlNode::new("subsonic-response")
                .attr("xmlns", "http://subsonic.org/restapi")
                .attr("status", "failed")
                .attr("version", SUBSONIC_API_VERSION)
                .attr("type", "butyrka")
                .attr("serverVersion", server_version)
                .attr("openSubsonic", "true")
                .child(err_xml);
            let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
            root.render(&mut out);
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
                .body(Body::from(out))
                .unwrap()
        }
    }
}

pub fn song_json(track: &TrackView) -> Value {
    let duration_secs = (track.duration_ms / 1000).max(0);
    let suffix = track.container.as_deref().unwrap_or("mp3");
    let content_type = track.mime_type.as_deref().unwrap_or("audio/mpeg");
    let mut obj = Map::new();
    obj.insert("id".into(), json!(track.id));
    if let Some(ref album_id) = track.album_id {
        obj.insert("parent".into(), json!(album_id));
        obj.insert("albumId".into(), json!(album_id));
    }
    if let Some(ref artist_id) = track.artist_id {
        obj.insert("artistId".into(), json!(artist_id));
    }
    obj.insert("isDir".into(), json!(false));
    obj.insert("title".into(), json!(track.title));
    obj.insert("album".into(), json!(track.album_title));
    obj.insert("artist".into(), json!(track.artist_name));
    if let Some(tr) = track.track_number {
        obj.insert("track".into(), json!(tr));
    }
    if let Some(disc) = track.disc_number {
        obj.insert("discNumber".into(), json!(disc));
    }
    if let Some(year) = track.year {
        obj.insert("year".into(), json!(year));
    }
    if let Some(ref genre) = track.genre {
        obj.insert("genre".into(), json!(genre));
    }
    if let Some(ref cover) = track.cover_art_id {
        obj.insert("coverArt".into(), json!(cover));
    }
    obj.insert("size".into(), json!(track.file_size.unwrap_or(0)));
    obj.insert("contentType".into(), json!(content_type));
    obj.insert("suffix".into(), json!(suffix));
    obj.insert("duration".into(), json!(duration_secs));
    if let Some(br) = track.bitrate_kbps {
        obj.insert("bitRate".into(), json!(br));
    }
    if let Some(sr) = track.sample_rate {
        obj.insert("samplingRate".into(), json!(sr));
    }
    if let Some(ch) = track.channels {
        obj.insert("channelCount".into(), json!(ch));
    }
    if let Some(ref path) = track.relative_path {
        obj.insert("path".into(), json!(path));
    }
    obj.insert("type".into(), json!("music"));
    obj.insert("isVideo".into(), json!(false));
    obj.insert("created".into(), json!(track.created_at));
    if let Some(ref mbid) = track.musicbrainz_recording_id {
        obj.insert("musicBrainzId".into(), json!(mbid));
    }
    Value::Object(obj)
}

pub fn song_xml(tag_name: &str, track: &TrackView) -> XmlNode {
    let duration_secs = (track.duration_ms / 1000).max(0);
    let suffix = track.container.as_deref().unwrap_or("mp3");
    let content_type = track.mime_type.as_deref().unwrap_or("audio/mpeg");
    XmlNode::new(tag_name)
        .attr("id", &track.id)
        .opt_attr("parent", track.album_id.as_deref())
        .opt_attr("albumId", track.album_id.as_deref())
        .opt_attr("artistId", track.artist_id.as_deref())
        .attr("isDir", "false")
        .attr("title", &track.title)
        .attr("album", &track.album_title)
        .attr("artist", &track.artist_name)
        .opt_attr("track", track.track_number)
        .opt_attr("discNumber", track.disc_number)
        .opt_attr("year", track.year)
        .opt_attr("genre", track.genre.as_deref())
        .opt_attr("coverArt", track.cover_art_id.as_deref())
        .attr("size", track.file_size.unwrap_or(0))
        .attr("contentType", content_type)
        .attr("suffix", suffix)
        .attr("duration", duration_secs)
        .opt_attr("bitRate", track.bitrate_kbps)
        .opt_attr("samplingRate", track.sample_rate)
        .opt_attr("channelCount", track.channels)
        .opt_attr("path", track.relative_path.as_deref())
        .attr("type", "music")
        .attr("isVideo", "false")
        .attr("created", &track.created_at)
}

pub fn album_json(a: &AlbumWithCounts) -> Value {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(a.album.id));
    obj.insert("name".into(), json!(a.album.title));
    obj.insert("title".into(), json!(a.album.title));
    obj.insert("artist".into(), json!(a.album.album_artist_name));
    if let Some(ref aid) = a.album.album_artist_id {
        obj.insert("artistId".into(), json!(aid));
    }
    if let Some(ref cov) = a.album.cover_art_id {
        obj.insert("coverArt".into(), json!(cov));
    }
    obj.insert("songCount".into(), json!(a.song_count));
    obj.insert("duration".into(), json!((a.duration_ms / 1000).max(0)));
    obj.insert("created".into(), json!(a.album.created_at));
    if let Some(y) = a.album.year {
        obj.insert("year".into(), json!(y));
    }
    if let Some(ref g) = a.album.genre {
        obj.insert("genre".into(), json!(g));
    }
    Value::Object(obj)
}

pub fn album_xml(tag_name: &str, a: &AlbumWithCounts) -> XmlNode {
    XmlNode::new(tag_name)
        .attr("id", &a.album.id)
        .attr("name", &a.album.title)
        .attr("title", &a.album.title)
        .attr("artist", &a.album.album_artist_name)
        .opt_attr("artistId", a.album.album_artist_id.as_deref())
        .opt_attr("coverArt", a.album.cover_art_id.as_deref())
        .attr("songCount", a.song_count)
        .attr("duration", (a.duration_ms / 1000).max(0))
        .attr("created", &a.album.created_at)
        .opt_attr("year", a.album.year)
        .opt_attr("genre", a.album.genre.as_deref())
}

pub fn artist_json(a: &ArtistWithCounts) -> Value {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(a.artist.id));
    obj.insert("name".into(), json!(a.artist.name));
    obj.insert("albumCount".into(), json!(a.album_count));
    if let Some(ref cov) = a.artist.cover_art_id {
        obj.insert("coverArt".into(), json!(cov));
    }
    Value::Object(obj)
}

pub fn artist_xml(a: &ArtistWithCounts) -> XmlNode {
    XmlNode::new("artist")
        .attr("id", &a.artist.id)
        .attr("name", &a.artist.name)
        .attr("albumCount", a.album_count)
        .opt_attr("coverArt", a.artist.cover_art_id.as_deref())
}

pub fn playlist_summary_json(p: &PlaylistSummary) -> Value {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(p.playlist.id));
    obj.insert("name".into(), json!(p.playlist.name));
    if let Some(ref c) = p.playlist.comment {
        obj.insert("comment".into(), json!(c));
    }
    obj.insert("owner".into(), json!(p.owner_username));
    obj.insert("public".into(), json!(p.playlist.is_public));
    obj.insert("songCount".into(), json!(p.song_count));
    obj.insert("duration".into(), json!((p.duration_ms / 1000).max(0)));
    obj.insert("created".into(), json!(p.playlist.created_at));
    obj.insert("changed".into(), json!(p.playlist.updated_at));
    Value::Object(obj)
}

pub fn playlist_summary_xml(p: &PlaylistSummary) -> XmlNode {
    XmlNode::new("playlist")
        .attr("id", &p.playlist.id)
        .attr("name", &p.playlist.name)
        .opt_attr("comment", p.playlist.comment.as_deref())
        .attr("owner", &p.owner_username)
        .attr("public", p.playlist.is_public)
        .attr("songCount", p.song_count)
        .attr("duration", (p.duration_ms / 1000).max(0))
        .attr("created", &p.playlist.created_at)
        .attr("changed", &p.playlist.updated_at)
}

pub fn user_json(user: &UserRow) -> Value {
    json!({
        "username": user.username,
        "email": user.email.clone().unwrap_or_default(),
        "scrobblingEnabled": true,
        "adminRole": user.is_admin(),
        "settingsRole": user.is_admin(),
        "downloadRole": true,
        "uploadRole": user.is_admin() || user.role == "curator",
        "playlistRole": true,
        "coverArtRole": user.is_admin() || user.role == "curator",
        "commentRole": false,
        "podcastRole": false,
        "streamRole": true,
        "jukeboxRole": false,
        "shareRole": false,
        "videoConversionRole": false,
    })
}

pub fn user_xml(user: &UserRow) -> XmlNode {
    XmlNode::new("user")
        .attr("username", &user.username)
        .attr("email", user.email.as_deref().unwrap_or(""))
        .attr("scrobblingEnabled", "true")
        .attr("adminRole", user.is_admin())
        .attr("settingsRole", user.is_admin())
        .attr("downloadRole", "true")
        .attr("uploadRole", user.is_admin() || user.role == "curator")
        .attr("playlistRole", "true")
        .attr("coverArtRole", user.is_admin() || user.role == "curator")
        .attr("streamRole", "true")
}
