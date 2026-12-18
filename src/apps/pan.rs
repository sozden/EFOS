//! Panadapter: QMX I/Q akışından ±24 kHz spektrum ve şelale (QMXPan'dan
//! uyarlandı). Spektruma/şelaleye dokunarak ayar, mod ve bant düğmeleri.
//! Yalnız alış ayarı gönderilir (FA/MD); TX komutu yok.

use std::sync::atomic::Ordering::Relaxed;

use super::{c, Action, App, Ctx, Rect, Touch, HEADER};
use crate::dsp::{self, N};
use crate::fonts::*;
use crate::gfx::{self, rgb};
use crate::lcd::{Framebuffer, W};

const INFO: Rect = Rect::new(0, HEADER, 800, 80);
const CHIPS_Y: i32 = HEADER + 84;
const CHIP_H: i32 = 34;
const SPEC_Y: i32 = HEADER + 124;
const SPEC_H: i32 = 128;
const SCALE_Y: i32 = SPEC_Y + SPEC_H;
const SCALE_H: i32 = 18;
const WF_Y: i32 = SCALE_Y + SCALE_H;
const WF_H: i32 = 480 - WF_Y;
/// Hz/piksel (48 kHz / 800)
const HZ_PX: i64 = 60;
const RANGE_DB: f32 = 60.0;
const LO_HALF: usize = 12;

const MODES: [(&str, u8); 5] = [("LSB", 1), ("USB", 2), ("CW", 3), ("AM", 5), ("DIGI", 6)];
const BAND_BTN: Rect = Rect::new(16 + 5 * 78, CHIPS_Y, 96, CHIP_H);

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

/// Banda göre son frekans (uygulama kapanınca da hatırlanır)
static BAND_MEM: std::sync::Mutex<[u64; 11]> = std::sync::Mutex::new([0; 11]);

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

fn palette() -> [u16; 256] {
    let stops: [(f32, (f32, f32, f32)); 7] = [
        (0.00, (0.0, 0.0, 0.0)),
        (0.15, (0.0, 0.0, 0.35)),
        (0.35, (0.0, 0.25, 0.85)),
        (0.55, (0.0, 0.85, 0.85)),
        (0.72, (1.0, 0.95, 0.0)),
        (0.88, (1.0, 0.15, 0.0)),
        (1.00, (1.0, 1.0, 1.0)),
    ];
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

pub struct Pan {
    pal: [u16; 256],
    col: Vec<f32>,
    smooth: Vec<f32>,
    wf_acc: Vec<f32>,
    wf_n: u32,
    floor: f32,
    bottom: f32,
    seq: u32,
    gen: u32,
    /// Şelalenin çizildiği andaki ayar frekansı (kaydırma için)
    wf_dial: Option<u64>,
    cursor: Option<i32>,
    band_popup: bool,
    note_sig: String,
    pressed: Option<Rect>,
    /// Ölçeğin çizildiği LO frekansı (değişmedikçe yeniden çizilmez)
    scale_lo: Option<i64>,
    gridx: Vec<bool>,
}

impl Pan {
    pub fn new() -> Self {
        Self {
            pal: palette(),
            col: vec![-120.0; W],
            smooth: vec![-120.0; W],
            wf_acc: vec![f32::MIN; W],
            wf_n: 0,
            floor: -110.0,
            bottom: -125.0,
            seq: 0,
            gen: u32::MAX,
            wf_dial: None,
            cursor: None,
            band_popup: false,
            note_sig: String::new(),
            pressed: None,
            scale_lo: None,
            gridx: vec![false; W],
        }
    }

    fn state() -> (Option<u64>, String, Option<f32>, bool) {
        let s = crate::qmx::state();
        (s.freq, s.mode.clone(), s.smeter.map(|v| v as f32), s.connected)
    }

    fn dial_x(mode: &str) -> i32 {
        (W as i64 / 2 + if_hz(mode) / HZ_PX) as i32
    }

    fn x_to_freq(x: i32, dial: u64, mode: &str) -> u64 {
        let lo = dial as i64 - if_hz(mode);
        (lo + (x as i64 - W as i64 / 2) * HZ_PX).max(0) as u64
    }

    fn draw_info(&mut self, fb: &mut Framebuffer) {
        let (freq, mode, sm, conn) = Self::state();
        gfx::fill(fb, INFO.x, INFO.y, INFO.w, INFO.h + 44, c::BG);
        let ftxt = freq.map(fmt_freq).unwrap_or_else(|| "--.---.---".into());
        gfx::text(fb, &F_N64, 16, INFO.y + 70, &ftxt, if conn { c::TX } else { c::DIM });
        // Bant ve bölüm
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
        // Mod çipleri ve bant düğmesi
        for (i, (m, _)) in MODES.iter().enumerate() {
            let r = Rect::new(16 + i as i32 * 78, CHIPS_Y, 70, CHIP_H);
            let on = mode == *m;
            let bg = if self.pressed == Some(r) { rgb(0x33415a) } else if on { c::BLUE } else { c::CARD2 };
            gfx::rrect(fb, r.x, r.y, r.w, r.h, 9, bg);
            gfx::text_c(fb, &F_B16, r.x + r.w / 2, r.y + 23, m, c::TX);
        }
        let b = BAND_BTN;
        let bg = if self.band_popup || self.pressed == Some(b) { rgb(0x2563c9) } else { c::CARD2 };
        gfx::rrect(fb, b.x, b.y, b.w, b.h, 9, bg);
        gfx::text_c(fb, &F_B16, b.x + b.w / 2, b.y + 23, "BAND", c::TX);
        gfx::text_r(fb, &F_R14, 784, CHIPS_Y + 22, "48 kHz · 60 Hz/px · tap to tune", c::DIM);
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

    fn draw_note(&mut self, fb: &mut Framebuffer, n: &str) {
        self.scale_lo = None;
        gfx::fill(fb, 0, SPEC_Y, W as i32, 480 - SPEC_Y, c::BG);
        gfx::text_c(fb, &F_R18, 400, SPEC_Y + 120, n, c::MU);
        self.wf_dial = None;
    }

    fn draw_bands(&self, fb: &mut Framebuffer) {
        let cur = Self::state().0.and_then(band_of);
        gfx::fill(fb, 0, SPEC_Y, W as i32, 480 - SPEC_Y, rgb(0x0e141f));
        gfx::text(fb, &F_B16, 40, SPEC_Y + 26, "Select band (metres)", c::MU);
        for (i, b) in BANDS.iter().enumerate() {
            let r = band_rect(i);
            gfx::rrect(fb, r.x, r.y, r.w, r.h, 12, if cur == Some(i) { c::BLUE } else { c::CARD2 });
            gfx::text_c(fb, &F_B28, r.x + r.w / 2, r.y + 46, b.name, c::TX);
        }
    }

    /// Yeni FFT sonucu: spektrumu çiz, gerekirse bir şelale satırı ekle
    #[inline(never)]
    fn frame(&mut self, fb: &mut Framebuffer, db: &mut [f32]) {
        let (freq, mode, _, _) = Self::state();
        // LO sızıntısını komşu bin'lerin ortalamasıyla ört
        let cbin = N / 2;
        let edge = (db[cbin - 17] + db[cbin - 16] + db[cbin + 16] + db[cbin + 17]) / 4.0;
        for v in &mut db[cbin - 15..=cbin + 15] {
            *v = edge;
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

        // --- Spektrum: her piksel karede bir kez, son rengiyle yazılır (titremesiz) ---
        let (y0, h) = (SPEC_Y, SPEC_H);
        let dx = Self::dial_x(&mode);
        let pb = passband(&mode).map(|(a, b)| (dx + (a / HZ_PX) as i32, dx + (b / HZ_PX) as i32));
        let lo_hz = freq.map(|f| f as i64 - if_hz(&mode));
        self.gridx.fill(false);
        if let Some(lo) = lo_hz {
            let left = lo - 400 * HZ_PX;
            let mut g = (left / 5000 + 1) * 5000;
            while g < left + 800 * HZ_PX {
                let x = ((g - left) / HZ_PX) as usize;
                if x < W {
                    self.gridx[x] = true;
                }
                g += 5000;
            }
        }
        let bottom = self.bottom;
        let to_y = |v: f32| -> i32 {
            let t = ((v - bottom) / RANGE_DB).clamp(0.0, 1.0);
            y0 + h - 2 - (t * (h - 6) as f32) as i32
        };
        let (bg, bg_pb, grid, grid_pb) = (rgb(0x070b12), rgb(0x14233a), rgb(0x141c2a), rgb(0x1f3049));
        let (fill_c, fill_pb, line_c) = (rgb(0x173457), rgb(0x21466f), rgb(0x7fd4ff));
        let cursor = self.cursor;
        let lo_skip = to_y(self.smooth[(W / 2 + LO_HALF + 1).min(W - 1)]);
        let mut prev = to_y(self.smooth[0]);
        for x in 0..W {
            let xi = x as i32;
            let in_lo = x.abs_diff(W / 2) <= LO_HALF;
            let (ty, a, b) = if in_lo {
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
                    if in_pb { grid_pb } else { grid }
                } else if in_pb {
                    bg_pb
                } else {
                    bg
                };
                fb.buf[y as usize * W + x] = col;
            }
        }
        if let (Some(cx), Some(f)) = (cursor, freq) {
            let t = fmt_freq(Self::x_to_freq(cx, f, &mode));
            let tx = if cx > 650 { cx - 8 - gfx::text_w(&F_B14, &t) } else { cx + 8 };
            gfx::text(fb, &F_B14, tx, y0 + 18, &t, c::AMBER);
        }

        // --- Ölçek: yalnız frekans değişince ---
        if lo_hz != self.scale_lo {
            self.scale_lo = lo_hz;
            gfx::fill(fb, 0, SCALE_Y, W as i32, SCALE_H, rgb(0x0e141f));
            if let Some(lo) = lo_hz {
                let left = lo - 400 * HZ_PX;
                let mut g = (left / 5000 + 1) * 5000;
                while g < left + 800 * HZ_PX {
                    let x = ((g - left) / HZ_PX) as i32;
                    let t = format!("{}.{:03}", g / 1_000_000, (g / 1000) % 1000);
                    gfx::text_c(fb, &F_R14, x, SCALE_Y + 14, &t, c::MU);
                    g += 5000;
                }
            }
        }

        // --- Şelale: iki spektrumda bir satır ---
        self.wf_n += 1;
        if self.wf_n >= 2 {
            self.wf_n = 0;
            // Frekans değiştiyse eski satırları kaydır (sinyaller hizalı kalsın)
            if let (Some(d), Some(old)) = (freq, self.wf_dial) {
                let shift = (old as i64 - d as i64) / HZ_PX;
                if shift != 0 {
                    shift_rows(fb, shift as i32);
                    self.wf_dial = Some((old as i64 - shift * HZ_PX) as u64);
                }
            } else {
                self.wf_dial = freq;
            }
            let start = WF_Y as usize * W;
            let end = (WF_Y + WF_H - 1) as usize * W;
            fb.buf.copy_within(start..end, start + W);
            let lo = self.floor - 3.0;
            for x in 0..W {
                let v = self.wf_acc[x];
                fb.buf[start + x] = if x.abs_diff(W / 2) <= LO_HALF {
                    rgb(0x0b1018)
                } else {
                    self.pal[(((v - lo) / 45.0).clamp(0.0, 1.0) * 255.0) as usize]
                };
                self.wf_acc[x] = f32::MIN;
            }
        }
    }
}

/// Şelale satırlarını yatayda kaydırır (+ sağa)
fn shift_rows(fb: &mut Framebuffer, shift: i32) {
    let s = shift.unsigned_abs() as usize;
    for y in WF_Y..WF_Y + WF_H {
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
    fn enter(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        dsp::ACTIVE.store(true, Relaxed);
        super::clear(fb);
        self.draw_info(fb);
        self.gen = crate::qmx::generation();
        gfx::fill(fb, 0, SPEC_Y, W as i32, 480 - SPEC_Y, rgb(0x070b12));
        gfx::fill(fb, 0, WF_Y, W as i32, WF_H, 0);
    }

    fn tick(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        let g = crate::qmx::generation();
        if g != self.gen {
            self.gen = g;
            self.draw_info(fb);
        }
        if self.band_popup {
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
                    gfx::fill(fb, 0, WF_Y, W as i32, WF_H, 0);
                }
            }
        }
        let mut db = {
            let s = dsp::SPECTRUM.lock().unwrap();
            if s.seq == self.seq || s.db.len() != N {
                return;
            }
            self.seq = s.seq;
            s.db.clone()
        };
        self.frame(fb, &mut db);
    }

    fn touch(&mut self, t: Touch, fb: &mut Framebuffer, _cx: &Ctx) -> Action {
        let (freq, mode, _, _) = Self::state();
        if self.band_popup {
            if let Touch::Up(x, y) = t {
                if let Some(i) = (0..BANDS.len()).find(|&i| band_rect(i).hit(x, y)) {
                    // Şu anki bandın frekansını hatırla, seçilene geç
                    let mut mem = BAND_MEM.lock().unwrap();
                    if let Some(cur) = freq.and_then(band_of) {
                        mem[cur] = freq.unwrap();
                    }
                    let f = if mem[i] != 0 { mem[i] } else { BANDS[i].ft8 };
                    drop(mem);
                    crate::qmx::tune(f);
                }
                if y >= SPEC_Y || BAND_BTN.hit(x, y) {
                    self.band_popup = false;
                    self.note_sig.clear();
                    self.scale_lo = None;
                    self.wf_dial = None;
                    gfx::fill(fb, 0, SPEC_Y, W as i32, 480 - SPEC_Y, rgb(0x070b12));
                    gfx::fill(fb, 0, WF_Y, W as i32, WF_H, 0);
                    self.draw_info(fb);
                }
            }
            return Action::None;
        }
        let chip = |x: i32, y: i32| (0..MODES.len()).find(|&i| Rect::new(16 + i as i32 * 78, CHIPS_Y, 70, CHIP_H).hit(x, y));
        match t {
            Touch::Down(x, y) => {
                if let Some(i) = chip(x, y) {
                    self.pressed = Some(Rect::new(16 + i as i32 * 78, CHIPS_Y, 70, CHIP_H));
                    self.draw_info(fb);
                } else if BAND_BTN.hit(x, y) {
                    self.pressed = Some(BAND_BTN);
                    self.draw_info(fb);
                } else if y >= SPEC_Y && freq.is_some() {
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
                            self.band_popup = true;
                            self.draw_bands(fb);
                        } else if let Some(i) = chip(x, y) {
                            crate::qmx::set_mode(MODES[i].1);
                        }
                    }
                    self.draw_info(fb);
                    return Action::None;
                }
                if let (Some(cx), Some(d)) = (self.cursor.take(), freq) {
                    let snap = if mode.starts_with("CW") { 10 } else { 100 };
                    let f = (Self::x_to_freq(cx, d, &mode) + snap / 2) / snap * snap;
                    log::info!("Dokunarak ayar: {}", fmt_freq(f));
                    crate::qmx::tune(f);
                }
            }
        }
        Action::None
    }
}

impl Drop for Pan {
    fn drop(&mut self) {
        dsp::ACTIVE.store(false, Relaxed);
    }
}
