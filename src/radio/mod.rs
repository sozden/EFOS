#![allow(dead_code)] // birkaç küçük ayar alanı ve komut ileride kullanılabilir
//! Radyo hizmeti: Radio Touch'ın akış, çözücü ve USB ses kartı kısmı.
//!
//! Açılışta başlar ve arka planda yaşar; Radio uygulaması kapansa da radyo
//! çalmaya devam eder. Sade sürüm: yalnız ana arayüz; tuner/deck temaları,
//! kapak resmi, istasyon logoları ve hava durumu çıkarıldı. Ekran `ui` içinde ve bir kez
//! oluşturulur (katmanları büyük; her açılışta yeniden ayırmak PSRAM sızdırır).
//!
//! Ayarlar Radio Touch'ın kendi NVS ad alanında ("radiotouch") kalır; böylece
//! kartta kayıtlı istasyonlar olduğu gibi gelir.

pub mod audio;
pub mod decoder;
pub mod dotfont;
pub mod fonts;
pub mod gfx;
pub mod hls;
pub mod leveler;
pub mod pipe;
pub mod player;
pub mod spectrum;
pub mod state;
pub mod storage;
pub mod stream;
pub mod text;
pub mod tone;
pub mod ui;
pub mod ui_c;
pub mod usb;
pub mod web;

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::Result;
use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use log::{info, warn};

use crate::lcd::Framebuffer;
use audio::SharedSpeaker;
use state::{Command, PlayState};

/// Ses kartının kendi ses düzeyi; asıl ses düğmesi yazılımda
const CARD_VOLUME: u8 = 80;

pub struct Radio {
    pub shared: Arc<state::Shared>,
    pub storage: Arc<storage::Storage>,
    tx: Mutex<Sender<Command>>,
    /// Ses kartının adı ya da durumu (durum şeridi için)
    pub card: Mutex<Option<String>>,
    ui: Mutex<Option<ui::Ui>>,
    autoplayed: AtomicBool,
    /// Ses kartı (CW Trainer da kullanır)
    pub speaker: SharedSpeaker,
}

static RADIO: OnceLock<Radio> = OnceLock::new();

pub fn get() -> Option<&'static Radio> {
    RADIO.get()
}

/// Radyo görevlerini başlatır (Wi-Fi'den önce çağrılabilir; akış Play ile başlar)
pub fn start(nvs: EspDefaultNvsPartition) -> Result<()> {
    let storage = Arc::new(storage::Storage::new(nvs)?);
    let shared = state::Shared::new(
        storage.load_stations(),
        storage.volume(),
        state::View::from_u8(storage.view()),
    );
    {
        use storage::{K_BASS, K_TREBLE};
        shared.leveling.store(storage.leveling(), Relaxed);
        let tone = |k| storage.u8_setting(k).map(|v| v as i32 - 64).unwrap_or(0);
        shared.bass_db.store(tone(K_BASS), Relaxed);
        shared.treble_db.store(tone(K_TREBLE), Relaxed);
    }
    info!("Radyo: {} istasyon", shared.stations.lock().unwrap().len());

    let pipe = Arc::new(pipe::Pipe::new());
    let speaker: SharedSpeaker = Arc::new(Mutex::new(None));
    let usb_rx = usb::start()?;


    // Ses görevi: çekirdek 1, yüksek öncelik
    {
        let (sh, pp, st, sp) = (shared.clone(), pipe.clone(), storage.clone(), speaker.clone());
        crate::task::spawn(c"audio", 10 * 1024, 18, Core::Core1, move || audio::run(sh, pp, st, sp))?;
    }
    let (tx, rx) = mpsc::channel::<Command>();
    {
        let (sh, pp, st) = (shared.clone(), pipe.clone(), storage.clone());
        crate::task::spawn_psram(c"player", 8 * 1024, 5, Core::Core0, move || player::run(sh, pp, st, rx))?;
    }
    // EFOS: kapak resmi, istasyon logoları ve hava durumu yok (bellek; sade arayüz)

    let r = Radio {
        shared,
        storage,
        tx: Mutex::new(tx),
        card: Mutex::new(None),
        ui: Mutex::new(None),
        autoplayed: AtomicBool::new(false),
        speaker: speaker.clone(),
    };
    if RADIO.set(r).is_err() {
        warn!("Radyo hizmeti iki kez başlatıldı");
    }

    // USB olayları: ses kartı takılınca aç, çıkınca kapat
    crate::task::spawn_psram(c"usb_ev", 6 * 1024, 4, Core::Core0, move || {
        while let Ok(ev) = usb_rx.recv() {
            handle_usb(ev, &speaker);
        }
    })?;
    Ok(())
}

fn handle_usb(ev: usb::Ev, speaker: &SharedSpeaker) {
    let set_card = |s: Option<String>| {
        if let Some(r) = get() {
            *r.card.lock().unwrap() = s;
        }
    };
    match ev {
        usb::Ev::SpeakerFound { addr, iface } => {
            if speaker.lock().unwrap().is_some() {
                return;
            }
            info!("Hoparlör arayüzü: adres {addr}, arayüz {iface}");
            match usb::Speaker::open(addr, iface) {
                Ok(mut s) => {
                    s.card_volume = CARD_VOLUME;
                    set_card(Some(s.name.clone()));
                    *speaker.lock().unwrap() = Some(s);
                }
                Err(e) if e.to_string() == "QMX" => info!("Adres {addr}: QMX'in ses arayüzü, ses kartı olarak kullanılmıyor"),
                Err(e) => {
                    warn!("Ses kartı açılamadı: {e}");
                    set_card(Some("Sound card error".into()));
                }
            }
        }
        usb::Ev::Gone(h) => {
            let mut g = speaker.lock().unwrap();
            if g.as_ref().map(|s| s.handle()) == Some(h) {
                if let Some(s) = g.take() {
                    s.close();
                }
                set_card(None);
            }
        }
    }
}

impl Radio {
    pub fn send(&self, cmd: Command) {
        let _ = self.tx.lock().unwrap().send(cmd);
    }

    pub fn sender(&self) -> Sender<Command> {
        self.tx.lock().unwrap().clone()
    }

    /// Çalıyor mu (durum şeridindeki işaret için)
    pub fn playing(&self) -> bool {
        matches!(self.shared.now.lock().unwrap().state, PlayState::Playing | PlayState::Buffering | PlayState::Connecting)
    }

    /// Uygulama ilk kez açıldığında son istasyonu çalar
    pub fn autoplay(&self) {
        if self.autoplayed.swap(true, Relaxed) {
            return;
        }
        if self.shared.net.lock().unwrap().mode != state::NetMode::Station {
            return;
        }
        if self.shared.now.lock().unwrap().state == PlayState::Stopped {
            if let Some(last) = self.storage.last_station() {
                self.send(Command::Play(last));
            }
        }
    }

    /// Radio uygulaması açılınca: ekranı baştan çizdirir
    /// false: ekran katmanı için bellek yok
    pub fn ui_enter(&self, fb: &mut Framebuffer) -> bool {
        let mut g = self.ui.lock().unwrap();
        if g.is_none() {
            *g = ui::Ui::new(self.shared.clone());
        }
        let Some(ui) = g.as_mut() else { return false };
        ui.reset();
        ui.frame(fb);
        true
    }

    /// Radyo ekranından çıkış: katman havuza döner (diğer uygulamalar kullanır)
    pub fn ui_leave(&self) {
        *self.ui.lock().unwrap() = None;
    }

    pub fn ui_frame(&self, fb: &mut Framebuffer) {
        if let Some(ui) = self.ui.lock().unwrap().as_mut() {
            ui.frame(fb);
        }
    }

    /// İstasyon listesi açık mı (EFOS ev tuşu yalnız ana görünümde)
    pub fn ui_list_open(&self) -> bool {
        self.ui.lock().unwrap().as_ref().is_some_and(|u| u.list_open())
    }

    /// Dokunma: Some(nokta) basılı / sürükleniyor, None bırakıldı
    pub fn ui_touch(&self, pt: Option<(u16, u16)>) {
        let cmd = self.ui.lock().unwrap().as_mut().and_then(|ui| ui.touch(pt));
        if let Some(cmd) = cmd {
            self.send(cmd);
        }
    }
}

/// EFOS'un ağ bilgisini radyonun durumuna aktarır (Wi-Fi'yi EFOS yönetir)
pub fn sync_net(sys: &crate::state::Shared) {
    let Some(r) = get() else { return };
    let n = sys.net.lock().unwrap().clone();
    let mode = match n.mode {
        crate::state::NetMode::Station => state::NetMode::Station,
        crate::state::NetMode::SetupAp => state::NetMode::SetupAp,
        crate::state::NetMode::Off => state::NetMode::Connecting,
    };
    {
        let mut rn = r.shared.net.lock().unwrap();
        rn.mode = mode;
        rn.ip = n.ip;
        rn.ssid = n.ssid;
    }
    r.shared.rssi.store(sys.rssi.load(Relaxed), Relaxed);
}

/// İstasyon adresinin 32 bit FNV-1a özeti (rozet rengi, istasyon başına ses düzeyi)
pub fn station_key(url: &str) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for b in url.trim().bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}
