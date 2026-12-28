import { loadOptions, VpnOptions } from "./VpnOptions";
import { useCallback, useEffect, useState, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Shield, Trash2, Upload, Settings2, X } from "lucide-react";
import { useI18n } from "../../i18n";
import "./warp.css";
import "./vpn.css";
import { Connection, NetworkFields, readNetwork } from "./VpnNetwork";

type Status = { domains: string[]; processes: string[]; profiles: { kind: string; name: string }[]; active: number | null; port: number | null; tun: boolean; error?: string };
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
  const [ping, setPing] = useState<Record<number, string>>({});
  const [options,setOptions]=useState(loadOptions);
  const [errors,setErrors]=useState<Record<number,string>>({});
  const measure=async(id:number)=>{
    setPing(old=>({...old,[id]:"…"}));
    let result="—", reason="";
    try {result=await invoke<number>("vpn_ping",{id,probe:options.probe})+" ms";}
    catch(e){reason=String(e);}
    setErrors(old=>({...old,[id]:reason}));
    setPing(old=>({...old,[id]:result}));
  };
  const measureAll=async()=>{
    const queue=status?.profiles.map((_,id)=>id)??[];
    await Promise.all(Array.from({length:options.probe.count},async()=>{
      while(queue.length) await measure(queue.shift()!);
    }));
  };
  const refresh = useCallback(async () => {
    try {
      const current = await invoke<Status>("vpn_status");
      setStatus(current);

    } catch (e) { setError(String(e)); }
  }, []);
  useEffect(() => {
    void refresh();
    const id = window.setInterval(refresh, 3000);
    return () => window.clearInterval(id);
  }, [refresh]);
  const run = async (fn: () => Promise<unknown>) => {
    setBusy(true); setError(""); setNotice("");
    try { await fn(); } catch (e) { setError(String(e)); }
    finally { await refresh(); setBusy(false); }
  };
  const latency=(id:number)=>Number.isFinite(parseFloat(ping[id]))?parseFloat(ping[id]):Infinity;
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
  const mode = active ? status?.tun : tun;
  return <div className="warp-view vpn-view">
    <header className="warp-head">
      <div className="warp-head-title"><Shield size={20}/><h1>VPN</h1></div>
      {active && <button className="t-btn t-btn-danger" disabled={busy} onClick={() => run(() => invoke("vpn_stop"))}>{l[4]}</button>}
    </header>
    {(error || status?.error) && <div role="alert" className="warp-err">{error || status?.error}</div>}
    <section className="t-card warp-card">
      <textarea className="t-input" rows={3} value={text} placeholder={l[1]} spellCheck={false} autoComplete="off" disabled={busy} onChange={e => setText(e.target.value)}/>
      <div className="warp-actions items-center">
        <label className="t-btn t-btn-ghost cursor-pointer"><Upload size={15}/>{l[2]}
          <input type="file" hidden accept=".txt,.json,.conf" disabled={busy} onChange={async e => {
            const file = e.target.files?.[0]; e.target.value = "";
            if (file) await run(async () => { if (file.size > 2097152) throw Error("> 2 MB"); setText(await file.text()); });
          }}/>
        </label>
        <button className="t-btn t-btn-primary" disabled={busy || !text.trim()} onClick={() => run(async () => {
          if (happ) {
            await invoke("vpn_open_happ", { text });
            setText("");
            setNotice({ru:"Ссылка передана приложению Happ", en:"Link sent to Happ", uk:"Посилання передано до Happ"}[language]);
            return;
          }
          if (http && !window.confirm(warning)) return;
          const count = await invoke<number>("vpn_import", { text, allowHttp: http, download:{agent:net.agent,timeout:net.timeout,proxy:net.proxy} });
          setText(""); setNotice(l[10] + " · " + count);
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
      <dialog ref={settings} aria-labelledby="vpn-title" className="vpn-dialog m-auto rounded-2xl border border-line bg-card text-ink shadow-2xl backdrop:bg-black/60">
        <header className="warp-head"><h2 id="vpn-title">{title}</h2><button aria-label="Close" className="t-btn t-btn-ghost" onClick={()=>settings.current?.close()}><X size={18}/></button></header>
        {active&&<small>{l[4]} VPN → {title}</small>}
        {error&&<div className="warp-err">{error}</div>}
        <NetworkFields net={net} update={update} locked={active||busy}/>
      <VpnOptions value={options} active={active} busy={busy} fail={setError} change={next=>{
        if(next.probe!==options.probe){setPing({});setErrors({});}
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
      </dialog>
    </section>
    <section className="t-card warp-card">
      <h2 className="warp-section-title">{l[8]} · {status?.profiles.length ?? 0}</h2>
      <button className="t-btn t-btn-ghost self-start" disabled={busy || !status?.profiles.length} onClick={()=>run(measureAll)}>{{ru:"Проверить все",uk:"Перевірити всі",en:"Test all"}[language]} · {options.probe.kind}</button>
      {status?.profiles.map((p,id)=>({p,id})).sort((a,b)=>net.sort==="name"?a.p.name.localeCompare(b.p.name):net.sort==="ping"?latency(a.id)-latency(b.id):a.id-b.id).map(({p,id}) => <div key={id} className="vpn-row">
        <strong>{p.kind}</strong><span title={p.name}>{p.name}</span>
        <button className="t-btn t-btn-ghost" title={errors[id]} disabled={busy} onClick={()=>run(()=>measure(id))}>{options.probe.kind} {ping[id] ?? "↻"}</button>
        {p.kind === "MTProto" ? <button className="t-btn t-btn-primary" disabled={busy} onClick={() => run(() => invoke("vpn_telegram", { id }))}>Telegram ↗</button> :
        <button className="t-btn t-btn-primary" disabled={busy || (active && status.active !== id)} onClick={() => run(() =>
          active ? invoke("vpn_stop") : invoke("vpn_connect", { id, tun, domains: parts(domains), processes: parts(processes), apps: options.apps, network: {...net, exclusions:parts(net.exclusions), localDns:net.engine==="sing" && net.localDns, lan:["proxy","sing"].includes(net.engine) && net.lan} })
        )}>{status.active === id ? l[4] : l[3]}</button>}
        <button aria-label={l[9]} className="t-btn t-btn-ghost" disabled={busy || active} onClick={() => {
          if (window.confirm(l[9])) void run(async () => { await invoke("vpn_remove", { id }); setPing({}); setErrors({}); });
        }}><Trash2 size={15}/></button>
      </div>)}
    </section>
  </div>;
}
