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
#[allow(dead_code)]
pub fn acquire(name: &str, ip: Option<Ipv4Addr>) -> io::Result<File> {
    let p = path(name)?;
    std::fs::create_dir_all(p.parent().unwrap())?;
    let mut options = OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1); // FILE_SHARE_READ
    }
    let mut file = options.write(true).create(true).truncate(true).open(p)?;
    if let Some(ip) = ip {
        write!(file, "{ip}")?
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
    let ip = std::fs::read_to_string(path("warp.lock")?)?
        .parse::<Ipv4Addr>()
        .map_err(io::Error::other)?;
    apply(args, ip)
}
fn apply(args: &mut Vec<String>, ip: Ipv4Addr) -> io::Result<()> {
    let rule=format!("not (udp and ((ip.DstAddr == {ip} and udp.DstPort == 443) or (ip.SrcAddr == {ip} and udp.SrcPort == 443)))");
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
        apply(&mut args, "192.0.2.1".parse().unwrap()).unwrap();
        assert_eq!(args.len(), 1);
        assert!(args[0].contains("(outbound) and not"));
        assert!(args[0].contains("udp.DstPort == 443"));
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
