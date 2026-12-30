import type { DiagnosticsReport } from '../types';
export type Entry={at:number;stable:string;fast:string;ids:string[];mean:number;mode:string};
export type Prefs={ratings:Record<string,string>;favorites:string[];pin:string;game:string;history:Entry[]};
export type RunMode='full'|'recent'|'compare'|'quick';
export function read<T>(key:string, fallback:T):T{
  try{return JSON.parse(localStorage.getItem('tune175.'+key)??'null')??fallback}catch{return fallback}
}
export function write(key:string,value:unknown){
  try{localStorage.setItem('tune175.'+key,JSON.stringify(value));window.dispatchEvent(new Event('tune175'));return true}catch{return false}
}
export const empty=():Prefs=>({ratings:{},favorites:[],pin:'',game:'',history:[]});
export function preferences(net:string|null,goal:string):Prefs{
  return net?{...empty(),...read<Partial<Prefs>>(net+'.'+goal,{})}:empty();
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
