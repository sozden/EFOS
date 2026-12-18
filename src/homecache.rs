//! Ana ekran görüntüsü önbelleği (flash'taki "logos" bölümü).
//!
//! Ana ekranı çizmek ~3 s sürüyor; bu yüzden kabuk eskiden 768 KB'lık bir katmanı
//! hep PSRAM'de tutuyordu. Şimdi her sayfanın görüntüsü bir kez çizilip flash'a
//! yazılır, ana ekrana dönüşte bellek eşlemeli flash'tan (~40 ms) kopyalanır.
//! Böylece ana ekran ve uygulamalar aynı tam ekran tamponunu sırayla kullanır.
//!
//! Her sayfa 1 MB'lık bir yuvada: görüntü (W×H×2 bayt) + yazılımın ELF SHA-256'sı.
//! Yazılım değişince SHA tutmaz ve sayfa yeniden çizilip yazılır.

use std::sync::OnceLock;

use esp_idf_svc::sys::*;
use log::{info, warn};

use crate::lcd::{H, W};

const SLOT: usize = 0x10_0000;
const IMG: usize = W * H * 2;
const TAG: usize = 32;
/// Silinecek alan: görüntü + etiket, 4 KB'a yuvarlanmış
const ERASE: usize = (IMG + TAG + 0xFFF) & !0xFFF;

struct Part {
    part: *const esp_partition_t,
    map: *const u8,
    pages: usize,
}
unsafe impl Send for Part {}
unsafe impl Sync for Part {}

static PART: OnceLock<Option<Part>> = OnceLock::new();

fn part() -> Option<&'static Part> {
    PART.get_or_init(|| unsafe {
        let p = esp_partition_find_first(
            esp_partition_type_t_ESP_PARTITION_TYPE_DATA,
            esp_partition_subtype_t_ESP_PARTITION_SUBTYPE_ANY,
            c"logos".as_ptr(),
        );
        if p.is_null() {
            warn!("Ana ekran önbelleği: 'logos' bölümü yok");
            return None;
        }
        let size = (*p).size as usize;
        let pages = size / SLOT;
        let mut map: *const core::ffi::c_void = core::ptr::null();
        let mut h: esp_partition_mmap_handle_t = 0;
        let r = esp_partition_mmap(p, 0, pages * SLOT, esp_partition_mmap_memory_t_ESP_PARTITION_MMAP_DATA, &mut map, &mut h);
        if r != ESP_OK || map.is_null() {
            warn!("Ana ekran önbelleği eşlenemedi ({r})");
            return None;
        }
        Some(Part { part: p, map: map as *const u8, pages })
    })
    .as_ref()
}

fn tag() -> [u8; TAG] {
    unsafe { (*esp_app_get_description()).app_elf_sha256 }
}

/// Sayfanın kayıtlı görüntüsünü `buf`'a kopyalar; yoksa ya da eskiyse false
pub fn load(page: usize, buf: &mut [u16]) -> bool {
    let Some(p) = part() else { return false };
    if page >= p.pages || buf.len() * 2 != IMG {
        return false;
    }
    unsafe {
        let base = p.map.add(page * SLOT);
        let t = core::slice::from_raw_parts(base.add(IMG), TAG);
        if t != tag() {
            return false;
        }
        core::ptr::copy_nonoverlapping(base, buf.as_mut_ptr() as *mut u8, IMG);
    }
    true
}

/// Sayfanın görüntüsünü yazar (yalnız yazılım değiştikten sonra bir kez)
pub fn store(page: usize, buf: &[u16]) {
    let Some(p) = part() else { return };
    if page >= p.pages || buf.len() * 2 != IMG {
        return;
    }
    let t0 = std::time::Instant::now();
    let off = page * SLOT;
    unsafe {
        let mut r = esp_partition_erase_range(p.part, off, ERASE);
        if r == ESP_OK {
            r = esp_partition_write(p.part, off, buf.as_ptr() as *const _, IMG);
        }
        if r == ESP_OK {
            let t = tag();
            r = esp_partition_write(p.part, off + IMG, t.as_ptr() as *const _, TAG);
        }
        if r != ESP_OK {
            warn!("Ana ekran önbelleği yazılamadı ({r})");
            return;
        }
    }
    info!("Ana ekran sayfa {page} önbelleğe yazıldı: {} ms", t0.elapsed().as_millis());
}
