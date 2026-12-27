//! 3X-UI CONNECT-IP with Basic authentication and VMess WS/TLS via Xray.
use crate::tunnels::{binary, command, launch, wait_ready, Session};
use serde_json::{json, Value};
use std::process::Stdio;
use tokio::io::AsyncWriteExt;

pub fn supported(kind: &str, n: &Value) -> bool {
    matches!(kind, "MASQUE H2" | "MASQUE H3")
        || (kind == "VMESS"
            && n["transport"]["type"] == "ws"
            && n["tls"]["enabled"] == true
            && n["tls"]["reality"].is_null()
            && n["alter_id"].as_u64().unwrap_or(0) == 0)
}
fn outbound(n: &Value) -> Value {
    if n["type"] == "vmess" {
        let mut tls = json!({"serverName":n["tls"]["server_name"],"alpn":n["tls"]["alpn"],"fingerprint":n["tls"]["utls"]["fingerprint"]});
        if tls["alpn"].is_null() {
            tls["alpn"] = json!(["http/1.1"])
        }
        return json!({"protocol":"vmess","settings":{"address":n["server"],"port":n["server_port"],"id":n["uuid"],"security":n["security"]},
            "streamSettings":{"network":"ws","security":"tls","tlsSettings":tls,
            "wsSettings":{"path":n["transport"]["path"],"host":n["transport"]["headers"]["Host"]}}});
    }
    json!({"protocol":"masque","settings":{"address":n["server"],"port":n["server_port"]},
            "streamSettings":{"network":"masque","security":"tls",
                "tlsSettings":{"alpn":[n["alpn"]],"serverName":n["sni"],"fingerprint":n["fp"]},
                "masqueSettings":{"path":n["path"],"headers":{"Authorization":n["auth"]}}}})
}
pub async fn start(session: &mut Session, n: &Value, port: u16) -> Result<(), String> {
    let exe = binary("xray-masque/xray.exe").ok_or("Нет bin/xray-masque/xray.exe")?;
    let config = json!({
        "log":{"loglevel":"none"},
        "inbounds":[{"listen":"127.0.0.1","port":port,"protocol":"socks","settings":{"udp":true}}],
        "outbounds":[outbound(n)]
    });
    let mut c = command(&exe);
    c.args(["run", "-config", "stdin:", "-format", "json"])
        .stdin(Stdio::piped());
    let mut child = launch(&mut c, &session.job)?;
    child
        .stdin
        .take()
        .ok_or("stdin")?
        .write_all(&serde_json::to_vec(&config).unwrap())
        .await
        .map_err(|e| e.to_string())?;
    wait_ready(&mut child, port).await?;
    session.children.push(child);
    Ok(())
}
