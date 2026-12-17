//! microSD kart: SPI2 üzerinden (SCK=GPIO12, MOSI=GPIO11, MISO=GPIO13), FAT, `/sd` altında.
//!
//! Kartın CS hattı CH422G'nin EXIO4 ucunda; SPI sürücüsü onu süremediği için
//! CS açılışta kalıcı olarak düşük tutulur (SPI hattında başka aygıt yok).
//! Kart algılama ucu yok: takılı değilse bağlama başarısız olur, Files
//! uygulaması ya da web isteği yeniden dener.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use anyhow::{anyhow, Result};
use esp_idf_svc::fs::fatfs::Fatfs;
use esp_idf_svc::hal::gpio::{AnyIOPin, Gpio11, Gpio12, Gpio13};
use esp_idf_svc::hal::sd::{spi::SdSpiHostDriver, SdCardConfiguration, SdCardDriver};
use esp_idf_svc::hal::spi::{config::DriverConfig, Dma, SpiDriver, SPI2};
use esp_idf_svc::io::vfs::MountedFatfs;
use log::{info, warn};

use crate::state::{SdInfo, Shared};

pub const ROOT: &str = "/sd";

static MOUNTED: AtomicBool = AtomicBool::new(false);
static LOCK: Mutex<()> = Mutex::new(());

pub fn mounted() -> bool {
    MOUNTED.load(Ordering::SeqCst)
}

/// Kartı bağlar (zaten bağlıysa yalnız boş alanı günceller).
pub fn mount(shared: &Shared) -> Result<()> {
    let _g = LOCK.lock().unwrap();
    if mounted() {
        refresh(shared);
        return Ok(());
    }
    // SAFETY: SPI2 ve GPIO11/12/13 başka hiçbir yerde kullanılmıyor; başarısız
    // denemede sürücüler düşer ve çevre birimi serbest kalır.
    let spi = SpiDriver::new(
        unsafe { SPI2::steal() },
        unsafe { Gpio12::steal() },
        unsafe { Gpio11::steal() },
        Some(unsafe { Gpio13::steal() }),
        &DriverConfig::default().dma(Dma::Auto(4096)),
    )?;
    let host = SdSpiHostDriver::new(spi, AnyIOPin::none(), AnyIOPin::none(), AnyIOPin::none(), AnyIOPin::none(), None)?;
    let mut cfg = SdCardConfiguration::new();
    cfg.speed_khz = 20_000;
    let card = SdCardDriver::new_spi(host, &cfg).map_err(|e| anyhow!("no card ({e})"))?;

    let c = card.card();
    // SAFETY: SD kartlarda birlik alanı CID tutar (SDIO değil)
    let raw = unsafe { c.__bindgen_anon_1.cid.name };
    let name: String = raw
        .iter()
        .take_while(|&&b| b != 0)
        .map(|&b| b as u8 as char)
        .collect();
    let size = c.csd.capacity as u64 * c.csd.sector_size as u64;
    info!("SD kart: {name}, {} MB", size / (1024 * 1024));

    let m = MountedFatfs::mount(Fatfs::new_sdcard(0, card)?, ROOT, 8)?;
    // Kart çalışma boyunca bağlı kalır
    Box::leak(Box::new(m));
    MOUNTED.store(true, Ordering::SeqCst);
    *shared.sd.lock().unwrap() = Some(SdInfo { name, total: size, free: 0 });
    refresh(shared);
    Ok(())
}

/// Toplam ve boş alanı FAT'tan okur
pub fn refresh(shared: &Shared) {
    let (mut total, mut free) = (0u64, 0u64);
    let r = unsafe { esp_idf_svc::sys::extra::esp_vfs_fat_info(c"/sd".as_ptr(), &mut total, &mut free) };
    if r != 0 {
        warn!("SD bilgisi okunamadı: {r}");
        return;
    }
    if let Some(sd) = shared.sd.lock().unwrap().as_mut() {
        sd.total = total;
        sd.free = free;
    }
}

/// "14.2 GB", "820 MB" gibi kısa boyut yazısı
pub fn human(b: u64) -> String {
    const K: f64 = 1024.0;
    let f = b as f64;
    if f >= K * K * K {
        format!("{:.1} GB", f / (K * K * K))
    } else if f >= K * K {
        format!("{:.0} MB", f / (K * K))
    } else if f >= K {
        format!("{:.0} KB", f / K)
    } else {
        format!("{b} B")
    }
}
