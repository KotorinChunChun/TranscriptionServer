use super::{ApiError, App, HISTORY, err, history_job_path, history_path, job_path};
use crate::network::equal;
use axum::{
    body::Body,
    http::{HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use std::{collections::HashMap, path::Path};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

pub(super) fn mime(path: &str) -> &'static str {
    match Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "ogg" | "opus" => "audio/ogg",
        "vtt" => "text/vtt; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn byte_range(range: &str, size: u64) -> Option<(u64, u64)> {
    let last = size.checked_sub(1)?;
    let (left, right) = range.strip_prefix("bytes=")?.split_once('-')?;
    if left.is_empty() {
        let length = right.parse::<u64>().ok()?;
        return (length > 0).then_some((size.saturating_sub(length), last));
    }
    let start = left.parse::<u64>().ok()?;
    let end = if right.is_empty() {
        last
    } else {
        right.parse::<u64>().ok()?.min(last)
    };
    (start <= end).then_some((start, end))
}

#[test]
fn byte_ranges_clip_to_file_and_reject_empty_or_multiple_ranges() {
    assert_eq!(byte_range("bytes=2-50", 5), Some((2, 4)));
    assert_eq!(byte_range("bytes=1-", 5), Some((1, 4)));
    assert_eq!(byte_range("bytes=-2", 5), Some((3, 4)));
    assert_eq!(byte_range("bytes=-20", 5), Some((0, 4)));
    assert_eq!(byte_range("bytes=0-", 0), None);
    for raw in [
        "bytes=5-",
        "bytes=2-1",
        "bytes=-0",
        "bytes=0-1,3-4",
        "items=0-1",
    ] {
        assert_eq!(byte_range(raw, 5), None);
    }
}

pub(super) async fn send_file(
    path: &Path,
    requested_range: Option<String>,
    content: Option<&str>,
) -> std::result::Result<Response, ApiError> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|_| err(StatusCode::NOT_FOUND, "ファイルがありません。"))?;
    let size = file.metadata().await?.len();
    let (start, end, code) = match requested_range.as_deref() {
        None => (0, size.saturating_sub(1), StatusCode::OK),
        Some(range) => match byte_range(range, size) {
            Some((start, end)) => (start, end, StatusCode::PARTIAL_CONTENT),
            None => {
                let mut response = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
                response
                    .headers_mut()
                    .insert("content-range", format!("bytes */{size}").parse().unwrap());
                return Ok(response);
            }
        },
    };
    let length = if size == 0 { 0 } else { end - start + 1 };
    file.seek(std::io::SeekFrom::Start(start)).await?;
    let body = Body::from_stream(tokio_util::io::ReaderStream::new(file.take(length)));
    let mut response = (code, body).into_response();
    response
        .headers_mut()
        .insert("content-length", length.to_string().parse().unwrap());
    response.headers_mut().insert(
        "content-type",
        content
            .unwrap_or_else(|| mime(&path.to_string_lossy()))
            .parse()
            .unwrap(),
    );
    response
        .headers_mut()
        .insert("accept-ranges", HeaderValue::from_static("bytes"));
    if code == StatusCode::PARTIAL_CONTENT {
        response.headers_mut().insert(
            "content-range",
            format!("bytes {start}-{end}/{size}").parse().unwrap(),
        );
    }
    Ok(response)
}

const LINK_SECONDS: i64 = 43_200;
pub(super) fn media_link(app: &App, id: &str, history: bool) -> (String, Option<i64>) {
    let root = if history { HISTORY } else { "/api/jobs" };
    let mut path = format!("{root}/{id}/media");
    let expires = app.runtime.config.server.then(|| {
        let expires = chrono::Utc::now().timestamp() + LINK_SECONDS;
        let mac = signature(app, id, expires, history);
        path.push_str(&format!("?expires={expires}&signature={mac}"));
        expires
    });
    (path, expires)
}
pub(super) fn signature(app: &App, id: &str, expires: i64, history: bool) -> String {
    use hmac::{Hmac, Mac};
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(app.key.as_bytes())
        .expect("HMAC accepts any key length");
    let scope = if history {
        "transcription-history-media:v1"
    } else {
        "haas-meeting-media:v1"
    };
    mac.update(format!("{scope}\n{id}\n{expires}").as_bytes());
    hex::encode(mac.finalize().into_bytes())
}
pub(super) fn valid_media(app: &App, path: &str, query: &str) -> bool {
    let Some((id, "media")) = job_path(path).or_else(|| history_job_path(path)) else {
        return false;
    };
    let pairs = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect::<Vec<_>>();
    if pairs.len() != 2 {
        return false;
    }
    let params = pairs.into_iter().collect::<HashMap<_, _>>();
    let Some(expires) = params
        .get("expires")
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|n| {
            *n > chrono::Utc::now().timestamp()
                && *n <= chrono::Utc::now().timestamp() + LINK_SECONDS
        })
    else {
        return false;
    };
    params
        .get("signature")
        .is_some_and(|s| equal(s, &signature(app, id, expires, history_path(path))))
}
