const endpoint = '/api/admin/history';
const statusLabels = {
  uploading: '受信中', queued: '待機中', running: '処理中', complete: '完了',
  completed: '完了', failed: '失敗', error: '失敗', canceled: '取消', cancelled: '取消',
};
const $ = id => document.getElementById(id);
const element = (tag, text) => {
  const node = document.createElement(tag);
  node.textContent = text;
  return node;
};
const statusText = job => statusLabels[job.status] || job.status || '不明';
const modelText = job => [job.model, job.modelId !== job.model ? job.modelId : ''].filter(Boolean).join(' / ') || '不明';
const fileText = job => job.fileName || 'ファイル名なし';
const resultText = job => job.segmentCount ? `${job.segmentCount}区間` : '結果なし';
const dateText = value => value && Number.isFinite(Date.parse(value)) ? new Date(value).toLocaleString('ja-JP') : '';
const seconds = value => Number.isFinite(value) ? `${value.toFixed(1)}秒` : '';
const stamp = value => {
  const time = Math.max(0, Math.floor(value));
  return `${Math.floor(time / 60)}:${String(time % 60).padStart(2, '0')}`;
};

const active = job => ['uploading', 'queued', 'running'].includes(job.status);

export function progressLabel(job, state) {
  if (!active(job)) return statusText(job);
  const running = state?.status?.running?.find(row => row.id === job.id);
  if (!running) {
    const reason = state?.scheduling?.waiting?.[job.id];
    return reason ? `待機中（${reason}）` : statusText(job);
  }
  if (running.phase === 'preparing') return '準備中';
  if (running.phase === 'diarizing') return '話者分離中';
  if (running.phase !== 'transcribing') return '処理中';
  const start = running.rangeStart ?? 0;
  const end = running.rangeEnd ?? running.duration;
  const done = running.processedUntil;
  const phase = running.metadata?.diarizationStatus === 'running' ? '文字起こし・話者分離中' : '文字起こし中';
  if (!Number.isFinite(done) || !Number.isFinite(start) || done <= start) return phase;
  const bounded = Number.isFinite(end) && end > start;
  const elapsed = stamp((bounded ? Math.min(done, end) : done) - start);
  return bounded ? `${phase} ${elapsed} / ${stamp(end - start)}` : `${phase} ${elapsed}`;
}

const guidance = new Map([
  ['media', ['音声の形式・長さ・指定範囲を確認できません。', '入力を再生し、範囲を確認してから、必要に応じてWAV形式に変換して再送してください。']],
  ['realtime_limit', ['リアルタイム枠の上限は30秒です。', '依頼元からファイル処理で再送してください。']],
  ['model', ['指定したモデルが見つかりません。', 'モデルの導入状態を確認し、利用可能なモデルで再送してください。', 'model']],
  ['gpu_memory', ['GPUのメモリが不足しました。', '他の処理が終わってから再送するか、依頼元で選択できる場合はCPUをお試しください。']],
  ['both_devices', ['GPUとCPUの両方で処理に失敗しました。', '実行環境とモデルの状態を確認してください。', 'runtime']],
  ['ffmpeg', ['音声の読み込みに必要なプログラムが見つかりません。', 'FFmpegとFFprobeの導入状態を確認してください。', 'runtime']],
  ['runtime', ['実行プログラムを利用できないか、途中で終了しました。', '実行環境の点検結果と入力音声を確認してください。', 'runtime']],
  ['timeout', ['処理が制限時間を超えました。', '他の処理が終わってから短い範囲で再送してください。']],
  ['unknown', ['失敗の原因を特定できませんでした。', '入力音声とモデルの状態を確認し、再発時はジョブIDを管理者にお伝えください。']],
]);

export function bindHistory(api, revealSetup) {
  if (!['localhost', '[::1]'].includes(location.hostname) && !/^127(?:\.\d{1,3}){3}$/.test(location.hostname)) return;

  const dialog = $('jobHistory');
  const audioContainer = $('historyAudio');
  const transcript = $('historyTranscript');
  const more = $('moreHistoryText');
  let listRequest = 0;
  let detailRequest = 0;
  let offset = 0;
  let nextOffset = null;
  let selected = '';
  let shown = 0;
  let after = 0;
  let resultVersion = '';
  const rows = new Map();
  let updating = false;
  let currentState;
  let statusField;
  let pageLabel;

  function rowText(job) {
    return [dateText(job.createdAt), progressLabel(job, currentState), resultText(job)].filter(Boolean).join(' · ');
  }

  function showMetadata(job) {
    $('historyMetadata').replaceChildren();
    const values = [
      ['状態', progressLabel(job, currentState)], ['モデル', modelText(job)], ['エンジン', job.engine], ['実行環境', job.runtime],
      ['話者分離モデル', job.diarizationModel], ['実行デバイス', job.device], ['言語', job.language],
      ['クライアント', job.clientId], ['受付日時', dateText(job.createdAt)], ['終了日時', dateText(job.finishedAt)],
      ['音声の長さ', seconds(job.duration)], ['処理時間', seconds(job.runSeconds)], ['ジョブID', job.id],
    ];
    for (const [label, value] of values) {
      if (typeof value === 'string' && value) $('historyMetadata').append(element('dt', label), element('dd', value));
    }
    statusField = $('historyMetadata').children[1];
    statusField.setAttribute('aria-live', 'polite');
  }

  async function showFailure(job, request) {
    if (!['error', 'failed'].includes(job.status)) return;
    let kind;
    try {
      ({kind} = await api(`${endpoint}/${encodeURIComponent(job.id)}/failure`));
    } catch {
      // 旧サーバーや通信障害時も例外本文を表示しない。
    }
    if (request !== detailRequest || !dialog.open) return;
    const [reason, action, target] = guidance.get(kind) || guidance.get('unknown');
    const panel = $('historyFailure');
    panel.replaceChildren(element('strong', reason), element('p', action));
    if (target && revealSetup) {
      const model = target === 'model';
      const button = element('button', model ? '対象モデルを表示' : '実行環境を表示');
      button.type = 'button';
      button.onclick = () => {
        dialog.close();
        const id = model ? `${job.engine}/${job.modelId}` : kind === 'ffmpeg' ? 'ffmpeg' : undefined;
        revealSetup(target, id);
      };
      panel.append(button);
    }
    panel.hidden = false;
  }

  function clearDetail() {
    detailRequest++;
    statusField = null;
    selected = '';
    $('historyFailure').hidden = true;
    $('historyFailure').replaceChildren();
    const media = audioContainer.querySelector('audio, video');
    if (media) {
      media.pause();
      media.removeAttribute('src');
      media.load();
    }
    audioContainer.replaceChildren();
    transcript.replaceChildren();
    $('historyMetadata').replaceChildren();
    $('historyTextStatus').textContent = '';
    $('historyResult').hidden = true;
    more.hidden = true;
  }

  async function loadText(request) {
    more.disabled = true;
    try {
      const page = await api(`${endpoint}/${encodeURIComponent(selected)}/segments?after=${after}`);
      if (request !== detailRequest) return;
      const version = `${page.revision}/${page.resultGeneration}`;
      if (after && resultVersion !== version) {
        transcript.replaceChildren();
        after = shown = 0;
        return await loadText(request);
      }
      resultVersion = version;
      for (const row of page.segments) {
        const item = element('li', '');
        const labels = [Number.isFinite(row.start) ? stamp(row.start) : '', row.speaker].filter(Boolean);
        if (labels.length) item.append(element('span', labels.join(' · ')));
        if (row.text) item.append(element('div', row.text));
        transcript.append(item);
      }
      shown += page.segments.length;
      after = page.next;
      $('historyTextStatus').textContent = shown ? `${shown} / ${Math.max(shown, page.total || 0)}区間` : '認識結果はまだありません。';
      more.hidden = !page.segments.length || shown >= page.total;
    } catch (error) {
      if (request === detailRequest) $('historyTextStatus').textContent = error.message;
    } finally {
      if (request === detailRequest) more.disabled = false;
    }
  }

  async function openJob(id, moveFocus) {
    clearDetail();
    selected = id;
    const request = detailRequest;
    after = shown = 0;
    resultVersion = '';
    for (const button of $('historyJobs').querySelectorAll('button')) {
      button.setAttribute('aria-pressed', String(button.dataset.id === id));
    }
    $('historySelection').textContent = 'ジョブを読み込んでいます…';
    try {
      const job = await api(`${endpoint}/${encodeURIComponent(id)}`);
      if (request !== detailRequest) return;
      $('historySelection').textContent = '';
      $('historyFileName').textContent = fileText(job);
      showMetadata(job);
      if (job.media) {
        const media = document.createElement(job.media.type.startsWith('video/') ? 'video' : 'audio');
        media.controls = true;
        media.preload = 'none';
        media.setAttribute('aria-label', '入力音声');
        const message = element('p', '入力音声を再生できませんでした。');
        message.hidden = true;
        media.addEventListener('error', () => { message.hidden = false; });
        media.src = job.media.path;
        audioContainer.append(media, message);
      } else {
        audioContainer.append(element('p', '再生できる入力音声がありません。'));
      }
      $('historyResult').hidden = false;
      if (moveFocus) $('historyFileName').focus();
      $('historyTextStatus').textContent = '認識結果を読み込んでいます…';
      await Promise.all([loadText(request), showFailure(job, request)]);
    } catch (error) {
      if (request === detailRequest) $('historySelection').textContent = error.message;
    }
  }

  async function loadPage(start, stayOnSelection = false) {
    const request = ++listRequest;
    const current = stayOnSelection ? selected : '';
    clearDetail();
    const list = $('historyJobs');
    rows.clear();
    list.replaceChildren();
    $('historySelection').textContent = '';
    $('historyStatus').textContent = '読み込んでいます…';
    $('olderJobs').disabled = $('newerJobs').disabled = true;
    try {
      const page = await api(`${endpoint}?offset=${start}`);
      if (request !== listRequest) return;
      if (!page.jobs.length && start && page.total) return await loadPage(0);
      offset = page.offset;
      nextOffset = page.nextOffset;
      $('olderJobs').hidden = offset === 0;
      $('newerJobs').hidden = nextOffset === null;
      $('historyStatus').textContent = page.total ? `${offset + 1}–${offset + page.jobs.length}件 / 全${page.total}件` : '処理履歴はありません。';
      pageLabel = $('historyStatus').textContent;
      for (const job of page.jobs) {
        const item = element('li', '');
        const button = element('button', '');
        button.type = 'button';
        button.dataset.id = job.id;
        button.setAttribute('aria-pressed', 'false');
        const line = element('span', rowText(job));
        rows.set(job.id, {job, line});
        button.append(
          element('strong', fileText(job)),
          line,
          element('span', [modelText(job), job.clientId].filter(Boolean).join(' · ')),
        );
        button.onclick = () => openJob(job.id, true);
        item.append(button);
        list.append(item);
      }
      const job = page.jobs.find(job => job.id === current);
      if (job) await openJob(job.id, false);
      else if (page.jobs.length) $('historySelection').textContent = 'ジョブを選択してください。';
    } catch (error) {
      if (request === listRequest) $('historyStatus').textContent = error.message;
    } finally {
      if (request === listRequest) $('olderJobs').disabled = $('newerJobs').disabled = false;
    }
  }

  $('openHistory').hidden = false;
  $('openHistory').onclick = () => {
    dialog.showModal();
    loadPage(0);
  };
  $('closeHistory').onclick = () => dialog.close();
  dialog.addEventListener('close', () => {
    listRequest++;
    rows.clear();
    clearDetail();
    $('historyJobs').replaceChildren();
  });
  $('reloadHistory').onclick = () => loadPage(offset, true);
  $('olderJobs').onclick = () => loadPage(Math.max(0, offset - 25));
  $('newerJobs').onclick = () => loadPage(nextOffset);
  more.onclick = () => loadText(detailRequest);

  // 管理画面の更新周期を共用し、再生要素と既読の本文はそのまま残す。
  return async state => {
    currentState = state;
    const request = listRequest;
    const visible = () => request === listRequest && dialog.open && !document.hidden;
    if (updating || !visible() || !Array.from(rows.values()).some(row => active(row.job))) return;
    updating = true;
    try {
      const page = await api(`${endpoint}?offset=${offset}`);
      if (!visible()) return;
      const jobs = new Map(page.jobs.map(job => [job.id, job]));
      $('historyStatus').textContent = pageLabel;
      for (const [id, row] of rows) {
        if (!active(row.job)) continue;
        // 新規受付で表示ページから外れた場合も、対象をIDで追跡する。
        const job = jobs.get(id) ?? await api(`${endpoint}/${encodeURIComponent(id)}`);
        if (!visible()) return;
        const label = rowText(job);
        if (row.line.textContent !== label) row.line.textContent = label;
        if (id === selected && statusField) {
          const progress = progressLabel(job, currentState);
          if (statusField.textContent !== progress) statusField.textContent = progress;
          if (!active(job)) {
            const detail = detailRequest;
            const final = jobs.has(id) ? await api(`${endpoint}/${encodeURIComponent(id)}`) : job;
            if (!visible()) return;
            if (detail === detailRequest) {
              showMetadata(final);
              await showFailure(final, detail);
              if (detail !== detailRequest || !visible()) return;
              if (more.disabled) continue;
              if (!shown && final.segmentCount) await loadText(detail);
              else if (shown < final.segmentCount) more.hidden = false;
            }
          }
        }
        row.job = job;
      }
    } catch {
      if (visible()) $('historyStatus').textContent = '進捗を取得できません。自動で再確認します。';
    } finally {
      updating = false;
    }
  };
}
