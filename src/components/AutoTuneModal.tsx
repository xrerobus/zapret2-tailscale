import { preferences, ordered, change, read, type RunMode } from '../utils/tuneMemory';
import { TunePanel, RatePreset } from './TunePanel';
import React, { useState, useCallback, useRef, useEffect } from "react";
import { createPortal } from "react-dom";
import { Sparkles, Zap, Loader2, X, HelpCircle, RotateCw } from "lucide-react";
import { invoke } from "@tauri-apps/api/core";
import {
  EngineSnapshot,
  ProbeStatus,
  StrategyProbeResult,
  StrategyScreenResult,
} from "../types";
import { ClassifierModal, ClassifierTargetRequest } from "./ClassifierModal";
import { ProbeStatusBadge } from "./ProbeStatusBadge";
import { shouldOfferClassifier } from "../utils/classifier";
import { NavTab } from "./Sidebar";
import { useI18n } from "../i18n";
import { formatErrorMessage } from "../utils/error";
import { preferCandidate, readNetwork } from '../utils/network';
import {
  installedCandidates,
  afterProbe,
  liveStatus,
  ownsEngine,
  restoreAfterCycle,
  runningPreset,
  sameRun,
  isProbeCycleRunning,
  setAutoTuneModalOpenFlag,
  setProbeCycleRunning,
} from "../utils/watchdog";

// Built-in order. installedCandidates appends saved custom profiles. The winws2
// lua presets (yt4k, discord-light, tspu-max) are included; sites-light
// is deliberately left out: the weakest tier cannot win YouTube/Discord
// probes, it is a manual pick for weak hardware.
// Exported: the watchdog's escalation cycle reuses this exact list
// instead of maintaining a second one.
export const AUTO_TUNE_CANDIDATES = [
  "flowseal-alt",
  "flowseal-alt11",
  "flowseal-fake-tls-auto",
  "zapret2-ru-ultimate",
  "flowseal-general",
  "yt4k",
  "discord-light",
  "tspu-max",
  "extsplit",
  "firstbyte",
  "prism",
  "orbit",
  "clone",
  "syndata",
  "ipfrag",
  // YouTube WS: resets the first googlevideo connection and shrinks
  // the retry's window so the server has to fragment its replies. It
  // costs speed by design, so it is probed only after the presets that
  // do not, and it will not win probes that do not measure video
  // download specifically.
  "wssize",
  "prism-ws",
  // Imported kinlay0 strategies: new techniques, probed after the
  // proven candidates — they exist for providers where the whole
  // standard pool fails.
  "kinlay0-double-fake",
  "kinlay0-double-fake-alt",
  "kinlay0-double-fake-alt2",
  "kinlay0-single-fake",
  "kinlay0-single-fake-alt",
  "kinlay0-hostfakesplit-ts",
  "kinlay0-hostfakesplit-ts-alt",
  // Second kinlay0 group: the ClientHello clone (EXP5), the EXP mix
  // and the continuations of known families, in translator order.
  "kinlay0-exp5",
  "kinlay0-exp",
  "kinlay0-alt14",
  "kinlay0-alt15",
  "kinlay0-alt16",
  "kinlay0-simple-fake-alt3",
  "kinlay0-simple-fake-alt4",
  "kinlay0-fake-tls-auto-alt4",
  "kinlay0-fake-tls-auto-alt5",
  "kinlay0-fake-tls-auto-alt6",
  "kinlay0-legacy10",
  "kinlay0-legacy11",
  "kinlay0-exp1",
  "kinlay0-exp2",
  "kinlay0-exp3",
  "kinlay0-exp4",
  "kinlay0-experimental-ts",
  // Third kinlay0 group, last: CIRCULAR/CIRCULAR1. The circular
  // orchestrator rotates between two desync chains per section when
  // the current one fails — a second controller on top of the
  // watchdog and auto-tune, so they are probed last.
  "kinlay0-circular",
  "kinlay0-circular1",
];

export type AutoTuneGoal = 'youtube' | 'discord' | 'all';
export const AUTO_TUNE_DEFAULT_GOAL: AutoTuneGoal = 'all';

function duoEnabled() {
  try { return localStorage.getItem('autotune.duo') !== 'off'; } catch { return true; }
}

export function duoCandidates(full: StrategyProbeResult[], screens: StrategyScreenResult[]): string[] {
  if (full.some(r => confirmsGoal(r, 'all'))) return [];
  // A full probe supersedes its earlier, lighter screen, even on failure.
  const rows = new Map<string, StrategyScreenResult | StrategyProbeResult>();
  for (const r of [...screens, ...full]) {
    if (r.strategy_id.startsWith('kinlay0-')) rows.set(r.strategy_id, r);
  }
  const valid = [...rows.values()].filter(measured);
  const timed=(ms:number|null|undefined):ms is number=>typeof ms==='number' && Number.isFinite(ms) && ms>=0;
  const youtube = valid.filter(r => r.youtube_status === 'operational' && timed(r.youtube_ms))
    .sort((a,b) => Number('voice_status' in b) - Number('voice_status' in a)
      || (a.youtube_ms ?? Infinity) - (b.youtube_ms ?? Infinity));
  const discordTime=(r:StrategyScreenResult|StrategyProbeResult)=>'voice_status' in r
    ? ((r.discord_ms??Infinity)+(r.voice_ms??Infinity))/2 : r.discord_ms??Infinity;
  const discord = valid.filter(r => r.discord_status === 'operational' && timed(r.discord_ms)
      && (!('voice_status' in r) || (r.voice_status === 'operational' && timed(r.voice_ms))))
    .sort((a,b) => Number('voice_status' in b) - Number('voice_status' in a)
      || discordTime(a) - discordTime(b));
  const pairs = youtube.flatMap((yt,i) => discord.flatMap((ds,j) => yt === ds ? [] :
    [{ id: `duo:${yt.strategy_id}:${ds.strategy_id}`, rank: i+j }]));
  return pairs.sort((a,b) => a.rank-b.rank).map(p => p.id);
}

function statusScore(status: ProbeStatus): number {
  return status === 'operational' ? 2 : status === 'degraded' ? 1 : 0;
}

export function probeGoalScore(result: StrategyProbeResult, goal: AutoTuneGoal): number {
  return goal === 'youtube' ? statusScore(result.youtube_status)
    : goal === 'discord' ? statusScore(result.discord_status) + statusScore(result.voice_status)
    : statusScore(result.youtube_status) + statusScore(result.discord_status) + statusScore(result.voice_status);
}

export function AutoTuneGoalSelect({ value, onChange, disabled, onStart }: {
  value: AutoTuneGoal;
  onChange: (goal: AutoTuneGoal) => void;
  disabled?: boolean;
  onStart?:(id:string)=>void;
}) {
  const { t, language } = useI18n();
  const [mix, setMix] = useState(duoEnabled);
  return <div className="flex flex-wrap items-center gap-2 text-[11px] text-ink3">
    <label className="flex items-center gap-1.5">
    <span>{t.diagnostics.autoTuneGoalLabel}</span>
    <select value={value} disabled={disabled}
      onChange={event => onChange(event.target.value as AutoTuneGoal)}
      className="rounded-control border border-line bg-cardin px-2 py-1 text-xs text-ink2 disabled:opacity-50">
      <option value="all">{t.diagnostics.autoTuneGoalAll}</option>
      <option value="youtube">{t.diagnostics.autoTuneGoalYoutube}</option>
      <option value="discord">{t.diagnostics.autoTuneGoalDiscord}</option>
    </select>
    </label>
    {value === 'all' && <label className="flex items-center gap-1.5 cursor-pointer rounded-control border border-line bg-cardin px-2 py-1">
      <input type="checkbox" className="accent-accent" disabled={disabled} checked={mix}
        onChange={e => {
          setMix(e.target.checked);
          try { localStorage.setItem('autotune.duo', e.target.checked ? 'on' : 'off'); } catch { /* optional */ }
        }}/>
      <Sparkles size={12} className="text-sun2" aria-hidden="true"/>
      {({ru:'Комбинировать стратегии',uk:'Поєднувати стратегії',en:'Combine strategies'})[language]}
    </label>}
    <TunePanel goal={value} disabled={disabled} onStart={onStart}/>
    {value === 'all' && mix && <details className="basis-full text-ink4">
      <summary className="cursor-pointer hover:text-ink2">
        {({ru:'Как работает подбор пары?',uk:'Як працює підбір пари?',en:'How are pairs selected?'})[language]}
      </summary>
      <p className="mt-1 max-w-md leading-relaxed">
        {({ru:'Если одного пресета не хватает, проверим до трёх пар из коллекции kinlay0. Берём правило YouTube из одного пресета, а Discord и остальные правила из другого. Запускать результат решаете вы.',
           uk:'Якщо одного пресета замало, перевіримо до трьох пар kinlay0. Правило YouTube беремо з одного пресета, Discord та решту правил з іншого. Ви самі вирішуєте, що запустити.',
           en:'If no preset passes, we test up to three kinlay0 pairs. One preset supplies the YouTube rule, the other supplies Discord and the remaining rules. You choose whether to start it.'})[language]}
      </p>
    </details>}
  </div>;
}

/** Ranked finalists after screening, in addition to early confirmations. */
export const AUTO_TUNE_FINALIST_LIMIT = 8;
/** Confirm a few viable screens before scanning the entire candidate pool. */
const AUTO_TUNE_EARLY_CONFIRM_LIMIT = 3;

// Either service may qualify a candidate for 'all'; a specific goal only
// ranks its own screen. Providers can restrict the services independently.
function screenStatusRank(status: ProbeStatus): number {
  switch (status) {
    case "operational":
      return 0;
    case "degraded":
      return 1;
    default:
      return 2;
  }
}

function compareScreenResults(a: StrategyScreenResult, b: StrategyScreenResult, goal: AutoTuneGoal): number {
  const statuses = (result: StrategyScreenResult) => goal === 'youtube' ? [result.youtube_status]
    : goal === 'discord' ? [result.discord_status] : [result.youtube_status, result.discord_status];
  const rank = (result: StrategyScreenResult) => statuses(result).reduce((sum, status) => sum + screenStatusRank(status), 0);
  const latency = (result: StrategyScreenResult) => {
    const metrics = goal === 'youtube' ? [[result.youtube_status, result.youtube_ms]]
      : goal === 'discord' ? [[result.discord_status, result.discord_ms]]
      : [[result.youtube_status, result.youtube_ms], [result.discord_status, result.discord_ms]];
    const values = metrics.filter(([status, ms]) => screenStatusRank(status as ProbeStatus) < 2 && typeof ms === 'number')
      .map(([, ms]) => ms as number);
    return values.length ? Math.floor(values.reduce((sum, ms) => sum + ms, 0) / values.length) : Number.MAX_SAFE_INTEGER;
  };
  return (
    rank(a) - rank(b) || latency(a) - latency(b)
  );
}

function measured(result: StrategyScreenResult): boolean {
  return result.engine_running && result.error == null;
}

function isViableScreen(r: StrategyScreenResult, goal: AutoTuneGoal = AUTO_TUNE_DEFAULT_GOAL): boolean {
  return (
    measured(r) &&
    (goal === 'youtube' ? [r.youtube_status] : goal === 'discord' ? [r.discord_status]
      : [r.youtube_status, r.discord_status]).some(status => status === 'operational' || status === 'degraded')
  );
}

function selectFinalists(
  screened: StrategyScreenResult[],
  limit: number = AUTO_TUNE_FINALIST_LIMIT,
  goal: AutoTuneGoal = AUTO_TUNE_DEFAULT_GOAL,
): StrategyScreenResult[] {
  return [...screened].filter(result => isViableScreen(result, goal)).sort((a, b) => compareScreenResults(a, b, goal)).slice(0, limit);
}

function confirmsGoal(res: StrategyProbeResult, goal: AutoTuneGoal): boolean {
  if (!measured(res)) return false;
  return goal === 'youtube' ? res.youtube_status === 'operational'
    : goal === 'discord' ? res.discord_status === 'operational' && res.voice_status === 'operational'
    : res.youtube_status === 'operational' && res.discord_status === 'operational' && res.voice_status === 'operational';
}

function compareGoalResults(a: StrategyProbeResult, b: StrategyProbeResult, goal: AutoTuneGoal): number {
  const latency = (result: StrategyProbeResult) => {
    const metrics = goal === 'youtube' ? [[result.youtube_status, result.youtube_ms]]
      : goal === 'discord' ? [[result.discord_status, result.discord_ms], [result.voice_status, result.voice_ms]]
      : [[result.youtube_status, result.youtube_ms], [result.discord_status, result.discord_ms], [result.voice_status, result.voice_ms]];
    const values = metrics.filter(([status, ms]) => (status === 'operational' || status === 'degraded') && typeof ms === 'number')
      .map(([, ms]) => ms as number);
    return values.length ? values.reduce((sum, value) => sum + value, 0) / values.length : Number.MAX_SAFE_INTEGER;
  };
  return Number(measured(b)) - Number(measured(a)) || probeGoalScore(b, goal) - probeGoalScore(a, goal) || latency(a) - latency(b);
}


type ExtraCheck = { gateway_ms:number|null; udp_received:number|null; video_mbps:number|null; video_attempted:boolean; video_status?:string; control_bytes?:number|null;control_ms?:number|null };
type MediaResult = {video:'off'|'disabled'|'played'|'manual'|'unknown'|'failed';voice:'off'|'network'|'unknown'|'both'|'oneway'|'bad';
  startup_ms:number|null;stalls:number;ping:number|null;loss:number|null;jitter:number|null};
type Trial = StrategyProbeResult & { mean?:number; jitter?:number; samples?:number[]; checks?:ExtraCheck[]; finalist?:boolean; completed?:number; media?:MediaResult|null };

function mediaPassed(m:MediaResult|null,goal:AutoTuneGoal){
  // Unknown call statistics are not zero; manual two-way audio is evidence.
  const within=(value:number|null|undefined,max:number)=>
    value==null || (Number.isFinite(value) && value>=0 && value<=max);
  return !!m && (goal==='discord'||m.video==='played'||m.video==='manual'||m.video==='disabled')
    && (goal==='youtube'||m.voice==='network'||(m.voice==='both' && within(m.ping,200) && within(m.loss,5) && within(m.jitter,60)));
}

function shortlist(rows: Trial[], goal: AutoTuneGoal, current?:string|null, ratings:Record<string,string>={}) {
  const valid = rows.filter(r=>measured(r)&&r.samples&&probeGoalScore(r,goal)>0);
  const rating = (r:Trial) => ratings[r.strategy_id]==='good'?1:
    ratings[r.strategy_id] && (goal==='all'||ratings[r.strategy_id]===goal)?-1:0;
  const selected=new Set<string>();
  const byQuality=(stable:boolean)=>rankTrials(valid,goal,stable).sort((a,b)=>
    Number(confirmsGoal(b,goal))-Number(confirmsGoal(a,goal)) ||
    probeGoalScore(b,goal)-probeGoalScore(a,goal) || rating(b)-rating(a));
  const stable=byQuality(true), speed=byQuality(false);
  for(let i=0;i<valid.length && selected.size<5;i++){
    selected.add(stable[i].strategy_id);
    if(selected.size<5)selected.add(speed[i].strategy_id);
  }
  if(current && rows.some(r=>r.strategy_id===current && measured(r)))selected.add(current);
  return [...selected];
}

function summarizeFinal(rows:StrategyProbeResult[], goal:AutoTuneGoal, checks:ExtraCheck[]):Trial {
  if(rows.length!==5 || rows.some(r=>r.strategy_id!==rows[0].strategy_id))throw Error('Incomplete final');
  const out:Trial={...rows[0],finalist:true,checks,completed:rows.filter(r=>confirmsGoal(r,goal)).length};
  const totals=rows.map(()=>0), counts=rows.map(()=>0);
  let spread=0;
  for(const name of ['youtube','discord','voice'] as const){
    const status=`${name}_status` as const, ms=`${name}_ms` as const;
    const values=rows.map(r=>r[ms]).filter((n):n is number=>typeof n==='number'&&Number.isFinite(n));
    out[status]=rows.reduce((worst,r)=>statusScore(r[status])<statusScore(worst)?r[status]:worst,rows[0][status]);
    out[ms]=values.length?Math.round(values.reduce((a,b)=>a+b)/values.length):null;
    if(goal!=='all' && (goal==='youtube')!==(name==='youtube'))continue;
    if(values.length!==5)out[status]='blocked';
    if(values.length>1)spread=Math.max(spread,Math.max(...values)-Math.min(...values));
    rows.forEach((r,i)=>{
      const value=r[ms];
      if(value!=null && Number.isFinite(value) && statusScore(r[status])){totals[i]+=value;counts[i]++}
    });
  }
  if(rows.some(r=>!measured(r)))out.engine_running=false;
  out.score=probeGoalScore(out,'all');
  out.average_ping_ms=null;
  const count=counts.reduce((a,b)=>a+b,0);
  if(count && measured(out)){
    out.mean=totals.reduce((a,b)=>a+b)/count;
    out.samples=totals.flatMap((v,i)=>counts[i]?[Math.round(v/counts[i])]:[]);
    out.average_ping_ms=Math.round(out.mean);
    out.jitter=spread;
  }
  return out;
}

function recommendable(row:Trial,goal:AutoTuneGoal,ratings:Record<string,string>){
  if(row.media!==undefined&&!mediaPassed(row.media,goal))return false;
  if(!row.samples || !confirmsGoal(row,goal) || extraFailures(row,goal))return false;
  const rating=ratings[row.strategy_id];
  if(row.strategy_id.startsWith('duo:'))return rating==='good' && confirmsGoal(row,'all');
  return !rating || rating==='good' || (goal!=='all' && rating!==goal);
}

function extraFailures(r:Trial,goal:AutoTuneGoal){
  const checks=r.checks??[];
  // A missing IPC reply is not a successful diagnostic.
  const missing=r.finalist?Math.max(0,(goal==='youtube'?2:5)-checks.length):0;
  return missing+checks.reduce((n,c)=>n+Number(goal!=='youtube'&&c.gateway_ms==null)
    +Number(goal!=='discord'&&c.video_attempted&&c.video_mbps==null),0);
}

function keepWorking(current: Trial|undefined, best:Trial|null, goal:AutoTuneGoal){
  return !!(current && best && current.strategy_id!==best.strategy_id && current.mean && best.mean &&
    confirmsGoal(current,goal) && extraFailures(current,goal)<=extraFailures(best,goal)
    && best.mean >= current.mean*0.9 && (current.jitter??Infinity)<=Math.max(60,(best.jitter??0)*2));
}



function combineTrials(first: StrategyProbeResult, second: StrategyProbeResult, goal: AutoTuneGoal): Trial {
  if (!measured(first) || !measured(second) || first.strategy_id !== second.strategy_id)
    return { ...second, engine_running: false };
  const out: Trial = { ...second };
  const fields = ['youtube', 'discord', 'voice'] as const;
  const times = [0, 0];
  let count = 0, jitter = 0, missing = false;
  for (const service of fields) {
    const status = `${service}_status` as const;
    const ms = `${service}_ms` as const;
    if (statusScore(first[status]) < statusScore(second[status])) out[status] = first[status];
    const a = first[ms], b = second[ms];
    const relevant = goal === 'all' || (goal === 'youtube') === (service === 'youtube');
    if (a == null || b == null || !Number.isFinite(a) || !Number.isFinite(b)) {
      out[ms] = null;
      if (relevant && statusScore(out[status])) missing = true;
      continue;
    }
    out[ms] = Math.round((a + b) / 2);
    if (!relevant || !statusScore(out[status])) continue;
    times[0] += a;
    times[1] += b;
    jitter = Math.max(jitter, Math.abs(a - b));
    count++;
  }
  out.score = probeGoalScore(out, 'all');
  out.average_ping_ms = null;
  if (count && !missing) {
    out.mean = (times[0] + times[1]) / (2 * count);
    out.average_ping_ms = Math.round(out.mean);
    out.samples = [Math.round(times[0] / count), Math.round(times[1] / count)];
    out.jitter = jitter;
  }
  return out;
}

function rankTrials(rows: Trial[], goal: AutoTuneGoal, stable: boolean) {
  const coverage = (r: Trial) => (goal === 'discord' ? 0 : Number(statusScore(r.youtube_status) > 0))
    + (goal === 'youtube' ? 0 : Number(statusScore(r.discord_status) > 0) + Number(statusScore(r.voice_status) > 0));
  return [...rows].sort((a,b) => Number(measured(b)) - Number(measured(a))
    || (b.completed??0)-(a.completed??0)
    || coverage(b) - coverage(a) || probeGoalScore(b, goal) - probeGoalScore(a, goal)
    || Number(b.finalist===true)-Number(a.finalist===true)
    || extraFailures(a,goal)-extraFailures(b,goal)
    || (stable ? (a.jitter ?? Infinity) - (b.jitter ?? Infinity) : 0)
    || (a.mean ?? Infinity) - (b.mean ?? Infinity)
    || (a.jitter ?? Infinity) - (b.jitter ?? Infinity)
    || compareGoalResults(a, b, goal));
}

function finalIds(ids: string[], screens: StrategyScreenResult[], confirmed: Set<string>, quick: boolean, goal: AutoTuneGoal) {
  if (!quick) return ids.filter(id => !confirmed.has(id));
  return selectFinalists(screens.filter(r => !confirmed.has(r.strategy_id)), AUTO_TUNE_FINALIST_LIMIT, goal)
    .map(r => r.strategy_id);
}

// Scope cancellation to one invocation, including delayed IPC commands.
let mediaSequence=0;

export interface UseAutoTuneOptions {
  goal?: AutoTuneGoal;
  onSelectAndStartStrategy?: (strategyId: string) => void;
  onNavigateTab?: (tab: NavTab) => void;
  /** Sink for user-initiated action errors (auto-tune pre-check failures). */
  onError?: (message: string | null) => void;
}

export interface UseAutoTuneResult {
  isAutoTuning: boolean;
  startAutoTune: () => void;
  /** The results modal (portal) plus the classifier modal it can offer. */
  autoTuneModal: React.ReactNode;
}

/**
 * Auto-tune: real per-strategy probing. The engine restarts on each
 * candidate, so connections drop during the run and the original state
 * is restored at the end (even on cancel or error). Extracted from
 * DiagnosticsCard so the dashboard's «Подобрать автоматически» button
 * opens the exact same modal with the exact same cycle; each host
 * component owns an instance, and the shared probe lock in
 * utils/watchdog keeps two cycles from ever interleaving.
 */
export function useAutoTune({
  goal = AUTO_TUNE_DEFAULT_GOAL,
  onSelectAndStartStrategy,
  onNavigateTab,
  onError,
}: UseAutoTuneOptions): UseAutoTuneResult {
  const { t, language } = useI18n();
  const duoLabel = ({ru:'Комбинация',uk:'Комбінація',en:'Combination'})[language];
  const [autoTuneIssue, setAutoTuneIssue] = useState<string | null>(null);
  const [autoTuneInterrupted, setAutoTuneInterrupted] = useState(false);
  const reportError = useCallback(
    (message: string | null) => {
      setAutoTuneIssue(message);
      onError?.(message);
    },
    [onError]
  );

  const [isAutoTuning, setIsAutoTuning] = useState(false);
  const [autoTuneProgress, setAutoTuneProgress] = useState<{
    phase: "screen" | "final" | "duo";
    index: number;
    total: number;
    id: string;
  } | null>(null);
  const [resultNet, setResultNet] = useState<string|null>(null);
  const [probeResults, setProbeResults] = useState<Trial[] | null>(null);
  const [baseline,setBaseline]=useState<StrategyProbeResult>();
  // Keep the measured goal with the results, even if the launch selector changes.
  const [runGoal, setRunGoal] = useState<AutoTuneGoal>(goal);
  // Phase-1 screens: kept for the classifier gate when phase 2 is
  // skipped (total screen failure) — the screened evidence is what makes
  // that failure honest and classifiable.
  const [screenResults, setScreenResults] = useState<StrategyScreenResult[] | null>(null);
  const [isAutoTuneModalOpen, setIsAutoTuneModalOpen] = useState(false);
  // Fast mode confirms early candidates before scanning the whole pool.
  const autoTuneCancelRef = useRef(false);
  const autoTuneRunningRef = useRef(false);
  // Navigating away unmounts the only UI that can cancel this loop. Finish
  // the current measurement, then run the normal restore path and release it.
  const mediaRequest=useRef<string|null>(null);
  useEffect(() => () => {
    autoTuneCancelRef.current = true;
    if(mediaRequest.current)void invoke('cancel_media',{requestId:mediaRequest.current}).catch(()=>{});
  }, []);

  // Block classifier hint (§5): offered after an honest auto-tune
  // failure, behind the §5.2 gate in utils/classifier.
  const [classifierReq, setClassifierReq] = useState<ClassifierTargetRequest | null>(null);
  const [isClassifierOpen, setIsClassifierOpen] = useState(false);
  const [classifierBusy, setClassifierBusy] = useState(false);

  const handleOfferClassifier = useCallback(() => {
    // §4.2: another cycle (watchdog) may have claimed the probe lock
    // since the results rendered — never start on top of it.
    if (isProbeCycleRunning()) {
      setClassifierBusy(true);
      return;
    }
    setClassifierBusy(false);
    setClassifierReq(runGoal === 'discord'
      ? { target: 'discord', targetName: 'Discord' }
      : { target: 'youtube', targetName: 'YouTube' });
    setIsClassifierOpen(true);
  }, [runGoal]);

  // Publish the modal state for the watchdog: it never ticks while the
  // manual modal is open, and never starts a cycle under it. The
  // cleanup matters: the host unmounts when the user leaves the tab,
  // and a leaked "open" flag would silence the watchdog indefinitely.
  useEffect(() => {
    if (!isAutoTuneModalOpen) return;
    setAutoTuneModalOpenFlag(true);
    return () => setAutoTuneModalOpenFlag(false);
  }, [isAutoTuneModalOpen]);

  const handleAutoTune = useCallback(async () => {
    // Ref guard, set synchronously: the state guard alone is stale until
    // re-render, so a double click before then would start two loops
    // whose probes interleave and get attributed to the wrong strategy.
    if (autoTuneRunningRef.current) return;
    // The watchdog escalation cycle owns the same probe lock: a probe
    // restarts the engine, so two loops must never interleave. Claimed
    // synchronously here, cleared in the pre-check aborts and the loop
    // finally below.
    if (isProbeCycleRunning()) {
      reportError(t.diagnostics.autoTuneBusy);
      return;
    }
    setProbeCycleRunning(true);
    autoTuneRunningRef.current = true;
    autoTuneCancelRef.current = false;
    reportError(null);

    // Pre-check: read the starting state for the restore step. Starting /
    // Stopping are waited out (up to ~5s); anything else aborts, since a
    // probe started mid-transition would measure the wrong engine.
    // No elevation refusal here: with a running engine probing works
    // (elevated GUI or attached svc), and without elevation the first
    // probe fails fast with ADMIN_REQUIRED, which aborts the loop below.
    let initial: EngineSnapshot;
    let candidates: string[];
    let networkId: string | null = null;
    let selectionToken: string | null = null;
    let priority: string | undefined;
    const mode=read<RunMode>('mode','full');
    let cached:string[]=[];
    let prefs=preferences(null,goal);
    try {
      let st = await liveStatus();
      for (
        let i = 0;
        i < 10 && !autoTuneCancelRef.current && (st.state === "starting" || st.state === "stopping");
        i++
      ) {
        await new Promise((r) => setTimeout(r, 500));
        st = await liveStatus();
      }
      if (st.state === "starting" || st.state === "stopping") {
        reportError(t.diagnostics.autoTuneBusy);
        autoTuneRunningRef.current = false;
        setProbeCycleRunning(false);
        return;
      }
      initial = st;
      if (st.active_custom_args || (st.state === 'running' && !runningPreset(st))) {
        throw new Error(t.diagnostics.autoTuneCustom);
      }
      candidates = await installedCandidates(AUTO_TUNE_CANDIDATES);
      const network = await readNetwork().catch(() => null);
      networkId = network?.id ?? null;
      selectionToken = network?.selection_token ?? null;
      candidates = preferCandidate(candidates, network, goal);
      prefs=preferences(networkId,goal);
      setResultNet(networkId);
      priority = prefs.pin || network?.preferred_strategies?.[goal] || network?.preferred_strategy || undefined;
      const recent=prefs.history.find(h=>h.mode!=='compare')?.ids??[];
      if(goal==='all' && mode!=='compare' && duoEnabled()){
        const approved=prefs.lastPair&&prefs.ratings[prefs.lastPair]==='good'?prefs.lastPair:undefined;
        const recipes=[...new Set([approved,priority,...recent].filter((id):id is string=>!!id && id.startsWith('duo:')))];
        if(recipes.length){
          const valid=await invoke<string[]>('compatible_duos',{ids:recipes});
          candidates=[...new Set([...valid,...candidates])];
        }
      }
      candidates=ordered(candidates,prefs);
      cached=recent.filter(id=>candidates.includes(id)).slice(0,5);
      if(mode==='compare'){
        const pair=read<string[]>('pair',[]);
        const installed=await installedCandidates(pair);
        candidates=[...new Set(pair.filter(id=>installed.includes(id)))];
        if(candidates.length!==2)throw Error('Выберите два разных установленных пресета');
      }
    } catch (err) {
      console.error("Auto-tune pre-check error:", err);
      reportError(formatErrorMessage(err));
      autoTuneRunningRef.current = false;
      setProbeCycleRunning(false);
      return;
    }

    setIsAutoTuning(true);
    setAutoTuneInterrupted(false);
    setRunGoal(goal);
    setProbeResults(null);
    setBaseline(undefined);
    setScreenResults(null);
    setClassifierBusy(false);
    setIsAutoTuneModalOpen(true);
    const results: Trial[] = [];
    const screened: StrategyScreenResult[] = [];
    const confirmed = new Set<string>();
    let probedAny = false;
    let owned = initial;
    // Check before every launch, including the first finalist. A tray action
    // can change the process while a slow screen is still returning to JS.
    const canContinue = async () => {
      if (autoTuneCancelRef.current) return false;
      const current = await liveStatus();
      if (autoTuneCancelRef.current) return false;
      if (!(probedAny ? ownsEngine(current, owned) : sameRun(current, initial))) return false;
      owned = current;
      return true;
    };
    // ADMIN_REQUIRED / SVC_UNREACHABLE aborts the whole run (both
    // phases): without elevation — or without a reachable svc — no
    // probe can measure anything, and phase 2 would only repeat the
    // same failure on the finalists.
    let aborted = false;
    let earlyWinner = false;
    // Rejected IPC and returned error results must stop the same fatal failures.
    const handleProbeFailure=(error:string|null|undefined)=>{
      if(!error)return;
      if(/\bNETWORK_[A-Z_]+\b/.test(error)){
        reportError(t.network.changed);
        aborted=true;
      }else if(/\b(?:ENGINE_CHANGED|APP_EXITING|PROBE_BUSY)\b/.test(error)){
        aborted=true;
      }else if(error.includes('SVC_UNREACHABLE')){
        reportError(error);
        aborted=true;
      }else if(error.includes('ADMIN_REQUIRED')){
        reportError(t.adminGate.message);
        aborted=true;
      }
    };
    const probeOnce = async (id: string, reuseRunning: boolean): Promise<boolean> => {
      confirmed.add(id);
      try {
        const res = await invoke<StrategyProbeResult>("probe_strategy", {
          strategyId: id, expected: owned, reuseRunning, networkId,
        });
        if (res == null || typeof res !== "object") {
          throw new Error("Проверка не вернула результат");
        }
        results.push(res);
        owned = afterProbe(owned, res);
        handleProbeFailure(res.error);
        return !aborted && confirmsGoal(res, goal);
      } catch (err) {
        console.error("Probe error:", err);
        const message=formatErrorMessage(err);
        handleProbeFailure(message);
        results.push({
          strategy_id: id, engine_pid: null, strategy_name: id,
          youtube_status: "blocked", youtube_ms: null,
          discord_status: "blocked", discord_ms: null,
          voice_status: "blocked", voice_ms: null,
          score: 0, average_ping_ms: null, engine_running: false,
          error: message,
        });
        return false;
      }
    };
    // Two separate starts, so warm connections cannot decide the winner.
    const confirmCandidate = async (id: string, reuseRunning: boolean) => {
      await probeOnce(id, reuseRunning);
      const first = results[results.length - 1];
      if (aborted || !measured(first) || !probeGoalScore(first, goal)) return false;
      if (!await canContinue()) { aborted = true; return false; }
      setAutoTuneProgress(prev => prev && { ...prev, id: first.strategy_name + ' · 2/2' });
      await probeOnce(id, false);
      const second = results.pop()!;
      const combined = combineTrials(first, second, goal);
      results[results.length - 1] = combined;
      return !aborted && confirmsGoal(combined, goal);
    };
    try {
      const original=runningPreset(initial)?initial.active_strategy:null;
      const manual=mode==='compare';
      const quick=mode==='quick';
      if(!quick){
        const scan=async(ids:string[])=>{
          const first:Trial[]=[];
          for(const [i,id] of ids.entries()){
            if(aborted||!await canContinue()){aborted=true;return}
            setAutoTuneProgress({phase:'final',index:i+1,total:ids.length,id:'1/2 · '+id});
            probedAny=true;
            await probeOnce(id,i===0 && id===original && results.length===0);
            first.push(results[results.length-1]);
          }
          const viable=first.filter(r=>measured(r)&&probeGoalScore(r,goal)>0);
          for(const [i,r] of viable.entries()){
            if(aborted||!await canContinue()){aborted=true;return}
            setAutoTuneProgress({phase:'final',index:i+1,total:viable.length,id:'2/2 · '+r.strategy_name});
            await probeOnce(r.strategy_id,false);
            results[results.indexOf(r)]=combineTrials(r,results.pop()!,goal);
          }
        };
        if(mode==='recent' && cached.length){
          await scan([...new Set([...(original?[original]:[]),...cached])]);
        }
        if(!aborted && !results.some(r=>confirmsGoal(r,goal))){
          await scan([...new Set([...(original&&!manual?[original]:[]),...candidates])].filter(id=>!confirmed.has(id)));
        }
        candidates=[];
        if(original)setBaseline(results.find(r=>r.strategy_id===original));
      }
      if (quick && runningPreset(initial) && initial.active_strategy && await canContinue()) {
        const id=initial.active_strategy;
        setAutoTuneProgress({phase:'final',index:1,total:1,id});
        probedAny=true;
        const perfect=await confirmCandidate(id,true);
        setBaseline(results[0]);
        earlyWinner = perfect && quick
          && (!priority || priority === id || !candidates.includes(priority));
        candidates=candidates.filter(key=>key!==id);
      }
      // Only quick mode uses lightweight screening.
      for (let i = 0; !aborted && !earlyWinner && quick && i < candidates.length; i++) {
        if (!await canContinue()) {
          aborted = true;
          break;
        }
        const id = candidates[i];
        setAutoTuneProgress({ phase: "screen", index: i + 1, total: candidates.length, id });
        probedAny = true;
        try {
          const res = await invoke<StrategyScreenResult>("probe_strategy_screen", { strategyId: id, expected: owned, networkId });
          if (res == null || typeof res !== "object") {
            // Same null-transport guard as the full probe below: a null
            // entry would crash the ranking comparator.
            throw new Error("Проверка не вернула результат");
          }
          screened.push(res);
          owned = afterProbe(owned, res);
          handleProbeFailure(res.error);
          if(aborted)break;
          // Confirm while the screened process is still running. Limit
          // early work so difficult networks retain the ranked fallback.
          if (quick && confirmed.size < AUTO_TUNE_EARLY_CONFIRM_LIMIT && isViableScreen(res, goal)) {
            if (!await canContinue()) {
              aborted = true;
              break;
            }
            setAutoTuneProgress({ phase: "final", index: confirmed.size + 1, total: AUTO_TUNE_EARLY_CONFIRM_LIMIT, id });
            const perfect = await confirmCandidate(id, true);
            if (aborted) break;
            if (perfect && quick) {
              earlyWinner = true;
              break;
            }
          }
        } catch (err) {
          console.error("Screen error:", err);
          const message=formatErrorMessage(err);
          handleProbeFailure(message);
          screened.push({
            strategy_id: id,
            engine_pid: null,
            strategy_name: id,
            youtube_status: "blocked",
            youtube_ms: null,
            discord_status: 'blocked',
            discord_ms: null,
            engine_running: false,
            error: message,
          });
        }
      }
      // Full mode bypasses lightweight screening entirely.
      const finalists = aborted || autoTuneCancelRef.current || earlyWinner ? []
        : finalIds(candidates, screened, confirmed, quick, goal);
      for (let i = 0; i < finalists.length; i++) {
        if (!await canContinue()) {
          aborted = true;
          break;
        }
        const id = finalists[i];
        setAutoTuneProgress({ phase: "final", index: i + 1, total: finalists.length, id });
        probedAny = true;
        const perfect = await confirmCandidate(id, false);
        if (aborted || (quick && perfect)) break;
      }
      if (!aborted && !autoTuneCancelRef.current && !manual && goal === 'all' && duoEnabled()) {
        const ids = duoCandidates(results, screened).filter(id=>!confirmed.has(id));
        const pairs = ids.length ? await invoke<string[]>('compatible_duos', { ids, distinct:true }) : [];
        for (const [index, id] of pairs.entries()) {
          if (!await canContinue()) { aborted = true; break; }
          const names = id.split(':').slice(1).map(key => screened.find(s => s.strategy_id === key)?.strategy_name ?? key);
          setAutoTuneProgress({ phase: 'duo', index: index+1, total: pairs.length, id: names.join(' + ') });
          probedAny = true;
          const perfect = await confirmCandidate(id, false);
          if (aborted || (quick && perfect)) break;
        }
      }
      if(!aborted && !autoTuneCancelRef.current && !quick){
        const picks=manual?results.filter(measured).map(r=>r.strategy_id):
          shortlist(results,goal,original,prefs.ratings);
        if(!manual && prefs.pin && !picks.includes(prefs.pin) && results.some(r=>r.strategy_id===prefs.pin&&r.samples&&confirmsGoal(r,goal))){
          const index=picks.length-1-Number(picks[picks.length-1]===original);
          if(index>=0)picks[index]=prefs.pin;
        }
        const series=new Map(picks.map(id=>[id,{rows:[] as Trial[],checks:[] as ExtraCheck[]}]));
        let index=0;
        for(let round=0;round<5 && !aborted;round++){
          const order=[...picks];
          for(let i=order.length-1;i>0;i--){
            const j=Math.floor(Math.random()*(i+1));
            [order[i],order[j]]=[order[j],order[i]];
          }
          for(const id of order){
            if(aborted||!await canContinue()){aborted=true;break}
            const group=series.get(id)!;
            setAutoTuneProgress({phase:'final',index:++index,total:5*picks.length,id:(round+1)+'/5 · '+(results.find(r=>r.strategy_id===id)?.strategy_name??id)});
            await probeOnce(id,false);
            const row=results.pop()!;
            group.rows.push(row);
            if(!aborted && measured(row) && row.engine_pid && (goal!=='youtube' || round===0 || round===4)){
              const checks=await invoke<ExtraCheck>('finalist_diagnostics',{strategyId:id,pid:row.engine_pid,networkId,
                withVideo:round===0 && goal!=='discord' && !read<boolean>('skipVideo',false)});
              if(checks)group.checks.push(checks);
            }
          }
        }
        if(!aborted)for(const [id,group] of series){
          const row=summarizeFinal(group.rows,goal,group.checks);
          results[results.findIndex(r=>r.strategy_id===id)]=row;
          if(id===original)setBaseline(row);
        }
        const manualVoice=goal!=='youtube' && read('manualVoice',false);
        const liveVideo=goal!=='discord' && read('mediaCheck',true);
        if(!aborted && (liveVideo||manualVoice)){
          const leaders=rankTrials(results.filter(r=>r.finalist&&recommendable(r,goal,prefs.ratings)),goal,true);
          // A failed or skipped live check must never promote an untested runner-up.
          for(const row of results)row.media=null;
          const leader=leaders[0];
          if(leader && await canContinue()){
            const id=leader.strategy_id;
            const mediaGoal=manualVoice?(liveVideo?'all':'discord'):'youtube';
            setAutoTuneProgress({phase:'final',index:1,total:1,id:leader.strategy_name+' · '+(mediaGoal==='all'?'YouTube / Discord':liveVideo?'YouTube':'Discord')+' ↗'});
            const ready=await probeOnce(id,false);
            const current=results.pop()!;
            if(ready && current.engine_pid && await canContinue()){
              const requestId=Date.now().toString(36)+'-'+(++mediaSequence).toString(36);
              mediaRequest.current=requestId;
              try{
                const media=await invoke<MediaResult|null>('check_media',{strategyId:id,pid:current.engine_pid,goal:mediaGoal,networkId,chrome:read('mediaChrome',true),requestId});
                leader.media=media && !manualVoice && goal==='all' && media.voice==='off'
                  ? {...media,voice:'network'} : media && !liveVideo && goal==='all'
                    ? {...media,video:'disabled'} : media;
              }finally{mediaRequest.current=null}
            }
          }
        }
      }
    } catch (err) {
      aborted = true;
      reportError(formatErrorMessage(err));
    } finally {
      // Restore only what the loop itself left behind. The user may have
      // intervened while a probe was in flight (started or stopped the
      // engine by hand): re-read the state and never override their choice.
      if (probedAny) {
        try {
          if (runningPreset(initial)) {
            const restored = await restoreAfterCycle(initial, owned);
            if (restored.state === 'failed') reportError(t.diagnostics.autoTuneRestoreFailed);
            if (restored.state !== 'restored') aborted = true;
          } else {
            const current = await liveStatus();
            if (ownsEngine(current, owned)) {
              if (current.state !== 'stopped') await invoke('stop_supervisor', { expected: current });
            } else aborted = true;
          }
        } catch (err) {
          aborted = true;
          if (formatErrorMessage(err) !== 'ENGINE_CHANGED') reportError(formatErrorMessage(err));
        }
      }
      // Only a completed search can update the network, after restoration.
      if (!aborted && !autoTuneCancelRef.current && networkId && selectionToken && mode!=='compare') {
        const eligible = results.filter(r => (!results.some(x=>x.finalist)||r.finalist) && recommendable(r,goal,prefs.ratings));
        if (eligible.length) {
          const stable = rankTrials(eligible, goal, true)[0].strategy_id;
          const fast = rankTrials(eligible, goal, false)[0].strategy_id;
          try {
            await invoke('remember_network_selection', {
              networkId, token: selectionToken, goal, stable, fast,
            });
          } catch (error) {
            if (/NETWORK_(CHANGED|CONFIGURATION_CHANGED)/.test(String(error))) {
              aborted = true;
              reportError(t.network.changed);
            } else reportError(formatErrorMessage(error));
          }
        }
      }
      // Interrupted runs are not evidence of blocking or a valid winner.
      if (autoTuneCancelRef.current) setIsAutoTuneModalOpen(false);
      else if (aborted) {
        // Keep the reason visible; partial results must never be selectable.
        setAutoTuneInterrupted(true);
        setProbeResults([]);
        setScreenResults(null);
      } else {
        // The results panel is hidden during the run. Publish once after
        // restoration, retaining first-round errors if nobody qualified.
        const hasFinalists=results.some(r=>r.finalist);
        const top=rankTrials(results.filter(r=>(!hasFinalists||r.finalist)&&recommendable(r,goal,prefs.ratings)),goal,true);
        const best=top.find(r=>!results.some(x=>x.finalist)||r.finalist);
        if(networkId && best){
          const quick=rankTrials(top.filter(r=>!best.finalist||r.finalist),goal,false)[0];
          const entry={at:Date.now(),stable:best.strategy_id,fast:quick.strategy_id,mean:best.average_ping_ms??0,mode,
            ids:top.slice(0,5).map(r=>r.strategy_id)};
          change(networkId,goal,{history:[entry,...prefs.history].slice(0,30)});
        }
        setScreenResults(screened);
        setProbeResults(results);
      }
      setIsAutoTuning(false);
      setAutoTuneProgress(null);
      autoTuneRunningRef.current = false;
      setProbeCycleRunning(false);
      void readNetwork().catch(() => {});
    }
  }, [t, reportError, goal]);

  const handleCancelAutoTune = useCallback(() => {
    autoTuneCancelRef.current = true;
    if(mediaRequest.current)void invoke('cancel_media',{requestId:mediaRequest.current}).catch(()=>{});
    setIsAutoTuneModalOpen(false);
  }, []);

  const sortedProbeResults = React.useMemo(() => rankTrials((probeResults ?? [])
    .filter(r => !r.strategy_id.startsWith('duo:') || confirmsGoal(r,'all')), runGoal, true), [probeResults, runGoal]);
  const [,refreshFeedback]=useState(0);
  React.useEffect(()=>{
    const refresh=()=>refreshFeedback(n=>n+1);
    window.addEventListener('tune175',refresh);
    return ()=>window.removeEventListener('tune175',refresh);
  },[]);
  const ratings=preferences(resultNet,runGoal).ratings;
  const hasFinalists=probeResults?.some(r=>r.finalist);
  const competing=sortedProbeResults.filter(r=>(!hasFinalists||r.finalist)&&recommendable(r,runGoal,ratings));
  const fastest = rankTrials(competing, runGoal, false).find(r => measured(r) && r.samples && probeGoalScore(r,runGoal) > 0);
  const duoAttempts = probeResults?.filter(r => r.strategy_id.startsWith('duo:')) ?? [];
  const autoTuneWinner = competing.find(r => measured(r) && r.samples && probeGoalScore(r, runGoal) > 0) ?? null;
  const evidence = sortedProbeResults.length ? sortedProbeResults : screenResults;
  const offerClassifier = shouldOfferClassifier(evidence, autoTuneWinner);
  const rerun = () => {
    setIsAutoTuneModalOpen(false);
    void handleAutoTune();
  };

  const autoTuneModal = (
    <>
      {/* Auto-Tune Results Modal (portal: see CustomProfileModal — glass
          ancestors would otherwise confine the fixed backdrop) */}
      {isAutoTuneModalOpen && (isAutoTuning || probeResults) &&
        createPortal(
          <div className="fixed inset-0 z-50 flex bg-overlay backdrop-blur-md p-4 overflow-y-auto no-scrollbar modal-backdrop-enter">
            <div role="dialog" aria-modal="true" aria-label={t.diagnostics.autoTuneModalTitle}
              className="m-auto min-w-0 w-full max-w-lg rounded-card border border-line bg-card p-5 shadow-2xl modal-panel-enter [overflow-wrap:anywhere]">
            <div className="flex items-center justify-between pb-3 border-b border-raise">
              <div className="flex items-center gap-2">
                <Sparkles className="h-5 w-5 text-accent" />
                <h3 className="text-sm font-semibold text-ink">{t.diagnostics.autoTuneModalTitle}</h3>
              </div>
              <button
                type="button"
                aria-label={isAutoTuning ? t.diagnostics.autoTuneCancel : t.speedtest.closeBtn}
                onClick={isAutoTuning ? handleCancelAutoTune : () => setIsAutoTuneModalOpen(false)}
                className="rounded-control p-1 text-ink4 hover:text-ink hover:bg-raise transition-colors cursor-pointer"
              >
                <X className="h-4 w-4" />
              </button>
            </div>

            <p className="mt-3 text-xs text-ink2">{t.diagnostics.autoTuneGoalLabel}: {runGoal === 'youtube'
              ? t.diagnostics.autoTuneGoalYoutube : runGoal === 'discord' ? t.diagnostics.autoTuneGoalDiscord : t.diagnostics.autoTuneGoalAll}</p>

            {isAutoTuning ? (
              <div className="mt-4 space-y-3">
                <div role="status" className="flex items-center gap-2 text-xs text-ink2">
                  <Loader2 className="h-4 w-4 shrink-0 animate-spin text-accent" />
                  <span>
                    {autoTuneProgress ? <>
                      {autoTuneProgress.phase === 'duo' ? duoLabel : autoTuneProgress.phase === 'screen' ? t.diagnostics.autoTuneScreening : t.diagnostics.autoTuneFinal}{' '}
                      {autoTuneProgress.index}/{autoTuneProgress.total}: {autoTuneProgress.id}
                    </> : t.diagnostics.checking}
                  </span>
                </div>
                {autoTuneProgress && <progress className="block h-1.5 w-full accent-accent" aria-label={t.diagnostics.autoTuneModalTitle}
                  max={autoTuneProgress.total} value={autoTuneProgress.index}/>}

                <button
                  type="button"
                  onClick={handleCancelAutoTune}
                  className="rounded-control border border-linestrong bg-raise px-4 py-1.5 text-xs font-semibold text-ink2 hover:bg-linestrong cursor-pointer"
                >
                  {t.diagnostics.autoTuneCancel}
                </button>
              </div>
            ) : autoTuneInterrupted ? (
              <div className="mt-4 space-y-3">
                <p role="alert" className="text-xs text-rose-300">{autoTuneIssue ?? t.diagnostics.autoTuneInterrupted}</p>
                <div className="flex justify-end gap-2">
                  <button type="button" onClick={rerun} className="t-btn t-btn-ghost"><RotateCw size={14} />{t.classifier.sniRerunBtn}</button>
                  <button type="button" onClick={() => setIsAutoTuneModalOpen(false)} className="t-btn t-btn-ghost">{t.speedtest.closeBtn}</button>
                </div>
              </div>
            ) : (
              <>
                <div className="mt-3 text-xs text-ink3">{t.diagnostics.autoTuneDesc}</div>
                {autoTuneWinner&&<div className="mt-3 rounded-panel bg-cardin p-3 text-xs">
                  <div className="grid grid-cols-3 gap-2 font-semibold">
                    <span/>{({ru:'Было',uk:'Було',en:'Before'})[language]}<span>{({ru:'Лучший тест',uk:'Кращий тест',en:'Best test'})[language]}</span>
                  </div>
                  {(['youtube_status','discord_status','voice_status'] as const).map((field,index)=>
                    <div className="mt-2 grid grid-cols-3 gap-2" key={field}>
                      <span>{['YouTube','Discord',t.dashboard.svcVoice][index]}</span>
                      <span>{baseline&&measured(baseline)?<ProbeStatusBadge status={baseline[field]}/>:'—'}</span>
                      <span><ProbeStatusBadge status={autoTuneWinner[field]}/></span>
                    </div>)}
                </div>}
                {!!duoAttempts.length && <div role="status" className="mt-3 rounded-panel border border-line bg-cardin p-3 text-xs text-ink2">
                  <Sparkles className="mr-1 inline text-sun2" size={14}/>
                  {duoAttempts.some(r => confirmsGoal(r,'all'))
                    ? ({ru:'Ответили сайт YouTube, API и CDN Discord. Проверьте воспроизведение и голос вручную. Только пары с отзывом «Отлично» на этой сети могут победить.',uk:'Відповіли сайт YouTube, API та CDN Discord. Перевірте відео й голос вручну. Перемогти можуть лише пари з відгуком «Чудово» в цій мережі.',en:'YouTube web, Discord API and CDN responded. Check video and voice manually. Only pairs rated “Works well” on this network can win.'})[language]
                    : ({ru:'Ни одна комбинация не прошла все проверки. Ниже обычные стратегии.',uk:'Жодна комбінація не пройшла всі перевірки.',en:'No combination passed every check. Showing individual strategies.'})[language]}
                </div>}
                <p className="mt-2 text-[11px] leading-relaxed text-ink4">{t.diagnostics.autoTuneScope}</p>
                {autoTuneWinner?.finalist && <p className="mt-1 text-[11px] text-ink3">
                  {{ru:'Сначала учитываем число успешных раундов. Ø — среднее по полученным HTTP-ответам, Δ max — наибольший разброс для одного сервиса. × — сбой, прочерк — нет данных.',uk:'Спочатку враховуємо успішні раунди. Ø — середнє отриманих відповідей HTTP, Δ max — найбільший розкид для одного сервісу. × — збій, риска — немає даних.',en:'Successful rounds come first. Ø averages received HTTP responses. Δ max is the largest spread for one service. × means failure, a dash means unavailable.'}[language]}
                </p>}
                {autoTuneWinner && (!confirmsGoal(autoTuneWinner, runGoal)||extraFailures(autoTuneWinner,runGoal)>0) && (
                  <p role="status" className="mt-2 text-xs text-ink2">{t.diagnostics.autoTunePartial}</p>
                )}


                {keepWorking(baseline,autoTuneWinner,runGoal) && <p className="mt-3 rounded-panel bg-cardin p-3 text-xs text-emerald-400">
                  {({ru:'Текущая стратегия работает хорошо. Можно оставить',uk:'Поточна стратегія працює добре. Можна залишити',en:'Your current preset works well. Keep'})[language]} {baseline?.strategy_name}
                </p>}
                {autoTuneWinner && <div className="grid gap-2 my-3 text-xs">
                  {([['stable', autoTuneWinner], ['fast', fastest]] as const).map(([kind, row]) => row && (
                    <button key={kind} disabled={!onSelectAndStartStrategy}
                      onClick={() => { onSelectAndStartStrategy?.(row.strategy_id); setIsAutoTuneModalOpen(false); }}
                      className="rounded-panel border border-line bg-cardin p-3 text-left hover:border-accent">
                      <strong className="text-accent">{kind === 'stable'
                        ? ({ru:'Самая стабильная',uk:'Найстабільніша',en:'Most stable'})[language]
                        : ({ru:'Самая быстрая',uk:'Найшвидша',en:'Fastest'})[language]}</strong>
                      <span className="ml-2 text-ink">{row.strategy_name}</span>
                      {row.samples && <div className="mt-1 text-ink2 font-mono">{row.samples.join(' / ')} ms · Ø {row.average_ping_ms} ms · Δ max {row.jitter} ms</div>}
                    </button>
                  ))}
                </div>}
                {autoTuneWinner && onSelectAndStartStrategy && (
                  <button
                    type="button"
                    onClick={() => {
                      onSelectAndStartStrategy(autoTuneWinner.strategy_id);
                      setIsAutoTuneModalOpen(false);
                    }}
                    className="mt-3 flex max-w-full items-center gap-1 rounded-control bg-emerald-600/30 border border-emerald-500/50 px-3 py-1.5 text-xs font-semibold text-emerald-300 hover:bg-emerald-600/50 cursor-pointer transition-colors"
                  >
                    <Zap className="h-3 w-3" />
                    <span>
                      {t.diagnostics.autoTuneApplyBest}: {autoTuneWinner.strategy_name}
                    </span>
                  </button>
                )}

                {/* Classifier hint (§5): only behind the §5.2 gate —
                    at least one candidate was really started and
                    measured, and still nothing scored. When phase 2 was
                    skipped (total screen failure) the gate reads the
                    screened evidence instead of full results. */}
                {offerClassifier && (
                  <div className="mt-3 rounded-panel border border-raise bg-cardin/40 p-3">
                    <p className="text-xs text-ink2">{t.classifier.hintText}</p>
                    {classifierBusy && (
                      <p className="mt-1.5 text-[11px] text-amber-300">{t.classifier.busyNote}</p>
                    )}
                    <button
                      type="button"
                      onClick={handleOfferClassifier}
                      className="mt-2 flex items-center gap-1 rounded-control bg-accent px-3 py-1.5 text-[11px] font-semibold text-white hover:opacity-90 cursor-pointer transition-opacity"
                    >
                      <HelpCircle className="h-3 w-3" />
                      <span>{t.classifier.hintBtn}</span>
                    </button>
                  </div>
                )}

                <div className="mt-3 space-y-2 max-h-72 overflow-y-auto pr-1">
                  {!autoTuneWinner && !offerClassifier && (
                    <p className="text-xs text-ink3">{sortedProbeResults.some(measured)
                      ? ({ru:'Нет подтверждённого победителя. Доступна ручная проверка.',uk:'Немає підтвердженого переможця. Доступна ручна перевірка.',en:'No confirmed winner. Test a preset manually.'})[language]
                      : evidence?.length ? t.diagnostics.autoTuneUnmeasured : t.diagnostics.autoTuneEmpty}</p>
                  )}
                  {!sortedProbeResults.length && screenResults?.map(res => (
                    <div key={res.strategy_id} className="rounded-panel border border-raise bg-cardin/40 p-3 text-xs">
                      <div className="font-semibold text-ink">{res.strategy_name}</div>
                      {measured(res) ? (
                        <div className="mt-1.5 flex flex-wrap items-center gap-x-3 gap-y-1 text-ink4">
                          <span className="flex items-center gap-1">YouTube <ProbeStatusBadge status={res.youtube_status} /></span>
                          <span className="flex items-center gap-1">Discord <ProbeStatusBadge status={res.discord_status} /></span>
                        </div>
                      ) : <p className="mt-1.5 text-[11px] text-rose-400">{res.error || t.diagnostics.autoTuneEngineFailed}</p>}
                    </div>
                  ))}
                  {sortedProbeResults.map((res) => {
                    const isWinner = autoTuneWinner?.strategy_id === res.strategy_id;
                    return (
                      <div
                        key={res.strategy_id}
                        className={`rounded-panel border p-3 text-xs transition-all ${
                          isWinner
                            ? "border-emerald-500/60 bg-emerald-950/30"
                            : probeGoalScore(res, runGoal) > 0
                              ? "border-raise bg-cardin/40"
                              : "border-raise bg-cardin/40 opacity-70"
                        }`}
                      >
                        {res.media && <div className="text-ink2 mb-2">
                          {res.media.video!=='off' && res.media.video!=='disabled' && <div>YouTube · {language==='ru'?{played:'видео и перемотка прошли',manual:'подтверждено вручную',unknown:'нет данных',failed:'не работает'}[res.media.video]:res.media.video} · {res.media.startup_ms??'—'} ms · ⏸ {res.media.stalls}</div>}
                          {res.media.voice==='network' ? <div>Discord · {({ru:'проверено соединение, звук не проверялся',uk:'перевірено з’єднання, звук не перевірявся',en:'connectivity tested, call audio unverified'})[language]}</div> :
                            res.media.voice!=='off' && <div>Discord · {language==='ru'?{both:'звук в обе стороны',oneway:'звук в одну сторону',bad:'сбои',unknown:'нет данных'}[res.media.voice]:res.media.voice} · RTT {res.media.ping??'—'} ms · loss {res.media.loss??'—'}% · jitter {res.media.jitter??'—'} ms</div>}
                        </div>}
                        {res.checks?.length ? <div className="text-ink3 mb-2">
                          WS {res.checks.map(c=>c.gateway_ms??'×').join(' / ')} ms · STUN {res.checks.map(c=>c.udp_received==null?'—':c.udp_received+'/5').join(' · ')}
                          {runGoal!=='youtube' && res.checks.some(c=>c.udp_received===0) && <div className="text-sun2">
                            {({ru:'В одном из раундов нет ответов UDP от Google STUN. Проверьте голос в Discord вручную.',uk:'В одному з раундів немає відповідей UDP від Google STUN. Перевірте голос у Discord вручну.',en:'Google STUN returned no UDP replies in at least one round. Check Discord voice manually.'})[language]}
                          </div>}
                          {res.checks[0].video_status!=='off' && <div>
                            Googlevideo · {res.checks[0].video_mbps!=null ? res.checks[0].video_mbps.toFixed(1)+' Mbps'
                              : res.checks[0].video_status==='no_url'
                                ? ({ru:'нет прямого адреса сегмента',uk:'немає прямої адреси сегмента',en:'no direct segment URL'})[language]
                                : res.checks[0].video_attempted?'×':'—'}
                          </div>}
                          {res.checks[0].video_status==='no_url' && <div>
                            Cloudflare · {res.checks[0].control_ms
                              ? (4194.304/res.checks[0].control_ms).toFixed(1)+' Mbps'
                              : res.checks[0].control_bytes!=null ? Math.floor(res.checks[0].control_bytes/1024)+' / 512 KiB · ×' : '—'}
                          </div>}
                        </div>:null}
                        <RatePreset net={resultNet} goal={runGoal} id={res.strategy_id}/>
                        <div className="flex items-center justify-between mb-1.5">
                          <span className="font-semibold text-ink">
                            {res.strategy_name}
                            {res.finalist && <span className="ml-2 text-accent">{res.completed}/5</span>}
                            {res.samples && <span className="ml-2 text-ink3">{res.samples.join(' / ')} ms</span>}
                            {isWinner && (
                              <span className="ml-2 rounded-full bg-emerald-500/20 border border-emerald-500/40 px-2 py-0.5 text-[10px] font-semibold text-emerald-300">
                                {t.diagnostics.autoTuneWinner}
                              </span>
                            )}
                          </span>
                          {measured(res) && res.average_ping_ms != null && (
                            <span className="ml-2 shrink-0 font-mono text-[11px] text-accent">
                              ~{res.average_ping_ms} ms
                            </span>
                          )}
                        </div>
                        {measured(res) ? <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
                          <span className="flex items-center gap-1 text-ink4">
                            YouTube <ProbeStatusBadge status={res.youtube_status} />
                          </span>
                          <span className="flex items-center gap-1 text-ink4">
                            Discord <ProbeStatusBadge status={res.discord_status} />
                          </span>
                          <span className="flex items-center gap-1 text-ink4">
                            {t.dashboard.svcVoice} <ProbeStatusBadge status={res.voice_status} />
                          </span>
                        </div> : (
                          <p className="mt-1.5 text-[11px] text-rose-400">
                            {res.error || t.diagnostics.autoTuneEngineFailed}
                          </p>
                        )}
                        {probeGoalScore(res, runGoal) > 0 && measured(res) && onSelectAndStartStrategy && (
                          <button
                            type="button"
                            onClick={() => {
                              if(res.strategy_id.startsWith('duo:'))change(resultNet,runGoal,{lastPair:res.strategy_id});
                              onSelectAndStartStrategy(res.strategy_id);
                              setIsAutoTuneModalOpen(false);
                            }}
                            className="mt-2.5 flex items-center gap-1 rounded-control bg-emerald-600/30 border border-emerald-500/50 px-2.5 py-1 text-[11px] font-semibold text-emerald-300 hover:bg-emerald-600/50 cursor-pointer transition-colors"
                          >
                            <Zap className="h-3 w-3" />
                            <span>{t.diagnostics.autoTuneApply}</span>
                          </button>
                        )}
                      </div>
                    );
                  })}
                </div>

                <div className="mt-4 flex flex-wrap justify-end gap-2">
                  <button type="button" onClick={rerun} className="t-btn t-btn-ghost">
                    <RotateCw size={14} />{t.classifier.sniRerunBtn}
                  </button>
                  <button
                    type="button"
                    onClick={() => setIsAutoTuneModalOpen(false)}
                    className="rounded-control border border-linestrong bg-raise px-4 py-1.5 text-xs font-semibold text-ink2 hover:bg-linestrong cursor-pointer"
                  >
                    {t.speedtest.closeBtn}
                  </button>
                </div>
              </>
            )}
          </div>
          </div>,
          document.body
        )}

      {/* Block Classifier Modal (from the §5 hint) */}
      <ClassifierModal
        open={isClassifierOpen}
        request={classifierReq}
        onClose={() => setIsClassifierOpen(false)}
        onOpenStrategies={() => onNavigateTab?.("presets")}
        onRerunAutoTune={rerun}
      />
    </>
  );

  return { isAutoTuning, startAutoTune: handleAutoTune, autoTuneModal };
}
