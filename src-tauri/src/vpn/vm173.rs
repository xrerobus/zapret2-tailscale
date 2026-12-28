use super::*;
use tokio::io::AsyncWriteExt;
async fn trace(path: &std::path::Path, port: Option<u16>) -> Option<String> {
    let mut c = command(path);
    c.args([
        "-4",
        "-fsS",
        "--max-time",
        "6",
        "--noproxy",
        if port.is_some() { "" } else { "*" },
    ]);
    if let Some(port) = port {
        c.args(["--proxy", &format!("socks5h://127.0.0.1:{port}")]);
    }
    let out = c.arg("https://1.1.1.1/cdn-cgi/trace").output().await.ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|s| s.strip_prefix("ip=").map(String::from))
}
#[tokio::test]
#[ignore]
async fn isolated_vm() {
    assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
    let url = std::env::var("QA_URL").unwrap();
    assert!(!url.is_empty());
    let data = subscription(url, true, Download::default(), None)
        .await
        .expect("download");
    eprintln!("QA profiles {}", data.len());
    let p = data
        .iter()
        .find(|p| p.kind == "VLESS" && p.node["transport"]["type"].is_null())
        .or_else(|| data.iter().find(|p| p.kind == "VLESS"))
        .unwrap();
    let ip:std::net::Ipv4Addr = p.address().unwrap().0.parse().expect("requires ipv4");
    let temp = tempfile::tempdir().unwrap();
    let a = temp.path().join("a.exe");
    let b = temp.path().join("b.exe");
    for path in [&a, &b] {
        fs::copy(r"C:\Windows\System32\curl.exe", path).unwrap();
    }
    let direct = trace(&a, None).await.expect("direct trace");
    let mut failed = 0;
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
        let net:network::Network=serde_json::from_value(json!({"engine":engine,"port":port,"mtu":1500,"stack":"mixed","localDns":false,"dns":"1.1.1.1","ipv6":true,"strict":true,"lan":false,"sniff":true,"exclusions":[],"http":true})).unwrap();
        let mut cfg = config(p.node.clone(), !net.external(), port, None, vec![], vec![]);
        net.configure(&mut cfg);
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
            ready = net.start(&mut ss, ip).await.is_ok();
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let (one, two) = tokio::join!(trace(&a, None), trace(&b, None));
        ss.stop().await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        let restored = trace(&a, None).await.as_ref() == Some(&direct);
        let classify = |v: Option<String>| match v {
            None => "blocked",
            Some(x) if x == direct => "direct",
            Some(x) if x == ip.to_string() => "vpn",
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
