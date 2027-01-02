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
pub fn exclusion(args: &mut Vec<String>) -> io::Result<()> {
    if !active("warp.lock") {
        return Ok(());
    }
    let (ip, transport) = parse_warp_lease(&std::fs::read_to_string(path("warp.lock")?)?)?;
    apply(args, ip, transport)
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
    // Explicit complement: WinDivert cannot negate an entire expression.
    let rule=format!("(!{protocol} or !ip or ((ip.DstAddr != {ip} or {protocol}.DstPort != 443) and (ip.SrcAddr != {ip} or {protocol}.SrcPort != 443)))");
    if let Some(arg) = args.iter_mut().find(|a| a.starts_with("--wf-raw-filter=")) {
        let old = arg.trim_start_matches("--wf-raw-filter=");
        if old.starts_with('@') {
            return Err(io::Error::other("WARP: внешний фильтр WinDivert"));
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
