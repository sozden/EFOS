//! Propagation: güneş verisi ve HF/VHF bant durumu (N0NBH, hamqsl.com).
//!
//! Veri arka planda HTTPS ile çekilir ve bellekte kalır; uygulama yeniden
//! açılınca hemen görünür. Açıkken 15 dakikada bir yenilenir (kaynak da en sık
//! bu kadar güncelleniyor).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use log::{info, warn};

use super::{c, App, Ctx, Rect, Strip, HEADER};
use crate::fonts::*;
use crate::gfx;
use crate::lcd::Framebuffer;

const URL: &str = "https://www.hamqsl.com/solarxml.php";
const REFRESH: Duration = Duration::from_secs(15 * 60);

const L: Rect = Rect::new(20, HEADER + 14, 370, 408);
const HF: Rect = Rect::new(410, HEADER + 14, 370, 250);
const VHF: Rect = Rect::new(410, HEADER + 278, 370, 144);

#[derive(Clone, Default)]
struct Solar {
    updated: String,
    sfi: String,
    a: String,
    k: String,
    xray: String,
    ssn: String,
    wind: String,
    bz: String,
    geomag: String,
    noise: String,
    aurora: String,
    /// (bant, gündüz, gece)
    hf: Vec<(String, String, String)>,
    /// (ad, durum)
    vhf: Vec<(String, String)>,
}

#[derive(Default)]
struct Store {
    data: Option<Solar>,
    fetched: Option<Instant>,
    busy: bool,
    error: String,
    gen: u32,
}

static STORE: Mutex<Store> = Mutex::new(Store { data: None, fetched: None, busy: false, error: String::new(), gen: 0 });

/// Veri yoksa ya da eskiyse arka planda çek
fn refresh_if_needed() {
    {
        let mut s = STORE.lock().unwrap();
        if s.busy || s.fetched.is_some_and(|t| t.elapsed() < REFRESH) {
            return;
        }
        s.busy = true;
        s.gen += 1;
    }
    let r = crate::task::spawn_psram(c"prop", 16 * 1024, 3, esp_idf_svc::hal::cpu::Core::Core0, || {
        let res = fetch();
        let mut s = STORE.lock().unwrap();
        s.busy = false;
        s.gen += 1;
        match res {
            Ok(d) => {
                info!("Yayılım verisi alındı: SFI {}, K {}", d.sfi, d.k);
                s.data = Some(d);
                s.fetched = Some(Instant::now());
                s.error.clear();
            }
            Err(e) => {
                warn!("Yayılım verisi alınamadı: {e}");
                s.error = e.to_string();
                // Bir dakika sonra yeniden denensin
                s.fetched = Some(Instant::now() - REFRESH + Duration::from_secs(60));
            }
        }
    });
    if r.is_err() {
        let mut s = STORE.lock().unwrap();
        s.busy = false;
        s.error = "no memory for download".into();
    }
}

fn fetch() -> Result<Solar> {
    use esp_idf_svc::http::client::{Configuration as HttpConfig, EspHttpConnection, FollowRedirectsPolicy};
    let mut conn = EspHttpConnection::new(&HttpConfig {
        buffer_size: Some(2048),
        buffer_size_tx: Some(1024),
        timeout: Some(Duration::from_secs(12)),
        follow_redirects_policy: FollowRedirectsPolicy::FollowAll,
        crt_bundle_attach: Some(esp_idf_svc::sys::esp_crt_bundle_attach),
        ..Default::default()
    })?;
    conn.initiate_request(esp_idf_svc::http::Method::Get, URL, &[("User-Agent", "EFOS")])?;
    conn.initiate_response()?;
    let status = conn.status();
    if status != 200 {
        return Err(anyhow!("HTTP {status}"));
    }
    let mut body = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        let n = conn.read(&mut buf).map_err(|e| anyhow!("read: {e}"))?;
        if n == 0 {
            break;
        }
        if body.len() + n > 32 * 1024 {
            return Err(anyhow!("response too large"));
        }
        body.extend_from_slice(&buf[..n]);
    }
    parse(&String::from_utf8_lossy(&body)).ok_or_else(|| anyhow!("unexpected data"))
}

/// `<tag>değer</tag>` içeriği (ilk eşleşme), kırpılmış
fn tag(x: &str, name: &str) -> String {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    x.find(&open)
        .and_then(|i| {
            let rest = &x[i + open.len()..];
            rest.find(&close).map(|j| rest[..j].trim().to_string())
        })
        .unwrap_or_default()
}

/// `<el a="..." b="...">değer</el>` öğelerinin (öznitelikler, değer) listesi
fn elements<'a>(x: &'a str, el: &str) -> Vec<(&'a str, String)> {
    let open = format!("<{el} ");
    let close = format!("</{el}>");
    let mut out = Vec::new();
    let mut rest = x;
    while let Some(i) = rest.find(&open) {
        let after = &rest[i + open.len()..];
        let Some(gt) = after.find('>') else { break };
        let attrs = &after[..gt];
        let body = &after[gt + 1..];
        let Some(end) = body.find(&close) else { break };
        out.push((attrs, body[..end].trim().to_string()));
        rest = &body[end..];
    }
    out
}

fn attr(attrs: &str, name: &str) -> String {
    let key = format!("{name}=\"");
    attrs
        .find(&key)
        .and_then(|i| {
            let r = &attrs[i + key.len()..];
            r.find('"').map(|j| r[..j].to_string())
        })
        .unwrap_or_default()
}

fn parse(x: &str) -> Option<Solar> {
    let sfi = tag(x, "solarflux");
    if sfi.is_empty() {
        return None;
    }
    let mut hf: Vec<(String, String, String)> = Vec::new();
    for (a, v) in elements(x, "band") {
        let name = attr(a, "name");
        let day = attr(a, "time") == "day";
        match hf.iter_mut().find(|b| b.0 == name) {
            Some(b) => {
                if day {
                    b.1 = v
                } else {
                    b.2 = v
                }
            }
            None => hf.push(if day { (name, v, String::new()) } else { (name, String::new(), v) }),
        }
    }
    let vhf = elements(x, "phenomenon")
        .into_iter()
        .map(|(a, v)| {
            let label = match (attr(a, "name").as_str(), attr(a, "location").as_str()) {
                ("vhf-aurora", _) => "Aurora (VHF)".to_string(),
                ("E-Skip", "europe") => "Es Europe 2m".to_string(),
                ("E-Skip", "europe_6m") => "Es Europe 6m".to_string(),
                ("E-Skip", "europe_4m") => "Es Europe 4m".to_string(),
                ("E-Skip", "north_america") => "Es N. America".to_string(),
                (n, l) => format!("{n} {l}"),
            };
            (label, v)
        })
        .filter(|(l, _)| !l.starts_with("Es N."))
        .collect();
    Some(Solar {
        updated: tag(x, "updated"),
        sfi,
        a: tag(x, "aindex"),
        k: tag(x, "kindex"),
        xray: tag(x, "xray"),
        ssn: tag(x, "sunspots"),
        wind: tag(x, "solarwind"),
        bz: tag(x, "magneticfield"),
        geomag: tag(x, "geomagfield"),
        noise: tag(x, "signalnoise"),
        aurora: tag(x, "aurora"),
        hf,
        vhf,
    })
}

// ------------------------------------------------------------------ çizim

fn cond_color(s: &str) -> u16 {
    match s.to_ascii_lowercase().as_str() {
        "good" => c::GREEN,
        "fair" => c::AMBER,
        "poor" => c::RED,
        _ => c::DIM,
    }
}

fn k_color(k: i32) -> u16 {
    match k {
        ..=3 => c::GREEN,
        4 => c::AMBER,
        _ => c::RED,
    }
}

pub struct Prop {
    strip: Strip,
    gen: u32,
    last_try: Instant,
}

impl Prop {
    pub fn new() -> Self {
        Self { strip: Strip::new(HEADER, (480 - HEADER) as usize), gen: u32::MAX, last_try: Instant::now() }
    }

    fn draw(&mut self, fb: &mut Framebuffer) {
        let (data, busy, error) = {
            let s = STORE.lock().unwrap();
            (s.data.clone(), s.busy, s.error.clone())
        };
        self.strip.draw(fb, |s| {
            let o = -HEADER;
            super::clear_area(s, o);
            for (r, t) in [(L, "SOLAR"), (HF, "HF BANDS"), (VHF, "VHF")] {
                super::card(s, Rect::new(r.x, r.y + o, r.w, r.h), t);
            }
            let Some(d) = data else {
                let msg = if busy {
                    "Loading solar data…".to_string()
                } else if !error.is_empty() {
                    format!("Couldn't load: {error}")
                } else {
                    "No data".to_string()
                };
                gfx::text_c(s, &F_R18, 400, 260 + o, &msg, c::MU);
                return;
            };

            // --- Güneş ---
            let x = L.x + 18;
            gfx::text(s, &F_N64, x - 4, L.y + 104 + o, &d.sfi, c::TX);
            let sw = gfx::text_w(&F_N64, &d.sfi);
            gfx::text(s, &F_B16, x + sw + 8, L.y + 80 + o, "SFI", c::AMBER);
            gfx::text(s, &F_R14, x + sw + 8, L.y + 100 + o, "solar flux", c::MU);
            gfx::text_r(s, &F_B22, L.x + L.w - 18, L.y + 82 + o, &d.ssn, c::TX);
            gfx::text_r(s, &F_R14, L.x + L.w - 18, L.y + 100 + o, "sunspots", c::MU);

            // K indeksi: 0–9 kutuları
            let k: i32 = d.k.trim().parse().unwrap_or(0);
            let ky = L.y + 124 + o;
            gfx::text(s, &F_B16, x, ky + 20, &format!("K {k}"), k_color(k));
            for i in 0..9 {
                let col = if i < k { k_color(i + 1) } else { c::CARD2 };
                gfx::rrect(s, x + 50 + i * 32, ky + 4, 28, 20, 4, col);
            }
            gfx::text_r(s, &F_B14, L.x + L.w - 18, ky + 44, &d.geomag, k_color(k));
            gfx::text(s, &F_R14, x, ky + 44, "geomagnetic field", c::MU);

            let rows: [(&str, String); 7] = [
                ("A index", d.a.clone()),
                ("X-ray", d.xray.clone()),
                ("Solar wind", format!("{} km/s", d.wind)),
                ("Bz", format!("{} nT", d.bz)),
                ("Noise", d.noise.clone()),
                ("Aurora", d.aurora.clone()),
                ("Updated", d.updated.replace(" GMT", " UTC")),
            ];
            for (i, (kk, v)) in rows.iter().enumerate() {
                let y = L.y + 212 + i as i32 * 28 + o;
                super::kv(s, x, L.w - 36, y, kk, v);
                if i + 1 < rows.len() {
                    gfx::fill(s, x, y + 10, L.w - 36, 1, c::LINE);
                }
            }

            // --- HF ---
            let (cd, cn) = (HF.x + 196, HF.x + 296);
            gfx::text_c(s, &F_B14, cd, HF.y + 24 + o, "DAY", c::MU);
            gfx::text_c(s, &F_B14, cn, HF.y + 24 + o, "NIGHT", c::MU);
            for (i, (band, day, night)) in d.hf.iter().take(4).enumerate() {
                let y = HF.y + 44 + i as i32 * 50 + o;
                gfx::text(s, &F_B18, HF.x + 18, y + 27, band, c::TX);
                for (cx, v) in [(cd, day), (cn, night)] {
                    let col = cond_color(v);
                    gfx::rrect(s, cx - 44, y + 6, 88, 30, 15, gfx::blend(c::CARD, col, 70));
                    gfx::text_c(s, &F_B16, cx, y + 27, v, col);
                }
            }

            // --- VHF ---
            for (i, (name, v)) in d.vhf.iter().take(4).enumerate() {
                let y = VHF.y + 58 + i as i32 * 24 + o;
                gfx::text(s, &F_R16, VHF.x + 18, y, name, c::MU);
                let open = !v.to_ascii_lowercase().contains("closed");
                gfx::text_r(s, &F_B16, VHF.x + VHF.w - 18, y, v, if open { c::GREEN } else { c::DIM });
            }

            if busy {
                gfx::text_r(s, &F_R14, L.x + L.w - 18, L.y + 24 + o, "updating…", c::DIM);
            } else if !error.is_empty() {
                gfx::text_r(s, &F_R14, L.x + L.w - 18, L.y + 24 + o, "update failed", c::RED);
            }
        });
    }
}

impl App for Prop {
    fn enter(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        refresh_if_needed();
        self.last_try = Instant::now();
        self.gen = u32::MAX;
        self.tick(fb, _cx);
    }

    fn tick(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        if self.last_try.elapsed() > Duration::from_secs(30) {
            self.last_try = Instant::now();
            refresh_if_needed();
        }
        let gen = STORE.lock().unwrap().gen;
        if gen != self.gen {
            self.gen = gen;
            self.draw(fb);
        }
    }
}
