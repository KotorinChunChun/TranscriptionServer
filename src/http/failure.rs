//! 履歴画面に渡す分類。例外本文、ファイル名、実行コマンドは含めない。
use serde_json::Value;

pub(super) fn category(job: &Value) -> &'static str {
    if !matches!(job["status"].as_str(), Some("error" | "failed")) {
        return "none";
    }
    let message = job["error"].as_str().unwrap_or_default().to_lowercase();
    let contains = |words: &[&str]| words.iter().any(|word| message.contains(word));
    if message.starts_with("gpu試行:") && message.contains("cpu試行:") {
        "both_devices"
    } else if contains(&["リアルタイム枠は30秒以下"]) {
        "realtime_limit"
    } else if contains(&[
        "音声の長さ",
        "vad用wav",
        "invalid data found when processing input",
    ]) {
        "media"
    } else if contains(&[
        "モデルがありません",
        "モデルが見つかりません",
        "モデル未導入",
        "model not found",
    ]) {
        "model"
    } else if contains(&[
        "cuda out of memory",
        "cuda failed with error out of memory",
        "vram不足",
        "gpuメモリ不足",
    ]) {
        "gpu_memory"
    } else if contains(&["ffmpegがありません", "ffprobeがありません"]) {
        "ffmpeg"
    } else if contains(&[
        "speech.cppがありません",
        "whisperワーカーが終了",
        "実行プログラムが失敗",
    ]) {
        "runtime"
    } else if contains(&["タイムアウト", "timed out"]) {
        "timeout"
    } else {
        "unknown"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn history_returns_only_fixed_categories() {
        for (message, expected) in [
            (
                "GPU試行: CUDA out of memory; CPU試行: error",
                "both_devices",
            ),
            ("リアルタイム枠は30秒以下です。", "realtime_limit"),
            ("音声の長さ/処理範囲が不正です", "media"),
            ("選択したモデルが見つかりません。", "model"),
            ("CUDA out of memory", "gpu_memory"),
            ("FFprobeがありません", "ffmpeg"),
            ("speech.cppがありません", "runtime"),
            ("処理がタイムアウトしました", "timeout"),
            ("unknown synthetic input", "unknown"),
        ] {
            let job = json!({"status":"error","error":format!("{message} /private/test")});
            assert_eq!(category(&job), expected);
        }
        assert_eq!(category(&json!({"status":"failed"})), "unknown");
        assert_eq!(category(&json!({"status":"complete"})), "none");
    }
}
