import test from 'node:test';
import assert from 'node:assert/strict';
import {bindHistory, progressLabel} from '../dist/management-history.mjs';

const job = {id:'j', status:'queued', segmentCount:1, media:{type:'audio/wav',path:'/synthetic'}};
const state = fields => ({status:{running:[{id:'j', ...fields}]}});
test('待機理由・工程・指定範囲の経過と総時間を区別する', () => {
  assert.equal(progressLabel(job, {scheduling:{waiting:{j:'GPU並列数上限'}}}), '待機中（GPU並列数上限）');
  assert.equal(progressLabel(job, state({phase:'preparing'})), '準備中');
  assert.equal(progressLabel(job, state({phase:'diarizing'})), '話者分離中');
  const audio = {phase:'transcribing',rangeStart:100,processedUntil:820};
  assert.equal(progressLabel(job, state(audio)), '文字起こし中 12:00');
  assert.equal(progressLabel(job, state({...audio,rangeEnd:1900})), '文字起こし中 12:00 / 30:00');
  assert.equal(progressLabel({...job,status:'complete'}, state(audio)), '完了');
});

function fixture(t) {
  const elements = {};
  const node = () => ({
    children:[], dataset:{}, setAttribute(){}, focus(){},
    append(...items){ this.children.push(...items); },
    replaceChildren(...items){ this.children = items; },
    querySelector(){ return null; }, querySelectorAll(){ return []; },
    addEventListener(name, callback){ this[name+'Handler'] = callback; },
    showModal(){ this.open = true; }, close(){ this.open = false; this.closeHandler(); },
  });
  globalThis.location = {hostname:'localhost'};
  globalThis.document = {getElementById:id => elements[id] ??= node(), createElement:node};
  t.after(() => { delete globalThis.location; delete globalThis.document; });
  return elements;
}

test('表示中だけ更新し、選択・音声・既読の本文を保ったまま完了する', async t => {
  const ui = fixture(t);
  let count = 0;
  let current = job;
  const refresh = bindHistory(async path => {
    count++;
    if (path.includes('?offset=')) return {jobs:[current],total:1,offset:0,nextOffset:null};
    if (path.includes('/segments')) return {segments:[{text:'合成文'}],total:1,next:1};
    return current;
  });
  await refresh({});
  assert.equal(count, 0);
  ui.openHistory.onclick();
  await new Promise(resolve => setImmediate(resolve));
  const button = ui.historyJobs.children[0].children[0];
  await button.onclick();
  const audio = ui.historyAudio.children[0], line = ui.historyTranscript.children[0];
  const before = count;
  document.hidden = true;
  await refresh({});
  assert.equal(count, before);
  document.hidden = false;
  current = {...job,status:'running'};
  await refresh(state({phase:'diarizing'}));
  assert.match(button.children[1].textContent, /話者分離中/);
  assert.equal(ui.historyMetadata.children[1].textContent, '話者分離中');
  current = {...job,status:'complete',segmentCount:2};
  await refresh({});
  assert.equal(ui.historyMetadata.children[1].textContent, '完了');
  assert.equal(ui.moreHistoryText.hidden, false);
  assert.equal(ui.historyAudio.children[0], audio);
  assert.equal(ui.historyTranscript.children[0], line);
  const end = count;
  await refresh({});
  ui.closeHistory.onclick();
  await refresh({});
  assert.equal(count, end);
});

test('失敗時は定型の対処と該当モデルへの移動を表示し、別の履歴には残さない', async t => {
  const ui = fixture(t);
  const failed = {...job,status:'error',engine:'whisper',modelId:'tiny'};
  let destination;
  let kind = 'model';
  bindHistory(async path => {
    if (path.includes('?offset=')) return {jobs:[failed],total:1,offset:0,nextOffset:null};
    if (path.includes('/segments')) return {segments:[],total:0};
    if (path.endsWith('/failure')) {
      if (kind === 'offline') throw Error('/private/test');
      return {kind};
    }
    return failed;
  }, (...args) => { destination = args; });
  ui.openHistory.onclick();
  await new Promise(resolve => setImmediate(resolve));
  const button = ui.historyJobs.children[0].children[0];
  for (const [category, message] of [
    ['gpu_memory',/CPU/],['media',/WAV/],['both_devices',/実行環境/],
    ['ffmpeg',/FFprobe/],['timeout',/短い範囲/],['realtime_limit',/ファイル処理/],
    ['offline',/ジョブID/],['/private/test',/ジョブID/],['model',/導入状態/],
  ]) {
    kind = category;
    await button.onclick();
    assert.equal(ui.historyFailure.hidden, false);
    assert.match(ui.historyFailure.children[1].textContent,message);
    for (const node of ui.historyFailure.children) assert.doesNotMatch(node.textContent,/private/);
  }
  ui.historyFailure.children[2].onclick();
  assert.deepEqual(destination,['model','whisper/tiny']);
  assert.equal(ui.historyFailure.hidden,true);
});

test('処理中から失敗へ遷移した選択行にも対処を表示する', async t => {
  const ui = fixture(t);
  let current = job;
  const refresh = bindHistory(async path => {
    if (path.includes('?offset=')) return {jobs:[current],total:1,offset:0,nextOffset:null};
    if (path.includes('/segments')) return {segments:[],total:0};
    if (path.endsWith('/failure')) return {kind:'runtime'};
    return current;
  });
  ui.openHistory.onclick();
  await new Promise(resolve => setImmediate(resolve));
  await ui.historyJobs.children[0].children[0].onclick();
  assert.equal(ui.historyFailure.hidden,true);
  current = {...job,status:'error'};
  await refresh({});
  assert.match(ui.historyFailure.children[1].textContent,/実行環境/);
});

test('履歴はサーバーPCだけで扱う', t => {
  fixture(t);
  location.hostname = 'example.invalid';
  assert.equal(bindHistory(() => assert.fail()), undefined);
});
