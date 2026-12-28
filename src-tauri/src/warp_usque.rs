use crate::{
    commands::{ensure_not_exiting, AppState},
    engine::managed::ManagedSidecar,
    tunnels::*,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WarpMode {
    Socks5,
    Tun,
    Http,
}

#[derive(Clone, Serialize, Deserialize)]
struct WarpPrefs {
    #[serde(default = "default_mode")]
    mode: WarpMode,
    #[serde(default = "default_socks_port")]
    socks_port: u16,
    #[serde(default = "default_http_port")]
    http_port: u16,
}

fn default_mode() -> WarpMode {
    WarpMode::Socks5
}
fn default_socks_port() -> u16 {
    1080
}
fn default_http_port() -> u16 {
    8000
}

impl Default for WarpPrefs {
    fn default() -> Self {
        Self {
            mode: default_mode(),
            socks_port: default_socks_port(),
            http_port: default_http_port(),
        }
    }
}

struct Inner {
    prefs: WarpPrefs,
    session: Option<Session>,
    started: Option<Instant>,
    last_error: Option<String>,
    warp: Option<String>,
}
/// Snapshot for the WARP tab.
#[derive(Clone, Serialize)]
pub struct WarpStatusView {
    /// stopped | running | not_registered | missing_binary | missing_core | error
    pub state: String,
    pub mode: WarpMode,
    pub registered: bool,
    pub binary_present: bool,
    pub core_present: bool,
    pub pid: Option<u32>,
    pub uptime_secs: u64,
    /// Local proxy address for socks5/http modes (never set for TUN).
    pub proxy: Option<String>,
    /// `warp=` value from the trace check: on | off | unverified | None.
    pub warp: Option<String>,
    pub last_error: Option<String>,
    pub exit_node_active: bool,
    pub paused_engine: bool,
    pub socks_port: u16,
    pub http_port: u16,
}

pub fn data_root() -> PathBuf {
    std::env::current_exe()
        .expect("exe")
        .parent()
        .unwrap()
        .join("data")
}
pub fn warp_dir() -> PathBuf {
    let dir = data_root().join("warp");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn endpoint_v4() -> Option<String> {
    let raw = std::fs::read_to_string(warp_dir().join("config.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let ip = value
        .get("endpoint_v4")?
        .as_str()?
        .parse::<std::net::Ipv4Addr>()
        .ok()?;
    Some(ip.to_string())
}

fn trace_warp(text: &str) -> String {
    match text.lines().find_map(|line| line.strip_prefix("warp=")) {
        Some("on" | "plus") => "on".into(),
        Some(_) => "off".into(),
        None => "unverified".into(),
    }
}

async fn trace(proxy: Option<&str>) -> String {
    let client = async {
        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(6))
            .redirect(reqwest::redirect::Policy::none());
        builder = match proxy {
            Some(url) => builder.proxy(reqwest::Proxy::all(url).ok()?),
            None => builder.no_proxy(),
        };
        let response = builder
            .build()
            .ok()?
            .get("https://www.cloudflare.com/cdn-cgi/trace")
            .send()
            .await
            .ok()?;
        Some(response.text().await.ok()?)
    };
    match tokio::time::timeout(Duration::from_secs(8), client).await {
        Ok(Some(text)) => trace_warp(&text),
        _ => "unverified".into(),
    }
}

pub struct WarpUsqueManager {
    inner: Mutex<Inner>,
    op: tokio::sync::Mutex<()>,
}
impl WarpUsqueManager {
    pub fn new() -> Self {
        let prefs = std::fs::read_to_string(warp_dir().join("prefs.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<WarpPrefs>(&s).ok())
            .unwrap_or_default();
        Self {
            inner: Mutex::new(Inner {
                prefs,

                session: None,
                started: None,
                last_error: None,
                warp: None,
            }),
            op: tokio::sync::Mutex::new(()),
        }
    }
    pub fn reset(&self)->Result<(),String>{let mut inner=self.inner.lock();if inner.session.is_some(){return Err("Отключите WARP".into())}for name in ["config.json","pending.json","prefs.json","prefs.tmp"]{let path=warp_dir().join(name);if path.exists(){std::fs::remove_file(path).map_err(|e|e.to_string())?;}}inner.prefs=WarpPrefs::default();inner.warp=None;inner.last_error=None;Ok(())}
    fn config_path(&self) -> PathBuf {
        warp_dir().join("config.json")
    }

    pub fn is_registered(&self) -> bool {
        let path = self.config_path();
        path.is_file()
            && std::fs::read_to_string(&path)
                .ok()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                .map(|v| valid_masque(&v))
                .unwrap_or(false)
    }

    pub fn mode(&self) -> WarpMode {
        self.inner.lock().prefs.mode
    }

    pub fn is_running(&self) -> bool {
        self.inner.lock().session.is_some()
    }
    pub fn tun(&self) -> bool {
        self.is_running() && self.mode() == WarpMode::Tun
    }
    pub fn change(
        &self,
        mode: Option<WarpMode>,
        socks: Option<u16>,
        http: Option<u16>,
    ) -> Result<(), String> {
        let _op = self.op.try_lock().map_err(|_| "WARP занят")?;
        let mut i = self.inner.lock();
        if i.session.is_some() {
            return Err("Выключите WARP".into());
        }
        let mut p = i.prefs.clone();
        if let Some(m) = mode {
            p.mode = m
        }
        if let Some(v) = socks {
            p.socks_port = v
        }
        if let Some(v) = http {
            p.http_port = v
        }
        if p.http_port < 1024 || p.socks_port < 1024 {
            return Err("Порт должен быть >= 1024".into());
        }
        let tmp = warp_dir().join("prefs.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&p).unwrap())
            .and_then(|_| std::fs::rename(tmp, warp_dir().join("prefs.json")))
            .map_err(|e| e.to_string())?;
        i.prefs = p;
        i.last_error = None;
        Ok(())
    }
    async fn keys(&self, renew: bool) -> Result<String, String> {
        let _op = self.op.lock().await;
        if self.is_running() {
            return Err("Выключите WARP".into());
        }
        let exe = binary("usque/usque.exe").ok_or("Нет usque.exe")?;
        let config = self.config_path();
        if renew && !self.is_registered() {
            return Err("Нет регистрации".into());
        }
        if !renew && config.exists() {
            return Err("config.json уже существует".into());
        }
        let tmp = warp_dir().join("pending.json");
        if tmp.exists() {
            return Err("Проверьте data/warp/pending.json после прерванной регистрации".into());
        }
        if renew {
            std::fs::copy(&config, &tmp).map_err(|e| e.to_string())?;
        }
        let mut c = command(&exe);
        c.arg("-c").arg(&tmp).args(if renew {
            ["enroll", "--regen-key"]
        } else {
            ["register", "-a"]
        });
        let job = crate::platform::job_object::JobObject::create().map_err(|e| e.to_string())?;
        let result = async {
            let mut child = launch(&mut c, &job)?;
            let status = tokio::time::timeout(Duration::from_secs(90), child.wait())
                .await
                .map_err(|_| "Таймаут usque")?
                .map_err(|e| e.to_string())?;
            if !status.success() {
                return Err(format!("usque: {status}"));
            }
            let raw = std::fs::read(&tmp).map_err(|e| e.to_string())?;
            let v: serde_json::Value = serde_json::from_slice(&raw).map_err(|_| "Ошибка JSON")?;
            if !valid_masque(&v) {
                return Err("Неполный конфиг usque".into());
            }
            std::fs::rename(&tmp, &config).map_err(|e| e.to_string())?;
            Ok("OK".into())
        }
        .await;
        if result.is_err() && (!renew || std::fs::read(&tmp).ok() == std::fs::read(&config).ok()) {
            let _ = std::fs::remove_file(tmp);
        }
        result
    }
    fn view(&self, exit_node_active: bool) -> WarpStatusView {
        let mut inner = self.inner.lock();
        let running = inner.session.is_some();
        let registered = self.is_registered();
        let binary_present = binary("usque/usque.exe").is_some();
        let core_present = core().is_some();
        if !running {
            inner.warp = None;
        }
        let proxy = if !running {
            None
        } else {
            match inner.prefs.mode {
                WarpMode::Socks5 => Some(format!("socks5h://127.0.0.1:{}", inner.prefs.socks_port)),
                WarpMode::Http => Some(format!("http://127.0.0.1:{}", inner.prefs.http_port)),
                WarpMode::Tun => None,
            }
        };
        let state = if running {
            "running"
        } else if !binary_present {
            "missing_binary"
        } else if inner.prefs.mode == WarpMode::Tun && !core_present {
            "missing_core"
        } else if !registered {
            "not_registered"
        } else if inner.last_error.is_some() {
            "error"
        } else {
            "stopped"
        };
        WarpStatusView {
            state: state.to_string(),
            mode: inner.prefs.mode,
            registered,
            binary_present,
            core_present,
            pid: inner
                .session
                .as_ref()
                .and_then(|s| s.children.first()?.id()),
            uptime_secs: inner.started.map(|t| t.elapsed().as_secs()).unwrap_or(0),
            proxy,
            warp: inner.warp.clone(),
            last_error: inner.last_error.clone(),
            exit_node_active,
            paused_engine: inner
                .session
                .as_ref()
                .and_then(|s| s.pause.as_ref())
                .is_some_and(Pause::paused),
            socks_port: inner.prefs.socks_port,
            http_port: inner.prefs.http_port,
        }
    }

    pub async fn stop(&self) -> Option<Pause> {
        let sess = self.inner.lock().session.take();
        self.inner.lock().started = None;
        if let Some(ss) = sess {
            ss.stop().await
        } else {
            None
        }
    }
    pub async fn monitor(&self, s: &AppState, rev: &mut u32) {
        let died = self
            .inner
            .lock()
            .session
            .as_mut()
            .is_some_and(Session::dead);
        if died || (self.tun() && blocked(s).await) {
            let proxy = !self.tun();
            let pause = self.stop().await;
            if proxy {
                let _ = reload_filter(s, rev, None).await;
            }
            self.inner.lock().last_error = Some(
                if died {
                    "Процесс WARP завершился"
                } else {
                    "TUN остановлен из-за Exit Node или недоступности службы"
                }
                .into(),
            );
            if let Some(p) = pause {
                if let Err(e) = p.resume(s, *rev).await {
                    self.inner.lock().last_error = Some(e)
                }
            }
        }
    }
}
pub fn valid_masque(v: &serde_json::Value) -> bool {
    v["private_key"].as_str().is_some_and(|x| !x.is_empty())
        && v["endpoint_v4"]
            .as_str()
            .is_some_and(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok())
}
impl ManagedSidecar for WarpUsqueManager {
    fn name(&self) -> &'static str {
        "warp-usque"
    }
    fn is_active(&self) -> bool {
        self.is_running() || self.op.try_lock().is_err()
    }
}
#[tauri::command]
pub async fn warp_usque_status(
    state: tauri::State<'_, crate::commands::AppState>,
) -> Result<WarpStatusView, String> {
    let exit_active = actual_exit(&state).await;
    Ok(state.warp_usque.view(exit_active))
}

#[tauri::command]
pub async fn warp_usque_register(
    state: tauri::State<'_, crate::commands::AppState>,
) -> Result<String, String> {
    let _guard = state.start_gate.read().await;
    crate::commands::ensure_not_exiting(&state)?;
    state.warp_usque.keys(false).await
}

#[tauri::command]
pub async fn warp_usque_enroll(
    state: tauri::State<'_, crate::commands::AppState>,
) -> Result<String, String> {
    let _guard = state.start_gate.read().await;
    crate::commands::ensure_not_exiting(&state)?;
    state.warp_usque.keys(true).await
}

#[tauri::command]
pub async fn warp_usque_set_mode(
    state: tauri::State<'_, crate::commands::AppState>,
    mode: WarpMode,
) -> Result<(), String> {
    state.warp_usque.change(Some(mode), None, None)
}

#[tauri::command]
pub async fn warp_usque_set_ports(
    state: tauri::State<'_, crate::commands::AppState>,
    socks_port: Option<u16>,
    http_port: Option<u16>,
) -> Result<(), String> {
    state.warp_usque.change(None, socks_port, http_port)
}

#[tauri::command]
pub async fn warp_usque_start(state: tauri::State<'_, AppState>) -> Result<WarpStatusView, String> {
    let mut rev = state.start_gate.write().await;
    ensure_not_exiting(&state)?;
    let w = &state.warp_usque;
    let _op = w.op.lock().await;
    if w.is_running() || !w.is_registered() {
        return Err("Проверьте состояние WARP и регистрацию".into());
    }
    let prefs = w.inner.lock().prefs.clone();
    let tun = prefs.mode == WarpMode::Tun;
    if tun && (state.vpn.active() || blocked(&state).await) || state.vpn.tun() {
        return Err("Конфликт VPN или Exit Node".into());
    }
    let http = prefs.mode == WarpMode::Http;
    let port = available(if tun {
        0
    } else if http {
        prefs.http_port
    } else {
        prefs.socks_port
    })?;
    let mut ss = Session::new()?;
    if !tun {
        let ip = endpoint_v4()
            .and_then(|x| x.parse().ok())
            .ok_or("Нет endpoint_v4")?;
        ss.lease = Some(
            crate::engine::tunnel_guard::acquire("warp.lock", Some(ip))
                .map_err(|e| e.to_string())?,
        );
        if let Err(e) = reload_filter(&state, &mut rev, Some(&mut ss)).await {
            drop(ss);
            return Err(e);
        }
    }
    let routing = if tun {
        let ip = endpoint_v4()
            .and_then(|x| x.parse().ok())
            .ok_or("Нет endpoint_v4")?;
        let listener = available(0)?;
        if listener == port {
            return Err("Конфликт локальных портов. Повторите запуск".into());
        }
        if core().is_none() {
            return Err("Нет sing-box-lx".into());
        }
        ss.prepare_tun(&state, &mut rev).await?;
        Some((ip, listener))
    } else {
        None
    };
    if let Err(e) = ss.usque(&w.config_path(), port, http).await {
        if let Some(p) = ss.stop().await {
            p.resume(&state, *rev).await?
        }
        if !tun {
            reload_filter(&state, &mut rev, None).await?
        }
        return Err(e);
    }
    if let Some((ip, listener)) = routing {
        let cfg = config(socks(port), true, listener, Some(ip), vec![], vec![]);
        if let Err(e) = ss.sing(&state, &mut rev, cfg, true, listener).await {
            if let Some(p) = ss.stop().await {
                p.resume(&state, *rev).await?
            }
            return Err(e);
        }
    }
    {
        let mut i = w.inner.lock();
        i.session = Some(ss);
        i.started = Some(Instant::now());
        i.last_error = None;
        i.warp = None;
    }
    Ok(w.view(actual_exit(&state).await))
}
#[tauri::command]
pub async fn warp_usque_stop(state: tauri::State<'_, AppState>) -> Result<WarpStatusView, String> {
    let mut rev = state.start_gate.write().await;
    ensure_not_exiting(&state)?;
    let proxy = state.warp_usque.is_running() && !state.warp_usque.tun();
    if let Some(p) = state.warp_usque.stop().await {
        p.resume(&state, *rev).await?
    }
    if proxy {
        reload_filter(&state, &mut rev, None).await?
    }
    Ok(state.warp_usque.view(actual_exit(&state).await))
}
#[tauri::command]
pub async fn warp_usque_refresh_trace(
    state: tauri::State<'_, AppState>,
) -> Result<WarpStatusView, String> {
    let w = &state.warp_usque;
    let view = w.view(actual_exit(&state).await);
    if let Some(pid) = view.pid {
        let result = trace(view.proxy.as_deref()).await;
        let mut i = w.inner.lock();
        if i.session.as_ref().and_then(|s| s.children.first()?.id()) == Some(pid) {
            i.warp = Some(result)
        }
    }
    Ok(w.view(view.exit_node_active))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_parses_warp_field() {
        assert_eq!(trace_warp("warp=on\r\ngateway=off"), "on");
        assert_eq!(trace_warp("warp=plus\n"), "on");
        assert_eq!(trace_warp("warp=off\n"), "off");
        assert_eq!(trace_warp("<html>warp=on</html>"), "unverified");
    }

    #[test]
    fn prefs_roundtrip_defaults() {
        let prefs: WarpPrefs = serde_json::from_str("{}").unwrap();
        assert_eq!(prefs.mode, WarpMode::Socks5);
        assert_eq!(prefs.socks_port, 1080);
        assert_eq!(prefs.http_port, 8000);
    }
}
