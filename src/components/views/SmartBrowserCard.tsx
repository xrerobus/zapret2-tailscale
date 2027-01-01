import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useI18n } from "../../i18n";

type Profile = { uid: string; revision: string; name: string; kind: string };
type SmartStatus = { running: boolean; pac_url: string | null; domains: string[]; vpn_name: string | null; routes: {host:string;route:"direct"|"warp"|"vpn"|null}[] };
const stopped: SmartStatus = {running:false,pac_url:null,domains:[],vpn_name:null,routes:[]};
const text = {
  ru: { title:"Умный резерв браузера", description:"Экспериментальный режим: только указанные HTTPS-домены. Сначала прямая проверка, затем локальный WARP, затем выбранный VPN. Остальные сайты напрямую. Никаких TUN, системного прокси и перехвата TLS.", domains:"Домены для проверки (по одному на строку)", profile:"Резервный VPN-профиль", select:"Выберите профиль", start:"Включить резерв", stop:"Остановить резерв", pac:"PAC для браузера", help:"Firefox: Настройки → прокси → URL автоматической настройки. Вставьте этот URL и нажмите OK. Для отключения верните прежние настройки. При смене доменов обновите PAC.", copy:"Копировать", direct:"Напрямую", unavailable:"Недоступно", empty:"Ожидает первое посещение домена.", tun:"Сначала отключите другой TUN.", error:"Не удалось запустить браузерный резерв", account:"Сначала зарегистрируйте выбранный аккаунт WARP; VPN-профиль должен быть импортирован." },
  en: { title:"Smart browser reserve", description:"Experimental mode for explicitly listed HTTPS domains. Try direct, then local WARP, then the selected VPN. All other sites stay direct. No TUN, system proxy or TLS interception.", domains:"Domains to check (one per line)", profile:"Backup VPN profile", select:"Choose a profile", start:"Enable reserve", stop:"Stop reserve", pac:"Browser PAC URL", help:"Firefox: Settings → Proxy → Automatic proxy configuration URL. Paste this URL and click OK. Restore the previous proxy settings to disable. Reload the PAC when domains change.", copy:"Copy", direct:"Direct", unavailable:"Unavailable", empty:"Waiting for the first domain visit.", tun:"Stop other TUN first.", error:"Could not start browser reserve", account:"Register the selected WARP account and import a VPN profile first." },
  uk: { title:"Розумний резерв браузера", description:"Експериментальний режим лише для зазначених HTTPS-доменів. Спочатку напряму, потім локальний WARP, потім вибраний VPN. Інші сайти напряму. Без TUN, системного проксі та перехоплення TLS.", domains:"Домени для перевірки (по одному на рядок)", profile:"Резервний VPN-профіль", select:"Виберіть профіль", start:"Увімкнути резерв", stop:"Зупинити резерв", pac:"PAC для браузера", help:"Firefox: Налаштування → проксі → URL автоматичного налаштування. Вставте цей URL і натисніть OK. Для вимкнення поверніть попередні параметри. Після зміни доменів оновіть PAC.", copy:"Копіювати", direct:"Напряму", unavailable:"Недоступно", empty:"Очікує перше відвідування домену.", tun:"Спочатку вимкніть інший TUN.", error:"Не вдалося запустити резерв браузера", account:"Спочатку зареєструйте вибраний акаунт WARP та імпортуйте VPN-профіль." }
};

export function SmartBrowserCard({profiles,tun}:{profiles:Profile[];tun?:boolean}) {
  const {language}=useI18n();
  const t=text[language];
  const [status,setStatus]=useState(stopped);
  const [domains,setDomains]=useState("twitch.tv\nttvnw.net\njtvnw.net\ntwitchcdn.net");
  const [uid,setUid]=useState("");
  const [busy,setBusy]=useState(false);
  const [error,setError]=useState("");
  const mounted=useRef(false);
  const operation=useRef(false);
  const selected=profiles.findIndex(p=>p.uid===uid&&p.kind!=="MTProto");
  const refresh=useCallback(async()=>{
    try {
      const current=await invoke<SmartStatus>("smart_status");
      if(mounted.current&&!operation.current)setStatus(current);
    } catch { /* Older versions or unavailable backend don't change proxy settings. */ }
  },[]);
  useEffect(()=>{
    mounted.current=true;
    void refresh();
    const id=window.setInterval(()=>{if(!document.hidden&&!operation.current)void refresh()},2000);
    return()=>{mounted.current=false;window.clearInterval(id)};
  },[refresh]);
  const start=async()=>{
    if(operation.current||selected<0||tun)return;
    const items=domains.split(/[\n,;]+/).map(x=>x.trim()).filter(Boolean);
    if(!items.length)return;
    operation.current=true;setBusy(true);setError("");
    try{
      const current=await invoke<SmartStatus>("smart_start",{domains:items,vpnId:selected,vpnRevision:profiles[selected].revision});
      if(mounted.current)setStatus(current);
    }catch(e){if(mounted.current)setError(t.error+": "+String(e))}
    finally{operation.current=false;if(mounted.current)setBusy(false);void refresh()}
  };
  const stop=async()=>{
    if(operation.current)return;
    operation.current=true;setBusy(true);setError("");
    try{await invoke("smart_stop");if(mounted.current)setStatus(stopped)}
    catch(e){if(mounted.current)setError(String(e))}
    finally{operation.current=false;if(mounted.current)setBusy(false);void refresh()}
  };
  return <section className="t-card warp-card" aria-label={t.title}>
    <h2 className="warp-section-title">{t.title}</h2>
    <p className="warp-note">{t.description}</p>
    {!status.running&&<>
      <p className="warp-note">{t.account}</p>
      <label className="warp-account-field">{t.domains}<textarea className="t-input" value={domains} onChange={e=>setDomains(e.target.value)} rows={4} spellCheck={false} autoComplete="off" disabled={busy}/></label>
      <label className="warp-account-field">{t.profile}
        <select className="t-input" value={uid} onChange={e=>setUid(e.target.value)} disabled={busy}>
          <option value="">{t.select}</option>
          {profiles.filter(p=>p.kind!=="MTProto").map(p=><option key={p.uid} value={p.uid}>{p.name} · {p.kind}</option>)}
        </select>
      </label>
      {tun&&<p className="warp-note">{t.tun}</p>}
      <button type="button" className="t-btn t-btn-primary" disabled={busy||selected<0||!!tun||!domains.trim()} onClick={()=>void start()}>{t.start}</button>
    </>}
    {status.running&&<>
      <div className="warp-row"><span>{status.domains.join(", ")}</span><span className="warp-meta">{status.vpn_name}</span></div>
      <label className="warp-account-field">{t.pac}<input className="t-input" readOnly value={status.pac_url??""} onFocus={e=>e.currentTarget.select()}/></label>
      <button type="button" className="t-btn t-btn-ghost" onClick={()=>{if(status.pac_url)void navigator.clipboard.writeText(status.pac_url).catch(()=>{})}}>{t.copy}</button>
      <p className="warp-note">{t.help}</p>
      {status.routes.length ? <div className="space-y-1">
        {status.routes.map(row=><div className="warp-row" key={row.host}><span>{row.host}</span><span className="warp-meta">{row.route===null?t.unavailable:row.route==="direct"?t.direct:row.route.toUpperCase()}</span></div>)}
      </div>:<p className="warp-note">{t.empty}</p>}
      <button className="t-btn t-btn-danger" type="button" disabled={busy} onClick={()=>void stop()}>{t.stop}</button>
    </>}
    {error&&<p className="warp-err" role="alert">{error}</p>}
  </section>;
}
