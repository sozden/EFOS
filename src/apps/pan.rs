//! Panadapter: QMX I/Q akışından spektrum ve şelale (QMXPan'dan uyarlandı).
//! Dokunarak ayar, mod ve bant düğmeleri, yakınlaştırma (×1…×16), FT8/DX
//! etiketleri, CW modunda çözülen metin, görünüm ayarları.
//! Yalnız alış ayarı gönderilir (FA/MD); TX komutu yok.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

use super::{c, Action, App, Ctx, Rect, Touch, HEADER};
use crate::dsp::{self, N};
use crate::fonts::*;
use crate::gfx::{self, rgb};
use crate::lcd::{Framebuffer, W};
use crate::storage::Storage;

const INFO: Rect = Rect::new(0, HEADER, 800, 80);
const CHIPS_Y: i32 = HEADER + 84;
const CHIP_H: i32 = 34;
/// Etiket şeridi (FT8 / DX istasyonları ve sürüklerken imleç frekansı)
const LANE_Y: i32 = HEADER + 124;
const LANE_H: i32 = 18;
const SPEC_Y: i32 = LANE_Y + LANE_H;
const SPEC_H: i32 = 116;
const SCALE_Y: i32 = SPEC_Y + SPEC_H;
const SCALE_H: i32 = 18;
const WF_Y: i32 = SCALE_Y + SCALE_H;
const WF_H: i32 = 480 - WF_Y;
/// CW modunda şelalenin altındaki çözülen metin paneli
const CWP_H: i32 = 58;
const LO_HALF: usize = 12;
/// CW paneli için ekran dışı tampon (bir kez ayrılır)
static CW_LAYER: std::sync::Mutex<Option<Framebuffer>> = std::sync::Mutex::new(None);

const MODES: [(&str, u8); 5] = [("LSB", 1), ("USB", 2), ("CW", 3), ("AM", 5), ("DIGI", 6)];
const BAND_BTN: Rect = Rect::new(406, CHIPS_Y, 92, CHIP_H);
const ZOOM_BTN: Rect = Rect::new(506, CHIPS_Y, 104, CHIP_H);
const DISP_BTN: Rect = Rect::new(618, CHIPS_Y, 92, CHIP_H);
/// QMX sesini hoparlörden dinleme
const AUDIO_BTN: Rect = Rect::new(718, CHIPS_Y, 66, CHIP_H);
const ZOOMS: [u32; 5] = [1, 2, 4, 8, 16];

fn mode_rect(i: usize) -> Rect {
    Rect::new(16 + i as i32 * 78, CHIPS_Y, 70, CHIP_H)
}

struct Band {
    name: &'static str,
    lo: u64,
    hi: u64,
    ft8: u64,
}
const BANDS: [Band; 11] = [
    Band { name: "160", lo: 1_800_000, hi: 2_000_000, ft8: 1_840_000 },
    Band { name: "80", lo: 3_500_000, hi: 4_000_000, ft8: 3_573_000 },
    Band { name: "60", lo: 5_250_000, hi: 5_450_000, ft8: 5_357_000 },
    Band { name: "40", lo: 7_000_000, hi: 7_300_000, ft8: 7_074_000 },
    Band { name: "30", lo: 10_100_000, hi: 10_150_000, ft8: 10_136_000 },
    Band { name: "20", lo: 14_000_000, hi: 14_350_000, ft8: 14_074_000 },
    Band { name: "17", lo: 18_068_000, hi: 18_168_000, ft8: 18_100_000 },
    Band { name: "15", lo: 21_000_000, hi: 21_450_000, ft8: 21_074_000 },
    Band { name: "12", lo: 24_890_000, hi: 24_990_000, ft8: 24_915_000 },
    Band { name: "10", lo: 28_000_000, hi: 29_700_000, ft8: 28_074_000 },
    Band { name: "6", lo: 50_000_000, hi: 54_000_000, ft8: 50_313_000 },
];

fn band_of(f: u64) -> Option<usize> {
    BANDS.iter().position(|b| f >= b.lo && f <= b.hi)
}

fn band_rect(i: usize) -> Rect {
    Rect::new(40 + (i as i32 % 6) * 122, SPEC_Y + 40 + (i as i32 / 6) * 84, 110, 70)
}

fn fmt_freq(hz: u64) -> String {
    format!("{}.{:03}.{:03}", hz / 1_000_000, (hz / 1000) % 1000, hz % 1000)
}

/// Seçili modun alış penceresi, ayar frekansına göre (alt, üst) Hz
fn passband(mode: &str) -> Option<(i64, i64)> {
    match mode {
        "USB" | "DIGI" => Some((0, 2700)),
        "LSB" | "DIGI-R" => Some((-2700, 0)),
        "CW" | "CW-R" => Some((-150, 150)),
        // QMX AM filtresi: taşıyıcının iki yanında 3.2 kHz
        "AM" => Some((-3200, 3200)),
        _ => None,
    }
}

/// Ayar frekansının LO'ya uzaklığı: 12 kHz; CW'de QMX LO'yu CW kayması (700 Hz) kadar daha aşağı koyar
fn if_hz(mode: &str) -> i64 {
    if mode.starts_with("CW") { 12_700 } else { 12_000 }
}

// ---------------------------------------------------------------- görünüm ayarları

const PALETTES: [&str; 3] = ["Classic", "Gray", "Amber"];

#[derive(Clone, Copy, PartialEq)]
struct Disp {
    /// Şelale parlaklığı (dB, alt sınırı aşağı çeker)
    bright: i32,
    /// Şelale renk aralığı (dB)
    span: i32,
    /// Spektrum dikey aralığı (dB)
    range: i32,
    palette: u32,
}

impl Disp {
    const DEFAULT: Disp = Disp { bright: 0, span: 45, range: 60, palette: 0 };
    const KEY: &'static str = "pan_disp";

    fn load(st: &Storage) -> Self {
        let Some(v) = st.get_u32(Self::KEY) else { return Self::DEFAULT };
        let d = Disp {
            bright: (v & 0xff) as i32 - 64,
            span: ((v >> 8) & 0xff) as i32,
            range: ((v >> 16) & 0xff) as i32,
            palette: (v >> 24) & 0xff,
        };
        d.clamped()
    }

    fn save(&self, st: &Storage) {
        let v = ((self.bright + 64) as u32 & 0xff)
            | ((self.span as u32 & 0xff) << 8)
            | ((self.range as u32 & 0xff) << 16)
            | ((self.palette & 0xff) << 24);
        st.set_u32(Self::KEY, v);
    }

    fn clamped(mut self) -> Self {
        self.bright = self.bright.clamp(-20, 30);
        self.span = self.span.clamp(20, 80);
        self.range = self.range.clamp(30, 100);
        self.palette = self.palette.min(PALETTES.len() as u32 - 1);
        self
    }

    fn row_value(&self, i: usize) -> String {
        match i {
            0 => format!("{:+} dB", self.bright),
            1 => format!("{} dB", self.span),
            2 => format!("{} dB", self.range),
            _ => PALETTES[self.palette as usize].to_string(),
        }
    }

    fn step(&mut self, i: usize, up: bool) {
        let s = if up { 1 } else { -1 };
        match i {
            0 => self.bright += 2 * s,
            1 => self.span += 5 * s,
            2 => self.range += 10 * s,
            _ => {
                let n = PALETTES.len() as i32;
                self.palette = ((self.palette as i32 + s).rem_euclid(n)) as u32;
            }
        }
        *self = self.clamped();
    }
}

const DISP_ROWS: [&str; 4] = ["Waterfall brightness", "Waterfall contrast range", "Spectrum range", "Palette"];
const DROW_Y: i32 = SPEC_Y + 34;
const DROW_H: i32 = 50;

fn disp_minus(i: usize) -> Rect {
    Rect::new(420, DROW_Y + i as i32 * DROW_H, 64, 42)
}
fn disp_plus(i: usize) -> Rect {
    Rect::new(680, DROW_Y + i as i32 * DROW_H, 64, 42)
}
const DISP_RESET: Rect = Rect::new(40, 480 - 56, 140, 42);
const DISP_DONE: Rect = Rect::new(640, 480 - 56, 120, 42);

fn palette(idx: u32) -> [u16; 256] {
    let classic: &[(f32, (f32, f32, f32))] = &[
        (0.00, (0.0, 0.0, 0.0)),
        (0.15, (0.0, 0.0, 0.35)),
        (0.35, (0.0, 0.25, 0.85)),
        (0.55, (0.0, 0.85, 0.85)),
        (0.72, (1.0, 0.95, 0.0)),
        (0.88, (1.0, 0.15, 0.0)),
        (1.00, (1.0, 1.0, 1.0)),
    ];
    let gray: &[(f32, (f32, f32, f32))] = &[(0.0, (0.0, 0.0, 0.0)), (1.0, (1.0, 1.0, 1.0))];
    let amber: &[(f32, (f32, f32, f32))] = &[
        (0.00, (0.0, 0.0, 0.0)),
        (0.40, (0.35, 0.12, 0.0)),
        (0.75, (1.0, 0.6, 0.0)),
        (1.00, (1.0, 1.0, 0.7)),
    ];
    let stops = match idx {
        1 => gray,
        2 => amber,
        _ => classic,
    };
    let mut p = [0u16; 256];
    for (i, out) in p.iter_mut().enumerate() {
        let t = i as f32 / 255.0;
        let k = stops.windows(2).position(|w| t <= w[1].0).unwrap_or(stops.len() - 2);
        let ((t0, c0), (t1, c1)) = (stops[k], stops[k + 1]);
        let f = ((t - t0) / (t1 - t0)).clamp(0.0, 1.0);
        let m = |a: f32, b: f32| ((a + (b - a) * f) * 255.0) as u32;
        *out = rgb((m(c0.0, c1.0) << 16) | (m(c0.1, c1.1) << 8) | m(c0.2, c1.2));
    }
    p
}

// ---------------------------------------------------------------- yatay eksen

/// Yakınlaştırmaya göre ekran ↔ frekans dönüşümü.
/// ×1: ortada LO, ayar çizgisi LO + IF'te. Büyütmede ortada ayar frekansı.
#[derive(Clone, Copy, PartialEq)]
struct View {
    zoom: u32,
    if_hz: i64,
}

impl View {
    fn center(&self, dial: u64) -> i64 {
        if self.zoom == 1 { dial as i64 - self.if_hz } else { dial as i64 }
    }
    fn px_to_hz(&self, px: i64) -> i64 {
        px * 60 / self.zoom as i64
    }
    fn hz_to_px(&self, hz: i64) -> i64 {
        hz * self.zoom as i64 / 60
    }
    fn dial_x(&self) -> i32 {
        if self.zoom == 1 { (W as i64 / 2 + self.if_hz / 60) as i32 } else { W as i32 / 2 }
    }
    fn x_to_freq(&self, x: i32, dial: u64) -> u64 {
        (self.center(dial) + self.px_to_hz(x as i64 - W as i64 / 2)).max(0) as u64
    }
    fn freq_to_x(&self, f: u64, dial: u64) -> i64 {
        W as i64 / 2 + self.hz_to_px(f as i64 - self.center(dial))
    }
    fn in_lo(&self, x: usize) -> bool {
        self.zoom == 1 && x.abs_diff(W / 2) <= LO_HALF
    }
    /// Izgara aralığı (Hz): her yakınlaştırmada ~65-85 piksel
    fn grid_step(&self) -> i64 {
        match self.zoom {
            1 => 5000,
            2 => 2000,
            4 => 1000,
            8 => 500,
            _ => 250,
        }
    }
    fn label(&self, g: i64) -> String {
        if self.grid_step() >= 1000 {
            format!("{}.{:03}", g / 1_000_000, (g / 1000) % 1000)
        } else {
            format!("{:03}.{:03}", (g / 1000) % 1000, g % 1000)
        }
    }
    /// Ekrandaki ızgara çizgileri: (x, frekans)
    fn grid(&self, dial: u64) -> Vec<(i32, i64)> {
        let left = self.x_to_freq(0, dial) as i64;
        let right = self.x_to_freq(W as i32 - 1, dial) as i64;
        let step = self.grid_step();
        let mut g = (left / step + 1) * step;
        let mut v = Vec::new();
        while g <= right {
            v.push((self.freq_to_x(g as u64, dial) as i32, g));
            g += step;
        }
        v
    }
}

/// Etiket şeridindeki istasyon
struct Label {
    x: i32,
    w: i32,
    text: String,
    color: u16,
    /// DX spotunda dokununca gidilecek frekans
    tune: Option<u64>,
}

#[derive(PartialEq)]
enum Popup {
    None,
    Bands,
    Display,
}

pub struct Pan {
    disp: Disp,
    pal: [u16; 256],
    col: Vec<f32>,
    smooth: Vec<f32>,
    wf_acc: Vec<f32>,
    gridx: Vec<bool>,
    wf_n: u32,
    floor: f32,
    bottom: f32,
    seq: u32,
    gen: u32,
    view: View,
    /// Şelalenin çizildiği andaki ayar frekansı × 4 (kesirli Hz/piksel için)
    wf_dial4: Option<i64>,
    cursor: Option<i32>,
    popup: Popup,
    note_sig: String,
    pressed: Option<Rect>,
    scale_for: Option<(i64, u32)>,
    labels: Vec<Label>,
    labels_for: (u32, u32, u64, View),
    cw_text_len: usize,
    cw_stat: crate::cwdec::Stat,
    store: Option<Arc<Storage>>,
}

impl Pan {
    pub fn new() -> Self {
        Self {
            disp: Disp::DEFAULT,
            pal: palette(0),
            col: vec![-120.0; W],
            smooth: vec![-120.0; W],
            wf_acc: vec![f32::MIN; W],
            gridx: vec![false; W],
            wf_n: 0,
            floor: -110.0,
            bottom: -125.0,
            seq: 0,
            gen: u32::MAX,
            view: View { zoom: dsp::ZOOM.load(Relaxed).max(1), if_hz: 12_000 },
            wf_dial4: None,
            cursor: None,
            popup: Popup::None,
            note_sig: String::new(),
            pressed: None,
            scale_for: None,
            labels: Vec::new(),
            labels_for: (u32::MAX, 0, 0, View { zoom: 0, if_hz: 0 }),
            cw_text_len: usize::MAX,
            cw_stat: Default::default(),
            store: None,
        }
    }

    fn state() -> (Option<u64>, String, Option<f32>, bool) {
        let s = crate::qmx::state();
        (s.freq, s.mode.clone(), s.smeter.map(|v| v as f32), s.connected)
    }

    fn is_cw(mode: &str) -> bool {
        mode.starts_with("CW")
    }

    /// Şelalenin yüksekliği: CW modunda altta metin paneli var
    fn wf_h(mode: &str) -> i32 {
        if Self::is_cw(mode) { WF_H - CWP_H } else { WF_H }
    }

    fn chip(fb: &mut Framebuffer, r: Rect, txt: &str, on: bool, pressed: bool) {
        let bg = if pressed { rgb(0x33415a) } else if on { c::BLUE } else { c::CARD2 };
        gfx::rrect(fb, r.x, r.y, r.w, r.h, 9, bg);
        gfx::text_c(fb, &F_B16, r.x + r.w / 2, r.y + 23, txt, c::TX);
    }

    fn draw_info(&mut self, fb: &mut Framebuffer) {
        let (freq, mode, sm, conn) = Self::state();
        gfx::fill(fb, INFO.x, INFO.y, INFO.w, INFO.h + 44, c::BG);
        let ftxt = freq.map(fmt_freq).unwrap_or_else(|| "--.---.---".into());
        gfx::text(fb, &F_N64, 16, INFO.y + 70, &ftxt, if conn { c::TX } else { c::DIM });
        let (bn, seg) = match freq.and_then(band_of) {
            Some(i) => {
                let f = freq.unwrap();
                let seg = if f.abs_diff(BANDS[i].ft8) <= 3_000 { "FT8" } else { "" };
                (format!("{} m", BANDS[i].name), seg)
            }
            None => ("—".into(), ""),
        };
        gfx::text(fb, &F_B22, 420, INFO.y + 36, &bn, c::TX);
        gfx::text(fb, &F_R16, 420, INFO.y + 62, if conn { seg } else { "QMX offline" }, if conn { c::MU } else { c::AMBER });
        // S metre (QMX SM ham değeri dB gibi; S9 ≈ 73)
        if let Some(raw) = sm {
            let s = 9.0 + (raw - 73.0) / 6.0;
            let t = if raw > 73.0 { format!("S9+{:.0}", raw - 73.0) } else { format!("S{:.0}", s.floor().max(0.0)) };
            gfx::text_r(fb, &F_B22, 784, INFO.y + 36, &t, c::TX);
            let pos = if raw <= 73.0 { (s / 9.0 * 0.6).clamp(0.0, 0.6) } else { 0.6 + 0.4 * ((raw - 73.0) / 40.0).min(1.0) };
            let (bx, bw) = (560, 224);
            gfx::rrect(fb, bx, INFO.y + 50, bw, 10, 5, c::CARD2);
            let fw = (bw as f32 * pos) as i32;
            if fw > 0 {
                gfx::rrect(fb, bx, INFO.y + 50, fw.max(10), 10, 5, if raw > 73.0 { c::AMBER } else { c::GREEN });
            }
        }
        for (i, (m, _)) in MODES.iter().enumerate() {
            let r = mode_rect(i);
            Self::chip(fb, r, m, mode == *m, self.pressed == Some(r));
        }
        Self::chip(fb, BAND_BTN, "BAND", self.popup == Popup::Bands, self.pressed == Some(BAND_BTN));
        let z = format!("ZOOM ×{}", self.view.zoom);
        Self::chip(fb, ZOOM_BTN, &z, self.view.zoom > 1, self.pressed == Some(ZOOM_BTN));
        Self::chip(fb, DISP_BTN, "DISPLAY", self.popup == Popup::Display, self.pressed == Some(DISP_BTN));
        Self::chip(fb, AUDIO_BTN, "AUDIO", crate::monitor::ON.load(Relaxed), self.pressed == Some(AUDIO_BTN));
    }

    /// Spektrum ve şelalenin yerine gösterilecek uyarı (varsa)
    fn note() -> Option<&'static str> {
        let (_, _, _, conn) = Self::state();
        if !conn {
            Some("QMX not connected · switch the QMX off and on")
        } else if !crate::qmx::iq_mode() {
            Some("QMX is not in I/Q mode · enable it on the QMX (CAT Q91)")
        } else if !crate::qmx::audio_on() {
            Some("Paused while the radio or music is playing")
        } else {
            None
        }
    }

    /// Spektrum bölgesini baştan hazırlar (açılış, pencere kapanışı, zoom/mod değişimi)
    fn reset_area(&mut self, fb: &mut Framebuffer) {
        let (_, mode, _, _) = Self::state();
        gfx::fill(fb, 0, LANE_Y, W as i32, 480 - LANE_Y, rgb(0x070b12));
        gfx::fill(fb, 0, LANE_Y, W as i32, LANE_H, c::BG);
        gfx::fill(fb, 0, WF_Y, W as i32, WF_H, 0);
        self.wf_dial4 = None;
        self.scale_for = None;
        self.labels_for.0 = u32::MAX;
        self.cw_text_len = usize::MAX;
        if Self::is_cw(&mode) {
            self.draw_cw(fb, true);
        }
    }

    fn draw_note(&mut self, fb: &mut Framebuffer, n: &str) {
        self.scale_for = None;
        gfx::fill(fb, 0, LANE_Y, W as i32, 480 - LANE_Y, c::BG);
        gfx::text_c(fb, &F_R18, 400, SPEC_Y + 120, n, c::MU);
        self.wf_dial4 = None;
    }

    fn draw_bands(&self, fb: &mut Framebuffer) {
        let cur = Self::state().0.and_then(band_of);
        gfx::fill(fb, 0, LANE_Y, W as i32, 480 - LANE_Y, rgb(0x0e141f));
        gfx::text(fb, &F_B16, 40, SPEC_Y + 26, "Select band (metres)", c::MU);
        for (i, b) in BANDS.iter().enumerate() {
            let r = band_rect(i);
            gfx::rrect(fb, r.x, r.y, r.w, r.h, 12, if cur == Some(i) { c::BLUE } else { c::CARD2 });
            gfx::text_c(fb, &F_B28, r.x + r.w / 2, r.y + 46, b.name, c::TX);
        }
    }

    fn draw_display(&self, fb: &mut Framebuffer) {
        gfx::fill(fb, 0, LANE_Y, W as i32, 480 - LANE_Y, rgb(0x0e141f));
        gfx::text(fb, &F_B16, 40, SPEC_Y + 26, "Display", c::MU);
        for (i, name) in DISP_ROWS.iter().enumerate() {
            let (m, p) = (disp_minus(i), disp_plus(i));
            gfx::text(fb, &F_R18, 40, m.y + 28, name, c::TX);
            gfx::rrect(fb, m.x, m.y, m.w, m.h, 10, c::CARD2);
            gfx::text_c(fb, &F_B22, m.x + m.w / 2, m.y + 30, "−", c::TX);
            gfx::rrect(fb, p.x, p.y, p.w, p.h, 10, c::CARD2);
            gfx::text_c(fb, &F_B22, p.x + p.w / 2, p.y + 30, "+", c::TX);
            gfx::text_c(fb, &F_B18, (m.x + m.w + p.x) / 2, m.y + 28, &self.disp.row_value(i), c::BLUE);
        }
        let (r, d) = (DISP_RESET, DISP_DONE);
        gfx::rrect(fb, r.x, r.y, r.w, r.h, 10, c::CARD2);
        gfx::text_c(fb, &F_B16, r.x + r.w / 2, r.y + 27, "Defaults", c::TX);
        gfx::rrect(fb, d.x, d.y, d.w, d.h, 10, c::BLUE);
        gfx::text_c(fb, &F_B16, d.x + d.w / 2, d.y + 27, "Done", c::TX);
    }

    fn close_popup(&mut self, fb: &mut Framebuffer) {
        if self.popup == Popup::Display {
            if let Some(st) = self.store.as_ref() {
                self.disp.save(st);
            }
        }
        self.popup = Popup::None;
        self.note_sig.clear();
        self.reset_area(fb);
        self.draw_info(fb);
    }

    // ------------------------------------------------------------ CW paneli

    fn draw_cw(&mut self, fb: &mut Framebuffer, force: bool) {
        let len = crate::cwdec::TEXT.lock().unwrap().len();
        let st = *crate::cwdec::STAT.lock().unwrap();
        if !force && len == self.cw_text_len && st == self.cw_stat {
            return;
        }
        self.cw_text_len = len;
        self.cw_stat = st;
        // Panel ekran dışında hazırlanıp tek seferde kopyalanır (silip yazmak titretir)
        let mut guard = CW_LAYER.lock().unwrap();
        let ly = guard.get_or_insert_with(|| Framebuffer::layer(CWP_H as usize, c::CARD));
        ly.buf.fill(c::CARD);
        gfx::fill(ly, 0, 0, W as i32, 1, c::LINE);
        let info = if st.wpm > 0 {
            format!("CW · {} WPM · {} Hz · SNR {} dB", st.wpm, st.tone_hz, st.snr_db)
        } else {
            "CW decoder · listening".to_string()
        };
        gfx::text(ly, &F_R14, 16, 18, &info, c::MU);
        gfx::rrect(ly, 772, 8, 12, 12, 6, if st.key { c::GREEN } else { c::CARD2 });
        // Sığan son kısım (eskisi soldan kayar)
        let t = crate::cwdec::TEXT.lock().unwrap().clone();
        let mut s: &str = &t;
        while gfx::text_w(&F_B22, s) > 768 {
            let mut k = 1;
            while !s.is_char_boundary(k) {
                k += 1;
            }
            s = &s[k..];
        }
        gfx::text(ly, &F_B22, 16, 48, s, c::TX);
        let y = (480 - CWP_H) as usize;
        fb.buf[y * W..(y + CWP_H as usize) * W].copy_from_slice(&ly.buf[..CWP_H as usize * W]);
    }

    // ------------------------------------------------------------ etiketler

    /// FT8 çözümleri (son 2 dilim, bu ayar frekansında) ve DX spotları
    fn build_labels(&mut self, dial: u64) {
        let v = self.view;
        let mut raw: Vec<(i64, String, u16, Option<u64>)> = Vec::new();
        {
            let msgs = crate::ft8::MSGS.lock().unwrap();
            let mut slots: Vec<&str> = msgs.iter().map(|m| m.slot.as_str()).collect();
            slots.dedup();
            let last: Vec<&str> = slots.iter().rev().take(2).cloned().collect();
            for m in msgs.iter().filter(|m| m.dial == dial && last.contains(&m.slot.as_str())) {
                if let Some(call) = m.sender() {
                    let f = dial + m.freq.max(0.0) as u64;
                    raw.push((v.freq_to_x(f, dial), call, c::GREEN, None));
                }
            }
        }
        {
            let dx = crate::dx::store().lock().unwrap();
            for s in dx.spots.iter() {
                let f = (s.khz * 1000.0).round() as u64;
                raw.push((v.freq_to_x(f, dial), s.dx.clone(), c::AMBER, Some(f)));
            }
        }
        raw.retain(|r| (0..W as i64).contains(&r.0));
        raw.sort_by_key(|r| r.0);
        // Çakışanları at: soldan sağa ilk gelen kalır
        let mut out: Vec<Label> = Vec::new();
        for (x, text, color, tune) in raw {
            let w = gfx::text_w(&F_B14, &text) + 8;
            let lx = (x as i32 - w / 2).clamp(0, W as i32 - w);
            if out.last().is_some_and(|l| lx < l.x + l.w + 2) {
                continue;
            }
            out.push(Label { x: lx, w, text, color, tune });
        }
        self.labels = out;
    }

    fn draw_lane(&mut self, fb: &mut Framebuffer, dial: Option<u64>) {
        gfx::fill(fb, 0, LANE_Y, W as i32, LANE_H, c::BG);
        if let (Some(cx), Some(d)) = (self.cursor, dial) {
            let t = fmt_freq(self.view.x_to_freq(cx, d));
            let w = gfx::text_w(&F_B14, &t);
            let tx = (cx - w / 2).clamp(2, W as i32 - w - 2);
            gfx::text(fb, &F_B14, tx, LANE_Y + 14, &t, c::AMBER);
            return;
        }
        for l in &self.labels {
            gfx::text(fb, &F_B14, l.x + 4, LANE_Y + 14, &l.text, l.color);
        }
    }

    /// Yeni FFT sonucu: spektrumu çiz, gerekirse bir şelale satırı ekle
    #[inline(never)]
    fn frame(&mut self, fb: &mut Framebuffer, db: &mut [f32]) {
        let (freq, mode, _, _) = Self::state();
        let v = self.view;
        if v.zoom == 1 {
            // LO sızıntısını komşu bin'lerin ortalamasıyla ört
            let cbin = N / 2;
            let edge = (db[cbin - 17] + db[cbin - 16] + db[cbin + 16] + db[cbin + 17]) / 4.0;
            for x in &mut db[cbin - 15..=cbin + 15] {
                *x = edge;
            }
        }
        for x in 0..W {
            let b0 = x * N / W;
            let b1 = ((x + 1) * N / W).max(b0 + 1);
            self.col[x] = db[b0..b1].iter().cloned().fold(f32::MIN, f32::max);
            self.smooth[x] = self.smooth[x] * 0.5 + self.col[x] * 0.5;
            self.wf_acc[x] = self.wf_acc[x].max(self.col[x]);
        }
        // Gürültü tabanı: sütunların %20'lik dilimi, yavaş izlenir
        let mut sorted = self.col.clone();
        sorted.sort_unstable_by(|a, b| a.total_cmp(b));
        self.floor += (sorted[W / 5] - self.floor) * 0.05;
        let want = ((self.floor - 15.0) / 5.0).floor() * 5.0;
        if (want - self.bottom).abs() >= 5.0 {
            self.bottom = want;
        }

        // --- Etiket şeridi: istasyonlar ya da sürüklerken imleç frekansı ---
        let fgen = crate::ft8::GEN.load(Relaxed);
        let dgen = crate::dx::store().lock().unwrap().gen;
        let key = (fgen, dgen, freq.unwrap_or(0), v);
        if self.cursor.is_some() {
            self.draw_lane(fb, freq);
            self.labels_for.0 = u32::MAX;
        } else if key != self.labels_for {
            self.labels_for = key;
            match freq {
                Some(d) => self.build_labels(d),
                None => self.labels.clear(),
            }
            self.draw_lane(fb, freq);
        }

        // --- Spektrum: her piksel karede bir kez, son rengiyle yazılır (titremesiz) ---
        let (y0, h) = (SPEC_Y, SPEC_H);
        let dx = v.dial_x();
        let pb = passband(&mode).map(|(a, b)| (dx + v.hz_to_px(a) as i32, dx + v.hz_to_px(b) as i32));
        self.gridx.fill(false);
        let grid = freq.map(|d| v.grid(d)).unwrap_or_default();
        for &(x, _) in &grid {
            if (0..W as i32).contains(&x) {
                self.gridx[x as usize] = true;
            }
        }
        let bottom = self.bottom;
        let range = self.disp.range as f32;
        let to_y = |val: f32| -> i32 {
            let t = ((val - bottom) / range).clamp(0.0, 1.0);
            y0 + h - 2 - (t * (h - 6) as f32) as i32
        };
        let (bg, bg_pb, gridc, grid_pb) = (rgb(0x070b12), rgb(0x14233a), rgb(0x141c2a), rgb(0x1f3049));
        let (fill_c, fill_pb, line_c) = (rgb(0x173457), rgb(0x21466f), rgb(0x7fd4ff));
        let cursor = self.cursor;
        let lo_skip = to_y(self.smooth[(W / 2 + LO_HALF + 1).min(W - 1)]);
        let mut prev = to_y(self.smooth[0]);
        for x in 0..W {
            let xi = x as i32;
            let (ty, a, b) = if v.in_lo(x) {
                prev = lo_skip;
                (y0 + h, i32::MAX, i32::MIN)
            } else {
                let y = to_y(self.smooth[x]);
                let (a, b) = if prev < y { (prev, y) } else { (y, prev) };
                prev = y;
                (y, a, b)
            };
            let in_pb = pb.is_some_and(|(pa, pb)| xi >= pa && xi <= pb);
            let solid = if xi == dx {
                Some(c::RED)
            } else if cursor == Some(xi) {
                Some(c::AMBER)
            } else {
                None
            };
            let gx = self.gridx[x];
            for y in y0..y0 + h {
                let col = if let Some(s) = solid {
                    s
                } else if y >= a && y <= b {
                    line_c
                } else if y > ty {
                    if in_pb { fill_pb } else { fill_c }
                } else if gx || (y - y0) % (h / 6) == 0 && y > y0 {
                    if in_pb { grid_pb } else { gridc }
                } else if in_pb {
                    bg_pb
                } else {
                    bg
                };
                fb.buf[y as usize * W + x] = col;
            }
        }

        // --- Ölçek: yalnız frekans ya da yakınlaştırma değişince ---
        let sk = freq.map(|d| (v.center(d), v.zoom));
        if sk != self.scale_for {
            self.scale_for = sk;
            gfx::fill(fb, 0, SCALE_Y, W as i32, SCALE_H, rgb(0x0e141f));
            for &(x, g) in &grid {
                gfx::text_c(fb, &F_R14, x, SCALE_Y + 14, &v.label(g), c::MU);
            }
        }

        // --- Şelale: iki spektrumda bir satır ---
        self.wf_n += 1;
        if self.wf_n >= 2 {
            self.wf_n = 0;
            let wf_h = Self::wf_h(&mode);
            // Frekans değiştiyse eski satırları kaydır (sinyaller hizalı kalsın).
            // Birim Hz×4: ×8 ve ×16'da piksel kesirli Hz'e denk gelir.
            let z = v.zoom as i64;
            match (freq, self.wf_dial4) {
                (Some(d), Some(old4)) => {
                    let d4 = d as i64 * 4;
                    let shift = (old4 - d4) * z / 240;
                    if shift != 0 {
                        shift_rows(fb, shift as i32, wf_h);
                        self.wf_dial4 = Some(old4 - shift * 240 / z);
                    }
                }
                (Some(d), None) => self.wf_dial4 = Some(d as i64 * 4),
                (None, _) => {}
            }
            let start = WF_Y as usize * W;
            let end = (WF_Y + wf_h - 1) as usize * W;
            fb.buf.copy_within(start..end, start + W);
            let lo = self.floor - 3.0 - self.disp.bright as f32;
            let span = self.disp.span as f32;
            for x in 0..W {
                let val = self.wf_acc[x];
                fb.buf[start + x] = if v.in_lo(x) {
                    rgb(0x0b1018)
                } else {
                    self.pal[(((val - lo) / span).clamp(0.0, 1.0) * 255.0) as usize]
                };
                self.wf_acc[x] = f32::MIN;
            }
        }
    }

    fn set_zoom(&mut self, fb: &mut Framebuffer, z: u32) {
        dsp::ZOOM.store(z, Relaxed);
        self.view.zoom = z;
        self.smooth.fill(-120.0);
        self.wf_acc.fill(f32::MIN);
        self.reset_area(fb);
        self.draw_info(fb);
    }

    fn tune_band(&mut self, i: usize, freq: Option<u64>) {
        if let (Some(f), Some(st)) = (freq, self.store.as_ref()) {
            if let Some(cur) = band_of(f) {
                st.set_u32(&format!("pan_b{cur}"), f as u32);
            }
        }
        let f = self
            .store
            .as_ref()
            .and_then(|st| st.get_u32(&format!("pan_b{i}")))
            .map(|f| f as u64)
            .filter(|&f| f >= BANDS[i].lo && f <= BANDS[i].hi)
            .unwrap_or(BANDS[i].ft8);
        crate::qmx::tune(f);
    }
}

/// Şelale satırlarını yatayda kaydırır (+ sağa)
fn shift_rows(fb: &mut Framebuffer, shift: i32, h: i32) {
    let s = shift.unsigned_abs() as usize;
    for y in WF_Y..WF_Y + h {
        let row = &mut fb.buf[y as usize * W..(y as usize + 1) * W];
        if s >= W {
            row.fill(0);
        } else if shift > 0 {
            row.copy_within(0..W - s, s);
            row[..s].fill(0);
        } else {
            row.copy_within(s.., 0);
            row[W - s..].fill(0);
        }
    }
}

impl App for Pan {
    fn enter(&mut self, fb: &mut Framebuffer, cx: &Ctx) {
        self.store = Some(cx.storage.clone());
        self.disp = Disp::load(&cx.storage);
        if cx.storage.get_u32("pan_mon") == Some(1) {
            crate::monitor::ON.store(true, Relaxed);
            crate::monitor::start();
        }
        self.pal = palette(self.disp.palette);
        let (_, mode, _, _) = Self::state();
        self.view.if_hz = if_hz(&mode);
        dsp::IF_HZ.store(self.view.if_hz as u32, Relaxed);
        crate::cwdec::ON.store(Self::is_cw(&mode), Relaxed);
        dsp::ACTIVE.store(true, Relaxed);
        super::clear(fb);
        self.draw_info(fb);
        self.gen = crate::qmx::generation();
        self.reset_area(fb);
    }

    fn tick(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        let g = crate::qmx::generation();
        if g != self.gen {
            self.gen = g;
            // Mod değişti mi: IF (CW'de 12.7 kHz) ve CW paneli
            let (_, mode, _, _) = Self::state();
            let ifh = if_hz(&mode);
            let cw = Self::is_cw(&mode);
            if crate::cwdec::ON.load(Relaxed) != cw {
                crate::cwdec::ON.store(cw, Relaxed);
                crate::cwdec::TEXT.lock().unwrap().clear();
            }
            if ifh != self.view.if_hz {
                self.view.if_hz = ifh;
                dsp::IF_HZ.store(ifh as u32, Relaxed);
                if self.popup == Popup::None && self.note_sig.is_empty() {
                    self.reset_area(fb);
                }
            }
            self.draw_info(fb);
        }
        if self.popup != Popup::None {
            return;
        }
        match Self::note() {
            Some(n) => {
                if self.note_sig != n {
                    self.note_sig = n.into();
                    self.draw_note(fb, n);
                }
                return;
            }
            None => {
                if !self.note_sig.is_empty() {
                    self.note_sig.clear();
                    self.reset_area(fb);
                }
            }
        }
        let (_, mode, _, _) = Self::state();
        if Self::is_cw(&mode) {
            self.draw_cw(fb, false);
        }
        let mut db = {
            let s = dsp::SPECTRUM.lock().unwrap();
            if s.seq == self.seq || s.db.len() != N {
                return;
            }
            self.seq = s.seq;
            // Yakınlaştırma değişirken eski büyütmeyle hesaplanmış kareler atlanır
            if s.zoom != self.view.zoom {
                return;
            }
            s.db.clone()
        };
        self.frame(fb, &mut db);
    }

    fn touch(&mut self, t: Touch, fb: &mut Framebuffer, _cx: &Ctx) -> Action {
        let (freq, mode, _, _) = Self::state();
        match self.popup {
            Popup::Bands => {
                if let Touch::Up(x, y) = t {
                    if let Some(i) = (0..BANDS.len()).find(|&i| band_rect(i).hit(x, y)) {
                        self.tune_band(i, freq);
                    }
                    if y >= LANE_Y || BAND_BTN.hit(x, y) {
                        self.close_popup(fb);
                    }
                }
                return Action::None;
            }
            Popup::Display => {
                if let Touch::Up(x, y) = t {
                    if DISP_DONE.hit(x, y) || DISP_BTN.hit(x, y) {
                        self.close_popup(fb);
                        return Action::None;
                    }
                    let before = self.disp;
                    if DISP_RESET.hit(x, y) {
                        self.disp = Disp::DEFAULT;
                    }
                    for i in 0..DISP_ROWS.len() {
                        if disp_minus(i).hit(x, y) {
                            self.disp.step(i, false);
                        } else if disp_plus(i).hit(x, y) {
                            self.disp.step(i, true);
                        }
                    }
                    if self.disp != before {
                        self.pal = palette(self.disp.palette);
                        self.draw_display(fb);
                    }
                }
                return Action::None;
            }
            Popup::None => {}
        }
        let chip = |x: i32, y: i32| (0..MODES.len()).find(|&i| mode_rect(i).hit(x, y));
        let buttons = [BAND_BTN, ZOOM_BTN, DISP_BTN, AUDIO_BTN];
        match t {
            Touch::Down(x, y) => {
                if let Some(i) = chip(x, y) {
                    self.pressed = Some(mode_rect(i));
                    self.draw_info(fb);
                } else if let Some(b) = buttons.iter().find(|b| b.hit(x, y)) {
                    self.pressed = Some(*b);
                    self.draw_info(fb);
                } else if y >= SPEC_Y && y < WF_Y + Self::wf_h(&mode) && freq.is_some() {
                    self.cursor = Some(x.clamp(0, W as i32 - 1));
                }
            }
            Touch::Move(x, _) => {
                if self.cursor.is_some() {
                    self.cursor = Some(x.clamp(0, W as i32 - 1));
                }
            }
            Touch::Up(x, y) => {
                if let Some(r) = self.pressed.take() {
                    if r.hit(x, y) {
                        if r == BAND_BTN {
                            self.popup = Popup::Bands;
                            self.draw_bands(fb);
                        } else if r == ZOOM_BTN {
                            let i = ZOOMS.iter().position(|&z| z == self.view.zoom).unwrap_or(0);
                            self.set_zoom(fb, ZOOMS[(i + 1) % ZOOMS.len()]);
                        } else if r == AUDIO_BTN {
                            let on = !crate::monitor::ON.load(Relaxed);
                            crate::monitor::ON.store(on, Relaxed);
                            if on {
                                crate::monitor::start();
                            }
                            if let Some(st) = self.store.as_ref() {
                                st.set_u32("pan_mon", on as u32);
                            }
                        } else if r == DISP_BTN {
                            self.popup = Popup::Display;
                            self.draw_display(fb);
                        } else if let Some(i) = chip(x, y) {
                            crate::qmx::set_mode(MODES[i].1);
                        }
                    }
                    self.draw_info(fb);
                    return Action::None;
                }
                if let (Some(cx), Some(d)) = (self.cursor.take(), freq) {
                    let snap = if Self::is_cw(&mode) { 10 } else { 100 };
                    let f = (self.view.x_to_freq(cx, d) + snap / 2) / snap * snap;
                    log::info!("Dokunarak ayar: {}", fmt_freq(f));
                    crate::qmx::tune(f);
                    self.labels_for.0 = u32::MAX;
                } else if (LANE_Y..LANE_Y + LANE_H + 8).contains(&y) {
                    // DX etiketine dokunuş: o istasyonun frekansına git
                    if let Some(f) = self.labels.iter().find(|l| x >= l.x && x < l.x + l.w).and_then(|l| l.tune) {
                        log::info!("DX etiketi: {}", fmt_freq(f));
                        crate::qmx::tune(f);
                    }
                }
            }
        }
        Action::None
    }
}

impl Drop for Pan {
    fn drop(&mut self) {
        dsp::ACTIVE.store(false, Relaxed);
        crate::cwdec::ON.store(false, Relaxed);
        // Bulunulan bandın frekansını hatırla
        if let (Some(f), Some(st)) = (crate::qmx::state().freq, self.store.as_ref()) {
            if let Some(i) = band_of(f) {
                st.set_u32(&format!("pan_b{i}"), f as u32);
            }
        }
    }
}
