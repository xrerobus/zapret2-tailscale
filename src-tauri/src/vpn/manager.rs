use super::*;
use std::collections::BTreeMap;
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Source {
    url: String,
    opts: Download,
    updated: u64,
    remaining: Option<u64>,
    expires: Option<u64>,
}
impl Source {
    pub(super) fn new(url: &str, opts: Download, headers: &reqwest::header::HeaderMap) -> Self {
        let fields: BTreeMap<_, _> = headers
            .get("subscription-userinfo")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .split(';')
            .filter_map(|s| s.trim().split_once('='))
            .filter_map(|(k, v)| Some((k.trim(), v.trim().parse::<u64>().ok()?)))
            .collect();
        let quota = fields.get("total").filter(|&&v| v > 0).map(|total| {
            total
                .saturating_sub(*fields.get("upload").unwrap_or(&0))
                .saturating_sub(*fields.get("download").unwrap_or(&0))
        });
        Self {
            url: url.into(),
            opts,
            updated: now(),
            remaining: quota,
            expires: fields.get("expire").copied().filter(|v| *v > 0),
        }
    }
    pub(super) fn summary(&self) -> Value {
        use sha2::{Digest, Sha256};
        let name = self
            .opts
            .group
            .clone()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| {
                reqwest::Url::parse(&self.url)
                    .ok()
                    .and_then(|u| u.host_str().map(String::from))
                    .unwrap_or_default()
            });
        json!({"key":format!("{:x}",Sha256::digest(self.url.as_bytes())),"name":name,"auto":self.opts.auto.unwrap_or(false),"proxy":self.opts.proxy.unwrap_or(false),"updated":self.updated,"remaining":self.remaining,"expires":self.expires})
    }
}
fn replace_group(
    list: &mut Vec<Profile>,
    incoming: Vec<Profile>,
    active: bool,
) -> Result<usize, String> {
    let source = incoming.first().ok_or("Пустая подписка")?.source.clone();
    if let Some(src) = &source {
        if list
            .iter()
            .any(|p| p.source.as_ref().is_some_and(|s| s.url == src.url))
        {
            if active {
                return Err("Отключите VPN перед заменой группы".into());
            }
            list.retain(|p| !p.source.as_ref().is_some_and(|s| s.url == src.url));
        }
    }
    let before = list.len();
    for p in incoming {
        if !list.iter().any(|old| {
            old.node == p.node
                && old.source.as_ref().map(|s| &s.url) == p.source.as_ref().map(|s| &s.url)
        }) {
            list.push(p)
        }
    }
    Ok(list.len() - before)
}
pub(super) fn merge(
    list: &mut Vec<Profile>,
    incoming: Vec<Profile>,
    active: bool,
) -> Result<usize, String> {
    let n = replace_group(list, incoming, active)?;
    save(list)?;
    Ok(n)
}
async fn renew(s: &AppState, src: Source) -> Result<(), String> {
    let port = s.vpn.session.lock().as_ref().map(|(_, x)| x.port);
    let through_proxy = src.opts.proxy == Some(true);
    let incoming = subscription(src.url, true, src.opts, port).await?;
    let _gate = s.start_gate.write().await;
    ensure_not_exiting(s)?;
    if through_proxy && port.is_some() && s.vpn.active() {
        if s.vpn.session.lock().as_ref().map(|(_, x)| x.port) != port {
            return Err("Подключение изменилось".into());
        }
        if let Some(p) = s.vpn.stop().await {
            p.resume(s, *_gate).await?;
        }
    }
    merge(&mut profiles()?, incoming, s.vpn.active())?;
    Ok(())
}
pub(crate) async fn refresh_due(s: &AppState) {
    if s.vpn.active() {
        return;
    }
    let Ok(_lock) = s.vpn.editing.try_lock() else {
        return;
    };
    let mut seen = std::collections::HashSet::new();
    for src in profiles()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.source)
    {
        if src.opts.auto == Some(true)
            && src.opts.proxy != Some(true)
            && now().saturating_sub(src.updated) >= 86400
            && seen.insert(src.url.clone())
        {
            if let Err(e) = renew(s, src).await {
                *s.vpn.error.lock() = Some(e)
            }
        }
    }
}
#[tauri::command]
pub async fn vpn_manage(
    state: State<'_, AppState>,
    action: String,
    key: Option<String>,
) -> Result<(), String> {
    let _edit = state.vpn.editing.lock().await;
    let mut list = if action == "clear" || action == "warp" {
        vec![]
    } else {
        profiles()?
    };
    let matches = |p: &Profile| {
        p.source
            .as_ref()
            .is_some_and(|s| s.summary()["key"].as_str() == key.as_deref())
    };
    if action == "refresh" {
        let src = list
            .iter()
            .find(|p| matches(p))
            .and_then(|p| p.source.clone())
            .ok_or("Нет подписки")?;
        return renew(&state, src).await;
    }
    let _g = state.start_gate.write().await;
    if action == "warp" {
        return state.warp_usque.reset();
    }
    if state.vpn.active() {
        return Err("Отключите VPN".into());
    }
    match action.as_str() {
        "clear" => {
            for name in ["profiles.json", "profiles.tmp", "active-masque.json"] {
                let path = dir().join(name);
                if path.exists() {
                    fs::remove_file(path).map_err(|e| e.to_string())?;
                }
            }
            *state.vpn.error.lock() = None;
            *state.vpn.bypass.lock() = Default::default();
            Ok(())
        }
        "remove" => {
            list.retain(|p| !matches(p));
            save(&list)
        }
        "auto" => {
            for p in list.iter_mut().filter(|p| matches(p)) {
                let s = p.source.as_mut().unwrap();
                if s.opts.proxy == Some(true) {
                    return Err("Для автообновления нужен прямой доступ".into());
                }
                s.opts.auto = Some(!s.opts.auto.unwrap_or(false));
            }
            save(&list)
        }
        _ => Err("Unknown action".into()),
    }
}
#[tauri::command]
pub async fn vpn_diagnostics(state: State<'_, AppState>, restore: bool) -> Result<String, String> {
    if restore {
        if state.warp_usque.is_running() {
            return Err("Отключите WARP".into());
        }
        super::vpn_stop(state.clone()).await?;
        checks::powershell("Clear-DnsClientCache -ErrorAction Stop", "").await?;
    }
    checks::powershell(r#"[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$routes=Get-NetRoute -PolicyStore ActiveStore | Where-Object {$_.DestinationPrefix -match '/[01]$' -or $_.InterfaceAlias -like 'Zapret2*'}
$routes | Sort-Object RouteMetric | Select-Object -First 14 | ForEach-Object {"$($_.DestinationPrefix)  $($_.InterfaceAlias)  $($_.NextHop)"}
Get-DnsClientServerAddress | Where-Object {$_.ServerAddresses.Count -and $_.InterfaceIndex -in $routes.InterfaceIndex} | ForEach-Object {"DNS $($_.InterfaceAlias)  $($_.ServerAddresses -join ', ')"}
foreach($type in 'A','AAAA'){try{Resolve-DnsName example.com -Type $type -DnsOnly -QuickTimeout -ErrorAction Stop | Where-Object IPAddress | ForEach-Object {"$type $($_.IPAddress)"}}catch{"$type unavailable"}}"#,"").await
}
pub(super) fn api(cfg: &mut Value) -> Result<(u16, String), String> {
    let port = available(0)?;
    let secret = format!("{:032x}", rand::random::<u128>());
    cfg["experimental"] =
        json!({"clash_api":{"external_controller":format!("127.0.0.1:{port}"),"secret":secret}});
    Ok((port, secret))
}
async fn traffic_snapshot(state: &AppState) -> Result<Option<(u16, Value)>, String> {
    let conn = state.vpn.api.lock().clone();
    if let Some((port, secret)) = conn {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(2))
            .build()
            .map_err(|_| "HTTP")?;
        let data = client
            .get(format!("http://127.0.0.1:{port}/connections"))
            .bearer_auth(secret)
            .send()
            .await
            .map_err(|_| "API")?
            .bytes()
            .await
            .map_err(|_| "API")?;
        let body: Value = serde_json::from_slice(&data).map_err(|_| "API")?;
        if state.vpn.api.lock().as_ref().map(|api| api.0) == Some(port) {
            return Ok(Some((port, body)));
        }
    }
    Ok(None)
}

#[tauri::command]
pub async fn vpn_totals(state: State<'_, AppState>) -> Result<Option<(u16,u64,u64)>, String> {
    Ok(traffic_snapshot(&state).await?.and_then(|(port, body)| {
        Some((port, body["downloadTotal"].as_u64()?, body["uploadTotal"].as_u64()?))
    }))
}

#[tauri::command]
pub async fn vpn_traffic(state: State<'_, AppState>) -> Result<BTreeMap<String, [u64; 2]>, String> {
    let mut out = BTreeMap::new();
    if let Some((_,body)) = traffic_snapshot(&state).await? {
        for c in body["connections"].as_array().into_iter().flatten() {
            let name = ["processPath", "process"]
                .iter()
                .filter_map(|k| c["metadata"][*k].as_str())
                .find(|s| !s.is_empty())
                .unwrap_or("—");
            let row = out.entry(name.to_owned()).or_insert([0u64; 2]);
            row[0] += c["download"].as_u64().unwrap_or_default();
            row[1] += c["upload"].as_u64().unwrap_or_default();
        }
    }
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refresh_keeps_unrelated_and_rejects_empty() {
        let mut h = reqwest::header::HeaderMap::new();
        h.insert(
            "subscription-userinfo",
            "total=100; download=32; upload=8; expire=456"
                .parse()
                .unwrap(),
        );
        let source = Source::new("https://example.invalid/sub", Download::default(), &h);
        assert_eq!(source.remaining, Some(60));
        let p = Profile::new(
            "VLESS",
            "manual",
            json!({"server":"example.invalid","server_port":80}),
        )
        .unwrap();
        let mut group = p.clone();
        group.source = Some(source);
        let mut list = vec![p, group.clone()];
        assert!(replace_group(&mut list, vec![], false).is_err());
        group.node["server_port"] = json!(443);
        replace_group(&mut list, vec![group], false).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].node["server_port"], 80);
        assert_eq!(list[1].node["server_port"], 443);
    }
}

pub(super) struct Relay {
    p: Profile,
    pub port: u16,
    pub retry: bool,
    pub last: Instant,
    worker: Option<Session>,
    health: Option<tokio::task::JoinHandle<bool>>,
    checked: Instant,
    failures: u8,
}
impl Relay {
    pub fn new(p: Profile, retry: bool) -> Result<Self, String> {
        Ok(Self {
            p,
            retry,
            last: Instant::now(),
            port: available(0)?,
            worker: None,
            health: None,
            checked: Instant::now(),
            failures: 0,
        })
    }
    pub async fn failed(&mut self) -> bool {
        if self.worker.as_mut().is_none_or(Session::dead) {
            return true;
        }
        if self.retry {
            if self.health.as_ref().is_some_and(|h| h.is_finished()) {
                let ok = self.health.take().unwrap().await.unwrap_or(false);
                self.failures = if ok {
                    0
                } else {
                    self.failures.saturating_add(1)
                };
            }
            if self.health.is_none() && self.checked.elapsed() >= Duration::from_secs(30) {
                self.checked = Instant::now();
                let port = self.port;
                self.health = Some(tokio::spawn(async move {
                    let Ok(proxy) = reqwest::Proxy::all(format!("socks5h://127.0.0.1:{port}"))
                    else {
                        return false;
                    };
                    let Ok(c) = reqwest::Client::builder()
                        .no_proxy()
                        .proxy(proxy)
                        .timeout(Duration::from_secs(7))
                        .redirect(reqwest::redirect::Policy::none())
                        .build()
                    else {
                        return false;
                    };
                    c.get("https://www.gstatic.com/generate_204")
                        .send()
                        .await
                        .is_ok_and(|r| r.status().as_u16() == 204)
                }));
            }
        }
        self.failures >= 2
    }
    pub async fn close(&mut self) {
        if let Some(h) = self.health.take() {
            h.abort();
        }
        self.failures = 0;
        self.checked = Instant::now();
        if let Some(s) = self.worker.take() {
            s.stop().await;
        }
    }
    pub async fn open(&mut self, state: &AppState) -> Result<(), String> {
        self.last = Instant::now();
        available(self.port)?;
        let mut s = Session::new()?;
        let p = &self.p;
        if xray::supported(&p.kind, &p.node) {
            xray::start(&mut s, &p.node, self.port).await?;
        } else if p.kind == "MASQUE" {
            let file = tempfile::Builder::new()
                .suffix(".json")
                .tempfile_in(dir())
                .map_err(|e| e.to_string())?;
            serde_json::to_writer(file.as_file(), &p.node).map_err(|e| e.to_string())?;
            s.usque(file.path(), self.port, false).await?;
        } else {
            let mut rev = 0;
            s.sing(
                state,
                &mut rev,
                config(p.node.clone(), false, self.port, None, vec![], vec![]),
                false,
                self.port,
            )
            .await?;
        }
        self.worker = Some(s);
        Ok(())
    }
}
