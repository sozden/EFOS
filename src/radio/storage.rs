//! Ayarların ve istasyon listesinin NVS'de saklanması.

use std::sync::Mutex;

use anyhow::Result;
use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};
use log::{info, warn};

use crate::radio::state::{Station, MAX_STATIONS};

// Değiştirilirse kayıtlı Wi-Fi ve istasyonlar kaybolur
const NS: &str = "radiotouch";
const K_STATIONS: &str = "stations";
const K_VOLUME: &str = "volume";
const K_LAST: &str = "last";
const K_VIEW: &str = "view";
const K_LEVELING: &str = "level";
pub const K_BRIGHTNESS: &str = "bright";
/// Ton değerleri +64 kaydırılmış u8 olarak saklanır
pub const K_BASS: &str = "bass";
pub const K_TREBLE: &str = "treble";
pub const K_NIGHT_START: &str = "nstart";
pub const K_NIGHT_END: &str = "nend";

pub struct Storage {
    nvs: Mutex<EspNvs<NvsDefault>>,
}

impl Storage {
    pub fn new(part: EspDefaultNvsPartition) -> Result<Self> {
        Ok(Self {
            nvs: Mutex::new(EspNvs::new(part, NS, true)?),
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
