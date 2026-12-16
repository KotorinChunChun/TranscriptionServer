use super::{ApiError, err, header, render};
use crate::{app::App, store::active};
use axum::{
    body::Body,
    extract::{FromRequest, Multipart, multipart::MultipartError},
    http::{Request, StatusCode},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};
use tokio::io::AsyncWriteExt;

const MAX_UPLOAD: u64 = 16 * 1024 * 1024 * 1024;
const UPLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(120);

struct UploadGuard {
    app: Arc<App>,
    id: String,
    accepted: bool,
    media_ready: bool,
}
impl UploadGuard {
    fn new(app: Arc<App>, id: String) -> Self {
        Self {
            app,
            id,
            accepted: false,
            media_ready: false,
        }
    }

    async fn enqueue(&mut self, digest: Sha256, bytes: u64) -> Result<Value, ApiError> {
        {
            let _gate = self.app.admission.lock().await;
            self.app
                .store
                .register_media(&self.id, &hex::encode(digest.finalize()), bytes)?;
        }
        self.media_ready = true;
        let job = self.app.enqueue(&self.id).await?;
        self.accepted = true;
        Ok(job)
    }
}

impl Drop for UploadGuard {
    fn drop(&mut self) {
        if !self.accepted {
            let _ = self.app.store.update(
                &self.id,
                json!({"status":"error","phase":"error","error":"音声の転送が完了しませんでした。",
                    "message":"転送状態を確認してください。"}),
            );
            if !self.media_ready {
                let _ =
                    std::fs::remove_file(self.app.store.dir.join(&self.id).join("source.media"));
            }
        }
    }
}
struct Incoming {
    path: PathBuf,
    app: Arc<App>,
}
impl Drop for Incoming {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        self.app
            .incoming
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}
fn upload_length(request: &Request<Body>, max: u64) -> std::result::Result<u64, ApiError> {
    if request.headers().contains_key("transfer-encoding")
        || request.headers().get_all("content-length").iter().count() != 1
    {
        return Err(err(
            StatusCode::LENGTH_REQUIRED,
            "Content-Lengthを指定してください。",
        ));
    }
    let length = header(request, "content-length")
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Content-Lengthが不正です。"))?;
    if length > max {
        return Err(err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "ファイルの容量上限を超えています。",
        ));
    }
    if length == 0 {
        return Err(err(StatusCode::BAD_REQUEST, "音声が空です。"));
    }
    Ok(length)
}
pub(super) async fn raw(
    app: Arc<App>,
    request: Request<Body>,
    qs: HashMap<String, String>,
) -> std::result::Result<Response, ApiError> {
    let length = upload_length(&request, MAX_UPLOAD)?;
    if fs2::available_space(&app.store.dir)? < length + 128 * 1024 * 1024 {
        return Err(err(
            StatusCode::INSUFFICIENT_STORAGE,
            "保存先の空き容量が不足しています。",
        ));
    }
    let job = app.create(&qs).await?;
    let id = job["id"].as_str().unwrap().to_string();
    let mut guard = UploadGuard::new(app.clone(), id.clone());
    let mut file = tokio::fs::File::create(app.store.dir.join(&id).join("source.media")).await?;
    let mut count = 0u64;
    let mut digest = Sha256::new();
    let mut stream = request.into_body().into_data_stream();
    while let Some(data) = tokio::time::timeout(UPLOAD_IDLE_TIMEOUT, stream.next())
        .await
        .map_err(|_| upload_timeout())?
    {
        let data = data.map_err(|_| err(StatusCode::BAD_REQUEST, "音声の転送が中断しました。"))?;
        count += data.len() as u64;
        if count > length || count > MAX_UPLOAD {
            return Err(err(
                StatusCode::PAYLOAD_TOO_LARGE,
                "音声の長さが指定値と一致しません。",
            ));
        }
        file.write_all(&data).await?;
        digest.update(&data);
    }
    if count != length {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "音声の転送が完了していません。",
        ));
    }
    file.sync_data().await?;
    drop(file);
    let job = guard.enqueue(digest, count).await?;
    Ok((StatusCode::CREATED, axum::Json(json!({"job":job}))).into_response())
}
fn upload_timeout() -> ApiError {
    err(StatusCode::REQUEST_TIMEOUT, "転送がタイムアウトしました。")
}

fn multipart_read_error(error: MultipartError, message: &str) -> ApiError {
    let mut causes = std::iter::successors(
        Some(&error as &(dyn std::error::Error + 'static)),
        |cause| cause.source(),
    );
    if causes.any(|cause| cause.is::<tokio::time::error::Elapsed>()) {
        upload_timeout()
    } else {
        err(StatusCode::BAD_REQUEST, message)
    }
}

pub(super) async fn multipart(app: Arc<App>, request: Request<Body>) -> Result<Response, ApiError> {
    multipart_with_timeout(app, request, UPLOAD_IDLE_TIMEOUT).await
}

async fn multipart_with_timeout(
    app: Arc<App>,
    request: Request<Body>,
    idle: Duration,
) -> Result<Response, ApiError> {
    let length = upload_length(&request, MAX_UPLOAD + 16 * 1024 * 1024)?;
    if fs2::available_space(&app.store.dir)? < length + 128 * 1024 * 1024 {
        return Err(err(
            StatusCode::INSUFFICIENT_STORAGE,
            "空き容量が不足しています。",
        ));
    }
    let incoming = {
        let _gate = app.admission.lock().await;
        if app.maintenance.load(std::sync::atomic::Ordering::Acquire)
            || app.draining.load(std::sync::atomic::Ordering::Acquire)
            || app.incoming.load(std::sync::atomic::Ordering::Acquire) >= 64
        {
            return Err(err(
                StatusCode::SERVICE_UNAVAILABLE,
                "更新中または転送数の上限です。",
            ));
        }
        app.incoming
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Incoming {
            path: app
                .store
                .dir
                .join(format!("incoming-{}.media", uuid::Uuid::new_v4().simple())),
            app: app.clone(),
        }
    };
    // Apply the deadline to each body read. Parsing a whole field can span
    // many reads, especially on slow connections.
    let request = request.map(|body| {
        Body::from_stream(futures_util::stream::try_unfold(
            body.into_data_stream(),
            move |mut stream| async move {
                let data = tokio::time::timeout(idle, stream.next())
                    .await?
                    .transpose()?;
                Ok::<_, axum::BoxError>(data.map(|data| (data, stream)))
            },
        ))
    });
    let mut form = Multipart::from_request(request, &())
        .await
        .map_err(|_| err(StatusCode::BAD_REQUEST, "multipartを指定してください。"))?;
    let mut fields = HashMap::new();
    let mut keywords = Vec::new();
    let mut name = None;
    let mut total = 0u64;
    let mut digest = Sha256::new();
    while let Some(mut field) = form
        .next_field()
        .await
        .map_err(|error| multipart_read_error(error, "multipart本文が不正です。"))?
    {
        let key = field.name().unwrap_or("").to_string();
        if key == "file" {
            if name.is_some() {
                return Err(err(StatusCode::BAD_REQUEST, "fileは1つ指定してください。"));
            }
            name = Some(field.file_name().unwrap_or("recording").to_string());
            let mut file = tokio::fs::File::create(&incoming.path).await?;
            while let Some(chunk) = field
                .chunk()
                .await
                .map_err(|error| multipart_read_error(error, "音声転送に失敗しました。"))?
            {
                total += chunk.len() as u64;
                if total > MAX_UPLOAD {
                    return Err(err(StatusCode::PAYLOAD_TOO_LARGE, "音声が大きすぎます。"));
                }
                file.write_all(&chunk).await?;
                digest.update(&chunk);
            }
            file.sync_data().await?;
        } else {
            if ![
                "model",
                "language",
                "response_format",
                "temperature",
                "prompt",
                "stream",
                "timestamp_granularities[]",
                "chunking_strategy",
                "diarize",
                "device",
                "keywords[]",
                "decoding",
            ]
            .contains(&key.as_str())
                || (fields.contains_key(&key) && key != "keywords[]")
                || field.file_name().is_some()
            {
                return Err(crate::recognition::invalid(
                    &key,
                    "未対応または重複した入力項目です。",
                )
                .into());
            }
            let mut raw = vec![];
            while let Some(chunk) = field
                .chunk()
                .await
                .map_err(|error| multipart_read_error(error, "入力項目が不正です。"))?
            {
                if raw.len() + chunk.len() > 8192 {
                    return Err(err(StatusCode::PAYLOAD_TOO_LARGE, "入力項目が長すぎます。"));
                }
                raw.extend_from_slice(&chunk)
            }
            let value = String::from_utf8(raw)
                .map_err(|_| err(StatusCode::BAD_REQUEST, "入力項目はUTF-8です。"))?;
            if key == "keywords[]" {
                keywords.push(value);
                if keywords.len() > 64 || keywords.iter().map(String::len).sum::<usize>() > 8192 {
                    return Err(crate::recognition::invalid(
                        "keywords",
                        "語句は64件・合計8192バイト以下です。",
                    )
                    .into());
                }
            } else {
                fields.insert(key, value);
            }
        }
    }
    let name = name.ok_or_else(|| err(StatusCode::BAD_REQUEST, "fileを指定してください。"))?;
    if total == 0 {
        return Err(err(StatusCode::BAD_REQUEST, "音声が空です。"));
    }
    let get = |key: &str, default: &str| fields.get(key).cloned().unwrap_or_else(|| default.into());
    let full = get("model", "");
    let (engine, model) = full
        .split_once('/')
        .filter(|(e, m)| !e.is_empty() && !m.is_empty())
        .ok_or_else(|| {
            err(
                StatusCode::BAD_REQUEST,
                "/v1/modelsが返したモデルIDを指定してください。",
            )
        })?;
    if engine == "diarization" {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "話者分離専用モデルはPOST /api/jobsから実行してください。",
        ));
    }
    let format = get("response_format", "json");
    if !matches!(
        format.as_str(),
        "json" | "verbose_json" | "diarized_json" | "text" | "srt" | "vtt"
    ) {
        return Err(crate::recognition::invalid(
            "response_format",
            "対応する結果形式を指定してください。",
        )
        .into());
    }
    let stream = match get("stream", "false").as_str() {
        "true" => true,
        "false" => false,
        _ => {
            return Err(crate::recognition::invalid(
                "stream",
                "trueまたはfalseを指定してください。",
            )
            .into());
        }
    };
    if stream && format != "json" {
        return Err(crate::recognition::unsupported("response_format").into());
    }
    if get("chunking_strategy", "auto") != "auto" {
        return Err(crate::recognition::unsupported("chunking_strategy").into());
    }
    if fields
        .get("timestamp_granularities[]")
        .is_some_and(|v| v != "segment" || format != "verbose_json")
    {
        return Err(crate::recognition::unsupported("timestamp_granularities[]").into());
    }
    let automatic_language = crate::recognition::runtime_capabilities(
        engine,
        &app.engines.lock().unwrap(),
    )["automaticLanguage"]
        == true;
    let mut qs = HashMap::from([
        ("engine".into(), engine.into()),
        ("model".into(), model.into()),
        ("name".into(), name),
        (
            "diarize".into(),
            if format == "diarized_json" {
                "true".into()
            } else {
                get("diarize", "false")
            },
        ),
        ("device".into(), get("device", "auto")),
        (
            "language".into(),
            get("language", if automatic_language { "auto" } else { "ja" }),
        ),
        ("clientId".into(), "openai-api".into()),
    ]);
    for key in ["prompt", "decoding", "temperature"] {
        if let Some(value) = fields.get(key) {
            qs.insert(key.into(), value.clone());
        }
    }
    if matches!(engine, "openai" | "compatible") && !fields.contains_key("language") {
        qs.remove("language");
    }
    if !keywords.is_empty() {
        qs.insert("keywords".into(), serde_json::to_string(&keywords).unwrap());
    }
    let job = app.create_admitted(&qs, true).await?;
    let id = job["id"].as_str().unwrap().to_string();
    let mut guard = UploadGuard::new(app.clone(), id.clone());
    tokio::fs::rename(&incoming.path, app.store.dir.join(&id).join("source.media")).await?;
    guard.enqueue(digest, total).await?;
    drop(incoming);
    if stream {
        return Ok(crate::streaming::sse(app, &id)?);
    }
    loop {
        // A graceful stop can complete while we wait. Return the saved result
        // if the job finished before the stop signal.
        let stopping = app.stop.is_cancelled();
        let job = app.store.get(&id)?;
        if !active(&job) {
            if job["status"] != "complete" {
                return Err(err(
                    StatusCode::BAD_GATEWAY,
                    job["error"]
                        .as_str()
                        .unwrap_or("音声処理が完了しませんでした。"),
                ));
            }
            let mut segments = vec![];
            let mut after = 0;
            loop {
                let page = app.store.segments(&id, after, 5000)?;
                let rows = page["segments"].as_array().unwrap();
                if rows.is_empty() {
                    break;
                }
                after = page["next"].as_u64().unwrap();
                segments.extend(rows.iter().cloned())
            }
            let mut response = render(&job, &segments, &format);
            response
                .headers_mut()
                .insert("x-meeting-job-id", id.parse().unwrap());
            return Ok(response);
        }
        if stopping {
            return Err(err(
                StatusCode::SERVICE_UNAVAILABLE,
                "サーバーを停止しています。",
            ));
        }
        tokio::select! {
            _ = app.stop.cancelled() => (),
            _ = tokio::time::sleep(Duration::from_millis(200)) => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Bytes;
    use std::{convert::Infallible, sync::atomic::Ordering};

    #[tokio::test]
    async fn multipart_body_timeout_cleans_up_an_abandoned_transfer() {
        let root = std::env::temp_dir().join(format!("tc-upload-idle-{}", uuid::Uuid::new_v4()));
        let app = App::new(crate::config::Runtime {
            config: crate::config::Config {
                data_dir: root.join("data"),
                ..Default::default()
            },
            root: root.clone(),
            home: root.join("settings"),
            installed: false,
            process_record: None,
            open: false,
        })
        .await
        .unwrap();

        let prefix = concat!(
            "--fixture\r\n",
            "Content-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\n",
            "\r\n",
            "synthetic audio bytes before an interrupted transfer",
        );
        let body = Body::from_stream(
            futures_util::stream::iter([Ok::<_, Infallible>(Bytes::from_static(
                prefix.as_bytes(),
            ))])
            .chain(futures_util::stream::pending()),
        );
        let request = Request::builder()
            .header("content-type", "multipart/form-data; boundary=fixture")
            .header("content-length", prefix.len() + 32)
            .body(body)
            .unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            multipart_with_timeout(app.clone(), request, Duration::from_millis(100)),
        )
        .await
        .unwrap();
        assert_eq!(result.unwrap_err().0, StatusCode::REQUEST_TIMEOUT);
        assert_eq!(app.incoming.load(Ordering::Acquire), 0);
        assert!(app.store.list(None, None).unwrap().is_empty());
        assert!(!app.store.dir.read_dir().unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("incoming-")
        }));
        app.stop.cancel();
        app.supervisor.terminate().unwrap();
        drop(app);
    }
}
