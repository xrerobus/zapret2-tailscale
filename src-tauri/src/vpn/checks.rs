use super::*;

// Keep cancellation scoped, even if the cancellation IPC arrives before a probe.
static CANCELLED_SCANS: Mutex<std::collections::VecDeque<String>> =
    Mutex::new(std::collections::VecDeque::new());
fn valid_scan_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}
fn scan_cancelled(id: &str) -> bool {
    CANCELLED_SCANS.lock().iter().any(|value| value == id)
}
#[tauri::command]
pub fn vpn_cancel_scan(run_id: String) -> Result<(), String> {
    if !valid_scan_id(&run_id) {
        return Err("Invalid VPN scan id".into());
    }
    let mut scans = CANCELLED_SCANS.lock();
    if !scans.contains(&run_id) {
        if scans.len() >= 128 {
            scans.pop_front();
        }
        scans.push_back(run_id);
    }
    Ok(())
}
async fn wait_scan_cancelled(id: Option<&str>) {
    if let Some(id) = id {
        while !scan_cancelled(id) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    } else {
        std::future::pending::<()>().await;
    }
}

#[derive(Deserialize)]
pub struct AppRules {
    pub mode: String,
    pub selected: Vec<String>,
    pub blocked: Vec<String>,
}
impl AppRules {
    pub(super) fn apply(self, cfg: &mut Value) -> Result<(), String> {
        // Unknown mode must never silently become a direct-routing rule.
        if !matches!(self.mode.as_str(), "system" | "direct" | "only") {
            return Err("Invalid app routing mode".into());
        }
        if self
            .selected
            .iter()
            .chain(&self.blocked)
            .any(|p| p.trim().is_empty() || p.contains('\0'))
        {
            return Err("Invalid app path".into());
        }
        let only = self.mode == "only";
        if only && self.selected.is_empty() {
            return Err("Выберите приложения для VPN".into());
        }
        if only {
            cfg["route"]["final"] = json!("direct");
        }
        let rules = cfg["route"]["rules"].as_array_mut().ok_or("route")?;
        if !self.blocked.is_empty() {
            rules.insert(0, json!({"process_path":self.blocked,"action":"reject"}));
        }
        if self.mode != "system" && !self.selected.is_empty() {
            rules.push(
                json!({"process_path":self.selected,"outbound":if only{"vpn"}else{"direct"}}),
            );
        }
        Ok(())
    }
}
pub(crate) async fn powershell(script: &str, host: &str) -> Result<String, String> {
    let exe = PathBuf::from(std::env::var_os("SystemRoot").ok_or("Windows")?)
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let out = tokio::time::timeout(
        Duration::from_secs(if host.starts_with("Zapret2") { 35 } else { 9 }),
        command(&exe)
            .env("VPN_TEST_HOST", host)
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .stdout(std::process::Stdio::piped())
            .output(),
    )
    .await
    .map_err(|_| "Timeout")?
    .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("Windows API error".into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
#[tauri::command]
pub async fn vpn_processes() -> Result<Vec<String>, String> {
    let out=powershell(r#"[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
Get-Process | ForEach-Object { $_.Path } | Where-Object { $_ -like '*.exe' } | Sort-Object -Unique"#,"").await?;
    Ok(out.lines().map(String::from).collect())
}
#[derive(Deserialize)]
pub struct Probe {
    timeout: Option<u64>,
    kind: String,
    mode: String,
    url: String,
}
async fn via_proxy(
    state: &AppState,
    p: &Profile,
    opts: &Probe,
    session: &mut Session,
) -> Result<u64, String> {
    if p.kind == "MTProto" {
        return Err("MTProto · TCP / ICMP".into());
    }
    if !matches!(opts.mode.as_str(), "default" | "double" | "keepalive") {
        return Err("Invalid HTTP probe mode".into());
    }
    let url = reqwest::Url::parse(opts.url.trim()).map_err(|_| "URL")?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("HTTP(S) URL".into());
    }
    // Prevent competing probes from selecting the same free loopback port
    // while starting their independent cores. HTTP requests remain parallel.
    static START: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let start = START.lock().await;
    let port = available(0)?;
    if xray::supported(&p.kind, &p.node) {
        xray::start(session, &p.node, port).await?
    } else if p.kind == "MASQUE" {
        let file = tempfile::Builder::new()
            .suffix(".json")
            .tempfile_in(dir())
            .map_err(|e| e.to_string())?;
        serde_json::to_writer(file.as_file(), &p.node).map_err(|e| e.to_string())?;
        session.usque(file.path(), port, false).await?;
    } else {
        let mut rev = 0;
        session
            .sing(
                state,
                &mut rev,
                config(p.node.clone(), false, port, None, vec![], vec![]),
                false,
                port,
            )
            .await?;
    }
    drop(start);
    measure_http(port, opts, url).await
}
// A failed request never counts as a zero. With only two replies use the
// slower one, so one unusually fast answer cannot mask an unstable route.
fn ping_median(mut samples: Vec<u64>) -> Option<u64> {
    samples.sort_unstable();
    (samples.len() >= 2).then(|| samples[samples.len() / 2])
}

fn probe_status_ok(path: &str, status: reqwest::StatusCode) -> bool {
    if path.trim_end_matches('/').ends_with("/generate_204") {
        status == reqwest::StatusCode::NO_CONTENT
    } else {
        status.is_success()
    }
}

async fn tcp_ping(addr: (&str, u16)) -> Result<u64, String> {
    let host = addr.0.trim_start_matches('[').trim_end_matches(']');
    let ips = tokio::time::timeout(
        Duration::from_secs(4),
        tokio::net::lookup_host((host, addr.1)),
    )
    .await
    .map_err(|_| "DNS timeout")?
    .map_err(|_| "DNS")?;
    let mut endpoints = Vec::new();
    for ip in ips {
        if !endpoints
            .iter()
            .any(|e: &std::net::SocketAddr| e.is_ipv4() == ip.is_ipv4())
        {
            endpoints.push(ip)
        }
    }
    for ip in endpoints {
        let mut times = Vec::new();
        for attempt in 0..3 {
            let start = Instant::now();
            let result =
                tokio::time::timeout(Duration::from_secs(2), tokio::net::TcpStream::connect(ip))
                    .await;
            if let Ok(Ok(stream)) = result {
                times.push(start.elapsed().as_millis() as u64);
                drop(stream);
            } else if attempt == 0 && ip.is_ipv6() {
                break;
            }
        }
        if let Some(ms) = ping_median(times) {
            return Ok(ms);
        }
    }
    Err("TCP: нет двух успешных соединений".into())
}

async fn measure_http(port: u16, opts: &Probe, url: reqwest::Url) -> Result<u64, String> {
    let proxy =
        reqwest::Proxy::all(format!("socks5h://127.0.0.1:{port}")).map_err(|e| e.to_string())?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .proxy(proxy)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(opts.timeout.unwrap_or(7).clamp(1, 60)))
        .pool_max_idle_per_host(if opts.mode == "keepalive" { 1 } else { 0 })
        .build()
        .map_err(|_| "HTTP client")?;
    let mut best = None;
    let mut error = String::from("Timeout");
    for _ in 0..if opts.mode == "default" { 1 } else { 2 } {
        let request = if opts.kind == "HEAD" {
            client.head(url.clone())
        } else {
            client.get(url.clone())
        };
        let now = Instant::now();
        match request.send().await {
            Ok(mut r) if probe_status_ok(url.path(), r.status()) => {
                let ms = now.elapsed().as_millis() as u64;
                // Measure time to headers. Validate the response before recording it.
                if opts.mode == "keepalive" {
                    let mut size = 0;
                    let mut valid = true;
                    loop {
                        match r.chunk().await {
                            Ok(Some(chunk)) => {
                                size += chunk.len();
                                if size > 1048576 {
                                    break;
                                }
                            }
                            Ok(None) => break,
                            Err(e) => {
                                error = e.without_url().to_string();
                                valid = false;
                                break;
                            }
                        }
                    }
                    // One truncated response must not erase a valid earlier
                    // measurement or prevent the next independent attempt.
                    if !valid {
                        continue;
                    }
                }
                best = Some(best.map_or(ms, |b: u64| b.min(ms)));
            }
            Ok(r) => error = format!("HTTP {} · unexpected response", r.status()),
            Err(e) => error = e.without_url().to_string(),
        }
    }
    best.ok_or(error)
}
#[tauri::command]
pub async fn vpn_ping(
    state: State<'_, AppState>,
    id: usize,
    probe: Option<Probe>,
    expected_revision: Option<String>,
    run_id: Option<String>,
) -> Result<u64, String> {
    if run_id.as_deref().is_some_and(|id| !valid_scan_id(id)) {
        return Err("Invalid VPN scan id".into());
    }
    static LIMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(10);
    let _permit = tokio::select! {
        biased;
        _ = wait_scan_cancelled(run_id.as_deref()) => return Err("VPN scan cancelled".into()),
        p = LIMIT.acquire() => p.map_err(|_| "Busy")?,
    };
    ensure_not_exiting(&state)?;
    let list = profiles()?;
    let p = list.get(id).ok_or("Нет профиля")?;
    p.verify_revision(expected_revision.as_deref())?;
    let addr = p.address()?;
    if let Some(opts) = probe {
        match opts.kind.as_str() {
            "ICMP" => {
                let ping = powershell(
                    r#"$p=[Net.NetworkInformation.Ping]::new()
try {
    $hostName=$env:VPN_TEST_HOST.Trim('[',']')
    $ip=[Net.Dns]::GetHostAddresses($hostName) | Sort-Object { if($_.AddressFamily -eq 'InterNetwork'){0}else{1} } | Select-Object -First 1
    for($i=0;$i -lt 3;$i++) { try { $r=$p.Send($ip,1800); if($r.Status -eq 'Success'){$r.RoundtripTime} } catch {} }
} finally { $p.Dispose() }"#,
                    addr.0,
                );
                let raw = tokio::select! {
                    biased;
                    _ = wait_scan_cancelled(run_id.as_deref()) => return Err("VPN scan cancelled".into()),
                    result=ping => result?,
                };
                return ping_median(raw.lines().filter_map(|s| s.trim().parse().ok()).collect())
                    .ok_or_else(|| "ICMP: нет двух ответов из трёх".into());
            }
            "GET" | "HEAD" => {
                let mut session = Session::new()?;
                let result = tokio::select! {
                    biased;
                    _ = wait_scan_cancelled(run_id.as_deref()) => Err("VPN scan cancelled".into()),
                    result=via_proxy(&state, p, &opts, &mut session) => result,
                };
                session.stop().await;
                return result;
            }
            "TCP" => {}
            _ => return Err("Invalid probe method".into()),
        }
    }
    tokio::select! {
        biased;
        _ = wait_scan_cancelled(run_id.as_deref()) => Err("VPN scan cancelled".into()),
        result=tcp_ping(addr) => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_app_rules_do_not_modify_the_route() {
        let original = json!({"route":{"final":"vpn","rules":[]}});
        for (mode, selected) in [
            ("broken", vec!["app.exe".to_owned()]),
            ("direct", vec![" ".to_owned()]),
        ] {
            let mut cfg = original.clone();
            assert!(AppRules {
                mode: mode.into(),
                selected,
                blocked: vec![]
            }
            .apply(&mut cfg)
            .is_err());
            assert_eq!(cfg, original);
        }
    }
    #[tokio::test]
    async fn cancellation_is_scoped_and_can_arrive_first() {
        let cancelled = "vpn-test-cancel-first";
        vpn_cancel_scan(cancelled.into()).unwrap();
        assert!(scan_cancelled(cancelled));
        assert!(!scan_cancelled("vpn-test-other"));
        assert!(tokio::time::timeout(
            Duration::from_millis(50),
            wait_scan_cancelled(Some(cancelled))
        )
        .await
        .is_ok());
        assert!(tokio::time::timeout(
            Duration::from_millis(50),
            wait_scan_cancelled(Some("vpn-test-other"))
        )
        .await
        .is_err());
        assert!(vpn_cancel_scan("invalid id!".into()).is_err());
    }
    #[test]
    fn revised_profile_cannot_use_an_old_measurement() {
        let mut p = Profile::new(
            "SOCKS5",
            "same",
            json!({"server":"profile.invalid","server_port":1080,"password":"first"}),
        )
        .unwrap();
        let revision = p.revision();
        assert!(p.verify_revision(Some(&revision)).is_ok());
        p.node["password"] = json!("second");
        assert_ne!(p.revision(), revision);
        assert!(p.verify_revision(Some(&revision)).is_err());
    }
    #[tokio::test]
    async fn ping_checks() {
        assert_eq!(ping_median(vec![23, 800, 21]), Some(23));
        assert_eq!(ping_median(vec![0]), None);
        assert_eq!(ping_median(vec![0, 0, 1]), Some(0));
        assert_eq!(ping_median(vec![22, 40]), Some(40));
        assert!(!probe_status_ok("/generate_204", reqwest::StatusCode::OK));
        assert!(probe_status_ok(
            "/generate_204",
            reqwest::StatusCode::NO_CONTENT
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        assert!(
            tcp_ping(("127.0.0.1", listener.local_addr().unwrap().port()))
                .await
                .is_ok()
        );
    }
    #[tokio::test]
    async fn keepalive_body_failure_does_not_discard_successful_other_attempt() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for fail_first in [true, false] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = tokio::spawn(async move {
                for attempt in 0..2 {
                    let (mut sock, _) = listener.accept().await.unwrap();
                    let mut hello = [0; 3];
                    sock.read_exact(&mut hello).await.unwrap();
                    assert_eq!(hello, [5, 1, 0]);
                    sock.write_all(&[5, 0]).await.unwrap();
                    let mut header = [0; 5];
                    sock.read_exact(&mut header).await.unwrap();
                    assert_eq!(header[3], 3);
                    let mut dest = vec![0; header[4] as usize + 2];
                    sock.read_exact(&mut dest).await.unwrap();
                    sock.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 80])
                        .await
                        .unwrap();
                    let mut request = vec![];
                    while !request.ends_with(b"\r\n\r\n") {
                        request.push(sock.read_u8().await.unwrap());
                    }
                    if (attempt == 0) == fail_first {
                        sock.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nx",
                        )
                        .await
                        .unwrap();
                    } else {
                        sock.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                            .await
                            .unwrap();
                    }
                }
            });
            let opts = Probe {
                timeout: Some(2),
                kind: "GET".into(),
                mode: "keepalive".into(),
                url: "http://probe.invalid/ping".into(),
            };
            assert!(measure_http(port, &opts, opts.url.parse().unwrap())
                .await
                .is_ok());
            tokio::time::timeout(Duration::from_secs(2), server)
                .await
                .unwrap()
                .unwrap();
        }
    }
    #[tokio::test]
    async fn proxy_request_modes() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for (mode, connections, requests) in
            [("default", 1, 1), ("double", 2, 1), ("keepalive", 1, 2)]
        {
            for kind in ["GET", "HEAD"] {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let port = listener.local_addr().unwrap().port();
                let server = tokio::spawn(async move {
                    for _ in 0..connections {
                        let (mut sock, _) = listener.accept().await.unwrap();
                        let mut hello = [0; 3];
                        sock.read_exact(&mut hello).await.unwrap();
                        assert_eq!(hello, [5, 1, 0]);
                        sock.write_all(&[5, 0]).await.unwrap();
                        let mut header = [0; 5];
                        sock.read_exact(&mut header).await.unwrap();
                        assert_eq!(header[3], 3);
                        let mut dest = vec![0; header[4] as usize + 2];
                        sock.read_exact(&mut dest).await.unwrap();
                        assert_eq!(&dest[..dest.len() - 2], b"probe.invalid");
                        sock.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 80])
                            .await
                            .unwrap();
                        for _ in 0..requests {
                            let mut buf = vec![];
                            while !buf.ends_with(b"\r\n\r\n") {
                                buf.push(sock.read_u8().await.unwrap())
                            }
                            assert!(buf.starts_with(format!("{kind} /ping ").as_bytes()));
                            sock.write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
                                .await
                                .unwrap();
                        }
                    }
                });
                let opts = Probe {
                    timeout: None,
                    kind: kind.into(),
                    mode: mode.into(),
                    url: "http://probe.invalid/ping".into(),
                };
                measure_http(port, &opts, opts.url.parse().unwrap())
                    .await
                    .unwrap();
                tokio::time::timeout(Duration::from_secs(2), server)
                    .await
                    .unwrap()
                    .unwrap();
            }
        }
    }
}

#[tauri::command]
pub async fn exit_diagnostics() -> [bool; 3] {
    async fn probe(ip: &str) -> bool {
        let url = format!("https://{ip}/cdn-cgi/trace");
        let Ok(client) = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(6))
            .build()
        else {
            return false;
        };
        let Ok(response) = client.get(url).send().await else {
            return false;
        };
        response.status().is_success()
            && response.text().await.is_ok_and(|s| {
                s.lines().any(|l| {
                    l.strip_prefix("ip=")
                        .and_then(|v| v.parse::<std::net::IpAddr>().ok())
                        .is_some_and(|addr| addr.is_ipv6() == ip.starts_with('['))
                })
            })
    }
    let (a, b, d) = tokio::join!(
        probe("1.1.1.1"),
        probe("[2606:4700:4700::1111]"),
        tokio::time::timeout(
            Duration::from_secs(6),
            tokio::net::lookup_host(("example.com", 443))
        )
    );
    [
        a,
        b,
        d.is_ok_and(|r| r.is_ok_and(|mut it| it.next().is_some())),
    ]
}
