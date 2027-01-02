use crate::engine::tunnel_guard::{acquire_warp, WarpTransport};
use crate::{
    commands::{ensure_not_exiting, AppState},
    engine::managed::ManagedSidecar,
    tunnels::*,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{
    net::{Ipv4Addr, Ipv6Addr},
    path::{Path, PathBuf},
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
    #[serde(default)]
    team: Option<String>,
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
            team: None,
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
    verified_at: Option<Instant>,
    generation: u64,
    start_request: Option<String>,
    transport: Option<WarpTransport>,
}
/// Snapshot for the WARP tab.
#[derive(Clone, Serialize)]
pub struct WarpStatusView {
    /// stopped | running | not_registered | missing_binary | missing_core | error
    pub state: String,
    pub mode: WarpMode,
    pub registered: bool,
    pub team: Option<String>,
    pub personal_registered: bool,
    pub binary_present: bool,
    pub core_present: bool,
    pub pid: Option<u32>,
    pub uptime_secs: u64,
    /// Local proxy address for socks5/http modes (never set for TUN).
    pub proxy: Option<String>,
    /// `warp=` value from the trace check: on | off | unverified | None.
    pub warp: Option<String>,
    pub transport: Option<String>,
    pub last_error: Option<String>,
    pub exit_node_active: bool,
    pub paused_engine: bool,
    pub coexist_zapret: bool,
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

// Accept only a bare team label, not a URL or filesystem path.
fn valid_team(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 63
        && !value.starts_with('-')
        && !value.ends_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn account_path(root: &Path, team: Option<&str>, pending: bool) -> PathBuf {
    let kind = if pending { "pending" } else { "config" };
    match team {
        Some(team) => root.join(format!("{kind}-zt-{team}.json")),
        None => root.join(format!("{kind}.json")),
    }
}

fn read_registered(path: &Path, zero_trust: bool) -> bool {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .is_some_and(|v| valid_account_config(&v, zero_trust))
}

fn valid_account_config(v: &serde_json::Value, zero_trust: bool) -> bool {
    valid_warp_config(v)
        && (!zero_trust
            || (v["access_token"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty())
                && v["id"].as_str().is_some_and(|s| !s.trim().is_empty())))
}

// Validate input shape locally. Cloudflare verifies the token signature.
fn team_token(input: &str, team: &str) -> Result<String, String> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    let raw = input.trim();
    let raw = raw.strip_prefix("token=").unwrap_or(raw).trim();
    let invalid = || "WARP_TOKEN_INVALID".to_owned();
    if !valid_team(team) || raw.len() > 16384 {
        return Err(invalid());
    }
    let token = if raw.starts_with("com.cloudflare.warp://") {
        let uri = url::Url::parse(raw).map_err(|_| invalid())?;
        let full_host = format!("{team}.cloudflareaccess.com");
        if !uri.host_str().is_some_and(|host| host.eq_ignore_ascii_case(team) || host.eq_ignore_ascii_case(&full_host))
            || uri.path() != "/auth" || uri.port().is_some() || !uri.username().is_empty()
            || uri.password().is_some() || uri.fragment().is_some() {
            return Err(invalid());
        }
        let mut tokens = uri.query_pairs().filter(|(k, _)| k == "token");
        let value = tokens.next().ok_or_else(invalid)?.1.into_owned();
        if tokens.next().is_some() {
            return Err(invalid());
        }
        value
    } else {
        raw.to_owned()
    };
    let parts: Vec<_> = token.split('.').collect();
    if parts.len() != 3
        || parts.iter().any(|p| {
            p.is_empty()
                || !p
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
    {
        return Err(invalid());
    }
    let header: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).map_err(|_| invalid())?)
            .map_err(|_| invalid())?;
    if header["alg"]
        .as_str()
        .is_none_or(|a| a.is_empty() || a.eq_ignore_ascii_case("none"))
    {
        return Err(invalid());
    }
    let claims: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).map_err(|_| invalid())?)
            .map_err(|_| invalid())?;
    if !claims.is_object() {
        return Err(invalid());
    }
    if let Some(iss) = claims["iss"].as_str() {
        if iss.contains(".cloudflareaccess.com")
            && iss.trim_end_matches('/') != format!("https://{team}.cloudflareaccess.com")
        {
            return Err("WARP_TOKEN_WRONG_ORG".into());
        }
    }
    if let Some(exp) = claims["exp"].as_u64() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| invalid())?
            .as_secs();
        if exp <= now {
            return Err("WARP_TOKEN_EXPIRED".into());
        }
    }
    Ok(token)
}

fn endpoint_v4(value: &serde_json::Value, transport: WarpTransport) -> Option<Ipv4Addr> {
    let ip = match transport {
        WarpTransport::Quic => value.get("endpoint_v4")?.as_str()?,
        // usque v5 documents this fallback only for an absent/empty H2 endpoint.
        WarpTransport::Http2 => match value.get("endpoint_h2_v4") {
            None => "162.159.198.2",
            Some(v) => match v.as_str()? {
                "" => "162.159.198.2",
                ip => ip,
            },
        },
    }
    .parse::<Ipv4Addr>()
    .ok()?;
    (!ip.is_unspecified()
        && !ip.is_loopback()
        && !ip.is_multicast()
        && !ip.is_broadcast()
        && !ip.is_link_local())
    .then_some(ip)
}

fn valid_warp_config(v: &serde_json::Value) -> bool {
    valid_masque(v)
        && endpoint_v4(v, WarpTransport::Quic).is_some()
        && v["endpoint_pub_key"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
        && v["ipv4"]
            .as_str()
            .is_some_and(|s| s.parse::<Ipv4Addr>().is_ok())
        && v["ipv6"]
            .as_str()
            .is_some_and(|s| s.parse::<Ipv6Addr>().is_ok())
}

pub(crate) fn trace_warp(text: &str) -> String {
    let mut fields = text.lines().filter_map(|line| line.strip_prefix("warp="));
    let state = match fields.next() {
        Some("on" | "plus") => "on",
        Some("off") => "off",
        _ => "unverified",
    };
    if fields.next().is_some() {
        "unverified".into()
    } else {
        state.into()
    }
}

async fn trace(proxy: Option<&str>) -> String {
    let client = async {
        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(6))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy();
        if let Some(url) = proxy {
            builder = builder.proxy(reqwest::Proxy::all(url).ok()?);
        }
        let mut response = builder
            .build()
            .ok()?
            .get("https://www.cloudflare.com/cdn-cgi/trace")
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if body.len() + chunk.len() > 16 * 1024 {
                return None;
            }
            body.extend_from_slice(&chunk);
        }
        String::from_utf8(body).ok()
    };
    match tokio::time::timeout(Duration::from_secs(8), client).await {
        Ok(Some(text)) => trace_warp(&text),
        _ => "unverified".into(),
    }
}

pub struct WarpUsqueManager {
    inner: Mutex<Inner>,
    op: tokio::sync::Mutex<()>,
    trace_op: tokio::sync::Mutex<()>,
    cancelled: Mutex<std::collections::VecDeque<String>>,
}
impl WarpUsqueManager {
    pub fn new() -> Self {
        let mut prefs = std::fs::read_to_string(warp_dir().join("prefs.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<WarpPrefs>(&s).ok())
            .unwrap_or_default();
        // Never allow persisted input to select files outside the WARP directory.
        if prefs.team.as_deref().is_some_and(|t| !valid_team(t)) {
            prefs.team = None;
        }
        // Recover invalid persisted ports individually, preserving the selected mode.
        if prefs.socks_port < 1024 {
            prefs.socks_port = default_socks_port();
        }
        if prefs.http_port < 1024 {
            prefs.http_port = default_http_port();
        }
        Self {
            inner: Mutex::new(Inner {
                prefs,

                session: None,
                started: None,
                last_error: None,
                warp: None,
                verified_at: None,
                generation: 0,
                start_request: None,
                transport: None,
            }),
            op: tokio::sync::Mutex::new(()),
            trace_op: tokio::sync::Mutex::new(()),
            cancelled: Mutex::new(std::collections::VecDeque::new()),
        }
    }
    pub fn reset(&self) -> Result<(), String> {
        let _op = self.op.try_lock().map_err(|_| "WARP занят")?;
        let mut inner = self.inner.lock();
        if inner.session.is_some() {
            return Err("Отключите WARP".into());
        }
        // Reset only the selected account. Other registrations stay untouched.
        for path in [
            account_path(&warp_dir(), inner.prefs.team.as_deref(), false),
            account_path(&warp_dir(), inner.prefs.team.as_deref(), true),
        ] {
            if path.exists() {
                std::fs::remove_file(path).map_err(|e| e.to_string())?;
            }
        }
        // Preserve the account selection and port settings.
        inner.warp = None;
        inner.verified_at = None;
        inner.transport = None;
        inner.start_request = None;
        inner.last_error = None;
        Ok(())
    }
    fn cancel_start(&self, id: &str) -> Result<(), String> {
        if !valid_request_id(id) {
            return Err("Неверный идентификатор WARP".into());
        }
        let mut ids = self.cancelled.lock();
        if !ids.iter().any(|old| old == id) {
            if ids.len() >= 64 {
                ids.pop_front();
            }
            ids.push_back(id.to_owned());
        }
        Ok(())
    }
    fn is_cancelled(&self, id: Option<&str>) -> bool {
        id.is_some_and(|id| self.cancelled.lock().iter().any(|old| old == id))
    }
    fn check_cancelled(&self, id: Option<&str>) -> Result<(), String> {
        if self.is_cancelled(id) {
            Err("Запуск WARP отменён".into())
        } else {
            Ok(())
        }
    }
    fn config_path(&self) -> PathBuf {
        account_path(&warp_dir(), self.inner.lock().prefs.team.as_deref(), false)
    }
    fn select_account(&self, team: Option<String>) -> Result<(), String> {
        let _op = self.op.try_lock().map_err(|_| "WARP is busy")?;
        if team.as_deref().is_some_and(|t| !valid_team(t)) {
            return Err("Enter a valid team name (a-z, 0-9, hyphen)".into());
        }
        let mut i = self.inner.lock();
        if i.session.is_some() {
            return Err("Stop WARP first".into());
        }
        let mut p = i.prefs.clone();
        p.team = team;
        let tmp = warp_dir().join("prefs.tmp");
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(&p).map_err(|_| "WARP preferences error")?,
        )
        .and_then(|_| std::fs::rename(tmp, warp_dir().join("prefs.json")))
        .map_err(|_| "Could not save WARP preferences")?;
        i.prefs = p;
        i.last_error = None;
        i.warp = None;
        i.verified_at = None;
        Ok(())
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
    async fn keys(&self, renew: bool, jwt: Option<(String, String)>) -> Result<String, String> {
        let _op = self.op.lock().await;
        if self.is_running() {
            return Err("Выключите WARP".into());
        }
        let exe = binary("usque/usque.exe").ok_or("Нет usque.exe")?;
        let team = self.inner.lock().prefs.team.clone();
        let config = account_path(&warp_dir(), team.as_deref(), false);
        let token = match (renew, team.as_deref(), jwt) {
            (true, _, None) | (false, None, None) => None,
            (false, Some(team), Some((expected, jwt))) if expected == team => {
                Some(team_token(&jwt, team)?)
            }
            _ => return Err("Select Zero Trust and sign in first".into()),
        };
        if renew && !read_registered(&config, team.is_some()) {
            return Err("Нет регистрации".into());
        }
        if !renew && config.exists() {
            return Err("config.json уже существует".into());
        }
        let tmp = account_path(&warp_dir(), team.as_deref(), true);
        // A byte-identical copy left before enrollment cannot contain new credentials.
        if renew
            && tmp.exists()
            && std::fs::read(&tmp)
                .ok()
                .zip(std::fs::read(&config).ok())
                .is_some_and(|(a, b)| a == b)
        {
            std::fs::remove_file(&tmp).map_err(|e| e.to_string())?;
        }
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
        if let Some(token) = token {
            c.arg("--jwt").arg(token);
        }
        // Child stdio is null and errors never include the arguments/token.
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
            if !valid_account_config(&v, team.is_some()) {
                return Err("Неполный конфиг usque".into());
            }
            std::fs::rename(&tmp, &config).map_err(|e| e.to_string())?;
            Ok("OK".into())
        }
        .await;
        if result.is_err() {
            let unchanged = renew
                && std::fs::read(&tmp)
                    .ok()
                    .zip(std::fs::read(&config).ok())
                    .is_some_and(|(a, b)| a == b);
            let contains_keys = std::fs::read(&tmp)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                .is_some_and(|v| valid_account_config(&v, team.is_some()));
            // Preserve a completed new config if remote success or rename is ambiguous.
            if unchanged || !contains_keys {
                let _ = std::fs::remove_file(tmp);
            }
        } else {
            self.inner.lock().last_error = None;
        }
        result
    }
    fn view(&self, exit_node_active: bool) -> WarpStatusView {
        let mut inner = self.inner.lock();
        let running = inner.session.is_some();
        let registered = read_registered(
            &account_path(&warp_dir(), inner.prefs.team.as_deref(), false),
            inner.prefs.team.is_some(),
        );
        let personal_registered = read_registered(&account_path(&warp_dir(), None, false), false);
        let binary_present = binary("usque/usque.exe").is_some();
        let core_present = core().is_some();
        if !running
            || inner
                .verified_at
                .is_none_or(|t| t.elapsed() > Duration::from_secs(45))
        {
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
            team: inner.prefs.team.clone(),
            personal_registered,
            binary_present,
            core_present,
            pid: inner
                .session
                .as_ref()
                .and_then(|s| s.children.first()?.id()),
            uptime_secs: inner.started.map(|t| t.elapsed().as_secs()).unwrap_or(0),
            proxy,
            warp: inner.warp.clone(),
            transport: inner.transport.map(|t| {
                if t == WarpTransport::Quic {
                    "HTTP/3 · QUIC"
                } else {
                    "HTTP/2 · TCP"
                }
                .to_owned()
            }),
            last_error: inner.last_error.clone(),
            exit_node_active,
            paused_engine: inner
                .session
                .as_ref()
                .and_then(|s| s.pause.as_ref())
                .is_some_and(Pause::paused),
            coexist_zapret: inner.session.as_ref().is_some_and(Session::coexisting),
            socks_port: inner.prefs.socks_port,
            http_port: inner.prefs.http_port,
        }
    }

    pub fn coexisting(&self) -> bool {
        self.inner.lock().session.as_ref().is_some_and(Session::coexisting)
    }

    fn take_proxy_cleanup(&self) -> Option<WarpFilterCleanup> {
        self.inner.lock().session.as_mut().map(WarpFilterCleanup::take)
    }

    pub async fn stop(&self) -> Option<Pause> {
        let sess = {
            let mut inner = self.inner.lock();
            inner.started = None;
            inner.warp = None;
            inner.verified_at = None;
            inner.transport = None;
            inner.start_request = None;
            inner.generation = inner.generation.wrapping_add(1);
            inner.session.take()
        };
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
        let stale_coexist=self.inner.lock().session.as_ref().is_some_and(Session::coexisting) &&
            !crate::engine::tunnel_guard::tun_coexist_ready();
        if died || stale_coexist || (self.tun() && blocked(s).await) {
            let proxy = !self.tun();
            let filter = self.take_proxy_cleanup();
            let cause = if died {
                "Процесс WARP завершился"
            } else if stale_coexist {
                "TUN остановлен: виртуальный интерфейс изменился"
            } else {
                "TUN остановлен из-за Exit Node или недоступности службы"
            };
            let cleanup = if let Some(p) = self.stop().await {
                p.resume(s, *rev).await
            } else if proxy {
                restore_proxy_filter(s, rev, filter.unwrap_or_default()).await
            } else {
                Ok(())
            };
            self.inner.lock().last_error = Some(match cleanup {
                Ok(()) => cause.to_owned(),
                Err(error) => format!("{cause}; ошибка восстановления: {error}"),
            });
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
    state.warp_usque.keys(false, None).await
}

#[tauri::command]
pub async fn warp_usque_enroll(
    state: tauri::State<'_, crate::commands::AppState>,
) -> Result<String, String> {
    let _guard = state.start_gate.read().await;
    crate::commands::ensure_not_exiting(&state)?;
    state.warp_usque.keys(true, None).await
}

#[tauri::command]
pub async fn warp_usque_select_account(
    state: tauri::State<'_, AppState>,
    team: Option<String>,
) -> Result<(), String> {
    let _guard = state.start_gate.read().await;
    ensure_not_exiting(&state)?;
    state.warp_usque.select_account(team)
}

#[tauri::command]
pub async fn warp_usque_team_login(
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
    team: String,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    ensure_not_exiting(&state)?;
    if !valid_team(&team) {
        return Err("Invalid Zero Trust team name".into());
    }
    if state.warp_usque.inner.lock().prefs.team.as_deref() != Some(team.as_str()) {
        return Err("Select this organization first".into());
    }
    app.opener()
        .open_url(
            format!("https://{team}.cloudflareaccess.com/warp"),
            None::<&str>,
        )
        .map_err(|_| "Could not open the Zero Trust login page".into())
}

#[tauri::command]
pub async fn warp_usque_team_register(
    state: tauri::State<'_, AppState>,
    team: String,
    jwt: String,
) -> Result<String, String> {
    let _guard = state.start_gate.read().await;
    ensure_not_exiting(&state)?;
    state.warp_usque.keys(false, Some((team, jwt))).await
}

#[tauri::command]
pub async fn warp_usque_reset_account(
    state: tauri::State<'_, AppState>,
    team: String,
) -> Result<(), String> {
    let _guard = state.start_gate.write().await;
    ensure_not_exiting(&state)?;
    if !valid_team(&team)
        || state.warp_usque.inner.lock().prefs.team.as_deref() != Some(team.as_str())
    {
        return Err("Select this organization first".into());
    }
    state.warp_usque.reset()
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

fn valid_request_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn proxy_url(mode: WarpMode, port: u16) -> String {
    format!(
        "{}://127.0.0.1:{port}",
        if mode == WarpMode::Http {
            "http"
        } else {
            "socks5h"
        }
    )
}

fn usque_args(
    mode: WarpMode,
    transport: WarpTransport,
    port: u16,
    zero_trust: bool,
) -> Vec<String> {
    let mut args = vec![
        if mode == WarpMode::Http {
            "http-proxy"
        } else {
            "socks"
        }
        .to_owned(),
        "-b".into(),
        "127.0.0.1".into(),
        "-p".into(),
        port.to_string(),
        // Keep the endpoint and the WinDivert exclusion in agreement.
        "-P".into(),
        "443".into(),
        "--always-reconnect".into(),
    ];
    if transport == WarpTransport::Http2 {
        args.push("--http2".into());
    }
    if zero_trust {
        args.extend(["-s".into(), "zt-masque.cloudflareclient.com".into()]);
    }
    args
}

async fn start_proxy(
    ss: &mut Session,
    path: &Path,
    mode: WarpMode,
    transport: WarpTransport,
    port: u16,
    zero_trust: bool,
) -> Result<(), String> {
    let exe = binary("usque/usque.exe").ok_or("Нет bin/usque/usque.exe")?;
    let mut c = command(&exe);
    c.arg("-c")
        .arg(path)
        .args(usque_args(mode, transport, port, zero_trust));
    let mut child = launch(&mut c, &ss.job)?;
    wait_ready(&mut child, port).await?;
    ss.children.push(child);
    ss.port = port;
    Ok(())
}

async fn cancellable<T>(
    w: &WarpUsqueManager,
    request_id: Option<&str>,
    future: impl std::future::Future<Output = T>,
) -> Result<T, String> {
    tokio::pin!(future);
    loop {
        w.check_cancelled(request_id)?;
        tokio::select! {
            result = &mut future => return Ok(result),
            _ = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
    }
}

async fn verify_warp(
    w: &WarpUsqueManager,
    request_id: Option<&str>,
    proxy: Option<&str>,
) -> Result<(), String> {
    for attempt in 0..2 {
        w.check_cancelled(request_id)?;
        if cancellable(w, request_id, trace(proxy)).await? == "on" {
            return w.check_cancelled(request_id);
        }
        if attempt == 0 {
            tokio::time::sleep(Duration::from_millis(350)).await;
        }
    }
    w.check_cancelled(request_id)?;
    Err("Cloudflare trace не подтвердил warp=on".into())
}

#[derive(Default)]
struct WarpFilterCleanup {
    original_pid: Option<u32>,
    reloaded: bool,
    backup: Option<Pause>,
}
impl WarpFilterCleanup {
    fn take(ss: &mut Session) -> Self {
        Self { original_pid: ss.warp_original_pid, reloaded: ss.warp_filter_reloaded,
            backup: ss.warp_restore.take() }
    }
}

fn proxy_filter_needs_reload(reloaded: bool, original: Option<u32>, current: Option<u32>) -> bool {
    // When the proxy was verified without a restart, the original child never
    // consumed the lease. Do not disturb it merely because WARP stops.
    current.is_some() && (reloaded || current != original)
}

/// Clean up an exclusion even after a failed restart. Never restart a
/// custom/manual strategy or override a newly selected Exit Node.
async fn restore_proxy_filter(s: &AppState, rev: &mut u32, cleanup: WarpFilterCleanup) -> Result<(), String> {
    let WarpFilterCleanup { original_pid, reloaded, backup } = cleanup;
    let before = match snapshot(s).await {
        Ok(v) => v,
        Err(error) => return match backup {
            Some(p) => p.resume(s, *rev).await,
            None => Err(error),
        },
    };
    if before.state != crate::engine::SupervisorState::Running {
        // A proxy session can outlive the originally running engine. The
        // live status alone no longer contains its strategy; retain the
        // precise pre-WARP run with its original ownership fence.
        if let Some(p) = backup {
            return p.resume(s, *rev).await;
        }
        return Ok(());
    }
    if before.active_custom_args || !proxy_filter_needs_reload(reloaded, original_pid, before.pid) {
        return Ok(());
    }
    // The filter reload itself can return before the engine's first
    // failure is observed. Preserve whichever named strategy was actually
    // running at shutdown (including a later user-selected replacement).
    let reload = reload_filter(s, rev, None).await;
    if let Some(current) = Pause::remember(&before, *rev) {
        match (reload, current.resume(s, *rev).await) {
            (Ok(()), result) => result,
            (Err(error), Ok(())) => {
                // A failed reload may have recovered the engine already,
                // or have been superseded; do not claim clean success.
                Err(error)
            }
            (Err(error), Err(restore)) => Err(format!("{error}; {restore}")),
        }
    } else {
        reload
    }
}

async fn cleanup_session(s: &AppState, rev: &mut u32, mut ss: Session) -> Result<(), String> {
    let filter = WarpFilterCleanup::take(&mut ss);
    if let Some(pause) = ss.stop().await {
        pause.resume(s, *rev).await
    } else {
        // Session::stop has dropped the WARP lease. Rebuild the live filter
        // without the exclusion only if a running child consumed it.
        restore_proxy_filter(s, rev, filter).await
    }
}

#[derive(Debug)]
struct AttemptFailure {
    error: String,
    retry: bool,
}
impl AttemptFailure {
    fn fatal(error: impl Into<String>) -> Self {
        Self {
            error: error.into(),
            retry: false,
        }
    }
    fn after_cleanup(error: String, cleanup: Result<(), String>, retry: bool) -> Self {
        match cleanup {
            Ok(()) => Self { error, retry },
            Err(restore) => Self::fatal(format!("{error}; ошибка восстановления: {restore}")),
        }
    }
}

async fn start_attempt(
    state: &AppState,
    rev: &mut u32,
    w: &WarpUsqueManager,
    prefs: &WarpPrefs,
    transport: WarpTransport,
    ip: Ipv4Addr,
    request_id: Option<&str>,
    install_filter: bool,
    coexist_zapret: bool,
) -> Result<Session, AttemptFailure> {
    w.check_cancelled(request_id)
        .map_err(AttemptFailure::fatal)?;
    let tun = prefs.mode == WarpMode::Tun;
    let port = available(match prefs.mode {
        WarpMode::Tun => 0,
        WarpMode::Http => prefs.http_port,
        WarpMode::Socks5 => prefs.socks_port,
    })
    .map_err(AttemptFailure::fatal)?;
    let baseline = snapshot(state).await.map_err(AttemptFailure::fatal)?;
    let mut ss = Session::new().map_err(AttemptFailure::fatal)?;
    // The lease reserves the precise endpoint for any *future* bypass start.
    // First try SOCKS/HTTP with the running bypass untouched. Only a failed
    // verified connection warrants rebuilding the WinDivert filter.
    ss.lease = Some(acquire_warp(ip, transport).map_err(|e| AttemptFailure::fatal(e.to_string()))?);
    ss.warp_original_pid = baseline.pid;
    ss.warp_restore = Pause::remember(&baseline, *rev);
    if install_filter {
        ss.warp_filter_reloaded = baseline.state == crate::engine::SupervisorState::Running;
        let reload=reload_filter(state,rev,Some(&mut ss)).await;
        ss.warp_restore=Pause::remember(&baseline,*rev);
        if let Err(error)=reload {
            // reload_filter may already have released the failed lease and
            // restored the old engine. Avoid a second unnecessary restart.
            if ss.lease.is_none() {
                ss.warp_filter_reloaded=false;
                ss.warp_original_pid=snapshot(state).await.ok().and_then(|v|v.pid);
            }
            let cleanup=cleanup_session(state,rev,ss).await;
            return Err(AttemptFailure::after_cleanup(error,cleanup,false));
        }
    }
    let local_result = async {
        w.check_cancelled(request_id)?;
        let path = w.config_path();
        cancellable(
            w,
            request_id,
            start_proxy(
                &mut ss,
                &path,
                prefs.mode,
                transport,
                port,
                prefs.team.is_some(),
            ),
        )
        .await??;
        verify_warp(w, request_id, Some(&proxy_url(prefs.mode, port))).await?;
        if !tun && baseline.state == crate::engine::SupervisorState::Running {
            let after=snapshot(state).await?;
            if after.state != crate::engine::SupervisorState::Running ||
                !after.pid.is_some_and(|pid|pid>0) ||
                after.active_strategy != baseline.active_strategy ||
                after.active_custom_args != baseline.active_custom_args {
                return Err("WARP verified, but the original Zapret strategy is no longer running".into());
            }
        }
        if ss.dead() {
            return Err("Процесс WARP завершился".into());
        }
        Ok(())
    }
    .await;
    if let Err(error) = local_result {
        let cleanup = cleanup_session(state, rev, ss).await;
        return Err(AttemptFailure::after_cleanup(
            error,
            cleanup,
            !w.is_cancelled(request_id),
        ));
    }
    if tun {
        // Do not retry a different transport after an actual TUN failure:
        // roll back once and report the routing or privilege error instead.
        let result = async {
            w.check_cancelled(request_id)?;
            let listener = available(0)?;
            if listener == port {
                return Err("Конфликт локальных портов. Повторите запуск".into());
            }
            ss.prepare_tun(state, rev).await?;
            // If proxy preflight's filter reload stopped the engine before
            // prepare_tun sampled it, retain the original named run.
            if !ss.pause.as_ref().is_some_and(Pause::paused) {
                if let Some(original) = ss.warp_restore.take() {
                    ss.pause = Some(original.at_revision(*rev));
                }
            }
            w.check_cancelled(request_id)?;
            // This bypass is the transport selected above, never the H3 IP for H2.
            let cfg = config(socks(port), true, listener, Some(ip), vec![], vec![]);
            ss.sing(state, rev, cfg, true, listener).await?;
            verify_warp(w, request_id, None).await?;
            if coexist_zapret {
                ss.enable_tun_coexist(state,*rev,ip).await?;
                // Check real WARP traffic after restarting the bypass;
                // do not announce a compatible tunnel based on a running PID.
                verify_warp(w, request_id, None).await?;
                verify_warp(w, request_id, Some(&proxy_url(prefs.mode,ss.port))).await?;
            }
            if ss.dead() || blocked(state).await {
                return Err("TUN остановлен или заблокирован Exit Node".into());
            }
            Ok(())
        }
        .await;
        if let Err(error) = result {
            let cleanup = cleanup_session(state, rev, ss).await;
            return Err(AttemptFailure::after_cleanup(error, cleanup, false));
        }
    }
    Ok(ss)
}

fn proxy_filter_attempts(tun: bool) -> &'static [bool] {
    if tun { &[true] } else { &[false, true] }
}

async fn connect_warp(
    state: &AppState,
    rev: &mut u32,
    request_id: Option<&str>,
    coexist_zapret: bool,
) -> Result<(Session, WarpTransport), String> {
    let w = &state.warp_usque;
    w.check_cancelled(request_id)?;
    if w.is_running() {
        return Err("WARP уже запущен".into());
    }
    if binary("usque/usque.exe").is_none() {
        return Err("Нет bin/usque/usque.exe".into());
    }
    let raw = std::fs::read(w.config_path()).map_err(|_| "Проверьте регистрацию WARP")?;
    let value: serde_json::Value =
        serde_json::from_slice(&raw).map_err(|_| "Повреждён config.json WARP")?;
    let prefs = w.inner.lock().prefs.clone();
    if !valid_account_config(&value, prefs.team.is_some()) {
        return Err("Неполный конфиг WARP; проверьте регистрацию".into());
    }
    let tun = prefs.mode == WarpMode::Tun;
    if coexist_zapret && !tun { return Err("Совместимость TUN требует режима TUN".into()); }
    if tun && crate::smart_route::active().await {
        return Err("Stop browser reserve before starting TUN".into());
    }
    if (tun && (state.vpn.active() || blocked(state).await)) || state.vpn.tun() {
        return Err("Конфликт VPN или Exit Node".into());
    }
    if tun && (core().is_none() || !crate::platform::privileges::is_elevated().unwrap_or(false)) {
        return Err("TUN требует sing-box-lx и права администратора".into());
    }
    let mut errors = Vec::new();
    for &install_filter in proxy_filter_attempts(tun && !coexist_zapret) {
        if install_filter && !tun {
            // No reason to disturb a stopped, custom or Exit-Node-paused engine.
            let v=snapshot(state).await?;
            if v.state != crate::engine::SupervisorState::Running || v.active_custom_args ||
                v.active_strategy.is_none() || v.exit_guard.exit_node_active || v.exit_guard.paused ||
                v.exit_guard.resume_pending { break; }
        }
        for transport in [WarpTransport::Quic, WarpTransport::Http2] {
        let label = if transport == WarpTransport::Quic {
            "HTTP/3"
        } else {
            "HTTP/2"
        };
        let Some(ip) = endpoint_v4(&value, transport) else {
            errors.push(format!("{label}: неверный IPv4 endpoint"));
            continue;
        };
        match start_attempt(state, rev, w, &prefs, transport, ip, request_id, install_filter, coexist_zapret).await {
            Ok(ss) => return Ok((ss, transport)),
            Err(failure) => {
                errors.push(format!("{label}: {}", failure.error));
                if !failure.retry { return Err(errors.join("; ")); }
            }
        }
        }
    }
    Err(errors.join("; "))
}

#[tauri::command]
pub async fn warp_usque_start(
    state: tauri::State<'_, AppState>,
    request_id: Option<String>,
    coexist_zapret: Option<bool>,
) -> Result<WarpStatusView, String> {
    let mut rev = state.start_gate.write().await;
    ensure_not_exiting(&state)?;
    let w = &state.warp_usque;
    let _op = w.op.lock().await;
    if request_id
        .as_deref()
        .is_some_and(|id| !valid_request_id(id))
    {
        return Err("Неверный идентификатор WARP".into());
    }
    let result = connect_warp(&state, &mut rev, request_id.as_deref(), coexist_zapret.unwrap_or(false)).await;
    let (ss, transport) = match result {
        Ok(result) => result,
        Err(error) => {
            if !w.is_running() {
                w.inner.lock().last_error = Some(error.clone());
            }
            return Err(error);
        }
    };
    if w.is_cancelled(request_id.as_deref()) {
        let cancel = AttemptFailure::after_cleanup(
            "Запуск WARP отменён".into(),
            cleanup_session(&state, &mut rev, ss).await,
            false,
        );
        w.inner.lock().last_error = Some(cancel.error.clone());
        return Err(cancel.error);
    }
    {
        let mut i = w.inner.lock();
        i.session = Some(ss);
        i.started = Some(Instant::now());
        i.last_error = None;
        i.warp = Some("on".into());
        i.verified_at = Some(Instant::now());
        i.transport = Some(transport);
        i.generation = i.generation.wrapping_add(1);
        i.start_request = request_id;
    }
    Ok(w.view(actual_exit(&state).await))
}
#[tauri::command]
pub async fn warp_usque_stop(
    state: tauri::State<'_, AppState>,
    request_id: Option<String>,
) -> Result<WarpStatusView, String> {
    let w = &state.warp_usque;
    // Register the cancellation before waiting for a start holding start_gate.
    // The request id also prevents a delayed cancel stopping a later session.
    if let Some(id) = request_id.as_deref() {
        w.cancel_start(id)?;
    }
    let mut rev = state.start_gate.write().await;
    ensure_not_exiting(&state)?;
    let other_request = request_id.is_some() && w.inner.lock().start_request != request_id;
    if other_request {
        return Ok(w.view(actual_exit(&state).await));
    }
    let proxy = w.is_running() && !w.tun();
    let filter = w.take_proxy_cleanup();
    let result = if let Some(p) = w.stop().await {
        p.resume(&state, *rev).await
    } else if proxy {
        restore_proxy_filter(&state, &mut rev, filter.unwrap_or_default()).await
    } else {
        Ok(())
    };
    if let Err(error) = result {
        w.inner.lock().last_error = Some(error.clone());
        return Err(error);
    }
    w.inner.lock().last_error = None;
    Ok(w.view(actual_exit(&state).await))
}

#[tauri::command]
pub async fn warp_usque_refresh_trace(
    state: tauri::State<'_, AppState>,
) -> Result<WarpStatusView, String> {
    let w = &state.warp_usque;
    let Ok(_trace) = w.trace_op.try_lock() else {
        return Ok(w.view(actual_exit(&state).await));
    };
    let target = {
        let i = w.inner.lock();
        i.session
            .as_ref()
            .map(|session| (i.generation, i.prefs.mode, session.port))
    };
    if let Some((generation, mode, port)) = target {
        let proxy = proxy_url(mode, port);
        let result = if mode == WarpMode::Tun {
            let (through_tunnel, through_proxy) = tokio::join!(trace(None), trace(Some(&proxy)));
            if through_tunnel == "on" && through_proxy == "on" {
                "on".into()
            } else if through_tunnel == "off" || through_proxy == "off" {
                "off".into()
            } else {
                "unverified".into()
            }
        } else {
            trace(Some(&proxy)).await
        };
        let mut i = w.inner.lock();
        if i.generation == generation && i.session.is_some() {
            i.warp = Some(result);
            i.verified_at = Some(Instant::now());
        }
    }
    Ok(w.view(actual_exit(&state).await))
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
        assert_eq!(trace_warp("warp=unknown\n"), "unverified");
        assert_eq!(trace_warp("warp=off\nwarp=on\n"), "unverified");
    }

    #[test]
    fn v5_config_and_endpoints_match_transport() {
        let v = serde_json::json!({
            "private_key": "test-key-not-a-real-credential",
            "endpoint_pub_key": "fixture-pinned-public-key",
            "endpoint_v4": "192.0.2.1",
            "endpoint_h2_v4": "192.0.2.2",
            "ipv4": "172.16.0.2",
            "ipv6": "2001:db8::2",
        });
        assert!(valid_warp_config(&v));
        assert!(!valid_account_config(&v, true));
        assert!(valid_account_config(&v, false));
        let mut team_v = v.clone();
        team_v["access_token"] = "fixture-not-real".into();
        team_v["id"] = "fixture-device".into();
        assert!(valid_account_config(&team_v, true));
        assert_eq!(
            endpoint_v4(&v, WarpTransport::Quic),
            Some("192.0.2.1".parse().unwrap())
        );
        assert_eq!(
            endpoint_v4(&v, WarpTransport::Http2),
            Some("192.0.2.2".parse().unwrap())
        );
        let mut v = v;
        v["endpoint_h2_v4"] = "".into();
        assert_eq!(
            endpoint_v4(&v, WarpTransport::Http2),
            Some("162.159.198.2".parse().unwrap())
        );
        v["endpoint_h2_v4"] = "127.0.0.1".into();
        assert!(endpoint_v4(&v, WarpTransport::Http2).is_none());
        assert!(
            valid_warp_config(&v),
            "H3 remains usable when H2 is invalid"
        );
        v["endpoint_pub_key"] = "".into();
        assert!(!valid_warp_config(&v), "no unpinned WARP sessions");
        assert!(valid_masque(&v), "shared VPN import validation unchanged");
    }

    #[test]
    fn proxy_arguments_use_only_local_listener_and_pinned_transport() {
        for mode in [WarpMode::Socks5, WarpMode::Tun, WarpMode::Http] {
            for transport in [WarpTransport::Quic, WarpTransport::Http2] {
                let args = usque_args(mode, transport, 1081, false);
                assert_eq!(
                    args[0],
                    if mode == WarpMode::Http {
                        "http-proxy"
                    } else {
                        "socks"
                    }
                );
                assert_eq!(&args[1..7], &["-b", "127.0.0.1", "-p", "1081", "-P", "443"]);
                assert_eq!(
                    args.iter().any(|a| a == "--http2"),
                    transport == WarpTransport::Http2
                );
                assert!(args.contains(&"--always-reconnect".into()));
                assert!(!args
                    .iter()
                    .any(|a| a.contains("insecure") || a.contains("local-dns")));
            }
        }
        assert_eq!(proxy_url(WarpMode::Tun, 1081), "socks5h://127.0.0.1:1081");
    }

    #[test]
    fn working_proxy_does_not_reload_unchanged_bypass_on_stop() {
        assert_eq!(proxy_filter_attempts(false), &[false,true]);
        assert_eq!(proxy_filter_attempts(true), &[true]);
        assert!(!proxy_filter_needs_reload(false, Some(21), Some(21)));
        assert!(!proxy_filter_needs_reload(false, None, None));
        assert!(proxy_filter_needs_reload(true, Some(21), Some(42)));
        assert!(proxy_filter_needs_reload(false, Some(21), Some(42)));
        assert!(proxy_filter_needs_reload(false, None, Some(42)));
        assert!(!proxy_filter_needs_reload(true, Some(21), None));
    }

    #[test]
    fn fallback_requires_successful_cleanup_and_pre_tun_failure() {
        assert!(AttemptFailure::after_cleanup("H3 not verified".into(), Ok(()), true).retry);
        let failed = AttemptFailure::after_cleanup(
            "H3 not verified".into(),
            Err("restore failed".into()),
            true,
        );
        assert!(!failed.retry);
        assert!(failed.error.contains("restore failed"));
        assert!(!AttemptFailure::after_cleanup("TUN failed".into(), Ok(()), false).retry);
    }

    #[tokio::test]
    async fn cancellation_is_request_scoped_and_interrupts_local_wait() {
        // Construct the manager with no data files and no live processes.
        let w = WarpUsqueManager {
            inner: Mutex::new(Inner {
                prefs: WarpPrefs::default(),
                session: None,
                started: None,
                last_error: None,
                warp: None,
                verified_at: None,
                generation: 0,
                transport: None,
                start_request: None,
            }),
            op: tokio::sync::Mutex::new(()),
            trace_op: tokio::sync::Mutex::new(()),
            cancelled: Mutex::new(std::collections::VecDeque::new()),
        };
        w.cancel_start("before-start").unwrap();
        assert!(w.check_cancelled(Some("before-start")).is_err());
        assert!(w.check_cancelled(Some("next")).is_ok());
        assert!(w.cancel_start("invalid id").is_err());
        let (result, ()) = tokio::join!(
            tokio::time::timeout(
                Duration::from_secs(2),
                cancellable(&w, Some("next"), std::future::pending::<()>())
            ),
            async {
                tokio::time::sleep(Duration::from_millis(10)).await;
                w.cancel_start("next").unwrap();
            }
        );
        assert!(result.unwrap().is_err());
        assert!(w.check_cancelled(Some("later")).is_ok());
    }

    #[test]
    fn zero_trust_names_and_files_are_isolated() {
        for team in ["team-1", "x", "0"] {
            assert!(valid_team(team));
        }
        for team in ["", "-bad", "bad-", "../x", "a.b", "HTTPS", "a/b", "a:b"] {
            assert!(!valid_team(team));
        }
        let root = Path::new("warp");
        assert_eq!(account_path(root, None, false), root.join("config.json"));
        assert_eq!(
            account_path(root, Some("team-1"), false),
            root.join("config-zt-team-1.json")
        );
        assert_eq!(
            account_path(root, Some("team-1"), true),
            root.join("pending-zt-team-1.json")
        );
        assert_ne!(
            account_path(root, Some("team-2"), false),
            account_path(root, Some("team-1"), false)
        );
        for mode in [WarpMode::Socks5, WarpMode::Tun, WarpMode::Http] {
            for transport in [WarpTransport::Quic, WarpTransport::Http2] {
                let args = usque_args(mode, transport, 1081, true);
                assert!(args
                    .windows(2)
                    .any(|p| p[0] == "-s" && p[1] == "zt-masque.cloudflareclient.com"));
                assert!(!args.iter().any(|a| a.contains("insecure")));
            }
        }
    }

    #[test]
    fn zero_trust_token_validation_never_echoes_secrets() {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
        let jwt = |claims: &str| {
            format!(
                "{}.{}.c2ln",
                URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256"}"#),
                URL_SAFE_NO_PAD.encode(claims)
            )
        };
        let token = jwt(r#"{"iss":"https://team-1.cloudflareaccess.com","exp":4102444800}"#);
        assert_eq!(team_token(&token, "team-1").unwrap(), token);
        assert_eq!(team_token(&format!("token={token}"), "team-1").unwrap(), token);
        assert_eq!(
            team_token(
                &format!("com.cloudflare.warp://team-1/auth?token={token}"),
                "team-1"
            )
            .unwrap(),
            token
        );
        assert_eq!(team_token(&format!("com.cloudflare.warp://team-1.cloudflareaccess.com/auth?token={token}"), "team-1").unwrap(), token);
        for callback in [
            format!("com.cloudflare.warp://team-2.cloudflareaccess.com/auth?token={token}"),
            format!("com.cloudflare.warp://team-1.cloudflareaccess.com/other?token={token}"),
            format!("com.cloudflare.warp://wrong@team-1.cloudflareaccess.com/auth?token={token}"),
            format!("com.cloudflare.warp://team-1.cloudflareaccess.com:123/auth?token={token}"),
        ] {
            let error = team_token(&callback, "team-1").unwrap_err();
            assert!(!error.contains(&token));
        }
        assert_eq!(team_token(&token, "team-2").unwrap_err(), "WARP_TOKEN_WRONG_ORG");
        let expired = jwt(r#"{"exp":1}"#);
        assert_eq!(team_token(&expired, "team-1").unwrap_err(), "WARP_TOKEN_EXPIRED");
        assert!(team_token(
            &format!("com.cloudflare.warp://a/?token={token}&token={token}"),
            "team-1"
        )
        .is_err());
        for malformed in [
            "secret",
            "https://example.com/?token=secret",
            "a.b.c",
            "a;b.c.d",
        ] {
            let error = team_token(malformed, "team-1").unwrap_err();
            assert!(!error.contains(malformed));
        }
    }

    #[test]
    fn prefs_roundtrip_defaults() {
        let prefs: WarpPrefs = serde_json::from_str("{}").unwrap();
        assert_eq!(prefs.mode, WarpMode::Socks5);
        assert_eq!(prefs.team, None);
        assert_eq!(prefs.socks_port, 1080);
        assert_eq!(prefs.http_port, 8000);
    }
}

// Browser-only reserve: a dedicated SOCKS sidecar, no filter reload, lease,
// system proxy, TUN, registration or change to the user's normal session.
#[derive(Clone)]
pub(crate) struct SmartWarpAccount {
    path: PathBuf,
    zero_trust: bool,
}
impl WarpUsqueManager {
    pub(crate) fn smart_account(&self) -> Result<SmartWarpAccount, String> {
        let team = self.inner.lock().prefs.team.clone();
        let path = account_path(&warp_dir(), team.as_deref(), false);
        if !read_registered(&path, team.is_some()) {
            return Err("Register WARP before enabling browser reserve".into());
        }
        Ok(SmartWarpAccount { path, zero_trust: team.is_some() })
    }
}
pub(crate) async fn smart_proxy_session(account: &SmartWarpAccount) -> Result<Session, String> {
    if !read_registered(&account.path, account.zero_trust) {
        return Err("Selected WARP account is not registered".into());
    }
    for transport in [WarpTransport::Quic, WarpTransport::Http2] {
        let mut ss = Session::new()?;
        let port = available(0)?;
        let result = tokio::time::timeout(Duration::from_secs(8), async {
            start_proxy(&mut ss, &account.path, WarpMode::Socks5, transport, port, account.zero_trust).await?;
            if trace(Some(&proxy_url(WarpMode::Socks5, port))).await != "on" || ss.dead() {
                return Err("WARP verification failed".to_string());
            }
            Ok(())
        }).await;
        if matches!(result, Ok(Ok(()))) { return Ok(ss); }
        // Own job only; the working engine and normal WARP are untouched.
        let _ = ss.stop().await;
    }
    Err("WARP reserve not reachable".into())
}
