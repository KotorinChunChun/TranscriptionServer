const endpoint = '/api/admin/history';
const statusLabels = {
  interrupted: '中断', uploading: '受信中', queued: '待機中', running: '処理中', complete: '完了',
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
  const live = state?.status?.running?.find(row => row.id === job.id);
  const sameRun = live && (live.metadata?.resultGeneration ?? 0) === (job.resultGeneration ?? 0);
  const running = job.status === 'running' && job.phase
    ? {...job, metadata:sameRun ? live.metadata : undefined}
    : sameRun ? live : undefined;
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
  const list = $('historyJobs');
  const form = $('historyFilters');
  let listRequest = 0;
  let detailRequest = 0;
  let textRequest = 0;
  let selected = '';
  let detail;
  let player;
  let shown = 0;
  let after = 0;
  let resultVersion = '';
  let currentState;
  let timer;
  let loading = false;
  let reading = false;
  let lastSuccess = '';
  let filters = {};
  let pages = [null];
  let upper;
  let next;
  let rows = new Map();

  function rowText(job) {
    return [dateText(job.createdAt), progressLabel(job, currentState), resultText(job)].filter(Boolean).join(' · ');
  }

  function showMetadata(job) {
    $('historyMetadata').replaceChildren();
    const values = [
      ['状態', progressLabel(job, currentState)], ['再実行', job.recoveryCount ? `先頭から再実行（${job.recoveryCount}回）` : ''],
      ['モデル', modelText(job)], ['エンジン', job.engine], ['実行環境', job.runtime],
      ['話者分離モデル', job.diarizationModel], ['実行デバイス', job.device], ['言語', job.language],
      ['クライアント', job.clientId], ['受付日時', dateText(job.createdAt)], ['終了日時', dateText(job.finishedAt)],
      ['音声の長さ', seconds(job.duration)], ['待機時間', seconds(job.waitSeconds) || '不明'],
      ['処理時間', seconds(job.runSeconds) || '不明'], ['ジョブID', job.id],
    ];
    for (const [label, value] of values) {
      if (typeof value === 'string' && value) $('historyMetadata').append(element('dt', label), element('dd', value));
    }
    if (detail?.status !== job.status) $('historyAnnouncement').textContent = statusText(job);
  }

  async function showFailure(job, request) {
    if (!['error', 'failed'].includes(job.status)) return;
    let kind;
    try {
      ({kind} = await api(`${endpoint}/${encodeURIComponent(job.id)}/failure`));
    } catch (error) {
      if (request === detailRequest && denied(error)) return;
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

  function stopMedia() {
    if (player) {
      const previous = player;
      player = null;
      previous.pause();
      previous.removeAttribute('src');
      previous.load();
    }
    audioContainer.replaceChildren();
  }

  function canSeek(time) {
    return player && !player.error && time >= 0 && Number.isFinite(time)
      && (!Number.isFinite(player.duration) || time < player.duration);
  }

  function updateTimes() {
    for (const button of transcript.querySelectorAll('button[data-start]')) {
      button.disabled = !canSeek(Number(button.dataset.start));
    }
  }

  function showMedia(media) {
    if (media && player && !player.error) return;
    stopMedia();
    if (!media) {
      audioContainer.append(element('p', '再生できる入力音声がありません。'));
    } else {
      const node = document.createElement(media.type.startsWith('video/') ? 'video' : 'audio');
      player = node;
      node.controls = true;
      node.preload = 'none';
      node.setAttribute('aria-label', '入力音声');
      const message = element('p', '入力音声を再生できませんでした。');
      message.hidden = true;
      node.addEventListener('error', () => {
        if (node !== player) return;
        message.hidden = false;
        updateTimes();
      });
      node.addEventListener('loadedmetadata', () => {
        if (node !== player) return;
        updateTimes();
        if (node.pendingSeek !== undefined) seek(node.pendingSeek);
      });
      node.src = media.path;
      audioContainer.append(node, message);
    }
    updateTimes();
  }

  function seek(time) {
    if (!canSeek(time)) return;
    if (player.readyState === 0) {
      player.pendingSeek = time;
      player.preload = 'metadata';
      player.load();
      return;
    }
    player.pendingSeek = undefined;
    player.currentTime = time;
  }

  function resetText() {
    textRequest++;
    after = shown = 0;
    resultVersion = '';
    transcript.replaceChildren();
    $('historyTextStatus').textContent = '';
    more.hidden = true;
    more.disabled = false;
  }

  function clearDetail() {
    detailRequest++;
    reading = false;
    selected = '';
    detail = null;
    $('historyFailure').hidden = true;
    $('historyFailure').replaceChildren();
    stopMedia();
    resetText();
    $('historyMetadata').replaceChildren();
    $('historyResult').hidden = true;
    $('historySelection').textContent = '';
    $('historyAnnouncement').textContent = '';
  }

  function denied(error) {
    if (![401, 403].includes(error.status)) return false;
    dialog.close();
    return true;
  }

  async function loadText() {
    const request = ++textRequest;
    more.disabled = true;
    try {
      const page = await api(`${endpoint}/${encodeURIComponent(selected)}/segments?after=${after}`);
      if (request !== textRequest) return;
      const version = `${page.revision}/${page.resultGeneration ?? 0}`;
      if (after && resultVersion !== version) {
        resetText();
        return loadText();
      }
      resultVersion = version;
      for (const row of page.segments) {
        const item = element('li', '');
        if (Number.isFinite(row.start) && row.start >= 0) {
          const time = element('button', stamp(row.start));
          time.type = 'button';
          time.dataset.start = String(row.start);
          time.disabled = !canSeek(row.start);
          time.setAttribute('aria-label', `${time.textContent} に移動`);
          time.onclick = () => seek(row.start);
          item.append(time);
        }
        if (row.speaker) item.append(element('span', row.speaker));
        if (row.text) item.append(element('div', row.text));
        transcript.append(item);
      }
      shown += page.segments.length;
      after = page.next;
      $('historyTextStatus').textContent = shown ? `${shown} / ${Math.max(shown, page.total || 0)}区間` : '認識結果はまだありません。';
      more.hidden = !page.segments.length || shown >= page.total;
    } catch (error) {
      if (request === textRequest && !denied(error)) {
        $('historyTextStatus').textContent = '字幕を取得できません。';
        more.hidden = false;
      }
    } finally {
      if (request === textRequest) more.disabled = false;
    }
  }

  function markSelection() {
    for (const [id, row] of rows) row.button.setAttribute('aria-pressed', String(selected === id));
  }

  async function readDetail(moveFocus = false) {
    const request = ++detailRequest;
    let job;
    reading = true;
    try {
      job = await api(`${endpoint}/${encodeURIComponent(selected)}?view=progress`);
    } catch (error) {
      if (request === detailRequest) throw error;
      return;
    } finally {
      if (request === detailRequest) reading = false;
    }
    if (request !== detailRequest || !dialog.open) return;
    const previous = detail;
    const restarted = (previous?.resultGeneration ?? 0) !== (job.resultGeneration ?? 0);
    const edited = previous && !active(previous) && previous.revision !== job.revision
      && previous.segmentCount === job.segmentCount && Boolean(previous.media) === Boolean(job.media);
    $('historySelection').textContent = '';
    $('historyFileName').textContent = fileText(job);
    showMetadata(job);
    showMedia(job.media);
    detail = job;
    $('historyResult').hidden = false;
    if (moveFocus) $('historyFileName').focus();
    if (restarted || edited) resetText();
    const tasks = [];
    if (!previous || restarted || edited || (!shown && job.segmentCount && !more.disabled)) {
      $('historyTextStatus').textContent = '認識結果を読み込んでいます…';
      tasks.push(loadText());
    } else if (shown < job.segmentCount) more.hidden = false;
    if (previous?.status !== job.status) tasks.push(showFailure(job, request));
    await Promise.all(tasks);
  }

  async function openJob(id) {
    clearDetail();
    selected = id;
    markSelection();
    $('historySelection').textContent = 'ジョブを読み込んでいます…';
    try {
      await readDetail(true);
    } catch (error) {
      if (selected === id && !denied(error)) $('historySelection').textContent = '詳細を取得できません。';
    } finally {
      schedule();
    }
  }

  function renderPage(page) {
    const focused = document.activeElement;
    const focusId = focused?.dataset?.id;
    const scroll = list.scrollTop;
    const updated = new Map();
    for (const job of page.jobs) {
      let row = rows.get(job.id);
      if (!row) {
        const item = element('li', '');
        const button = element('button', '');
        button.type = 'button';
        button.dataset.id = job.id;
        button.onclick = () => openJob(job.id);
        button.append(element('strong', ''), element('span', ''), element('span', ''));
        item.append(button);
        row = {item, button};
      }
      const labels = [fileText(job), rowText(job), [modelText(job), job.clientId].filter(Boolean).join(' · ')];
      labels.forEach((label, i) => {
        const node = row.button.children[i];
        if (node.textContent !== label) node.textContent = label;
      });
      row.job = job;
      updated.set(job.id, row);
    }
    const items = Array.from(updated.values(), row => row.item);
    if (list.children.length !== items.length || items.some((item, i) => list.children[i] !== item)) {
      list.replaceChildren(...items);
      list.scrollTop = scroll;
      if (rows.get(focusId)?.button === focused && focused) {
        (updated.get(focusId)?.button ?? $('reloadHistory')).focus({preventScroll:true});
      }
    }
    rows = updated;
    markSelection();
    upper = page.upper;
    next = page.next;
    $('olderJobs').hidden = pages.length === 1;
    $('newerJobs').hidden = !next;
    const label = page.total ? `${page.offset + 1}–${page.offset + page.jobs.length}件 / 全${page.total}件`
      : Object.keys(filters).length ? '該当する履歴はありません。' : '処理履歴はありません。';
    if ($('historyStatus').textContent !== label) $('historyStatus').textContent = label;
    if (!selected) $('historySelection').textContent = page.total ? 'ジョブを選択してください。' : '';
  }

  const visible = () => dialog.open && !document.hidden && globalThis.navigator?.onLine !== false;
  const pending = () => (detail && active(detail)) || Array.from(rows.values()).some(row => active(row.job));

  function stopTimer() {
    clearInterval(timer);
    timer = undefined;
  }

  function schedule() {
    if (!visible() || !pending()) stopTimer();
    else if (timer === undefined) timer = setInterval(tick, 5000);
  }

  function tick() {
    if (visible() && !loading && !reading && pending()) return reload(true);
  }

  function disconnected() {
    $('historyStatus').textContent = '履歴を取得できません。' + (lastSuccess ? ` 最終確認 ${lastSuccess}` : '');
  }

  async function reload(automatic = false, preserveUpper = false) {
    const request = ++listRequest;
    loading = true;
    $('olderJobs').disabled = $('newerJobs').disabled = true;
    try {
      let page;
      do {
        const query = new URLSearchParams({view:'progress', ...filters});
        if (upper && (automatic || preserveUpper || pages.length > 1)) query.set('upper', upper);
        if (pages.at(-1)) query.set('before', pages.at(-1));
        page = await api(`${endpoint}?${query}`);
        if (request !== listRequest || !dialog.open || automatic && !visible()) return;
        if (page.jobs.length || pages.length === 1) break;
        pages.pop();
      } while (true);
      renderPage(page);
      if (selected && !reading && (!automatic || !detail || active(detail))) await readDetail();
      if (request === listRequest) lastSuccess = new Date().toLocaleTimeString('ja-JP');
    } catch (error) {
      if (request !== listRequest || denied(error)) return;
      if (error.status === 404 && selected) {
        clearDetail();
        markSelection();
        $('historySelection').textContent = '選択した履歴はありません。';
      } else disconnected();
    } finally {
      if (request === listRequest) {
        loading = false;
        $('olderJobs').disabled = $('newerJobs').disabled = false;
        schedule();
      }
    }
  }

  function changePage() {
    stopTimer();
    clearDetail();
    rows.clear();
    list.replaceChildren();
    list.scrollTop = 0;
    $('historyStatus').textContent = '読み込んでいます…';
    return reload(false, true);
  }

  function applyFilters() {
    const from = $('historyFrom').value;
    const to = $('historyTo').value;
    const invalid = from && to && from > to;
    $('historyTo').setCustomValidity(invalid ? '終了日は開始日以降を指定してください。' : '');
    if (invalid) return $('historyTo').reportValidity();
    filters = {};
    if (from) filters.from = from;
    if (to) filters.to = to;
    if ($('historyClient').value) filters.clientId = $('historyClient').value;
    if ($('historyState').value) filters.status = $('historyState').value;
    pages = [null];
    upper = null;
    return changePage();
  }

  form.onsubmit = event => { event.preventDefault(); return applyFilters(); };
  form.oninput = () => $('historyTo').setCustomValidity('');
  $('clearHistoryFilters').onclick = () => { form.reset(); return applyFilters(); };
  $('openHistory').hidden = false;
  $('openHistory').onclick = () => {
    dialog.showModal();
    form.reset();
    return applyFilters();
  };
  $('closeHistory').onclick = () => dialog.close();
  dialog.addEventListener('close', () => {
    listRequest++;
    stopTimer();
    lastSuccess = '';
    rows.clear();
    clearDetail();
    list.replaceChildren();
    form.reset();
  });
  $('reloadHistory').onclick = () => reload();
  $('olderJobs').onclick = () => { if (pages.length > 1) pages.pop(); return changePage(); };
  $('newerJobs').onclick = () => { if (next) pages.push(next); return changePage(); };
  more.onclick = () => loadText();

  function resume() {
    if (!dialog.open) return;
    if (!visible()) {
      stopTimer();
      if (globalThis.navigator?.onLine === false) disconnected();
    } else if (!loading) return reload();
  }
  document.addEventListener('visibilitychange', resume);
  window.addEventListener('online', resume);
  window.addEventListener('offline', resume);
  return state => { currentState = state; };
}
