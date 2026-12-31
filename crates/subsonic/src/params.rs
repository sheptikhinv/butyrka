use std::collections::HashMap;

use axum::body::Bytes;
use axum::http::Uri;

#[derive(Debug, Clone, Default)]
pub struct SubsonicParams {
    values: HashMap<String, Vec<String>>,
}

impl SubsonicParams {
    pub fn from_uri_and_body(uri: &Uri, content_type: Option<&str>, body: &Bytes) -> Self {
        let mut values: HashMap<String, Vec<String>> = HashMap::new();

        if let Some(q) = uri.query() {
            parse_urlencoded_into(q.as_bytes(), &mut values);
        }

        let is_form = content_type
            .map(|ct| ct.to_lowercase().contains("application/x-www-form-urlencoded"))
            .unwrap_or(false);
        if is_form || (!body.is_empty() && content_type.is_none()) {
            parse_urlencoded_into(body, &mut values);
        }

        Self { values }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values
            .get(key)
            .and_then(|v| v.first())
            .map(String::as_str)
    }

    pub fn get_all(&self, key: &str) -> Vec<String> {
        self.values.get(key).cloned().unwrap_or_default()
    }

    pub fn get_i64(&self, key: &str) -> Option<i64> {
        self.get(key).and_then(|s| s.parse::<i64>().ok())
    }

    pub fn get_u32(&self, key: &str) -> Option<u32> {
        self.get(key).and_then(|s| s.parse::<u32>().ok())
    }

    pub fn get_bool(&self, key: &str) -> Option<bool> {
        self.get(key).map(|s| matches!(s.to_lowercase().as_str(), "true" | "1" | "yes"))
    }

    pub fn format(&self) -> ResponseFormat {
        match self.get("f").map(str::to_lowercase).as_deref() {
            Some("json") => ResponseFormat::Json,
            Some("jsonp") => ResponseFormat::Jsonp(
                self.get("callback").unwrap_or("callback").to_string(),
            ),
            _ => ResponseFormat::Xml,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResponseFormat {
    Xml,
    Json,
    Jsonp(String),
}

fn parse_urlencoded_into(raw: &[u8], map: &mut HashMap<String, Vec<String>>) {
    let text = String::from_utf8_lossy(raw);
    for pair in text.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (percent_decode(k), percent_decode(v)),
            None => (percent_decode(pair), String::new()),
        };
        if !k.is_empty() {
            map.entry(k).or_default().push(v);
        }
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex_str = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(b) = u8::from_str_radix(hex_str, 16) {
                    out.push(b);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
