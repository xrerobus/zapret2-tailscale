mod manager;
pub use manager::*;
mod happ;
mod import;
mod xray;
use crate::{
    commands::{ensure_not_exiting, AppState},
    engine::ManagedSidecar,
    tunnels::*,
};
pub use happ::*;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};
use tauri::State;

#[derive(Clone, Serialize, Deserialize)]
struct Profile {
    #[serde(default)]
    source: Option<Source>,
    kind: String,
    name: String,
    node: Value,
}
impl Profile {
    // Opaque process-local revision: detects a replaced profile even if the
    // displayed name, server address and group remain identical. Never expose
    // credentials or a reusable unsalted hash of them to the UI.
    fn revision(&self) -> String {
        use sha2::{Digest, Sha256};
        static SALT: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
        let mut hash = Sha256::new();
        hash.update(SALT.get_or_init(rand::random::<[u8; 32]>));
        hash.update(serde_json::to_vec(self).expect("serializable VPN profile"));
        format!("{:x}", hash.finalize())
    }

    fn verify_revision(&self, expected: Option<&str>) -> Result<(), String> {
        if expected.is_some_and(|id| id != self.revision()) {
            return Err("Профиль VPN изменился; повторите проверку".into());
        }
        Ok(())
    }

    fn address(&self) -> Result<(&str, u16), String> {
        let n = &self.node;
        let (host, p) = match self.kind.as_str() {
            "MASQUE" => (&n["endpoint_v4"], 443),
            "WIREGUARD" | "AWG" => (
                &n["peers"][0]["address"],
                n["peers"][0]["port"].as_u64().unwrap_or_default(),
            ),
            _ => (&n["server"], n["server_port"].as_u64().unwrap_or_default()),
        };
        Ok((
            host.as_str()
                .filter(|h| !h.is_empty())
                .ok_or("Нет адреса")?,
            u16::try_from(p)
                .ok()
                .filter(|p| *p > 0)
                .ok_or("Нет порта")?,
        ))
    }
    /// Resolve once before creating routes, and use that exact IPv4 for
    /// the runtime config and its filter exclusion. Saved profiles stay intact.
    async fn pinned_for_coexist(&self) -> Result<(Self,std::net::Ipv4Addr),String> {
        let (host,port)=self.address()?;
        let ip=if let Ok(ip)=host.parse::<std::net::Ipv4Addr>() { ip } else {
            if host.parse::<std::net::Ipv6Addr>().is_ok() { return Err("TUN + Zapret requires an IPv4 endpoint".into()); }
            tokio::time::timeout(Duration::from_secs(5),tokio::net::lookup_host((host,port))).await
                .map_err(|_|"VPN IPv4 resolution timed out")?.map_err(|_|"VPN IPv4 resolution failed")?
                .find_map(|s|match s.ip() { std::net::IpAddr::V4(ip)=>Some(ip),_=>None })
                .ok_or("VPN server has no IPv4")?
        };
        Ok((self.pin_runtime(host,port,ip)?,ip))
    }

    fn pin_runtime(&self,host:&str,port:u16,ip:std::net::Ipv4Addr)->Result<Self,String> {
        if ip.is_unspecified() || ip.is_loopback() || ip.is_link_local() || ip.is_broadcast() || ip.is_multicast() {
            return Err("Invalid TUN coexistence endpoint".into());
        }
        let mut p=self.clone();
        let addr=ip.to_string();
        let domain = host!=addr;
        match p.kind.as_str() {
            "MASQUE" => p.node["endpoint_v4"]=json!(addr),
            "WIREGUARD" | "AWG" => {
                if p.node["peers"].as_array().is_none_or(|peers| peers.len()!=1) {
                    return Err("TUN + Zapret supports one WireGuard/AWG peer".into());
                }
                p.node["peers"][0]["address"]=json!(addr);
            },
            "MASQUE H2" | "MASQUE H3" => {
                if domain && p.node["sni"].as_str().is_none_or(str::is_empty) { p.node["sni"]=json!(host); }
                p.node["server"]=json!(addr);
            },
            _ => {
                if domain {
                    if p.node["tls"]["enabled"]==true && p.node["tls"]["server_name"].as_str().is_none_or(str::is_empty) {
                        p.node["tls"]["server_name"]=json!(host);
                    }
                    let transport=p.node["transport"]["type"].as_str().unwrap_or("").to_owned();
                    let authority=if (p.node["tls"]["enabled"]==true && port==443) ||
                        (p.node["tls"]["enabled"]!=true && port==80) {host.to_owned()} else {format!("{host}:{port}")};
                    if transport=="ws" && p.node["transport"]["headers"]["Host"].as_str().is_none_or(str::is_empty) {
                        p.node["transport"]["headers"]["Host"]=json!(authority);
                    }
                    if transport=="xhttp" && p.node["transport"]["host"].as_str().is_none_or(str::is_empty) {
                        p.node["transport"]["host"]=json!(host);
                    }
                    if transport=="http" && p.node["transport"]["host"].is_null() {
                        p.node["transport"]["host"]=json!([host]);
                    }
                }
                p.node["server"]=json!(addr);
            }
        }
        Ok(p)
    }

    fn new(kind: &str, name: &str, node: Value) -> Result<Self, String> {
        let mut p = Self {
            source: None,
            kind: kind.into(),
            name: name.chars().filter(|c| !c.is_control()).take(100).collect(),
            node,
        };
        let (host, _) = p.address()?;
        if p.name.is_empty() {
            p.name = host.into()
        }
        Ok(p)
    }
}
fn dir() -> PathBuf {
    crate::warp_usque::data_root().join("vpn")
}
fn encode_profiles(items: &[Profile]) -> Result<Vec<u8>, String> {
    let raw = serde_json::to_string(items).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    let raw = serde_json::to_string(&crate::platform::settings::dpapi_protect(&raw)?)
        .map_err(|e| e.to_string())?;
    Ok(raw.into_bytes())
}
fn decode_profiles(bytes: &[u8]) -> Result<Vec<Profile>, String> {
    #[cfg(windows)]
    if let Ok(envelope) = serde_json::from_slice::<String>(bytes) {
        let raw = crate::platform::settings::dpapi_unprotect(&envelope)?;
        return serde_json::from_str(&raw).map_err(|_| "Повреждены профили VPN".into());
    }
    serde_json::from_slice(bytes).map_err(|_| "Повреждён profiles.json".into())
}
fn profiles() -> Result<Vec<Profile>, String> {
    let path = dir().join("profiles.json");
    match fs::read(path) {
        Ok(b) => decode_profiles(&b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.to_string()),
    }
}
fn save(items: &[Profile]) -> Result<(), String> {
    fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    let tmp = dir().join("profiles.tmp");
    fs::write(&tmp, encode_profiles(items)?)
        .and_then(|_| fs::rename(tmp, dir().join("profiles.json")))
        .map_err(|e| e.to_string())
}
#[derive(Default)]
pub struct Vpn {
    relay: Mutex<Option<Relay>>,
    pub pending: Mutex<Option<Pause>>,
    api: Mutex<Option<(u16, String)>>,
    editing: tokio::sync::Mutex<()>,
    session: Mutex<Option<(usize, Session)>>,
    error: Mutex<Option<String>>,
    bypass: Mutex<(Vec<String>, Vec<String>)>,
}
impl Vpn {
    pub fn new() -> Self {
        // A killed GUI may have exited between writing and starting usque.
        let _ = fs::remove_file(dir().join("active-masque.json"));
        Self::default()
    }
    pub fn active(&self) -> bool {
        self.session.lock().is_some()
    }
    pub fn tun(&self) -> bool {
        self.session
            .lock()
            .as_ref()
            .is_some_and(|(_, s)| s.pause.is_some())
    }
    pub async fn stop(&self) -> Option<Pause> {
        *self.api.lock() = None;
        let relay = self.relay.lock().take();
        if let Some(mut r) = relay {
            r.close().await;
        }
        let ss = self.session.lock().take();
        if let Some((_, ss)) = ss {
            let pause = ss.stop().await;
            let _ = fs::remove_file(dir().join("active-masque.json"));
            return pause;
        }
        None
    }
    pub async fn monitor(&self, state: &AppState, rev: u32) {
        let died = self.session.lock().as_mut().is_some_and(|(_, s)| s.dead());
        // An unavailable supervisor must not silently release a protected session.
        let protected = self.session.lock().as_ref().is_some_and(|(_, s)| s.protected);
        let stale_coexist = self.session.lock().as_ref().is_some_and(|(_,s)|s.coexisting()) &&
            !crate::engine::tunnel_guard::tun_coexist_ready();
        let conflict = stale_coexist || if protected {
            snapshot(state).await.is_ok_and(|s| s.exit_guard.exit_node_active)
        } else {
            self.tun() && blocked(state).await
        };
        if !died && !conflict {
            let relay = self.relay.lock().take();
            if let Some(mut r) = relay {
                if r.failed().await {
                    *self.error.lock() =
                        Some("Транспорт недоступен. Трафик VPN заблокирован".into());
                    if r.retry && r.last.elapsed() >= Duration::from_secs(5) {
                        r.close().await;
                        if r.open(state).await.is_ok() {
                            *self.error.lock() = None;
                        }
                    }
                }
                *self.relay.lock() = Some(r);
            }
        }
        if died && !conflict && protected {
            let relay = self.relay.lock().take();
            if let Some(mut r) = relay {
                r.close().await;
            }
            *self.error.lock() = Some("TUN завершился. Kill Switch активен до отключения VPN".into());
            return;
        }
        if died || conflict {
            *self.error.lock() = Some(
                if died {
                    "Ядро завершилось"
                } else if stale_coexist {
                    "TUN остановлен: виртуальный интерфейс изменился"
                } else {
                    "TUN остановлен из-за Exit Node или недоступности службы"
                }
                .into(),
            );
            if let Some(p) = self.stop().await {
                if let Err(e) = p.resume(state, rev).await {
                    *self.error.lock() = Some(e)
                }
            }
        }
    }
}
impl ManagedSidecar for Vpn {
    fn name(&self) -> &'static str {
        "vpn"
    }
    fn is_active(&self) -> bool {
        self.active()
    }
}
#[tauri::command]
pub fn vpn_status(state: State<'_, AppState>) -> Result<Value, String> {
    let list: Vec<_> = profiles()?
        .iter()
        .map(
            |p| {
                use sha2::{Digest,Sha256};
                let group = p.source.as_ref().map(Source::summary);
                let address = p.address().ok();
                let key = json!([group.as_ref().and_then(|g|g.get("key")),p.kind,p.name,address]);
                let uid = format!("{:x}",Sha256::digest(key.to_string().as_bytes()));
                json!({"uid":uid,"revision":p.revision(),"kind":p.kind,"name":p.name,"group":group})
            },
        )
        .collect();
    let lock = state.vpn.session.lock();
    let bypass = state.vpn.bypass.lock();
    Ok(
        json!({"domains":bypass.0,"processes":bypass.1,"profiles":list,"active":lock.as_ref().map(|(id,_)|id),"port":lock.as_ref().map(|(_,s)|s.port),"tun":lock.as_ref().is_some_and(|(_,s)|s.pause.is_some()),"protected":lock.as_ref().is_some_and(|(_,s)|s.protected),"coexist_zapret":lock.as_ref().is_some_and(|(_,s)|s.coexisting()),"error":state.vpn.error.lock().clone()}),
    )
}
#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Download {
    #[serde(default)]
    group: Option<String>,
    #[serde(default)]
    auto: Option<bool>,
    agent: Option<String>,
    timeout: Option<u64>,
    proxy: Option<bool>,
}
async fn subscription(
    mut text: String,
    allow_http: bool,
    opts: Download,
    port: Option<u16>,
) -> Result<Vec<Profile>, String> {
    const MAX: usize = 2 * 1024 * 1024;
    let mut origin = None;
    let http = text.trim().starts_with("http://");
    if http && !allow_http {
        return Err("Подтвердите загрузку подписки по HTTP".into());
    }
    if http || text.trim().starts_with("https://") {
        let mut builder = reqwest::Client::builder().no_proxy();
        if opts.proxy.unwrap_or(false) {
            let port = port.ok_or("Подключите VPN для загрузки через прокси")?;
            builder = builder.proxy(
                reqwest::Proxy::all(format!("socks5h://127.0.0.1:{port}")).map_err(|_| "Proxy")?,
            );
        }
        let client = builder
            .user_agent(
                opts.agent
                    .clone()
                    .filter(|v| !v.trim().is_empty())
                    .unwrap_or_else(|| "zapret2-gui/1.7.5".into()),
            )
            .timeout(Duration::from_secs(
                opts.timeout.unwrap_or(15).clamp(1, 120),
            ))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| "HTTP")?;
        let mut r = client
            .get(text.trim())
            .send()
            .await
            .map_err(|_| "Ошибка загрузки подписки")?;
        if !r.status().is_success() {
            return Err(format!("HTTP {}", r.status()));
        }
        origin = Some(Source::new(text.trim(), opts, r.headers()));
        let mut bytes = vec![];
        while let Some(b) = r.chunk().await.map_err(|_| "Ошибка загрузки")? {
            if bytes.len() + b.len() > MAX {
                return Err("Лимит 2 МБ".into());
            }
            bytes.extend_from_slice(&b)
        }
        text = String::from_utf8(bytes).map_err(|_| "UTF-8")?;
    }
    if text.len() > MAX {
        return Err("Лимит 2 МБ".into());
    }
    let mut entries = import::parse(&text)?;
    if entries.is_empty() {
        return Err("Подписка пуста".into());
    }
    for p in &mut entries {
        p.source = origin.clone();
    }
    Ok(entries)
}
#[tauri::command]
pub fn vpn_telegram(id: usize) -> Result<(), String> {
    let list = profiles()?;
    let p = list
        .get(id)
        .filter(|p| p.kind == "MTProto")
        .ok_or("Нет профиля MTProto")?;
    let (host, port) = p.address()?;
    let mut link = url::Url::parse("tg://proxy").unwrap();
    link.query_pairs_mut()
        .append_pair("server", host)
        .append_pair("port", &port.to_string())
        .append_pair("secret", p.node["secret"].as_str().ok_or("MTProto")?);
    tauri_plugin_opener::open_url(link.as_str(), None::<&str>)
        .map_err(|_| "Не удалось открыть Telegram".into())
}
#[tauri::command]
pub async fn vpn_import(
    state: State<'_, AppState>,
    text: String,
    allow_http: Option<bool>,
    download: Option<Download>,
) -> Result<usize, String> {
    let _edit = state.vpn.editing.lock().await;
    let port = state.vpn.session.lock().as_ref().map(|(_, s)| s.port);
    let incoming = subscription(
        text,
        allow_http.unwrap_or(false),
        download.unwrap_or_default(),
        port,
    )
    .await?;
    let _g = state.start_gate.write().await;
    ensure_not_exiting(&state)?;
    let mut list = profiles()?;
    merge(&mut list, incoming, state.vpn.active())
}
#[tauri::command]
pub async fn vpn_remove(state: State<'_, AppState>, id: usize) -> Result<(), String> {
    let _edit = state.vpn.editing.lock().await;
    let _g = state.start_gate.write().await;
    if state.vpn.active() {
        return Err("Сначала отключите VPN".into());
    }
    let mut list = profiles()?;
    if id >= list.len() {
        return Err("Нет профиля".into());
    }
    list.remove(id);
    save(&list)
}
mod checks;
pub(crate) mod network;
pub use checks::*;
#[tauri::command]
pub async fn vpn_stop(state: State<'_, AppState>) -> Result<(), String> {
    let rev = state.start_gate.write().await;
    ensure_not_exiting(&state)?;
    *state.vpn.error.lock() = None;
    if let Some(p) = state.vpn.stop().await {
        p.resume(&state, *rev).await?
    }
    Ok(())
}
#[tauri::command]
pub async fn vpn_connect(
    state: State<'_, AppState>,
    id: usize,
    expected_revision: Option<String>,
    tun: bool,
    domains: Vec<String>,
    processes: Vec<String>,
    apps: Option<AppRules>,
    network: Option<network::Network>,
) -> Result<(), String> {
    let mut rev = state.start_gate.write().await;
    ensure_not_exiting(&state)?;
    if tun && crate::smart_route::active().await {
        return Err("Stop browser reserve before starting TUN".into());
    }
    if state.vpn.active() {
        return Err("Сначала отключите VPN".into());
    }
    if (state.warp_usque.tun() && !tun)
        || (tun && state.warp_usque.is_running() && !state.warp_usque.tun())
    {
        return Err("Сначала отключите WARP".into());
    }
    if tun && blocked(&state).await {
        return Err("Exit Node активен или недоступен статус службы".into());
    }
    let list = profiles()?;
    let saved = list.get(id).ok_or("Нет профиля")?;
    saved.verify_revision(expected_revision.as_deref())?;
    let coexist=network.as_ref().is_some_and(|n|n.coexist_zapret);
    if coexist && state.warp_usque.is_running() {
        return Err("Сначала отключите WARP: одновременно только один TUN".into());
    }
    if let Some(net)=&network { net.validate(tun)?; }
    let runtime=if coexist { Some(saved.pinned_for_coexist().await?) } else { None };
    let p=runtime.as_ref().map(|(p,_)|p).unwrap_or(saved);
    if p.kind == "MTProto" {
        return Err("MTProto открывается в Telegram".into());
    }
    let mut ss = Session::new()?;
    let external = network.as_ref().is_some_and(network::Network::external);
    if let Some(net) = &network {
        net.validate(tun)?;
        if net.protect && (!domains.is_empty() || !processes.is_empty()
            || apps.as_ref().is_some_and(|a| a.mode != "system")) {
            return Err("Kill Switch несовместим с прямыми маршрутами приложений и доменов".into());
        }
    }
    let endpoint = if external {
        if !domains.is_empty()
            || !processes.is_empty()
            || apps
                .as_ref()
                .is_some_and(|a| !a.blocked.is_empty() || a.mode != "system")
        {
            return Err("Для правил приложений и доменов выберите sing-box".into());
        }
        Some(
            p.address()?
                .0
                .parse::<std::net::Ipv4Addr>()
                .map_err(|_| "Для этого TUN нужен IPv4 сервера. Для домена выберите sing-box")?,
        )
    } else {
        None
    };
    let port = available(network.as_ref().map_or(2080, |n| n.port))?;
    let tmp = dir().join("active-masque.json");
    let mut relay = None;
    let mut api_handle = None;
    let result = async {
        let (node, bypass) = if network.as_ref().is_some_and(|n| n.protect || n.reconnect) {
            let ip = if tun {
                Some(
                    p.address()?
                        .0
                        .parse()
                        .map_err(|_| "Для защиты и переподключения TUN нужен IPv4 сервера")?,
                )
            } else {
                None
            };
            let mut r = Relay::new(p.clone(), network.as_ref().unwrap().reconnect)?;
            r.open(&state).await?;
            let local = r.port;
            relay = Some(r);
            (socks(local), ip)
        } else {
            let (node, bypass) = if xray::supported(&p.kind, &p.node)
                && (!tun
                    || p.kind != "VMESS"
                    || p.address()?.0.parse::<std::net::Ipv4Addr>().is_ok())
            {
                let ip = p.address()?.0.parse().ok();
                if tun && ip.is_none() {
                    return Err("Для MASQUE TUN нужен IPv4 адрес сервера".into());
                }
                let local = available(0)?;
                if tun {
                    ss.prepare_tun(&state, &mut rev).await?
                }
                xray::start(&mut ss, &p.node, local).await?;
                (socks(local), ip)
            } else if p.kind == "MASQUE" {
                let ip = p.address()?.0.parse().map_err(|_| "endpoint_v4")?;
                let local = available(0)?;
                fs::write(&tmp, serde_json::to_vec(&p.node).unwrap()).map_err(|e| e.to_string())?;
                if tun {
                    if core().is_none() {
                        return Err("Нет sing-box-lx".into());
                    }
                    ss.prepare_tun(&state, &mut rev).await?;
                }
                ss.usque(&tmp, local, false).await?;
                // usque has consumed the config once the SOCKS listener is up.
                fs::remove_file(&tmp).map_err(|e| e.to_string())?;
                (socks(local), Some(ip))
            } else {
                (p.node.clone(), None)
            };
            (node, bypass)
        };
        let bypass=runtime.as_ref().map(|(_,ip)|*ip).or(bypass);
        let mut cfg = config(
            node,
            tun && !external,
            port,
            bypass,
            domains.clone(),
            processes.clone(),
        );
        if let Some(net) = &network {
            net.configure(&mut cfg);
        }
        if let Some(apps) = apps {
            apps.apply(&mut cfg)?;
        }
        cfg["route"]["find_process"] = json!(true);
        api_handle = Some(manager::api(&mut cfg)?);
        ss.sing(&state, &mut rev, cfg, tun, port).await?;
        if coexist {
            ss.enable_tun_coexist(&state,*rev,bypass.ok_or("TUN + Zapret requires pinned IPv4")?).await?;
            // Verify the live local VPN proxy after the bypass has resumed.
            let proxy=reqwest::Proxy::all(format!("socks5h://127.0.0.1:{port}")).map_err(|_|"VPN proxy")?;
            let client=reqwest::Client::builder().no_proxy().proxy(proxy)
                .redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(8))
                .build().map_err(|_|"VPN check setup")?;
            let mut ok=false;
            for _ in 0..2 {
                if client.get("https://www.gstatic.com/generate_204").send().await
                    .is_ok_and(|r|r.status()==reqwest::StatusCode::NO_CONTENT) { ok=true;break; }
            }
            if !ok || ss.dead() || blocked(&state).await {
                return Err("VPN не подтверждён после запуска zapret; совместимый TUN отменён".into());
            }
        }
        if !external && network.as_ref().is_some_and(|n| n.protect) {
            ss.guard(Some(bypass.ok_or("Нет IPv4 сервера")?), "sing")?;
        }
        if let (Some(net), Some(ip)) = (&network, endpoint) {
            net.start(&mut ss, ip).await?;
            if blocked(&state).await {
                return Err("TUN остановлен из-за Exit Node".into());
            }
        }
        Ok::<(), String>(())
    }
    .await;
    if let Err(e) = result {
        if let Some(mut r) = relay {
            r.close().await;
        }
        let pause = ss.stop().await;
        let _ = fs::remove_file(tmp);
        if let Some(p) = pause {
            p.resume(&state, *rev).await?
        }
        return Err(e);
    }
    *state.vpn.error.lock() = None;
    *state.vpn.bypass.lock() = (domains, processes);
    *state.vpn.api.lock() = api_handle;
    *state.vpn.relay.lock() = relay;
    *state.vpn.session.lock() = Some((id, ss));
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};
    fn samples() -> Vec<String> {
        let key = STANDARD.encode([1u8; 32]);
        let peer = STANDARD.encode([2u8; 32]);
        let vm=STANDARD.encode(r#"{"add":"192.0.2.1","port":"443","id":"11111111-2222-4333-8444-555555555555","net":"ws","tls":"tls"}"#);
        vec![format!("vless://11111111-2222-4333-8444-555555555555@192.0.2.1:443?security=reality&sni=example.org&pbk={}&sid=01&type=xhttp&path=%2Fa&mode=auto#test",peer.trim_end_matches('=')),
 format!("vmess://{vm}"),"trojan://demo@192.0.2.1:443".into(),"hy2://demo@192.0.2.1:443".into(),
 format!("ss://{}@192.0.2.1:443",STANDARD.encode("aes-128-gcm:demo")),
 format!("wireguard://{}@192.0.2.1:443?address=10.1.1.2%2F32&publickey={peer}",key),
 format!("[Interface]\nPrivateKey={key}\nAddress=10.1.1.2/32\nJc=4\nJmin=10\nJmax=20\nS1=30\nH1=1000-1100\n[Peer]\nPublicKey={peer}\nEndpoint=192.0.2.1:443\nPersistentKeepalive=25")]
    }
    #[test]
    fn storage_roundtrip() {
        let items = import::parse("trojan://fakePassword@192.0.2.1:443").unwrap();
        let data = encode_profiles(&items).unwrap();
        #[cfg(windows)]
        assert!(!String::from_utf8_lossy(&data).contains("fakePassword"));
        assert_eq!(decode_profiles(&data).unwrap()[0].node, items[0].node);
    }
    #[test]
    fn uri_roundtrips_special_characters() {
        let legacy = format!(
            "ss://{}#tag",
            STANDARD.encode("aes-128-gcm:demo/#@?@192.0.2.1:443")
        );
        assert_eq!(
            import::parse(&legacy).unwrap()[0].node["password"],
            "demo/#@?"
        );
        let vm = format!("{}#new%20tag", samples()[1]);
        assert_eq!(import::parse(&vm).unwrap()[0].name, "new tag");
        let p = import::parse("hy2://demo:pass@192.0.2.1:443").unwrap();
        assert_eq!(p[0].node["password"], "demo:pass");
        let wg =
            import::parse("wireguard://demo@192.0.2.1:443?address=10.1.1.2/32&publickey=a+b%2Bc")
                .unwrap();
        assert_eq!(wg[0].node["peers"][0]["public_key"], "a+b+c");
    }
    #[test]
    fn coexistence_pins_runtime_endpoint_without_changing_tls_or_saved_profile() {
        let p=import::parse("vless://11111111-2222-4333-8444-555555555555@example.org:443?security=tls&type=ws&path=%2Fa#QA").unwrap().remove(0);
        let q=p.pin_runtime("example.org",443,"192.0.2.1".parse().unwrap()).unwrap();
        assert_eq!(p.address().unwrap().0,"example.org");
        assert_eq!(q.address().unwrap().0,"192.0.2.1");
        assert_eq!(q.node["tls"]["server_name"],"example.org");
        assert_eq!(q.node["transport"]["path"],"/a");
        assert!(p.pin_runtime("example.org",443,"127.0.0.1".parse().unwrap()).is_err());
    }
    #[test]
    fn imports() {
        let all = samples();
        let links = serde_json::to_string(&all[..6]).unwrap();
        let p = import::parse(&STANDARD.encode(links)).unwrap();
        let xray = json!({"remarks":"Sample","outbounds":[{"protocol":"vless","settings":{"vnext":[{"address":"192.0.2.1","port":443,"users":[{"id":"11111111-2222-4333-8444-555555555555"}]}]},"streamSettings":{"network":"tcp"}}]});
        assert_eq!(import::parse(&xray.to_string()).unwrap()[0].name, "Sample");
        assert_eq!(p.len(), 6);
        assert_eq!(p[0].node["transport"]["path"], "/a");
        assert_eq!(import::parse(&all[6]).unwrap()[0].node["jc"], 4);
        assert!(import::parse("vless://secret@bad").is_err());
        assert!(import::parse(r#"{"private_key":"test","endpoint_v4":"192.0.2.1"}"#).is_ok());
        assert!(import::parse(r#"{"outbounds":[{"type":"direct"}]}"#).is_err());
    }
    #[test]
    #[ignore = "requires local sing-box-lx"]
    fn core_check() {
        use std::io::Write;
        for (i, s) in samples().iter().enumerate() {
            let p = import::parse(s).unwrap().remove(0);
            for tun in [false, true] {
                let cfg = config(
                    p.node.clone(),
                    tun,
                    2080,
                    None,
                    vec!["example.com".into()],
                    vec!["app.exe".into()],
                );
                if i == 0 && tun {
                    check(
                        &config(
                            socks(1080),
                            true,
                            2081,
                            Some("192.0.2.1".parse().unwrap()),
                            vec![],
                            vec![],
                        ),
                        "MASQUE",
                    )
                }
                check(&cfg, &p.kind);
                let mut routed = cfg;
                AppRules {
                    mode: "only".into(),
                    selected: vec![r"C:\Apps\One.exe".into()],
                    blocked: vec![r"C:\Apps\Two.exe".into()],
                }
                .apply(&mut routed)
                .unwrap();
                check(&routed, &p.kind);
            }
        }
        fn check(cfg: &Value, name: &str) {
            use std::process::{Command, Stdio};
            let mut c = Command::new(core().expect("core"))
                .args(["check", "-c", "stdin"])
                .stdin(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            c.stdin
                .take()
                .unwrap()
                .write_all(cfg.to_string().as_bytes())
                .unwrap();
            let out = c.wait_with_output().unwrap();
            assert!(
                out.status.success(),
                "{name}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

#[cfg(test)]
mod link_tests {
    use super::*;
    #[tokio::test]
    async fn http_needs_confirmation() {
        assert!(subscription(
            "http://example.invalid/".into(),
            false,
            Download::default(),
            None
        )
        .await
        .err()
        .unwrap()
        .contains("HTTP"));
    }

    #[tokio::test]
    #[ignore = "requires an explicitly supplied test subscription and locally installed cores"]
    async fn local_subscription() {
        use std::process::Stdio;
        use tokio::io::AsyncWriteExt;
        let Some(path) = std::env::var_os("ZAPRET_SUBSCRIPTION_TEST_FILE") else {
            return;
        };
        let data = subscription(
            fs::read_to_string(path).unwrap(),
            true,
            Download::default(),
            None,
        )
        .await
        .unwrap();
        eprintln!("Imported {} entries", data.len());
        let data = decode_profiles(&encode_profiles(&data).unwrap()).unwrap();
        for p in data {
            if p.kind == "MTProto" {
                eprintln!("MTProto: Telegram link parsed");
                continue;
            }
            let mut session = Session::new().unwrap();
            let node = if xray::supported(&p.kind, &p.node) {
                let local = available(0).unwrap();
                xray::start(&mut session, &p.node, local).await.unwrap();
                socks(local)
            } else {
                p.node
            };
            let port = available(0).unwrap();
            for tun in [true, false] {
                let cfg = config(node.clone(), tun, port, None, vec![], vec![]);
                let mut cmd = command(&core().unwrap());
                cmd.args([if tun { "check" } else { "run" }, "-c", "stdin"])
                    .stdin(Stdio::piped());
                let mut proc = launch(&mut cmd, &session.job).unwrap();
                proc.stdin
                    .take()
                    .unwrap()
                    .write_all(cfg.to_string().as_bytes())
                    .await
                    .unwrap();
                if tun {
                    assert!(proc.wait().await.unwrap().success(), "{} check", p.kind);
                    continue;
                }
                wait_ready(&mut proc, port).await.unwrap();
                session.children.push(proc);
            }
            let proxy = reqwest::Proxy::all(format!("socks5h://127.0.0.1:{port}")).unwrap();
            let client = reqwest::Client::builder()
                .no_proxy()
                .proxy(proxy)
                .timeout(Duration::from_secs(8))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap();
            let t = Instant::now();
            let response = client
                .get("https://www.gstatic.com/generate_204")
                .send()
                .await;
            let status = match response {
                Ok(r) => r.status().as_u16().to_string(),
                Err(e) if e.is_timeout() => "timeout".into(),
                Err(_) => "unavailable".into(),
            };
            eprintln!(
                "{}: core OK, HTTPS {} ({} ms)",
                p.kind,
                status,
                t.elapsed().as_millis()
            );
            session.stop().await;
        }
    }
}
#[cfg(test)]
mod vm173;

// Independent browser reserve sidecars. Do not call vpn_connect, prepare_tun,
// set a system proxy or stop the user's regular session.
pub(crate) fn smart_profile_name(id: usize, revision: &str) -> Result<String, String> {
    let list = profiles()?;
    let p = list.get(id).ok_or("VPN profile not found")?;
    p.verify_revision(Some(revision))?;
    if p.kind == "MTProto" { return Err("MTProto is not a browser VPN".into()); }
    Ok(p.name.clone())
}
pub(crate) async fn smart_proxy_session(
    state: &AppState, id: usize, revision: &str,
) -> Result<Session, String> {
    let list = profiles()?;
    let p = list.get(id).ok_or("VPN profile not found")?;
    p.verify_revision(Some(revision))?;
    if p.kind == "MTProto" { return Err("MTProto is not a browser VPN".into()); }
    let mut session = Session::new()?;
    let port = available(0)?;
    if xray::supported(&p.kind, &p.node) {
        xray::start(&mut session, &p.node, port).await?;
    } else if p.kind == "MASQUE" {
        let file = tempfile::Builder::new().suffix(".json").tempfile_in(dir()).map_err(|e| e.to_string())?;
        serde_json::to_writer(file.as_file(), &p.node).map_err(|e| e.to_string())?;
        session.usque(file.path(), port, false).await?;
    } else {
        let mut rev = 0;
        let mut node=p.node.clone();
        // Force WireGuard/AWG to its userspace endpoint for browser SOCKS.
        if node["type"] == "wireguard" { node["system"] = json!(false); }
        session.sing(state, &mut rev, config(node, false, port, None, vec![], vec![]), false, port).await?;
    }
    Ok(session)
}
