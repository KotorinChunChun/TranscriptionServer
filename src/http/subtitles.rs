use super::json_response;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

pub(super) fn timestamp(value: f64, comma: bool) -> String {
    let n = (value.max(0.) * 1000.).round() as u64;
    format!(
        "{:02}:{:02}:{:02}{}{:03}",
        n / 3600000,
        (n / 60000) % 60,
        (n / 1000) % 60,
        if comma { ',' } else { '.' },
        n % 1000
    )
}
pub(super) fn render(job: &Value, segments: &[Value], format: &str) -> Response {
    let text = segments
        .iter()
        .filter_map(|s| s["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if format == "text" {
        return (
            [("content-type", "text/plain; charset=utf-8")],
            format!("{text}\n"),
        )
            .into_response();
    }
    if matches!(format, "srt" | "vtt") {
        let mut text = if format == "vtt" {
            "WEBVTT\n\n".to_string()
        } else {
            String::new()
        };
        for (i, s) in segments.iter().enumerate() {
            text.push_str(&format!(
                "{}\n{} --> {}\n{}\n\n",
                i + 1,
                timestamp(s["start"].as_f64().unwrap(), format == "srt"),
                timestamp(s["end"].as_f64().unwrap(), format == "srt"),
                s["text"].as_str().unwrap_or("")
            ))
        }
        return (
            [(
                "content-type",
                if format == "vtt" {
                    "text/vtt; charset=utf-8"
                } else {
                    "application/x-subrip; charset=utf-8"
                },
            )],
            text,
        )
            .into_response();
    }
    let rows = segments
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut row = json!({"id":i,"start":s["start"],"end":s["end"],"text":s["text"]});
            if format == "verbose_json" {
                for key in [
                    "avg_logprob",
                    "compression_ratio",
                    "no_speech_prob",
                    "seek",
                    "temperature",
                    "tokens",
                ] {
                    if let Some(value) = s.get(key) {
                        row[key] = value.clone();
                    }
                }
            }
            if format == "diarized_json" {
                row["id"] = i.to_string().into();
                row["type"] = "transcript.text.segment".into();
                row["speaker"] = s["speaker"].clone()
            }
            row
        })
        .collect::<Vec<_>>();
    let mut payload = json!({"text":text,"x_meeting":{"jobId":job["id"],"timestampType":job["metadata"]["timestampType"],"processingMethod":job["device"]}});
    if format == "verbose_json" {
        payload["task"] = "transcribe".into();
        if let Some(language) = crate::recognition::response_language(job) {
            payload["language"] = language.into();
        }
        payload["duration"] = (job["rangeEnd"].as_f64().unwrap_or(0.)
            - job["rangeStart"].as_f64().unwrap_or(0.))
        .into();
        payload["segments"] = json!(rows)
    } else if format == "diarized_json" {
        payload["segments"] = json!(rows);
        payload["task"] = "transcribe".into();
        payload["duration"] = (job["rangeEnd"].as_f64().unwrap_or(0.)
            - job["rangeStart"].as_f64().unwrap_or(0.))
        .into();
    }
    json_response(payload)
}
