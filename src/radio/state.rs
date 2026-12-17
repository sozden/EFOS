//! Görevler arasında paylaşılan durum, istasyon tipi ve komutlar.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU16, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::{Deserialize, Serialize};

pub const MAX_STATIONS: usize = 200;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Station {
    pub name: String,
    pub url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PlayState {
    Stopped,
    Connecting,
    Buffering,
    Playing,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Codec {
    Mp3,
    Aac,
    Flac,
    Unknown,
}

impl Codec {
    pub fn label(self) -> &'static str {
        match self {
            Codec::Mp3 => "MP3",
            Codec::Aac => "AAC",
            Codec::Flac => "FLAC",
            Codec::Unknown => "?",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetMode {
    Connecting,
    Station,
    /// Kurulum erişim noktası açık (kayıtlı ağ yok ya da bağlanamadı)
    SetupAp,
}

/// Çalan yayınla ilgili, kilit altında tutulan bilgiler.
#[derive(Clone, Debug)]
pub struct NowPlaying {
    pub index: Option<usize>,
    pub station: String,
    /// Çalan istasyonun adresi (ses dengeleme belleği bu adrese bağlıdır)
    pub url: String,
    pub title: String,
    pub icy_name: String,
    pub codec: Codec,
    pub bitrate_kbps: u32,
    pub sample_rate: u32,
    pub channels: u8,
    pub state: PlayState,
    pub error: String,
}

impl Default for NowPlaying {
    fn default() -> Self {
        Self {
            index: None,
            station: String::new(),
            url: String::new(),
            title: String::new(),
            icy_name: String::new(),
            codec: Codec::Unknown,
            bitrate_kbps: 0,
            sample_rate: 0,
            channels: 0,
            state: PlayState::Stopped,
            error: String::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct NetInfo {
    pub mode: NetMode,
    pub ip: String,
    pub ssid: String,
}

/// Tüm görevlerin ortak gördüğü durum.
pub struct Shared {
    pub now: Mutex<NowPlaying>,
    pub stations: Mutex<Vec<Station>>,
    pub net: Mutex<NetInfo>,
    /// 0..=100
    pub volume: AtomicU8,
    /// VU: RMS seviyeleri 0..=1000 (sol, sağ)
    pub vu_l: AtomicU16,
    pub vu_r: AtomicU16,
    /// Mini spektrum bant seviyeleri 0..=255
    pub spectrum: Mutex<[u8; crate::radio::spectrum::BANDS]>,
    /// Ekranın henüz çizmediği şelale satırları (en eskisi önde)
    pub waterfall: Mutex<std::collections::VecDeque<[u8; crate::radio::spectrum::FINE]>>,
    /// Ana ekran görünümü (Hi-Fi ya da analog VU)
    pub view: AtomicU8,
    /// OTA güncelleme ilerlemesi: 0 = yok, 1..=101 = %0..%100
    pub ota: AtomicU8,
    /// Bir logo değiştiğinde artar; ekran logoyu yeniden okur
    pub logo_gen: AtomicU32,
    /// Bekleme (saat) ekranı gösteriliyor mu (kodlayıcı davranışı buna göre)
    pub standby: AtomicBool,
    pub rssi: AtomicI32,
    /// Tampon doluluğu 0..=100
    pub buffer_pct: AtomicU8,
    /// Yayın oturumu; istasyon değişince artar, eski görevler kendini kapatır.
    pub session: AtomicU32,
    /// Son ses değişikliği (ekranda ses çubuğunu kısa süre göstermek için)
    pub last_volume_change: Mutex<Option<Instant>>,
    /// İstasyon listesi açıksa imleç ve son etkileşim zamanı
    pub list_cursor: Mutex<Option<(usize, Instant)>>,
    /// Hava durumu konumu ve son okuma; konum değişince weather_gen artar
    pub weather_loc: Mutex<Option<crate::radio::weather::Location>>,
    pub weather: Mutex<Option<crate::radio::weather::Weather>>,
    pub weather_gen: AtomicU32,
    /// Uyku zamanlayıcısı: bitiş anı (esp_timer µs, 0 = kapalı) ve seçilen süre (dk)
    /// (Xtensa'da 64 bit atomik yok, kilitle tutulur)
    pub sleep_deadline_us: Mutex<u64>,
    pub sleep_minutes: AtomicU8,
    /// Uyku süresi değiştirilince ekranda kısa süre gösterilir
    pub last_sleep_change: Mutex<Option<Instant>>,
    /// Otomatik ses dengeleme açık mı; şu an uygulanan kazanç (0,1 dB)
    pub leveling: AtomicBool,
    pub level_gain_db10: AtomicI32,
    /// Ekran parlaklığı 1..=10
    pub brightness: AtomicU8,
    /// Ton kontrolü (dB, -10..=10)
    pub bass_db: AtomicI32,
    pub treble_db: AtomicI32,
    /// Saat ekranında hava durumu gösterilsin mi
    pub weather_show: AtomicBool,
    /// Çalan yayının başladığı an (durum ekranındaki "Up" süresi için)
    pub playing_since: Mutex<Option<Instant>>,
    /// Çalan şarkının albüm kapağı (varsa) ve özelliğin açık olup olmadığı
    pub art: Mutex<Option<crate::radio::art::Art>>,
    pub art_enabled: AtomicBool,
    /// Gece modu başlangıç ve bitiş saati (0..=23); başlangıç NIGHT_OFF ise kapalı
    pub night_start: AtomicU8,
    pub night_end: AtomicU8,
}

pub const NIGHT_OFF: u8 = 255;

pub const TONE_MAX_DB: i32 = 10;
pub const BRIGHTNESS_MAX: u8 = 10;

/// Açılıştan beri geçen süre (µs), uyku zamanlayıcısı için
pub fn now_us() -> u64 {
    unsafe { esp_idf_svc::sys::esp_timer_get_time() as u64 }
}

/// Kodlayıcıyla sırayla seçilen uyku süreleri (dk); 0 = kapalı
pub const SLEEP_STEPS: [u8; 5] = [0, 15, 30, 60, 90];

impl Shared {
    pub fn new(stations: Vec<Station>, volume: u8, view: View) -> Arc<Self> {
        Arc::new(Self {
            now: Mutex::new(NowPlaying::default()),
            stations: Mutex::new(stations),
            net: Mutex::new(NetInfo {
                mode: NetMode::Connecting,
                ip: String::new(),
                ssid: String::new(),
            }),
            volume: AtomicU8::new(volume.min(100)),
            vu_l: AtomicU16::new(0),
            vu_r: AtomicU16::new(0),
            spectrum: Mutex::new([0; crate::radio::spectrum::BANDS]),
            waterfall: Mutex::new(std::collections::VecDeque::new()),
            view: AtomicU8::new(view as u8),
            ota: AtomicU8::new(0),
            logo_gen: AtomicU32::new(0),
            standby: AtomicBool::new(false),
            rssi: AtomicI32::new(0),
            buffer_pct: AtomicU8::new(0),
            session: AtomicU32::new(0),
            last_volume_change: Mutex::new(None),
            list_cursor: Mutex::new(None),
            weather_loc: Mutex::new(None),
            weather: Mutex::new(None),
            weather_gen: AtomicU32::new(0),
            sleep_deadline_us: Mutex::new(0),
            sleep_minutes: AtomicU8::new(0),
            last_sleep_change: Mutex::new(None),
            leveling: AtomicBool::new(true),
            level_gain_db10: AtomicI32::new(0),
            brightness: AtomicU8::new(7),
            bass_db: AtomicI32::new(0),
            treble_db: AtomicI32::new(0),
            weather_show: AtomicBool::new(true),
            playing_since: Mutex::new(None),
            art: Mutex::new(None),
            art_enabled: AtomicBool::new(true),
            night_start: AtomicU8::new(NIGHT_OFF),
            night_end: AtomicU8::new(7),
        })
    }

    /// Şu an gece modu saatlerinde miyiz (saat eşitlenmemişse hayır)
    pub fn is_night(&self, hour: Option<i32>) -> bool {
        let start = self.night_start.load(Ordering::Relaxed);
        let end = self.night_end.load(Ordering::Relaxed) as i32;
        let Some(h) = hour else { return false };
        if start == NIGHT_OFF || start as i32 == end {
            return false;
        }
        let start = start as i32;
        if start < end {
            (start..end).contains(&h)
        } else {
            // Gece yarısını aşan aralık (ör. 23–07)
            h >= start || h < end
        }
    }

    /// Uyku zamanlayıcısında kalan süre (saniye); kapalıysa None
    pub fn sleep_remaining_s(&self) -> Option<u32> {
        let d = *self.sleep_deadline_us.lock().unwrap();
        if d == 0 {
            return None;
        }
        Some((d.saturating_sub(now_us()) / 1_000_000) as u32)
    }

    /// Uyku zamanlayıcısını ayarla (0 = kapat)
    pub fn set_sleep(&self, minutes: u8) {
        let deadline = if minutes == 0 { 0 } else { now_us() + minutes as u64 * 60_000_000 };
        *self.sleep_deadline_us.lock().unwrap() = deadline;
        self.sleep_minutes.store(minutes, Ordering::Relaxed);
        *self.last_sleep_change.lock().unwrap() = Some(Instant::now());
    }

    pub fn volume(&self) -> u8 {
        self.volume.load(Ordering::Relaxed)
    }

    pub fn clear_vu(&self) {
        self.vu_l.store(0, Ordering::Relaxed);
        self.vu_r.store(0, Ordering::Relaxed);
        *self.spectrum.lock().unwrap() = [0; crate::radio::spectrum::BANDS];
    }

    pub fn view(&self) -> View {
        View::from_u8(self.view.load(Ordering::Relaxed))
    }

    pub fn set_state(&self, session: u32, state: PlayState) {
        if self.session.load(Ordering::SeqCst) == session {
            let mut now = self.now.lock().unwrap();
            // İlk kez çalmaya geçince sayaç başlar (oynatıcı her yeni istasyonda sıfırlar;
            // tampon yeniden dolunca sıfırlanmaz)
            if state == PlayState::Playing {
                self.playing_since.lock().unwrap().get_or_insert_with(Instant::now);
            }
            now.state = state;
        }
    }
}

/// Ana ekran görünümü
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// Hi-Fi klasik + mini spektrum
    HiFi = 0,
    /// Tam ekran çift analog VU
    Analog = 1,
    /// Kaset çalar (dönen makaralar)
    Cassette = 2,
}

impl View {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => View::Analog,
            2 => View::Cassette,
            _ => View::HiFi,
        }
    }

    /// Çift tıklamadaki sıra: Hi-Fi → analog VU → kaset → Hi-Fi
    pub fn next(self) -> Self {
        match self {
            View::HiFi => View::Analog,
            View::Analog => View::Cassette,
            View::Cassette => View::HiFi,
        }
    }
}

/// Web arayüzünden ve döner kodlayıcıdan oynatıcıya gelen komutlar.
#[derive(Debug, Clone)]
pub enum Command {
    Play(usize),
    Stop,
    Toggle,
    Next,
    Prev,
    SetVolume(u8),
    VolumeDelta(i8),
    /// Sıradaki görünüm (Hi-Fi → analog VU → kaset)
    ToggleView,
    /// Uyku zamanlayıcısı (dk, 0 = kapalı)
    SetSleep(u8),
    /// Kodlayıcı: sıradaki uyku süresi (kapalı → 15 → 30 → 60 → 90 → kapalı)
    SleepCycle,
    /// Otomatik ses dengeleme aç/kapat
    SetLeveling(bool),
    /// Ekran parlaklığı 1..=10
    SetBrightness(u8),
    /// Görünümü doğrudan seç
    SetView(View),
    /// Ton kontrolü (bas, tiz dB)
    SetTone(i32, i32),
    /// Saat ekranında hava durumu
    SetWeatherShow(bool),
    /// Albüm kapağı aç/kapat
    SetArt(bool),
    /// Gece modu (başlangıç, bitiş saati); başlangıç NIGHT_OFF = kapalı
    SetNight(u8, u8),
}
