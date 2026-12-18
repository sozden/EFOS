//! Ayarların NVS'de saklanması.

use std::sync::Mutex;

use anyhow::Result;
use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};
use log::info;

// Değiştirilirse kayıtlı ayarlar kaybolur
const NS: &str = "efos";
const K_SSID: &str = "ssid";
const K_PASS: &str = "pass";
const K_TZ: &str = "tz";
const K_CALL: &str = "call";
const K_GRID: &str = "grid";

/// Türkiye: UTC+3
pub const DEFAULT_TZ_MIN: i32 = 180;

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

    fn get_str(nvs: &EspNvs<NvsDefault>, key: &str) -> Option<String> {
        let mut b = [0u8; 96];
        let s = nvs.get_str(key, &mut b).ok().flatten()?.to_string();
        (!s.is_empty()).then_some(s)
    }

    /// Kayıtlı ağ; yoksa aynı karttaki Radio Touch ya da QMXPan kaydı
    pub fn wifi(&self) -> Option<(String, String)> {
        // Kendi kaydı varsa (boş da olsa: "ağı unut") yalnız ona bakılır
        {
            let nvs = self.nvs.lock().unwrap();
            let mut b = [0u8; 96];
            if let Ok(Some(s)) = nvs.get_str(K_SSID, &mut b) {
                let s = s.to_string();
                return (!s.is_empty()).then(|| (s, Self::get_str(&nvs, K_PASS).unwrap_or_default()));
            }
        }
        for ns in ["radiotouch", "qmxpan"] {
            if let Ok(q) = EspNvs::<NvsDefault>::new(self.part.clone(), ns, false) {
                if let Some(s) = Self::get_str(&q, K_SSID) {
                    info!("Wi-Fi bilgisi '{ns}' kaydından alındı");
                    return Some((s, Self::get_str(&q, K_PASS).unwrap_or_default()));
                }
            }
        }
        None
    }

    pub fn set_wifi(&self, ssid: &str, pass: &str) -> Result<()> {
        let nvs = self.nvs.lock().unwrap();
        nvs.set_str(K_SSID, ssid)?;
        nvs.set_str(K_PASS, pass)?;
        Ok(())
    }

    /// Uygulamaların küçük sayısal ayarları (anahtar ≤ 15 karakter)
    pub fn get_u32(&self, key: &str) -> Option<u32> {
        self.nvs.lock().unwrap().get_u32(key).ok().flatten()
    }

    pub fn set_u32(&self, key: &str, v: u32) {
        if self.get_u32(key) != Some(v) {
            if let Err(e) = self.nvs.lock().unwrap().set_u32(key, v) {
                log::warn!("Ayar kaydedilemedi ({key}): {e}");
            }
        }
    }

    pub fn tz_min(&self) -> i32 {
        self.nvs.lock().unwrap().get_i32(K_TZ).ok().flatten().unwrap_or(DEFAULT_TZ_MIN)
    }

    pub fn set_tz_min(&self, v: i32) -> Result<()> {
        self.nvs.lock().unwrap().set_i32(K_TZ, v)?;
        Ok(())
    }

    /// Çağrı işareti: kendi kaydı ya da QMXPan'ın "dxcall" kaydı
    pub fn call(&self) -> String {
        let own = Self::get_str(&self.nvs.lock().unwrap(), K_CALL);
        own.or_else(|| {
            let q = EspNvs::<NvsDefault>::new(self.part.clone(), "qmxpan", false).ok()?;
            Self::get_str(&q, "dxcall")
        })
        .unwrap_or_default()
    }

    /// Konum kodu (Maidenhead): kendi kaydı ya da QMXPan'ın "qth" kaydı
    pub fn grid(&self) -> String {
        let own = Self::get_str(&self.nvs.lock().unwrap(), K_GRID);
        own.or_else(|| {
            let q = EspNvs::<NvsDefault>::new(self.part.clone(), "qmxpan", false).ok()?;
            Self::get_str(&q, "qth")
        })
        .unwrap_or_default()
    }

    pub fn set_station(&self, call: &str, grid: &str) -> Result<()> {
        let nvs = self.nvs.lock().unwrap();
        nvs.set_str(K_CALL, call)?;
        nvs.set_str(K_GRID, grid)?;
        Ok(())
    }
}

/// Saat dilimini (dakika) C kütüphanesine bildirir
pub fn apply_tz(min: i32) {
    // POSIX TZ'de işaret terstir: UTC+3 → "<+03>-3"
    let sign = if min >= 0 { '-' } else { '+' };
    let a = min.abs();
    let tz = format!("LOC{sign}{}:{:02}", a / 60, a % 60);
    std::env::set_var("TZ", tz);
    unsafe { esp_idf_svc::sys::tzset() };
}
