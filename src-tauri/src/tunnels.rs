use crate::{
    commands::{live_probe_status, AppState},
    engine::SupervisorState,
    platform::job_object::JobObject,
};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::process::{Child, Command};

pub fn binary(name: &str) -> Option<PathBuf> {
    let root = std::env::current_exe().ok()?.parent()?.to_owned();
    let path = root.join("bin").join(name);
    if path.is_file() {
        return Some(path);
    }
    if cfg!(debug_assertions) {
        let dev = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()?
            .join("bin")
            .join(name);
        if dev.is_file() {
            return Some(dev);
        }
    }
    None
}

pub fn command(exe: &Path) -> Command {
    let mut c = Command::new(exe);
    #[cfg(windows)]
    c.creation_flags(0x08000000);
    c.current_dir(exe.parent().unwrap())
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    c
}

pub fn launch(c: &mut Command, job: &JobObject) -> Result<Child, String> {
    let child = c.spawn().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    job.assign_raw_handle(child.raw_handle().ok_or("Нет дескриптора процесса")?)
        .map_err(|e| e.to_string())?;
    #[cfg(not(windows))]
    job.assign_pid(child.id().ok_or("Нет PID")?)
        .map_err(|e| e.to_string())?;
    Ok(child)
}

pub async fn wait_ready(child: &mut Child, port: u16) -> Result<(), String> {
    for _ in 0..100 {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            return Err("Ядро завершилось при запуске".into());
        }
        if port != 0
            && tokio::time::timeout(
                Duration::from_millis(150),
                tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)),
            )
            .await
            .is_ok_and(|r| r.is_ok())
        {
            tokio::time::sleep(Duration::from_millis(150)).await;
            if child.try_wait().map_err(|e| e.to_string())?.is_none() {
                return Ok(());
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("Таймаут подключения".into())
}
pub fn available(port: u16) -> Result<u16, String> {
    let s = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
        .map_err(|_| format!("Порт {port} занят"))?;
    Ok(s.local_addr().map_err(|e| e.to_string())?.port())
}

pub async fn snapshot(s: &AppState) -> Result<crate::engine::supervisor::SupervisorStatus, String> {
    let b = s.backend.read().clone();
    tokio::time::timeout(Duration::from_secs(3), live_probe_status(&b))
        .await
        .map_err(|_| "Таймаут службы")?
}
pub async fn actual_exit(s: &AppState) -> bool {
    snapshot(s)
        .await
        .is_ok_and(|v| v.exit_guard.exit_node_active)
}
pub async fn blocked(s: &AppState) -> bool {
    snapshot(s)
        .await
        .map(|v| {
            v.exit_guard.exit_node_active
                || v.exit_guard.last_error.is_some()
                || v.exit_guard.paused
                || v.exit_guard.resume_pending
        })
        .unwrap_or(true)
}

pub struct Pause {
    strategy: Option<String>,
    revision: u32,
    attempts: u8,
    reload_live: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum ResumeDecision {
    Release,
    Defer,
    Start,
}

fn resume_decision(
    owned: bool,
    state: SupervisorState,
    pid: Option<u32>,
    custom: bool,
    blocked: bool,
) -> ResumeDecision {
    if !owned || (state == SupervisorState::Running && pid.is_some_and(|p| p > 0)) {
        ResumeDecision::Release
    } else if blocked || matches!(state, SupervisorState::Starting | SupervisorState::Stopping) {
        ResumeDecision::Defer
    } else if matches!(state, SupervisorState::Stopped | SupervisorState::Error)
        && pid.is_none() && !custom
    {
        ResumeDecision::Start
    } else {
        ResumeDecision::Defer
    }
}
pub async fn pause(s: &AppState, rev: &mut u32) -> Result<Pause, String> {
    if !crate::platform::privileges::is_elevated().unwrap_or(false) {
        return Err("Для TUN запустите GUI от администратора".into());
    }
    let v = snapshot(s).await?;
    if v.exit_guard.exit_node_active
        || v.exit_guard.last_error.is_some()
        || v.exit_guard.paused
        || v.exit_guard.resume_pending
    {
        return Err("Exit Node активен или состояние неизвестно".into());
    }
    let strategy=match v.state{
 SupervisorState::Stopped=>None,
 SupervisorState::Running if !v.active_custom_args=>{
 let id=v.active_strategy.ok_or("Нет стратегии для восстановления")?;
 let b=s.backend.read().clone();
 b.stop().await?;
 Some(id)
 },
 _=>return Err("Сначала остановите zapret2 вручную (переходное состояние или пользовательские аргументы)".into())
 };
    *rev = rev.wrapping_add(1);
    Ok(Pause {
        strategy,
        revision: *rev,
        attempts: 0,
        reload_live: false,
    })
}
impl Pause {
    pub fn paused(&self) -> bool {
        self.strategy.is_some() && !self.reload_live
    }

    pub fn remember(v: &crate::engine::supervisor::SupervisorStatus, revision: u32) -> Option<Self> {
        if !v.pid.is_some_and(|pid| pid > 0) { return None; }
        Self::remember_named(v.state, v.active_custom_args, v.active_strategy.clone(), revision)
    }

    fn remember_named(state: SupervisorState, custom: bool, strategy: Option<String>, revision: u32) -> Option<Self> {
        if state != SupervisorState::Running || custom {
            return None;
        }
        Some(Self { strategy: Some(strategy?), revision, attempts: 0, reload_live: false })
    }

    pub fn at_revision(mut self, revision: u32) -> Self {
        self.revision = revision;
        self
    }

    fn defer(mut self, s: &AppState, reason: &str, count: bool) -> Result<(), String> {
        if count {
            self.attempts = self.attempts.saturating_add(1);
        }
        if self.attempts < 3 {
            let mut pending = s.vpn.pending.lock();
            // Never replace another pending restoration; its owner may
            // represent a newer explicit action. Monitor takes its own token.
            if pending.is_none() { *pending = Some(self); }
            Err(format!("Zapret restoration deferred: {reason}"))
        } else {
            Err(format!("Zapret restoration failed: {reason}"))
        }
    }

    pub async fn resume(mut self, s: &AppState, revision: u32) -> Result<(), String> {
        // A coexisting strategy carries the old TUN filter. Once the owned
        // TUN is gone, rebuild the currently selected named strategy, even
        // if the user changed presets. Never start a manually stopped engine.
        if self.reload_live && !s.vpn.tun() && !s.warp_usque.tun() {
            let v=match snapshot(s).await {
                Ok(v)=>v,
                Err(error)=>return self.defer(s,&error,true),
            };
            self.reload_live=false;
            if v.state==SupervisorState::Running && !v.active_custom_args &&
                v.pid.is_some_and(|p|p>0) && !v.exit_guard.exit_node_active &&
                v.exit_guard.last_error.is_none() && !v.exit_guard.paused && !v.exit_guard.resume_pending {
                let current=Pause::remember(&v,revision).ok_or("Missing live strategy for TUN cleanup")?;
                let id=current.strategy.clone().ok_or("Missing live strategy")?;
                let b=s.backend.read().clone();
                if let Err(error)=b.stop().await { return current.defer(s,&error,true); }
                if let Err(error)=b.start(Some(id.clone()),None).await { return current.defer(s,&error,true); }
                if let Err(error)=await_named_engine(s,&id).await { return current.defer(s,&error,true); }
                return Ok(());
            }
        }
        if self.revision != revision || self.strategy.is_none() {
            return Ok(());
        }
        // Never start against another active tunnel, including one created
        // while this restoration was pending.
        if s.vpn.tun() || s.warp_usque.tun() {
            return self.defer(s, "another TUN is active", false);
        }
        // One authoritative snapshot; a transient IPC failure must not
        // consume the only remembered strategy.
        let v = match snapshot(s).await {
            Ok(v) => v,
            Err(error) => return self.defer(s, &error, true),
        };
        let guarded = v.exit_guard.exit_node_active || v.exit_guard.last_error.is_some()
            || v.exit_guard.paused || v.exit_guard.resume_pending;
        match resume_decision(true, v.state, v.pid, v.active_custom_args, guarded) {
            ResumeDecision::Release => Ok(()),
            ResumeDecision::Defer => {
                let transient = matches!(v.state, SupervisorState::Starting | SupervisorState::Stopping);
                self.defer(s, "engine or Exit Node is not ready", !guarded && !transient)
            },
            ResumeDecision::Start => {
                let b = s.backend.read().clone();
                if let Err(error) = b.start(self.strategy.clone(), None).await {
                    if error.contains("ADMIN_REQUIRED") { return Err("Zapret restoration failed: administrator rights required".into()); }
                    return self.defer(s, &error, true);
                }
                // A successful RPC alone is insufficient: the engine can
                // exit immediately, or enter its own recovery worker.
                match snapshot(s).await {
                    Ok(current) if current.state == SupervisorState::Running && current.pid.is_some_and(|pid| pid > 0) => {
                        if !current.active_custom_args && current.active_strategy == self.strategy { Ok(()) }
                        else { Err("Zapret restoration superseded by another live strategy".into()) }
                    },
                    Ok(_) => self.defer(s, "engine did not report running", true),
                    Err(error) => self.defer(s, &error, true),
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn restoration_does_not_consume_owned_pause_on_transient_states() {
    use ResumeDecision::*;
    let backup = Pause::remember_named(SupervisorState::Running, false, Some("EXP1".into()), 7).unwrap();
    // Regression: a proxy's original engine can die before WARP stops.
    // The stop-time snapshot is Stopped and has no strategy, but the
    // original named preset remains available only at its owned revision.
    assert_eq!(backup.strategy.as_deref(), Some("EXP1"));
    assert_eq!(resume_decision(backup.revision == 7, SupervisorState::Stopped, None, false, false), Start);
    assert_eq!(resume_decision(backup.revision == 8, SupervisorState::Stopped, None, false, false), Release);
    assert!(Pause::remember_named(SupervisorState::Stopped, false, None, 7).is_none());
    assert!(Pause::remember_named(SupervisorState::Running, true, Some("custom".into()), 7).is_none());

    assert_eq!(resume_decision(true, SupervisorState::Stopped, None, false, false), Start);
    assert_eq!(resume_decision(true, SupervisorState::Error, None, false, false), Start);
    assert_eq!(resume_decision(true, SupervisorState::Starting, None, false, false), Defer);
    assert_eq!(resume_decision(true, SupervisorState::Stopping, Some(1), false, false), Defer);
    assert_eq!(resume_decision(true, SupervisorState::Error, Some(1), false, false), Defer);
    assert_eq!(resume_decision(true, SupervisorState::Stopped, None, false, true), Defer);
    assert_eq!(resume_decision(true, SupervisorState::Stopped, None, true, false), Defer);
    assert_eq!(resume_decision(true, SupervisorState::Running, Some(1), false, false), Release);
    assert_eq!(resume_decision(true, SupervisorState::Running, None, false, false), Defer);
    assert_eq!(resume_decision(false, SupervisorState::Stopped, None, false, false), Release);
}

use serde_json::{json, Value};
pub fn core() -> Option<PathBuf> {
    binary("sing-box/sing-box-1.14.11-lx.61-windows-amd64/sing-box.exe")
}
#[cfg(windows)]
#[link(name = "vpn_guard", kind = "static")]
#[link(name = "fwpuclnt")]
#[link(name = "iphlpapi")]
extern "C" {
    fn vpn_guard_open(handle: *mut usize, endpoint: u32, engine: u32) -> u32;
    fn vpn_guard_close(handle: usize);
}

#[cfg(windows)]
pub fn guard_worker() {
    use std::io::{Read, Write};
    let mut request = [0; 5];
    let mut input = std::io::stdin().lock();
    if input.read_exact(&mut request).is_err() || !(1..=3).contains(&request[4]) {
        return;
    }
    let endpoint = u32::from_be_bytes(request[..4].try_into().unwrap());
    let mut handle = 0;
    let status = unsafe { vpn_guard_open(&mut handle, endpoint, request[4] as u32) };
    let mut out = std::io::stdout().lock();
    if writeln!(out, "WFP={status}")
        .and_then(|_| out.flush())
        .is_ok()
        && status == 0
    {
        // EOF without a normal shutdown byte means the owner disappeared.
        if input.read_exact(&mut [0]).is_err() && endpoint != 0 {
            std::thread::sleep(Duration::from_secs(if cfg!(test) { 8 } else { 60 }));
        }
    }
    if status == 0 {
        unsafe { vpn_guard_close(handle) }
    }
}

#[cfg(all(test, windows))]
#[test]
#[ignore]
fn guard_subprocess() {
    guard_worker();
}

// A second independent session keeps filtering if the worker itself fails.
#[cfg(windows)]
struct LocalFilter(usize);
#[cfg(windows)]
impl Drop for LocalFilter {
    fn drop(&mut self) {
        unsafe { vpn_guard_close(self.0) }
    }
}
struct Guard(std::process::Child);
impl Drop for Guard {
    fn drop(&mut self) {
        use std::io::Write;
        if let Some(mut pipe) = self.0.stdin.take() {
            let _ = pipe.write_all(&[1]);
        }
        for _ in 0..50 {
            if matches!(self.0.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub struct Session {
    guard: Option<Guard>,
    #[cfg(windows)]
    local_filter: Option<LocalFilter>,
    pub protected: bool,
    pub lease: Option<std::fs::File>,
    pub coexist_lease: Option<std::fs::File>,
    pub children: Vec<Child>,
    pub(crate) job: JobObject,
    pub pause: Option<Pause>,
    pub warp_restore: Option<Pause>,
    // Used to avoid restarting a live bypass that never acquired the new filter.
    pub warp_original_pid: Option<u32>,
    pub warp_filter_reloaded: bool,
    pub port: u16,
}
impl Session {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            guard: None,
            #[cfg(windows)]
            local_filter: None,
            protected: false,
            lease: None,
            coexist_lease: None,
            children: vec![],
            job: JobObject::create().map_err(|e| e.to_string())?,
            pause: None,
            warp_restore: None,
            warp_original_pid: None,
            warp_filter_reloaded: false,
            port: 0,
        })
    }
    pub fn guard(
        &mut self,
        endpoint: Option<std::net::Ipv4Addr>,
        engine: &str,
    ) -> Result<(), String> {
        use std::io::{BufRead, Write};
        let id = match engine {
            "sing" => 1,
            "xray" => 2,
            "tun2proxy" => 3,
            _ => return Err("TUN".into()),
        };
        if endpoint.is_some_and(|ip| ip.is_unspecified()) {
            return Err("Укажите IPv4 сервера".into());
        }
        let mut cmd =
            std::process::Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        if cfg!(test) {
            cmd.args([
                "--exact",
                "tunnels::guard_subprocess",
                "--ignored",
                "--nocapture",
            ]);
        } else {
            cmd.arg("--vpn-guard");
        }
        let mut guard = Guard(
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .map_err(|e| e.to_string())?,
        );
        let mut request = endpoint
            .unwrap_or(std::net::Ipv4Addr::UNSPECIFIED)
            .octets()
            .to_vec();
        request.push(id);
        guard
            .0
            .stdin
            .as_mut()
            .unwrap()
            .write_all(&request)
            .map_err(|e| e.to_string())?;
        let reader = std::io::BufReader::new(guard.0.stdout.take().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in reader.lines().map_while(Result::ok) {
                if let Some((_, code)) = line.split_once("WFP=") {
                    let _ = tx.send(code.to_owned());
                    break;
                }
            }
        });
        let code = rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| "Нет ответа от защиты WFP")?;
        if code != "0" {
            return Err(format!("Windows Filtering Platform: {code}"));
        }
        #[cfg(windows)]
        {
            let mut handle = 0;
            let status = unsafe {
                vpn_guard_open(
                    &mut handle,
                    endpoint.map(u32::from).unwrap_or_default(),
                    id as u32,
                )
            };
            if status != 0 {
                return Err(format!("Windows Filtering Platform: {status:#x}"));
            }
            self.local_filter = Some(LocalFilter(handle));
        }
        self.guard = Some(guard);
        self.protected = endpoint.is_some();
        Ok(())
    }
    #[cfg(test)]
    pub fn simulate_owner_loss(&mut self) {
        #[cfg(windows)]
        self.local_filter.take();
        self.guard.as_mut().unwrap().0.stdin.take();
    }
    pub fn dead(&mut self) -> bool {
        self.guard
            .as_mut()
            .is_some_and(|g| !matches!(g.0.try_wait(), Ok(None)))
            || self
                .children
                .iter_mut()
                .any(|c| !matches!(c.try_wait(), Ok(None)))
    }
    pub async fn stop(mut self) -> Option<Pause> {
        let _ = self.job.terminate(1);
        for c in &mut self.children {
            let _ = tokio::time::timeout(Duration::from_secs(2), c.kill()).await;
        }
        self.pause.take()
    }
    pub async fn usque(&mut self, path: &Path, port: u16, http: bool) -> Result<(), String> {
        let exe = binary("usque/usque.exe").ok_or("Нет bin/usque/usque.exe")?;
        let mut c = command(&exe);
        c.arg("-c").arg(path).args([
            if http { "http-proxy" } else { "socks" },
            "-b",
            "127.0.0.1",
            "-p",
            &port.to_string(),
        ]);
        let mut child = launch(&mut c, &self.job)?;
        wait_ready(&mut child, port).await?;
        self.children.push(child);
        self.port = port;
        Ok(())
    }
    pub async fn prepare_tun(&mut self, s: &AppState, rev: &mut u32) -> Result<(), String> {
        if self.pause.is_some() {
            return Ok(());
        }
        if !crate::platform::privileges::is_elevated().unwrap_or(false) || blocked(s).await {
            return Err("Проверьте права администратора и Exit Node".into());
        }
        // Only VPN can enter here with an existing WARP TUN. Transfer its
        // pause token so stopping VPN restores the original strategy.
        if s.warp_usque.tun() {
            if s.warp_usque.coexisting() {
                return Err("Сначала отключите совместимый WARP TUN".into());
            }
            self.pause = s.warp_usque.stop().await;
        }
        self.lease = Some(
            crate::engine::tunnel_guard::acquire("tun.lock", None).map_err(|e| e.to_string())?,
        );
        if self.pause.is_none() {
            self.pause = Some(pause(s, rev).await?)
        }
        Ok(())
    }
    pub fn coexisting(&self) -> bool { self.coexist_lease.is_some() }

    /// The original engine is paused during TUN creation. Resume only once the
    /// exact virtual interface and pinned server are available for the filter.
    pub async fn enable_tun_coexist(&mut self, s:&AppState, revision:u32,
        endpoint:std::net::Ipv4Addr) -> Result<(),String> {
        if blocked(s).await { return Err("Exit Node / supervisor conflict".into()); }
        let pause=self.pause.as_mut().ok_or("No owned TUN session")?;
        if pause.revision!=revision { return Err("TUN ownership changed".into()); }
        self.coexist_lease=Some(crate::engine::tunnel_guard::acquire_tun_coexist(endpoint)
            .map_err(|e|format!("TUN coexistence: {e}"))?);
        pause.reload_live=true;
        if let Some(id)=pause.strategy.clone() {
            let b=s.backend.read().clone();
            b.start(Some(id.clone()),None).await?;
            await_named_engine(s,&id).await?;
        }
        if blocked(s).await || !crate::engine::tunnel_guard::tun_coexist_ready() {
            return Err("TUN coexistence became invalid".into());
        }
        Ok(())
    }

    pub async fn sing(
        &mut self,
        s: &AppState,
        rev: &mut u32,
        config: Value,
        tun: bool,
        port: u16,
    ) -> Result<(), String> {
        let exe = core().ok_or("Нет sing-box-lx в bin/sing-box")?;
        // Never write a generated runtime config (including credentials) to disk.
        use tokio::io::AsyncWriteExt;
        let local_tun = tun && config["inbounds"][1]["type"] == "tun";
        let bytes = serde_json::to_vec(&config).map_err(|e| e.to_string())?;
        for action in ["check", "run"] {
            if tun && action == "run" {
                self.prepare_tun(s, rev).await?;
                if blocked(s).await {
                    return Err("TUN заблокирован Exit Node или нет связи со службой".into());
                }
            }
            let mut c = command(&exe);
            c.args([action, "-c", "stdin"]).stdin(Stdio::piped());
            let mut child = launch(&mut c, &self.job)?;
            child
                .stdin
                .take()
                .ok_or("stdin")?
                .write_all(&bytes)
                .await
                .map_err(|e| e.to_string())?;
            if action == "check" {
                if !tokio::time::timeout(Duration::from_secs(8), child.wait())
                    .await
                    .map_err(|_| "Таймаут проверки")?
                    .map_err(|e| e.to_string())?
                    .success()
                {
                    return Err("sing-box check отклонил параметры профиля".into());
                }
            } else {
                wait_ready(&mut child, port).await?;
                self.children.push(child);
                if local_tun {
                    crate::vpn::network::wait_interface("Zapret2Tunnel").await?;
                }
                if tun && blocked(s).await {
                    return Err("TUN остановлен из-за Exit Node".into());
                }
            }
        }
        self.port = port;
        Ok(())
    }
}

pub fn socks(port: u16) -> Value {
    json!({"type":"socks","server":"127.0.0.1","server_port":port,"version":"5"})
}
pub fn config(
    mut node: Value,
    tun: bool,
    port: u16,
    bypass: Option<std::net::Ipv4Addr>,
    domains: Vec<String>,
    processes: Vec<String>,
) -> Value {
    node["tag"] = json!("vpn");
    let mut out = json!({"inbounds":[{"type":"mixed","listen":"127.0.0.1","listen_port":port}],"outbounds":[{"type":"direct","tag":"direct"}],"route":{"final":"vpn","auto_detect_interface":true,"rules":[{"action":"sniff"}]}});
    if node["type"] == "wireguard" {
        out["endpoints"] = json!([node])
    } else {
        out["outbounds"].as_array_mut().unwrap().push(node)
    }
    let rules = out["route"]["rules"].as_array_mut().unwrap();
    if tun {
        rules.push(json!({"protocol":"dns","action":"hijack-dns"}));
    }
    if !domains.is_empty() {
        rules.push(json!({"domain_suffix":domains,"outbound":"direct"}))
    }
    if !processes.is_empty() {
        rules.push(json!({"process_name":processes,"outbound":"direct"}))
    }
    if tun {
        let mut inbound = json!({"type":"tun","interface_name":"Zapret2Tunnel","address":["172.29.254.1/30","fdfe:dcba:9876::1/126"],"auto_route":true,"strict_route":true,"stack":"mixed"});
        if let Some(ip) = bypass {
            inbound["route_exclude_address"] = json!([format!("{ip}/32")])
        }
        out["inbounds"].as_array_mut().unwrap().push(inbound);
        out["dns"] = json!({"servers":[{"type":"https","tag":"secure","server":"1.1.1.1","detour":"vpn"},{"type":"local","tag":"bootstrap"}],"final":"secure"});
        out["route"]["default_domain_resolver"] = json!("bootstrap");
    }
    out
}

fn named_engine_running(v: &crate::engine::supervisor::SupervisorStatus, id: &str) -> bool {
    v.state == SupervisorState::Running && !v.active_custom_args &&
        v.active_strategy.as_deref() == Some(id) && v.pid.is_some_and(|p| p > 0) &&
        !v.exit_guard.exit_node_active && v.exit_guard.last_error.is_none() && !v.exit_guard.paused && !v.exit_guard.resume_pending
}

/// A successful start IPC can precede a child exit. Require a stable PID from two
/// fresh reads before certifying that WARP and the requested bypass coexist.
async fn await_named_engine(s: &AppState, id: &str) -> Result<(), String> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut previous = None;
        loop {
            let v = snapshot(s).await?;
            if named_engine_running(&v,id) {
                if previous == v.pid { return Ok(()); }
                previous=v.pid;
            } else {
                if v.exit_guard.exit_node_active || v.exit_guard.last_error.is_some() || v.exit_guard.paused || v.exit_guard.resume_pending {
                    return Err("Zapret start superseded by Exit Node".to_owned());
                }
                previous=None;
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
    }).await.map_err(|_| "Zapret did not stay running after filter reload".to_owned())?
}

// Rebuild the live WinDivert filter only for a named, reproducible strategy.
pub async fn reload_filter(
    s: &AppState,
    rev: &mut u32,
    installing: Option<&mut Session>,
) -> Result<(), String> {
    let v = snapshot(s).await?;
    if v.state == SupervisorState::Stopped || v.exit_guard.exit_node_active || v.exit_guard.paused {
        return Ok(());
    }
    if v.state != SupervisorState::Running || v.active_custom_args {
        return Err("Сначала остановите пользовательский запуск zapret2".into());
    }
    let id = v.active_strategy.ok_or("Нет стратегии")?;
    let b = s.backend.read().clone();
    *rev = rev.wrapping_add(1);
    b.stop().await?;
    let start = match b.start(Some(id.clone()), None).await {
        Ok(()) => await_named_engine(s,&id).await,
        Err(error) => Err(error),
    };
    if let Err(error) = start {
        // A combined filter can be rejected, for example when the original
        // preset already points at an external raw filter. Restore it alone.
        if let Some(session) = installing {
            drop(session.lease.take());
            let current = snapshot(s).await?;
            if matches!(
                current.state,
                SupervisorState::Stopped | SupervisorState::Error
            ) && !current.exit_guard.exit_node_active
                && !current.exit_guard.paused
                && !current.exit_guard.resume_pending
            {
                b.start(Some(id.clone()), None).await.map_err(|restore| {
                    format!("{error}. Не удалось восстановить стратегию: {restore}")
                })?;
                await_named_engine(s,&id).await.map_err(|restore| format!("{error}; Zapret rollback: {restore}"))?;
            }
        }
        return Err(error);
    }
    Ok(())
}
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "requires local sing-box-lx"]
    async fn local_job_cleanup() {
        use tokio::io::AsyncWriteExt;
        let port = available(0).unwrap();
        let cfg = config(json!({"type":"direct"}), false, port, None, vec![], vec![]);
        let job = JobObject::create().unwrap();
        let mut c = command(&core().unwrap());
        c.args(["run", "-c", "stdin"]).stdin(Stdio::piped());
        let mut child = launch(&mut c, &job).unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(cfg.to_string().as_bytes())
            .await
            .unwrap();
        wait_ready(&mut child, port).await.unwrap();
        drop(job);
        tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(
            tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
                .await
                .is_err()
        );
    }
}
