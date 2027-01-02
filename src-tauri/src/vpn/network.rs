use super::*;
use std::net::Ipv4Addr;
use tokio::io::AsyncWriteExt;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Network {
    pub engine: String,
    #[serde(default)]
    pub protect: bool,
    #[serde(default)]
    pub reconnect: bool,
    #[serde(default)]
    pub coexist_zapret: bool,
    pub port: u16,
    mtu: u16,
    stack: String,
    local_dns: bool,
    dns: Ipv4Addr,
    ipv6: bool,
    strict: bool,
    lan: bool,
    sniff: bool,
    exclusions: Vec<String>,
    http: bool,
}
impl Network {
    pub fn external(&self) -> bool {
        matches!(self.engine.as_str(), "xray" | "tun2proxy")
    }
    pub fn validate(&self, tun: bool) -> Result<(), String> {
        if !matches!(
            self.engine.as_str(),
            "proxy" | "sing" | "xray" | "tun2proxy"
        ) || tun != (self.engine != "proxy")
            || self.port == 0
            || !(1280..=9000).contains(&self.mtu)
            || !matches!(self.stack.as_str(), "system" | "mixed" | "gvisor")
        {
            return Err("Проверьте режим, порт и MTU".into());
        }
        if self.coexist_zapret && (!tun || self.engine!="sing" || self.protect || self.reconnect || !self.strict || !self.ipv6) {
            return Err("Zapret + TUN: только sing-box, строгая маршрутизация и IPv6; Kill Switch и автопереподключение несовместимы".into());
        }
        if self.protect
            && (!tun
                || self.lan
                || !self.exclusions.is_empty()
                || !self.ipv6
                || !self.strict
                || self.local_dns)
        {
            return Err(
                "Kill Switch требует IPv6, строгую маршрутизацию и удалённый DNS".into(),
            );
        }
        if self.external() && (self.lan || self.local_dns || !self.exclusions.is_empty()) {
            return Err("Локальная сеть и системный DNS доступны в sing-box".into());
        }
        Ok(())
    }
    pub fn configure(&self, cfg: &mut Value) {
        if !self.http {
            cfg["inbounds"][0]["type"] = json!("socks");
        }
        let rules = cfg["route"]["rules"].as_array_mut().unwrap();
        if !self.sniff {
            rules.retain(|r| r["action"] != "sniff");
        }
        if !self.exclusions.is_empty() {
            rules.push(json!({"ip_cidr":self.exclusions,"outbound":"direct"}));
        }
        if self.lan {
            rules.push(json!({"ip_is_private":true,"outbound":"direct"}));
        }
        if self.engine != "sing" {
            return;
        }
        let nic = &mut cfg["inbounds"][1];
        nic["mtu"] = json!(self.mtu);
        nic["stack"] = json!(self.stack);
        nic["strict_route"] = json!(self.strict);
        if !self.ipv6 {
            nic["address"] = json!(["172.29.254.1/30"]);
        }
        cfg["dns"]["servers"][0]["server"] = json!(self.dns);
        if self.local_dns {
            cfg["dns"]["final"] = json!("bootstrap");
        }
    }
    fn xray_config(&self, endpoint: Ipv4Addr) -> Value {
        // Each sibling prefix covers addresses differing at the first nonmatching bit.
        let mut routes: Vec<String> = (0..32)
            .map(|i| {
                let bit = 1u32 << (31 - i);
                let net = (u32::from(endpoint) ^ bit) & !(bit - 1);
                format!("{}/{}", Ipv4Addr::from(net), i + 1)
            })
            .collect();
        let mut gateways = vec!["172.29.253.1/30"];
        if self.ipv6 {
            routes.push("::/0".into());
            gateways.push("fdfe:dcba:9875::1/126");
        }
        json!({"log":{"loglevel":"none"},"inbounds":[{"protocol":"tun","settings":{
            "name":"Zapret2Xray","mtu":self.mtu,"gateway":gateways,"dns":[self.dns],
            "autoSystemRoutingTable":routes,"autoSystemWfpBlockLeak":["dns"]
        }}],"outbounds":[{"protocol":"socks","settings":{"address":"127.0.0.1","port":self.port}}]})
    }
    pub async fn start(&self, ss: &mut Session, ip: Ipv4Addr) -> Result<(), String> {
        let xray = self.engine == "xray";
        let name = if xray { "Zapret2Xray" } else { "Zapret2Proxy" };
        let exe = binary(if xray {
            "xray-masque/xray.exe"
        } else {
            "tun2proxy/tun2proxy-bin.exe"
        })
        .ok_or("Нет выбранного ядра TUN")?;
        if !xray {
            super::checks::powershell("if(Get-NetAdapter -Name Zapret2Proxy -ErrorAction SilentlyContinue){exit 1};exit 0", name)
                .await.map_err(|_| "Проверьте, свободен ли интерфейс Zapret2Proxy")?;
        }
        let mut c = command(&exe);
        if xray {
            c.args(["run", "-config", "stdin:", "-format", "json"])
                .stdin(std::process::Stdio::piped());
        } else {
            c.args([
                "--setup",
                "--tun",
                name,
                "--proxy",
                &format!("socks5://127.0.0.1:{}", self.port),
                "--bypass",
                &ip.to_string(),
                "--mtu",
                &self.mtu.to_string(),
                "--dns",
                "over-tcp",
                "--dns-addr",
                &self.dns.to_string(),
                "--exit-on-fatal-error",
            ]);
            if self.ipv6 {
                c.arg("--ipv6-enabled");
            }
        }
        let mut child = launch(&mut c, &ss.job)?;
        if xray {
            child
                .stdin
                .take()
                .ok_or("stdin")?
                .write_all(self.xray_config(ip).to_string().as_bytes())
                .await
                .map_err(|e| e.to_string())?;
        }
        ss.children.push(child);
        wait_interface(name).await?;
        if self.protect || !xray { ss.guard(self.protect.then_some(ip), &self.engine)?; }
        if !xray {
            if self.ipv6 {
                super::checks::powershell(r#"
                $ErrorActionPreference='Stop'
                $nic=Get-NetAdapter -Name Zapret2Proxy
                $idx=$nic.ifIndex
                if(!(Get-NetIPAddress -InterfaceIndex $idx -AddressFamily IPv6 -ErrorAction SilentlyContinue | Where-Object IPAddress -NotLike 'fe80:*')){
                    New-NetIPAddress -InterfaceIndex $idx -IPAddress 'fdfe:dcba:9874::1' -PrefixLength 126 -PolicyStore ActiveStore | Out-Null
                }
                foreach($prefix in '::/1','8000::/1'){
                    if(!(Get-NetRoute -InterfaceIndex $idx -DestinationPrefix $prefix -PolicyStore ActiveStore -ErrorAction SilentlyContinue)){
                        New-NetRoute -InterfaceIndex $idx -DestinationPrefix $prefix -NextHop '::' -PolicyStore ActiveStore -RouteMetric 1 | Out-Null
                    }
                }
                Start-Sleep -Seconds 2
                if(!(Get-NetIPAddress -InterfaceIndex $idx -AddressFamily IPv6 -AddressState Preferred | Where-Object IPAddress -NotLike 'fe80:*')){exit 1}
                "#, name).await?;
            }
        }
        if ss.dead() {
            return Err(format!("{}: TUN не запустился", self.engine));
        }
        Ok(())
    }
}
pub(crate) async fn wait_interface(name: &str) -> Result<(), String> {
    let out=super::checks::powershell(r#"
    $ErrorActionPreference='Stop'
    for($i=0;$i -lt 50;$i++){
      $r=@(Get-NetRoute -InterfaceAlias $env:VPN_TEST_HOST -AddressFamily IPv4 -PolicyStore ActiveStore -ErrorAction SilentlyContinue | Where-Object {($_.DestinationPrefix.Split('/')[-1] -as [int]) -le 1})
      if($r.Count -gt 0){Start-Sleep -Milliseconds 500; 'ready';exit 0}
      Start-Sleep -Milliseconds 300
    }
    "#,name).await?;
    if out.lines().any(|line| line.trim() == "ready") {
        Ok(())
    } else {
        Err(format!("Нет активного маршрута {name}"))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coexistence_is_only_explicit_sing_tun_with_intact_strict_routes() {
        let mut net: Network=serde_json::from_value(json!({
            "engine":"sing","coexistZapret":true,"port":2080,"mtu":1500,
            "stack":"mixed","localDns":false,"dns":"1.1.1.1","ipv6":true,
            "strict":true,"lan":false,"sniff":true,"exclusions":[],"http":true
        })).unwrap();
        assert!(net.validate(true).is_ok());
        net.protect=true;assert!(net.validate(true).is_err());
        net.protect=false;net.reconnect=true;assert!(net.validate(true).is_err());
        net.reconnect=false;net.strict=false;assert!(net.validate(true).is_err());
        net.strict=true;net.ipv6=false;assert!(net.validate(true).is_err());
        net.ipv6=true;net.engine="xray".into();assert!(net.validate(true).is_err());
        net.engine="proxy".into();assert!(net.validate(false).is_err());
    }
    #[test]
    fn protected_mode_requires_full_tunnel() {
        let mut net: Network = serde_json::from_value(json!({
            "engine":"sing","protect":true,"port":2080,"mtu":1500,
            "stack":"mixed","localDns":false,"dns":"1.1.1.1","ipv6":true,
            "strict":true,"lan":false,"sniff":true,"exclusions":[],"http":true
        }))
        .unwrap();
        assert!(net.validate(true).is_ok());
        net.lan = true;
        assert!(net.validate(true).is_err());
        net.lan = false;
        net.ipv6 = false;
        assert!(net.validate(true).is_err());
        net.ipv6 = true;
        net.exclusions.push("10.0.0.0/8".parse().unwrap());
        assert!(net.validate(true).is_err());
    }
    #[test]
    #[ignore = "local xray"]
    fn xray_tun_check() {
        use std::io::Write;
        let n = Network {
            engine: "xray".into(),
            protect: false,
            reconnect: false,
            coexist_zapret: false,
            port: 2080,
            mtu: 1500,
            stack: "mixed".into(),
            local_dns: false,
            dns: Ipv4Addr::new(1, 1, 1, 1),
            ipv6: true,
            strict: true,
            lan: false,
            sniff: true,
            exclusions: vec![],
            http: true,
        };
        let mut child = std::process::Command::new(binary("xray-masque/xray.exe").unwrap())
            .args(["run", "-test", "-config", "stdin:", "-format", "json"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(
                n.xray_config(Ipv4Addr::new(192, 0, 2, 1))
                    .to_string()
                    .as_bytes(),
            )
            .unwrap();
        assert!(child.wait().unwrap().success());
    }
}
