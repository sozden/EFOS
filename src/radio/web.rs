//! Web arayüzü ve JSON API.

use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Result};
use esp_idf_svc::http::server::{EspHttpConnection, EspHttpServer, Request};
use embedded_svc::http::Headers;
use esp_idf_svc::http::Method;
use esp_idf_svc::io::Write;
use esp_idf_svc::ota::EspOta;
use log::info;
use serde::Deserialize;
use serde_json::json;

use crate::radio::logos;
use crate::radio::state::{Command, PlayState, Shared, Station, MAX_STATIONS};
use crate::radio::storage::Storage;
use crate::radio::weather::Location;

const INDEX_HTML: &str = include_str!("../../web/radio.html");
// Renkli logo 51 200 bayt
const MAX_BODY: usize = 64 * 1024;

type Req<'a, 'b> = Request<&'a mut EspHttpConnection<'b>>;

fn query<'a>(uri: &'a str, key: &str) -> Option<&'a str> {
    let q = uri.split_once('?')?.1;
    q.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then_some(v)
    })
}

fn read_body(req: &mut Req) -> Result<Vec<u8>> {
    let len = req.content_len().unwrap_or(0) as usize;
    if len > MAX_BODY {
        return Err(anyhow!("request too large"));
    }
    let mut body = vec![0u8; len];
    let mut off = 0;
    while off < len {
        let n = req.read(&mut body[off..])?;
        if n == 0 {
            break;
        }
        off += n;
    }
    body.truncate(off);
    Ok(body)
}

fn send_json(req: Req, status: u16, value: &serde_json::Value) -> Result<()> {
    let body = serde_json::to_vec(value)?;
    let mut resp = req.into_response(
        status,
        None,
        &[
            ("Content-Type", "application/json; charset=utf-8"),
            ("Cache-Control", "no-store"),
        ],
    )?;
    resp.write_all(&body)?;
    Ok(())
}

fn ok(req: Req) -> Result<()> {
    send_json(req, 200, &json!({ "ok": true }))
}

fn bad(req: Req, msg: &str) -> Result<()> {
    send_json(req, 400, &json!({ "ok": false, "error": msg }))
}

fn state_name(s: PlayState) -> &'static str {
    match s {
        PlayState::Stopped => "stopped",
        PlayState::Connecting => "connecting",
        PlayState::Buffering => "buffering",
        PlayState::Playing => "playing",
        PlayState::Error => "error",
    }
}

#[derive(Deserialize)]
struct WifiForm {
    ssid: String,
    #[serde(default)]
    pass: String,
}

pub fn register(
    server: &mut EspHttpServer<'static>,
    shared: Arc<Shared>,
    storage: Arc<Storage>,
    tx: Sender<Command>,
) -> Result<()> {
    // Sender, Sync olmadığından kilit içinde paylaşılır
    let tx = Arc::new(Mutex::new(tx));

    server.fn_handler("/radio", Method::Get, |req| -> Result<()> {
        // no-cache: yazılım güncellenince tarayıcı eski sayfayı göstermesin
        req.into_response(200, None, &[("Content-Type", "text/html; charset=utf-8"), ("Cache-Control", "no-cache")])?
            .write_all(INDEX_HTML.as_bytes())?;
        Ok(())
    })?;

    {
        let sh = shared.clone();
        server.fn_handler("/radio/api/status", Method::Get, move |req| -> Result<()> {
            let now = sh.now.lock().unwrap().clone();
            let net = sh.net.lock().unwrap().clone();
            let art_url = sh
                .art
                .lock()
                .unwrap()
                .as_ref()
                .filter(|a| a.title == now.title)
                .map(|a| a.url.clone());
            let v = json!({
                "art_url": art_url,
                "art": sh.art_enabled.load(Ordering::Relaxed),
                "night_start": sh.night_start.load(Ordering::Relaxed),
                "night_end": sh.night_end.load(Ordering::Relaxed),
                "state": state_name(now.state),
                "index": now.index,
                "station": now.station,
                "title": now.title,
                "icy": now.icy_name,
                "codec": now.codec.label(),
                "kbps": now.bitrate_kbps,
                "rate": now.sample_rate,
                "channels": now.channels,
                "error": now.error,
                "volume": sh.volume(),
                "buffer": sh.buffer_pct.load(Ordering::Relaxed),
                "rssi": sh.rssi.load(Ordering::Relaxed),
                "ip": net.ip,
                "ssid": net.ssid,
                "setup": net.mode == crate::radio::state::NetMode::SetupAp,
                "version": env!("CARGO_PKG_VERSION"),
                "ota": sh.ota.load(Ordering::Relaxed),
                "sleep": sh.sleep_remaining_s(),
                "sleep_min": sh.sleep_minutes.load(Ordering::Relaxed),
                "leveling": sh.leveling.load(Ordering::Relaxed),
                "level_db10": sh.level_gain_db10.load(Ordering::Relaxed),
                "brightness": sh.brightness.load(Ordering::Relaxed),
                "bass": sh.bass_db.load(Ordering::Relaxed),
                "treble": sh.treble_db.load(Ordering::Relaxed),
                "weather_show": sh.weather_show.load(Ordering::Relaxed),
            });
            send_json(req, 200, &v)
        })?;
    }

    {
        let sh = shared.clone();
        server.fn_handler("/radio/api/stations", Method::Get, move |req| -> Result<()> {
            let list = sh.stations.lock().unwrap().clone();
            send_json(req, 200, &serde_json::to_value(list)?)
        })?;
    }

    {
        let sh = shared.clone();
        let st = storage.clone();
        server.fn_handler("/radio/api/stations", Method::Post, move |mut req| -> Result<()> {
            let body = read_body(&mut req)?;
            let list: Vec<Station> = match serde_json::from_slice(&body) {
                Ok(l) => l,
                Err(e) => return bad(req, &format!("invalid station list: {e}")),
            };
            if list.len() > MAX_STATIONS {
                return bad(req, "at most 200 stations");
            }
            let list: Vec<Station> = list
                .into_iter()
                .map(|s| Station {
                    name: s.name.trim().chars().take(64).collect(),
                    url: s.url.trim().chars().take(400).collect(),
                })
                .filter(|s| s.url.starts_with("http://") || s.url.starts_with("https://"))
                .collect();
            st.save_stations(&list)?;
            // Silinen istasyonların logolarını temizle
            logos::prune(&list.iter().map(|s| s.url.as_str()).collect::<Vec<_>>());
            // Çalan istasyonun yeni listedeki yerini bul
            {
                let mut now = sh.now.lock().unwrap();
                if now.index.is_some() {
                    now.index = list.iter().position(|s| s.name == now.station);
                }
            }
            *sh.stations.lock().unwrap() = list;
            ok(req)
        })?;
    }

    // Basit komutlar: /api/cmd?c=play&i=3, c=stop|toggle|next|prev, c=volume&v=50
    {
        let tx = tx.clone();
        server.fn_handler("/radio/api/cmd", Method::Post, move |req| -> Result<()> {
            let uri = req.uri().to_string();
            let c = query(&uri, "c").unwrap_or("");
            let num = |k: &str| query(&uri, k).and_then(|v| v.parse::<i64>().ok());
            let cmd = match c {
                "play" => num("i").map(|i| Command::Play(i.max(0) as usize)),
                "stop" => Some(Command::Stop),
                "toggle" => Some(Command::Toggle),
                "next" => Some(Command::Next),
                "prev" => Some(Command::Prev),
                "volume" => num("v").map(|v| Command::SetVolume(v.clamp(0, 100) as u8)),
                "sleep" => num("m").map(|m| Command::SetSleep(m.clamp(0, 240) as u8)),
                "leveling" => num("v").map(|v| Command::SetLeveling(v != 0)),
                "brightness" => num("v").map(|v| Command::SetBrightness(v.clamp(1, 10) as u8)),
                "tone" => match (num("b"), num("t")) {
                    (Some(b), Some(t)) => Some(Command::SetTone(b as i32, t as i32)),
                    _ => None,
                },
                "weathershow" => num("v").map(|v| Command::SetWeatherShow(v != 0)),
                "art" => num("v").map(|v| Command::SetArt(v != 0)),
                // Tema: 0 = kapak, 1 = tuner, 2 = Hi-Fi deck
                "theme" => num("v").map(|v| Command::SetView(crate::radio::state::View::from_u8(v.clamp(0, 2) as u8))),
                // s=255: kapalı
                "night" => match (num("s"), num("e")) {
                    (Some(s), Some(e)) if (0..=23).contains(&e) && (s == 255 || (0..=23).contains(&s)) => {
                        Some(Command::SetNight(s as u8, e as u8))
                    }
                    _ => None,
                },
                _ => None,
            };
            match cmd {
                Some(cmd) => {
                    let _ = tx.lock().unwrap().send(cmd);
                    ok(req)
                }
                None => bad(req, "unknown command"),
            }
        })?;
    }


    // --- Hava durumu konumu ---
    {
        let sh = shared.clone();
        server.fn_handler("/radio/api/weather", Method::Get, move |req| -> Result<()> {
            let loc = sh.weather_loc.lock().unwrap().clone();
            let now = sh.weather.lock().unwrap().clone().map(|w| {
                json!({
                    // f32 değil f64: serde_json'un f32 yazma yolu Xtensa LLVM'de
                    // "Cannot select ... [-1.0, 1.0]" hatasıyla derlenmiyor (0.7.0'da bulundu)
                    "temp": w.temp as f64,
                    "code": w.code,
                    "label": w.label(),
                    "day": w.is_day,
                    "min": if w.tmin.is_nan() { None } else { Some(w.tmin as f64) },
                    "max": if w.tmax.is_nan() { None } else { Some(w.tmax as f64) },
                    "wind": w.wind_kmh as f64,
                    "age": w.updated.elapsed().as_secs(),
                })
            });
            send_json(req, 200, &json!({ "location": loc, "now": now }))
        })?;
    }

    {
        let sh = shared.clone();
        let st = storage.clone();
        server.fn_handler("/radio/api/weather", Method::Post, move |mut req| -> Result<()> {
            let body = read_body(&mut req)?;
            // Boş gövde ya da {} = konumu sil
            let loc: Option<Location> = if body.iter().all(|b| b.is_ascii_whitespace()) {
                None
            } else {
                match serde_json::from_slice::<serde_json::Value>(&body) {
                    Ok(v) if v.get("lat").is_none() => None,
                    Ok(v) => match serde_json::from_value::<Location>(v) {
                        Ok(l) => Some(l),
                        Err(e) => return bad(req, &format!("invalid location: {e}")),
                    },
                    Err(e) => return bad(req, &format!("invalid location: {e}")),
                }
            };
            let loc = loc.map(|l| Location {
                name: l.name.trim().chars().take(48).collect(),
                lat: l.lat,
                lon: l.lon,
            });
            if let Some(l) = &loc {
                if !(-90.0..=90.0).contains(&l.lat) || !(-180.0..=180.0).contains(&l.lon) {
                    return bad(req, "coordinates out of range");
                }
            }
            st.set_weather_location(loc.as_ref())?;
            info!("Hava durumu konumu: {:?}", loc);
            *sh.weather_loc.lock().unwrap() = loc;
            sh.weather_gen.fetch_add(1, Ordering::Relaxed);
            ok(req)
        })?;
    }

    // --- İstasyon logoları ---
    server.fn_handler("/radio/api/logo", Method::Get, |req| -> Result<()> {
        let uri = req.uri().to_string();
        let Some(key) = query(&uri, "k").and_then(logos::parse_key) else {
            return bad(req, "key required");
        };
        match logos::load(key) {
            Some(data) => {
                req.into_response(
                    200,
                    None,
                    &[("Content-Type", "application/octet-stream"), ("Cache-Control", "no-store")],
                )?
                .write_all(&data)?;
                Ok(())
            }
            None => send_json(req, 404, &json!({ "ok": false })),
        }
    })?;

    {
        let sh = shared.clone();
        server.fn_handler("/radio/api/logo", Method::Post, move |mut req| -> Result<()> {
            let uri = req.uri().to_string();
            let Some(key) = query(&uri, "k").and_then(logos::parse_key) else {
                return bad(req, "key required");
            };
            let body = read_body(&mut req)?;
            if body.is_empty() {
                logos::delete(key);
            } else if let Err(e) = logos::save(key, &body) {
                return bad(req, &format!("{e}"));
            }
            sh.logo_gen.fetch_add(1, Ordering::Relaxed);
            ok(req)
        })?;
    }

    // Logo resmini radyo indirir ve tarayıcıya aynı adresten verir; böylece
    // tarayıcı başka sitedeki resmin piksellerini okuyabilir (CORS kısıtı).
    // Yalnızca resim türleri ve en fazla 3 MB kabul edilir.
    server.fn_handler("/radio/api/proxy", Method::Get, |req| -> Result<()> {
        let uri = req.uri().to_string();
        let url = query(&uri, "url").map(percent_decode).unwrap_or_default();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return bad(req, "invalid address");
        }
        match fetch_image(&url) {
            Ok((ctype, data)) => {
                req.into_response(200, None, &[("Content-Type", ctype.as_str()), ("Cache-Control", "no-store")])?
                    .write_all(&data)?;
                Ok(())
            }
            Err(e) => send_json(req, 502, &json!({ "ok": false, "error": format!("{e}") })),
        }
    })?;

    info!("Radyo web sayfası: /radio");
    Ok(())
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(v) => {
                        out.push(v);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// Büyük PNG logolar (ör. SomaFM 400×400, ~610 KB) sığsın; geçici kopya PSRAM'de
const PROXY_MAX: usize = 3 * 1024 * 1024;

fn fetch_image(url: &str) -> Result<(String, Vec<u8>)> {
    use esp_idf_svc::http::client::{Configuration as HttpConfig, EspHttpConnection, FollowRedirectsPolicy};
    let mut conn = EspHttpConnection::new(&HttpConfig {
        buffer_size: Some(4096),
        buffer_size_tx: Some(1024),
        timeout: Some(Duration::from_secs(10)),
        follow_redirects_policy: FollowRedirectsPolicy::FollowAll,
        crt_bundle_attach: Some(esp_idf_svc::sys::esp_crt_bundle_attach),
        ..Default::default()
    })?;
    conn.initiate_request(esp_idf_svc::http::Method::Get, url, &[("User-Agent", "RadioTouch"), ("Accept", "image/*")])?;
    conn.initiate_response()?;
    let status = conn.status();
    if !(200..300).contains(&status) {
        return Err(anyhow!("HTTP {status}"));
    }
    let ctype = conn
        .header("Content-Type")
        .unwrap_or("application/octet-stream")
        .to_ascii_lowercase();
    // Bazı sunucular .ico için octet-stream döndürür; açıkça resim olmayanları reddet
    if ctype.starts_with("text/") || ctype.contains("json") || ctype.contains("javascript") {
        return Err(anyhow!("not an image ({ctype})"));
    }
    let mut data = Vec::new();
    let mut buf = [0u8; 2048];
    loop {
        let n = conn.read(&mut buf).map_err(|e| anyhow!("read: {e}"))?;
        if n == 0 {
            break;
        }
        if data.len() + n > PROXY_MAX {
            return Err(anyhow!("image too large"));
        }
        data.extend_from_slice(&buf[..n]);
    }
    Ok((ctype, data))
}

fn receive_ota(req: &mut Req, len: usize, sh: &Shared) -> Result<()> {
    let mut ota = EspOta::new()?;
    let mut update = ota.initiate_update()?;
    let mut buf = vec![0u8; 8192];
    let mut done = 0usize;
    while done < len {
        let n = req.read(&mut buf)?;
        if n == 0 {
            break;
        }
        // ESP32 uygulama imajları 0xE9 sihirli baytıyla başlar
        if done == 0 && buf[0] != 0xE9 {
            return Err(anyhow!("file is not an ESP32 application image"));
        }
        update.write(&buf[..n])?;
        done += n;
        sh.ota
            .store(1 + (done * 100 / len) as u8, Ordering::Relaxed);
    }
    if done != len {
        return Err(anyhow!("incomplete upload ({done}/{len})"));
    }
    // complete(), imajı doğrular ve bir sonraki açılışta bu bölümü seçer
    update.complete()?;
    Ok(())
}

fn restart_later() {
    let _ = std::thread::Builder::new().stack_size(4096).spawn(|| {
        std::thread::sleep(Duration::from_millis(800));
        unsafe { esp_idf_svc::sys::esp_restart() };
    });
}
