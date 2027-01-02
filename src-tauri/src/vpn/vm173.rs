use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
async fn mock(port: u16) -> tokio::task::JoinHandle<()> {
    let server = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .unwrap();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = server.accept().await {
            tokio::spawn(async move {
                let _=async {let mut h=[0;2]; c.read_exact(&mut h).await?; c.read_exact(&mut vec![0;h[1] as usize]).await?;c.write_all(&[5,0]).await?;let mut r=[0;4];c.read_exact(&mut r).await?;let n=match r[3]{1=>4,4=>16,_=>c.read_u8().await? as usize};let mut dst=vec![0;n+2]; c.read_exact(&mut dst).await?;c.write_all(&[5,0,0,1,127,0,0,1,0,80]).await?;
                    if dst[n..] == [0,53] {
                        let size = c.read_u16().await? as usize;
                        let mut q = vec![0;size];
                        c.read_exact(&mut q).await?;
                        let question = b"\x05check\x07example\x03com\x00\x00\x01\x00\x01";
                        if q.get(12..12+question.len()) == Some(question) {
                            q.truncate(12 + question.len());
                            q[2..12].copy_from_slice(&[0x81,0x80,0,1,0,1,0,0,0,0]);
                            q.extend_from_slice(&[0xc0,12,0,1,0,1,0,0,0,1,0,4,192,0,2,123]);
                            c.write_u16(q.len() as u16).await?;
                            c.write_all(&q).await?;
                        }
                        return Ok::<(),std::io::Error>(());
                    }
                    let mut buf=[0;4096];c.read(&mut buf).await?;c.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 9\r\n\r\nip=mock\r\n").await }.await;
            });
        }
    })
}
async fn trace(path: &std::path::Path, port: Option<u16>) -> Option<String> {
    let mut c = command(path);
    c.args([
        "-4",
        "-sS",
        "--max-time",
        "6",
        "--noproxy",
        if port.is_some() { "" } else { "*" },
    ]);
    if let Some(port) = port {
        c.args(["--proxy", &format!("socks5h://127.0.0.1:{port}")]);
    }
    let out = c.arg("http://1.1.1.1/cdn-cgi/trace").output().await.ok()?;
    if !out.status.success() {
        return None;
    }
    Some(
        if out.stdout.ends_with(b"ip=mock\r\n") {
            "mock"
        } else {
            "direct"
        }
        .into(),
    )
}
async fn edge_doh() -> Option<bool> {
    let edge =
        std::path::Path::new(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe");
    let profile = tempfile::tempdir().ok()?;
    // Drive the same CORS-enabled DNS request before and after the crash.
    // The local page replaces its script with a result even on network failure.
    let page = profile.path().join("probe.html");
    fs::write(&page, r#"<body><script>
    const req = new XMLHttpRequest();
    try {
      req.open('GET','https://dns.google/resolve?name=example.com&type=A',false);
      req.send();
      document.body.textContent=JSON.parse(req.responseText).Answer.length?'DNS_OK':'DNS_INVALID';
    } catch(e) { document.body.textContent=e.name; }
    </script></body>"#).ok()?;
    let out = tokio::time::timeout(
        Duration::from_secs(40),
        command(edge)
            .arg(format!("--user-data-dir={}", profile.path().display()))
            .args([
                "--headless=new",
                "--no-first-run",
                "--disable-background-networking",
                "--disable-gpu",
                "--dump-dom",
                "--host-resolver-rules=MAP dns.google 8.8.8.8",
            ])
            .arg(reqwest::Url::from_file_path(&page).ok()?.as_str())
            .stdout(std::process::Stdio::piped())
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    let dom = String::from_utf8_lossy(&out.stdout);
    if dom.contains("<body>DNS_OK</body>") {
        Some(true)
    } else if dom.contains("<body>NetworkError</body>") {
        Some(false)
    } else {
        None
    }
}

async fn dns_answer() -> bool {
    checks::powershell(r#"Clear-DnsClientCache
    if(Resolve-DnsName example.com -Type A -DnsOnly -NoHostsFile -QuickTimeout -ErrorAction SilentlyContinue | Where-Object IPAddress){'yes'}else{'no'}"#,"Zapret2QA").await.unwrap()=="yes"
}
async fn route_state() -> String {
    checks::powershell(r#"$r=Get-NetRoute -PolicyStore ActiveStore | Where-Object {$_.InterfaceAlias -like 'Zapret2*' -and $_.DestinationPrefix -match '/[01]$'}
    $v6=@($r|Where-Object AddressFamily -eq IPv6).Count
    $v4=@($r|Where-Object AddressFamily -eq IPv4).Count
    Write-Output "$v4/$v6""#,"Zapret2QA").await.unwrap()
}
async fn trace6(path: &std::path::Path) -> bool {
    let out = command(path)
        .args([
            "-6",
            "-sS",
            "--max-time",
            "6",
            "--noproxy",
            "*",
            "http://[2606:4700:4700::1111]/cdn-cgi/trace",
        ])
        .output()
        .await
        .unwrap();
    out.status.success() && out.stdout.ends_with(b"ip=mock\r\n")
}
#[tokio::test]
#[ignore]
async fn isolated_vm() {
    assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
    let endpoint = available(0).unwrap();
    let mut relay = mock(endpoint).await;
    let ip = std::net::Ipv4Addr::new(192, 0, 2, 100);
    let temp = tempfile::tempdir().unwrap();
    let a = temp.path().join("a.exe");
    let b = temp.path().join("b.exe");
    for path in [&a, &b] {
        fs::copy(r"C:\Windows\System32\curl.exe", path).unwrap();
    }
    let direct = trace(&a, None).await.expect("direct trace");
    let base = exit_diagnostics().await;
    let edge = edge_doh().await;
    eprintln!("QA native IPv4/IPv6/DNS={base:?} browser DoH baseline={edge:?}");
    let mut failed = 0;
    assert!(dns_answer().await, "DNS baseline");
    for (engine, mode) in [
        ("sing", "system"),
        ("sing", "only"),
        ("sing", "direct"),
        ("sing", "block"),
        ("xray", "system"),
        ("tun2proxy", "system"),
    ] {
        let mut ss = Session::new().unwrap();
        let port = available(0).unwrap();
        let protect = mode == "system";
        let net:network::Network=serde_json::from_value(json!({"protect":protect,"engine":engine,"port":port,"mtu":1500,"stack":"mixed","localDns":false,"dns":"1.1.1.1","ipv6":true,"strict":true,"lan":false,"sniff":true,"exclusions":[],"http":true})).unwrap();
        let mut cfg = config(socks(endpoint), !net.external(), port, None, vec![], vec![]);
        net.configure(&mut cfg);
        cfg["route"]["find_process"] = json!(true);
        let _api = manager::api(&mut cfg).unwrap();
        AppRules {
            mode: if mode == "block" { "system" } else { mode }.into(),
            selected: vec![a.display().to_string()],
            blocked: if mode == "block" {
                vec![a.display().to_string()]
            } else {
                vec![]
            },
        }
        .apply(&mut cfg)
        .unwrap();
        let mut cmd = command(&core().unwrap());
        cmd.args(["run", "-c", "stdin"])
            .stdin(std::process::Stdio::piped());
        let mut child = launch(&mut cmd, &ss.job).unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(cfg.to_string().as_bytes())
            .await
            .unwrap();
        let mut ready = wait_ready(&mut child, port).await.is_ok();
        ss.children.push(child);
        if ready && net.external() {
            ready = net
                .start(&mut ss, ip)
                .await
                .inspect_err(|e| eprintln!("QA error {e}"))
                .is_ok();
        } else if ready {
            ready = network::wait_interface("Zapret2Tunnel")
                .await
                .inspect_err(|e| eprintln!("QA error {e}"))
                .is_ok();
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        if ready && protect && engine == "sing" {
            ss.guard(Some(ip), engine).unwrap();
        }
        if mode == "system" {
            let routes = route_state().await;
            let ipv6 = trace6(&a).await;
            let leak = dns_answer().await;
            eprintln!("QA {engine} routes4/6={routes} ipv6_via_proxy={ipv6} dns_bypass={leak}");
            if engine == "tun2proxy" {
                let positive = checks::powershell(r#"Clear-DnsClientCache
                if(Resolve-DnsName check.example.com. -Type A -DnsOnly -NoHostsFile -QuickTimeout -ErrorAction SilentlyContinue | Where-Object IPAddress -eq '192.0.2.123'){'yes'}else{'no'}"#, "Zapret2QA").await.unwrap();
                eprintln!("QA DNS via tun2proxy={positive}");
                if positive != "yes" {
                    failed += 1
                }
            }
            if !ipv6 || leak {
                failed += 1
            }
        }
        let (one, two) = tokio::join!(trace(&a, None), trace(&b, None));
        if engine == "sing" && mode == "system" {
            relay.abort();
            let _ = relay.await;
            let lost = trace(&a, None).await.is_none();
            relay = mock(endpoint).await;
            let back = trace(&a, None).await.as_deref() == Some("mock");
            eprintln!("QA kill={lost} reconnect={back}");
            if !lost || !back {
                failed += 1
            }
        }
        if mode == "system" {
            ss.children.last_mut().unwrap().kill().await.unwrap();
            tokio::time::sleep(Duration::from_secs(2)).await;
            let dead = ss.dead();
            if engine == "sing" && ready {
                let doh = edge_doh().await;
                eprintln!("QA browser DoH after TUN crash={doh:?}");
                if edge != Some(true) || doh != Some(false) {
                    failed += 1;
                }
            }
            if ready {
                assert!(trace(&a, None).await.is_none());
            }

            let after = route_state().await;
            if engine == "sing" && ready {
                ss.simulate_owner_loss();
                tokio::time::sleep(Duration::from_secs(1)).await;
                assert!(trace(&a, None).await.is_none());
                eprintln!("QA guard survived owner EOF");
                tokio::time::sleep(Duration::from_secs(8)).await;
                assert!(trace(&a, None).await.as_ref() == Some(&direct));
                eprintln!("QA grace expired");
            }
            let direct_after = trace(&a, None).await.as_ref() == Some(&direct);
            eprintln!("QA {engine} forced_exit={dead} routes4/6_after={after} direct_after={direct_after}");
            if !dead || after != "0/0" || (protect && engine != "sing" && direct_after) {
                failed += 1
            }
        }
        ss.stop().await;
        if mode == "system" {
            let dns = dns_answer().await;
            eprintln!("QA {engine} DNS restored={dns}");
            if !dns || trace(&a, None).await.as_ref() != Some(&direct) {
                failed += 1
            }
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let restored = trace(&a, None).await.as_ref() == Some(&direct);
        let classify = |v: Option<String>| match v {
            None => "blocked",
            Some(x) if x == direct => "direct",
            Some(x) if x == "mock" => "vpn",
            Some(_) => "other",
        };
        let pair = (classify(one), classify(two));
        let expected = match mode {
            "only" => ("vpn", "direct"),
            "direct" => ("direct", "vpn"),
            "block" => ("blocked", "vpn"),
            _ => ("vpn", "vpn"),
        };
        eprintln!("QA {engine} {mode} ready={ready} routes={pair:?} restored={restored}");
        if !ready || pair != expected || !restored {
            failed += 1
        }
    }
    assert_eq!(failed, 0);
}


/// Real TUN routes plus a narrowly scoped, actual WinDivert process on the
/// disposable hosted runner. No user account, traffic or host is involved.
#[tokio::test]
#[ignore]
async fn isolated_vm_tun_coexistence() {
    assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(),Ok("true"));
    assert_eq!(std::env::var("RUNNER_ENVIRONMENT").as_deref(),Ok("github-hosted"));
    let endpoint=available(0).unwrap();
    let relay=mock(endpoint).await;
    let curl=std::path::Path::new(r"C:\Windows\System32\curl.exe");
    let direct=trace(curl,None).await.expect("direct baseline");
    let mut ss=Session::new().unwrap();
    ss.lease=Some(crate::engine::tunnel_guard::acquire("tun.lock",None).unwrap());
    assert!(!crate::engine::tunnel_guard::tun_coexist_ready());
    let ip=std::net::Ipv4Addr::new(192,0,2,100);
    let port=available(0).unwrap();
    let cfg=config(socks(endpoint),true,port,Some(ip),vec![],vec![]);
    let mut cmd=command(&core().unwrap());
    cmd.args(["run","-c","stdin"]).stdin(std::process::Stdio::piped());
    let mut child=launch(&mut cmd,&ss.job).unwrap();
    child.stdin.take().unwrap().write_all(cfg.to_string().as_bytes()).await.unwrap();
    wait_ready(&mut child,port).await.unwrap();
    ss.children.push(child);
    network::wait_interface("Zapret2Tunnel").await.unwrap();
    ss.coexist_lease=Some(crate::engine::tunnel_guard::acquire_tun_coexist(ip).unwrap());
    assert!(crate::engine::tunnel_guard::tun_coexist_ready());
    // Include a genuine, valid desync profile, not an empty engine
    // invocation. The raw capture is still documentation-IP-only.
    let mut args = [
        "--wf-tcp-out=443",
        "--wf-raw-filter=outbound and ip and ip.DstAddr == 192.0.2.200",
        "--lua-init=@zapret-lib.lua",
        "--lua-init=@zapret-antidpi.lua",
        "--filter-tcp=443",
        "--payload=tls_client_hello",
        "--lua-desync=multisplit:pos=2",
        "--debug=1",
    ].iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    crate::engine::tunnel_guard::exclusion(&mut args).unwrap();
    // Base raw filter matches a documentation-only destination. The engine
    // opens a real WinDivert handle but cannot intercept the runner's traffic.
    let engine=binary("winws2.exe").expect("pinned winws2");
    let mut command=command(&engine);
    // Capture diagnostics to files (avoid pipe backpressure) and assert
    // both exact child statuses. Do not recover from a parser/driver error.
    let stdout = tempfile::NamedTempFile::new().unwrap();
    let stderr = tempfile::NamedTempFile::new().unwrap();
    command.args(&args)
        .stdout(std::process::Stdio::from(stdout.reopen().unwrap()))
        .stderr(std::process::Stdio::from(stderr.reopen().unwrap()));
    let child = launch(&mut command, &ss.job).unwrap();
    ss.children.push(child);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let statuses = ss.children.iter_mut().map(|child| child.try_wait().unwrap()).collect::<Vec<_>>();
    if statuses.iter().any(Option::is_some) {
        eprintln!("QA coexist child status: {statuses:?}");
        eprintln!("QA WinDivert stdout: {}", fs::read_to_string(stdout.path()).unwrap_or_default());
        eprintln!("QA WinDivert stderr: {}", fs::read_to_string(stderr.path()).unwrap_or_default());
    }
    assert!(statuses.iter().all(Option::is_none), "WinDivert and sing-box TUN must both remain running");
    assert_eq!(trace(curl,None).await.as_deref(),Some("mock"),"TUN routing must survive starting WinDivert");
    assert_eq!(trace(curl,Some(port)).await.as_deref(),Some("mock"),"Local VPN proxy must survive starting WinDivert");
    let _=ss.stop().await;
    relay.abort();let _=relay.await;
    assert!(!crate::engine::tunnel_guard::tun_coexist_ready(),"Coexistence permit must be released");
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(trace(curl,None).await.as_deref(),Some(direct.as_str()),"Direct route restored");
    eprintln!("QA_TUN_AND_WINDIVERT_COEXIST_OK");
}
