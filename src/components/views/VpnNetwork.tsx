import { useI18n } from "../../i18n";

export const networkDefaults = {
  engine:"proxy", protect:false, reconnect:false, coexistZapret:false, port:2080, mtu:1500, stack:"mixed", localDns:false,
  dns:"1.1.1.1", ipv6:true, strict:true, lan:false, sniff:true,
  domains:"", processes:"", exclusions:"", http:true, sort:"original", agent:"", timeout:15, proxy:false
};
type Network = typeof networkDefaults;
export function readNetwork(): Network {
  try {return {...networkDefaults,...JSON.parse(localStorage.getItem("vpn.network.v1") || "{}")};}
  catch {return networkDefaults;}
}
type Props = {net:Network; update:(patch:Partial<Network>)=>void; locked:boolean};
export function Connection({net,update,locked}:Props){
  const {language}=useI18n();
  const proxy={ru:"Прокси",uk:"Проксі",en:"Proxy"}[language];
  return <select className="t-input" aria-label="VPN" disabled={locked} value={net.engine} onChange={e=>update({engine:e.target.value,protect:e.target.value!=="proxy"&&net.protect,coexistZapret:e.target.value==="sing"&&net.coexistZapret})}>
    <option value="proxy">{proxy} · {net.http?"SOCKS5 / HTTP":"SOCKS5"}</option>
    <optgroup label="TUN">
      <option value="xray">Xray TUN</option>
      <option value="sing">TUN · sing-box</option>
      <option disabled value="happ">Happ TUN · {{ru:"только в Happ",uk:"лише в Happ",en:"Happ only"}[language]}</option>
      <option value="tun2proxy">TUN · tun2proxy</option>
    </optgroup>
  </select>;
}
export function NetworkFields({net,update,locked}:Props){
  const {language}=useI18n();
  const t=(ru:string,uk:string,en:string)=>({ru,uk,en})[language];
  const sing=net.engine==="sing";
  const proxy=net.engine==="proxy";
  const toggle=(key:"reconnect"|"http"|"lan"|"localDns"|"ipv6"|"strict"|"sniff",label:string)=>
    <label><input type="checkbox" disabled={net.protect&&["ipv6","strict","localDns","lan"].includes(key)} checked={net[key]} onChange={e=>update({[key]:e.target.checked,...((key==="reconnect"&&e.target.checked)||(key==="strict"&&!e.target.checked)||(key==="ipv6"&&!e.target.checked)?{coexistZapret:false}:{})})}/>{label}</label>;
  return <div className="vpn-options">
    <fieldset disabled={locked}>
      <strong>{t("Подключение","Підключення","Connection")}</strong>
      <Connection net={net} update={update} locked={locked}/>
      <label>127.0.0.1 · SOCKS5<input className="t-input" type="number" min={1} max={65535} value={net.port||""} onChange={e=>update({port:+e.target.value})}/></label>
      {toggle("reconnect",t("Автопереподключение · проверка через gstatic.com каждые 30 с (IPv4 для TUN)","Перезапуск транспорту при збої (IPv4 для TUN)","Restart failed transport (IPv4 for TUN)"))}
      {!proxy&&<><label><input type="checkbox" disabled={!net.protect && (net.lan || !!net.exclusions.trim() || !!net.domains.trim() || !!net.processes.trim())} checked={net.protect} onChange={e=>update(e.target.checked?{protect:true,strict:true,ipv6:true,localDns:false,coexistZapret:false}:{protect:false})}/>Kill Switch</label><small>{t("После аварии окна блокировка действует ещё 60 с. Блокирует прямые подключения при сбое TUN до отключения VPN или выхода из приложения. Нужен IPv4 сервера. Уберите прямые маршруты и отключите доступ к локальной сети.","Після аварії вікна захист діє ще 60 с. Блокує прямі з’єднання після збою TUN до вимкнення VPN або виходу з програми. Потрібна IPv4 сервера. Вимкніть прямі маршрути та доступ до локальної мережі.","Protection lasts 60 s after a GUI crash. Blocks direct connections on TUN failure until VPN disconnect or app exit. Requires a server IPv4 and no bypass rules or LAN access.")}</small></>}
      {sing&&<><label><input type="checkbox" checked={net.coexistZapret} disabled={net.protect||net.reconnect||!net.strict||!net.ipv6} onChange={e=>update({coexistZapret:e.target.checked})}/>{t("TUN + zapret2 (экспериментально)","TUN + zapret2 (експериментально)","TUN + zapret2 (experimental)")}</label>
      <small>{t("Один TUN. Zapret обрабатывает прямой трафик. Нужны строгие маршруты и IPv6; несовместимо с Kill Switch и автопереподключением.","Один TUN. Zapret обробляє прямий трафік. Потрібні суворі маршрути та IPv6; несумісно з Kill Switch і автоперепідключенням.","One TUN. Zapret handles direct traffic. Requires strict routes and IPv6; incompatible with Kill Switch and auto-reconnect.")}</small></>}
      {toggle("http",t("Принимать также HTTP-прокси","Також приймати HTTP-проксі","Enable HTTP proxy on this port"))}
      {(proxy||sing||net.exclusions)&&<label>{t("Напрямую","Напряму","Bypass")} · IP / CIDR<input className="t-input" placeholder="192.168.0.0/16" disabled={net.protect} value={net.exclusions} onChange={e=>update({exclusions:e.target.value})}/></label>}
      {(proxy||sing)&&toggle("lan",t("Локальная сеть напрямую","Локальна мережа напряму","Bypass local networks"))}
      {toggle("sniff",t("Распознавать протокол и домен","Розпізнавати протокол і домен","Sniff protocol and domain"))}
      {!proxy&&<>
        <label>MTU<input className="t-input" type="number" min={1280} max={9000} value={net.mtu||""} onChange={e=>update({mtu:+e.target.value})}/></label>
        {toggle("ipv6",t("Маршрутизировать IPv6 через TUN","Спрямовувати IPv6 через TUN","Route IPv6 through TUN"))}
        {!net.ipv6&&<small>{t("IPv6 может идти напрямую","IPv6 може йти напряму","IPv6 may bypass the tunnel")}</small>}
        {sing&&<>
          <label>TCP/IP<select className="t-input" value={net.stack} onChange={e=>update({stack:e.target.value})}>{["mixed","system","gvisor"].map(s=><option key={s}>{s}</option>)}</select></label>
          {toggle("strict",t("Строгая маршрутизация","Сувора маршрутизація","Strict routing"))}
          {toggle("localDns",t("Использовать локальный DNS","Використовувати локальний DNS","Use local DNS"))}
        </>}
        {sing&&net.localDns?<small>{t("Системный DNS может работать вне VPN.","Системний DNS може працювати поза VPN.","Local DNS can bypass VPN.")}</small>:
          <label>{sing?"DNS over HTTPS":"DNS"}<select className="t-input" value={net.dns} onChange={e=>update({dns:e.target.value})}>
          {["1.1.1.1","1.0.0.1","8.8.8.8","9.9.9.9"].map(ip=><option key={ip}>{ip}</option>)}</select></label>}
        {!sing&&<small>{t("Нужен IPv4 сервера. Для правил приложений и исключений выберите sing-box.","Потрібна IPv4 сервера. Для правил програм виберіть sing-box.","Requires server IPv4. Use sing-box for app rules and exclusions.")}</small>}
      </>}
    </fieldset>
    <details><summary>{t("Подписки и профили","Підписки та профілі","Subscriptions and profiles")}</summary>
      <fieldset>
        <label>User-Agent<input className="t-input" placeholder="zapret2-gui/1.7.5" value={net.agent} onChange={e=>update({agent:e.target.value})}/></label>
        <label>{t("Таймаут загрузки, с","Час очікування, с","Download timeout, s")}<input type="number" className="t-input" min={1} max={120} value={net.timeout} onChange={e=>update({timeout:Math.max(1,Math.min(120,Math.trunc(+e.target.value)))})}/></label>
        <label><input type="checkbox" checked={net.proxy} onChange={e=>update({proxy:e.target.checked})}/>{t("Загружать через активный VPN","Завантажувати через активний VPN","Download through active VPN")}</label>
        <label>{t("Порядок","Порядок","Order")}<select className="t-input" value={net.sort} onChange={e=>update({sort:e.target.value})}>
        <option value="original">{t("Как в подписке","Як у підписці","Subscription order")}</option><option value="name">A → Z</option><option value="ping">Ping ↑</option></select></label>
      </fieldset>
    </details>
  </div>;
}
