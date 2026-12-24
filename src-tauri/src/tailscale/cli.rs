//! Thin, shell-free wrapper around the official `tailscale.exe` CLI.
//!
//! Every argument is passed as a separate argv entry; values that can come
//! from the UI are validated before they reach the CLI.

use std::path::PathBuf;
use std::time::Duration;

use serde::Deserialize;
use tokio::process::Command;

use super::types::RawStatus;

const CLI_TIMEOUT: Duration = Duration::from_secs(8);
pub const STATUS_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliErrorKind {
    NotInstalled,
    ServiceDown,
    Failed,
}

#[derive(Debug, Clone)]
pub struct CliError {
    pub kind: CliErrorKind,
    pub message: String,
}

impl CliError {
    fn not_installed(path: &std::path::Path) -> Self {
        Self {
            kind: CliErrorKind::NotInstalled,
            message: format!("Tailscale CLI не найден: {}", path.display()),
        }
    }
}

pub fn tailscale_exe() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(root) = std::env::var("ProgramFiles") {
            let p = PathBuf::from(root).join("Tailscale").join("tailscale.exe");
            if p.exists() {
                return p;
            }
        }
        let fallback = PathBuf::from(r"C:\Program Files\Tailscale\tailscale.exe");
        if fallback.exists() {
            return fallback;
        }
        fallback
    }
    #[cfg(not(windows))]
    {
        for candidate in ["/usr/bin/tailscale", "/usr/local/bin/tailscale", "/opt/homebrew/bin/tailscale"] {
            let p = PathBuf::from(candidate);
            if p.exists() {
                return p;
            }
        }
        PathBuf::from("tailscale")
    }
}

pub fn is_installed() -> bool {
    let exe = tailscale_exe();
    exe.is_absolute() && exe.exists() || (!exe.is_absolute() && which_in_path("tailscale"))
}

fn which_in_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|dir| dir.join(name).is_file())
        })
        .unwrap_or(false)
}

fn classify_failure(exe: &std::path::Path, stderr: &str, stdout: &str) -> CliError {
    let message = if !stderr.trim().is_empty() {
        stderr.trim().to_string()
    } else if !stdout.trim().is_empty() {
        stdout.trim().to_string()
    } else {
        "tailscale CLI завершился с ошибкой".to_string()
    };
    if !exe.exists() {
        return CliError::not_installed(exe);
    }
    let lower = message.to_lowercase();
    let service_down = lower.contains("local tailscaled")
        || lower.contains("tailscaled")
        || lower.contains("connection refused")
        || lower.contains("daemon")
            && (lower.contains("not running") || lower.contains("unavailable"));
    CliError {
        kind: if service_down {
            CliErrorKind::ServiceDown
        } else {
            CliErrorKind::Failed
        },
        message,
    }
}

pub async fn run_cli(args: &[String], timeout: Duration) -> Result<String, CliError> {
    let exe = tailscale_exe();
    if !is_installed() {
        return Err(CliError::not_installed(&exe));
    }
    let mut cmd = Command::new(&exe);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW: no console flash from a GUI / service poll.
        cmd.creation_flags(0x0800_0000);
    }
    let child = cmd.spawn().map_err(|e| CliError {
        kind: if !exe.exists() {
            CliErrorKind::NotInstalled
        } else {
            CliErrorKind::Failed
        },
        message: format!("Не удалось запустить tailscale: {e}"),
    })?;
    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| CliError {
            kind: CliErrorKind::ServiceDown,
            message: "tailscale CLI не ответил вовремя".to_string(),
        })?
        .map_err(|e| CliError {
            kind: CliErrorKind::Failed,
            message: format!("Ошибка запуска tailscale: {e}"),
        })?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
        return Err(classify_failure(&exe, &stderr, &stdout));
    }
    Ok(stdout)
}

pub async fn status_json() -> Result<RawStatus, CliError> {
    let out = run_cli(&["status".into(), "--json".into()], STATUS_TIMEOUT).await?;
    serde_json::from_str::<RawStatus>(&out).map_err(|e| CliError {
        kind: CliErrorKind::Failed,
        message: format!("Не удалось разобрать tailscale status --json: {e}"),
    })
}

pub async fn cli_version() -> Option<String> {
    let out = run_cli(&["version".into()], STATUS_TIMEOUT).await.ok()?;
    out.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.trim_start_matches('v').to_string())
}

fn non_empty_arg(value: &str, what: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() || value.len() > 256 {
        return Err(format!("Некорректное значение {what}"));
    }
    if !value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '_'))
    {
        return Err(format!("Некорректное значение {what}"));
    }
    Ok(value.to_string())
}

pub fn validate_routes(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.len() > 2048 {
        return Err("Слишком длинный список маршрутов".to_string());
    }
    let mut routes = Vec::new();
    for part in trimmed.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err("Пустой элемент в списке маршрутов".to_string());
        }
        let (addr, prefix) = part
            .split_once('/')
            .ok_or_else(|| format!("Маршрут должен быть в формате CIDR: {part}"))?;
        let ip: std::net::IpAddr = addr
            .parse()
            .map_err(|_| format!("Некорректный IP в маршруте: {part}"))?;
        let prefix: u8 = prefix
            .parse()
            .map_err(|_| format!("Некорректный префикс маршрута: {part}"))?;
        let max = if ip.is_ipv4() { 32 } else { 128 };
        if prefix > max {
            return Err(format!("Префикс маршрута вне диапазона: {part}"));
        }
        routes.push(part.to_string());
    }
    Ok(routes.join(","))
}

/// Resolves an exit-node argument for `tailscale set --exit-node`: the CLI
/// takes an IP or peer hostname, while the UI and tray pass the node ID.
pub fn resolve_exit_node_arg(value: &str, peers: &[super::types::RawNode]) -> String {
    peers
        .iter()
        .find(|p| p.id == value)
        .and_then(|p| p.tailscale_ips.first().cloned())
        .unwrap_or_else(|| value.to_string())
}

pub async fn set_exit_node(target: Option<&str>) -> Result<(), String> {
    let value = match target {
        Some(t) => non_empty_arg(t, "exit-node")?,
        None => String::new(),
    };
    let value = if value.is_empty() {
        value
    } else if let Ok(status) = status_json().await {
        resolve_exit_node_arg(&value, &status.peers())
    } else {
        value
    };
    run_cli(
        &["set".into(), format!("--exit-node={value}")],
        CLI_TIMEOUT,
    )
    .await
    .map(|_| ())
    .map_err(|e| e.message)
}

pub async fn down() -> Result<(), String> {
    run_cli(&["down".into()], Duration::from_secs(15))
        .await
        .map(|_| ())
        .map_err(|e| e.message)
}

pub async fn logout() -> Result<(), String> {
    run_cli(&["logout".into()], Duration::from_secs(15))
        .await
        .map(|_| ())
        .map_err(|e| e.message)
}

fn cli_diagnostic(stderr: &str, stdout: &str) -> String {
    let text = if stderr.trim().is_empty() { stdout } else { stderr };
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = flat.chars().take(300).collect();
    if short.is_empty() {
        "нет вывода ошибки".to_string()
    } else {
        short
    }
}

/// A running `tailscale up --json` must stay alive until the browser login
/// finishes: passing `--timeout` makes the CLI roll the login back on exit,
/// which invalidated the URL and dropped the key login. Keeping one child
/// also lets repeated Connect clicks reuse the same sign-in URL.
static LOGIN_CHILD: tokio::sync::Mutex<Option<tokio::process::Child>> =
    tokio::sync::Mutex::const_new(None);

async fn failed_child_diagnostic(child: tokio::process::Child) -> String {
    match child.wait_with_output().await {
        Ok(output) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            cli_diagnostic(&stderr, &stdout)
        }
        Err(e) => format!("не удалось получить вывод tailscale up: {e}"),
    }
}

/// Starts (or reuses) an interactive `tailscale up --json`, waits for the
/// daemon to publish a fresh login URL and leaves the child running so the
/// sign-in stays valid until it is completed in the browser.
pub async fn up_and_get_auth_url() -> Result<Option<String>, String> {
    let exe = tailscale_exe();
    if !is_installed() {
        return Err(format!("Tailscale CLI не найден: {}", exe.display()));
    }
    let mut slot = LOGIN_CHILD.lock().await;
    if let Some(child) = slot.as_mut() {
        match child.try_wait() {
            Ok(None) => {
                if let Ok(status) = status_json().await {
                    if status.backend_state == "Running" {
                        return Ok(None);
                    }
                    if !status.auth_url.is_empty() {
                        return Ok(Some(status.auth_url));
                    }
                }
                return Err("tailscale up уже ожидает подтверждения входа, ссылка ещё не готова — повторите через пару секунд".to_string());
            }
            Ok(Some(exit)) => {
                let child = slot.take().expect("child was checked");
                if exit.success() {
                    return Ok(None);
                }
                let diag = failed_child_diagnostic(child).await;
                return Err(format!("tailscale up завершился с ошибкой: {diag}"));
            }
            Err(_) => {
                slot.take();
            }
        }
    }
    if let Ok(status) = status_json().await {
        if status.backend_state == "Running" {
            return Ok(None);
        }
    }
    let _ = set_self_update_flags().await;
    let mut cmd = Command::new(&exe);
    cmd.args(["up", "--json"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(false);
    #[cfg(windows)]
    {
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Не удалось запустить tailscale up: {e}"))?;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if let Ok(status) = status_json().await {
            if status.backend_state == "Running" {
                return Ok(None);
            }
            if !status.auth_url.is_empty() {
                let url = status.auth_url.clone();
                *slot = Some(child);
                return Ok(Some(url));
            }
        }
        match child.try_wait() {
            Ok(Some(exit)) => {
                if exit.success() {
                    return Ok(None);
                }
                let diag = failed_child_diagnostic(child).await;
                return Err(format!("tailscale up завершился с ошибкой: {diag}"));
            }
            Ok(None) => {}
            Err(e) => return Err(format!("Ошибка ожидания tailscale up: {e}")),
        }
    }
    *slot = Some(child);
    Err("tailscale up запущен, но ссылка входа не появилась. Нажмите «Подключить» ещё раз.".to_string())
}

/// Only official Tailscale pages and the project's own links may be opened
/// from the Tailscale tab.
pub fn validate_external_url(url: &str) -> Result<String, String> {
    const ALLOWED: [&str; 5] = [
        "https://login.tailscale.com/",
        "https://controlplane.tailscale.com/",
        "https://console.tailscale.com/",
        "https://github.com/",
        "https://one.one.one.one/",
    ];
    let url = url.trim();
    if url.len() > 2048
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
        || !ALLOWED.iter().any(|prefix| url.starts_with(prefix))
    {
        return Err("Недопустимый адрес для открытия в браузере".to_string());
    }
    Ok(url.to_string())
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PrefsPatch {
    pub exit_node_allow_lan_access: Option<bool>,
    pub advertise_exit_node: Option<bool>,
    pub advertise_routes: Option<String>,
    pub accept_routes: Option<bool>,
    pub accept_dns: Option<bool>,
    pub ssh: Option<bool>,
    pub shields_up: Option<bool>,
    pub unattended: Option<bool>,
}

impl PrefsPatch {
    pub fn to_set_args(&self) -> Result<Vec<String>, String> {
        let mut args: Vec<String> = vec!["set".into()];
        fn push_bool(args: &mut Vec<String>, flag: &str, value: Option<bool>) {
            if let Some(v) = value {
                args.push(format!("--{flag}={v}"));
            }
        }
        push_bool(&mut args, "exit-node-allow-lan-access", self.exit_node_allow_lan_access);
        push_bool(&mut args, "advertise-exit-node", self.advertise_exit_node);
        if let Some(routes) = &self.advertise_routes {
            let validated = validate_routes(routes)?;
            args.push(format!("--advertise-routes={validated}"));
        }
        push_bool(&mut args, "accept-routes", self.accept_routes);
        push_bool(&mut args, "accept-dns", self.accept_dns);
        push_bool(&mut args, "ssh", self.ssh);
        push_bool(&mut args, "shields-up", self.shields_up);
        push_bool(&mut args, "unattended", self.unattended);
        Ok(args)
    }
}

pub async fn apply_prefs(patch: &PrefsPatch) -> Result<(), String> {
    let args = patch.to_set_args()?;
    if args.len() == 1 {
        return Ok(());
    }
    run_cli(&args, Duration::from_secs(15))
        .await
        .map(|_| ())
        .map_err(|e| e.message)
}

/// Reads only the user-facing preference fields from `tailscale debug prefs`.
/// Private keys in that JSON are intentionally never deserialized or logged.
pub async fn prefs_state() -> Option<super::types::TailscalePrefsState> {
    let out = run_cli(
        &["debug".into(), "prefs".into()],
        STATUS_TIMEOUT,
    )
    .await
    .ok()?;
    let v: serde_json::Value = serde_json::from_str(&out).ok()?;
    let routes: Vec<String> = v
        .get("AdvertiseRoutes")
        .and_then(|r| r.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let advertise_exit_node = routes
        .iter()
        .any(|r| r == "0.0.0.0/0" || r == "::/0");
    let advertise_routes = routes
        .into_iter()
        .filter(|r| r != "0.0.0.0/0" && r != "::/0")
        .collect();
    let b = |key: &str| v.get(key).and_then(|x| x.as_bool()).unwrap_or(false);
    Some(super::types::TailscalePrefsState {
        accept_routes: b("RouteAll"),
        exit_node_allow_lan_access: b("ExitNodeAllowLANAccess"),
        accept_dns: b("CorpDNS"),
        ssh: b("RunSSH"),
        shields_up: b("ShieldsUp"),
        unattended: b("ForceDaemon"),
        advertise_exit_node,
        advertise_routes,
        auto_update: v.get("AutoUpdate").and_then(|a| a.get("Apply")).and_then(|x| x.as_bool()),
        update_check: v.get("AutoUpdate").and_then(|a| a.get("Check")).and_then(|x| x.as_bool()),
    })
}

/// Managed settings: disable Tailscale self-updates and enable Unattended Mode.
/// Without Unattended Mode the Windows service stops the backend as soon as
/// the official tray GUI (or the `tailscale up` CLI) disconnects, which
/// dropped logins and made the status fall back to "starting".
pub async fn set_self_update_flags() -> Result<(), String> {
    let args = vec![
        "set".to_string(),
        "--auto-update=false".to_string(),
        "--update-check=false".to_string(),
        "--unattended=true".to_string(),
    ];
    run_cli(&args, Duration::from_secs(15))
        .await
        .map(|_| ())
        .map_err(|e| e.message)
}

pub fn validate_auth_key(key: &str) -> Result<String, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("Введите ключ авторизации Tailscale".to_string());
    }
    if key.len() > 4096 || key.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Недопустимый ключ авторизации Tailscale".to_string());
    }
    Ok(key.to_string())
}

fn redact_secret(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        text.to_string()
    } else {
        text.replace(secret, "[redacted]")
    }
}

struct TempKeyFile(PathBuf);

impl Drop for TempKeyFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Logs in with a Tailscale auth key. The key is passed through a private
/// temp file (the CLI has no env key support on Windows) and removed on exit.
pub async fn up_with_auth_key(key: &str) -> Result<(), String> {
    let key = validate_auth_key(key)?;
    let exe = tailscale_exe();
    if !is_installed() {
        return Err(format!("Tailscale CLI не найден: {}", exe.display()));
    }
    if let Ok(status) = status_json().await {
        if status.backend_state == "Running" {
            return Ok(());
        }
    }
    // Keep the daemon running after this CLI process exits.
    let _ = set_self_update_flags().await;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let path = std::env::temp_dir().join(format!(
        "zapret2-tailscale-key-{}-{nanos}.tmp",
        std::process::id()
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("Не удалось создать временный файл для ключа: {e}"))?;
    std::io::Write::write_all(&mut file, key.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|e| {
            let _ = std::fs::remove_file(&path);
            format!("Не удалось записать ключ во временный файл: {e}")
        })?;
    drop(file);
    let _cleanup = TempKeyFile(path.clone());
    let file_arg = format!("--auth-key=file:{}", path.display());
    let mut cmd = Command::new(&exe);
    cmd.args(["up", file_arg.as_str()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        cmd.creation_flags(0x0800_0000);
    }
    let child = cmd
        .spawn()
        .map_err(|e| format!("Не удалось запустить tailscale up: {e}"))?;
    let output = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output())
        .await
        .map_err(|_| "tailscale up не ответил вовремя".to_string())?
        .map_err(|e| format!("Ошибка запуска tailscale up: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    if let Ok(status) = status_json().await {
        if status.backend_state == "Running" {
            return Ok(());
        }
    }
    let stdout = redact_secret(&String::from_utf8_lossy(&output.stdout), &key);
    let stderr = redact_secret(&String::from_utf8_lossy(&output.stderr), &key);
    Err(format!(
        "tailscale up завершился с ошибкой: {}",
        cli_diagnostic(&stderr, &stdout)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_validation_accepts_cidrs_and_empty() {
        assert_eq!(validate_routes("").unwrap(), "");
        assert_eq!(validate_routes("192.168.1.0/24, 10.0.0.0/8").unwrap(), "192.168.1.0/24,10.0.0.0/8");
        assert_eq!(validate_routes("fd00::/64").unwrap(), "fd00::/64");
    }

    #[test]
    fn routes_validation_rejects_bad_values() {
        assert!(validate_routes("192.168.1.1").is_err());
        assert!(validate_routes("192.168.1.0/33").is_err());
        assert!(validate_routes("not-an-ip/24").is_err());
        assert!(validate_routes("10.0.0.0/8,").is_err());
    }

    #[test]
    fn prefs_patch_builds_single_argv_values() {
        let patch = PrefsPatch {
            advertise_exit_node: Some(true),
            advertise_routes: Some("10.0.0.0/8".into()),
            accept_dns: Some(false),
            ..Default::default()
        };
        let args = patch.to_set_args().unwrap();
        assert_eq!(args[0], "set");
        assert!(args.contains(&"--advertise-exit-node=true".to_string()));
        assert!(args.contains(&"--advertise-routes=10.0.0.0/8".to_string()));
        assert!(args.contains(&"--accept-dns=false".to_string()));
    }

    #[test]
    fn exit_node_rejects_control_chars() {
        assert!(non_empty_arg("node\n--foo", "exit-node").is_err());
        assert!(non_empty_arg("node-1.tailnet.ts.net", "exit-node").is_ok());
        assert!(non_empty_arg("", "exit-node").is_err());
    }

    #[test]
    fn external_url_allowlist_rejects_untrusted_targets() {
        assert!(validate_external_url("https://login.tailscale.com/a/abc123").is_ok());
        assert!(validate_external_url("https://login.tailscale.com/admin/machines").is_ok());
        assert!(validate_external_url("https://github.com/xrerobus/zapret2-tailscale").is_ok());
        assert!(validate_external_url("http://login.tailscale.com/a/abc").is_err());
        assert!(validate_external_url("https://login.tailscale.com.evil.test/").is_err());
        assert!(validate_external_url("https://login.tailscale.com/a/abc\ncalc").is_err());
    }

    #[test]
    fn exit_node_id_resolves_to_peer_ip() {
        let raw: crate::tailscale::types::RawStatus = serde_json::from_str(
            r#"{"BackendState":"Running","Peer":{
                "a":{"ID":"node-b","HostName":"ru","DNSName":"ru.tail.ts.net.","TailscaleIPs":["100.90.141.64"],"Online":true,"ExitNodeOption":true}
            }}"#,
        )
        .unwrap();
        let peers = raw.peers();
        assert_eq!(resolve_exit_node_arg("node-b", &peers), "100.90.141.64");
        assert_eq!(resolve_exit_node_arg("100.5.5.5", &peers), "100.5.5.5");
        assert_eq!(resolve_exit_node_arg("fn.tail.ts.net", &peers), "fn.tail.ts.net");
    }

    #[test]
    fn auth_key_is_trimmed_and_diagnostics_are_redacted() {
        assert_eq!(
            validate_auth_key("  tskey-auth-abc123  ").unwrap(),
            "tskey-auth-abc123"
        );
        assert!(validate_auth_key("   ").is_err());
        assert!(validate_auth_key("tskey-auth-abc\n--reset").is_err());
        assert!(validate_auth_key(&"a".repeat(4097)).is_err());
        let key = "tskey-auth-abc123";
        assert_eq!(
            redact_secret("invalid key tskey-auth-abc123 rejected", key),
            "invalid key [redacted] rejected"
        );
    }
}
