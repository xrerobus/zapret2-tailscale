import type { DiagnosticsReport } from '../types';
export type Entry={at:number;stable:string;fast:string;ids:string[];mean:number;mode:string};
export type Prefs={ratings:Record<string,string>;favorites:string[];pin:string;game:string;history:Entry[];lastPair?:string};
export type RunMode='full'|'recent'|'compare'|'quick';
export function read<T>(key:string, fallback:T):T{
  try{
    const value=JSON.parse(localStorage.getItem('tune175.'+key)??'null');
    if(value==null || typeof value!==typeof fallback || Array.isArray(value)!==Array.isArray(fallback))return fallback;
    if(key==='mode'&&!['full','quick','recent','compare'].includes(value))return fallback;
    if(key==='pair'&&(!strings(value)||value.length!==2))return fallback;
    if(key.endsWith('.quality'))return value.filter((r:Quality)=>Number.isFinite(r?.at)&&Number.isFinite(r.score)&&r.score>=0&&r.score<=100).slice(-1440);
    return value;
  }catch{return fallback}
}
function strings(value:unknown):value is string[]{
  return Array.isArray(value)&&value.every(id=>typeof id==='string');
}
export function write(key:string,value:unknown){
  try{localStorage.setItem('tune175.'+key,JSON.stringify(value));window.dispatchEvent(new Event('tune175'));return true}catch{return false}
}
export const empty=():Prefs=>({ratings:{},favorites:[],pin:'',game:'',history:[]});
export function preferences(net:string|null,goal:string):Prefs{
  if(!net)return empty();
  const p=read<Partial<Prefs>>(net+'.'+goal,{});
  return {
    ratings:Object.fromEntries(Object.entries(p.ratings??{}).filter(([,v])=>typeof v==='string')),
    favorites:strings(p.favorites)?p.favorites:[],
    pin:typeof p.pin==='string'?p.pin:'',
    ...(typeof p.lastPair==='string'&&p.lastPair.startsWith('duo:')?{lastPair:p.lastPair}:{}),
    game:typeof p.game==='string'?p.game:'',
    history:Array.isArray(p.history)?p.history.filter(h=>Number.isFinite(h?.at)&&strings(h.ids)
      &&typeof h.stable==='string'&&typeof h.fast==='string'&&Number.isFinite(h.mean)&&typeof h.mode==='string').slice(0,30):[],
  };
}
export function change(net:string|null,goal:string,delta:Partial<Prefs>){
  if(!net)return false;
  return write(net+'.'+goal,{...preferences(net,goal),...delta});
}
export function forgetLocal(net:string){
  try{for(const key of ['all','youtube','discord','quality'])localStorage.removeItem('tune175.'+net+'.'+key);
    window.dispatchEvent(new Event('tune175'))}catch{/* disabled storage */}
}
export type Quality={at:number;score:number};
export function recordQuality(net:string|null,report:DiagnosticsReport|null){
  if(!net||!report)return;
  const rows=[report.youtube,report.discord,report.discord_voice].filter(r=>r&&r.last_checked_epoch&&Math.abs(Date.now()/1000-r.last_checked_epoch)<90&&r.status!=='checking');
  if(!rows.length)return;
  const at=Math.floor(Date.now()/60000)*60000;
  const data=read<Quality[]>(net+'.quality',[]).filter(r=>r.at>at-86400000&&r.at<at);
  const score=Math.round(rows.reduce((n,r)=>n+(r?.status==='operational'?100:r?.status==='degraded'?50:0),0)/rows.length);
  write(net+'.quality',[...data,{at,score}].slice(-1440));
}
export function ordered(ids:string[],p:Prefs){
  const first=[p.pin,...p.favorites,...p.history.find(h=>h.mode!=='compare')?.ids??[]];
  return [...new Set([...first.filter(id=>ids.includes(id)),...ids])];
}
