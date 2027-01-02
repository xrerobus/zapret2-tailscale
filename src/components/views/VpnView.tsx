import { useNetwork } from '../../utils/network';
import { loadOptions, VpnOptions } from "./VpnOptions";
import { TrafficSummary } from "../ConnectionCenter";
import { SmartBrowserCard } from "./SmartBrowserCard";
import { useCallback, useEffect, useState, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Shield, Trash2, Upload, Settings2, X } from "lucide-react";
import { useI18n } from "../../i18n";
import "./warp.css";
import "./vpn.css";
import { Connection, NetworkFields, readNetwork } from "./VpnNetwork";
import { tuneVpn, vpnWorkPool, canAutoConnect, type VpnTuneResult, type VpnSample, type VpnCandidate } from "../../utils/vpnAutoTune";

let scanSequence=0;

type Group={proxy:boolean;name:string;key:string;updated:number;remaining?:number;expires?:number;auto:boolean};
type Status = { domains: string[]; processes: string[]; profiles: { uid:string; revision:string; kind: string; name: string; group?:Group }[]; active: number | null; port: number | null; tun: boolean; protected:boolean; error?: string };
function savedIds(key:string):string[]{
  try {const ids=JSON.parse(localStorage.getItem('vpn.'+key)??'[]');return Array.isArray(ids)?ids:[];}catch{return [];}
}
const parts = (s: string) => s.split(/[,;\n]/).map(v => v.trim()).filter(Boolean);
const labels = {
  ru: ["Импорт", "Ссылка, HTTPS-подписка, base64, .conf или JSON", "Файл", "Подключить", "Отключить", "Напрямую", "Домены", "Процессы", "Профили", "Удалить профиль?", "Добавлено", "Ключи хранятся локально в data/vpn. Системный прокси не меняется.", "TUN требует права администратора; по умолчанию zapret2 приостанавливается. Режим совместимости можно включить для sing-box."],
  uk: ["Імпорт", "Посилання, HTTPS-підписка, base64, .conf або JSON", "Файл", "Підключити", "Відключити", "Напряму", "Домени", "Процеси", "Профілі", "Видалити профіль?", "Додано", "Ключі збережено локально в data/vpn. Системний проксі не змінюється.", "TUN призупинить zapret2. Потрібні права адміністратора."],
  en: ["Import", "Link, HTTPS subscription, base64, .conf or JSON", "File", "Connect", "Disconnect", "Bypass", "Domains", "Processes", "Profiles", "Delete profile?", "Added", "Keys are stored locally in data/vpn. System proxy stays unchanged.", "TUN requires administrator rights and pauses zapret2 by default; optional coexistence is available for sing-box."]
};
export default function VpnView() {
  const { language } = useI18n();
  const l = labels[language];
  const [status, setStatus] = useState<Status>();
  const [stars,setStars]=useState(()=>savedIds('stars'));
  const [recent,setRecent]=useState(()=>savedIds('recent'));
  const [list,setList]=useState('all');
  const [query,search]=useState('');
  const tr=(ru:string,uk:string,en:string)=>({ru,uk,en})[language];
  const saveIds=(key:string,ids:string[])=>{
    try {localStorage.setItem('vpn.'+key,JSON.stringify(ids));}catch{setError('Local storage');}
    if(key==='stars')setStars(ids);else setRecent(ids);
  };
  const [group,setGroup]=useState("");
  const [filter,setFilter]=useState("");
  const [testing,setTesting]=useState(false);
  const [report,setReport]=useState("");
  const [traffic,setTraffic]=useState<Record<string,number[]>>({});
  const generation=useRef(0);
  const activeScan=useRef<string|null>(null);
  const mounted=useRef(true);
  const refreshSequence=useRef(0);
  const [canceling,setCanceling]=useState(false);
  const [progress,setProgress]=useState<{phase:"screen"|"final";done:number;total:number}>();
  const [recommendation,setRecommendation]=useState<VpnTuneResult|null>(null);
  const [tuneResults,setTuneResults]=useState<VpnTuneResult[]>([]);
  const [text, setText] = useState("");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const settings=useRef<HTMLDialogElement>(null);
  const title={ru:"Настройки VPN",uk:"Налаштування VPN",en:"VPN settings"}[language];
  const [net,setNet]=useState(readNetwork);
  const update=(patch:Partial<typeof net>)=>{
    const next={...net,...patch};
    setNet(next);
    localStorage.setItem("vpn.network.v1",JSON.stringify(next));
  };
  const {domains,processes}=net;
  const tun=net.engine!=="proxy";
  const networkId=useNetwork()?.id;
  const [autoScan,setAutoScan]=useState(false);
  const [ping, setPing] = useState<Record<number, string>>({});
  const [options,setOptions]=useState(loadOptions);
  const [errors,setErrors]=useState<Record<number,string>>({});
  const cancel=useCallback(()=>{
    generation.current++;
    const runId=activeScan.current;
    if(runId) {
      if(mounted.current)setCanceling(true);
      void invoke("vpn_cancel_scan",{runId}).catch(()=>{});
    }
    // Keep the scan lock until all in-flight IPC requests finish cleanup.
    if(mounted.current){setPing({});setErrors({});setRecommendation(null);setTuneResults([]);setProgress(undefined);}
  },[]);
  useEffect(()=>{cancel();},[networkId,options,net,status?.active,cancel]);
  const measure=async(candidate:VpnCandidate,token:number,runId:string,target?:string):Promise<VpnSample>=>{
    const {id,revision}=candidate;
    if(token!==generation.current||!mounted.current)return {ms:null};
    setPing(old=>({...old,[id]:"…"}));
    let reason="",value:number|null=null;
    try {
      const ms=await invoke<number>("vpn_ping",{id,expectedRevision:revision,runId,
        probe:target?{...options.probe,kind:"GET",mode:"default",url:target}:options.probe});
      if(!Number.isFinite(ms)||ms<0)throw Error('Invalid latency');
      value=ms;
    } catch(e){reason=String(e);}
    if(token!==generation.current||!mounted.current)return {ms:null};
    setErrors(old=>({...old,[id]:reason}));
    setPing(old=>({...old,[id]:value===null?"—":value===0?"<1 ms":value+" ms"}));
    return {ms:value,error:reason||undefined};
  };
  const scan=async(auto:boolean,one?:number)=>{
    if(activeScan.current||busy||!status||(auto&&status.active!=null))return;
    if(auto){setPing({});setErrors({});}
    setRecommendation(null);setTuneResults([]);setProgress(undefined);setCanceling(false);
    const token=++generation.current;
    const runId="vpn-"+Date.now().toString(36)+"-"+(++scanSequence).toString(36);
    activeScan.current=runId;
    setTesting(true);setAutoScan(auto);setError("");
    const alive=()=>mounted.current&&generation.current===token;
    const profileList=auto?autoPool:one==null?visible:status.profiles.map((p,id)=>({p,id})).filter(({id})=>id===one);
    const queue=profileList.map(({p,id})=>({id,revision:p.revision,name:p.name}));
    let autoWinner:VpnCandidate|null=null;
    try{
      if(auto){
        const result=await tuneVpn({candidates:queue,options:options.auto,concurrency:options.probe.count,alive,
          measure:(candidate,target)=>measure(candidate,token,runId,target),
          progress:(phase,done,total)=>{if(alive())setProgress({phase,done,total});},
          report:row=>{if(alive())setPing(old=>({...old,[row.candidate.id]:row.median===null?"—":row.median===0?"<1 ms":row.median+" ms"}));}
        });
        if(!alive()||result.cancelled)return;
        // Re-read before publishing; the backend also checks the specific
        // profile revision later, at the explicit user-triggered Connect.
        const current=await invoke<Status>("vpn_status");
        if(!alive())return;
        if(current.active!=null||JSON.stringify(current.profiles)!==JSON.stringify(status.profiles)){cancel();return;}
        setTuneResults(result.results);
        // Keep only final measurements in the persistent results table; a
        // screening GET must never later be labelled as a manual TCP/ICMP ping.
        setPing(Object.fromEntries(result.results.map(row=>[row.candidate.id,row.median===null?"—":row.median===0?"<1 ms":row.median+" ms"])));
        setErrors({});
        setRecommendation(result.winner);
        if(result.winner&&canAutoConnect(options.auto,result.winner,current,!incompatible,alive()))autoWinner=result.winner.candidate;
        if(!result.winner)setError(tr("Нет серверов с достаточным числом успешных ответов","Немає серверів із достатньою кількістю відповідей","No server reached the required reply count"));
      }else await vpnWorkPool(queue,options.probe.count,alive,async candidate=>{await measure(candidate,token,runId)});
    }catch(e){if(alive())setError(String(e));}
    finally{
      if(activeScan.current===runId){
        activeScan.current=null;
        if(mounted.current){setTesting(false);setAutoScan(false);setCanceling(false);setProgress(undefined);}
      }
    }
    // Auto connection is explicitly opted in. The scan lock is released,
    // all temporary probe sessions have stopped, and IPC checks the profile
    // revision/active state again before any existing VPN routing is started.
    if(autoWinner&&alive()&&!activeScan.current){
      const winner=autoWinner;
      await run(()=>connect(winner.id,winner.revision));
    }
  };
  const fingerprint=useRef("");
  const refresh = useCallback(async () => {
    const request=++refreshSequence.current;
    try {
      const current = await invoke<Status>("vpn_status");
      if(!mounted.current||request!==refreshSequence.current)return;
      const signature=JSON.stringify(current.profiles);
      if(fingerprint.current && fingerprint.current!==signature){cancel();setFilter("");}
      fingerprint.current=signature;setStatus(current);
      const usage=current.active!==null?await invoke<Record<string,number[]>>("vpn_traffic").catch(()=>({})):{};
      if(mounted.current&&request===refreshSequence.current)setTraffic(usage);
    } catch (e) { if(mounted.current&&request===refreshSequence.current)setError(String(e)); }
  }, [cancel]);
  useEffect(() => {
    mounted.current=true;
    void refresh();
    const id = window.setInterval(refresh, 3000);
    return () => {mounted.current=false;refreshSequence.current++;cancel();window.clearInterval(id);};
  }, [refresh,cancel]);
  const run = async (fn: () => Promise<unknown>) => {
    setBusy(true); setError(""); setNotice("");
    try { await fn(); } catch (e) { setError(String(e)); }
    finally { await refresh(); setBusy(false); }
  };
  const latency=(id:number)=>ping[id]==="<1 ms"?0:Number.isFinite(parseFloat(ping[id]))?parseFloat(ping[id]):Infinity;
  const active = status?.active != null;
  const http = text.trim().startsWith("http://");
  const warning = {ru:"HTTP передаёт адрес подписки и ключи без шифрования. Загрузить напрямую?",en:"HTTP transfers the subscription URL and keys without encryption. Download directly?",uk:"HTTP передає адресу підписки та ключі без шифрування. Завантажити напряму?"}[language];
  const happ = text.trim().replace("happ\\://", "happ://").startsWith("happ://crypt5/");
  const happButton = {ru:"Открыть в Happ",en:"Open in Happ",uk:"Відкрити у Happ"}[language];
  const happHelp = {
    ru:"Зашифрованная подписка. Откроется приложение Happ. Для встроенного VPN нужна обычная HTTPS-подписка или конфиг.",
    en:"Encrypted subscription. This opens Happ. Use a standard HTTPS subscription or configuration for the built-in VPN.",
    uk:"Зашифрована підписка. Відкриється Happ. Для вбудованого VPN потрібна звичайна HTTPS-підписка або конфіг."
  }[language];
  const external=["xray","tun2proxy"].includes(net.engine);
  const incompatible=external&&!!(parts(domains).length||parts(processes).length||parts(net.exclusions).length||options.apps.mode!=="system"||options.apps.blocked.length);
  const visible=(status?.profiles??[]).map((p,id)=>({p,id})).filter(({p})=>
    (!filter||p.group?.key===filter) && (list==='all'||(list==='stars'?stars:recent).includes(p.uid))
    && [p.name,p.kind,p.group?.name].join(' ').toLowerCase().includes(query.trim().toLowerCase()));
  const autoPool=(options.auto.scope==="visible"?visible:(status?.profiles??[]).map((p,id)=>({p,id})).filter(({p})=>options.auto.scope==="all"||stars.includes(p.uid)))
    .filter(({p})=>p.kind!=="MTProto");
  const groups=Array.from(new Map((status?.profiles??[]).flatMap(p=>p.group?[[p.group.key,p.group] as const]:[])).values());
  const manage=(action:string,key?:string)=>run(async()=>{
    await invoke("vpn_manage",{action,key});cancel();
    if(action==="remove"||action==="clear")setFilter("");
    if(action==="clear"){
      for(const k of ["vpn.network.v1","vpn.options.v1","vpn.stars","vpn.recent","vpn.usage.v1"])localStorage.removeItem(k);
      setStars([]);setRecent([]);setList("all");search("");
      window.dispatchEvent(new Event('vpn-usage'));
      setNet(readNetwork());setOptions(loadOptions());setGroup("");setText("");setReport("");
    }
  });
  const connect=async(id:number,expected?:string)=>{
    const profile=status?.profiles[id];
    if(!profile||(expected&&profile.revision!==expected))throw Error(tr("Профиль изменился; повторите автоподбор","Профіль змінився; повторіть автопідбір","Profile changed; rerun auto selection"));
    const uid=profile.uid;
    await invoke("vpn_connect",{id,expectedRevision:profile.revision,tun,domains:parts(domains),processes:parts(processes),apps:options.apps,network:{...net,exclusions:parts(net.exclusions),localDns:net.engine==="sing"&&net.localDns,lan:!external&&net.lan}});
    if(uid)saveIds('recent',[uid,...recent.filter(k=>k!==uid)].slice(0,20));
  };
  const stop=async()=>{
    if(status?.protected&&!!status.error&&!window.confirm(tr('Снять блокировку и разрешить прямой выход?','Дозволити пряме з’єднання?','Release protection and allow direct traffic?')))return false;
    await invoke('vpn_stop');
    return true;
  };
  const mode = active ? status?.tun : tun;
  return <div className="warp-view vpn-view">
    <header className="warp-head">
      <div className="warp-head-title"><Shield size={20}/><h1>VPN</h1></div>
      {active && <button className="t-btn t-btn-danger" disabled={busy} onClick={() => {cancel();void run(stop);}}>{l[4]}</button>}
    </header>
    {(error || status?.error) && <div role="alert" className="warp-err">{error || status?.error}</div>}
    {status?.error&&status.active!=null&&<button className="t-btn t-btn-primary" disabled={busy||testing}
      onClick={()=>run(async()=>{if(await stop())await connect(status.active!);})}>
      {tr('Переподключиться','Перепідключитися','Reconnect')}
    </button>}
    <TrafficSummary/>
    <SmartBrowserCard profiles={status?.profiles??[]} tun={status?.tun}/>
    <section className="t-card warp-card">
      {/^https?:/.test(text.trim())&&<input className="t-input" autoComplete="off" placeholder="Название группы подписки" value={group} onChange={e=>setGroup(e.target.value)}/>}
      <textarea className="t-input" rows={3} value={text} placeholder={l[1]} spellCheck={false} autoComplete="off" disabled={busy} onChange={e => setText(e.target.value)}/>
      <div className="warp-actions items-center">
        <label className="t-btn t-btn-ghost cursor-pointer"><Upload size={15}/>{l[2]}
          <input type="file" hidden accept=".txt,.json,.conf" disabled={busy} onChange={async e => {
            const file = e.target.files?.[0]; e.target.value = "";
            if (file) await run(async () => { if (file.size > 2097152) throw Error("> 2 MB"); setText(await file.text()); });
          }}/>
        </label>
        <button className="t-btn t-btn-primary" disabled={busy || testing || !text.trim()} onClick={() => run(async () => {
          if (happ) {
            await invoke("vpn_open_happ", { text });
            setText("");
            setNotice({ru:"Ссылка передана приложению Happ", en:"Link sent to Happ", uk:"Посилання передано до Happ"}[language]);
            return;
          }
          if (http && !window.confirm(warning)) return;
          const count = await invoke<number>("vpn_import", { text, allowHttp: http, download:{group,agent:net.agent,timeout:net.timeout,proxy:net.proxy} });
          cancel();setGroup("");setText(""); setNotice(l[10] + " · " + count);
        })}>{happ ? happButton : l[0]}</button>
        <span className="warp-note">{happ ? happHelp : http ? warning : notice || l[11]}</span>
      </div>
    </section>
    <section className="t-card warp-card">
      <div className="warp-actions items-center">
        <Connection net={net} update={update} locked={active||busy||testing}/>
        <button className="t-btn t-btn-ghost" onClick={()=>settings.current?.showModal()}><Settings2 size={16}/>{title}</button>
        <span className="warp-note">{mode ? l[12] : "127.0.0.1:"+(status?.port??net.port)}</span>
      </div>
      {incompatible&&<div className="warp-err">Для правил приложений и исключений выберите sing-box. <button className="t-btn t-btn-ghost" disabled={testing||busy} onClick={()=>update({engine:"sing"})}>sing-box</button></div>}
      <dialog ref={settings} aria-labelledby="vpn-title" className="vpn-dialog m-auto rounded-2xl border border-line bg-card text-ink shadow-2xl backdrop:bg-black/60">
        <header className="warp-head"><h2 id="vpn-title">{title}</h2><button aria-label="Close" className="t-btn t-btn-ghost" onClick={()=>settings.current?.close()}><X size={18}/></button></header>
        {active&&<small>{l[4]} VPN → {title}</small>}
        {error&&<div className="warp-err">{error}</div>}
        <NetworkFields net={net} update={update} locked={active||busy||testing}/>
      <VpnOptions value={options} active={active} busy={busy||testing} fail={setError} change={next=>{
        if(next!==options)cancel();
        setOptions(next);
        localStorage.setItem("vpn.options.v1",JSON.stringify(next));
      }}/>
      <details>
        <summary>{l[5]}</summary>
        <div className="vpn-fields">
          <label>{l[6]}<input className="t-input" placeholder="example.org, example.net" disabled={active || busy || testing} value={domains} onChange={e => update({domains:e.target.value})}/></label>
          <label>{l[7]}<input className="t-input" placeholder="app.exe, game.exe" disabled={active || busy || testing} value={processes} onChange={e => update({processes:e.target.value})}/></label>
        </div>
      </details>
      <details><summary>Диагностика и очистка</summary><div className="warp-actions mt-3">{[false,true].map(restore=><button key={String(restore)} disabled={busy||testing} className="t-btn t-btn-ghost" onClick={()=>run(async()=>{if(!restore||window.confirm("Отключить VPN, освободить его маршруты и очистить кэш DNS?"))setReport(await invoke<string>("vpn_diagnostics",{restore}));})}>{restore?"Восстановить сеть":"DNS · IPv6 · Маршруты"}</button>)}</div><pre className="text-xs whitespace-pre-wrap">{report}</pre><div className="warp-actions mt-3"><button className="t-btn t-btn-danger" disabled={busy||active||testing} onClick={()=>window.confirm("Удалить все подписки, профили и настройки VPN?")&&manage("clear")}>Очистить VPN</button><button className="t-btn t-btn-danger" disabled={busy||testing} onClick={()=>window.confirm("Удалить ключи и настройки WARP?")&&manage("warp")}>Сбросить WARP</button></div></details>
      </dialog>
    </section>
    <section className="t-card warp-card">
      {active&&<details><summary>Трафик активных соединений · ↓ / ↑</summary>{Object.entries(traffic).map(([name,v])=><div key={name} className="vpn-path text-xs"><span className="flex-1 truncate" title={name}>{name}</span>{(v[0]/1024).toFixed(1)} / {(v[1]/1024).toFixed(1)} KiB</div>)}</details>}
      {groups.length>0&&<div className="space-y-2"><button className="t-btn t-btn-ghost" disabled={testing} onClick={()=>setFilter("")}>Все группы</button>{groups.map(g=><div key={g.key} className="warp-actions items-center"><button className={filter===g.key?"t-btn t-btn-accent-soft":"t-btn t-btn-ghost"} disabled={testing} onClick={()=>setFilter(g.key)}>{g.name}</button><small>{g.remaining!=null&&"Осталось "+(g.remaining/1073741824).toFixed(2)+" GiB · "}{!!g.expires&&"до "+new Date(g.expires*1000).toLocaleDateString()}</small><button className="t-btn t-btn-ghost" disabled={busy||testing||(g.proxy?!active:active)} title={g.proxy?"Через подключённый VPN":"Напрямую"} onClick={()=>{if(!g.proxy||window.confirm("Скачать через VPN и отключить его перед заменой серверов?"))void manage("refresh",g.key);}}>Обновить</button><button className="t-btn t-btn-ghost" disabled={busy||active||testing||g.proxy} onClick={()=>manage("auto",g.key)}>Авто · {g.auto?"24 ч":"выкл"}</button><button className="t-btn t-btn-ghost" disabled={busy||testing||active} aria-label="Удалить группу" onClick={()=>window.confirm("Удалить группу "+g.name+"?")&&manage("remove",g.key)}><Trash2 size={14}/></button></div>)}</div>}
      <h2 className="warp-section-title">{l[8]} · {status?.profiles.length ?? 0}</h2>
      <div className="warp-actions">{testing?<button className="t-btn t-btn-ghost" disabled={canceling} onClick={cancel}>{canceling?tr("Завершение проб…","Завершення проб…","Stopping probes…"):tr("Отменить проверку","Скасувати перевірку","Cancel scan")}</button>:<><button className="t-btn t-btn-ghost" disabled={busy||!visible.length} onClick={()=>scan(false)}>Проверить все · {options.probe.kind}</button><button className="t-btn t-btn-primary" disabled={busy||!autoPool.length||active} onClick={()=>scan(true)}>{tr("Автоподбор VPN","Автопідбір VPN","VPN auto selection")} · GET</button></>}</div>
      {progress&&testing&&!canceling&&<div role="status" className="text-xs text-ink2">{progress.phase==="screen"?tr("Первичный отбор","Первинний відбір","Screening"):tr("Финальные пробы","Фінальні проби","Final rounds")} · {progress.done}/{progress.total}</div>}
      {!testing&&tuneResults.length>0&&<div className="space-y-2" role="status">
        <h3 className="text-sm">{tr("Результаты автоподбора","Результати автопідбору","Auto selection results")}</h3>
        <p className="text-xs text-ink3">{tr("Победитель проверен по HTTPS через отдельный прокси; TUN и маршрутизация приложений не проверялись.","Переможець перевірений за HTTPS через окремий проксі; TUN та маршрутизація програм не перевірялися.","HTTPS was tested via a separate proxy; TUN and app routing were not tested.")}</p>
        {tuneResults.map(row=><div key={row.candidate.id} className="vpn-path text-xs flex-wrap">
          <span className="flex-1">{row.candidate.name}{recommendation?.candidate.id===row.candidate.id?" ★":""}<small className="block">{row.targets.map((target,i)=>"#"+(i+1)+" "+target.replies+"/"+target.attempts+" · "+(target.median===null?"—":target.median+" ms")).join(" / ")}</small></span>
          <span>{row.eligible?tr("Прошёл","Пройшов","Passed"):tr("Не прошёл","Не пройшов","Failed")} · {row.median===null?"—":row.median+" ms"} · {tr("Разброс","Розкид","Spread")} {row.spread===null?"—":row.spread+" ms"}</span>
          {recommendation?.candidate.id===row.candidate.id&&<button className="t-btn t-btn-primary" disabled={busy||active||incompatible||status?.profiles[row.candidate.id]?.revision!==row.candidate.revision} onClick={()=>run(()=>connect(row.candidate.id,row.candidate.revision))}>{tr("Подключить рекомендованный","Підключити рекомендований","Connect recommended")}</button>}
        </div>)}
      </div>}
      <div className="flex flex-wrap gap-2">
        <input type="search" disabled={testing} className="t-input flex-1 min-w-32" placeholder={tr('Найти сервер','Знайти сервер','Find server')} value={query} onChange={e=>search(e.target.value)}/>
        {(['all','stars','recent'] as const).map((k,i)=><button type="button" key={k} disabled={testing} aria-pressed={list===k} className={'t-btn '+(list===k?'t-btn-primary':'t-btn-ghost')} onClick={()=>setList(k)}>
          {[tr('Все','Усі','All'),tr('★ Избранные','★ Обрані','★ Favourites'),tr('Недавние','Нещодавні','Recent')][i]}
        </button>)}
      </div>
      {!visible.length&&<p className="text-xs text-ink4">{tr('Нет подходящих профилей','Немає відповідних профілів','No matching profiles')}</p>}
      {visible.sort((a,b)=>list==='recent'?recent.indexOf(a.p.uid)-recent.indexOf(b.p.uid):net.sort==="name"?a.p.name.localeCompare(b.p.name):net.sort==="ping"?latency(a.id)-latency(b.id):a.id-b.id).map(({p,id}) => <div key={id} className="vpn-row">
        <strong><button disabled={testing} aria-pressed={stars.includes(p.uid)} aria-label={tr('Избранное','Обране','Favourite')+' '+p.name} className="text-lg cursor-pointer mr-2"
          onClick={()=>saveIds('stars',stars.includes(p.uid)?stars.filter(k=>k!==p.uid):[p.uid,...stars])}>{stars.includes(p.uid)?'★':'☆'}</button>{p.kind}</strong><span title={p.name}>{p.group?.name&&p.group.name+" · "}{p.name}</span>
        <button className="t-btn t-btn-ghost" title={errors[id]} disabled={busy||testing} onClick={()=>scan(false,id)}>{autoScan||tuneResults.some(r=>r.candidate.id===id)?"GET":options.probe.kind} {ping[id] ?? "↻"}</button>
        {p.kind === "MTProto" ? <button className="t-btn t-btn-primary" disabled={busy||testing} onClick={() => run(() => invoke("vpn_telegram", { id }))}>Telegram ↗</button> :
        <button className="t-btn t-btn-primary" disabled={busy || (!active&&(testing||incompatible)) || (active && status?.active !== id)} onClick={() => run(() =>
          active ? (cancel(),stop()) : connect(id,p.revision)
        )}>{status?.active === id ? l[4] : l[3]}</button>}
        <button aria-label={l[9]} className="t-btn t-btn-ghost" disabled={busy || active || testing} onClick={() => {
          if (window.confirm(l[9])) void run(async () => { await invoke("vpn_remove", { id }); setPing({}); setErrors({}); });
        }}><Trash2 size={15}/></button>
      </div>)}
    </section>
  </div>;
}
