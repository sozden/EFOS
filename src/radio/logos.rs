//! İstasyon logoları: 160×160 RGB565 (51 200 bayt, küçük sonlu), SPIFFS'te saklanır.
//! (RadyoRS'ta 48×48 gri tondu; Hi-Fi deck teması renkli logo gösterir.)
//!
//! Dosya adı istasyon adresinin FNV-1a özetidir; böylece liste yeniden
//! sıralansa da logo istasyonuyla birlikte kalır. Web arayüzü aynı özeti
//! JavaScript'te hesaplar.

use std::collections::HashSet;

use anyhow::{bail, Result};
use log::{info, warn};

pub const SIZE: usize = 160;
pub const BYTES: usize = SIZE * SIZE * 2;
const BASE: &str = "/logo";

/// SPIFFS bölümünü bağlar (ilk açılışta biçimlendirir; birkaç saniye sürebilir).
pub fn mount() -> Result<()> {
    use esp_idf_svc::sys::{esp, esp_vfs_spiffs_conf_t, esp_vfs_spiffs_register};
    let conf = esp_vfs_spiffs_conf_t {
        base_path: c"/logo".as_ptr(),
        partition_label: c"logos".as_ptr(),
        max_files: 4,
        format_if_mount_failed: true,
    };
    esp!(unsafe { esp_vfs_spiffs_register(&conf) })?;
    let n = std::fs::read_dir(BASE).map(|d| d.count()).unwrap_or(0);
    info!("Logo deposu hazır ({n} logo)");
    Ok(())
}

/// 32 bit FNV-1a (web arayüzündeki `logoKey` ile aynı)
pub fn key(url: &str) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for b in url.trim().bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

pub fn parse_key(s: &str) -> Option<u32> {
    if s.len() == 8 {
        u32::from_str_radix(s, 16).ok()
    } else {
        None
    }
}

fn path(key: u32) -> String {
    format!("{BASE}/{key:08x}.c16")
}

pub fn load(key: u32) -> Option<Vec<u8>> {
    let data = std::fs::read(path(key)).ok()?;
    (data.len() == BYTES).then_some(data)
}

/// Ekrana hazır renkli logo
pub fn load_rgb(key: u32) -> Option<Vec<u16>> {
    let d = load(key)?;
    Some(d.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect())
}

pub fn save(key: u32, data: &[u8]) -> Result<()> {
    if data.len() != BYTES {
        bail!("logo must be {BYTES} bytes");
    }
    std::fs::write(path(key), data)?;
    Ok(())
}

pub fn delete(key: u32) {
    let _ = std::fs::remove_file(path(key));
}

/// Listede artık bulunmayan istasyonların logolarını siler.
pub fn prune(urls: &[&str]) {
    let keep: HashSet<String> = urls.iter().map(|u| format!("{:08x}.c16", key(u))).collect();
    let Ok(dir) = std::fs::read_dir(BASE) else { return };
    for e in dir.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !keep.contains(&name) {
            if let Err(err) = std::fs::remove_file(e.path()) {
                warn!("Logo silinemedi {name}: {err}");
            }
        }
    }
}
