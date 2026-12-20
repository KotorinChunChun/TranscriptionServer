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
    children:[], dataset:{}, value:'', setAttribute(){}, focus(){},
    setCustomValidity(value){ this.message=value; }, reportValidity(){return false;},
    reset(){}, pause(){this.paused=true;}, removeAttribute(){}, load(){}, readyState:1,
    append(...items){ this.children.push(...items); },
    replaceChildren(...items){ this.children = items; },
    querySelector(){ return null; }, querySelectorAll(){ return []; },
    addEventListener(name, callback){ this[name+'Handler'] = callback; },
    showModal(){ this.open = true; }, close(){ this.open = false; this.closeHandler(); },
  });
  globalThis.location = {hostname:'localhost'};
  globalThis.document = {...node(),getElementById:id => elements[id] ??= node(), createElement:node};
  globalThis.window = node();
  const oldSet = globalThis.setInterval, oldClear = globalThis.clearInterval;
  globalThis.setInterval = (tick, ms) => { assert.equal(ms,5000); elements.tick = tick; return tick; };
  globalThis.clearInterval = () => {elements.tick = undefined;};
  t.after(() => { globalThis.setInterval = oldSet; globalThis.clearInterval = oldClear; delete globalThis.window; });
  t.after(() => { delete globalThis.location; delete globalThis.document; });
  return elements;
}

test('表示中だけ更新し、選択・音声・既読の本文を保ったまま完了する', async t => {
  const ui = fixture(t);
  let count = 0;
  let current = job;
  const refresh = bindHistory(async path => {
    count++;
    if (path.startsWith('/api/admin/history?')) return {jobs:[current],total:1,offset:0,nextOffset:null};
    if (path.includes('/segments')) return {segments:[{text:'合成文'}],total:1,next:1};
    return current;
  });
  await refresh({});
  await ui.tick?.();
  assert.equal(count, 0);
  ui.openHistory.onclick();
  await new Promise(resolve => setImmediate(resolve));
  const button = ui.historyJobs.children[0].children[0];
  await button.onclick();
  const audio = ui.historyAudio.children[0], line = ui.historyTranscript.children[0];
  const before = count;
  document.hidden = true;
  await refresh({});
  await ui.tick?.();
  assert.equal(count, before);
  document.hidden = false;
  current = {...job,status:'running'};
  await refresh(state({phase:'diarizing'}));
  await ui.tick();
  assert.match(button.children[1].textContent, /話者分離中/);
  assert.equal(ui.historyMetadata.children[1].textContent, '話者分離中');
  current = {...job,status:'complete',segmentCount:2};
  await refresh({});
  await ui.tick?.();
  assert.equal(ui.historyMetadata.children[1].textContent, '完了');
  assert.equal(ui.moreHistoryText.hidden, false);
  assert.equal(ui.historyAudio.children[0], audio);
  assert.equal(ui.historyTranscript.children[0], line);
  assert.equal(ui.tick, undefined);
  const end = count;
  await refresh({});
  await ui.tick?.();
  ui.closeHistory.onclick();
  await refresh({});
  await ui.tick?.();
  assert.equal(count, end);
});

test('失敗時は定型の対処と該当モデルへの移動を表示し、別の履歴には残さない', async t => {
  const ui = fixture(t);
  const failed = {...job,status:'error',engine:'whisper',modelId:'tiny'};
  let destination;
  let kind = 'model';
  bindHistory(async path => {
    if (path.startsWith('/api/admin/history?')) return {jobs:[failed],total:1,offset:0,nextOffset:null};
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
    if (path.startsWith('/api/admin/history?')) return {jobs:[current],total:1,offset:0,nextOffset:null};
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
  await ui.tick?.();
  assert.match(ui.historyFailure.children[1].textContent,/実行環境/);
});

test('履歴はサーバーPCだけで扱う', t => {
  fixture(t);
  location.hostname = 'example.invalid';
  assert.equal(bindHistory(() => assert.fail()), undefined);
});

test('手動更新と新着で選択がページ外になっても試聴を維持し、世代の変更時に旧字幕を消す', async t => {
  const ui = fixture(t);
  let show = true;
  let generation = 0;
  let removed = false;
  bindHistory(async path => {
    if (path.includes('/segments')) return {segments:[{start:12.75,text:'合成文'+generation}],total:1,next:1,resultGeneration:generation};
    const item = {...job,resultGeneration:generation,media:removed ? null : {...job.media,path:'/audio?expires='+generation}};
    if (path.includes('history?')) return {jobs:show?[item]:[],total:show?1:0,offset:0};
    return item;
  });
  await ui.openHistory.onclick();
  await ui.historyJobs.children[0].children[0].onclick();
  const player = ui.historyAudio.children[0];
  const original = ui.historyTranscript.children[0];
  player.paused = false;
  original.children[0].onclick();
  assert.equal(player.currentTime,12.75);
  show = false;
  await ui.reloadHistory.onclick();
  assert.equal(ui.historyAudio.children[0],player);
  assert.equal(player.paused,false);
  assert.equal(ui.historyTranscript.children[0],original);
  generation++;
  await ui.tick();
  assert.equal(ui.historyAudio.children[0],player);
  assert.equal(ui.historyTranscript.children[0].children[1].textContent,'合成文1');
  removed = true;
  await ui.reloadHistory.onclick();
  assert.equal(player.paused,true);
  assert.equal(ui.historyTranscript.children[0].children[1].textContent,'合成文1');
  ui.closeHistory.onclick();
  assert.equal(ui.tick,undefined);
});

test('未完了でも非表示・応答待ちの間は追加照会せず、再表示・復旧時に再取得する', async t => {
  const ui = fixture(t);
  let count = 0, resolve;
  const accept = bindHistory(async () => {
    count++;
    if (count===2) await new Promise(done=>{resolve=done;});
    if (count===3) throw Error('offline');
    return {jobs:[job],offset:0,total:1};
  });
  await ui.openHistory.onclick();
  accept({});
  assert.equal(count,1);
  const pending = ui.tick();
  await ui.tick();
  assert.equal(count,2);
  resolve();
  await pending;
  document.hidden=true;
  document.visibilitychangeHandler();
  assert.equal(ui.tick,undefined);
  document.hidden=false;
  await document.visibilitychangeHandler();
  assert.equal(count,3);
  assert.match(ui.historyStatus.textContent,/最終確認/);
  await ui.tick();
  assert.equal(count,4);
  assert.match(ui.historyStatus.textContent,/全1件/);
});

test('条件・境界を保持し、古い一覧の返答は反映しない', async t=>{
  const ui=fixture(t);
  let delayed;
  const paths=[];
  bindHistory(async path=>{
    paths.push(new URL(path,'http://localhost').searchParams);
    if(paths.length===1) await new Promise(resolve=>{delayed=resolve;});
    return {jobs:[{...job,status:'interrupted'}],total:26,offset:0,upper:'first',next:'last'};
  });
  const initial=ui.openHistory.onclick();
  ui.historyFrom.value='2026-02-10';
  ui.historyTo.value='2026-02-08';
  ui.historyFilters.onsubmit({preventDefault(){}});
  assert.match(ui.historyTo.message,/終了日/);
  ui.historyTo.value='2026-02-10';
  ui.historyState.value='interrupted';
  ui.historyClient.value='a & b';
  await ui.historyFilters.onsubmit({preventDefault(){}});
  const row=ui.historyJobs.children[0];
  delayed();
  await initial;
  assert.equal(ui.historyJobs.children[0],row);
  assert.match(row.children[0].children[1].textContent,/中断/);
  await ui.newerJobs.onclick();
  assert.deepEqual(Object.fromEntries(paths.at(-1)),{view:'progress',from:'2026-02-10',to:'2026-02-10',clientId:'a & b',status:'interrupted',upper:'first',before:'last'});
  assert.equal(ui.tick,undefined);
});

test('別の依頼を選んだ後に届いた古い404で、新しい再生を止めない。認証拒否では閉じる', async t => {
  const ui=fixture(t);
  const second={...job,id:'k',fileName:'second.wav'};
  let fail, delay=false, denied=false;
  bindHistory(async path=>{
    if(denied) throw Object.assign(Error('認証'),{status:403});
    if(path.includes('history?')) return {jobs:[job,second],total:2,offset:0};
    if(path.includes('/segments')) return {segments:[],total:0};
    if(path.includes('/k?')) return second;
    if(delay) return new Promise((_,reject)=>{fail=reject;});
    return job;
  });
  await ui.openHistory.onclick();
  const [a,b]=ui.historyJobs.children;
  await a.children[0].onclick();
  delay=true;
  const pending=ui.tick();
  await new Promise(resolve=>setImmediate(resolve));
  await b.children[0].onclick();
  const player=ui.historyAudio.children[0];
  fail(Object.assign(Error('旧選択'),{status:404}));
  await pending;
  assert.equal(ui.historyFileName.textContent,'second.wav');
  assert.equal(ui.historyAudio.children[0],player);
  denied=true;
  await ui.tick();
  assert.equal(ui.jobHistory.open,false);
  assert.equal(player.paused,true);
  assert.equal(ui.tick,undefined);
});

test('処理中の検索から完了した依頼が外れても、選択中の結果を表示して監視を止める',async t=>{
  const ui=fixture(t);
  let completed=false;
  bindHistory(async path=>{
    if(path.includes('history?')) return {jobs:completed?[]:[job],total:completed?0:1,offset:0};
    if(path.includes('/segments')) return {segments:completed?[{text:'完了した字幕'}]:[],total:completed?1:0};
    return completed?{...job,status:'complete'}:job;
  });
  await ui.openHistory.onclick();
  ui.historyState.value='active';
  await ui.historyFilters.onsubmit({preventDefault(){}});
  await ui.historyJobs.children[0].children[0].onclick();
  completed=true;
  await ui.tick();
  assert.equal(ui.historyJobs.children.length,0);
  assert.equal(ui.historyMetadata.children[1].textContent,'完了');
  assert.equal(ui.historyTranscript.children[0].children[0].textContent,'完了した字幕');
  assert.equal(ui.tick,undefined);
});
