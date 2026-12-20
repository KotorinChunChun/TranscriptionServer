use super::{
    ApiError, App, HISTORY, err, history_job_path, json_response,
    media::{media_link, mime, send_file},
    number,
};
use axum::{http::StatusCode, response::Response};
use serde_json::{Value, json};
use std::collections::HashMap;

fn history_summary(job: &Value) -> Value {
    let metadata = &job["metadata"];
    json!({
        "id": job["id"], "createdAt": job["createdAt"], "fileName": job["fileName"],
        "clientId": job["clientId"], "workload": job["workload"], "status": job["status"],
        "task": job["task"], "segmentCount": job["segmentCount"], "engine": job["engine"],
        "modelId": job["modelId"].as_str().or_else(|| metadata["modelId"].as_str()),
        "model": metadata["model"],
    })
}

pub(super) async fn job_history(
    app: &App,
    path: &str,
    range: Option<String>,
    qs: &HashMap<String, String>,
) -> std::result::Result<Response, ApiError> {
    if path == HISTORY {
        let mut page = app.store.page(25, number(qs, "offset", 0)?, None, None)?;
        page["jobs"] = page["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(history_summary)
            .collect();
        return Ok(json_response(page));
    }
    let Some((id, action)) = history_job_path(path) else {
        return Err(err(StatusCode::NOT_FOUND, "処理履歴が見つかりません。"));
    };
    if action == "segments" {
        return Ok(json_response(app.store.segments(
            id,
            number(qs, "after", 0)? as u64,
            200,
        )?));
    }
    let job = app.store.get(id)?;
    let source = app.store.dir.join(id).join("source.media");
    let filename = job["fileName"].as_str().unwrap_or("");
    let content_type = match mime(filename) {
        kind if kind.starts_with("audio/") || kind.starts_with("video/") => kind,
        _ => "application/octet-stream",
    };
    let can_play = job["status"] != "uploading"
        && job["metadata"]["mediaRemoved"] != true
        && tokio::fs::metadata(&source)
            .await
            .is_ok_and(|m| m.is_file() && m.len() > 0);
    match action {
        "" => {
            let metadata = &job["metadata"];
            let mut result = history_summary(&job);
            result["duration"] = job["duration"].clone();
            result["finishedAt"] = metadata["finishedAt"].clone();
            result["runSeconds"] = metadata["runSeconds"].clone();
            result["language"] = metadata["language"].clone();
            result["diarizationModel"] = metadata["diarizationModel"].clone();
            result["runtime"] = metadata["runtime"].clone();
            result["device"] = metadata["actualDevice"]
                .as_str()
                .or_else(|| metadata["executionDevice"].as_str())
                .into();
            if can_play {
                let (media_path, _) = media_link(app, id, true);
                result["media"] = json!({"path":media_path,"type":content_type});
            }
            Ok(json_response(result))
        }
        "media" if can_play => send_file(&source, range, Some(content_type)).await,
        "media" => Err(err(StatusCode::NOT_FOUND, "入力音声が保存されていません。")),
        _ => Err(err(StatusCode::NOT_FOUND, "処理履歴が見つかりません。")),
    }
}
