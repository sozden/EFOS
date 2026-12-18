//! Radyo arayüzü: deck ekranı (ui_c) ve istasyon listesi penceresi.
//!
//! - Durağan kısım yalnız içerik değişince ekran dışı katmanda yeniden çizilir
//!   ve bütün ekran bir kez kopyalanır.
//! - Canlı bölgeler (VU, şerit) her karede yalnız kendi alanlarıyla kopyalanır.
//! - İstasyon listesi: açıkken tam ekran pencere.
//!
//! Hiçbir piksel ekranda iki kez yazılmaz (silip yeniden çizme yok), titreme olmaz.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::Instant;

use crate::radio::fonts::*;
use crate::radio::gfx::{self, blend, rgb};
use crate::lcd::{Framebuffer, H, W};
use crate::radio::state::{Command, NetMode, PlayState, Shared};
use crate::radio::ui_c::Deck;

/// Liste penceresi vurgusu: deck ekranının kehribarı
const AMBER: u16 = rgb(0xffb02e);

// ------------------------------------------------------------------ yerleşim

/// Alt tuşlar
const BT_Y: i32 = 412;
const BT_H: i32 = 54;
// Renkler
const BG: u16 = rgb(0x0b0e14);
const PANEL: u16 = rgb(0x151a23);
const PANEL2: u16 = rgb(0x222a36);
const TEXT: u16 = rgb(0xf1f3f6);
const TEXT2: u16 = rgb(0xc9d1dc);
const MUTED: u16 = rgb(0x8a93a3);

// ------------------------------------------------------------------ durum

#[derive(Clone, PartialEq, Default)]
struct StaticKey {
    station: String,
    icy: String,
    title: String,
    state: Option<u8>,
    index: Option<usize>,
    count: usize,
    volume: u8,
    minute: i32,
    rssi_bars: u8,
    fmt: String,
    setup: bool,
    list_page: Option<usize>,
    error: String,
    /// EFOS'ta hep 0 (ana arayüz; tuner ve deck temaları çıkarıldı)
    theme: u8,
}

pub struct Ui {
    shared: Arc<Shared>,
    /// Tam ekran çizim katmanı: uygulama şeritleriyle ortak havuzdan
    back: crate::apps::Strip,
    key: StaticKey,
    accent: u16,
    // Dokunma
    down: Option<(u16, u16, Instant)>,
    last_pt: (u16, u16),
    dragging_volume: bool,
    /// Ana ekran (B tasarımı: deck + şarkı yazısı)
    deck: Deck,
    list_page: Option<usize>,
}

const LIST_ROWS: usize = 6;
const LIST_COLS: usize = 2;
const PER_PAGE: usize = LIST_ROWS * LIST_COLS;

impl Ui {
    /// Katman için bellek yoksa None
    pub fn new(shared: Arc<Shared>) -> Option<Self> {
        let back = crate::apps::Strip::try_new(0, H)?;
        Some(Self {
            shared,
            back,
            key: StaticKey { minute: -1, ..Default::default() },
            accent: AMBER,
            down: None,
            last_pt: (0, 0),
            dragging_volume: false,
            list_page: None,
            deck: Deck::new(),
        })
    }

    /// EFOS: uygulama yeniden açılınca her şeyi baştan çizdir, dokunma durumunu sil
    pub fn reset(&mut self) {
        self.key = StaticKey { minute: -1, ..Default::default() };
        self.down = None;
        self.dragging_volume = false;
    }

    // -------------------------------------------------------------- çizim

    /// Bir kare: gerekirse durağan kısmı yeniden çizer, canlı bölgeleri günceller
    /// ve değişen bölgeleri ekrana kopyalar.
    pub fn frame(&mut self, fb: &mut Framebuffer) {
        let key = self.static_key();
        if self.list_page.is_some() {
            if key != self.key {
                self.key = key;
                self.draw_list();
                fb.buf.copy_from_slice(self.back.layer.buf);
            }
            // Şelale satırları birikmesin
            self.shared.waterfall.lock().unwrap().clear();
            return;
        }
        let full = key != self.key;
        if full {
            self.key = key;
            self.deck.draw_static(&mut self.back.layer, &self.shared, local_hm());
        }
        let mut rects = Vec::new();
        self.deck.draw_dynamic(&mut self.back.layer, &self.shared, &mut rects);
        // Ses tarafı şelale satırları üretiyor; ekranda yok, birikmesin
        self.shared.waterfall.lock().unwrap().clear();
        if full {
            fb.buf.copy_from_slice(self.back.layer.buf);
        } else {
            for (x, y, w, h) in rects {
                gfx::copy_rect(fb, &self.back.layer, x, y, w, h);
            }
        }
    }

    fn static_key(&self) -> StaticKey {
        let sh = &self.shared;
        let now = sh.now.lock().unwrap().clone();
        let net = sh.net.lock().unwrap().clone();
        let rssi = sh.rssi.load(Relaxed);
        let rssi_bars = match rssi {
            0 => 0,
            r if r >= -55 => 4,
            r if r >= -65 => 3,
            r if r >= -75 => 2,
            _ => 1,
        };
        let fmt = if now.state == PlayState::Playing {
            let k = if now.sample_rate > 0 { format!(" · {}k", now.sample_rate / 1000) } else { String::new() };
            format!("{} {}{}", now.codec.label(), if now.bitrate_kbps > 0 { format!("{}", now.bitrate_kbps) } else { String::new() }, k)
        } else {
            String::new()
        };
        StaticKey {
            station: now.station.clone(),
            icy: now.icy_name.clone(),
            title: now.title.clone(),
            state: Some(now.state as u8),
            index: now.index,
            count: sh.stations.lock().unwrap().len(),
            volume: sh.volume(),
            minute: local_hm().map_or(-1, |(h, m)| h * 60 + m),
            rssi_bars,
            fmt,
            setup: net.mode == NetMode::SetupAp,
            list_page: self.list_page,
            error: now.error.clone(),
            // EFOS: yalnız ana arayüz
            theme: 0,
        }
    }

    fn draw_list(&mut self) {
        let page = self.list_page.unwrap_or(0);
        let stations = self.shared.stations.lock().unwrap().clone();
        let cur = self.key.index;
        let accent = self.accent;
        let b = &mut self.back.layer;
        gfx::fill(b, 0, 0, W as i32, H as i32, BG);
        gfx::text(b, &F_B24, 24, 40, "Stations", TEXT);
        let pages = stations.len().div_ceil(PER_PAGE).max(1);
        gfx::text_r(b, &F_R14, 776, 38, &format!("page {} / {}", page + 1, pages), MUTED);
        for slot in 0..PER_PAGE {
            let i = page * PER_PAGE + slot;
            let Some(st) = stations.get(i) else { break };
            let (col, row) = ((slot / LIST_ROWS) as i32, (slot % LIST_ROWS) as i32);
            let (x, y) = (20 + col * 384, 60 + row * 58);
            let sel = cur == Some(i);
            gfx::rrect(b, x, y, 376, 50, 10, if sel { blend(PANEL, accent, 60) } else { PANEL });
            gfx::text(b, &F_B16, x + 16, y + 21, &format!("{}", i + 1), if sel { accent } else { MUTED });
            gfx::text(b, &F_R18, x + 50, y + 32, &gfx::fit(&F_R18, &st.name, 310), if sel { TEXT } else { TEXT2 });
        }
        let cy = BT_Y + BT_H / 2;
        gfx::rrect(b, 20, BT_Y, 150, BT_H, BT_H / 2, PANEL2);
        gfx::tri(b, [(70, cy), (86, cy - 10), (86, cy + 10)], TEXT);
        gfx::rrect(b, 186, BT_Y, 150, BT_H, BT_H / 2, PANEL2);
        gfx::tri(b, [(286, cy), (270, cy - 10), (270, cy + 10)], TEXT);
        gfx::rrect(b, 630, BT_Y, 150, BT_H, BT_H / 2, accent);
        gfx::text_c(b, &F_B16, 705, cy + 6, "Close", rgb(0x0b0e14));
    }

    // -------------------------------------------------------------- dokunma

    /// Dokunmatik okuması: `Some(nokta)` parmak ekranda, `None` kalktı.
    /// Oynatıcıya gidecek komutu döndürür.
    pub fn list_open(&self) -> bool {
        self.list_page.is_some()
    }

    pub fn touch(&mut self, pt: Option<(u16, u16)>) -> Option<Command> {
        match (pt, self.down) {
            (Some(p), None) => {
                self.down = Some((p.0, p.1, Instant::now()));
                self.last_pt = p;
                self.dragging_volume = self.list_page.is_none() && Deck::on_volume(p.0 as i32, p.1 as i32);
                self.volume_at(p.0)
            }
            (Some(p), Some(_)) => {
                self.last_pt = p;
                if self.dragging_volume {
                    self.volume_at(p.0)
                } else {
                    None
                }
            }
            (None, Some((x0, y0, _))) => {
                self.down = None;
                let (x1, _) = self.last_pt;
                if std::mem::take(&mut self.dragging_volume) {
                    return None;
                }
                let dx = x1 as i32 - x0 as i32;
                if self.list_page.is_some() {
                    return self.tap(x0 as i32, y0 as i32);
                }
                // Yatay kaydırma: istasyon değiştir
                if (y0 as i32) < crate::radio::ui_c::VOL_Y - 30 && dx.abs() > 120 {
                    return Some(if dx < 0 { Command::Next } else { Command::Prev });
                }
                match Deck::tap(x0 as i32, y0 as i32) {
                    Some(Some(cmd)) => Some(cmd),
                    Some(None) => {
                        // ☰: istasyon listesi
                        let cur = self.shared.now.lock().unwrap().index.unwrap_or(0);
                        self.list_page = Some(cur / PER_PAGE);
                        None
                    }
                    None => None,
                }
            }
            (None, None) => None,
        }
    }

    fn volume_at(&self, x: u16) -> Option<Command> {
        if !self.dragging_volume {
            return None;
        }
        let v = Deck::volume_at(x as i32);
        (v != self.shared.volume()).then_some(Command::SetVolume(v))
    }

    fn tap(&mut self, x: i32, y: i32) -> Option<Command> {
        let in_bt = |(bx, bw): (i32, i32)| y >= BT_Y - 6 && y < BT_Y + BT_H + 6 && x >= bx && x < bx + bw;
        if let Some(page) = self.list_page {
            let n = self.shared.stations.lock().unwrap().len();
            let pages = n.div_ceil(PER_PAGE).max(1);
            if in_bt((630, 150)) {
                self.list_page = None;
            } else if in_bt((20, 150)) {
                self.list_page = Some((page + pages - 1) % pages);
            } else if in_bt((186, 150)) {
                self.list_page = Some((page + 1) % pages);
            } else if (60..60 + LIST_ROWS as i32 * 58).contains(&y) {
                let col = if x < 400 { 0 } else { 1 };
                let row = ((y - 60) / 58) as usize;
                let i = page * PER_PAGE + col * LIST_ROWS + row;
                if i < n {
                    self.list_page = None;
                    return Some(Command::Play(i));
                }
            }
        }
        None
    }
}

/// Yerel saat (saat, dakika); saat henüz eşitlenmediyse None
pub fn local_hm() -> Option<(i32, i32)> {
    use esp_idf_svc::sys::{localtime_r, time, time_t, tm};
    unsafe {
        let mut t: time_t = 0;
        time(&mut t);
        if t < 1_600_000_000 {
            return None;
        }
        let mut out: tm = core::mem::zeroed();
        localtime_r(&t, &mut out);
        Some((out.tm_hour, out.tm_min))
    }
}
