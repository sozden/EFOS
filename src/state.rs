//! Görevler arasında paylaşılan sistem durumu.

use std::sync::atomic::{AtomicI32, AtomicU8};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum NetMode {
    #[default]
    Off,
    /// Ev ağına bağlı
    Station,
    /// Kurulum erişim noktası açık
    SetupAp,
}

#[derive(Clone, Default, Debug)]
pub struct Net {
    pub mode: NetMode,
    pub ssid: String,
    pub ip: String,
    /// Kurulum modunda: bağlanılamayan kayıtlı ağ ve nedeni
    pub fail: Option<(String, String)>,
}

#[derive(Clone, Default, Debug)]
pub struct SdInfo {
    /// Kartın kendi adı (CID), ör. "SD32G"
    pub name: String,
    pub total: u64,
    pub free: u64,
}

/// Web sayfasından ya da uzaktan denetimden ana döngüye giden istekler
#[derive(Debug)]
pub enum Remote {
    /// Ekrana dokunma benzetimi (x, y)
    Tap(i32, i32),
    /// Sürükleme benzetimi (x0, y0) → (x1, y1)
    Swipe(i32, i32, i32, i32),
    /// Ana ekrana dön
    Home,
    /// Uygulamayı aç (kimliğiyle)
    Open(String),
}

pub struct Shared {
    pub net: Mutex<Net>,
    pub rssi: AtomicI32,
    pub sd: Mutex<Option<SdInfo>>,
    /// Yerel saat farkı (dakika, UTC'ye göre)
    pub tz_min: AtomicI32,
    pub call: Mutex<String>,
    pub grid: Mutex<String>,
    /// OTA ilerlemesi: 0 yok, 1..101 yüzde + 1
    pub ota: AtomicU8,
}

impl Shared {
    pub fn new(tz_min: i32, call: String, grid: String) -> Arc<Self> {
        Arc::new(Self {
            net: Mutex::new(Net::default()),
            rssi: AtomicI32::new(-100),
            sd: Mutex::new(None),
            tz_min: AtomicI32::new(tz_min),
            call: Mutex::new(call),
            grid: Mutex::new(grid),
            ota: AtomicU8::new(0),
        })
    }
}
