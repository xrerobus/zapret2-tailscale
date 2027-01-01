/** Independent, bounded VPN probe rounds. No connection or route changes here. */
export const vpnAutoDefaults = {
  scope: "visible", target: "https://www.gstatic.com/generate_204", secondary: "",
  finalists: 5, samples: 3, reliability: "majority", rank: "stable", autoConnect: false
};
export type VpnAutoOptions = typeof vpnAutoDefaults;
export type VpnCandidate = { id: number; revision: string; name: string };
export type VpnSample = { ms: number | null; error?: string };
export type TargetSummary = { replies: number; attempts: number; median: number | null; spread: number | null };
export type VpnTuneResult = {
  candidate: VpnCandidate; targets: TargetSummary[]; replies: number; attempts: number;
  median: number | null; spread: number | null; eligible: boolean;
};
export function normalizeVpnAuto(value: unknown): VpnAutoOptions {
  const saved = value && typeof value === "object" ? value as Partial<VpnAutoOptions> : {};
  const out = { ...vpnAutoDefaults, ...saved };
  if (!["visible", "all", "stars"].includes(out.scope)) out.scope = vpnAutoDefaults.scope;
  if (!["majority", "all"].includes(out.reliability)) out.reliability = vpnAutoDefaults.reliability;
  if (!["stable", "fast"].includes(out.rank)) out.rank = vpnAutoDefaults.rank;
  if (typeof out.autoConnect !== "boolean") out.autoConnect = false;
  if (![3,5,7].includes(out.samples)) out.samples = vpnAutoDefaults.samples;
  if (!Number.isInteger(out.finalists) || out.finalists < 1 || out.finalists > 10) out.finalists = vpnAutoDefaults.finalists;
  if (typeof out.target !== "string" || !httpsTarget(out.target)) out.target = vpnAutoDefaults.target;
  if (typeof out.secondary !== "string" || (out.secondary.trim() && !httpsTarget(out.secondary))) out.secondary = "";
  return out;
}
export function canAutoConnect(options:VpnAutoOptions,winner:VpnTuneResult|null,current:{active:number|null;profiles:{revision:string}[]},compatible:boolean,alive:boolean):boolean {
  return options.autoConnect===true&&alive&&compatible&&current.active===null&&!!winner?.eligible&&
    current.profiles[winner.candidate.id]?.revision===winner.candidate.revision;
}
function httpsTarget(raw: string): string | null {
  try {
    const url = new URL(raw.trim());
    return url.protocol === "https:" && url.hostname && !url.username && !url.password && !url.hash ? url.href : null;
  } catch { return null; }
}
export function vpnAutoTargets(opts: VpnAutoOptions): string[] {
  const primary = httpsTarget(opts.target);
  const optional = opts.secondary.trim() ? httpsTarget(opts.secondary) : "";
  if (!primary || optional === null) throw new Error("HTTPS URL");
  return [...new Set([primary, optional].filter(Boolean))];
}
const validMs = (sample: VpnSample): sample is { ms: number } =>
  sample.ms !== null && Number.isFinite(sample.ms) && sample.ms >= 0;
const upperMedian = (values: number[]) => values.length ? [...values].sort((a,b)=>a-b)[Math.floor(values.length/2)] : null;
export async function vpnWorkPool<T>(items: readonly T[], limit: number, alive: () => boolean, task: (item:T) => Promise<void>): Promise<void> {
  let index = 0;
  const count = Math.min(items.length, Number.isInteger(limit) ? Math.min(10, Math.max(1,limit)) : 1);
  // Drain running work even if one callback throws. A later scan cannot overlap.
  let failure: unknown;
  let failed=false;
  await Promise.all(Array.from({length:count}, async()=>{
    while (!failed && alive() && index<items.length) {
      const item=items[index++];
      try { await task(item); }
      catch (e) { failure=e;failed=true; }
    }
  }));
  if(failed)throw failure;
}
function summarize(candidate: VpnCandidate, groups: VpnSample[][], required: number): VpnTuneResult {
  const targets=groups.map(samples=>{
    const values=samples.filter(validMs).map(x=>x.ms);
    return {replies:values.length,attempts:samples.length,median:upperMedian(values),
      spread:values.length?Math.max(...values)-Math.min(...values):null};
  });
  const medians=targets.flatMap(target=>target.median===null?[]:[target.median]);
  const spreads=targets.flatMap(target=>target.spread===null?[]:[target.spread]);
  return {candidate,targets,replies:targets.reduce((n,t)=>n+t.replies,0),attempts:targets.reduce((n,t)=>n+t.attempts,0),
    median:medians.length?Math.max(...medians):null,spread:spreads.length?Math.max(...spreads):null,
    eligible:targets.length>0&&targets.every(t=>t.replies>=required)};
}
function order(a:VpnTuneResult,b:VpnTuneResult,rank:string){
  const minReplies=(row:VpnTuneResult)=>Math.min(...row.targets.map(t=>t.replies));
  const av=a.median??Infinity,bv=b.median??Infinity,as=a.spread??Infinity,bs=b.spread??Infinity;
  return Number(b.eligible)-Number(a.eligible)||minReplies(b)-minReplies(a)||b.replies-a.replies||
    (rank==="stable"?as-bs:av-bv)||(rank==="stable"?av-bv:as-bs)||a.candidate.id-b.candidate.id;
}
type Run = {
  candidates: VpnCandidate[]; options: VpnAutoOptions; concurrency: number; alive: () => boolean;
  measure: (candidate:VpnCandidate,target:string)=>Promise<VpnSample>;
  progress?: (phase:"screen"|"final",done:number,total:number)=>void;
  report?: (result:VpnTuneResult)=>void;
};
/**
 * Quick screening, then fresh independent rounds. A single fast or failed
 * response never recommends a server. Every chosen target must pass.
 */
export async function tuneVpn(run:Run):Promise<{ winner:VpnTuneResult|null; results:VpnTuneResult[]; cancelled:boolean }> {
  const {options,alive,measure,progress,report}=run;
  const targets=vpnAutoTargets(options);
  const candidates=[...new Map(run.candidates.map(c=>[c.id,c])).values()];
  const cancelled=()=>({winner:null,results:[],cancelled:true});
  if(!alive())return cancelled();
  async function phase(items:VpnCandidate[], rounds:number, name:"screen"|"final", required:number) {
    const rows:VpnTuneResult[]=[];
    const total=items.length*targets.length*rounds;
    let done=0;
    progress?.(name,done,total);
    await vpnWorkPool(items,run.concurrency,alive,async candidate=>{
      const groups=targets.map(()=>[] as VpnSample[]);
      // Round-robin targets; each sample launches a fresh independent SOCKS probe.
      for(let round=0;round<rounds;round++) {
        for(const [index,url] of targets.entries()) {
          if(!alive())return;
          let sample:VpnSample;
          try {sample=await measure(candidate,url);}
          catch(e){sample={ms:null,error:String(e)};}
          if(!alive())return;
          groups[index].push(validMs(sample)?sample:{ms:null,error:sample.error??"Invalid response"});
          progress?.(name,++done,total);
        }
      }
      const row=summarize(candidate,groups,required);
      rows.push(row);
      report?.(row);
    });
    return rows.sort((a,b)=>order(a,b,options.rank));
  }
  const screen=await phase(candidates,1,"screen",1);
  if(!alive())return cancelled();
  // Partial responders may recover on the final rounds; unresponsive profiles
  // are excluded from the shortlist. Final measurements never reuse screening.
  const shortlist=screen.filter(r=>r.replies>0).slice(0,options.finalists).map(r=>r.candidate);
  const required=options.reliability==="all"?options.samples:Math.floor(options.samples/2)+1;
  const results=await phase(shortlist,options.samples,"final",required);
  if(!alive())return cancelled();
  return {winner:results.find(row=>row.eligible)??null,results,cancelled:false};
}
