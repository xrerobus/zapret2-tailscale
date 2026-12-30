import { useNetwork } from '../../utils/network';
import { loadOptions, VpnOptions } from "./VpnOptions";
import { TrafficSummary } from "../ConnectionCenter";
import { useCallback, useEffect, useState, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Shield, Trash2, Upload, Settings2, X } from "lucide-react";
import { useI18n } from "../../i18n";
import "./warp.css";
import "./vpn.css";
import { Connection, NetworkFields, readNetwork } from "./VpnNetwork";

type Group={proxy:boolean;name:string;key:string;updated:number;remaining?:number;expires?:number;auto:boolean};
type Status = { domains: string[]; processes: string[]; profiles: { uid:string; kind: string; name: string; group?:Group }[]; active: number | null; port: number | null; tun: boolean; protected:boolean; error?: string };
function savedIds(key:string):string[]{
  try {const ids=JSON.parse(localStorage.getItem('vpn.'+key)??'[]');return Array.isArray(ids)?ids:[];}catch{return [];}
}
const parts = (s: string) => s.split(/[,;\n]/).map(v => v.trim()).filter(Boolean);
const labels = {
  ru: ["Импорт", "Ссылка, HTTPS-подписка, base64, .conf или JSON", "Файл", "Подключить", "Отключить", "Напрямую", "Домены", "Процессы", "Профили", "Удалить профиль?", "Добавлено", "Ключи хранятся локально в data/vpn. Системный прокси не меняется.", "TUN приостановит zapret2. Требуются права администратора."],
  uk: ["Імпорт", "Посилання, HTTPS-підписка, base64, .conf або JSON", "Файл", "Підключити", "Відключити", "Напряму", "Домени", "Процеси", "Профілі", "Видалити профіль?", "Додано", "Ключі збережено локально в data/vpn. Системний проксі не змінюється.", "TUN призупинить zapret2. Потрібні права адміністратора."],
  en: ["Import", "Link, HTTPS subscription, base64, .conf or JSON", "File", "Connect", "Disconnect", "Bypass", "Domains", "Processes", "Profiles", "Delete profile?", "Added", "Keys are stored locally in data/vpn. System proxy stays unchanged.", "TUN pauses zapret2 and requires administrator privileges."]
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
  useEffect(()=>{
    generation.current++;setTesting(false);setPing({});setErrors({});
  },[networkId,options.probe.kind,options.probe.url,options.probe.mode,options.probe.timeout,status?.active]);
  const measure=async(id:number,token=generation.current,auto=false)=>{
    setPing(old=>({...old,[id]:"…"}));
    let result="—", reason="", value=Infinity;
    try {
      const ms=await invoke<number>("vpn_ping",{id,probe:auto?{...options.probe,kind:"GET",mode:"default"}:options.probe});
      if(!Number.isFinite(ms)||ms<0)throw Error('Invalid latency');
      value=ms;
      result=ms===0?"<1 ms":ms+" ms";
    }
    catch(e){reason=String(e);}
    if(token!==generation.current)return Infinity;
    setErrors(old=>({...old,[id]:reason}));
    setPing(old=>({...old,[id]:result}));return value;
  };
  const scan=async(auto:boolean,one?:number)=>{
    setAutoScan(auto);
    if(auto){setPing({});setErrors({});}
    const token=++generation.current;setTesting(true);setError("");
    const queue=one==null?visible.filter(({p})=>!auto||p.kind!=="MTProto").map(({id})=>id):[one];
    let best=-1,min=Infinity;
    const candidates:{id:number;ms:number}[]=[];
    try{await Promise.all(Array.from({length:options.probe.count},async()=>{while(queue.length&&generation.current===token){const id=queue.shift()!;const ms=await measure(id,token,auto);if(Number.isFinite(ms))candidates.push({id,ms});}}));
      if(auto&&token===generation.current){
        for(const candidate of candidates.sort((a,b)=>a.ms-b.ms).slice(0,3)){
          const times=[candidate.ms];
          for(let i=0;i<2&&token===generation.current;i++)times.push(await measure(candidate.id,token,true));
          const median=times.sort((a,b)=>a-b)[1];
          if(median<min){min=median;best=candidate.id}
        }
      }
      if(auto&&token===generation.current){
        setPing({});setErrors({});
        if(best<0)setError("Нет доступных серверов · GET");
        else await run(()=>connect(best));
      }
    }finally{if(token===generation.current){setTesting(false);setAutoScan(false)}}
  };
  const cancel=()=>{generation.current++;setTesting(false);setPing({});setErrors({});};
  const fingerprint=useRef("");
  const refresh = useCallback(async () => {
    try {
      const current = await invoke<Status>("vpn_status");
      const signature=JSON.stringify(current.profiles);
      if(fingerprint.current && fingerprint.current!==signature){generation.current++;setTesting(false);setPing({});setErrors({});setFilter("");}
      fingerprint.current=signature;setStatus(current);
      if(current.active!==null)setTraffic(await invoke<Record<string,number[]>>("vpn_traffic").catch(()=>({})));else setTraffic({});

    } catch (e) { setError(String(e)); }
  }, []);
  useEffect(() => {
    void refresh();
    const id = window.setInterval(refresh, 3000);
    return () => {generation.current++;window.clearInterval(id);};
  }, [refresh]);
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
  const connect=async(id:number)=>{
    const uid=status?.profiles[id]?.uid;
    await invoke("vpn_connect",{id,tun,domains:parts(domains),processes:parts(processes),apps:options.apps,network:{...net,exclusions:parts(net.exclusions),localDns:net.engine==="sing"&&net.localDns,lan:!external&&net.lan}});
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
        <Connection net={net} update={update} locked={active||busy}/>
        <button className="t-btn t-btn-ghost" onClick={()=>settings.current?.showModal()}><Settings2 size={16}/>{title}</button>
        <span className="warp-note">{mode ? l[12] : "127.0.0.1:"+(status?.port??net.port)}</span>
      </div>
      {incompatible&&<div className="warp-err">Для правил приложений и исключений выберите sing-box. <button className="t-btn t-btn-ghost" onClick={()=>update({engine:"sing"})}>sing-box</button></div>}
      <dialog ref={settings} aria-labelledby="vpn-title" className="vpn-dialog m-auto rounded-2xl border border-line bg-card text-ink shadow-2xl backdrop:bg-black/60">
        <header className="warp-head"><h2 id="vpn-title">{title}</h2><button aria-label="Close" className="t-btn t-btn-ghost" onClick={()=>settings.current?.close()}><X size={18}/></button></header>
        {active&&<small>{l[4]} VPN → {title}</small>}
        {error&&<div className="warp-err">{error}</div>}
        <NetworkFields net={net} update={update} locked={active||busy}/>
      <VpnOptions value={options} active={active} busy={busy||testing} fail={setError} change={next=>{
        if(next.probe!==options.probe)cancel();
        setOptions(next);
        localStorage.setItem("vpn.options.v1",JSON.stringify(next));
      }}/>
      <details>
        <summary>{l[5]}</summary>
        <div className="vpn-fields">
          <label>{l[6]}<input className="t-input" placeholder="example.org, example.net" disabled={active || busy} value={domains} onChange={e => update({domains:e.target.value})}/></label>
          <label>{l[7]}<input className="t-input" placeholder="app.exe, game.exe" disabled={active || busy} value={processes} onChange={e => update({processes:e.target.value})}/></label>
        </div>
      </details>
      <details><summary>Диагностика и очистка</summary><div className="warp-actions mt-3">{[false,true].map(restore=><button key={String(restore)} disabled={busy} className="t-btn t-btn-ghost" onClick={()=>run(async()=>{if(!restore||window.confirm("Отключить VPN, освободить его маршруты и очистить кэш DNS?"))setReport(await invoke<string>("vpn_diagnostics",{restore}));})}>{restore?"Восстановить сеть":"DNS · IPv6 · Маршруты"}</button>)}</div><pre className="text-xs whitespace-pre-wrap">{report}</pre><div className="warp-actions mt-3"><button className="t-btn t-btn-danger" disabled={busy||active||testing} onClick={()=>window.confirm("Удалить все подписки, профили и настройки VPN?")&&manage("clear")}>Очистить VPN</button><button className="t-btn t-btn-danger" disabled={busy} onClick={()=>window.confirm("Удалить ключи и настройки WARP?")&&manage("warp")}>Сбросить WARP</button></div></details>
      </dialog>
    </section>
    <section className="t-card warp-card">
      {active&&<details><summary>Трафик активных соединений · ↓ / ↑</summary>{Object.entries(traffic).map(([name,v])=><div key={name} className="vpn-path text-xs"><span className="flex-1 truncate" title={name}>{name}</span>{(v[0]/1024).toFixed(1)} / {(v[1]/1024).toFixed(1)} KiB</div>)}</details>}
      {groups.length>0&&<div className="space-y-2"><button className="t-btn t-btn-ghost" onClick={()=>setFilter("")}>Все группы</button>{groups.map(g=><div key={g.key} className="warp-actions items-center"><button className={filter===g.key?"t-btn t-btn-accent-soft":"t-btn t-btn-ghost"} onClick={()=>setFilter(g.key)}>{g.name}</button><small>{g.remaining!=null&&"Осталось "+(g.remaining/1073741824).toFixed(2)+" GiB · "}{!!g.expires&&"до "+new Date(g.expires*1000).toLocaleDateString()}</small><button className="t-btn t-btn-ghost" disabled={busy||testing||(g.proxy?!active:active)} title={g.proxy?"Через подключённый VPN":"Напрямую"} onClick={()=>{if(!g.proxy||window.confirm("Скачать через VPN и отключить его перед заменой серверов?"))void manage("refresh",g.key);}}>Обновить</button><button className="t-btn t-btn-ghost" disabled={busy||active||g.proxy} onClick={()=>manage("auto",g.key)}>Авто · {g.auto?"24 ч":"выкл"}</button><button className="t-btn t-btn-ghost" disabled={busy||testing||active} aria-label="Удалить группу" onClick={()=>window.confirm("Удалить группу "+g.name+"?")&&manage("remove",g.key)}><Trash2 size={14}/></button></div>)}</div>}
      <h2 className="warp-section-title">{l[8]} · {status?.profiles.length ?? 0}</h2>
      <div className="warp-actions">{testing?<button className="t-btn t-btn-ghost" onClick={cancel}>Отменить проверку</button>:<><button className="t-btn t-btn-ghost" disabled={busy||!visible.length} onClick={()=>scan(false)}>Проверить все · {options.probe.kind}</button><button className="t-btn t-btn-primary" disabled={active||busy||incompatible||!visible.length} onClick={()=>scan(true)}>Быстрейший · GET</button></>}</div>
      <div className="flex flex-wrap gap-2">
        <input type="search" className="t-input flex-1 min-w-32" placeholder={tr('Найти сервер','Знайти сервер','Find server')} value={query} onChange={e=>search(e.target.value)}/>
        {(['all','stars','recent'] as const).map((k,i)=><button type="button" key={k} aria-pressed={list===k} className={'t-btn '+(list===k?'t-btn-primary':'t-btn-ghost')} onClick={()=>setList(k)}>
          {[tr('Все','Усі','All'),tr('★ Избранные','★ Обрані','★ Favourites'),tr('Недавние','Нещодавні','Recent')][i]}
        </button>)}
      </div>
      {!visible.length&&<p className="text-xs text-ink4">{tr('Нет подходящих профилей','Немає відповідних профілів','No matching profiles')}</p>}
      {visible.sort((a,b)=>list==='recent'?recent.indexOf(a.p.uid)-recent.indexOf(b.p.uid):net.sort==="name"?a.p.name.localeCompare(b.p.name):net.sort==="ping"?latency(a.id)-latency(b.id):a.id-b.id).map(({p,id}) => <div key={id} className="vpn-row">
        <strong><button aria-pressed={stars.includes(p.uid)} aria-label={tr('Избранное','Обране','Favourite')+' '+p.name} className="text-lg cursor-pointer mr-2"
          onClick={()=>saveIds('stars',stars.includes(p.uid)?stars.filter(k=>k!==p.uid):[p.uid,...stars])}>{stars.includes(p.uid)?'★':'☆'}</button>{p.kind}</strong><span title={p.name}>{p.group?.name&&p.group.name+" · "}{p.name}</span>
        <button className="t-btn t-btn-ghost" title={errors[id]} disabled={busy||testing} onClick={()=>scan(false,id)}>{testing&&autoScan?"GET":options.probe.kind} {ping[id] ?? "↻"}</button>
        {p.kind === "MTProto" ? <button className="t-btn t-btn-primary" disabled={busy} onClick={() => run(() => invoke("vpn_telegram", { id }))}>Telegram ↗</button> :
        <button className="t-btn t-btn-primary" disabled={busy || (!active&&(testing||incompatible)) || (active && status?.active !== id)} onClick={() => run(() =>
          active ? stop() : connect(id)
        )}>{status?.active === id ? l[4] : l[3]}</button>}
        <button aria-label={l[9]} className="t-btn t-btn-ghost" disabled={busy || active || testing} onClick={() => {
          if (window.confirm(l[9])) void run(async () => { await invoke("vpn_remove", { id }); setPing({}); setErrors({}); });
        }}><Trash2 size={15}/></button>
      </div>)}
    </section>
  </div>;
}
