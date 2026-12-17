//! Hava durumu: Open-Meteo'dan (ücretsiz, API anahtarı gerekmez) 15 dakikada bir
//! anlık sıcaklık, hava kodu ve günün en düşük/en yüksek sıcaklığı alınır.
//! Konum web arayüzünden seçilir ve NVS'de saklanır.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use log::{info, warn};
use serde::{Deserialize, Serialize};

use crate::radio::state::{NetMode, Shared};

/// Başarılı bir okumadan sonra yenileme aralığı
const REFRESH: Duration = Duration::from_secs(15 * 60);
/// Hata sonrası yeniden deneme aralığı
const RETRY: Duration = Duration::from_secs(60);
/// Bu kadar eski veri ekranda gösterilmez
pub const STALE_AFTER: Duration = Duration::from_secs(2 * 60 * 60);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Location {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
}

/// Ekranda çizilecek hava simgesi
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Sun,
    Moon,
    PartlyDay,
    PartlyNight,
    Cloud,
    Fog,
    Drizzle,
    Rain,
    Snow,
    Thunder,
}

#[derive(Clone, Debug)]
pub struct Weather {
    pub temp: f32,
    pub code: u8,
    pub is_day: bool,
    pub tmin: f32,
    pub tmax: f32,
    pub wind_kmh: f32,
    pub updated: Instant,
}

impl Weather {
    /// WMO hava kodunun kısa İngilizce adı (ekran ve web)
    pub fn label(&self) -> &'static str {
        match self.code {
            0 => "Clear",
            1 => "Mainly clear",
            2 => "Partly cloudy",
            3 => "Overcast",
            45 | 48 => "Fog",
            51..=55 => "Drizzle",
            // Saat ekranındaki ~90 piksellik sütuna sığacak kısa adlar
            56 | 57 => "Icy drizzle",
            61..=65 => "Rain",
            66 | 67 => "Icy rain",
            71..=75 | 77 => "Snow",
            80..=82 => "Rain showers",
            85 | 86 => "Snow showers",
            95..=99 => "Thunderstorm",
            _ => "",
        }
    }

    pub fn icon(&self) -> Icon {
        match self.code {
            0 | 1 => {
                if self.is_day {
                    Icon::Sun
                } else {
                    Icon::Moon
                }
            }
            2 => {
                if self.is_day {
                    Icon::PartlyDay
                } else {
                    Icon::PartlyNight
                }
            }
            3 => Icon::Cloud,
            45 | 48 => Icon::Fog,
            51..=57 => Icon::Drizzle,
            61..=67 | 80..=82 => Icon::Rain,
            71..=77 | 85 | 86 => Icon::Snow,
            95..=99 => Icon::Thunder,
            _ => Icon::Cloud,
        }
    }

    pub fn fresh(&self) -> bool {
        self.updated.elapsed() < STALE_AFTER
    }
}

/// Arka plan görevi: konum varsa hava durumunu düzenli olarak yeniler.
/// `shared.weather_gen` değişince (konum değişti) hemen yeniden okur.
pub fn run(shared: Arc<Shared>) {
    let mut next_at = Instant::now();
    let mut seen_gen = shared.weather_gen.load(Ordering::Relaxed);
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let gen = shared.weather_gen.load(Ordering::Relaxed);
        if gen != seen_gen {
            seen_gen = gen;
            *shared.weather.lock().unwrap() = None;
            next_at = Instant::now();
        }
        if Instant::now() < next_at {
            continue;
        }
        if shared.net.lock().unwrap().mode != NetMode::Station {
            next_at = Instant::now() + RETRY;
            continue;
        }
        let Some(loc) = shared.weather_loc.lock().unwrap().clone() else {
            next_at = Instant::now() + RETRY;
            continue;
        };
        match fetch(&loc) {
            Ok(w) => {
                info!(
                    "Hava durumu ({}): {:.1}°C, kod {}, {:.0}/{:.0}°C",
                    loc.name, w.temp, w.code, w.tmin, w.tmax
                );
                // Bu arada konum değiştiyse eski konumun verisini yazma
                if shared.weather_gen.load(Ordering::Relaxed) == seen_gen {
                    *shared.weather.lock().unwrap() = Some(w);
                }
                next_at = Instant::now() + REFRESH;
            }
            Err(e) => {
                warn!("Hava durumu alınamadı: {e:#}");
                next_at = Instant::now() + RETRY;
            }
        }
    }
}

fn fetch(loc: &Location) -> Result<Weather> {
    use esp_idf_svc::http::client::{Configuration as HttpConfig, EspHttpConnection};
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={:.4}&longitude={:.4}\
         &current=temperature_2m,weather_code,is_day,wind_speed_10m\
         &daily=temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=1",
        loc.lat, loc.lon
    );
    let mut conn = EspHttpConnection::new(&HttpConfig {
        buffer_size: Some(2048),
        buffer_size_tx: Some(1024),
        timeout: Some(Duration::from_secs(10)),
        crt_bundle_attach: Some(esp_idf_svc::sys::esp_crt_bundle_attach),
        ..Default::default()
    })?;
    conn.initiate_request(esp_idf_svc::http::Method::Get, &url, &[("User-Agent", "RadioTouch")])?;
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
        if body.len() + n > 16 * 1024 {
            return Err(anyhow!("response too large"));
        }
        body.extend_from_slice(&buf[..n]);
    }
    parse(&body)
}

fn parse(body: &[u8]) -> Result<Weather> {
    let v: serde_json::Value = serde_json::from_slice(body)?;
    let cur = &v["current"];
    let num = |x: &serde_json::Value| x.as_f64().map(|f| f as f32);
    let first = |k: &str| num(&v["daily"][k][0]);
    Ok(Weather {
        temp: num(&cur["temperature_2m"]).ok_or_else(|| anyhow!("no temperature"))?,
        code: cur["weather_code"].as_u64().unwrap_or(3).min(255) as u8,
        is_day: cur["is_day"].as_u64().unwrap_or(1) == 1,
        wind_kmh: num(&cur["wind_speed_10m"]).unwrap_or(0.0),
        tmin: first("temperature_2m_min").unwrap_or(f32::NAN),
        tmax: first("temperature_2m_max").unwrap_or(f32::NAN),
        updated: Instant::now(),
    })
}
