// Run the real watchdog cycle against an isolated engine model. No network,
// native processes, settings files or changes to the user's connection.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import ts from 'typescript';

const read = path => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');
const compile = path => ts.transpileModule(read(path), {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS },
}).outputText;
const errorCode = compile('src/utils/error.ts');
const cycleCode = compile('src/utils/watchdog.ts');
// Exercise the actual modal's pure screening rules, without loading React.
const screenSource = ts.createSourceFile('AutoTuneModal.tsx', read('src/components/AutoTuneModal.tsx'), ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
const screenFunctions = ['mediaPassed','recommendable','shortlist','extraFailures','summarizeFinal','keepWorking','finalIds', 'rankTrials', 'combineTrials', 'screenStatusRank', 'compareScreenResults', 'measured', 'isViableScreen', 'selectFinalists',
  'statusScore', 'probeGoalScore', 'confirmsGoal', 'compareGoalResults', 'duoCandidates'];
const screenDeclarations = screenSource.statements.filter(node => ts.isFunctionDeclaration(node) && screenFunctions.includes(node.name?.text));
assert.equal(screenDeclarations.length, screenFunctions.length);
const screenModule = { exports: {} };
vm.runInNewContext(ts.transpileModule(screenDeclarations.map(node => node.getText(screenSource)).join('\n')
  + '\nObject.assign(exports, { mediaPassed, recommendable, shortlist, extraFailures, summarizeFinal, keepWorking, finalIds, rankTrials, combineTrials, selectFinalists, probeGoalScore, confirmsGoal, compareGoalResults, duoCandidates });', {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS },
}).outputText, { exports: screenModule.exports, AUTO_TUNE_FINALIST_LIMIT: 8, AUTO_TUNE_DEFAULT_GOAL: 'all' });

function fixture({ outcomes = {}, installed = ['a', 'current', 'b'], onProbe, onList, networkError } = {}) {
  let state = {
    engine_revision: 7, state: 'running', pid: 1,
    active_strategy: 'current', active_custom_args: false,
  };
  const trigger = { ...state };
  let pid = 1;
  const probes = [], starts = [];
  let cancelled = false;
  const snapshot = () => ({ ...state });
  const invoke = async (command, args) => {
    if (command === 'list_strategies') {
      await onList?.(() => state.engine_revision++);
      return installed.map(id => ({ id, category: 'zapret2' }));
    }
    if (command === 'get_supervisor_status') {
      return { supervisor: snapshot(), engine_revision: state.engine_revision };
    }
    if (command === 'start_supervisor' || command === 'probe_strategy') {
      assert.deepEqual({ ...args.expected }, state, 'request must own the current process');
      const id = args.strategyId;
      state = { ...state, state: 'running', pid: ++pid, active_strategy: id };
      if (command === 'start_supervisor') { starts.push(id); return; }
      probes.push(id);
      await onProbe?.(id, {
        cancel: () => { cancelled = true; },
        crash: () => { state = { ...state, state: 'error', pid: null, active_strategy: null }; },
        stop: () => { state = { ...state, engine_revision: state.engine_revision + 1, state: 'stopped', pid: null, active_strategy: null }; },
        intervene: () => { state.engine_revision++; state.active_strategy = 'manual'; },
      });
      if (state.state === 'error') return { strategy_id: id, strategy_name: id, engine_pid: null, engine_running: false, error: 'probe_exit: 0xc0000142', youtube_status: 'blocked', discord_status: 'blocked', voice_status: 'blocked', score: 0, average_ping_ms: null };
      const statuses = outcomes[id] ?? ['degraded', 'degraded', 'operational'];
      if (statuses === null) return null;
      const points = status => status === 'operational' ? 2 : status === 'degraded' ? 1 : 0;
      return {
        strategy_id: id, strategy_name: id, engine_pid: state.pid,
        engine_running: !networkError || id !== 'a', error: id === 'a' ? networkError ?? null : null,
        youtube_status: statuses[0], discord_status: statuses[1], voice_status: statuses[2],
        youtube_ms: 50, discord_ms: 60, voice_ms: 70, average_ping_ms: 60,
        score: statuses.reduce((sum, status) => sum + points(status), 0),
      };
    }
    throw new Error(`Unexpected command ${command}`);
  };
  const error = { exports: {} };
  vm.runInNewContext(errorCode, { exports: error.exports });
  const cycle = { exports: {} };
  vm.runInNewContext(cycleCode, {
    exports: cycle.exports, console: { error() {}, warn() {} }, setTimeout,
    require(name) {
      if (name === '@tauri-apps/api/core') return { invoke };
      if (name === './error') return error.exports;
      throw new Error(`Unexpected import ${name}`);
    },
  });
  const api = cycle.exports;
  return {
    api, probes, starts, snapshot, invoke,
    run: () => api.runHeadlessAutoTune({ candidates: installed, trigger, isCancelled: () => cancelled }),
  };
}

let checked = 0;
async function check(name, run) {
  await run();
  checked++;
  console.log(`PASS ${name}`);
}

await check('recovered present stops the search before any alternative', async () => {
  const f = fixture({ outcomes: { current: ['operational', 'operational', 'operational'] } });
  const result = await f.run();
  assert.deepEqual(f.probes, ['current']);
  assert.deepEqual(f.starts, []);
  assert.equal(result.restore.state, 'restored');
  assert.equal(f.snapshot().active_strategy, 'current');
  assert.equal(f.api.isProbeCycleRunning(), false);
});

await check('both relevant services passing ends the search even if CDN fails', async () => {
  const f = fixture({ outcomes: { a: ['operational', 'operational', 'blocked'] } });
  const result = await f.run();
  assert.deepEqual(f.probes, ['current', 'a']);
  assert.deepEqual(f.starts, ['current']);
  assert.equal(result.restore.state, 'restored');
  assert.equal(f.api.pickWinner(result.results).strategy_id, 'a');
});

await check('partial scores still explore all installed candidates', async () => {
  const f = fixture({ outcomes: { a: ['operational', 'blocked', 'operational'] } });
  const result = await f.run();
  assert.deepEqual(f.probes, ['current', 'a', 'b']);
  assert.equal(result.results.length, 3);
  assert.equal(result.restore.state, 'restored');
});

await check('crashed candidate is skipped and original preset restored', async () => {
  const f = fixture({ onProbe: (id,c) => { if (id === 'a') c.crash(); }, outcomes: { b: ['operational','operational','operational'] } });
  const result = await f.run();
  assert.deepEqual(f.probes, ['current','a','b']);
  assert.deepEqual(f.starts, ['current']);
  assert.equal(result.restore.state, 'restored');
  assert.equal(f.api.pickWinner(result.results).strategy_id, 'b');
});

await check('last candidate crash still restores original preset', async () => {
  const f = fixture({ onProbe: (id,c) => { if (id === 'b') c.crash(); } });
  const result = await f.run();
  assert.deepEqual(f.starts, ['current']);
  assert.equal(result.restore.state, 'restored');
  assert.equal(f.snapshot().active_strategy, 'current');
});

await check('manual stop during crash is never undone', async () => {
  const f = fixture({ onProbe: (id,c) => { if (id === 'a') { c.crash(); c.stop(); } } });
  assert.equal(await f.run(), null);
  assert.deepEqual(f.starts, []);
  assert.equal(f.snapshot().state, 'stopped');
});

await check('manual intervention wins over restoration and the candidate score', async () => {
  const f = fixture({ onProbe: (id, controls) => { if (id === 'a') controls.intervene(); } });
  assert.equal(await f.run(), null);
  assert.deepEqual(f.starts, []);
  assert.equal(f.snapshot().active_strategy, 'manual');
  assert.equal(f.api.isProbeCycleRunning(), false);
});

await check('cancel after one measurement restores without starting another', async () => {
  const f = fixture({ onProbe: (id, controls) => { if (id === 'a') controls.cancel(); } });
  const result = await f.run();
  assert.deepEqual(f.probes, ['current', 'a']);
  assert.deepEqual(f.starts, ['current']);
  assert.equal(result.restore.state, 'restored');
});

await check('changed engine during candidate discovery causes no launch', async () => {
  const f = fixture({ onList: intervene => intervene() });
  assert.equal(await f.run(), null);
  assert.deepEqual(f.probes, []);
  assert.equal(f.api.isProbeCycleRunning(), false);
});

await check('overlapping cycles cannot restart or measure the shared engine', async () => {
  let release;
  let entered;
  const waiting = new Promise(resolve => { entered = resolve; });
  const held = new Promise(resolve => { release = resolve; });
  const f = fixture({ onProbe: async id => { if (id === 'current') { entered(); await held; } } });
  const first = f.run();
  await waiting;
  assert.equal(await f.run(), null);
  assert.deepEqual(f.probes, ['current']);
  release();
  assert.equal((await first).restore.state, 'restored');
  assert.equal(f.api.isProbeCycleRunning(), false);
});

await check('an absent present preset is not added to the installed pool', async () => {
  const f = fixture({ installed: ['a', 'b'], outcomes: { a: ['operational', 'operational', 'operational'] } });
  assert.equal((await f.run()).restore.state, 'restored');
  assert.deepEqual(f.probes, ['a']);
});

for (const networkError of ['NETWORK_CHANGED', 'NETWORK_CONFIGURATION_CHANGED', 'NETWORK_UNAVAILABLE']) {
  await check(`${networkError} discards scores and restores the process launched by the cycle`, async () => {
    const f = fixture({ networkError });
    const result = await f.run();
    assert.deepEqual(f.probes, ['current', 'a']);
    assert.deepEqual(f.starts, ['current']);
    assert.equal(result.results.length, 0);
    assert.equal(result.restore.state, 'restored');
    assert.equal(f.snapshot().active_strategy, 'current');
  });
}

await check('screening retains Discord when YouTube is unavailable, and the reverse', async () => {
  const screen = (id, youtube, discord, ytMs, discordMs) => ({
    strategy_id: id, engine_running: true, error: null,
    youtube_status: youtube, discord_status: discord, youtube_ms: ytMs, discord_ms: discordMs,
  });
  const candidates = [
    screen('youtube-only', 'operational', 'blocked', 80, 1),
    screen('offline', 'blocked', 'blocked', 1, 1),
    screen('discord-only', 'blocked', 'operational', 1, 40),
    screen('both', 'operational', 'operational', 300, 300),
  ];
  const finalists = screenModule.exports.selectFinalists(candidates);
  assert.deepEqual(Array.from(finalists, result => result.strategy_id), ['both', 'discord-only', 'youtube-only']);
  const failed = [
    { ...candidates[2], engine_running: false },
    { ...candidates[2], error: 'probe failed' },
    screen('not-measured', 'checking', 'checking', null, null),
  ];
  assert.equal(screenModule.exports.selectFinalists(failed).length, 0);
  assert.equal(screenModule.exports.selectFinalists(Array.from({ length: 20 }, (_, i) => ({ ...candidates[2], strategy_id: String(i) }))).length, 8);
});

const goals = screenModule.exports;
const probe = (id, youtube, discord, cdn = discord, ms = [100, 100, 100]) => ({
  strategy_id: id, engine_running: true, error: null,
  youtube_status: youtube, discord_status: discord, voice_status: cdn,
  youtube_ms: ms[0], discord_ms: ms[1], voice_ms: ms[2],
});
await check('duo: only complementary, measured templates can be paired', () => {
  const yt = probe('kinlay0-exp1','operational','blocked');
  const ds = probe('kinlay0-exp2','blocked','operational');
  const pairs = (...rows) => Array.from(goals.duoCandidates(rows, []));
  assert.deepEqual(pairs(yt,ds), ['duo:kinlay0-exp1:kinlay0-exp2']);
  assert.deepEqual(pairs(yt,ds,{...yt, strategy_id:'other', discord_status:'operational',voice_status:'operational'}), []);
  assert.deepEqual(pairs(yt,{...ds,voice_status:'blocked'}), []);
  assert.deepEqual(pairs(yt,{...ds,engine_running:false}), []);
  assert.deepEqual(pairs({...yt,strategy_id:'custom'},ds), []);
  assert.deepEqual(pairs(yt,{...ds,error:'ENGINE_CHANGED'}), []);
  assert.equal(goals.duoCandidates([yt,{...ds,discord_status:'blocked'}],[ds]).length,0);
  assert.equal(goals.duoCandidates([yt],[ds]).length,1);
  assert.deepEqual(pairs({...yt,youtube_ms:null},ds),[],'missing latency is not a measured donor');
  assert.deepEqual(pairs(yt,{...ds,voice_ms:null}),[],'missing CDN latency is not a measured base');
  const poorCdn={...ds,discord_ms:10,voice_ms:200};
  const balanced={...ds,strategy_id:'kinlay0-exp3',discord_ms:45,voice_ms:50};
  assert.equal(pairs(yt,poorCdn,balanced)[0],'duo:kinlay0-exp1:kinlay0-exp3','consider both Discord HTTP timings');
});
const matrix = [
  probe('youtube-only', 'operational', 'blocked'),
  probe('discord-only', 'blocked', 'operational'),
  probe('both', 'operational', 'operational'),
  probe('neither', 'blocked', 'blocked'),
];
for (const goal of ['youtube', 'discord', 'all']) {
  await check(`${goal}: screening, score and quick completion respect the service matrix`, () => {
    const expected = goal === 'youtube' ? [2, 0, 2, 0] : goal === 'discord' ? [0, 4, 4, 0] : [2, 4, 6, 0];
    const maximum = goal === 'youtube' ? 2 : goal === 'discord' ? 4 : 6;
    for (let i = 0; i < matrix.length; i++) {
      const row = matrix[i];
      assert.equal(goals.probeGoalScore(row, goal), expected[i]);
      assert.equal(goals.confirmsGoal(row, goal), expected[i] === maximum);
      assert.equal(goals.selectFinalists([row], 8, goal).length, expected[i] > 0 ? 1 : 0);
    }
    const irrelevant = goal === 'youtube' ? matrix[1] : goal === 'discord' ? matrix[0] : matrix[3];
    const ranked = [...matrix].sort((a, b) => goals.compareGoalResults(a, b, goal));
    assert.equal(goals.probeGoalScore(ranked[0], goal), maximum);
    assert.equal(goals.selectFinalists([irrelevant], 8, goal).length, 0);
  });
}
await check('partial success never completes a quick search for that goal', () => {
  const partial = probe('partial', 'degraded', 'operational', 'degraded');
  for (const goal of ['youtube', 'discord', 'all']) {
    assert.equal(goals.confirmsGoal(partial, goal), false);
    assert(goals.probeGoalScore(partial, goal) > 0);
  }
  assert.equal(goals.confirmsGoal(probe('cdn-only', 'blocked', 'blocked', 'operational'), 'discord'), false);
  for (const invalid of [{ ...matrix[2], engine_running: false }, { ...matrix[2], error: 'NETWORK_CHANGED' }]) {
    for (const goal of ['youtube', 'discord', 'all']) {
      assert.equal(goals.confirmsGoal(invalid, goal), false);
      assert.equal(goals.selectFinalists([invalid], 8, goal).length, 0);
      assert(goals.compareGoalResults(matrix[0], invalid, goal) < 0);
    }
  }
});
await check('ranking ignores latency of unrelated and blocked services', () => {
  const ytFast = probe('yt-fast', 'operational', 'operational', 'operational', [20, 1000, 1000]);
  const discFast = probe('discord-fast', 'operational', 'operational', 'operational', [1000, 20, 20]);
  assert(goals.compareGoalResults(ytFast, discFast, 'youtube') < 0);
  assert(goals.compareGoalResults(ytFast, discFast, 'discord') > 0);
  const slow = probe('slow', 'operational', 'blocked', 'blocked', [80, 1, 1]);
  const fast = probe('fast', 'blocked', 'operational', 'blocked', [1, 40, 1]);
  assert(goals.compareGoalResults(fast, slow, 'all') < 0);
  assert.equal(goals.selectFinalists([ytFast, discFast], 1, 'youtube')[0].strategy_id, 'yt-fast');
  assert.equal(goals.selectFinalists([ytFast, discFast], 1, 'discord')[0].strategy_id, 'discord-fast');
});



await check('full mode covers EXP1 even with no viable screen; quick mode fills all eight slots', () => {
  const ids = Array.from({length: 10}, (_,i) => 'preset-' + i).concat('kinlay0-exp1');
  const screens = ids.map(id => probe(id, 'operational', 'operational'));
  const done = new Set(ids.slice(0, 3));
  assert.deepEqual([...goals.finalIds(ids, [], done, false, 'all')], ids.slice(3));
  assert.deepEqual([...goals.finalIds(ids, screens, done, true, 'all')], ids.slice(3));
});

await check('two independent passes distinguish speed, spread, partial failures and missing times', () => {
  const row = (id, ms) => probe(id, 'operational', 'operational', 'operational', [ms, ms, ms]);
  const pair = (id, a, b) => goals.combineTrials(row(id, a), row(id, b), 'all');
  const stable = pair('kinlay0-exp1', 60, 62);
  const fast = pair('fast', 10, 70);
  const partial = goals.combineTrials(row('broken', 1), {...row('broken', 1), discord_status:'blocked'}, 'all');
  const invalid = goals.combineTrials(row('err', 2), {...row('err', 2), error:'ENGINE_CHANGED'}, 'all');
  const unknown = pair('unknown', null, 2);
  const rows = [invalid, unknown, partial, stable, fast];
  assert.equal(goals.rankTrials(rows, 'all', true)[0], stable);
  assert.equal(goals.rankTrials(rows, 'all', false)[0], fast);
  assert.equal(fast.mean, 40);
  assert.equal(stable.jitter, 2);
  assert.equal(unknown.mean, undefined);
  assert.equal(goals.confirmsGoal(partial, 'all'), false);
  assert.equal(goals.confirmsGoal(invalid, 'all'), false);
  const offset = goals.combineTrials(probe('flip','operational','operational','operational',[10,90,20]),
    probe('flip','operational','operational','operational',[90,10,20]),'all');
  assert.equal(offset.jitter, 80);
  const yt = goals.combineTrials(row('yt', 22), {...row('yt', 24), discord_ms: 999}, 'youtube');
  assert.equal(yt.mean, 23);
  assert.equal(yt.jitter, 2);
});
// Drive the actual React hook with no DOM, real supervisor ownership helpers
// and a simulated engine. Do not select or restart any host network process.
await check('manual full search repeats EXP1 beyond the first eight and restores the original preset', async () => {
  const ui = { exports: {} };
  const react = {
    createElement() {}, useMemo: fn => fn(), useEffect() {}, useRef: current => ({current}),
    useCallback: fn => fn, useState: initial => [typeof initial === 'function' ? initial() : initial, () => {}],
  };
  const installed = [];
  const saved = [];
  let runMode='full';
  const recent=['kinlay0-exp1','flowseal-alt'];
  const outcomes = {'kinlay0-exp1':['operational','operational','operational']};
  let crashId=null;
  const model = fixture({installed, outcomes, onProbe:(id,c)=>{if(id===crashId)c.crash();}});
  const diagnostics=[];
  const ratings={};
  let mix=false;
  let media;
  let manualVoice=false;
  let dropDiagnostics=false;
  let forcedError=false;
  const expectedErrors=[];
  const network = {id:'lan-A', selection_token:'verified'};
  const invoke = async (command, args) => {
    if(command==='compatible_duos'){
      if(args.distinct){assert.equal(args.distinct,true);return args.ids.slice(0,3);}
      return args.ids;
    }
    if(command==='probe_strategy' && forcedError){forcedError=false;throw new Error('NETWORK_CHANGED');}
    if(command==='check_media'){
      assert.match(args.requestId,/^[a-z0-9]+-[a-z0-9]+$/);
      assert.equal(model.snapshot().active_strategy,args.strategyId);
      assert.equal(args.networkId,'lan-A');
      assert.equal(args.chrome,true);
      assert.equal(args.goal,manualVoice?'all':'youtube');
      return media;
    }
    if (command === 'finalist_diagnostics') {
      diagnostics.push(args);
      if(dropDiagnostics)return null;
      return {gateway_ms:30,udp_received:5,video_attempted:false,video_mbps:null};
    }
    if (command !== 'remember_network_selection') return model.invoke(command,args);
    assert.equal(model.snapshot().active_strategy, 'current');
    saved.push({...args});
  };
  const mod = ts.transpileModule(read('src/components/AutoTuneModal.tsx'), {
    compilerOptions: { jsx: ts.JsxEmit.React, target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS },
  }).outputText;
  vm.runInNewContext(mod, {
    exports: ui.exports, console:{...console,error:(...args)=>{if(args[0]==='Probe error:'&&String(args[1]).includes('NETWORK_CHANGED'))expectedErrors.push(String(args[1]));else console.error(...args)}}, setTimeout, localStorage: {getItem: () => mix?'on':'off'},
    require(name) {
      if (name === 'react') return {default:react, ...react};
      if (name === '../i18n') return {useI18n: () => ({t:{diagnostics:{},network:{changed:'NETWORK_CHANGED'},adminGate:{message:'ADMIN_REQUIRED'}}, language:'ru'})};
      if (name === '../utils/tuneMemory') return {
        read:(key,fallback)=>key==='mode'?runMode:key==='pair'?recent:key==='mediaCheck'?media!==undefined:key==='manualVoice'?manualVoice:fallback,
        preferences:()=>({favorites:[],history:[{mode:'full',ids:recent}],ratings}),change(){},ordered:ids=>ids,
      };
      if (name === '../utils/network') return {readNetwork: async () => network, preferCandidate: ids => ids};
      if (name === '../utils/watchdog') return model.api;
      if (name === '@tauri-apps/api/core') return {invoke};
      if (name === '../utils/error') return {formatErrorMessage:String};
      if (name.endsWith("/classifier")) return {shouldOfferClassifier: () => false};
      return {};
    },
  });
  installed.push(...ui.exports.AUTO_TUNE_CANDIDATES);
  const errors = [];
  await ui.exports.useAutoTune({onError: e => { if(e) errors.push(e); }}).startAutoTune();
  assert.deepEqual(errors, []);
  assert.deepEqual(saved, [{
    networkId:'lan-A', token:'verified', goal:'all', stable:'kinlay0-exp1', fast:'kinlay0-exp1',
  }]);
  assert(installed.indexOf('kinlay0-exp1') >= 8);
  const counts=[...installed,"current"].map(id=>model.probes.filter(x=>x===id).length);
  assert(counts.every(n=>n===2||n===7));
  assert.equal(counts.filter(n=>n===7).length,5);
  assert.equal(diagnostics.length,25);
  assert.equal(diagnostics.filter(x=>x.withVideo).length,5);
  assert.equal(model.probes.filter(x=>x==='kinlay0-exp1').length,7);
  assert.equal(model.snapshot().active_strategy, 'current');
  assert.equal(model.api.isProbeCycleRunning(), false);
  async function again(mode){
    runMode=mode;
    model.probes.length=0;
    saved.length=0;
    await ui.exports.useAutoTune({onError:e=>{if(e)errors.push(e)}}).startAutoTune();
    assert.deepEqual(errors,[]);
    assert.equal(model.snapshot().active_strategy,'current');
    assert.equal(model.api.isProbeCycleRunning(),false);
  }
  crashId='prism-ws';
  await again('full');
  assert(model.probes.includes(crashId));
  assert(model.probes.indexOf(crashId)<model.probes.lastIndexOf('kinlay0-exp1'));
  assert.equal(saved[0].stable,'kinlay0-exp1');
  assert.equal(model.snapshot().active_strategy,'current');
  crashId=null;
  await again('compare');
  assert.equal(saved.length,0);
  assert.equal(model.probes.length,14);
  assert(model.probes.every(id=>recent.includes(id)));
  await again('recent');
  assert(model.probes.every(id=>recent.includes(id)||id==='current'));
  assert.equal(saved[0].stable,'kinlay0-exp1');
  outcomes['kinlay0-exp1']=['blocked','blocked','blocked'];
  outcomes['tspu-max']=['operational','operational','operational'];
  await again('recent');
  assert(model.probes.includes('tspu-max'));
  assert.equal(saved[0].stable,'tspu-max');
  mix=true;
  delete outcomes['tspu-max'];
  outcomes['kinlay0-exp1']=['operational','blocked','blocked'];
  const recipes=['kinlay0-exp2','kinlay0-exp3'].map(id=>{
    outcomes[id]=['blocked','operational','operational'];
    const recipe='duo:kinlay0-exp1:'+id;
    outcomes[recipe]=['operational','operational','operational'];
    return recipe;
  });
  await again('full');
  for(const id of recipes)assert.equal(model.probes.filter(x=>x===id).length,7);
  assert.equal(saved.length,0,'HTTP success alone must not promote a pair');
  ratings[recipes[0]]='discord';
  ratings[recipes[1]]='good';
  await again('full');
  assert.equal(saved[0].stable,recipes[1]);
  recent.splice(0,recent.length,saved[0].stable);
  await again('recent');
  assert.equal(saved[0].stable,recent[0]);
  assert(model.probes.every(id=>id==='current'||id===recent[0]));
  mix=false;
  await again('full');
  assert(!model.probes.some(id=>id.startsWith('duo:')));
  outcomes['kinlay0-exp1']=['operational','operational','operational'];
  outcomes['kinlay0-exp2']=['operational','operational','operational'];
  media={video:'played',voice:'off'};
  await again('full');
  assert.equal(saved.length,1);
  media={video:'unknown',voice:'off'};
  await again('full');
  assert.equal(saved.length,0);
  manualVoice=true;
  for(media of [null,{video:'failed',voice:'both'},{video:'played',voice:'oneway'},{video:'unknown',voice:'unknown'},
    {video:'played',voice:'both',loss:8},{video:'played',voice:'both',jitter:95},{video:'played',voice:'both',ping:220}]){
    await again('full');
    assert.equal(saved.length,0);
  }
  media={video:'played',voice:'both',ping:31,loss:null,jitter:null};
  await again('full');
  assert.equal(saved.length,1);
  dropDiagnostics=true;
  await again('full');
  assert.equal(saved.length,0,'missing diagnostic replies must never produce a persisted winner');
  dropDiagnostics=false;
  forcedError=true;
  model.probes.length=0;saved.length=0;
  await ui.exports.useAutoTune({onError:e=>{if(e)errors.push(e)}}).startAutoTune();
  assert.deepEqual(errors,['NETWORK_CHANGED']);
  assert.deepEqual(expectedErrors,['Error: NETWORK_CHANGED']);
  assert.equal(model.probes.length,0,'rejected network-change IPC must halt before the next candidate');
  assert.equal(saved.length,0);
  assert.equal(model.snapshot().active_strategy,'current');
  assert.equal(model.api.isProbeCycleRunning(),false);
});
await check('a finalist must have all diagnostics and honest media statistics',()=>{
  const rows=Array.from({length:5},()=>probe('a','operational','operational','operational',[100,100,30]));
  const valid={gateway_ms:30,udp_received:5,video_attempted:false,video_mbps:null};
  const incomplete=goals.summarizeFinal(rows,'all',Array(4).fill(valid));
  assert.equal(goals.extraFailures(incomplete,'all'),1);
  assert.equal(goals.recommendable(incomplete,'all',{}),false);
  const complete=goals.summarizeFinal(rows,'all',Array(5).fill(valid));
  assert.equal(goals.recommendable(complete,'all',{}),true);
  assert.equal(goals.mediaPassed({video:'played',voice:'both',ping:null,loss:null,jitter:null},'all'),true);
  for(const metric of [{ping:-1},{loss:NaN},{jitter:Infinity},{loss:6}]){
    assert.equal(goals.mediaPassed({video:'played',voice:'both',...metric},'all'),false);
  }
  assert.equal(goals.mediaPassed(null,'all'),false);
});
await check('a lost CDN answer keeps the other fourteen timings and prevents a perfect result',()=>{
  const data=Array.from({length:5},()=>probe('a','operational','operational','operational',[100,100,30]));
  data[3].voice_ms=null;data[3].voice_status='blocked';
  const trial=goals.summarizeFinal(data,'all',[]);
  assert.equal(trial.completed,4);
  assert.equal(trial.mean,1120/14);
  assert(!goals.confirmsGoal(trial,'all'));
  const good=goals.summarizeFinal(data.map(r=>({...r,strategy_id:'b',voice_ms:120,voice_status:'operational'})),'all',[]);
  assert.equal(goals.rankTrials([trial,good],'all',false)[0].strategy_id,'b');
  assert(goals.keepWorking(good,{...good,strategy_id:'faster',mean:105},'all'));
  assert(!goals.keepWorking(good,{...good,strategy_id:'faster',mean:70},'all'));
});
await check('watchdog rollback requires two confirmed failures and respects intervention',async()=>{
  const {api}=fixture();
  const report=ok=>({youtube:{status:ok?'operational':'blocked'},discord:{status:'operational'}});
  const run=(sequence,intervene=()=>false)=>api.verifyAutomaticSwitch(2,async()=>intervene(),async()=>sequence.shift(),async()=>{});
  assert.equal(await run([report(false),report(false)]),'rollback');
  assert.equal(await run([report(false),report(true)]),'keep');
  let calls=0;
  assert.equal(await run([report(false),report(false)],()=>++calls===4),'cancel');
  assert.equal(await run([{youtube:{status:'blocked'},discord:{status:'blocked'}}]),'cancel');
});
await check('invalid stored settings cannot break tuning',()=>{
  const data={mode:'unknown',pair:[null,1],skipVideo:'false','n.all':{history:[null,{}],favorites:5,pin:[],ratings:null},'n.quality':[null,{score:500,at:1}]};
  const exports={};
  vm.runInNewContext(ts.transpileModule(read('src/utils/tuneMemory.ts'),{
    compilerOptions:{target:ts.ScriptTarget.ES2022,module:ts.ModuleKind.CommonJS}
  }).outputText,{exports,localStorage:{getItem:key=>JSON.stringify(data[key.slice(8)])}});
  assert.deepEqual(exports.preferences('n','all'),exports.empty());
  for(const [key,fallback] of Object.entries({mode:'full',pair:[],skipVideo:false,'n.quality':[]})){
    assert.equal(JSON.stringify(exports.read(key,fallback)),JSON.stringify(fallback));
  }
});
await check('VPN options preserve paths and reject invalid worker counts and timeouts',()=>{
  const exports={},auto={};
  vm.runInNewContext(ts.transpileModule(read('src/utils/vpnAutoTune.ts'),{
    compilerOptions:{target:ts.ScriptTarget.ES2022,module:ts.ModuleKind.CommonJS}
  }).outputText,{exports:auto,URL});
  const saved={apps:{mode:'only',selected:['app.exe','APP.exe','blocked.exe',null],blocked:['BLOCKED.exe','blocked.exe','']},probe:{kind:'HEAD',url:'file:///blocked',count:0,timeout:80}};
  vm.runInNewContext(ts.transpileModule(read('src/components/views/VpnOptions.tsx'),{
    compilerOptions:{jsx:ts.JsxEmit.React,target:ts.ScriptTarget.ES2022,module:ts.ModuleKind.CommonJS}
  }).outputText,{exports,URL,require:name=>name==='../../utils/vpnAutoTune'?auto:{},localStorage:{getItem:()=>JSON.stringify(saved)}});
  const {apps,probe}=exports.loadOptions();
  assert.equal(apps.mode,'only');
  assert.equal(apps.selected.length,1);
  assert.equal(apps.blocked.length,1);
  assert.equal(apps.blocked[0],'BLOCKED.exe');
  assert.equal(apps.selected[0],'app.exe');
  assert.equal(probe.url,exports.defaults.probe.url);
  assert.equal(probe.kind,'HEAD');
  assert.equal(probe.count,exports.defaults.probe.count);
  assert.equal(probe.timeout,exports.defaults.probe.timeout);
});
console.log(checked+' auto-tune checks passed');
