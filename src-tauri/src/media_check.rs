use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, sync::Mutex};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{timeout, Duration},
};

// Remember recent cancelled request IDs so that cancellation which arrives
// before the check command starts cannot be lost. Old cancellations never
// interrupt a later check. Keep storage bounded even for malformed IPC.
static CANCELLED: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

pub fn valid_request_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

pub fn cancelled(id: &str) -> bool {
    CANCELLED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|entry| entry == id)
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaResult {
    video: String,
    voice: String,
    startup_ms: Option<u32>,
    stalls: u16,
    ping: Option<u16>,
    loss: Option<f64>,
    jitter: Option<u16>,
}
impl MediaResult {
    fn valid(&self, goal: &str) -> bool {
        let video = match self.video.as_str() {
            "off" => goal == "discord" && self.startup_ms.is_none() && self.stalls == 0,
            "played" => goal != "discord",
            "failed" | "unknown" | "manual" => goal != "discord",
            _ => false,
        };
        let voice = match self.voice.as_str() {
            "off" => {
                goal == "youtube"
                    && self.ping.is_none()
                    && self.loss.is_none()
                    && self.jitter.is_none()
            }
            "both" | "oneway" | "bad" | "unknown" => goal != "youtube",
            _ => false,
        };
        video
            && voice
            && self.startup_ms.is_none_or(|n| n <= 180000)
            && self.loss.is_none_or(|v| (0.0..=100.0).contains(&v))
            && self.ping.unwrap_or(0) <= 10000
            && self.jitter.unwrap_or(0) <= 10000
    }
}
pub fn cancel(request_id: &str) -> Result<(), String> {
    if !valid_request_id(request_id) {
        return Err("invalid media request".into());
    }
    let mut ids = CANCELLED.lock().unwrap_or_else(|e| e.into_inner());
    if !ids.iter().any(|id| id == request_id) {
        if ids.len() >= 64 {
            ids.pop_front();
        }
        ids.push_back(request_id.to_owned());
    }
    Ok(())
}

async fn serve(mut stream: TcpStream, host: &str, path: &str, goal: &str) -> Option<MediaResult> {
    let mut buf = [0; 16384];
    let mut n = 0;
    while !buf[..n].windows(4).any(|s| s == b"\r\n\r\n") {
        let read = stream.read(&mut buf[n..]).await.ok()?;
        if read == 0 {
            return None;
        }
        n += read;
    }
    let headers = std::str::from_utf8(&buf[..n])
        .ok()?
        .split("\r\n\r\n")
        .next()?;
    let header = |key: &str| {
        headers
            .lines()
            .skip(1)
            .filter_map(|s| s.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.trim())
    };
    if header("host") != Some(host) {
        return None;
    }
    let line = headers.lines().next()?;
    let mut result = None;
    let body = if line == format!("GET {path} HTTP/1.1") {
        include_str!("media_check.html")
            .replace("__GOAL__", goal)
            .replace("__TRACE__", if cfg!(test) { "yes" } else { "no" })
    } else if line == format!("POST {path} HTTP/1.1")
        && header("origin")? == format!("http://{host}")
    {
        if cfg!(test) && header("x-player-state").is_some() {
            let values: Vec<i32> = serde_json::from_str(header("x-player-state")?).ok()?;
            eprintln!("player [phase,state,time,progress,stalls] {values:?}");
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .await
                .ok()?;
            return None;
        }
        let data: MediaResult = serde_json::from_str(header("x-measurement")?).ok()?;
        if !data.valid(goal) {
            return None;
        }
        result = Some(data);
        "ok".to_string()
    } else {
        return None;
    };
    let msg=format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Frame-Options: DENY\r\nReferrer-Policy: strict-origin\r\nConnection: close\r\n\r\n{body}",body.len());
    stream.write_all(msg.as_bytes()).await.ok()?;
    result
}
fn open_check(url: &str, chrome: bool) -> Result<(), String> {
    #[cfg(windows)]
    if chrome {
        for path in [
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        ] {
            if std::path::Path::new(path).is_file()
                && tauri_plugin_opener::open_url(url, Some(path)).is_ok()
            {
                return Ok(());
            }
        }
    }
    #[cfg(not(windows))]
    let _ = chrome;
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| e.to_string())
}
pub async fn check(
    goal: &str,
    chrome: bool,
    request_id: &str,
) -> Result<Option<MediaResult>, String> {
    if !matches!(goal, "all" | "youtube" | "discord") {
        return Err("invalid goal".into());
    }
    if !valid_request_id(request_id) {
        return Err("invalid media request".into());
    }
    if cancelled(request_id) {
        return Ok(None);
    }
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| e.to_string())?;
    let host = listener
        .local_addr()
        .map_err(|e| e.to_string())?
        .to_string();
    let path = format!("/check/{:032x}", rand::random::<u128>());
    if cancelled(request_id) {
        return Ok(None);
    }
    open_check(&format!("http://{host}{path}"), chrome)?;
    let wait = async {
        let mut jobs = tokio::task::JoinSet::new();
        loop {
            if cancelled(request_id) {
                return Ok(None);
            }
            tokio::select! {
                _=tokio::time::sleep(Duration::from_millis(250))=>{},
                conn=listener.accept(),if jobs.len()<8=>{
                    let (stream,_)=conn.map_err(|e|e.to_string())?;
                    let (h,p,g)=(host.clone(),path.clone(),goal.to_owned());
                    jobs.spawn(async move{timeout(Duration::from_secs(3),serve(stream,&h,&p,&g)).await.ok().flatten()});
                }
                r=jobs.join_next(),if !jobs.is_empty()=>{
                    if let Some(Ok(Some(value)))=r{
                        return Ok(if cancelled(request_id) { None } else { Some(value) });
                    }
                }
            }
        }
    };
    // The automatic video page submits after 45s; do not hold the engine
    // for three minutes if the browser never loads or JavaScript is disabled.
    timeout(
        Duration::from_secs(if goal == "youtube" { 50 } else { 180 }),
        wait,
    )
    .await
    .unwrap_or(Ok(None))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_measurements() {
        let mut m = MediaResult {
            video: "played".into(),
            voice: "both".into(),
            startup_ms: Some(1200),
            stalls: 0,
            ping: Some(31),
            loss: None,
            jitter: None,
        };
        assert!(m.valid("all"));
        assert!(!m.valid("youtube"));
        m.loss = Some(101.);
        assert!(!m.valid("all"));
        m.loss = None;
        m.startup_ms = Some(180001);
        assert!(!m.valid("all"));
    }
    #[tokio::test]
    async fn local_measurement_requires_expected_host_path_and_origin() {
        async fn exchange(
            host_override: Option<&str>,
            path: &str,
            origin_override: Option<&str>,
        ) -> Option<MediaResult> {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let host = address.to_string();
            let expected_path = "/check/test-nonce";
            let result = serde_json::json!({"video":"played","voice":"off","startup_ms":800,"stalls":0,"ping":null,"loss":null,"jitter":null});
            let request = format!("POST {path} HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nX-Measurement: {result}\r\nContent-Length: 0\r\n\r\n", host_override.unwrap_or(&host), origin_override.map(str::to_owned).unwrap_or_else(|| format!("http://{host}")));
            let client = tokio::spawn(async move {
                let mut stream = TcpStream::connect(address).await.unwrap();
                stream.write_all(request.as_bytes()).await.unwrap();
                let mut response = Vec::new();
                let _ = stream.read_to_end(&mut response).await;
            });
            let (stream, _) = listener.accept().await.unwrap();
            let value = timeout(
                Duration::from_secs(2),
                serve(stream, &host, expected_path, "youtube"),
            )
            .await
            .unwrap();
            client.await.unwrap();
            value
        }
        assert!(exchange(None, "/check/test-nonce", None).await.is_some());
        assert!(exchange(None, "/check/other-nonce", None).await.is_none());
        assert!(exchange(Some("example.invalid"), "/check/test-nonce", None)
            .await
            .is_none());
        assert!(
            exchange(None, "/check/test-nonce", Some("http://example.invalid"))
                .await
                .is_none()
        );
    }
    #[tokio::test]
    async fn cancellation_is_scoped_and_prevents_browser_launch() {
        let cancelled_id = format!("cancelled-{:x}", rand::random::<u64>());
        let next_id = format!("next-{:x}", rand::random::<u64>());
        assert!(cancel(&cancelled_id).is_ok());
        assert!(cancelled(&cancelled_id));
        assert!(!cancelled(&next_id));
        // Pre-cancelled invocation returns before binding or launching a browser.
        assert!(check("youtube", false, &cancelled_id)
            .await
            .unwrap()
            .is_none());
        assert!(cancel("bad request").is_err());
    }
    #[tokio::test]
    #[ignore = "interactive browser check only"]
    async fn manual_media_check() {
        let goal = std::env::var("ZAPRET_MEDIA_GOAL").unwrap_or_else(|_| "all".into());
        let result = check(
            &goal,
            std::env::var_os("ZAPRET_MEDIA_CHROME").is_some(),
            "manual-test",
        )
        .await
        .unwrap()
        .expect("No measurement received");
        println!("MEDIA {result:?}");
        if goal == "youtube" {
            assert_eq!(result.video, "played");
        }
    }
}
