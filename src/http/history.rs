use super::{
    ApiError, App, HISTORY, err, history_job_path, json_response,
    media::{media_link, mime, send_file},
    number,
};
use axum::{http::StatusCode, response::Response};
use serde_json::{Value, json};
use std::collections::HashMap;

fn filters(q: &HashMap<String, String>) -> Result<crate::store::HistoryFilter<'_>, ApiError> {
    use chrono::{Local, NaiveDate, SecondsFormat, TimeZone};
    let invalid = || err(StatusCode::BAD_REQUEST, "履歴の条件を確認してください。");
    let day = |name: &str, end: bool| -> Result<Option<String>, ApiError> {
        let Some(s) = q.get(name) else {
            return Ok(None);
        };
        let date = NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| invalid())?;
        if date.to_string() != *s {
            return Err(invalid());
        }
        let d = if end {
            date.succ_opt().ok_or_else(invalid)?
        } else {
            date
        };
        let time = Local
            .from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap())
            .earliest()
            .ok_or_else(invalid)?;
        Ok(Some(
            time.to_utc().to_rfc3339_opts(SecondsFormat::Millis, true),
        ))
    };
    let cursor = |name: &str| {
        q.get(name)
            .map(|s| {
                s.split_once('|')
                    .filter(|(t, id)| {
                        super::id_valid(id) && chrono::DateTime::parse_from_rfc3339(t).is_ok()
                    })
                    .ok_or_else(invalid)
            })
            .transpose()
    };
    let states: &[&str] = match q.get("status").map(String::as_str) {
        None => &[],
        Some("active") => &["uploading", "queued", "running"],
        Some("complete" | "completed") => &["complete", "completed"],
        Some("error" | "failed") => &["error", "failed"],
        Some("cancelled" | "canceled") => &["cancelled", "canceled"],
        Some("uploading") => &["uploading"],
        Some("queued") => &["queued"],
        Some("running") => &["running"],
        Some("interrupted") => &["interrupted"],
        _ => return Err(invalid()),
    };
    let start = day("from", false)?;
    let end = day("to", true)?;
    if matches!((&start,&end),(Some(a),Some(b)) if a>=b) {
        return Err(invalid());
    }
    Ok(crate::store::HistoryFilter {
        client: q.get("clientId").map(String::as_str),
        states,
        start,
        end,
        upper: cursor("upper")?,
        before: cursor("before")?,
    })
}

fn progress(summary: &mut Value, job: &Value) {
    for name in [
        "revision",
        "phase",
        "duration",
        "processedUntil",
        "rangeStart",
        "rangeEnd",
    ] {
        summary[name] = job[name].clone();
    }
    for name in [
        "waitSeconds",
        "runSeconds",
        "resultGeneration",
        "recoveryCount",
    ] {
        summary[name] = job["metadata"][name].clone();
    }
}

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
    let extended = qs.get("view").is_some_and(|v| v == "progress");
    if path == HISTORY && extended {
        let mut page = app.store.history_page(&filters(qs)?)?;
        for job in page["jobs"].as_array_mut().unwrap() {
            let mut summary = history_summary(job);
            progress(&mut summary, job);
            *job = summary;
        }
        return Ok(json_response(page));
    }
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
            if extended {
                progress(&mut result, &job);
            }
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
