//! Tailscale self-update: check pkgs.tailscale.com, verify signature, silent MSI install.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::platform::settings::{settings_snapshot, update_settings};

static BUSY: AtomicBool = AtomicBool::new(false);
const MSI_BASE: &str = "https://pkgs.tailscale.com/stable/";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TailscaleUpdateStatus {
    pub installed_version: Option<String>,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub auto_update: bool,
    pub last_check: Option<u64>,
    pub last_error: Option<String>,
    pub busy: bool,
}

#[derive(Debug, Deserialize)]
struct StableIndex {
    #[serde(rename = "MSIsVersion")]
    msis_version: Option<String>,
    #[serde(rename = "MSIs")]
    msis: Option<StableMsis>,
}

#[derive(Debug, Deserialize)]
struct StableMsis {
    amd64: Option<String>,
}

struct BusyGuard;
impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
    }
}

fn acquire_busy() -> Result<BusyGuard, String> {
    BUSY.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .map(|_| BusyGuard)
        .map_err(|_| "TAILSCALE_UPDATE_BUSY: another Tailscale update is already running".into())
}

/// Stable `X.Y.Z` from the first line of `tailscale version`.
pub fn installed_version_from_cli(output: &str) -> Option<String> {
    let first = output.lines().next()?.trim();
    let version = first.split_whitespace().next()?;
    if is_semver(version) {
        Some(version.to_string())
    } else {
        None
    }
}

fn is_semver(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let mut it = s.split('.');
    let a = it.next()?.parse().ok()?;
    let b = it.next()?.parse().ok()?;
    let c = it.next()?.parse().ok()?;
    if it.next().is_some() {
        return None;
    }
    Some((a, b, c))
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

async fn installed_version() -> Option<String> {
    let out = crate::tailscale::cli::run_cli(&["version".into()], Duration::from_secs(5))
        .await
        .ok()?;
    installed_version_from_cli(&out)
}

struct StableRelease {
    version: String,
    url: String,
}

fn parse_stable_index(body: &str) -> Result<StableRelease, String> {
    let idx: StableIndex =
        serde_json::from_str(body).map_err(|e| format!("bad stable index: {e}"))?;
    let file = idx
        .msis
        .and_then(|m| m.amd64)
        .filter(|f| !f.is_empty() && !f.contains('/') && !f.contains('\\') && !f.contains(".."))
        .ok_or_else(|| "stable index has no amd64 MSI".to_string())?;
    let version = idx
        .msis_version
        .filter(|v| is_semver(v))
        .or_else(|| {
            let v = file
                .strip_prefix("tailscale-setup-")?
                .strip_suffix("-amd64.msi")?;
            is_semver(v).then(|| v.to_string())
        })
        .ok_or_else(|| "stable index has no valid version".to_string())?;
    Ok(StableRelease {
        url: format!("{MSI_BASE}{file}"),
        version,
    })
}

async fn fetch_stable(client: &reqwest::Client) -> Result<StableRelease, String> {
    let resp = client
        .get("https://pkgs.tailscale.com/stable/?mode=json")
        .header("User-Agent", "zapret2-tailscale-updater")
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("tailscale update check failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("tailscale update check failed: HTTP {}", resp.status()));
    }
    parse_stable_index(&resp.text().await.map_err(|e| e.to_string())?)
}

async fn latest_version() -> Result<StableRelease, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    fetch_stable(&client).await
}

const PS_VERIFY: &str = r#"$ErrorActionPreference='Stop'; $s=Get-AuthenticodeSignature -LiteralPath $env:Z2_MSI; if($s.Status -ne 'Valid'){ Write-Output ('BAD_STATUS:'+$s.Status); exit 1 }; $subj=$s.SignerCertificate.Subject; if($subj -notmatch 'O=Tailscale[ ,]+Inc'){ Write-Output ('BAD_SUBJECT:'+$subj); exit 1 }; Write-Output 'OK'"#;

/// Verify Authenticode signature and that the signer is Tailscale Inc.
pub fn verify_msi_signature(path: &std::path::Path) -> Result<(), String> {
    // shortcut: PowerShell Get-AuthenticodeSignature; replace with WinVerifyTrust if PowerShell is unavailable
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", PS_VERIFY])
        .env("Z2_MSI", path)
        .output()
        .map_err(|e| format!("signature check failed to start: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.success() && stdout.trim().ends_with("OK") {
        Ok(())
    } else {
        Err(format!(
            "MSI signature rejected: {} {}",
            stdout.trim(),
            stderr.trim()
        ))
    }
}

/// The official tray auto-starts from the common Startup folder; this app owns the UI, so drop the shortcut.
fn remove_tray_autostart() {
    if let Ok(program_data) = std::env::var("ProgramData") {
        let _ = std::fs::remove_file(
            std::path::Path::new(&program_data)
                .join(r"Microsoft\Windows\Start Menu\Programs\StartUp\Tailscale.lnk"),
        );
    }
}

fn update_work_dir() -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join(format!("zapret2-ts-update-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

async fn download_msi(client: &reqwest::Client, url: &str, dest: &std::path::Path) -> Result<(), String> {
    let resp = client
        .get(url)
        .header("User-Agent", "zapret2-tailscale-updater")
        .timeout(Duration::from_secs(600))
        .send()
        .await
        .map_err(|e| format!("MSI download failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("MSI download failed: HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| format!("MSI download failed: {e}"))?;
    if bytes.len() < 100_000 || bytes.len() > 300 * 1024 * 1024 {
        return Err("MSI download has unexpected size".into());
    }
    std::fs::write(dest, &bytes).map_err(|e| format!("MSI write failed: {e}"))
}

#[cfg(windows)]
fn run_msiexec(msi: &std::path::Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let status = std::process::Command::new("msiexec.exe")
        .args(["/qn", "/norestart", "/i"])
        .arg(msi)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("msiexec failed to start: {e}"))?;
    // 0 = success, 3010 = reboot required (service is restarted, not rebooted here)
    if status.success() || status.code() == Some(3010) {
        Ok(())
    } else {
        Err(format!("msiexec failed with code {:?}", status.code()))
    }
}

#[cfg(not(windows))]
fn run_msiexec(_msi: &std::path::Path) -> Result<(), String> {
    Err("Tailscale auto-update is supported on Windows only".into())
}

fn set_error(msg: Option<String>) {
    let _ = update_settings(|s| {
        s.tailscale_last_update_error = msg.clone();
    });
}

async fn do_check(record: bool) -> Result<(Option<String>, String, bool), String> {
    let installed = installed_version().await;
    let stable = latest_version().await?;
    let available = match &installed {
        Some(v) => match (parse_version(v), parse_version(&stable.version)) {
            (Some(a), Some(b)) => b > a,
            _ => false,
        },
        None => false,
    };
    if record {
        let now = unix_now();
        let _ = update_settings(|s| {
            s.tailscale_last_update_check = Some(now);
            s.tailscale_last_update_error = None;
        });
    }
    Ok((installed, stable.version, available))
}

pub fn tailscale_update_status() -> TailscaleUpdateStatus {
    let s = settings_snapshot();
    TailscaleUpdateStatus {
        installed_version: None,
        latest_version: None,
        update_available: false,
        auto_update: s.tailscale_auto_update_enabled,
        last_check: s.tailscale_last_update_check,
        last_error: s.tailscale_last_update_error.clone(),
        busy: BUSY.load(Ordering::SeqCst),
    }
}

pub async fn get_tailscale_update_status() -> Result<TailscaleUpdateStatus, String> {
    let mut status = tailscale_update_status();
    if !status.busy {
        // Installed version is local and cheap; latest is fetched on explicit checks / install.
        let _ = crate::tailscale::cli::run_cli(&["version".into()], Duration::from_secs(5))
            .await
            .map(|out| status.installed_version = installed_version_from_cli(&out));
    }
    Ok(status)
}

pub async fn set_tailscale_auto_update(enabled: bool) -> Result<bool, String> {
    let _ = update_settings(|s| s.tailscale_auto_update_enabled = enabled);
    Ok(enabled)
}

pub async fn check_tailscale_update() -> Result<TailscaleUpdateStatus, String> {
    let _guard = acquire_busy()?;
    let res = do_check(true).await;
    let mut status = tailscale_update_status();
    match res {
        Ok((installed, latest, available)) => {
            status.installed_version = installed;
            status.latest_version = Some(latest);
            status.update_available = available;
            Ok(status)
        }
        Err(e) => {
            set_error(Some(e.clone()));
            status.last_error = Some(e);
            Ok(status)
        }
    }
}

pub async fn install_tailscale_update() -> Result<TailscaleUpdateStatus, String> {
    let _guard = acquire_busy()?;
    let installed = installed_version().await;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| e.to_string())?;
    let stable = match fetch_stable(&client).await {
        Ok(s) => s,
        Err(e) => {
            set_error(Some(e.clone()));
            return Err(e);
        }
    };
    let available = match &installed {
        Some(v) => match (parse_version(v), parse_version(&stable.version)) {
            (Some(a), Some(b)) => b > a,
            _ => false,
        },
        None => true,
    };
    if !available {
        let _ = update_settings(|s| {
            s.tailscale_last_update_check = Some(unix_now());
            s.tailscale_last_update_error = None;
        });
        let mut st = tailscale_update_status();
        st.installed_version = installed;
        st.latest_version = Some(stable.version);
        return Ok(st);
    }
    let dir = update_work_dir()?;
    let msi = dir.join("tailscale-setup.msi");
    let result = async {
        download_msi(&client, &stable.url, &msi).await?;
        verify_msi_signature(&msi)?;
        run_msiexec(&msi)?;
        // Wait for tailscaled to come back (up to ~60s).
        let mut ready = false;
        for _ in 0..30 {
            if crate::tailscale::cli::status_json().await.is_ok() {
                ready = true;
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        if !ready {
            return Err("Tailscale service did not come back after update".into());
        }
        let _ = crate::tailscale::cli::set_self_update_flags().await;
        let _ = crate::tailscale::cli::run_cli(&["set".into(), "--auto-update=false".into()], Duration::from_secs(10)).await;
        remove_tray_autostart();
        Ok::<(), String>(())
    }
    .await;
    let _ = std::fs::remove_dir_all(&dir);
    match result {
        Ok(()) => {
            let _ = update_settings(|s| {
                s.tailscale_last_update_check = Some(unix_now());
                s.tailscale_last_update_error = None;
            });
            let mut st = tailscale_update_status();
            st.installed_version = installed_version().await;
            st.latest_version = Some(stable.version);
            st.update_available = false;
            Ok(st)
        }
        Err(e) => {
            set_error(Some(e.clone()));
            Err(e)
        }
    }
}

/// Daily auto-check hook: runs check when enabled and last check is older than 24h.
pub async fn auto_check_if_due() {
    let s = settings_snapshot();
    if !s.tailscale_auto_update_enabled {
        return;
    }
    let now = unix_now();
    if let Some(last) = s.tailscale_last_update_check {
        if now.saturating_sub(last) < 24 * 3600 {
            return;
        }
    }
    let _guard = match acquire_busy() {
        Ok(g) => g,
        Err(_) => return,
    };
    if let Err(e) = do_check(true).await {
        set_error(Some(e));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_installed_version_from_cli() {
        assert_eq!(
            installed_version_from_cli("1.104.7\n  tailscale commit: abc\ngo: 1.2\n"),
            Some("1.104.7".into())
        );
        assert_eq!(installed_version_from_cli(""), None);
        assert_eq!(installed_version_from_cli("garbage line"), None);
    }

    #[test]
    fn parses_stable_index() {
        let body = r#"{"MSIsVersion":"1.106.6","MSIs":{"amd64":"tailscale-setup-1.106.6-amd64.msi"}}"#;
        let r = parse_stable_index(body).unwrap();
        assert_eq!(r.version, "1.106.6");
        assert_eq!(r.url, "https://pkgs.tailscale.com/stable/tailscale-setup-1.106.6-amd64.msi");
        assert!(parse_stable_index(r#"{"MSIs":{"amd64":"../evil.msi"}}"#).is_err());
        assert!(parse_stable_index("{}").is_err());
    }

    #[test]
    fn compares_versions() {
        assert!(parse_version("1.106.6") > parse_version("1.104.7"));
        assert_eq!(parse_version("1.2"), None);
    }
}
