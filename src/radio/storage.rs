//! Ayarların ve istasyon listesinin NVS'de saklanması.

use std::sync::Mutex;

use anyhow::Result;
use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};
use log::{info, warn};

use crate::radio::state::{Station, MAX_STATIONS};
use crate::radio::weather::Location;

// Değiştirilirse kayıtlı Wi-Fi ve istasyonlar kaybolur
const NS: &str = "radiotouch";
const K_STATIONS: &str = "stations";
const K_VOLUME: &str = "volume";
const K_LAST: &str = "last";
const K_VIEW: &str = "view";
const K_SSID: &str = "ssid";
const K_PASS: &str = "pass";
const K_WLOC: &str = "wloc";
const K_LEVELING: &str = "level";
pub const K_BRIGHTNESS: &str = "bright";
/// Ton değerleri +64 kaydırılmış u8 olarak saklanır
pub const K_BASS: &str = "bass";
pub const K_TREBLE: &str = "treble";
pub const K_WSHOW: &str = "wshow";
pub const K_ART: &str = "art";
pub const K_NIGHT_START: &str = "nstart";
pub const K_NIGHT_END: &str = "nend";

pub struct Storage {
    nvs: Mutex<EspNvs<NvsDefault>>,
    part: EspDefaultNvsPartition,
}

impl Storage {
    pub fn new(part: EspDefaultNvsPartition) -> Result<Self> {
        Ok(Self {
            nvs: Mutex::new(EspNvs::new(part.clone(), NS, true)?),
            part,
        })
    }

    pub fn load_stations(&self) -> Vec<Station> {
        let nvs = self.nvs.lock().unwrap();
        let len = match nvs.blob_len(K_STATIONS) {
            Ok(Some(n)) => n,
            _ => return default_stations(),
        };
        let mut buf = vec![0u8; len];
        match nvs.get_blob(K_STATIONS, &mut buf) {
            Ok(Some(data)) => match serde_json::from_slice::<Vec<Station>>(data) {
                Ok(list) => list,
                Err(e) => {
                    warn!("İstasyon listesi okunamadı: {e}");
                    default_stations()
                }
            },
            _ => default_stations(),
        }
    }

    pub fn save_stations(&self, list: &[Station]) -> Result<()> {
        let list = &list[..list.len().min(MAX_STATIONS)];
        let json = serde_json::to_vec(list)?;
        self.nvs.lock().unwrap().set_blob(K_STATIONS, &json)?;
        info!("{} istasyon kaydedildi ({} bayt)", list.len(), json.len());
        Ok(())
    }

    pub fn volume(&self) -> u8 {
        self.nvs.lock().unwrap().get_u8(K_VOLUME).ok().flatten().unwrap_or(40)
    }

    pub fn set_volume(&self, v: u8) {
        let _ = self.nvs.lock().unwrap().set_u8(K_VOLUME, v);
    }

    pub fn view(&self) -> u8 {
        self.nvs.lock().unwrap().get_u8(K_VIEW).ok().flatten().unwrap_or(0)
    }

    pub fn set_view(&self, v: u8) {
        let _ = self.nvs.lock().unwrap().set_u8(K_VIEW, v);
    }

    pub fn last_station(&self) -> Option<usize> {
        self.nvs
            .lock()
            .unwrap()
            .get_u16(K_LAST)
            .ok()
            .flatten()
            .map(|v| v as usize)
    }

    pub fn set_last_station(&self, idx: usize) {
        let _ = self.nvs.lock().unwrap().set_u16(K_LAST, idx as u16);
    }

    /// Kayıtlı Wi-Fi; yoksa aynı kartta daha önce çalışan QMXPan'ın kaydı
    /// (kart QMXPan'dan geldiyse kurulum gerekmesin)
    pub fn wifi(&self) -> Option<(String, String)> {
        self.wifi_in(&self.nvs.lock().unwrap()).or_else(|| {
            let q = EspNvs::<NvsDefault>::new(self.part.clone(), "qmxpan", false).ok()?;
            let r = self.wifi_in(&q);
            if r.is_some() {
                info!("Wi-Fi bilgisi QMXPan kaydından alındı");
            }
            r
        })
    }

    fn wifi_in(&self, nvs: &EspNvs<NvsDefault>) -> Option<(String, String)> {
        let mut b1 = [0u8; 64];
        let mut b2 = [0u8; 96];
        let ssid = nvs.get_str(K_SSID, &mut b1).ok().flatten()?.to_string();
        let pass = nvs
            .get_str(K_PASS, &mut b2)
            .ok()
            .flatten()
            .unwrap_or("")
            .to_string();
        if ssid.is_empty() {
            None
        } else {
            Some((ssid, pass))
        }
    }

    /// Basit u8 ayarı (yoksa None)
    pub fn u8_setting(&self, key: &str) -> Option<u8> {
        self.nvs.lock().unwrap().get_u8(key).ok().flatten()
    }

    pub fn set_u8_setting(&self, key: &str, v: u8) {
        let _ = self.nvs.lock().unwrap().set_u8(key, v);
    }

    /// Otomatik ses dengeleme (varsayılan açık)
    pub fn leveling(&self) -> bool {
        self.nvs.lock().unwrap().get_u8(K_LEVELING).ok().flatten().unwrap_or(1) != 0
    }

    pub fn set_leveling(&self, on: bool) {
        let _ = self.nvs.lock().unwrap().set_u8(K_LEVELING, on as u8);
    }

    /// İstasyonun öğrenilmiş ortalama seviyesi (dBFS); anahtar = adresin FNV-1a özeti
    pub fn station_loudness(&self, key: u32) -> Option<i8> {
        self.nvs.lock().unwrap().get_i8(&format!("lv{key:08x}")).ok().flatten()
    }

    pub fn set_station_loudness(&self, key: u32, db: i8) {
        let _ = self.nvs.lock().unwrap().set_i8(&format!("lv{key:08x}"), db);
    }

    /// Hava durumu konumu (JSON olarak saklanır)
    pub fn weather_location(&self) -> Option<Location> {
        let nvs = self.nvs.lock().unwrap();
        let mut buf = [0u8; 192];
        let s = nvs.get_str(K_WLOC, &mut buf).ok().flatten()?;
        serde_json::from_str(s).ok()
    }

    pub fn set_weather_location(&self, loc: Option<&Location>) -> Result<()> {
        let nvs = self.nvs.lock().unwrap();
        match loc {
            Some(l) => nvs.set_str(K_WLOC, &serde_json::to_string(l)?)?,
            None => {
                nvs.remove(K_WLOC)?;
            }
        }
        Ok(())
    }

    pub fn set_wifi(&self, ssid: &str, pass: &str) -> Result<()> {
        let nvs = self.nvs.lock().unwrap();
        nvs.set_str(K_SSID, ssid)?;
        nvs.set_str(K_PASS, pass)?;
        Ok(())
    }
}

/// İlk açılışta gelen birkaç örnek istasyon (web arayüzünden değiştirilebilir).
fn default_stations() -> Vec<Station> {
    [
        ("Radio Paradise", "http://stream.radioparadise.com/mp3-128"),
        ("SomaFM Groove Salad", "http://ice1.somafm.com/groovesalad-128-mp3"),
        ("FIP", "http://icecast.radiofrance.fr/fip-midfi.mp3"),
        ("SomaFM Secret Agent", "http://ice1.somafm.com/secretagent-128-mp3"),
    ]
    .into_iter()
    .map(|(n, u)| Station {
        name: n.into(),
        url: u.into(),
    })
    .collect()
}
