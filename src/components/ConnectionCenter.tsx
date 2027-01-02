import {useEffect,useState} from 'react';
import {invoke} from '@tauri-apps/api/core';
import type {EngineViewStatus} from '../types';
import type {NavTab} from './Sidebar';
import {useI18n} from '../i18n';
import {record,total,type Usage} from '../utils/usage';

const storage='vpn.usage.v1';
export function readUsage():Usage {
  try {const data=JSON.parse(localStorage.getItem(storage)??'null');if(data?.days)return data;} catch { /* unavailable */ }
  return {days:{}};
}
function bytes(n:number){
  const scale=Math.min(4,Math.floor(Math.log2(Math.max(1,n))/10));
  return (n/1024**scale).toFixed(scale?1:0)+' '+['B','KiB','MiB','GiB','TiB'][scale];
}
export function TrafficSummary(){
  const {language}=useI18n();
  const [data,set]=useState(readUsage);
  useEffect(()=>{
    const update=()=>set(readUsage());
    window.addEventListener('vpn-usage',update);
    return ()=>window.removeEventListener('vpn-usage',update);
  },[]);
  const now=new Date();
  const labels={ru:['Сегодня','7 дней','30 дней'],uk:['Сьогодні','7 днів','30 днів'],en:['Today','7 days','30 days']}[language];
  return <section className="t-card p-3 text-xs">
    <strong>{({ru:'Трафик ядра VPN',uk:'Трафік ядра VPN',en:'VPN core traffic'})[language]}</strong>
    <div className="grid grid-cols-3 gap-2 mt-2">{[1,7,30].map((n,i)=>{
      const [d,u]=total(data,n,now);
      return <div key={n}><div className="text-ink3">{labels[i]}</div>
        <div className="text-sun2 mt-1">↓ {bytes(d)}</div><div>↑ {bytes(u)}</div></div>;
    })}</div>
    <small className="text-ink4">{({ru:'Оценка по локальным счётчикам с момента запуска приложения',uk:'Оцінка за локальними лічильниками',en:'Estimated from local counters while the app runs'})[language]}</small>
  </section>;
}
type VPN={active:number|null;profiles:{name:string}[];tun:boolean;protected:boolean;coexist_zapret?:boolean; error?:string};
type Warp={state:string;mode:string;coexist_zapret?:boolean;last_error?:string};
export function ConnectionCenter({status,tab,go}:{status:EngineViewStatus;tab:NavTab;go:(tab:NavTab)=>void}){
  const {language}=useI18n();
  const [vpn,setVpn]=useState<VPN>();
  const [warp,setWarp]=useState<Warp>();
  const [stamp,setStamp]=useState('');
  const [check,setCheck]=useState<boolean[]>();
  const [busy,setBusy]=useState(false);
  const [verified,mark]=useState(()=>{try{return localStorage.getItem('verified.preset');}catch{return null;}});
  const tr=(ru:string,uk:string,en:string)=>({ru,uk,en})[language];
  useEffect(()=>{
    let done=false,timer=0;
    async function poll(){
      const [v,w,s]=await Promise.all([
        invoke<VPN>('vpn_status').catch(()=>undefined),
        invoke<Warp>('warp_usque_status').catch(()=>undefined),
        invoke<[number,number,number]|null>('vpn_totals').catch(()=>undefined)
      ]);
      if(done)return;
      setVpn(v);setWarp(w);setStamp(new Date().toLocaleTimeString());
      if(s){
        const data=readUsage();
        record(data,s,new Date());
        try {localStorage.setItem(storage,JSON.stringify(data));window.dispatchEvent(new Event('vpn-usage'));} catch { /* optional */ }
      }
      timer=window.setTimeout(poll,5000);
    }
    void poll();
    return ()=>{done=true;clearTimeout(timer);};
  },[]);
  const exit=status.exit_guard?.exit_node_active;
  const preset=status.state==='running'&&!status.active_custom_args?status.active_strategy:null;
  const blocked=vpn?.protected&&!!vpn.error;
  const active=vpn?.active!=null;
  const running=warp?.state==='running';
  const reason=exit?tr('Exit Node управляет маршрутами. Для запуска TUN отключите узел.','Для TUN вимкніть Exit Node.','Disconnect the Exit Node before starting TUN.'):
    (running&&warp?.mode==='tun'&&warp.coexist_zapret)||(active&&vpn?.tun&&vpn.coexist_zapret)
      ?tr('TUN + zapret: совместимый режим','TUN + zapret: сумісний режим','TUN + zapret: coexistence'):
    (running&&warp?.mode==='tun')||active&&vpn?.tun?tr('TUN приостанавливает обход','TUN призупиняє обхід','TUN pauses zapret2'):null;
  const tiles:[NavTab,string,boolean,string][]=[
    ['presets','zapret2',status.state==='running',status.state],
    ['vpn','VPN',active,vpn?.active!=null?vpn.profiles[vpn.active]?.name??'VPN':vpn?'off':'—'],
    ['warp','WARP',running,running?warp!.mode.toUpperCase():warp?'off':'—'],
    ['tailscale','Exit Node',!!exit,exit?'on':status.exit_guard?'off':'—']
  ];
  return <>
    {blocked&&tab!=='vpn'&&<button onClick={()=>go('vpn')} className="t-card p-3 text-warn w-full text-left text-xs">{vpn?.error} · VPN ↗</button>}
    {tab==='dashboard'&&<section className="t-card p-3 text-xs">
      <div className="grid grid-cols-2 sm:grid-cols-4 gap-2">
        {tiles.map(([target,title,on,value])=><button key={target} onClick={()=>go(target)} title={value}
          className="rounded-control bg-cardin hover:bg-raise px-3 py-2 text-left min-w-0 cursor-pointer">
          <span className={on?'text-success':'text-ink4'}>● </span>{title}
          <span className="block truncate text-ink3 mt-1">{value==='off'||value==='stopped'?tr('Выключен','Вимкнено','Off'):value==='on'||value==='running'?tr('Включён','Увімкнено','On'):value}</span>
        </button>)}
      </div>
      <div className="flex flex-wrap gap-2 items-center mt-2 text-ink3">
        <span className="mr-auto">{reason||tr('Обновлено','Оновлено','Updated')} {stamp}</span>
        <button className="text-accent cursor-pointer" disabled={busy} onClick={async()=>{
          setBusy(true);setCheck(undefined);
          try{setCheck(await invoke<boolean[]>('exit_diagnostics'));}catch{setCheck([]);}finally{setBusy(false);}
        }}>{busy?'…':tr('Проверить сеть','Перевірити мережу','Check network')}</button>
      </div>
      {check&&<div role="status" className="mt-2">
        {['IPv4','IPv6','DNS'].map((n,i)=><span key={n} className="mr-3">{n} {check[i]===undefined?'—':check[i]?'✓':'×'}</span>)}
        {!check[2]&&<button className="text-accent" onClick={()=>go('dns')}>{tr('Настроить DNS','Налаштувати DNS','DNS settings')} ↗</button>}
        {!check[0]&&<button className="ml-3 text-accent" onClick={()=>go(active?'vpn':exit?'tailscale':'diagnostics')}>{tr('Разобраться','Діагностика','Investigate')} ↗</button>}
      </div>}
      {preset&&<button className="text-xs mt-2 text-ink3 hover:text-accent" aria-pressed={verified===preset}
        onClick={()=>{
          const next=verified===preset?null:preset;
          mark(next);
          try{if(next)localStorage.setItem('verified.preset',next);else localStorage.removeItem('verified.preset');}catch{/* optional */}
        }}>{verified===preset?'☑':'☐'} {tr('Подтверждаю, видео и звонки работают','Підтверджую, відео та дзвінки працюють','I verified video and calls')}</button>}
    </section>}
  </>;
}
