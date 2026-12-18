//! EFOS Radio ekranı ("Deck + şarkı yazısı", B tasarımı).
//!
//! Üstte kehribar dot-matrix bant: istasyon adı (sığmazsa kayar, çalmıyorsa
//! durum da yazar). Solda baş harfli renkli rozet, yanında NOW PLAYING: şarkı,
//! sanatçı, biçim. Altta ince 60 bölmeli stereo LED VU, ses kaydırıcısı ve
//! ◀◀ · ▶/❚❚ · ▶▶ · ☰ saat tuşları.

use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use crate::radio::fonts::*;
use crate::radio::gfx::{self, blend, rgb};
use crate::lcd::{Framebuffer, H, W};
use crate::radio::state::{Command, PlayState, Shared};

pub const BG: u16 = rgb(0x0a0a0c);
const PANEL: u16 = rgb(0x1a1d24);
const PANEL2: u16 = rgb(0x262b35);
const TEXT: u16 = rgb(0xf1f3f6);
const MUTED: u16 = rgb(0x8a93a3);
const AMBER: u16 = rgb(0xffb02e);
const BAND_BG: u16 = rgb(0x140b02);
const DOT_OFF: u16 = rgb(0x2b1a05);
const GREEN: u16 = rgb(0x22e06b);
const YELLOW: u16 = rgb(0xffd23f);
const RED: u16 = rgb(0xff3b3b);

// Dot-matrix bant
const BAND_X: i32 = 16;
const BAND_Y: i32 = 16;
const BAND_W: i32 = 768;
const BAND_H: i32 = 74;
const PITCH: i32 = 7; // 10 satır (şapkalar dahil) 74 piksele sığsın
const COLS: usize = (BAND_W / PITCH) as usize; // 96
const DOT: usize = PITCH as usize;
/// Kayma hızı (nokta/s) ve tekrar arasındaki boşluk (nokta)
const SPEED: f32 = 16.0;
const GAP: usize = 18;
// Rozet paneli ve şarkı yazısı
const LOGO_X: i32 = 16;
const LOGO_Y: i32 = 100;
const LOGO_PANEL: i32 = 184;
const INFO_X: i32 = 224;
const INFO_W: i32 = 560;
// İnce LED VU
const VU_X: i32 = 44;
const VU_Y: [i32; 2] = [300, 322];
const VU_H: i32 = 14;
const SEGS: usize = 60;
const SEG_STEP: i32 = 12;
const SEG_W: i32 = 10;
/// Ölçek (VU dB): −40 … +3, 0 VU = −10,5 dBFS RMS
const DB_LO: f32 = -40.0;
const DB_HI: f32 = 3.0;
// Ses kaydırıcısı
pub const VOL_Y: i32 = 356;
pub const VOL_X0: i32 = 330;
pub const VOL_X1: i32 = 720;
// Tuşlar
pub const BT_Y: i32 = 380;
/// EFOS ana ekranına dönüş tuşu (VU ile alt tuşlar arasında, solda)
pub const HOME: (i32, i32, i32, i32) = (16, 341, 116, 32);
const BT_H: i32 = 84;
pub const BUTTONS: [(i32, i32); 4] = [(16, 180), (212, 180), (408, 180), (604, 180)];

fn seg_db(i: usize) -> f32 {
    DB_LO + (DB_HI - DB_LO) * (i as f32 + 1.0) / SEGS as f32
}

fn seg_color(i: usize) -> u16 {
    let db = seg_db(i);
    if db > 0.0 {
        RED
    } else if db > -6.0 {
        YELLOW
    } else {
        GREEN
    }
}

pub struct Deck {
    /// Bant metni ve noktaları: (metin, genişlik, yükseklik, kaplama)
    band: (String, usize, usize, Vec<u8>),
    band_t0: Instant,
    band_drawn: i64,
    dot: [u8; DOT * DOT],
    level: [f32; 2],
    peak: [f32; 2],
    peak_t: [Instant; 2],
}

impl Deck {
    pub fn new() -> Self {
        // Hücrede yumuşak kenarlı yuvarlak nokta
        let mut dot = [0u8; DOT * DOT];
        let c = DOT as f32 / 2.0;
        for (i, d) in dot.iter_mut().enumerate() {
            let (x, y) = ((i % DOT) as f32 + 0.5 - c, (i / DOT) as f32 + 0.5 - c);
            let cov = (c - 0.8 - (x * x + y * y).sqrt() + 0.5).clamp(0.0, 1.0);
            *d = (cov * 255.0) as u8;
        }
        Self {
            band: (String::new(), 0, 0, Vec::new()),
            band_t0: Instant::now(),
            band_drawn: -1,
            dot,
            level: [0.0; 2],
            peak: [0.0; 2],
            peak_t: [Instant::now(); 2],
        }
    }

    /// Durağan kısım: zemin, rozet, şarkı yazısı, kaydırıcı, tuşlar
    pub fn draw_static(&mut self, b: &mut Framebuffer, shared: &Shared, clock: Option<(i32, i32)>) {
        self.draw_static_inner(b, shared, clock);
        let (hx, hy, hw, hh) = HOME;
        crate::gfx::rrect(b, hx, hy, hw, hh, 9, PANEL2);
        crate::icons::draw(b, crate::icons::Icon::Home, hx + 14, hy + 6, 20, TEXT, 2.0);
        crate::gfx::text(b, &crate::fonts::F_B16, hx + 44, hy + 22, "Home", TEXT);
    }

    fn draw_static_inner(&mut self, b: &mut Framebuffer, shared: &Shared, clock: Option<(i32, i32)>) {
        let now = shared.now.lock().unwrap().clone();
        gfx::fill(b, 0, 0, W as i32, H as i32, BG);

        // --- Rozet: baş harfler; rengi istasyon adresinden (her istasyonun kendi rengi) ---
        gfx::rrect(b, LOGO_X, LOGO_Y, LOGO_PANEL, LOGO_PANEL, 14, PANEL);
        let key = if now.url.is_empty() { 0 } else { crate::radio::station_key(&now.url) };
        let c = hsv((key % 360) as f32, 0.75, 0.9);
        let (cx, cy) = ((LOGO_X + LOGO_PANEL / 2) as f32, (LOGO_Y + LOGO_PANEL / 2) as f32);
        gfx::disc(b, cx, cy, 62.0, c);
        let ini: String = now
            .station
            .split_whitespace()
            .filter_map(|w| w.chars().next())
            .take(3)
            .collect::<String>()
            .to_uppercase();
        let ini = if ini.is_empty() { "R".to_string() } else { ini };
        gfx::text_c(b, &F_B30, cx as i32, cy as i32 + 11, &ini, rgb(0xffffff));

        // --- Çalan şarkı ---
        let (artist, song) = match now.title.split_once(" - ") {
            Some((a, s)) => (a.trim().to_string(), s.trim().to_string()),
            None => (now.title.trim().to_string(), String::new()),
        };
        gfx::text(b, &F_B12, INFO_X, 134, "NOW PLAYING", AMBER);
        if artist.is_empty() {
            let msg = if matches!(now.state, PlayState::Playing) { "No song information from this station" } else { "—" };
            gfx::text(b, &F_R18, INFO_X, 182, msg, MUTED);
        } else if song.is_empty() {
            gfx::text(b, &F_B30, INFO_X, 182, &gfx::fit(&F_B30, &artist, INFO_W), TEXT);
        } else {
            gfx::text(b, &F_B30, INFO_X, 182, &gfx::fit(&F_B30, &song, INFO_W), TEXT);
            gfx::text(b, &F_R22, INFO_X, 220, &gfx::fit(&F_R22, &artist, INFO_W), rgb(0xc9ced8));
        }
        if matches!(now.state, PlayState::Playing) && now.sample_rate > 0 {
            let fmt = format!(
                "{} · {} kbps · {:.1} kHz",
                now.codec.label(),
                now.bitrate_kbps,
                now.sample_rate as f32 / 1000.0
            );
            gfx::text(b, &F_R14, INFO_X, 262, &fmt, MUTED);
        }

        // --- VU yazıları ---
        for (k, y) in VU_Y.iter().enumerate() {
            gfx::text_c(b, &F_B12, VU_X - 18, y + VU_H / 2 + 5, if k == 0 { "L" } else { "R" }, MUTED);
        }

        // --- Ses ---
        let vol = shared.volume() as i32;
        gfx::text(b, &F_B14, VOL_X0 - 50, VOL_Y + 6, "VOL", MUTED);
        gfx::rrect(b, VOL_X0, VOL_Y - 4, VOL_X1 - VOL_X0, 8, 4, PANEL2);
        let vx = VOL_X0 + (VOL_X1 - VOL_X0) * vol / 100;
        gfx::rrect(b, VOL_X0, VOL_Y - 4, (vx - VOL_X0).max(8), 8, 4, AMBER);
        gfx::rrect(b, vx - 11, VOL_Y - 11, 22, 22, 11, TEXT);
        gfx::text_r(b, &F_B16, 784, VOL_Y + 6, &format!("{vol}"), TEXT);

        // --- Tuşlar ---
        let cy = BT_Y + BT_H / 2;
        for (k, &(x, w)) in BUTTONS.iter().enumerate() {
            gfx::rrect(b, x, BT_Y, w, BT_H, 12, if k == 1 { AMBER } else { PANEL });
        }
        let cx = BUTTONS[0].0 + BUTTONS[0].1 / 2;
        gfx::tri(b, [(cx - 2, cy), (cx + 14, cy - 11), (cx + 14, cy + 11)], TEXT);
        gfx::tri(b, [(cx - 18, cy), (cx - 2, cy - 11), (cx - 2, cy + 11)], TEXT);
        let cx = BUTTONS[2].0 + BUTTONS[2].1 / 2;
        gfx::tri(b, [(cx + 2, cy), (cx - 14, cy - 11), (cx - 14, cy + 11)], TEXT);
        gfx::tri(b, [(cx + 18, cy), (cx + 2, cy - 11), (cx + 2, cy + 11)], TEXT);
        let cx = BUTTONS[1].0 + BUTTONS[1].1 / 2;
        if matches!(now.state, PlayState::Stopped | PlayState::Error) {
            gfx::tri(b, [(cx - 9, cy - 15), (cx - 9, cy + 15), (cx + 15, cy)], BAND_BG);
        } else {
            gfx::fill(b, cx - 11, cy - 14, 8, 28, BAND_BG);
            gfx::fill(b, cx + 3, cy - 14, 8, 28, BAND_BG);
        }
        let mx = BUTTONS[3].0 + 40;
        for i in 0..3 {
            gfx::fill(b, mx, cy - 10 + i * 9, 26, 3, TEXT);
        }
        let clk = clock.map_or("--:--".to_string(), |(h, m)| format!("{h:02}:{m:02}"));
        gfx::text(b, &F_B24, mx + 42, cy + 9, &clk, TEXT);

        self.band_drawn = -1;
    }

    /// Bant metni: istasyon adı; çalmıyorsa durumu da
    fn message(shared: &Shared) -> String {
        let n = shared.now.lock().unwrap();
        let name = if n.station.is_empty() { "EFOS Radio" } else { n.station.as_str() };
        let tail = match n.state {
            PlayState::Connecting => "connecting…".to_string(),
            PlayState::Buffering => "buffering…".to_string(),
            PlayState::Stopped => "stopped".to_string(),
            PlayState::Error => format!("error: {}", n.error),
            PlayState::Playing => String::new(),
        };
        // Büyük harf: 5×7 noktada küçük harfler sıkışık görünüyor
        let s = if tail.is_empty() { name.to_string() } else { format!("{name}  ·  {tail}") };
        s.to_uppercase()
    }

    /// Canlı kısımlar; değişen bölgeleri `rects`e ekler
    pub fn draw_dynamic(&mut self, b: &mut Framebuffer, shared: &Shared, rects: &mut Vec<(i32, i32, i32, i32)>) {
        // --- Bant ---
        let msg = Self::message(shared);
        if msg != self.band.0 {
            let (w, h, cov) = crate::radio::dotfont::raster(&msg);
            self.band = (msg, w, h, cov);
            self.band_t0 = Instant::now();
            self.band_drawn = -1;
        }
        let w = self.band.1;
        let scroll = w > COLS;
        let pos = if scroll {
            (self.band_t0.elapsed().as_secs_f32() * SPEED) as i64 % (w + GAP) as i64
        } else {
            0
        };
        if pos != self.band_drawn {
            self.band_drawn = pos;
            self.draw_band(b, pos as usize, scroll);
            rects.push((BAND_X, BAND_Y, BAND_W, BAND_H));
        }

        // --- LED VU ---
        let raw = [shared.vu_l.load(Relaxed), shared.vu_r.load(Relaxed)];
        for k in 0..2 {
            let rms = raw[k] as f32 / 1000.0;
            let db = if rms > 1e-5 { 20.0 * rms.log10() + 10.5 } else { -60.0 };
            let x = ((db - DB_LO) / (DB_HI - DB_LO)).clamp(0.0, 1.0);
            // Hızlı yüksel, ~20 dB/s düş
            self.level[k] = if x > self.level[k] { x } else { (self.level[k] - 0.016).max(x) };
            if self.level[k] >= self.peak[k] {
                self.peak[k] = self.level[k];
                self.peak_t[k] = Instant::now();
            } else if self.peak_t[k].elapsed() > Duration::from_millis(1200) {
                self.peak[k] = (self.peak[k] - 0.012).max(self.level[k]);
            }
            let lit = (self.level[k] * SEGS as f32).round() as usize;
            let pk = ((self.peak[k] * SEGS as f32).round() as usize).clamp(1, SEGS) - 1;
            let y = VU_Y[k];
            for i in 0..SEGS {
                let c = seg_color(i);
                let on = i < lit || (i == pk && self.peak[k] > 0.03);
                let col = if on { c } else { blend(BG, c, 34) };
                gfx::fill(b, VU_X + i as i32 * SEG_STEP, y, SEG_W, VU_H, col);
            }
            rects.push((VU_X, y, SEGS as i32 * SEG_STEP, VU_H));
        }
    }

    fn draw_band(&self, b: &mut Framebuffer, pos: usize, scroll: bool) {
        gfx::rrect(b, BAND_X, BAND_Y, BAND_W, BAND_H, 8, BAND_BG);
        let (_, w, h, cov) = &self.band;
        let (w, h) = (*w, *h);
        let rows = h.min((BAND_H / PITCH) as usize);
        let y0 = BAND_Y + (BAND_H - rows as i32 * PITCH) / 2;
        // Sığıyorsa ortala
        let shift = if scroll { 0 } else { (COLS - w) / 2 };
        let period = w + GAP;
        for c in 0..COLS {
            let src: Option<usize> = if scroll {
                let s = (pos + c) % period;
                (s < w).then_some(s)
            } else {
                c.checked_sub(shift).filter(|&s| s < w)
            };
            let x0 = BAND_X + c as i32 * PITCH;
            for r in 0..rows {
                let v = src.map_or(0, |s| cov[r * w + s]);
                let col = if v >= 7 {
                    AMBER
                } else if v >= 3 {
                    blend(DOT_OFF, AMBER, 110)
                } else {
                    DOT_OFF
                };
                let yy = y0 + r as i32 * PITCH;
                for (i, &a) in self.dot.iter().enumerate() {
                    if a == 0 {
                        continue;
                    }
                    let (px, py) = (x0 + (i % DOT) as i32, yy + (i / DOT) as i32);
                    let o = py as usize * W + px as usize;
                    b.buf[o] = blend(BAND_BG, col, a as u32);
                }
            }
        }
    }

    // ---------------------------------------------------------- dokunma

    pub fn on_volume(x: i32, y: i32) -> bool {
        (VOL_Y - 26..VOL_Y + 26).contains(&y) && (VOL_X0 - 24..=VOL_X1 + 24).contains(&x)
    }

    pub fn volume_at(x: i32) -> u8 {
        ((x - VOL_X0) * 100 / (VOL_X1 - VOL_X0)).clamp(0, 100) as u8
    }

    /// Tuşa dokunma: Some(Some(komut)), MENU için Some(None), tuş dışı None
    pub fn tap(x: i32, y: i32) -> Option<Option<Command>> {
        if y < BT_Y - 6 {
            return None;
        }
        let k = BUTTONS.iter().position(|(bx, bw)| x >= *bx && x < bx + bw)?;
        Some(match k {
            0 => Some(Command::Prev),
            1 => Some(Command::Toggle),
            2 => Some(Command::Next),
            _ => None,
        })
    }
}

/// HSV → RGB565 (h 0..360, s ve v 0..1)
fn hsv(h: f32, s: f32, v: f32) -> u16 {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to = |u: f32| ((u + m) * 255.0) as u32;
    rgb(to(r) << 16 | to(g) << 8 | to(b))
}
