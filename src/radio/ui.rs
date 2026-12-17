//! "B · kapak + müzik şelalesi" arayüzü.
//!
//! Ekran üç katmandan oluşur:
//! - Durağan kısım (üst şerit, kapak, yazılar, tuşlar): yalnız içerik değişince
//!   ekran dışı katmanda yeniden çizilir ve bütün ekran bir kez kopyalanır.
//! - Spektrum, VU ve şelale: her karede yalnız kendi bölgeleri çizilip kopyalanır.
//! - İstasyon listesi: açıkken tam ekran pencere.
//!
//! Hiçbir piksel ekranda iki kez yazılmaz (silip yeniden çizme yok), titreme olmaz.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::Instant;

use crate::radio::fonts::*;
use crate::radio::gfx::{self, blend, rgb, th};
use crate::lcd::{Framebuffer, H, W};
use crate::radio::spectrum::{BANDS, FINE};
use crate::radio::state::{Command, NetMode, PlayState, Shared, View};
use crate::radio::ui_a::Tuner;
use crate::radio::ui_c::Deck;

// ------------------------------------------------------------------ yerleşim

const TOP_H: i32 = 40;
const ART_X: i32 = 20;
const ART_Y: i32 = 50;
const ART: i32 = crate::radio::art::ART as i32;
const INFO_X: i32 = 266;
const INFO_W: i32 = 514;

/// Spektrum çubukları
const SP_X: i32 = 266;
const SP_Y: i32 = 182;
const SP_W: i32 = 320;
const SP_H: i32 = 92;
const SP_BARS: usize = 32;
/// VU kutusu
const VU_X: i32 = 600;
const VU_Y: i32 = 182;
const VU_W: i32 = 180;
const VU_H: i32 = 92;
/// Şelale
const WF_X: i32 = 20;
const WF_Y: i32 = 288;
const WF_W: usize = 760;
const WF_H: usize = 108;
/// Alt tuşlar
const BT_Y: i32 = 412;
const BT_H: i32 = 54;
const LIST_BT: (i32, i32) = (20, 64);
const PREV_BT: (i32, i32) = (98, 96);
const PLAY_BT: (i32, i32) = (208, 112);
const NEXT_BT: (i32, i32) = (334, 96);
const VOL_X0: i32 = 470;
const VOL_X1: i32 = 712;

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
    title: String,
    state: Option<u8>,
    art: usize,
    index: Option<usize>,
    count: usize,
    volume: u8,
    minute: i32,
    rssi_bars: u8,
    fmt: String,
    setup: bool,
    list_page: Option<usize>,
    error: String,
    /// 0 = B (kapak), 1 = A (tuner), 2 = Hi-Fi deck (NVS "view" değeri)
    theme: u8,
}

pub struct Ui {
    shared: Arc<Shared>,
    back: Framebuffer,
    key: StaticKey,
    accent: u16,
    bars: [f32; SP_BARS],
    peaks: [f32; SP_BARS],
    vu: [f32; 2],
    /// Şelale halkası (WF_H satır × WF_W) ve en yeni satırın yeri
    wf: Vec<u16>,
    wf_top: usize,
    palette: [u16; 256],
    /// Çubuk renkleri (alttan üste)
    bar_rows: [u16; SP_H as usize],
    // Dokunma
    down: Option<(u16, u16, Instant)>,
    last_pt: (u16, u16),
    dragging_volume: bool,
    dragging_dial: bool,
    list_page: Option<usize>,
    tuner: Tuner,
    deck: Deck,
}

const LIST_ROWS: usize = 6;
const LIST_COLS: usize = 2;
const PER_PAGE: usize = LIST_ROWS * LIST_COLS;

impl Ui {
    pub fn new(shared: Arc<Shared>) -> Self {
        let mut palette = [0u16; 256];
        // Lacivert → camgöbeği → kehribar → beyaz
        let stops: [(f32, u32); 5] = [(0.0, 0x0b0e14), (0.35, 0x123a6e), (0.6, 0x1fb5c9), (0.82, 0xf2c14e), (1.0, 0xffffff)];
        for (i, p) in palette.iter_mut().enumerate() {
            let x = i as f32 / 255.0;
            let k = stops.windows(2).position(|w| x <= w[1].0).unwrap_or(3);
            let (a, b) = (stops[k], stops[k + 1]);
            let t = ((x - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
            let ch = |s: u32| ((s >> 16) & 255, (s >> 8) & 255, s & 255);
            let (ar, ag, ab) = ch(a.1);
            let (br, bg, bb) = ch(b.1);
            let m = |u: u32, v: u32| (u as f32 + (v as f32 - u as f32) * t) as u32;
            *p = rgb(m(ar, br) << 16 | m(ag, bg) << 8 | m(ab, bb));
        }
        let mut ui = Self {
            shared,
            back: Framebuffer::layer(H, BG),
            key: StaticKey { minute: -1, ..Default::default() },
            accent: th::CY,
            bars: [0.0; SP_BARS],
            peaks: [0.0; SP_BARS],
            vu: [0.0; 2],
            wf: vec![BG; WF_W * WF_H],
            wf_top: 0,
            palette,
            bar_rows: [0; SP_H as usize],
            down: None,
            last_pt: (0, 0),
            dragging_volume: false,
            dragging_dial: false,
            list_page: None,
            tuner: Tuner::new(),
            deck: Deck::new(),
        };
        ui.set_accent(th::CY);
        ui
    }

    /// EFOS: uygulama yeniden açılınca her şeyi baştan çizdir, dokunma durumunu sil
    pub fn reset(&mut self) {
        self.key = StaticKey { minute: -1, ..Default::default() };
        self.down = None;
        self.dragging_volume = false;
        self.dragging_dial = false;
    }

    fn set_accent(&mut self, a: u16) {
        self.accent = a;
        for (i, c) in self.bar_rows.iter_mut().enumerate() {
            // Alt koyu, üst parlak
            let t = i as u32 * 255 / (SP_H as u32 - 1);
            *c = blend(blend(BG, a, 110), a, t);
        }
    }

    // -------------------------------------------------------------- çizim

    /// Bir kare: gerekirse durağan kısmı yeniden çizer, canlı bölgeleri günceller
    /// ve değişen bölgeleri ekrana kopyalar.
    pub fn frame(&mut self, fb: &mut Framebuffer) {
        let (key, art) = self.static_key();
        if self.list_page.is_some() {
            if key != self.key {
                self.key = key;
                self.draw_list();
                fb.buf.copy_from_slice(self.back.buf);
            }
            // Şelale satırları birikmesin
            self.shared.waterfall.lock().unwrap().clear();
            return;
        }
        let full = key != self.key;
        if key.theme == 1 || key.theme == 2 {
            let deck = key.theme == 2;
            if full {
                self.key = key;
                if deck {
                    self.deck.draw_static(&mut self.back, &self.shared, local_hm());
                } else {
                    self.tuner.draw_static(&mut self.back, &self.shared, local_hm());
                }
            }
            let mut rects = Vec::new();
            if deck {
                self.deck.draw_dynamic(&mut self.back, &self.shared, &mut rects);
            } else {
                self.tuner.draw_dynamic(&mut self.back, &self.shared, &mut rects);
            }
            self.shared.waterfall.lock().unwrap().clear();
            if full {
                fb.buf.copy_from_slice(self.back.buf);
            } else {
                for (x, y, w, h) in rects {
                    gfx::copy_rect(fb, &self.back, x, y, w, h);
                }
            }
            return;
        }
        if full {
            let accent = art.as_ref().map_or(th::CY, |a| a.accent);
            if accent != self.accent {
                self.set_accent(accent);
            }
            self.key = key;
            self.draw_static(art.as_ref());
        }
        self.draw_spectrum();
        self.draw_vu();
        self.draw_waterfall();
        if full {
            fb.buf.copy_from_slice(self.back.buf);
        } else {
            gfx::copy_rect(fb, &self.back, SP_X, SP_Y, SP_W, SP_H);
            gfx::copy_rect(fb, &self.back, VU_X, VU_Y, VU_W, VU_H);
            gfx::copy_rect(fb, &self.back, WF_X, WF_Y, WF_W as i32, WF_H as i32);
        }
    }

    fn static_key(&self) -> (StaticKey, Option<crate::radio::art::Art>) {
        let sh = &self.shared;
        let now = sh.now.lock().unwrap().clone();
        let net = sh.net.lock().unwrap().clone();
        let art = sh.art.lock().unwrap().clone().filter(|a| a.title == now.title);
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
        let key = StaticKey {
            station: now.station.clone(),
            title: now.title.clone(),
            state: Some(now.state as u8),
            art: art.as_ref().map_or(0, |a| Arc::as_ptr(&a.pixels) as usize),
            index: now.index,
            count: sh.stations.lock().unwrap().len(),
            volume: sh.volume(),
            minute: local_hm().map_or(-1, |(h, m)| h * 60 + m),
            rssi_bars,
            fmt,
            setup: net.mode == NetMode::SetupAp,
            list_page: self.list_page,
            error: now.error.clone(),
            theme: sh.view() as u8,
        };
        (key, art)
    }

    fn draw_static(&mut self, art: Option<&crate::radio::art::Art>) {
        let k = self.key.clone();
        let accent = self.accent;
        let b = &mut self.back;
        gfx::fill(b, 0, 0, W as i32, H as i32, BG);

        // --- Üst şerit ---
        let clock = local_hm().map_or("--:--".to_string(), |(h, m)| format!("{h:02}:{m:02}"));
        gfx::text(b, &F_B16, 20, 28, &clock, TEXT2);
        if let Some(i) = k.index {
            gfx::text_c(b, &F_R14, 400, 27, &format!("{} / {}", i + 1, k.count), MUTED);
        }
        // Wi-Fi çubukları
        for i in 0..4u8 {
            let h = 5 + i as i32 * 4;
            let c = if i < k.rssi_bars { TEXT2 } else { PANEL2 };
            gfx::fill(b, 752 + i as i32 * 7, 30 - h, 5, h, c);
        }
        if !k.fmt.is_empty() {
            let w = gfx::text_w(&F_B12, &k.fmt) + 16;
            gfx::rrect(b, 740 - w, 12, w, 22, 6, PANEL2);
            gfx::text(b, &F_B12, 748 - w, 28, &k.fmt, TEXT2);
        }

        // --- Kapak ya da yer tutucu ---
        match art {
            Some(a) => gfx::blit(b, ART_X, ART_Y, ART as usize, ART as usize, &a.pixels),
            None => {
                gfx::rrect(b, ART_X, ART_Y, ART, ART, 14, PANEL);
                let initials: String = k
                    .station
                    .split_whitespace()
                    .filter_map(|w| w.chars().next())
                    .take(2)
                    .collect::<String>()
                    .to_uppercase();
                gfx::rrect(b, ART_X + 52, ART_Y + 52, 120, 120, 60, PANEL2);
                gfx::text_c(b, &F_B30, ART_X + ART / 2, ART_Y + ART / 2 + 11, if initials.is_empty() { "R" } else { &initials }, accent);
            }
        }

        // --- Yazılar ---
        let name = if k.station.is_empty() { "EFOS Radio" } else { &k.station };
        gfx::text(b, &F_B30, INFO_X, 84, &gfx::fit(&F_B30, name, INFO_W), TEXT);
        let (artist, song) = match k.title.split_once(" - ") {
            Some((a, s)) => (a.trim().to_string(), s.trim().to_string()),
            None => (k.title.clone(), String::new()),
        };
        gfx::text(b, &F_R22, INFO_X, 120, &gfx::fit(&F_R22, &artist, INFO_W), TEXT2);
        gfx::text(b, &F_R18, INFO_X, 148, &gfx::fit(&F_R18, &song, INFO_W), MUTED);
        let state = match k.state {
            Some(s) if s == PlayState::Connecting as u8 => Some(("Connecting…", th::AM)),
            Some(s) if s == PlayState::Buffering as u8 => Some(("Buffering…", th::AM)),
            Some(s) if s == PlayState::Stopped as u8 => Some(("Stopped", MUTED)),
            Some(s) if s == PlayState::Error as u8 => Some(("Error", th::RD)),
            _ => None,
        };
        if let Some((s, c)) = state {
            let msg = if k.error.is_empty() { s.to_string() } else { format!("{s}: {}", k.error) };
            gfx::text(b, &F_R14, INFO_X, 172, &gfx::fit(&F_R14, &msg, INFO_W), c);
        }
        if k.setup {
            gfx::text(b, &F_R14, INFO_X, 172, "Wi-Fi setup: join \"RadioTouch-Setup\", open http://192.168.71.1", th::AM);
        }

        // --- Panellerin zeminleri ---
        gfx::rrect(b, VU_X, VU_Y, VU_W, VU_H, 10, PANEL);
        gfx::rrect(b, WF_X - 2, WF_Y - 2, WF_W as i32 + 4, WF_H as i32 + 4, 6, PANEL);

        // --- Alt tuşlar ---
        let pill = |b: &mut Framebuffer, (x, w): (i32, i32), c: u16| gfx::rrect(b, x, BT_Y, w, BT_H, BT_H / 2, c);
        pill(b, LIST_BT, PANEL2);
        let cy = BT_Y + BT_H / 2;
        for i in 0..3 {
            gfx::fill(b, LIST_BT.0 + 20, cy - 9 + i * 8, 24, 3, TEXT);
        }
        pill(b, PREV_BT, PANEL2);
        let cx = PREV_BT.0 + PREV_BT.1 / 2;
        gfx::tri(b, [(cx - 2, cy), (cx + 14, cy - 10), (cx + 14, cy + 10)], TEXT);
        gfx::tri(b, [(cx - 16, cy), (cx, cy - 10), (cx, cy + 10)], TEXT);
        pill(b, NEXT_BT, PANEL2);
        let cx = NEXT_BT.0 + NEXT_BT.1 / 2;
        gfx::tri(b, [(cx + 2, cy), (cx - 14, cy - 10), (cx - 14, cy + 10)], TEXT);
        gfx::tri(b, [(cx + 16, cy), (cx, cy - 10), (cx, cy + 10)], TEXT);
        pill(b, PLAY_BT, accent);
        let cx = PLAY_BT.0 + PLAY_BT.1 / 2;
        let on = matches!(k.state, Some(s) if s != PlayState::Stopped as u8 && s != PlayState::Error as u8);
        let dark = rgb(0x0b0e14);
        if on {
            gfx::fill(b, cx - 10, cy - 12, 7, 24, dark);
            gfx::fill(b, cx + 3, cy - 12, 7, 24, dark);
        } else {
            gfx::tri(b, [(cx - 8, cy - 13), (cx - 8, cy + 13), (cx + 13, cy)], dark);
        }
        // Ses kaydırıcısı
        let vy = cy - 4;
        gfx::rrect(b, VOL_X0, vy, VOL_X1 - VOL_X0, 8, 4, PANEL2);
        let vx = VOL_X0 + (VOL_X1 - VOL_X0) * k.volume as i32 / 100;
        gfx::rrect(b, VOL_X0, vy, (vx - VOL_X0).max(8), 8, 4, accent);
        gfx::rrect(b, vx - 12, cy - 12, 24, 24, 12, TEXT);
        gfx::text_c(b, &F_B16, 752, cy + 6, &format!("{}", k.volume), TEXT);
    }

    fn draw_spectrum(&mut self) {
        let bands = *self.shared.spectrum.lock().unwrap();
        let per = BANDS / SP_BARS;
        for i in 0..SP_BARS {
            let v = bands[i * per..(i + 1) * per].iter().copied().max().unwrap_or(0) as f32 / 255.0;
            // Hızlı yüksel, yavaş düş
            self.bars[i] = if v > self.bars[i] { v } else { self.bars[i] * 0.86 + v * 0.14 };
            if self.bars[i] > self.peaks[i] {
                self.peaks[i] = self.bars[i];
            } else {
                self.peaks[i] = (self.peaks[i] - 0.012).max(0.0);
            }
        }
        let b = &mut self.back;
        let bw = SP_W / SP_BARS as i32;
        for i in 0..SP_BARS {
            let x0 = SP_X + i as i32 * bw;
            let h = (self.bars[i] * SP_H as f32) as i32;
            let pk = SP_H - 1 - (self.peaks[i] * (SP_H - 1) as f32) as i32;
            for row in 0..SP_H {
                let y = SP_Y + row;
                let from_bottom = SP_H - 1 - row;
                let c = if row == pk && self.peaks[i] > 0.02 {
                    TEXT2
                } else if from_bottom < h {
                    self.bar_rows[from_bottom as usize]
                } else {
                    BG
                };
                let o = y as usize * W + x0 as usize;
                b.buf[o..o + (bw - 2) as usize].fill(c);
                b.buf[o + (bw - 2) as usize..o + bw as usize].fill(BG);
            }
        }
    }

    fn draw_vu(&mut self) {
        let raw = [self.shared.vu_l.load(Relaxed), self.shared.vu_r.load(Relaxed)];
        let b = &mut self.back;
        gfx::rrect(b, VU_X, VU_Y, VU_W, VU_H, 10, PANEL);
        let g = self.shared.level_gain_db10.load(Relaxed) as f32 / 10.0;
        let lv = if self.shared.leveling.load(Relaxed) { format!("LEVEL {g:+.1} dB") } else { "LEVEL off".into() };
        gfx::text_c(b, &F_B12, VU_X + VU_W / 2, VU_Y + 22, &lv, MUTED);
        for ch in 0..2 {
            // RMS → dBFS, -48..0 dB ölçek
            let rms = raw[ch] as f32 / 1000.0;
            let db = if rms > 1e-4 { 20.0 * rms.log10() } else { -60.0 };
            let x = ((db + 48.0) / 48.0).clamp(0.0, 1.0);
            self.vu[ch] = if x > self.vu[ch] { x } else { self.vu[ch] * 0.9 + x * 0.1 };
            let y = VU_Y + 38 + ch as i32 * 24;
            gfx::text(b, &F_B12, VU_X + 12, y + 11, if ch == 0 { "L" } else { "R" }, MUTED);
            let (x0, w) = (VU_X + 28, VU_W - 42);
            // 24 bölmeli çubuk; son dörtlü kırmızımsı
            let segs = 24;
            let sw = w / segs;
            let lit = (self.vu[ch] * segs as f32).round() as i32;
            for s in 0..segs {
                let c = if s >= lit {
                    PANEL2
                } else if s >= segs - 3 {
                    th::RD
                } else if s >= segs - 7 {
                    th::AM
                } else {
                    self.accent
                };
                gfx::fill(b, x0 + s * sw, y, sw - 2, 12, c);
            }
        }
    }

    fn draw_waterfall(&mut self) {
        let lines: Vec<[u8; FINE]> = self.shared.waterfall.lock().unwrap().drain(..).collect();
        for line in lines {
            self.wf_top = (self.wf_top + WF_H - 1) % WF_H;
            let row = &mut self.wf[self.wf_top * WF_W..(self.wf_top + 1) * WF_W];
            let px = WF_W / FINE; // 4
            for (i, &v) in line.iter().enumerate() {
                row[i * px..(i + 1) * px].fill(self.palette[v as usize]);
            }
        }
        // Halkayı en yeni satır üstte olacak şekilde katmana yaz
        let b = &mut self.back;
        for r in 0..WF_H {
            let src = ((self.wf_top + r) % WF_H) * WF_W;
            let d = (WF_Y as usize + r) * W + WF_X as usize;
            b.buf[d..d + WF_W].copy_from_slice(&self.wf[src..src + WF_W]);
        }
    }

    fn draw_list(&mut self) {
        let page = self.list_page.unwrap_or(0);
        let stations = self.shared.stations.lock().unwrap().clone();
        let cur = self.key.index;
        let accent = self.accent;
        let b = &mut self.back;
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
        let other = match self.key.theme {
            1 => "Theme: Tuner",
            2 => "Theme: Deck",
            _ => "Theme: Cover",
        };
        gfx::rrect(b, 380, BT_Y, 200, BT_H, BT_H / 2, PANEL2);
        gfx::text_c(b, &F_B16, 480, cy + 6, other, TEXT);
        gfx::rrect(b, 630, BT_Y, 150, BT_H, BT_H / 2, accent);
        gfx::text_c(b, &F_B16, 705, cy + 6, "Close", rgb(0x0b0e14));
    }

    // -------------------------------------------------------------- dokunma

    /// Dokunmatik okuması: `Some(nokta)` parmak ekranda, `None` kalktı.
    /// Oynatıcıya gidecek komutu döndürür.
    pub fn touch(&mut self, pt: Option<(u16, u16)>) -> Option<Command> {
        match (pt, self.down) {
            (Some(p), None) => {
                self.down = Some((p.0, p.1, Instant::now()));
                self.last_pt = p;
                if self.list_page.is_none() && self.key.theme == 1 {
                    self.dragging_dial = Tuner::in_dial(p.1 as i32);
                    if self.dragging_dial {
                        self.tuner.drag_start(p.0 as i32);
                    }
                    return None;
                }
                if self.list_page.is_none() && self.key.theme == 2 {
                    self.dragging_volume = Deck::on_volume(p.0 as i32, p.1 as i32);
                    return self.volume_at(p.0);
                }
                self.dragging_volume = self.list_page.is_none()
                    && (p.1 as i32) >= BT_Y - 10
                    && (p.0 as i32) >= VOL_X0 - 20
                    && (p.0 as i32) <= VOL_X1 + 20;
                self.volume_at(p.0)
            }
            (Some(p), Some(_)) => {
                self.last_pt = p;
                if self.dragging_dial {
                    let n = self.shared.stations.lock().unwrap().len();
                    self.tuner.drag_move(p.0 as i32, n);
                    return None;
                }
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
                if std::mem::take(&mut self.dragging_dial) {
                    let n = self.shared.stations.lock().unwrap().len();
                    let cur = self.shared.now.lock().unwrap().index;
                    return self.tuner.drag_end(n, cur);
                }
                let dx = x1 as i32 - x0 as i32;
                if self.list_page.is_none() && self.key.theme == 2 {
                    if (y0 as i32) < crate::radio::ui_c::VOL_Y - 30 && dx.abs() > 120 {
                        return Some(if dx < 0 { Command::Next } else { Command::Prev });
                    }
                    return match Deck::tap(x0 as i32, y0 as i32) {
                        Some(Some(cmd)) => Some(cmd),
                        Some(None) => {
                            let cur = self.shared.now.lock().unwrap().index.unwrap_or(0);
                            self.list_page = Some(cur / PER_PAGE);
                            None
                        }
                        None => None,
                    };
                }
                if self.list_page.is_none() && self.key.theme == 1 {
                    return match self.tuner.tap(x0 as i32, y0 as i32) {
                        Some(Some(cmd)) => Some(cmd),
                        Some(None) => {
                            let cur = self.shared.now.lock().unwrap().index.unwrap_or(0);
                            self.list_page = Some(cur / PER_PAGE);
                            None
                        }
                        None => None,
                    };
                }
                // Yatay kaydırma: istasyon değiştir
                if self.list_page.is_none() && (y0 as i32) < BT_Y - 10 && dx.abs() > 120 {
                    return Some(if dx < 0 { Command::Next } else { Command::Prev });
                }
                self.tap(x0 as i32, y0 as i32)
            }
            (None, None) => None,
        }
    }

    fn volume_at(&self, x: u16) -> Option<Command> {
        if !self.dragging_volume {
            return None;
        }
        let v = if self.key.theme == 2 {
            Deck::volume_at(x as i32)
        } else {
            ((x as i32 - VOL_X0) * 100 / (VOL_X1 - VOL_X0)).clamp(0, 100) as u8
        };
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
            } else if in_bt((380, 200)) {
                self.list_page = None;
                // Sırayla: kapak → tuner → deck → kapak
                let v = match self.key.theme {
                    0 => View::Analog,
                    1 => View::Cassette,
                    _ => View::HiFi,
                };
                return Some(Command::SetView(v));
            } else if (60..60 + LIST_ROWS as i32 * 58).contains(&y) {
                let col = if x < 400 { 0 } else { 1 };
                let row = ((y - 60) / 58) as usize;
                let i = page * PER_PAGE + col * LIST_ROWS + row;
                if i < n {
                    self.list_page = None;
                    return Some(Command::Play(i));
                }
            }
            return None;
        }
        if in_bt(LIST_BT) {
            let cur = self.shared.now.lock().unwrap().index.unwrap_or(0);
            self.list_page = Some(cur / PER_PAGE);
            None
        } else if in_bt(PREV_BT) {
            Some(Command::Prev)
        } else if in_bt(PLAY_BT) {
            Some(Command::Toggle)
        } else if in_bt(NEXT_BT) {
            Some(Command::Next)
        } else {
            None
        }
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
