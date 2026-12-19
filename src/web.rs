//! Web sayfası ve JSON API: Wi-Fi kurulumu, istasyon bilgisi, SD kart dosyaları,
//! ekran görüntüsü, uzaktan dokunma (test), kablosuz güncelleme.

use std::io::{Read as _, Write as _};
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Result};
use embedded_svc::http::Headers;
use esp_idf_svc::http::server::{Configuration, EspHttpConnection, EspHttpServer, Request};
use esp_idf_svc::http::Method;
use esp_idf_svc::io::Write;
use esp_idf_svc::ota::EspOta;
use log::info;
use serde::Deserialize;
use serde_json::json;

use crate::sd;
use crate::state::{NetMode, Remote, Shared};
use crate::storage::{self, Storage};
use crate::wifi;

const INDEX_HTML: &str = include_str!("../web/index.html");
const MAX_BODY: usize = 16 * 1024;
/// SD'ye tek seferde yüklenebilecek en büyük dosya
const MAX_UPLOAD: usize = 64 * 1024 * 1024;

type Req<'a, 'b> = Request<&'a mut EspHttpConnection<'b>>;

fn query(uri: &str, key: &str) -> Option<String> {
    let q = uri.split_once('?')?.1;
    q.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| percent_decode(v))
    })
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let h = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
                match h {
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
        &[("Content-Type", "application/json; charset=utf-8"), ("Cache-Control", "no-store")],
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

/// SD yolu güvenli mi: /sd altında, ".." içermiyor
fn sd_path(p: &str) -> Option<String> {
    let p = p.trim_end_matches('/');
    let p = if p.is_empty() { sd::ROOT } else { p };
    if !(p == sd::ROOT || p.starts_with("/sd/")) || p.split('/').any(|c| c == "..") {
        return None;
    }
    Some(p.to_string())
}

#[derive(Deserialize)]
struct WifiForm {
    ssid: String,
    #[serde(default)]
    pass: String,
}

#[derive(Deserialize)]
struct StationForm {
    #[serde(default)]
    call: String,
    #[serde(default)]
    grid: String,
    tz: Option<i32>,
}

pub fn start(shared: Arc<Shared>, storage: Arc<Storage>, remote: Sender<Remote>) -> Result<EspHttpServer<'static>> {
    let mut server = EspHttpServer::new(&Configuration {
        // Yığın iç RAM'de; ölçülen en çok kullanım ~3 KB (TLS yok)
        stack_size: 12 * 1024,
        max_uri_handlers: 40,
        ..Default::default()
    })?;
    let remote = Arc::new(Mutex::new(remote));

    server.fn_handler("/", Method::Get, |req| -> Result<()> {
        let mut resp = req.into_response(200, None, &[("Content-Type", "text/html; charset=utf-8"), ("Cache-Control", "no-cache")])?;
        resp.write_all(INDEX_HTML.as_bytes())?;
        Ok(())
    })?;

    {
        let (sh, st_ip) = (shared.clone(), storage.clone());
        server.fn_handler("/api/status", Method::Get, move |req| -> Result<()> {
            let net = sh.net.lock().unwrap().clone();
            let sdi = sh.sd.lock().unwrap().clone();
            let up = unsafe { esp_idf_svc::sys::esp_timer_get_time() } / 1_000_000;
            send_json(
                req,
                200,
                &json!({
                    "version": env!("CARGO_PKG_VERSION"),
                    "ssid": net.ssid,
                    "ip": net.ip,
                    "setup": net.mode == NetMode::SetupAp,
                    "rssi": sh.rssi.load(Ordering::Relaxed),
                    "uptime": up,
                    // esp_reset_reason: 1 güç, 3 yazılım, 4 çökme, 5-7 izleme köpeği, 9 düşük gerilim
                    "reset": unsafe { esp_idf_svc::sys::esp_reset_reason() } as u32,
                    "tz": sh.tz_min.load(Ordering::Relaxed),
                    "call": *sh.call.lock().unwrap(),
                    "grid": *sh.grid.lock().unwrap(),
                    "ip_host": st_ip.get_u32(wifi::K_IP_HOST).unwrap_or(0),
                    "sd": sdi.filter(|_| sd::mounted()).map(|i| json!({"name": i.name, "total": i.total, "free": i.free})),
                    "ota": sh.ota.load(Ordering::Relaxed),
                }),
            )
        })?;
    }

    // Tanı: bellek ve görevler (işlemci payı ?ms süresinde ölçülür)
    server.fn_handler("/api/diag", Method::Get, |req| -> Result<()> {
        let uri = req.uri().to_string();
        let ms = query(&uri, "ms").and_then(|v| v.parse().ok()).unwrap_or(1000);
        send_json(req, 200, &crate::diag::tasks_json(ms))
    })?;

    // QMX: durum (GET) ve salt okunur CAT sorgusu (POST ?c=SM;)
    server.fn_handler("/api/qmx", Method::Get, |req| -> Result<()> {
        let s = crate::qmx::state();
        send_json(req, 200, &json!({
            "connected": s.connected, "freq": s.freq, "mode": s.mode, "smeter": s.smeter,
            "tx": s.tx, "power": s.power, "swr": s.swr,
            "age_ms": s.last_rx.map(|t| t.elapsed().as_millis() as u64),
        }))
    })?;
    server.fn_handler("/api/qmx", Method::Post, |req| -> Result<()> {
        let uri = req.uri().to_string();
        let c = query(&uri, "c").unwrap_or_default().replace("%3B", ";").replace("%3b", ";").replace("%20", " ").replace("%7C", "|");
        match crate::qmx::probe(&c) {
            Ok(r) => send_json(req, 200, &json!({"ok": true, "sent": c, "reply": r})),
            Err(e) => bad(req, e),
        }
    })?;

    // Kısa TX ile güç/SWR ölçümü (yalnız 20 m, ≤4 s; kullanıcı onayıyla)
    server.fn_handler("/api/qmxtx", Method::Post, |req| -> Result<()> {
        let uri = req.uri().to_string();
        let n = |k: &str| query(&uri, k).and_then(|v| v.parse::<u64>().ok());
        let (Some(f), Some(t), Some(ms)) = (n("f"), n("t"), n("ms")) else {
            return bad(req, "f, t, ms gerekli");
        };
        match crate::qmx::tx_test(f, t as u32, ms as u32) {
            Ok(r) => send_json(req, 200, &json!({"ok": true, "result": r})),
            Err(e) => bad(req, e),
        }
    })?;

    // FT8: son çözümler (GET), gömülü kayıtla öz test (POST)
    server.fn_handler("/api/ft8", Method::Get, |req| -> Result<()> {
        let st = crate::ft8::STATUS.lock().unwrap().clone();
        let msgs: Vec<_> = crate::ft8::MSGS.lock().unwrap().iter().take(60).map(|m| json!({
            "slot": m.slot, "snr": m.snr, "dt": m.dt, "freq": m.freq, "text": m.text, "dial": m.dial,
        })).collect();
        send_json(req, 200, &json!({
            "last_slot": st.last_slot, "count": st.count, "decode_ms": st.decode_ms, "time_ok": st.time_ok,
            "msgs": msgs,
        }))
    })?;
    server.fn_handler("/api/ft8test", Method::Post, |req| -> Result<()> {
        crate::ft8::SELFTEST.store(true, Ordering::SeqCst);
        ok(req)
    })?;

    server.fn_handler("/api/wifi", Method::Get, {
        let (sh, st) = (shared.clone(), storage.clone());
        move |req| -> Result<()> {
            let list = wifi::scanned().lock().unwrap().clone();
            let fail = sh.net.lock().unwrap().fail.clone();
            let saved = st.wifi().map(|w| w.0);
            send_json(req, 200, &json!({ "networks": list, "saved": saved, "fail": fail.map(|f| f.1) }))
        }
    })?;

    {
        let st = storage.clone();
        server.fn_handler("/api/wifi", Method::Post, move |mut req| -> Result<()> {
            let body = read_body(&mut req)?;
            let form: WifiForm = match serde_json::from_slice(&body) {
                Ok(f) => f,
                Err(_) => return bad(req, "invalid form"),
            };
            if form.ssid.is_empty() || form.ssid.len() > 32 || form.pass.len() > 64 {
                return bad(req, "network name must be 1-32 characters, password at most 64");
            }
            if (1..8).contains(&form.pass.len()) {
                return bad(req, "Wi-Fi passwords have at least 8 characters");
            }
            st.set_wifi(&form.ssid, &form.pass)?;
            info!("Wi-Fi ayarı kaydedildi: {}", form.ssid);
            // Yanıt yolda kaybolsa da kayıt yapıldı: yeniden başlatma atlanmasın
            let r = ok(req);
            restart_later();
            r
        })?;
    }

    // Sabit adresin son baytı (0 = DHCP); yeniden başlatınca geçerli
    {
        let st = storage.clone();
        server.fn_handler("/api/iphost", Method::Post, move |mut req| -> Result<()> {
            let body = read_body(&mut req)?;
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
            let Some(h) = v.get("host").and_then(|h| h.as_u64()).filter(|h| *h <= 254) else {
                return bad(req, "host must be 0 (DHCP) or 1-254");
            };
            st.set_u32(wifi::K_IP_HOST, h as u32);
            info!("Sabit adres son baytı: {h}");
            // Yanıt yolda kaybolsa da kayıt yapıldı: yeniden başlatma atlanmasın
            let r = ok(req);
            restart_later();
            r
        })?;
    }

    {
        let (sh, st) = (shared.clone(), storage.clone());
        server.fn_handler("/api/station", Method::Post, move |mut req| -> Result<()> {
            let body = read_body(&mut req)?;
            let form: StationForm = match serde_json::from_slice(&body) {
                Ok(f) => f,
                Err(_) => return bad(req, "invalid form"),
            };
            let call = form.call.trim().to_uppercase();
            let grid = form.grid.trim().to_string();
            if call.len() > 12 || grid.len() > 8 {
                return bad(req, "callsign at most 12, grid at most 8 characters");
            }
            st.set_station(&call, &grid)?;
            *sh.call.lock().unwrap() = call;
            *sh.grid.lock().unwrap() = grid;
            if let Some(tz) = form.tz {
                let tz = tz.clamp(-12 * 60, 14 * 60);
                st.set_tz_min(tz)?;
                sh.tz_min.store(tz, Ordering::Relaxed);
                storage::apply_tz(tz);
            }
            ok(req)
        })?;
    }

    // --- SD kart: listeleme, indirme, yükleme, silme ---
    {
        let sh = shared.clone();
        server.fn_handler("/api/ls", Method::Get, move |req| -> Result<()> {
            if !sd::mounted() {
                if let Err(e) = sd::mount(&sh) {
                    return bad(req, &format!("SD card: {e}"));
                }
            }
            let Some(p) = sd_path(&query(req.uri(), "path").unwrap_or_default()) else {
                return bad(req, "bad path");
            };
            let mut items = Vec::new();
            for e in std::fs::read_dir(&p)?.flatten() {
                let md = e.metadata().ok();
                items.push(json!({
                    "name": e.file_name().to_string_lossy(),
                    "dir": md.as_ref().map(|m| m.is_dir()).unwrap_or(false),
                    "size": md.map(|m| m.len()).unwrap_or(0),
                }));
            }
            sd::refresh(&sh);
            send_json(req, 200, &json!({ "path": p, "items": items }))
        })?;
    }

    server.fn_handler("/api/file", Method::Get, |req| -> Result<()> {
        let Some(p) = query(req.uri(), "path").and_then(|p| sd_path(&p)) else {
            return bad(req, "bad path");
        };
        let mut f = match std::fs::File::open(&p) {
            Ok(f) => f,
            Err(e) => return bad(req, &format!("{e}")),
        };
        let name = p.rsplit('/').next().unwrap_or("file").replace('"', "");
        let disp = format!("attachment; filename=\"{name}\"");
        let mut resp = req.into_response(200, None, &[("Content-Type", "application/octet-stream"), ("Content-Disposition", &disp)])?;
        let mut buf = vec![0u8; 8192];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            resp.write_all(&buf[..n])?;
        }
        Ok(())
    })?;

    {
        let sh = shared.clone();
        server.fn_handler("/api/file", Method::Put, move |mut req| -> Result<()> {
            let Some(p) = query(req.uri(), "path").and_then(|p| sd_path(&p)) else {
                return bad(req, "bad path");
            };
            let len = req.content_len().unwrap_or(0) as usize;
            if len > MAX_UPLOAD {
                return bad(req, "file too large (max 64 MB)");
            }
            if let Some((dir, _)) = p.rsplit_once('/') {
                let _ = std::fs::create_dir_all(dir);
            }
            let mut f = std::fs::File::create(&p)?;
            let mut buf = vec![0u8; 8192];
            let mut done = 0;
            while done < len {
                let n = req.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                f.write_all(&buf[..n])?;
                done += n;
            }
            drop(f);
            if done != len {
                let _ = std::fs::remove_file(&p);
                return bad(req, "upload incomplete");
            }
            info!("SD'ye yazıldı: {p} ({done} bayt)");
            sd::refresh(&sh);
            ok(req)
        })?;
    }

    server.fn_handler("/api/file", Method::Delete, |req| -> Result<()> {
        let Some(p) = query(req.uri(), "path").and_then(|p| sd_path(&p)) else {
            return bad(req, "bad path");
        };
        if p == sd::ROOT {
            return bad(req, "cannot delete the root");
        }
        let r = if std::path::Path::new(&p).is_dir() { std::fs::remove_dir(&p) } else { std::fs::remove_file(&p) };
        match r {
            Ok(()) => ok(req),
            Err(e) => bad(req, &format!("{e}")),
        }
    })?;

    server.fn_handler("/api/mkdir", Method::Post, |req| -> Result<()> {
        let Some(p) = query(req.uri(), "path").and_then(|p| sd_path(&p)) else {
            return bad(req, "bad path");
        };
        match std::fs::create_dir(&p) {
            Ok(()) => ok(req),
            Err(e) => bad(req, &format!("{e}")),
        }
    })?;

    // Ekran görüntüsü: 800x480 RGB565 BMP (QMXPan / Radio Touch'tan)
    server.fn_handler("/api/screen.bmp", Method::Get, |req| -> Result<()> {
        use crate::lcd::{FB_PTR, H, W};
        let p = FB_PTR.load(Ordering::SeqCst);
        if p.is_null() {
            req.into_status_response(503)?.write_all(b"no display\n")?;
            return Ok(());
        }
        let data = (W * H * 2) as u32;
        let mut hdr = Vec::with_capacity(66);
        hdr.extend_from_slice(b"BM");
        hdr.extend_from_slice(&(66 + data).to_le_bytes());
        hdr.extend_from_slice(&0u32.to_le_bytes());
        hdr.extend_from_slice(&66u32.to_le_bytes());
        hdr.extend_from_slice(&40u32.to_le_bytes());
        hdr.extend_from_slice(&(W as i32).to_le_bytes());
        hdr.extend_from_slice(&(-(H as i32)).to_le_bytes());
        hdr.extend_from_slice(&1u16.to_le_bytes());
        hdr.extend_from_slice(&16u16.to_le_bytes());
        hdr.extend_from_slice(&3u32.to_le_bytes()); // BI_BITFIELDS
        hdr.extend_from_slice(&data.to_le_bytes());
        hdr.extend_from_slice(&[0u8; 16]);
        for m in [0xF800u32, 0x07E0, 0x001F] {
            hdr.extend_from_slice(&m.to_le_bytes());
        }
        // Ekranı kopyalamadan, çizim durdurulmuşken doğrudan gönder: 768 KB'lık
        // tek parça kopya radyo açıkken PSRAM'de bulunamıyor (çökme)
        struct Thaw;
        impl Drop for Thaw {
            fn drop(&mut self) {
                crate::lcd::FREEZE.store(false, Ordering::SeqCst);
            }
        }
        crate::lcd::FREEZE.store(true, Ordering::SeqCst);
        let _thaw = Thaw;
        std::thread::sleep(Duration::from_millis(60));
        let fbuf: &[u16] = unsafe { core::slice::from_raw_parts(p, W * H) };
        let mut resp = req.into_response(200, None, &[("Content-Type", "image/bmp")])?;
        resp.write_all(&hdr)?;
        let mut chunk = vec![0u8; W * 2 * 16];
        for y0 in (0..H).step_by(16) {
            let src = &fbuf[y0 * W..(y0 + 16) * W];
            for (i, v) in src.iter().enumerate() {
                chunk[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
            }
            resp.write_all(&chunk)?;
        }
        Ok(())
    })?;

    // Uzaktan denetim (test ve gösterim): c=tap&x=&y=, c=swipe&x0=&y0=&x1=&y1=, c=home, c=open&id=
    {
        let rm = remote.clone();
        server.fn_handler("/api/remote", Method::Post, move |req| -> Result<()> {
            let uri = req.uri().to_string();
            let n = |k: &str| query(&uri, k).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
            let cmd = match query(&uri, "c").as_deref() {
                Some("tap") => Remote::Tap(n("x"), n("y")),
                Some("swipe") => Remote::Swipe(n("x0"), n("y0"), n("x1"), n("y1")),
                Some("home") => Remote::Home,
                Some("open") => Remote::Open(query(&uri, "id").unwrap_or_default()),
                _ => return bad(req, "unknown command"),
            };
            let _ = rm.lock().unwrap().send(cmd);
            ok(req)
        })?;
    }

    server.fn_handler("/api/restart", Method::Post, |req| -> Result<()> {
        ok(req)?;
        restart_later();
        Ok(())
    })?;

    // Kablosuz yazılım güncelleme: gövde `espflash save-image` imajıdır
    {
        let sh = shared.clone();
        server.fn_handler("/api/ota", Method::Post, move |mut req| -> Result<()> {
            let len = req.content_len().unwrap_or(0) as usize;
            if !(64 * 1024..=4 * 1024 * 1024).contains(&len) {
                return bad(req, "invalid image size");
            }
            sh.ota.store(1, Ordering::Relaxed);
            match receive_ota(&mut req, len, &sh) {
                Ok(()) => {
                    sh.ota.store(101, Ordering::Relaxed);
                    info!("OTA tamamlandı ({len} bayt), yeniden başlatılıyor");
                    ok(req)?;
                    restart_later();
                    Ok(())
                }
                Err(e) => {
                    sh.ota.store(0, Ordering::Relaxed);
                    log::error!("OTA başarısız: {e:#}");
                    bad(req, &format!("update failed: {e}"))
                }
            }
        })?;
    }

    // Radyo sayfası ve API (/radio, /radio/api/...)
    if let Some(r) = crate::radio::get() {
        crate::radio::web::register(&mut server, r.shared.clone(), r.storage.clone(), r.sender())?;
    }
    Ok(server)
}

fn receive_ota(req: &mut Req, len: usize, sh: &Shared) -> Result<()> {
    let mut ota = EspOta::new()?;
    // Bölümün tamamını baştan silmek (4 MB) 20 s'yi aşıp bağlantıyı düşürüyordu;
    // sıralı yazma kipinde her sektör yazılırken silinir.
    let mut update = ota.initiate_update_with_known_size(esp_idf_svc::sys::OTA_WITH_SEQUENTIAL_WRITES as usize)?;
    let mut buf = vec![0u8; 8192];
    let mut done = 0usize;
    while done < len {
        let n = req.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if done == 0 && buf[0] != 0xE9 {
            return Err(anyhow!("file is not an ESP32 application image"));
        }
        update.write(&buf[..n])?;
        done += n;
        sh.ota.store(1 + (done * 100 / len) as u8, Ordering::Relaxed);
    }
    if done != len {
        return Err(anyhow!("incomplete upload ({done}/{len})"));
    }
    update.complete()?;
    Ok(())
}

fn restart_later() {
    let _ = std::thread::Builder::new().stack_size(4096).spawn(|| {
        std::thread::sleep(Duration::from_millis(800));
        unsafe { esp_idf_svc::sys::esp_restart() };
    });
}
