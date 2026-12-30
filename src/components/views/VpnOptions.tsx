import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { AppWindow, X } from "lucide-react";
import { useI18n } from "../../i18n";

export const defaults = {
  apps: {mode:"system", selected:[] as string[], blocked:[] as string[]},
  probe: {kind:"TCP",mode:"default",url:"https://www.gstatic.com/generate_204",count:4,timeout:7}
};
export function loadOptions(): typeof defaults {
  try {
    const saved = JSON.parse(localStorage.getItem("vpn.options.v1") || "{}");
    return {apps:{...defaults.apps,...saved.apps},probe:{...defaults.probe,...saved.probe}};
  } catch {return defaults;}
}
type Group = "selected"|"blocked";
export function VpnOptions({value,change,active,busy,fail}:{
  value:typeof defaults; change:(v:typeof defaults)=>void; active:boolean; busy:boolean; fail:(e:string)=>void
}) {
  const {language}=useI18n();
  const t = (ru:string,uk:string,en:string)=>({ru,uk,en})[language];
  const {apps,probe}=value;
  const [picker,setPicker]=useState<Group>();
  const [paths,setPaths]=useState<string[]>([]);
  const [filter,setFilter]=useState("");
  const update=(patch:Partial<typeof probe>)=>change({...value,probe:{...probe,...patch}});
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
        <p className="text-xs text-ink3">{t("TCP и ICMP — три попытки до сервера без учёта DNS, нужны два ответа. GET и HEAD измеряют ответ через прокси. Автовыбор перепроверяет тройку лидеров по медиане GET.","TCP та ICMP — три спроби без DNS, потрібно дві відповіді. Автовибір перевіряє трійку за медіаною GET.","TCP and ICMP use three attempts without DNS and require two replies. Auto selection checks the top three by median GET through the proxy.")}</p>
        {["GET","HEAD"].includes(probe.kind)&&<>
          <label>via Proxy<select className="t-input" value={probe.mode} onChange={e=>update({mode:e.target.value})}>{["default","double","keepalive"].map(m=><option key={m}>{m}</option>)}</select></label>
          <small className="warp-note">{t("default — один запрос. double и keepalive — лучший из двух, с новым соединением или повторным использованием соответственно.","default — один запит. double і keepalive — кращий з двох, з новим або повторним з’єднанням.","default sends one request. double and keepalive take the faster of two with fresh or reusable connections.")}</small>
          <label>{t("Таймаут HTTP, с","Таймаут HTTP, с","HTTP timeout, s")}<input className="t-input" type="number" min={1} max={60} value={probe.timeout} onChange={e=>update({timeout:Math.min(60,Math.max(1,Math.trunc(+e.target.value)))})}/></label>
          <label>URL<input className="t-input" type="url" value={probe.url} onChange={e=>update({url:e.target.value})}/></label>
        </>}
        <label>{t("Серверов одновременно","Серверів одночасно","Concurrent servers")}<input className="t-input" type="number" min={1} max={10} value={probe.count} onChange={e=>update({count:Math.min(10,Math.max(1,Math.trunc(+e.target.value)))})}/></label>
      </fieldset>
    </details>
  </>;
}
