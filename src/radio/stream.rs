//! Yayın okuyucu: HTTP(S) bağlantısı, çalma listesi (M3U/PLS) çözümü,
//! ICY metaverisi ayrıştırma ve sıkıştırılmış veriyi halka tampona yazma.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use esp_idf_svc::http::client::{Configuration, EspHttpConnection, FollowRedirectsPolicy};
use esp_idf_svc::http::Method;
use log::{info, warn};

use crate::radio::hls;
use crate::radio::pipe::{Job, Pipe};
use crate::radio::state::{Codec, PlayState, Shared};
use crate::radio::text;

const USER_AGENT: &str = concat!("RadioTouch/", env!("CARGO_PKG_VERSION"), " (ESP32-S3)");

/// Bir yayın oturumunu çalıştırır; bağlantı koparsa birkaç kez yeniden dener.
pub fn run(shared: Arc<Shared>, pipe: Arc<Pipe>, session: u32, url: String) {
    let mut attempts = 0u32;
    loop {
        if shared.session.load(Ordering::SeqCst) != session {
            return;
        }
        shared.set_state(session, PlayState::Connecting);
        match stream_once(&shared, &pipe, session, &url) {
            Ok(()) => return, // oturum değişti
            Err(e) => {
                attempts += 1;
                warn!("Yayın hatası ({attempts}. deneme): {e:#}");
                if shared.session.load(Ordering::SeqCst) != session {
                    return;
                }
                if attempts >= 5 {
                    let mut now = shared.now.lock().unwrap();
                    now.state = PlayState::Error;
                    now.error = format!("{e}");
                    drop(now);
                    pipe.set_eof(session);
                    return;
                }
                std::thread::sleep(Duration::from_millis(1000 * attempts as u64));
            }
        }
    }
}

pub(crate) fn connect(url: &str) -> Result<EspHttpConnection> {
    let mut conn = EspHttpConnection::new(&Configuration {
        buffer_size: Some(4096),
        buffer_size_tx: Some(1024),
        timeout: Some(Duration::from_secs(10)),
        follow_redirects_policy: FollowRedirectsPolicy::FollowAll,
        crt_bundle_attach: Some(esp_idf_svc::sys::esp_crt_bundle_attach),
        ..Default::default()
    })?;
    conn.initiate_request(
        Method::Get,
        url,
        &[("Icy-MetaData", "1"), ("User-Agent", USER_AGENT), ("Accept", "*/*")],
    )?;
    conn.initiate_response()?;
    let status = conn.status();
    if !(200..300).contains(&status) {
        bail!("HTTP {status}");
    }
    Ok(conn)
}

fn header(conn: &EspHttpConnection, name: &str) -> Option<String> {
    conn.header(name).map(|s| s.to_string())
}

fn is_playlist(url: &str, ctype: &str) -> bool {
    let u = url.to_ascii_lowercase();
    let path = u.split('?').next().unwrap_or("");
    path.ends_with(".m3u")
        || path.ends_with(".m3u8")
        || path.ends_with(".pls")
        || ctype.contains("mpegurl")
        || ctype.contains("scpls")
        || ctype.contains("x-pls")
}

fn codec_from(ctype: &str, url: &str) -> Codec {
    let u = url.to_ascii_lowercase();
    if ctype.contains("aac") || ctype.contains("mp4") || u.ends_with(".aac") {
        Codec::Aac
    } else if ctype.contains("flac") || u.ends_with(".flac") {
        Codec::Flac
    } else if ctype.contains("mpeg") || ctype.contains("mp3") || u.ends_with(".mp3") {
        Codec::Mp3
    } else if ctype.contains("ogg") {
        Codec::Unknown
    } else {
        // Çoğu Icecast/Shoutcast yayını MP3'tür
        Codec::Mp3
    }
}

/// Çalma listesi gövdesinden ilk yayın adresini çıkarır.
fn parse_playlist(body: &str) -> Option<String> {
    for line in body.lines() {
        let line = line.trim();
        let candidate = if let Some(rest) = line.strip_prefix("File") {
            // PLS: File1=http://...
            rest.split_once('=').map(|(_, v)| v.trim())
        } else if line.starts_with("http://") || line.starts_with("https://") {
            Some(line)
        } else {
            None
        };
        if let Some(c) = candidate {
            if c.starts_with("http") {
                return Some(c.to_string());
            }
        }
    }
    None
}

pub(crate) fn read_some(conn: &mut EspHttpConnection, buf: &mut [u8]) -> Result<usize> {
    conn.read(buf).map_err(|e| anyhow!("read: {e}"))
}

fn stream_once(shared: &Shared, pipe: &Pipe, session: u32, url: &str) -> Result<()> {
    let mut url = url.to_string();
    let mut conn;
    let mut ctype;
    let mut depth = 0;
    loop {
        info!("Bağlanılıyor: {url}");
        conn = connect(&url)?;
        ctype = header(&conn, "Content-Type").unwrap_or_default().to_ascii_lowercase();
        if !is_playlist(&url, &ctype) {
            break;
        }
        // Çalma listesini oku (en fazla 64 KB; HLS listeleri uzun olabilir)
        let mut body = Vec::new();
        let mut buf = [0u8; 1024];
        loop {
            let n = read_some(&mut conn, &mut buf)?;
            if n == 0 || body.len() > 64 * 1024 {
                break;
            }
            body.extend_from_slice(&buf[..n]);
        }
        let text = String::from_utf8_lossy(&body).into_owned();
        if hls::is_hls(&text) {
            drop(conn);
            return hls::run(shared, pipe, session, url, text);
        }
        url = parse_playlist(&text).ok_or_else(|| anyhow!("no stream address in playlist"))?;
        depth += 1;
        if depth > 3 {
            bail!("too many nested playlists");
        }
    }

    let codec = codec_from(&ctype, &url);
    let metaint: usize = header(&conn, "icy-metaint")
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    let bitrate: u32 = header(&conn, "icy-br")
        .and_then(|v| v.split(',').next().and_then(|x| x.trim().parse().ok()))
        .unwrap_or(0);
    let icy_name = header(&conn, "icy-name")
        .map(|s| text::clean_line(&text::decode_meta(s.as_bytes())))
        .unwrap_or_default();

    info!("Yayın: {ctype} → {:?}, metaint={metaint}, {bitrate} kbps", codec);

    if shared.session.load(Ordering::SeqCst) != session {
        return Ok(());
    }
    {
        let mut now = shared.now.lock().unwrap();
        now.codec = codec;
        if bitrate > 0 {
            now.bitrate_kbps = bitrate;
        }
        now.icy_name = icy_name;
        now.error.clear();
        now.state = PlayState::Buffering;
    }
    pipe.begin(Job { session, codec });

    let mut buf = vec![0u8; 4096];
    let mut audio_left = if metaint > 0 { metaint } else { usize::MAX };
    let mut meta_buf: Vec<u8> = Vec::new();
    let mut meta_left = 0usize;
    // 0: ses verisi, 1: metaveri uzunluk baytı bekleniyor, 2: metaveri okunuyor
    let mut phase = 0u8;

    loop {
        if shared.session.load(Ordering::SeqCst) != session {
            return Ok(());
        }
        let n = read_some(&mut conn, &mut buf)?;
        if n == 0 {
            bail!("connection closed");
        }
        let mut data = &buf[..n];
        while !data.is_empty() {
            match phase {
                0 => {
                    let take = audio_left.min(data.len());
                    if !pipe.write(session, &data[..take]) {
                        return Ok(());
                    }
                    data = &data[take..];
                    if metaint > 0 {
                        audio_left -= take;
                        if audio_left == 0 {
                            phase = 1;
                        }
                    }
                }
                1 => {
                    meta_left = data[0] as usize * 16;
                    data = &data[1..];
                    meta_buf.clear();
                    if meta_left == 0 {
                        phase = 0;
                        audio_left = metaint;
                    } else {
                        phase = 2;
                    }
                }
                _ => {
                    let take = meta_left.min(data.len());
                    meta_buf.extend_from_slice(&data[..take]);
                    data = &data[take..];
                    meta_left -= take;
                    if meta_left == 0 {
                        let end = meta_buf.iter().position(|&b| b == 0).unwrap_or(meta_buf.len());
                        let meta = text::decode_meta(&meta_buf[..end]);
                        if let Some(title) = text::parse_stream_title(&meta) {
                            let title = text::clean_line(&title);
                            info!("Başlık: {title}");
                            if shared.session.load(Ordering::SeqCst) == session {
                                shared.now.lock().unwrap().title = title;
                            }
                        }
                        phase = 0;
                        audio_left = metaint;
                    }
                }
            }
        }
    }
}
