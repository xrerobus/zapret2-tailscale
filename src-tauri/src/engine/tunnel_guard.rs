//! GUI and service are separate processes. The OS releases the sharing
//! restriction even on abnormal GUI exit. A leftover file is never a lease.
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    net::Ipv4Addr,
    path::PathBuf,
};
fn path(name: &str) -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let mut root = exe.parent().unwrap();
    if root.ends_with("resources") && exe.file_stem() == Some(std::ffi::OsStr::new("zapret2-svc")) {
        root = root.parent().unwrap_or(root)
    }
    Ok(root.join("data/tunnels").join(name))
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WarpTransport {
    Quic,
    Http2,
}

#[allow(dead_code)]
pub fn acquire(name: &str, ip: Option<Ipv4Addr>) -> io::Result<File> {
    acquire_content(name, ip.map(|value| value.to_string()).as_deref())
}

/// The H3 lease format remains compatible. Old services will reject the H2
/// lease instead of silently installing the wrong protocol's exclusion.
pub fn acquire_warp(ip: Ipv4Addr, transport: WarpTransport) -> io::Result<File> {
    let value = match transport {
        WarpTransport::Quic => ip.to_string(),
        WarpTransport::Http2 => format!("tcp:{ip}"),
    };
    acquire_content("warp.lock", Some(&value))
}

fn acquire_content(name: &str, value: Option<&str>) -> io::Result<File> {
    let p = path(name)?;
    std::fs::create_dir_all(p.parent().unwrap())?;
    let mut options = OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1); // FILE_SHARE_READ
    }
    let mut file = options.write(true).create(true).truncate(true).open(p)?;
    if let Some(value) = value {
        write!(file, "{value}")?;
        file.flush()?;
    }
    Ok(file)
}
pub fn active(name: &str) -> bool {
    let Ok(p) = path(name) else { return false };
    matches!(OpenOptions::new().write(true).open(p),Err(e) if e.raw_os_error()==Some(32))
}
/// Experimental coexistence is valid only for the one built-in sing-box TUN.
#[cfg(windows)]
#[link(name = "vpn_guard", kind = "static")]
extern "C" {
    fn vpn_coexist_interface_index(index: *mut u32) -> u32;
}

fn tun_interface_index() -> io::Result<u32> {
    #[cfg(windows)]
    {
        let mut index=0;
        let error=unsafe { vpn_coexist_interface_index(&mut index) };
        if error!=0 { return Err(io::Error::from_raw_os_error(error as i32)); }
        if index==0 { return Err(io::Error::other("TUN interface index is zero")); }
        Ok(index)
    }
    #[cfg(not(windows))]
    Err(io::Error::other("TUN coexistence is Windows-only"))
}

fn parse_tun_lease(value: &str) -> io::Result<(u32,Ipv4Addr)> {
    let (index,ip)=value.strip_prefix("v1:").and_then(|v|v.split_once(':'))
        .ok_or_else(||io::Error::other("Invalid TUN coexistence lease"))?;
    let index=index.parse::<u32>().map_err(io::Error::other)?;
    let ip=ip.parse::<Ipv4Addr>().map_err(io::Error::other)?;
    if index==0 || ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() ||
        ip.is_broadcast() || ip.is_link_local() {
        return Err(io::Error::other("Invalid TUN coexistence interface or endpoint"));
    }
    Ok((index,ip))
}

pub fn acquire_tun_coexist(endpoint: Ipv4Addr) -> io::Result<File> {
    if !active("tun.lock") { return Err(io::Error::other("TUN ownership is missing")); }
    let value=format!("v1:{}:{endpoint}",tun_interface_index()?);
    parse_tun_lease(&value)?;
    acquire_content("tun-coexist.lock",Some(&value))
}

fn read_tun_coexist() -> io::Result<(u32,Ipv4Addr)> {
    if !active("tun.lock") || !active("tun-coexist.lock") {
        return Err(io::Error::other("TUN coexistence is not active"));
    }
    let (index,endpoint)=parse_tun_lease(&std::fs::read_to_string(path("tun-coexist.lock")?)?)?;
    if tun_interface_index()?!=index { return Err(io::Error::other("TUN interface changed")); }
    Ok((index,endpoint))
}

pub fn tun_coexist_ready() -> bool { read_tun_coexist().is_ok() }

/// Protect the virtual adapter, its assigned IPv4/IPv6 range and the pinned
/// outer transport. No system route is changed by this filter.
pub(crate) fn apply_tun(args:&mut Vec<String>,index:u32,ip:Ipv4Addr)->io::Result<()> {
    parse_tun_lease(&format!("v1:{index}:{ip}"))?;
    // WinDivert's filter language permits negating a field, but not a
    // parenthesized expression. Write the complementary tests explicitly.
    let rule=format!("(ifIdx != {index} and (!ip or (ip.SrcAddr != {ip} and ip.DstAddr != {ip} and (ip.SrcAddr < 172.29.254.0 or ip.SrcAddr > 172.29.254.3) and (ip.DstAddr < 172.29.254.0 or ip.DstAddr > 172.29.254.3))) and (!ipv6 or ((ipv6.SrcAddr < fdfe:dcba:9876:: or ipv6.SrcAddr > fdfe:dcba:9876::3) and (ipv6.DstAddr < fdfe:dcba:9876:: or ipv6.DstAddr > fdfe:dcba:9876::3))))");
    append_raw_filter(args,&rule)
}

pub fn exclusion(args: &mut Vec<String>) -> io::Result<()> {
    if active("warp.lock") {
        let (ip, transport) = parse_warp_lease(&std::fs::read_to_string(path("warp.lock")?)?)?;
        apply(args, ip, transport)?;
    }
    if active("tun.lock") {
        let (index,endpoint)=read_tun_coexist()?;
        apply_tun(args,index,endpoint)?;
    }
    Ok(())
}
fn parse_warp_lease(value: &str) -> io::Result<(Ipv4Addr, WarpTransport)> {
    let (address, transport) = match value.strip_prefix("tcp:") {
        Some(ip) => (ip, WarpTransport::Http2),
        None => (value, WarpTransport::Quic),
    };
    Ok((address.parse().map_err(io::Error::other)?, transport))
}
pub(crate) fn apply(args: &mut Vec<String>, ip: Ipv4Addr, transport: WarpTransport) -> io::Result<()> {
    let protocol = match transport {
        WarpTransport::Quic => "udp",
        WarpTransport::Http2 => "tcp",
    };
    // Explicit complement: keep other protocols, IPv6 and other endpoints.
    let rule=format!("(!{protocol} or !ip or ((ip.DstAddr != {ip} or {protocol}.DstPort != 443) and (ip.SrcAddr != {ip} or {protocol}.SrcPort != 443)))");
    append_raw_filter(args,&rule)
}
fn append_raw_filter(args:&mut Vec<String>,rule:&str)->io::Result<()> {
    if let Some(arg) = args.iter_mut().find(|a| a.starts_with("--wf-raw-filter=")) {
        let old = arg.trim_start_matches("--wf-raw-filter=");
        if old.starts_with('@') {
            return Err(io::Error::other("VPN/WARP: внешний фильтр WinDivert"));
        }
        *arg = format!("--wf-raw-filter=({old}) and {rule}");
    } else {
        args.push(format!("--wf-raw-filter={rule}"))
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_existing_filter() {
        let mut args = vec!["--wf-raw-filter=outbound".into()];
        apply(&mut args, "192.0.2.1".parse().unwrap(), WarpTransport::Quic).unwrap();
        assert_eq!(args.len(), 1);
        assert!(args[0].contains("(outbound) and (!udp"));
        assert!(args[0].contains("udp.DstPort != 443"));
    }
    #[test]
    fn http2_exclusion_is_scoped_to_tcp_endpoint_and_unchanged_legacy_lease() {
        let (ip, mode) = parse_warp_lease("192.0.2.1").unwrap();
        assert_eq!(mode, WarpTransport::Quic);
        assert_eq!(
            parse_warp_lease("tcp:192.0.2.1").unwrap(),
            (ip, WarpTransport::Http2)
        );
        assert!(parse_warp_lease("tcp:192.0.2.1 or true").is_err());
        let mut args = vec!["--wf-raw-filter=outbound".into()];
        apply(&mut args, ip, WarpTransport::Http2).unwrap();
        assert_eq!(args[0], "--wf-raw-filter=(outbound) and (!tcp or !ip or ((ip.DstAddr != 192.0.2.1 or tcp.DstPort != 443) and (ip.SrcAddr != 192.0.2.1 or tcp.SrcPort != 443)))");
        let mut external = vec!["--wf-raw-filter=@external.txt".into()];
        assert!(apply(&mut external, ip, WarpTransport::Http2).is_err());
        assert_eq!(
            external,
            vec![String::from("--wf-raw-filter=@external.txt")]
        );
    }
    #[test]
    fn tun_lease_is_typed_and_filter_protects_adapter_and_endpoint() {
        assert_eq!(parse_tun_lease("v1:42:192.0.2.1").unwrap(),(42,"192.0.2.1".parse().unwrap()));
        for invalid in ["v1:0:192.0.2.1","v1:2:127.0.0.1","v1:42:192.0.2.1 or true","v2:42:192.0.2.1"] {
            assert!(parse_tun_lease(invalid).is_err());
        }
        let mut args=vec!["--wf-raw-filter=outbound".into()];
        apply_tun(&mut args,42,"192.0.2.1".parse().unwrap()).unwrap();
        assert_eq!(args.len(),1);
        assert!(args[0].contains("(outbound) and (ifIdx != 42"));
        assert!(args[0].contains("ip.SrcAddr != 192.0.2.1"));
        assert!(args[0].contains("ip.DstAddr != 192.0.2.1"));
        assert!(args[0].contains("ipv6.DstAddr > fdfe:dcba:9876::3"));
    }
    #[cfg(windows)]
    #[test]
    fn stale_file_is_inactive() {
        let name = "test-lease.lock";
        let lease = acquire(name, None).unwrap();
        assert!(active(name));
        drop(lease);
        assert!(!active(name));
        std::fs::remove_file(path(name).unwrap()).unwrap()
    }
}
