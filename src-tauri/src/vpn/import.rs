use super::Profile;
use base64::{engine::general_purpose::*, Engine};
use serde_json::{json, Value};
use std::collections::HashMap;
use url::Url;

fn decode(s: &str) -> Result<String, String> {
    let text = s.trim_end_matches('=');
    let bytes = STANDARD_NO_PAD
        .decode(text)
        .or_else(|_| URL_SAFE_NO_PAD.decode(text))
        .map_err(|_| "Неверный base64")?;
    String::from_utf8(bytes).map_err(|_| "Ожидается UTF-8".into())
}
fn unescape(s: &str) -> String {
    percent_encoding::percent_decode_str(s)
        .decode_utf8_lossy()
        .into_owned()
}
fn list(s: &str) -> Vec<&str> {
    s.split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .collect()
}
fn port(s: &str) -> Result<u16, String> {
    s.parse()
        .ok()
        .filter(|n| *n != 0)
        .ok_or("Некорректный порт".into())
}
fn field(v: &Value, key: &str) -> String {
    match &v[key] {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}
type Fields = HashMap<String, String>;
fn get<'a>(f: &'a Fields, k: &str) -> &'a str {
    f.get(k).map(String::as_str).unwrap_or("")
}
fn transport(n: &mut Value, f: &Fields) -> Result<(), String> {
    let q = |k| get(f, k);
    let sec = q("security");
    if sec == "reality"
        || sec == "tls"
        || matches!(n["type"].as_str(), Some("trojan" | "hysteria2"))
    {
        let mut tls = json!({"enabled":true,"server_name":q("sni")});
        if !q("alpn").is_empty() {
            tls["alpn"] = json!(list(q("alpn")))
        }
        if !q("fp").is_empty() || sec == "reality" {
            tls["utls"] =
                json!({"enabled":true,"fingerprint":if q("fp").is_empty(){"chrome"}else{q("fp")}})
        }
        if sec == "reality" {
            if q("pbk").is_empty() || q("sni").is_empty() {
                return Err("Reality требует pbk и sni".into());
            }
            tls["reality"] = json!({"enabled":true,"public_key":q("pbk"),"short_id":q("sid")});
        }
        n["tls"] = tls;
    } else if !matches!(sec, "" | "none") {
        return Err("Неизвестный TLS".into());
    }
    let path = q("path");
    let host = q("host");
    match q("type") {
        "" | "tcp" | "raw" => {}
        "ws" => {
            n["transport"] = json!({"type":"ws","path":path});
            if !host.is_empty() {
                n["transport"]["headers"] = json!({"Host":host})
            }
        }
        "grpc" => n["transport"] = json!({"type":"grpc","service_name":q("serviceName")}),
        "xhttp" | "splithttp" => {
            let extra: Fields = if q("extra").is_empty() {
                Fields::new()
            } else {
                serde_json::from_str(q("extra")).map_err(|_| "Неверный XHTTP extra")?
            };
            if extra
                .keys()
                .any(|k| !matches!(k.as_str(), "mode" | "xPaddingBytes" | "x_padding_bytes"))
            {
                return Err("Неизвестный параметр XHTTP extra".into());
            }
            let mode = [q("mode"), get(&extra, "mode")]
                .into_iter()
                .find(|x| !x.is_empty())
                .unwrap_or("auto");
            n["transport"] = json!({"type":"xhttp","host":host,"path":path,"mode":mode});
            if let Some(padding) = [
                q("x_padding_bytes"),
                get(&extra, "xPaddingBytes"),
                get(&extra, "x_padding_bytes"),
            ]
            .into_iter()
            .find(|x| !x.is_empty())
            {
                n["transport"]["x_padding_bytes"] = json!(padding)
            };
        }
        _ => return Err("Неизвестный транспорт".into()),
    }
    Ok(())
}

fn wireguard(text: &str) -> Result<Profile, String> {
    let mut node = json!({"type":"wireguard","system":false});
    let mut peer = json!({"allowed_ips":["0.0.0.0/0","::/0"]});
    let mut section = "";
    for line in text.lines() {
        let line = line.split('#').next().unwrap().trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if line.eq_ignore_ascii_case("[Interface]") {
            section = "interface";
            continue;
        }
        if line.eq_ignore_ascii_case("[Peer]") {
            if section == "peer" {
                return Err("Поддерживается один Peer".into());
            }
            section = "peer";
            continue;
        }
        let (k, v) = line.split_once('=').ok_or("Строка без =")?;
        let v = v.trim();
        let key = k.trim().to_ascii_lowercase();
        let num = || v.parse::<u32>().map_err(|_| "Ожидается число");
        match (section, key.as_str()) {
            ("interface", "privatekey") => node["private_key"] = json!(v),
            ("interface", "address") => node["address"] = json!(list(v)),
            ("interface", "dns") => {} // DNS is owned by the TUN policy
            ("interface", "mtu" | "jc" | "jmin" | "jmax" | "s1" | "s2" | "s3" | "s4") => {
                node[&key] = json!(num()?)
            }
            ("interface", "h1" | "h2" | "h3" | "h4") => {
                node[&key] = num().map(Value::from).unwrap_or(json!(v))
            }
            (
                "interface",
                "i1" | "i2" | "i3" | "i4" | "i5" | "id" | "ip" | "ib" | "header_protection_key",
            ) => node[&key] = json!(v),
            ("peer", "publickey") => peer["public_key"] = json!(v),
            ("peer", "presharedkey") => peer["pre_shared_key"] = json!(v),
            ("peer", "persistentkeepalive") => {
                peer["persistent_keepalive_interval"] = json!(num()?)
            }
            ("peer", "allowedips") => peer["allowed_ips"] = json!(list(v)),
            ("peer", "endpoint") => {
                let (host, p) = v.rsplit_once(':').ok_or("Endpoint")?;
                peer["address"] = json!(host.trim_matches(['[', ']']));
                peer["port"] = json!(port(p)?);
            }
            _ => return Err("Неизвестное поле WireGuard".into()),
        }
    }
    if node["private_key"].is_null()
        || node["address"].is_null()
        || peer["public_key"].is_null()
        || peer["port"].is_null()
    {
        return Err("Неполный WireGuard".into());
    }
    node["peers"] = json!([peer]);
    let awg = node.as_object().unwrap().keys().any(|k| {
        matches!(
            k.as_str(),
            "jc" | "jmin"
                | "jmax"
                | "s1"
                | "s2"
                | "s3"
                | "s4"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "i1"
                | "i2"
                | "i3"
                | "i4"
                | "i5"
                | "id"
                | "ip"
                | "ib"
                | "header_protection_key"
        )
    });
    Profile::new(if awg { "AWG" } else { "WIREGUARD" }, "", node)
}

fn uri(s: &str) -> Result<Profile, String> {
    if let Some(raw) = s.strip_prefix("vpn://") {
        let (body, tag) = raw.split_once('#').unwrap_or((raw, ""));
        let mut p = wireguard(&decode(body)?)?;
        if !tag.is_empty() {
            p.name = unescape(tag).chars().take(100).collect()
        }
        return Ok(p);
    }
    if let Some(data) = s.strip_prefix("vmess://") {
        let (body, fragment) = data.split_once('#').unwrap_or((data, ""));
        let v: Value = serde_json::from_str(&decode(body)?).map_err(|_| "VMess JSON")?;
        if field(&v, "id").is_empty() {
            return Err("Нет UUID VMess".into());
        }
        let mut n = json!({"type":"vmess","uuid":v["id"],"server":v["add"],"server_port":port(&field(&v,"port"))?,"security":if v["scy"].is_string(){field(&v,"scy")}else{"auto".into()},"alter_id":field(&v,"aid").parse::<u32>().unwrap_or(0)});
        let f = [
            ("type", "net"),
            ("alpn", "alpn"),
            ("host", "host"),
            ("path", "path"),
            ("security", "tls"),
            ("sni", "sni"),
            ("fp", "fp"),
            ("serviceName", "path"),
        ]
        .map(|(k, key)| (k.to_owned(), field(&v, key)))
        .into_iter()
        .collect();
        transport(&mut n, &f)?;
        let label = if fragment.is_empty() {
            field(&v, "ps")
        } else {
            unescape(fragment)
        };
        return Profile::new("VMESS", &label, n);
    }
    let mut normalized = s.to_owned();
    if let Some(rest) = s.strip_prefix("ss://") {
        let (body, tag) = rest.split_once('#').unwrap_or((rest, ""));
        if !body.contains('@') {
            let decoded = decode(body.trim_end_matches('/'))?;
            let (credentials, server) = decoded.rsplit_once('@').ok_or("SS auth")?;
            normalized = format!(
                "ss://{}@{server}#{tag}",
                URL_SAFE_NO_PAD.encode(credentials)
            )
        }
    }
    let u = Url::parse(&normalized).map_err(|_| "Неверный URI")?;
    if u.scheme() == "tg" {
        let f: Fields = u.query_pairs().into_owned().collect();
        let server = get(&f, "server");
        let secret = get(&f, "secret");
        if u.host_str() != Some("proxy")
            || server.is_empty()
            || secret.is_empty()
            || !server
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
            || !secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-=+/".contains(&b))
        {
            return Err("Неверная ссылка Telegram".into());
        }
        let p = port(get(&f, "port"))?;
        return Profile::new(
            "MTProto",
            "Telegram",
            json!({"server":server,"server_port":p,"secret":secret}),
        );
    }
    let host = u.host_str().ok_or("Нет адреса")?.trim_matches(['[', ']']);
    let p = u.port().filter(|p| *p > 0).ok_or("Нет порта")?;
    let f: Fields = u.query_pairs().into_owned().collect();
    let q = |k| get(&f, k);
    let name = unescape(u.fragment().unwrap_or(""));
    let user = unescape(u.username());
    if u.scheme() == "masque" {
        if q("security") != "tls" || !matches!(q("alpn"), "h2" | "h3") {
            return Err("MASQUE требует TLS и h2 либо h3".into());
        }
        let headers: Fields =
            serde_json::from_str(q("headers")).map_err(|_| "Неверный заголовок MASQUE")?;
        let auth = headers
            .get("Authorization")
            .filter(|a| a.starts_with("Basic ") && !a.contains(['\n', '\r']))
            .ok_or("MASQUE требует Basic")?;
        let path = q("path");
        if !path.starts_with('/') || path.contains(['\n', '\r']) {
            return Err("Неверный путь MASQUE".into());
        }
        return Profile::new(
            if q("alpn") == "h2" {
                "MASQUE H2"
            } else {
                "MASQUE H3"
            },
            &name,
            json!({
        "server":host,"server_port":p,"path":path,"auth":auth,"alpn":q("alpn"),"fp":q("fp"),"sni":q("sni")}),
        );
    }
    if user.is_empty() {
        return Err("Нет данных авторизации".into());
    }
    let mut n = json!({"server":host,"server_port":p,"type":u.scheme()});
    match u.scheme() {
        "vless" => {
            n["uuid"] = json!(user);
            if !q("flow").is_empty() {
                n["flow"] = json!(q("flow"))
            }
            if !matches!(q("encryption"), "" | "none") {
                return Err("VLESS encryption не поддерживается".into());
            }
            transport(&mut n, &f)?
        }
        "trojan" | "hysteria2" | "hy2" => {
            if u.scheme() != "trojan" {
                n["type"] = json!("hysteria2");
                if q("obfs") == "salamander" {
                    n["obfs"] = json!({"type":"salamander","password":q("obfs-password")})
                }
            }
            n["password"] = json!(match u.password() {
                Some(pass) => format!("{user}:{}", unescape(pass)),
                None => user,
            });
            transport(&mut n, &f)?
        }
        "ss" => {
            if !q("plugin").is_empty() {
                return Err("SS plugin не поддерживается".into());
            }
            let auth = if let Some(password) = u.password() {
                format!("{user}:{}", unescape(password))
            } else {
                decode(&user)?
            };
            let (method, password) = auth.split_once(':').ok_or("SS auth")?;
            n["type"] = json!("shadowsocks");
            n["method"] = json!(method);
            n["password"] = json!(password);
        }
        "wireguard" => {
            let public = q("publickey").replace(' ', "+");
            let addr = q("address");
            if public.is_empty() || addr.is_empty() {
                return Err("WireGuard требует address и publickey".into());
            }
            n = json!({"type":"wireguard","address":list(addr),"private_key":user,"peers":[{"address":host,"port":p,"public_key":public,"allowed_ips":["0.0.0.0/0","::/0"]}]});
            if !q("reserved").is_empty() {
                n["peers"][0]["reserved"] = json!(list(q("reserved"))
                    .into_iter()
                    .map(str::parse::<u8>)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| "reserved")?)
            }
        }
        _ => return Err("Неизвестная схема".into()),
    }
    let kind = match u.scheme() {
        "hy2" => "HY2",
        other => other,
    }
    .to_uppercase();
    Profile::new(&kind, &name, n)
}

// Extract only connection data. Never forward a subscription's listeners,
// route rules, file paths or external programs to the elevated core.
fn xray(v: &Value, out: &mut Vec<Profile>) -> Result<(), String> {
    let name = field(v, "remarks");
    let nodes = v["outbounds"].as_array().ok_or("Xray outbounds")?;
    let before = out.len();
    for node in nodes {
        let protocol = field(node, "protocol");
        if matches!(protocol.as_str(), "freedom" | "blackhole" | "dns") {
            continue;
        }
        let settings = &node["settings"];
        let stream = &node["streamSettings"];
        let network = field(stream, "network");
        let security = field(stream, "security");
        let tls = if security == "reality" {
            &stream["realitySettings"]
        } else {
            &stream["tlsSettings"]
        };
        let transport_options = &stream[format!("{network}Settings")];
        let fields: Fields = [
            ("type", network),
            ("security", security),
            ("sni", field(tls, "serverName")),
            ("fp", field(tls, "fingerprint")),
            ("pbk", field(tls, "publicKey")),
            ("sid", field(tls, "shortId")),
            ("path", field(transport_options, "path")),
            ("host", field(transport_options, "host")),
            ("mode", field(transport_options, "mode")),
            ("serviceName", field(transport_options, "serviceName")),
        ]
        .map(|(k, v)| (k.to_owned(), v))
        .into_iter()
        .collect();
        let servers = settings["vnext"]
            .as_array()
            .or_else(|| settings["servers"].as_array())
            .ok_or("Xray servers")?;
        for server in servers {
            let mut n = json!({"type":protocol,"server":server["address"],"server_port":port(&field(server,"port"))?});
            match protocol.as_str() {
                "vless" | "vmess" => {
                    let users = server["users"].as_array().ok_or("Xray users")?;
                    if users.len() != 1 {
                        return Err("Ожидается один пользователь Xray".into());
                    }
                    let u = &users[0];
                    n["uuid"] = u["id"].clone();
                    if u["flow"].is_string() {
                        n["flow"] = u["flow"].clone()
                    }
                    if protocol == "vmess" {
                        n["security"] = json!("auto");
                        n["alter_id"] = json!(u["alterId"].as_u64().unwrap_or_default())
                    }
                    transport(&mut n, &fields)?
                }
                "shadowsocks" => {
                    n["method"] = server["method"].clone();
                    n["password"] = server["password"].clone()
                }
                "trojan" => {
                    n["password"] = server["password"].clone();
                    transport(&mut n, &fields)?
                }
                _ => return Err("Неизвестный Xray outbound".into()),
            }
            if out.len() >= 512 {
                return Err("Лимит 512 профилей".into());
            }
            out.push(Profile::new(&protocol.to_uppercase(), &name, n)?);
        }
    }
    if before == out.len() {
        return Err("Нет прокси Xray".into());
    }
    Ok(())
}
fn parse_json(v: Value, out: &mut Vec<Profile>, depth: u8) -> Result<(), String> {
    if out.len() >= 512 {
        return Err("Лимит 512 профилей".into());
    }
    if depth > 5 {
        return Err("Слишком глубокая подписка".into());
    }
    match v {
        Value::String(s) => parse_inner(&s, out, depth + 1)?,
        Value::Array(a) => {
            for item in a {
                parse_json(item, out, depth + 1)?
            }
        }
        Value::Object(mut obj) => {
            if obj.contains_key("outbounds") {
                return xray(&Value::Object(obj), out);
            }
            if let Some(items) = obj
                .remove("links")
                .or_else(|| obj.remove("profiles"))
                .or_else(|| obj.remove("url"))
            {
                parse_json(items, out, depth + 1)?
            } else {
                let v = Value::Object(obj);
                if !crate::warp_usque::valid_masque(&v) {
                    return Err("Ожидается usque JSON либо список ссылок".into());
                }
                out.push(Profile::new("MASQUE", "", v)?)
            }
        }
        _ => return Err("Формат подписки".into()),
    }
    Ok(())
}
fn parse_inner(s: &str, out: &mut Vec<Profile>, depth: u8) -> Result<(), String> {
    if depth > 5 || out.len() >= 512 {
        return Err("Лимит подписки".into());
    }
    let s = s.trim().trim_start_matches('\u{feff}').trim();
    if s.lines()
        .any(|l| l.trim().eq_ignore_ascii_case("[Interface]"))
    {
        out.push(wireguard(s)?)
    } else if s.starts_with(['[', '{']) {
        parse_json(
            serde_json::from_str(s).map_err(|_| "Ошибка JSON")?,
            out,
            depth + 1,
        )?
    } else if !s.contains("://") {
        let raw = s.split_whitespace().collect::<String>();
        if raw.is_empty() {
            return Err("Пустой импорт".into());
        }
        parse_inner(&decode(&raw)?, out, depth + 1)?
    } else {
        for (i, line) in s.lines().map(str::trim).enumerate() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if out.len() >= 512 {
                return Err("Лимит 512 профилей".into());
            }
            out.push(uri(line).map_err(|e| format!("Строка {}: {e}", i + 1))?)
        }
    }
    Ok(())
}
pub fn parse(text: &str) -> Result<Vec<Profile>, String> {
    let mut out = vec![];
    parse_inner(text, &mut out, 0)?;
    if out.is_empty() || out.len() > 512 {
        return Err("Ожидается 1–512 профилей".into());
    }
    Ok(out)
}
