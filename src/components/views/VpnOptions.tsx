import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { AppWindow, X } from "lucide-react";
import { useI18n } from "../../i18n";
import { normalizeVpnAuto, vpnAutoDefaults } from "../../utils/vpnAutoTune";

export const defaults = {
  apps: {mode:"system", selected:[] as string[], blocked:[] as string[]},
  probe: {kind:"TCP",mode:"default",url:"https://www.gstatic.com/generate_204",count:4,timeout:7},
  auto: vpnAutoDefaults
};
export function loadOptions(): typeof defaults {
  try {
    const saved = JSON.parse(localStorage.getItem("vpn.options.v1") || "{}");
    const apps:typeof defaults.apps={...defaults.apps,...saved?.apps};
    const probe:typeof defaults.probe={...defaults.probe,...saved?.probe};
    if(!["system","direct","only"].includes(apps.mode))apps.mode=defaults.apps.mode;
    for(const key of ["selected","blocked"] as const){
      const paths=Array.isArray(apps[key])?apps[key].filter((path:unknown)=>typeof path==="string"&&path.trim()):[];
      const seen=new Set<string>();
      apps[key]=paths.filter((path:string)=>{const id=path.toLowerCase();if(seen.has(id))return false;seen.add(id);return true;});
    }
    // The existing block rule takes priority even for inconsistent saved lists.
    const blocked=new Set(apps.blocked.map(path=>path.toLowerCase()));
    apps.selected=apps.selected.filter(path=>!blocked.has(path.toLowerCase()));
    if(!["GET","HEAD","TCP","ICMP"].includes(probe.kind))probe.kind=defaults.probe.kind;
    if(!["default","double","keepalive"].includes(probe.mode))probe.mode=defaults.probe.mode;
    if(typeof probe.url!=="string")probe.url=defaults.probe.url;
    try{const u=new URL(probe.url.trim());if(!["http:","https:"].includes(u.protocol)||!u.hostname)probe.url=defaults.probe.url;}catch{probe.url=defaults.probe.url;}
    if(!Number.isInteger(probe.count)||probe.count<1||probe.count>10)probe.count=defaults.probe.count;
    if(!Number.isInteger(probe.timeout)||probe.timeout<1||probe.timeout>60)probe.timeout=defaults.probe.timeout;
    return {apps,probe,auto:normalizeVpnAuto(saved?.auto)};
  } catch {return defaults;}
}
type Group = "selected"|"blocked";
export function VpnOptions({value,change,active,busy,fail}:{
  value:typeof defaults; change:(v:typeof defaults)=>void; active:boolean; busy:boolean; fail:(e:string)=>void
}) {
  const {language}=useI18n();
  const t = (ru:string,uk:string,en:string)=>({ru,uk,en})[language];
  const {apps,probe,auto}=value;
  const [picker,setPicker]=useState<Group>();
  const [paths,setPaths]=useState<string[]>([]);
  const [filter,setFilter]=useState("");
  const update=(patch:Partial<typeof probe>)=>change({...value,probe:{...probe,...patch}});
  const updateAuto=(patch:Partial<typeof auto>)=>change({...value,auto:{...auto,...patch}});
  const modify=(group:Group,path:string,add:boolean)=>{
    const without=(g:Group)=>apps[g].filter(x=>x.toLowerCase()!==path.toLowerCase());
    const next={...apps,[group]:without(group)};
    if(add){
      const other=group==="selected"?"blocked":"selected";
      next[other]=without(other);
      next[group]=[...next[group],path];
    }
    change({...value,apps:next});
  };
  const choose=async(group:Group,file:boolean)=>{
    try{
      if(file){
        const path=await open({multiple:false,filters:[{name:"Windows",extensions:["exe"]}]});
        if(path) modify(group,path,true);
      }else{
        setFilter(""); setPicker(group); setPaths([]);
        setPaths(await invoke<string[]>("vpn_processes"));
      }
    }catch(e){fail(String(e));}
  };
  const modes=[t("Системные настройки","Системні налаштування","System settings"),t("Выбранные напрямую","Вибрані напряму","Bypass selected apps"),t("VPN только для выбранных","VPN лише для вибраних","VPN for selected apps only")];
  return <>
    <details className="vpn-options">
      <summary>{t("Маршрутизация приложений","Маршрутизація програм","App routing")} · {modes[["system","direct","only"].indexOf(apps.mode)]}</summary>
      <fieldset disabled={busy||active}>
        {["system","direct","only"].map((mode,i)=><label key={mode}><input type="radio" name="vpn-app" checked={apps.mode===mode} onChange={()=>change({...value,apps:{...apps,mode}})}/>{modes[i]}</label>)}
        <small className="warp-note">{t("TUN перехватывает трафик автоматически. В режиме прокси правила действуют только для подключённых к нему программ. Блокировка действует во всех режимах VPN.","TUN перехоплює трафік автоматично. Проксі обробляє лише підключені програми. Блокування діє в усіх режимах VPN.","TUN captures traffic automatically. Proxy rules only cover apps using the proxy. The block list applies in all VPN modes.")}</small>
        {(["selected","blocked"] as const).map(group=><div key={group}>
          <strong>{group==="selected"?t("Выбранные приложения","Вибрані програми","Selected apps"):t("Блок-лист","Блокування","Block list")} · {apps[group].length}</strong>
          {apps[group].map(path=><div className="vpn-path" key={path}><AppWindow size={16}/><div><b>{path.split("\\").pop()}</b><small>{path}</small></div><button className="t-btn t-btn-ghost" aria-label={"− "+path} onClick={()=>modify(group,path,false)}><X size={15}/></button></div>)}
          <div className="warp-actions">
            <button className="t-btn t-btn-ghost" onClick={()=>picker===group?setPicker(undefined):void choose(group,false)}>+ {t("Из списка процессов","Зі списку процесів","Running processes")}</button>
            <button className="t-btn t-btn-ghost" onClick={()=>void choose(group,true)}>+ {t("Выбрать","Вибрати","Choose")} EXE</button>
          </div>
          {picker===group && <><input className="t-input" placeholder={t("Поиск по пути","Пошук за шляхом","Search path")} value={filter} onChange={e=>setFilter(e.target.value)}/>
          <div className="vpn-picker">{paths.filter(p=>p.toLowerCase().includes(filter.toLowerCase())).map(path=><label key={path}><input type="checkbox" checked={apps[group].some(p=>p.toLowerCase()===path.toLowerCase())} onChange={e=>modify(group,path,e.target.checked)}/>{path}</label>)}</div></>}
        </div>)}
      </fieldset>
    </details>
    <details className="vpn-options">
      <summary>{t("Тип пинга","Тип пінгу","Ping type")} · {probe.kind}</summary>
      <fieldset disabled={busy}>
        <div className="warp-actions">{["GET","HEAD","TCP","ICMP"].map(kind=><label key={kind}><input type="radio" name="vpn-ping" checked={probe.kind===kind} onChange={()=>update({kind})}/>{["GET","HEAD"].includes(kind)?"via Proxy ":""}{kind}</label>)}</div>
        <p className="text-xs text-ink3">{t("TCP и ICMP — три попытки до сервера без учёта DNS, нужны два ответа. GET и HEAD измеряют ответ через прокси.","TCP та ICMP — три спроби без DNS, потрібно дві відповіді. GET та HEAD вимірюють відповідь через проксі.","TCP and ICMP use three attempts without DNS and require two replies. GET and HEAD measure through the proxy.")}</p>
        {["GET","HEAD"].includes(probe.kind)&&<>
          <label>via Proxy<select className="t-input" value={probe.mode} onChange={e=>update({mode:e.target.value})}>{["default","double","keepalive"].map(m=><option key={m}>{m}</option>)}</select></label>
          <small className="warp-note">{t("default — один запрос. double и keepalive — лучший из двух, с новым соединением или повторным использованием соответственно.","default — один запит. double і keepalive — кращий з двох, з новим або повторним з’єднанням.","default sends one request. double and keepalive take the faster of two with fresh or reusable connections.")}</small>
          <label>{t("Таймаут HTTP, с","Таймаут HTTP, с","HTTP timeout, s")}<input className="t-input" type="number" min={1} max={60} value={probe.timeout} onChange={e=>update({timeout:Math.min(60,Math.max(1,Math.trunc(+e.target.value)))})}/></label>
          <label>URL<input className="t-input" type="url" value={probe.url} onChange={e=>update({url:e.target.value})}/></label>
        </>}
        <label>{t("Серверов одновременно","Серверів одночасно","Concurrent servers")}<input className="t-input" type="number" min={1} max={10} value={probe.count} onChange={e=>update({count:Math.min(10,Math.max(1,Math.trunc(+e.target.value)))})}/></label>
      </fieldset>
    </details>
    <details className="vpn-options">
      <summary>{t("Автоподбор VPN","Автопідбір VPN","VPN auto selection")}</summary>
      <fieldset disabled={busy}>
        <label>{t("Какие профили проверять","Які профілі перевіряти","Profile scope")}<select className="t-input" value={auto.scope} onChange={e=>updateAuto({scope:e.target.value})}>
          <option value="visible">{t("Текущая выборка","Поточна вибірка","Current list")}</option>
          <option value="all">{t("Все профили","Усі профілі","All profiles")}</option>
          <option value="stars">{t("Избранное","Обране","Favourites")}</option>
        </select></label>
        <label>{t("Основная проверка HTTPS","Основна перевірка HTTPS","Primary HTTPS target")}<input className="t-input" type="url" autoComplete="off" spellCheck={false} value={auto.target} onChange={e=>updateAuto({target:e.target.value})}/></label>
        <label>{t("Вторая проверка HTTPS (необязательно)","Друга перевірка HTTPS (необов'язково)","Secondary HTTPS target (optional)")}<input className="t-input" type="url" autoComplete="off" spellCheck={false} placeholder="https://example.org/" value={auto.secondary} onChange={e=>updateAuto({secondary:e.target.value})}/></label>
        <label>{t("Финалистов после первичного отбора","Фіналістів після первинного відбору","Finalists after screening")}<input className="t-input" type="number" min={1} max={10} value={auto.finalists} onChange={e=>updateAuto({finalists:Math.min(10,Math.max(1,Math.trunc(+e.target.value)))})}/></label>
        <label>{t("Независимых проверок на цель","Незалежних перевірок на ціль","Independent probes per target")}<select className="t-input" value={auto.samples} onChange={e=>updateAuto({samples:+e.target.value})}>{[3,5,7].map(n=><option key={n}>{n}</option>)}</select></label>
        <label>{t("Необходимые успешные ответы","Необхідні успішні відповіді","Required successful replies")}<select className="t-input" value={auto.reliability} onChange={e=>updateAuto({reliability:e.target.value})}>
          <option value="majority">{t("Большинство на каждой цели","Більшість для кожної цілі","Majority per target")}</option>
          <option value="all">{t("Все на каждой цели","Усі для кожної цілі","All per target")}</option>
        </select></label>
        <label>{t("При равной надёжности","За однакової надійності","When reliability is equal")}<select className="t-input" value={auto.rank} onChange={e=>updateAuto({rank:e.target.value})}>
          <option value="stable">{t("Меньший разброс","Менший розкид","Lower variation")}</option>
          <option value="fast">{t("Меньшая задержка","Менша затримка","Lower latency")}</option>
        </select></label>
        <label><input type="checkbox" checked={auto.autoConnect} onChange={e=>updateAuto({autoConnect:e.target.checked})}/>{t("Подключать победителя после моей команды автоподбора","Підключати переможця після моєї команди автопідбору","Connect the winner after I start auto selection")}</label>
        <small className="warp-note">{t("Во время GET-проверок отдельный SOCKS-прокси не меняет системные маршруты и не запускает TUN. Если автоподключение включено, после завершения проверок запускается выбранный вами режим VPN; TUN может изменить маршруты и приостановить zapret2. При отмене или устаревших результатах подключения нет.","Під час GET-перевірок окремий SOCKS-проксі не змінює системні маршрути й не запускає TUN. Якщо автопідключення увімкнено, після завершення запускається вибраний вами режим VPN; TUN може змінити маршрути й призупинити zapret2. При скасуванні або застарілих результатах підключення немає.","During GET checks, separate SOCKS proxies never change system routes or start TUN. If auto-connect is enabled, your selected VPN mode starts after checks complete; TUN may change routes and pause zapret2. Cancellation or stale results prevent connection.")}</small>
      </fieldset>
    </details>
  </>;
}
