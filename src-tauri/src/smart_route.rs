//! Opt-in browser-only HTTPS CONNECT reserve. No TUN, OS proxy, WinDivert
//! changes, TLS interception or inspection of browsing outside the allowlist.
use crate::{commands::{ensure_not_exiting, AppState}, tunnels::Session, warp_usque::SmartWarpAccount};
use serde::Serialize;
use std::{collections::HashMap, net::{IpAddr, SocketAddr}, sync::Arc, time::{Duration, Instant}};
use tauri::{AppHandle, Manager, State};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}, sync::{Mutex, Semaphore, watch}, task::{JoinHandle, JoinSet}, time::timeout};

const PORT: u16 = 18687;
const TTL: Duration = Duration::from_secs(180);
const COOLDOWN: Duration = Duration::from_secs(30);
const FAILED_TTL: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
enum Route { Direct, Warp, Vpn }

#[derive(Clone, Serialize)]
pub struct SmartDecision { host: String, route: Option<Route> }
#[derive(Clone, Serialize)]
pub struct SmartStatus {
    running: bool,
    pac_url: Option<String>,
    domains: Vec<String>,
    vpn_name: Option<String>,
    routes: Vec<SmartDecision>,
}
impl SmartStatus {
    fn stopped() -> Self {
        Self { running: false, pac_url: None, domains: vec![], vpn_name: None, routes: vec![] }
    }
}

fn domain(input: &str) -> Option<String> {
    let host = input.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.len() > 253 || !host.contains('.') || host.parse::<IpAddr>().is_ok()
        || host.split('.').any(|label| label.is_empty() || label.len() > 63
            || !label.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            || !label.as_bytes().last().is_some_and(u8::is_ascii_alphanumeric)
            || !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        || ["local", "localhost", "internal", "lan", "home.arpa", "invalid", "test"].iter()
            .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")))
    { return None; }
    Some(host)
}
fn normalize_domains(inputs: Vec<String>) -> Result<Vec<String>, String> {
    if inputs.is_empty() || inputs.len() > 32 { return Err("Enter 1–32 public domains".into()); }
    let mut out = vec![];
    for item in inputs {
        let d = domain(&item).ok_or("Use a public hostname, without URL, IP or path")?;
        if !out.contains(&d) { out.push(d); }
    }
    Ok(out)
}
fn selected(host: &str, domains: &[String]) -> bool {
    domains.iter().any(|d| host == d || host.strip_suffix(d.as_str()).is_some_and(|p| p.ends_with('.')))
}
fn pac(domains: &[String]) -> String {
    let d = serde_json::to_string(domains).expect("domains serialize");
    format!("function FindProxyForURL(url,host){{host=host.toLowerCase();if(host.slice(-1)==='.')host=host.slice(0,-1);if(url.substring(0,6)!=='https:')return 'DIRECT';var d={d};for(var i=0;i<d.length;i++){{if(host===d[i]||host.slice(-(d[i].length+1))==='.'+d[i])return 'PROXY 127.0.0.1:{PORT}; DIRECT';}}return 'DIRECT';}}\n")
}
fn connect_host(header: &str, domains: &[String]) -> Option<String> {
    let line = header.lines().next()?;
    let mut p = line.split_whitespace();
    if p.next()? != "CONNECT" { return None; }
    let (h, port) = p.next()?.rsplit_once(':')?;
    if port != "443" || !matches!(p.next()?, "HTTP/1.1" | "HTTP/1.0") || p.next().is_some() { return None; }
    let h = domain(h)?;
    selected(&h, domains).then_some(h)
}
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a,b,_,_] = v.octets();
            a != 0 && a < 224 && !(a == 100 && (64..=127).contains(&b)) && !(a == 198 && (18..=19).contains(&b))
                && !v.is_private() && !v.is_loopback() && !v.is_link_local()
                && !v.is_broadcast() && !v.is_documentation()
        }
        IpAddr::V6(v) => {
            let s = v.segments();
            // The globally routed unicast range; exclude documentation and IPv4 mapped.
            (s[0] & 0xe000) == 0x2000 && !(s[0] == 0x2001 && s[1] == 0xdb8)
        }
    }
}
async fn addresses(host: &str) -> Result<Vec<SocketAddr>, String> {
    let r = timeout(Duration::from_secs(3), tokio::net::lookup_host((host, 443))).await
        .map_err(|_| "DNS timeout")?.map_err(|_| "DNS unavailable")?;
    let ips: Vec<_> = r.filter(|a| public(a.ip())).take(8).collect();
    if ips.is_empty() { return Err("No public DNS address".into()); }
    Ok(ips)
}
async fn direct_socket(host: &str) -> Result<TcpStream, String> {
    let ips = addresses(host).await?;
    timeout(Duration::from_secs(5), TcpStream::connect(ips.as_slice())).await
        .map_err(|_| "Direct TCP timeout")?.map_err(|_| "Direct TCP unavailable".into())
}
async fn socks_socket(port: u16, host: &str) -> Result<TcpStream, String> {
    if host.len() > 253 { return Err("Host too long".into()); }
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.map_err(|_| "Proxy offline")?;
    socket.write_all(&[5,1,0]).await.map_err(|_| "SOCKS greeting")?;
    let mut hello = [0;2];
    socket.read_exact(&mut hello).await.map_err(|_| "SOCKS greeting")?;
    if hello != [5,0] { return Err("Unexpected SOCKS auth".into()); }
    let mut request = vec![5,1,0,3,host.len() as u8];
    request.extend_from_slice(host.as_bytes());
    request.extend_from_slice(&443u16.to_be_bytes());
    socket.write_all(&request).await.map_err(|_| "SOCKS request")?;
    let mut reply = [0;4];
    socket.read_exact(&mut reply).await.map_err(|_| "SOCKS reply")?;
    if reply[0..3] != [5,0,0] { return Err("Target through proxy unreachable".into()); }
    let size = match reply[3] {
        1 => 4, 4 => 16, 3 => socket.read_u8().await.map_err(|_| "SOCKS address")? as usize,
        _ => return Err("Invalid SOCKS address".into()),
    };
    let mut ignored = vec![0;size+2];
    socket.read_exact(&mut ignored).await.map_err(|_| "SOCKS address")?;
    Ok(socket)
}
fn status_reachable(status: reqwest::StatusCode) -> bool {
    // HEAD can legitimately yield 401/404/405; don't confuse them with a failed handshake.
    status.as_u16() < 500 && !matches!(status.as_u16(), 403 | 429 | 451)
}
async fn choose<T,F,Fut>(mut attempt: F) -> Option<(Route,T)>
where F: FnMut(Route) -> Fut, Fut: std::future::Future<Output=Option<T>> {
    for route in [Route::Direct, Route::Warp, Route::Vpn] {
        if let Some(result)=attempt(route).await { return Some((route,result)); }
    }
    None
}
async fn probe(host: &str, port: Option<u16>) -> bool {
    let mut builder = reqwest::Client::builder().no_proxy()
        .timeout(Duration::from_secs(4)).redirect(reqwest::redirect::Policy::none());
    if let Some(port) = port {
        let Ok(proxy) = reqwest::Proxy::all(format!("socks5h://127.0.0.1:{port}")) else { return false; };
        builder = builder.proxy(proxy);
    } else {
        let Ok(ips) = addresses(host).await else { return false; };
        builder = builder.resolve_to_addrs(host, &ips);
    }
    let Ok(client) = builder.build() else { return false; };
    client.head(format!("https://{host}/")).send().await.is_ok_and(|r| status_reachable(r.status()))
}

struct Backend { session: Option<Session>, failed: Option<Instant> }
impl Backend {
    fn new() -> Self { Self { session: None, failed: None } }
    fn live(&mut self) -> Option<u16> {
        if let Some(s) = &mut self.session {
            if !s.dead() { return Some(s.port); }
        }
        self.session.take();
        None
    }
    fn cooling(&self) -> bool { self.failed.is_some_and(|t| t.elapsed() < COOLDOWN) }
}
struct Router {
    app: AppHandle,
    domains: Vec<String>,
    pac_url: String,
    account: SmartWarpAccount,
    vpn_id: usize,
    vpn_revision: String,
    vpn_name: String,
    warp: Mutex<Backend>,
    vpn: Mutex<Backend>,
    cache: Mutex<HashMap<String,(Option<Route>, Instant)>>,
    gates: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}
impl Router {
    async fn port(&self, route: Route) -> Result<u16, String> {
        let state = self.app.state::<AppState>();
        ensure_not_exiting(&state)?;
        if state.vpn.tun() || state.warp_usque.tun() || crate::tunnels::blocked(&state).await {
            return Err("Disable other TUN / Exit Node before browser reserve".into());
        }
        let backend = match route { Route::Warp => &self.warp, Route::Vpn => &self.vpn, _ => return Err("Not a proxy".into()) };
        let mut b = backend.lock().await;
        if let Some(port) = b.live() { return Ok(port); }
        if b.cooling() { return Err("Reserve temporarily unavailable".into()); }
        let result = if route == Route::Warp {
            timeout(Duration::from_secs(20), crate::warp_usque::smart_proxy_session(&self.account)).await
        } else {
            timeout(Duration::from_secs(15), crate::vpn::smart_proxy_session(&state, self.vpn_id, &self.vpn_revision)).await
        };
        match result {
            Ok(Ok(s)) => { let port=s.port; b.session=Some(s); b.failed=None; Ok(port) }
            _ => { b.failed=Some(Instant::now()); Err("Reserve unavailable".into()) }
        }
    }
    async fn socket(&self, host: &str, route: Route) -> Result<TcpStream, String> {
        if route == Route::Direct { direct_socket(host).await }
        else {
            let port = self.port(route).await?;
            timeout(Duration::from_secs(6), socks_socket(port, host)).await.map_err(|_| "Proxy TCP timeout")?
        }
    }
    async fn connect(&self, host: &str) -> Result<TcpStream, String> {
        let state=self.app.state::<AppState>();
        ensure_not_exiting(&state)?;
        if state.vpn.tun() || state.warp_usque.tun() { return Err("Stop other TUN first".into()); }
        // Only one initial measurement per hostname; independent hosts remain parallel.
        let gate = {
            let mut gates = self.gates.lock().await;
            if gates.len() >= 128 && !gates.contains_key(host) {
                gates.retain(|_,gate| Arc::strong_count(gate) > 1);
                if gates.len() >= 128 { return Err("Reserve host limit".into()); }
            }
            gates.entry(host.to_owned()).or_insert_with(|| Arc::new(Mutex::new(()))).clone()
        };
        let _owned = gate.lock().await;
        let cached = self.cache.lock().await.get(host).copied();
        if let Some((route, checked)) = cached {
            match route {
                Some(route) if checked.elapsed() < TTL => { if let Ok(stream)=self.socket(host,route).await {return Ok(stream);} },
                None if checked.elapsed() < FAILED_TTL => return Err("No healthy route for domain".into()),
                _ => {}
            }
        }
        self.cache.lock().await.remove(host);
        if let Some((route,stream))=choose(|route|async move {
            let port = if route == Route::Direct { None } else { Some(self.port(route).await.ok()?) };
            // Confirm a direct failure twice. Do not start a reserve after one slow answer.
            let good = probe(host,port).await || (route == Route::Direct && probe(host,None).await);
            if good { self.socket(host,route).await.ok() } else { None }
        }).await {
            self.remember(host,Some(route)).await;
            return Ok(stream);
        }
        self.remember(host,None).await;
        Err("No healthy route for domain".into())
    }
    async fn remember(&self, host:&str,route:Option<Route>) {
        let mut cache=self.cache.lock().await;
        cache.retain(|_,(r,when)|when.elapsed()<if r.is_some(){TTL}else{FAILED_TTL});
        if cache.len()>=128 { if let Some(old)=cache.iter().min_by_key(|(_,(_,when))|*when).map(|(h,_)|h.clone()) {cache.remove(&old);} }
        cache.insert(host.to_owned(),(route,Instant::now()));
    }
    async fn status(&self) -> SmartStatus {
        let mut routes: Vec<_> = self.cache.lock().await.iter().filter(|(_,(route,when))|when.elapsed()<if route.is_some(){TTL}else{FAILED_TTL})
            .map(|(host,(r,_))|SmartDecision{host:host.clone(),route:*r}).collect();
        routes.sort_by(|a,b| a.host.cmp(&b.host));
        SmartStatus { running: true, pac_url: Some(self.pac_url.clone()), domains: self.domains.clone(),
            vpn_name: Some(self.vpn_name.clone()), routes }
    }
}
async fn read_header(stream: &mut TcpStream) -> Result<String, String> {
    let mut buf=Vec::new();
    while buf.len() < 8192 {
        buf.push(stream.read_u8().await.map_err(|_| "Bad request")?);
        if buf.ends_with(b"\r\n\r\n") { return String::from_utf8(buf).map_err(|_| "Bad request".into()); }
    }
    Err("Request header too large".into())
}
async fn serve(mut client: TcpStream, router: Arc<Router>) {
    let host = match timeout(Duration::from_secs(5),read_header(&mut client)).await {
        Ok(Ok(header)) => connect_host(&header,&router.domains), _ => None,
    };
    let Some(host)=host else { let _=client.write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await; return; };
    let mut remote=match timeout(Duration::from_secs(90),router.connect(&host)).await {
        Ok(Ok(stream))=>stream, _=>{let _=client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await;return}
    };
    if client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").await.is_ok() {
        // Only encrypted bytes are forwarded; never decrypt or log the request.
        let _=tokio::io::copy_bidirectional(&mut client,&mut remote).await;
    }
}
struct Running { router: Arc<Router>, cancel: watch::Sender<bool>, task: JoinHandle<()> }
static RUNNING: Mutex<Option<Running>> = Mutex::const_new(None);
fn reap_finished(manager:&mut Option<Running>) {
    if manager.as_ref().is_some_and(|r|r.task.is_finished()) { manager.take(); }
}

async fn listen(listener: TcpListener, router: Arc<Router>, mut cancel: watch::Receiver<bool>) {
    let limit=Arc::new(Semaphore::new(64));
    let mut children=JoinSet::new();
    loop {
        tokio::select! {
            _=cancel.changed()=>break,
            Some(_)=children.join_next(), if !children.is_empty()=>{},
            accepted=listener.accept()=>{
                let Ok((socket,_))=accepted else {break};
                let Ok(permit)=limit.clone().try_acquire_owned() else {continue};
                let r=router.clone();
                children.spawn(async move {let _permit=permit;serve(socket,r).await;});
            }
        }
    }
    children.abort_all();
    while children.join_next().await.is_some() {}
}

#[tauri::command]
pub async fn smart_start(app: AppHandle, state: State<'_,AppState>, domains: Vec<String>, vpn_id: usize, vpn_revision: String) -> Result<SmartStatus,String> {
    let _gate=state.start_gate.write().await;
    let mut manager=RUNNING.lock().await;
    ensure_not_exiting(&state)?;
    reap_finished(&mut manager);
    if manager.is_some() { return Err("Stop browser reserve before changing it".into()); }
    if state.vpn.tun() || state.warp_usque.tun() || crate::tunnels::blocked(&state).await {
        return Err("Stop other TUN / Exit Node before enabling browser reserve".into());
    }
    let domains=normalize_domains(domains)?;
    let account=state.warp_usque.smart_account()?;
    let vpn_name=crate::vpn::smart_profile_name(vpn_id,&vpn_revision)?;
    let listener=TcpListener::bind(("127.0.0.1",PORT)).await.map_err(|_|"Browser reserve port 18687 is busy")?;
    // The local PAC has no credentials, remains usable when the app is off,
    // and falls back to DIRECT. Never set Windows/browser settings ourselves.
    let path=crate::warp_usque::data_root().join("smart-browser.pac");
    std::fs::create_dir_all(path.parent().ok_or("PAC path")?).map_err(|_|"PAC directory unavailable")?;
    std::fs::write(&path,pac(&domains)).map_err(|_|"Could not save PAC file")?;
    let pac_url=url::Url::from_file_path(&path).map_err(|_|"PAC path")?.to_string();
    let router=Arc::new(Router{app,domains,pac_url,account,vpn_id,vpn_revision,vpn_name,
        warp:Mutex::new(Backend::new()),vpn:Mutex::new(Backend::new()),cache:Mutex::new(HashMap::new()),
        gates:Mutex::new(HashMap::new())});
    let (cancel,rx)=watch::channel(false);
    let status=router.status().await;
    let task=tokio::spawn(listen(listener,router.clone(),rx));
    *manager=Some(Running{router,cancel,task});
    Ok(status)
}
#[tauri::command]
pub async fn smart_status() -> SmartStatus {
    let router={let mut manager=RUNNING.lock().await;reap_finished(&mut manager);manager.as_ref().map(|r|r.router.clone())};
    if let Some(router)=router { router.status().await } else { SmartStatus::stopped() }
}
pub async fn active() -> bool { let mut manager=RUNNING.lock().await;reap_finished(&mut manager);manager.is_some() }
pub async fn stop_all() {
    // Hold the operation mutex until all old jobs/connections are gone.
    let mut manager=RUNNING.lock().await;
    if let Some(Running{router,cancel,mut task})=manager.take() {
        let _=cancel.send(true);
        if timeout(Duration::from_secs(3),&mut task).await.is_err() {task.abort();let _=task.await;}
        drop(router); // Session job objects terminate only their own children.
    }
}
#[tauri::command]
pub async fn smart_stop() { stop_all().await; }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_domain_scope_and_no_private_targets() {
        let d=normalize_domains(vec!["Twitch.TV".into(),"ttvnw.net".into()]).unwrap();
        assert_eq!(connect_host("CONNECT gql.twitch.tv:443 HTTP/1.1\r\n\r\n",&d).as_deref(),Some("gql.twitch.tv"));
        for bad in ["CONNECT twitch.tv.example.com:443 HTTP/1.1", "CONNECT nottwitch.tv:443 HTTP/1.1",
            "CONNECT twitch.tv:22 HTTP/1.1","GET https://twitch.tv/ HTTP/1.1","CONNECT 127.0.0.1:443 HTTP/1.1"] {
            assert!(connect_host(bad,&d).is_none());
        }
        for bad in ["https://twitch.tv","twitch.tv/path","127.0.0.1","foo.local","-a.example","a..example","foo.internal"] {
            assert!(domain(bad).is_none());
        }
        assert!(!public("127.0.0.1".parse().unwrap()));assert!(!public("10.0.0.1".parse().unwrap()));
        assert!(!public("100.64.1.23".parse().unwrap()));assert!(!public("::1".parse().unwrap()));
        assert!(public("151.101.2.214".parse().unwrap()));
        let body=pac(&d); assert!(body.contains("PROXY 127.0.0.1:18687; DIRECT")); assert!(body.contains("return 'DIRECT'"));
    }
    #[test]
    fn valid_http_response_is_not_a_transport_failure() {
        for code in [200,302,400,401,404,405] {assert!(status_reachable(reqwest::StatusCode::from_u16(code).unwrap()));}
        for code in [403,429,451,502] {assert!(!status_reachable(reqwest::StatusCode::from_u16(code).unwrap()));}
    }
    #[tokio::test]
    async fn fallback_is_lazy_and_ordered() {
        for (winner,expected) in [
            (Some(Route::Direct),vec![Route::Direct]),
            (Some(Route::Warp),vec![Route::Direct,Route::Warp]),
            (Some(Route::Vpn),vec![Route::Direct,Route::Warp,Route::Vpn]),
            (None,vec![Route::Direct,Route::Warp,Route::Vpn]),
        ] {
            let mut seen=vec![];
            let result=choose(|r| {seen.push(r);std::future::ready((Some(r)==winner).then_some(()))}).await;
            assert_eq!(seen,expected); assert_eq!(result.map(|(r,_)|r),winner);
        }
    }
    #[tokio::test]
    async fn socks_connect_sends_only_target_to_loopback_fake_proxy() {
        let server=TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port=server.local_addr().unwrap().port();
        let task=tokio::spawn(async move {
            let(mut client,_)=server.accept().await.unwrap();
            let mut h=[0;3];client.read_exact(&mut h).await.unwrap();assert_eq!(h,[5,1,0]);
            client.write_all(&[5,0]).await.unwrap();
            let mut r=[0;5];client.read_exact(&mut r).await.unwrap(); assert_eq!(&r[..4],&[5,1,0,3]);
            let mut host=vec![0;r[4] as usize];client.read_exact(&mut host).await.unwrap();assert_eq!(host,b"gql.twitch.tv");
            let mut p=[0;2];client.read_exact(&mut p).await.unwrap();assert_eq!(u16::from_be_bytes(p),443);
            client.write_all(&[5,0,0,1,127,0,0,1,0,0]).await.unwrap();
        });
        socks_socket(port,"gql.twitch.tv").await.unwrap();
        task.await.unwrap();
    }
}
