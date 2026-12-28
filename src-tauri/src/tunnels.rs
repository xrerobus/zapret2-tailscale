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
pub async fn actual_exit(s:&AppState)->bool{snapshot(s).await.is_ok_and(|v|v.exit_guard.exit_node_active)}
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
    })
}
impl Pause {
    pub fn paused(&self) -> bool {
        self.strategy.is_some()
    }
    pub async fn resume(self, s: &AppState, revision: u32) -> Result<(), String> {
        if self.revision!=revision || self.strategy.is_none(){return Ok(())}
        if blocked(s).await { *s.vpn.pending.lock()=Some(self);return Ok(()) }
        if snapshot(s).await?.state==SupervisorState::Stopped {let b=s.backend.read().clone();b.start(self.strategy,None).await?;}
        Ok(())
    }
}
use serde_json::{json, Value};
pub fn core() -> Option<PathBuf> {
    binary("sing-box/sing-box-1.14.11-lx.61-windows-amd64/sing-box.exe")
}
#[link(name = "vpn_guard", kind = "static")]
#[link(name = "fwpuclnt")]
#[link(name = "iphlpapi")]
extern "C" {
    fn vpn_guard_open(handle: *mut usize, endpoint: u32) -> u32;
    fn vpn_guard_close(handle: usize);
}
struct Guard(usize);
impl Drop for Guard {
    fn drop(&mut self) {
        unsafe { vpn_guard_close(self.0) }
    }
}

pub struct Session {
    guard: Option<Guard>,
    pub protected: bool,
    pub lease: Option<std::fs::File>,
    pub children: Vec<Child>,
    pub(crate) job: JobObject,
    pub pause: Option<Pause>,
    pub port: u16,
}
impl Session {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            guard: None,
            protected: false,
            lease: None,
            children: vec![],
            job: JobObject::create().map_err(|e| e.to_string())?,
            pause: None,
            port: 0,
        })
    }
    pub fn guard(&mut self, endpoint: Option<std::net::Ipv4Addr>) -> Result<(), String> {
        let mut handle = 0;
        if endpoint.is_some_and(|ip| ip.is_unspecified()) {
            return Err("Укажите IPv4 сервера".into());
        }
        let status = unsafe { vpn_guard_open(&mut handle, endpoint.map(u32::from).unwrap_or_default()) };
        if status != 0 {
            return Err(format!("Windows Filtering Platform: {status:#x}"));
        }
        self.guard = Some(Guard(handle));
        self.protected = endpoint.is_some();
        Ok(())
    }
    pub fn dead(&mut self) -> bool {
        self.children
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
        let local_tun=tun && config["inbounds"][1]["type"]=="tun";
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
                if local_tun {crate::vpn::network::wait_interface("Zapret2Tunnel").await?;}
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
    if let Err(error) = b.start(Some(id.clone()), None).await {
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
                b.start(Some(id), None).await.map_err(|restore| {
                    format!("{error}. Не удалось восстановить стратегию: {restore}")
                })?;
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
