# ブラウザー内推論の検討資料

[モデル情報API](model-information.md)に戻る

`GET /api/models` の `modelInstalled`、`runtimeReady`、`available`、`processingMethods` は接続先サーバーの状態を示します。`referenceSpeed` は記載の測定環境での参考値です。ブラウザーで処理する場合は、利用端末で対応形式、メモリ、速度、精度を別途確認します。

以下は2026年11月14日時点の資料調査です。[v0.1.23のモデル定義（dist/model-metadata.json）](https://github.com/KotorinChunChun/TranscriptionServer/blob/d621ec0e3388820bbde6ec0b81c4359dc0759e77/dist/model-metadata.json)にある15モデルを対象とします。表には第三者の実行例や変換資料を含みます。本製品での実装や動作保証の判断には別途検証が必要です。難易度は組み込み時の目安です。採用時には参照先の対象モデルと版を再確認してください。

| モデル | 調査時の根拠 | 組み込み時の確認事項 | 難易度 |
| --- | --- | --- | --- |
| Whisper Tiny / Base / Small | それぞれのONNX版とTransformers.jsの利用例。[WebGPUガイド](https://huggingface.co/docs/transformers.js/main/guides/webgpu) · [Tiny](https://huggingface.co/Xenova/whisper-tiny) · [Base](https://huggingface.co/Xenova/whisper-base) · [Small](https://huggingface.co/Xenova/whisper-small) | ONNX版の選択、音声入力、字幕時刻 | 低～中 |
| Whisper Medium / Large v3 / Large v3 Turbo | 同系列のうち Large v3 と Large v3 Turbo のONNX変換例。この2資料ではMediumの実行例は未確認。[Large v3](https://huggingface.co/Xenova/whisper-large-v3) · [Large v3 Turbo](https://huggingface.co/onnx-community/whisper-large-v3-turbo) | 量子化、長い音声の分割、メモリ上限 | 中 |
| Silero VAD | legacy・v5・v6のONNXを扱う[ブラウザー向け実装](https://docs.vad.ricky0123.com/user-guide/browser/) | サーバー用モデルとブラウザー用モデルそれぞれの版、入力窓、閾値、状態の引き継ぎ | 低 |
| Nemotron 3.5 ASR Streaming 0.6B | 同じ0.6BストリーミングモデルのINT4 ONNXをWebGPUまたはWASMで実行する[第三者の例](https://github.com/People-11/Nemotron_Web) | 音声特徴量、復号、発話間の状態、日本語の精度 | 中 |
| Nemotron 3 Diarization | 同名モデルの[話者分離用ONNX版とブラウザー向け処理例](https://huggingface.co/NealCaren/Nemotron-3-Diarization-ONNX) | 話者番号の継続、話者区間と字幕の対応 | 中 |
| Qwen3-ASR 0.6B | 同じ0.6Bの[量子化GGUFを用いたWASMの実行報告](https://github.com/shabier/qwen3-asr.wasm)と[WebGPU向けONNX変換例](https://huggingface.co/goryodog/tokihisu-qwen3-asr-0.6b-webgpu) | 必要なGPU機能、音声の分割、時刻情報 | 中 |
| Qwen3-ASR 1.7B | 同じ1.7Bのブラウザー実行例は調査時に未確認。上の実行報告は0.6Bが対象 | 1.7B用の変換、端末ごとのメモリ測定 | 中～高 |
| Haas-ja-v1.0 | 同じモデルの[Pythonで検証されたCPU向けONNX変換](https://huggingface.co/kizuna-intelligence/Haas-ja-v1.0-OneCompression-ONNX) | ブラウザーでの演算対応、前処理と復号 | 高 |
| Parakeet TDT/CTC 0.6B 日本語 | [別版（TDT 0.6B v3）のブラウザー実装](https://github.com/ysdede/parakeet.js)と、[日本語版のLiteRT変換記録](https://huggingface.co/litert-community/parakeet-tdt_ctc-0.6b-ja/blob/main/README.md)。日本語版の5秒FP32構成には、Chromium上のLiteRT.jsとWebGPUで動作しなかった記録もある | 日本語語彙、TDTとCTCの違い、端末制約 | 高 |
| ReazonSpeech v2（NeMo版） | 参照先は別モデルの[k2-v2のONNX公開資料](https://research.reazon.jp/blog/2024-08-01-ReazonSpeech.html)。NeMo版のブラウザー実行例は調査時に未確認 | NeMo版の変換、復号、精度の比較 | 高 |
| Nemotron 3.5 Transcribe 30B-A4B | 同じモデルをブラウザーだけで実行した例は調査時に未確認。[ブラウザーの制約](https://onnxruntime.ai/docs/tutorials/web/large-models.html)はONNX Runtime Webの一般資料 | 約19GBのサーバー用重みとは別に、変換形式、作業領域、ブラウザーの制約を確認 | 非常に高い |

サーバー用のCTranslate2やGGUFファイルを使う場合は、組み込み先が対応する形式を確認してください。ONNX用の実装では、対応するモデルの取得や形式変換が必要になる場合があります。導入を検討するときは、配布条件、WebGPU / WASMの要件、初回取得量を確認し、同じ日本語音声で本文・時刻・処理時間を比較してください。
