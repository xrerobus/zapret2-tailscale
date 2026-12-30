//! Optional finalist diagnostics. No account, cookies, audio or saved playback URLs.
use futures_util::StreamExt;
use serde::Serialize;
use std::time::{Duration, Instant};
use tokio::time::timeout;

#[derive(Debug, Serialize)]
pub struct Checks {
    pub gateway_ms: Option<u64>,
    pub udp_received: Option<u8>,
    pub video_mbps: Option<f64>,
    pub video_attempted: bool,
    pub video_status: &'static str,
    pub control_bytes: Option<usize>,
    pub control_ms: Option<u64>,
}

async fn gateway() -> Option<u64> {
    let start = Instant::now();
    let (mut socket, _) =
        tokio_tungstenite::connect_async("wss://gateway.discord.gg/?v=10&encoding=json")
            .await
            .ok()?;
    let msg = socket.next().await?.ok()?;
    let data: serde_json::Value = serde_json::from_slice(&msg.into_data()).ok()?;
    if data["op"] != 10 || data["d"]["heartbeat_interval"].as_u64().is_none() {
        return None;
    }
    let elapsed = start.elapsed().as_millis() as u64;
    let _ = socket.close(None).await;
    Some(elapsed)
}

// Transport diagnostic, not a Discord voice call. Ignore late replies from other transactions.
async fn udp() -> Option<u8> {
    let socket = tokio::net::UdpSocket::bind("0.0.0.0:0").await.ok()?;
    socket.connect("stun.l.google.com:19302").await.ok()?;
    let mut hits = 0;
    for _ in 0..5 {
        let mut req = [0u8; 20];
        req[..8].copy_from_slice(&[0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42]);
        req[8..].copy_from_slice(&rand::random::<[u8; 12]>());
        socket.send(&req).await.ok()?;
        let reply = async {
            let mut buf = [0; 1024];
            while let Ok(n) = socket.recv(&mut buf).await {
                if n >= 20 && buf[..2] == [1, 1] && buf[4..20] == req[4..20] {
                    return true;
                }
            }
            false
        };
        if timeout(Duration::from_millis(650), reply)
            .await
            .unwrap_or(false)
        {
            hits += 1
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    Some(hits)
}

fn video_only(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else {
        return false;
    };
    u.scheme() == "https"
        && u.port().is_none()
        && u.username().is_empty()
        && u.password().is_none()
        && u.host_str()
            .is_some_and(super::youtube_probe::is_googlevideo_node_host)
        && u.path() == "/videoplayback"
        && u.query_pairs().any(|(k, v)| {
            k == "itag"
                && matches!(
                    v.as_ref(),
                    "134" | "135" | "136" | "137" | "160" | "247" | "248"
                )
        })
}

async fn video(attempted: &mut bool, status: &mut &'static str) -> Option<f64> {
    let client=reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36")
        .build().ok()?;
    let mut page = client
        .get("https://www.youtube.com/watch?v=aqz-KE-bpKQ")
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let mut html = Vec::new();
    while let Some(chunk) = page.chunk().await.ok()? {
        if html.len() + chunk.len() > 3 * 1024 * 1024 {
            break;
        }
        html.extend_from_slice(&chunk);
    }
    *status = "no_url";
    let url = super::youtube_probe::extract_videoplayback_urls(&String::from_utf8_lossy(&html))
        .into_iter()
        .find(|u| video_only(u))?;
    *attempted = true;
    *status = "incomplete";
    let start = Instant::now();
    let mut response = client
        .get(url)
        .header("Range", "bytes=0-524287")
        .send()
        .await
        .ok()?;
    if response.status() != 206
        || !response
            .headers()
            .get("content-type")?
            .to_str()
            .ok()?
            .starts_with("video/")
    {
        return None;
    }
    let mut bytes = 0;
    while let Some(chunk) = response.chunk().await.ok()? {
        bytes += chunk.len();
        if bytes >= 524288 {
            *status = "complete";
            return Some(4.194304 / start.elapsed().as_secs_f64().max(0.001));
        }
    }
    None
}

// Never report the control host as Googlevideo. A short download can be
// caused by a stalled route, so preserve the byte count but omit throughput.
async fn control_download(bytes: &mut Option<usize>) -> Option<u64> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    let start = Instant::now();
    let mut r = client
        .get("https://speed.cloudflare.com/__down?bytes=524288")
        .send()
        .await
        .ok()?;
    if r.status() != 200
        || r.content_length().is_some_and(|n| n != 524288)
        || !r
            .headers()
            .get("content-type")?
            .to_str()
            .ok()?
            .starts_with("application/octet-stream")
    {
        return None;
    }
    let mut size = 0;
    *bytes = Some(0);
    while let Some(chunk) = r.chunk().await.ok()? {
        size += chunk.len();
        if size > 524288 {
            return None;
        }
        *bytes = Some(size);
    }
    (size == 524288).then(|| (start.elapsed().as_millis() as u64).max(1))
}

pub async fn check(with_video: bool) -> Checks {
    let mut attempted = false;
    let mut status = if with_video {
        "page_unavailable"
    } else {
        "off"
    };
    let (ws, stun, speed) = tokio::join!(
        timeout(Duration::from_secs(5), gateway()),
        timeout(Duration::from_secs(5), udp()),
        timeout(Duration::from_secs(8), async {
            if with_video {
                video(&mut attempted, &mut status).await
            } else {
                None
            }
        })
    );
    let mut control_bytes = None;
    let control_ms = if with_video && status == "no_url" {
        timeout(Duration::from_secs(5), control_download(&mut control_bytes))
            .await
            .ok()
            .flatten()
    } else {
        None
    };
    Checks {
        gateway_ms: ws.ok().flatten(),
        udp_received: stun.ok().flatten(),
        video_mbps: speed.ok().flatten(),
        video_attempted: attempted,
        video_status: status,
        control_bytes,
        control_ms,
    }
}

#[cfg(test)]
#[tokio::test]
#[ignore = "real network, no profile changes"]
async fn manual_transport_check() {
    let measured = check(true).await;
    eprintln!("{measured:?}");
    if measured.control_ms.is_some() {
        assert_eq!(measured.control_bytes, Some(524288));
        assert_eq!(measured.video_status, "no_url");
    }
    assert_eq!(
        measured.video_mbps.is_some(),
        measured.video_status == "complete"
    );
}

#[test]
fn rejects_untrusted_or_muxed_media() {
    for s in [
        "https://example.com/videoplayback?itag=137",
        "https://rr1---sn-abcd.googlevideo.com/videoplayback?itag=18",
        "http://example.com/",
    ] {
        assert!(!video_only(s))
    }
}
