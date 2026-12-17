//! "A · retro tuner" teması.
//!
//! Üstte krem renkli radyo skalası: istasyonlar skala üzerinde aralıklı durur,
//! kırmızı ibre ortada sabittir. Parmakla sürükleyince skala kayar, bırakınca en
//! yakın istasyona oturur ve o çalar. Altta iki analog VU kadranı (yaylı ibre),
//! ortada kehribar saat, en altta VOL− · PLAY/STOP · VOL+ · MENU tuşları.
//!
//! Kadran yüzleri açılışta bir kez ayrı bir katmana çizilir; her karede yalnız
//! yüz kopyalanıp ibre çizilir. Skala yalnız kaydıkça yeniden çizilir.

use std::sync::atomic::Ordering::Relaxed;

use crate::radio::fonts::*;
use crate::radio::gfx::{self, blend, rgb};
use crate::lcd::{Framebuffer, H, W};
use crate::radio::state::{Command, PlayState, Shared};

pub const WOOD: u16 = rgb(0x1a120b);
const CREAM: u16 = rgb(0xe8d9b5);
const FACE: u16 = rgb(0xefe2c4);
const INK: u16 = rgb(0x5a4630);
const RED: u16 = rgb(0xc0392b);
const AMBER: u16 = rgb(0xff8a2a);
const BTN: u16 = rgb(0x3a2a1a);
const MUTED: u16 = rgb(0xa8946c);
const TUBE: u16 = rgb(0x0d0805);

// Skala
pub const DIAL_X: i32 = 20;
pub const DIAL_Y: i32 = 16;
pub const DIAL_W: i32 = 760;
pub const DIAL_H: i32 = 150;
const SPACING: f32 = 160.0;
const SCALE_Y: i32 = DIAL_Y + 104;
// Kadranlar (iki kadran aynı satır aralığında)
const M_Y: i32 = 182;
const M_W: i32 = 250;
const M_H: i32 = 204;
const M_X: [i32; 2] = [20, 530];
/// İbre açı aralığı (dikeyden, radyan) ve dönme noktası
const A_MIN: f32 = -0.87;
const A_MAX: f32 = 0.87;
const PIVOT_DY: f32 = 192.0;
const NEEDLE_R: f32 = 146.0;
/// Kadran yayının yarıçapı
const ARC_R: f32 = 132.0;
// Tuşlar
pub const BT_Y: i32 = 404;
const BT_H: i32 = 60;
pub const BUTTONS: [(i32, i32); 4] = [(20, 180), (214, 180), (408, 180), (602, 178)];

pub struct Tuner {
    /// İki kadranın yüzü (y = 0 ↔ ekranda M_Y)
    faces: Framebuffer,
    /// Skala kayması (piksel; istasyon i'nin konumu i·SPACING)
    offset: f32,
    target: f32,
    drawn_offset: f32,
    /// Sürükleme: (başlangıç x, başlangıç kayması)
    drag: Option<(i32, f32)>,
    needle: [f32; 2],
    pub dial_dirty: bool,
}

/// VU (dB) → ibre konumu 0..1. Gerçek VU kadranı gibi gerilime göre doğrusal:
/// +3 VU sağ uç, 0 VU ~%71, −20 VU ~%7
fn vu_scale(vu: f32) -> f32 {
    (10f32.powf((vu - 3.0) / 20.0)).clamp(0.0, 1.0)
}

/// VU değeri (RMS 0..1000) → ibre konumu (0 VU = −10,5 dBFS, RadyoRS'taki gibi)
fn vu_pos(raw: u16) -> f32 {
    let rms = raw as f32 / 1000.0;
    let vu = if rms > 1e-5 { 20.0 * rms.log10() + 10.5 } else { -60.0 };
    vu_scale(vu)
}

fn vu_angle(p: f32) -> f32 {
    A_MIN + (A_MAX - A_MIN) * p
}

impl Tuner {
    pub fn new() -> Self {
        let mut faces = Framebuffer::layer(M_H as usize, WOOD);
        for (k, &x) in M_X.iter().enumerate() {
            draw_face(&mut faces, x, if k == 0 { "L" } else { "R" });
        }
        Self {
            faces,
            offset: -1.0,
            target: 0.0,
            drawn_offset: f32::NAN,
            drag: None,
            needle: [0.0; 2],
            dial_dirty: true,
        }
    }

    /// Durağan kısım: ahşap zemin, kadran yüzleri, saat, istasyon adı, tuşlar
    pub fn draw_static(&mut self, b: &mut Framebuffer, shared: &Shared, clock: Option<(i32, i32)>) {
        let now = shared.now.lock().unwrap().clone();
        gfx::fill(b, 0, 0, W as i32, H as i32, WOOD);
        // Saat tüpü
        gfx::rrect(b, 290, 196, 220, 84, 10, rgb(0x3a2a1a));
        gfx::rrect(b, 293, 199, 214, 78, 8, TUBE);
        let (hh, mm) = clock.map_or(("--".to_string(), "--".to_string()), |(h, m)| (format!("{h:02}"), format!("{m:02}")));
        gfx::text_r(b, &F_D56, 388, 260, &hh, AMBER);
        gfx::text(b, &F_D56, 413, 260, &mm, AMBER);
        gfx::disc(b, 400.0, 222.0, 3.5, AMBER);
        gfx::disc(b, 400.0, 246.0, 3.5, AMBER);
        // Ses düzeyi çizgisi
        let vol = shared.volume() as i32;
        gfx::fill(b, 300, 288, 200, 4, BTN);
        gfx::fill(b, 300, 288, vol * 2, 4, AMBER);
        // İstasyon ve şarkı
        let name = if now.station.is_empty() { "EFOS Radio" } else { &now.station };
        gfx::text_c(b, &F_B24, 400, 326, &gfx::fit(&F_B24, name, 250), CREAM);
        let status = match now.state {
            PlayState::Connecting => "Connecting…".to_string(),
            PlayState::Buffering => "Buffering…".to_string(),
            PlayState::Stopped => "Stopped".to_string(),
            PlayState::Error => format!("Error: {}", now.error),
            PlayState::Playing => {
                if now.title.is_empty() {
                    format!("{} · {} kbps", now.codec.label(), now.bitrate_kbps)
                } else {
                    now.title.clone()
                }
            }
        };
        gfx::text_c(b, &F_R18, 400, 354, &gfx::fit(&F_R18, &status, 250), MUTED);
        gfx::text_c(b, &F_R14, 400, 380, &format!("{} · {} kbps · vol {}", now.codec.label(), now.bitrate_kbps, vol), rgb(0x8c7752));
        // Tuşlar
        let labels = ["VOL −", if matches!(now.state, PlayState::Stopped | PlayState::Error) { "PLAY" } else { "STOP" }, "VOL +", "MENU"];
        for ((x, w), l) in BUTTONS.iter().zip(labels) {
            gfx::rrect(b, *x, BT_Y, *w, BT_H, 10, BTN);
            gfx::text_c(b, &F_B16, x + w / 2, BT_Y + 36, l, CREAM);
        }
        self.dial_dirty = true;
        self.copy_faces(b);
    }

    fn copy_faces(&self, b: &mut Framebuffer) {
        for x in M_X {
            for r in 0..M_H as usize {
                let s = r * W + x as usize;
                let d = (M_Y as usize + r) * W + x as usize;
                b.buf[d..d + M_W as usize].copy_from_slice(&self.faces.buf[s..s + M_W as usize]);
            }
        }
    }

    /// Canlı kısımlar; değişen bölgeleri `rects` listesine ekler
    pub fn draw_dynamic(&mut self, b: &mut Framebuffer, shared: &Shared, rects: &mut Vec<(i32, i32, i32, i32)>) {
        let n = shared.stations.lock().unwrap().len().max(1);
        let idx = shared.now.lock().unwrap().index.unwrap_or(0).min(n - 1);
        if self.drag.is_none() {
            self.target = idx as f32 * SPACING;
            if self.offset < 0.0 {
                self.offset = self.target;
            }
            let d = self.target - self.offset;
            self.offset += if d.abs() < 0.5 { d } else { d * 0.22 };
        }
        if self.dial_dirty || (self.offset - self.drawn_offset).abs() > 0.3 {
            self.draw_dial(b, shared);
            self.drawn_offset = self.offset;
            self.dial_dirty = false;
            rects.push((DIAL_X, DIAL_Y, DIAL_W, DIAL_H));
        }

        // Kadranlar: yüzü kopyala, ibreyi çiz
        let raw = [shared.vu_l.load(Relaxed), shared.vu_r.load(Relaxed)];
        self.copy_faces(b);
        for k in 0..2 {
            let t = vu_pos(raw[k]);
            // VU balistiği: yükselişte hızlı, düşüşte yavaş (~300 ms)
            let rate = if t > self.needle[k] { 0.3 } else { 0.14 };
            self.needle[k] += (t - self.needle[k]) * rate;
            let a = vu_angle(self.needle[k]);
            let (cx, cy) = ((M_X[k] + M_W / 2) as f32, M_Y as f32 + PIVOT_DY);
            let (sx, sy) = (cx + a.sin() * 22.0, cy - a.cos() * 22.0);
            let (ex, ey) = (cx + a.sin() * NEEDLE_R, cy - a.cos() * NEEDLE_R);
            gfx::line_aa(b, sx, sy, ex, ey, 2.4, rgb(0x1c1c1c));
            rects.push((M_X[k], M_Y, M_W, M_H));
        }
    }

    fn draw_dial(&self, b: &mut Framebuffer, shared: &Shared) {
        let stations = shared.stations.lock().unwrap();
        gfx::rrect(b, DIAL_X, DIAL_Y, DIAL_W, DIAL_H, 12, CREAM);
        gfx::text(b, &F_B16, DIAL_X + 20, DIAL_Y + 30, "EFOS RADIO", rgb(0x7a2e1a));
        gfx::text_r(b, &F_R14, DIAL_X + DIAL_W - 20, DIAL_Y + 30, "swipe to tune", INK);
        let (l, r) = (DIAL_X + 14, DIAL_X + DIAL_W - 14);
        gfx::fill(b, l, SCALE_Y, r - l, 2, INK);
        let center = 400.0;
        // İnce bölmeler: skalayla birlikte kayar
        let step = SPACING / 8.0;
        let first = ((self.offset - center + l as f32) / step).floor() as i32;
        for k in first..first + (DIAL_W as f32 / step) as i32 + 2 {
            let x = (center + k as f32 * step - self.offset).round() as i32;
            if x < l || x >= r {
                continue;
            }
            let major = k.rem_euclid(8) == 0;
            let h = if major { 16 } else if k.rem_euclid(4) == 0 { 10 } else { 6 };
            gfx::fill(b, x, SCALE_Y - h, if major { 2 } else { 1 }, h, INK);
        }
        // İstasyon adları
        for (i, st) in stations.iter().enumerate() {
            let x = center + i as f32 * SPACING - self.offset;
            if x < (l - 80) as f32 || x > (r + 80) as f32 {
                continue;
            }
            let name = gfx::fit(&F_B14, &st.name, SPACING as i32 - 14);
            let w = gfx::text_w(&F_B14, &name);
            let tx = (x as i32 - w / 2).clamp(l, r - w);
            gfx::text(b, &F_B14, tx, SCALE_Y + 26, &name, INK);
            if (l as f32..r as f32).contains(&x) {
                gfx::text_c(b, &F_B14, x as i32, SCALE_Y - 24, &format!("{}", i + 1), rgb(0x7a2e1a));
            }
        }
        // Kırmızı ibre (sabit, ortada)
        let (ny0, nh) = (DIAL_Y + 42, SCALE_Y + 8 - (DIAL_Y + 42));
        gfx::fill(b, center as i32 - 3, ny0, 6, nh, RED);
        gfx::fill(b, center as i32 - 1, ny0, 2, nh, blend(RED, rgb(0xffffff), 90));
    }

    // ---------------------------------------------------------- dokunma

    pub fn in_dial(y: i32) -> bool {
        (DIAL_Y..DIAL_Y + DIAL_H + 10).contains(&y)
    }

    pub fn drag_start(&mut self, x: i32) {
        self.drag = Some((x, self.offset));
    }

    pub fn drag_move(&mut self, x: i32, n: usize) {
        if let Some((x0, o0)) = self.drag {
            let max = (n.max(1) - 1) as f32 * SPACING;
            self.offset = (o0 - (x - x0) as f32).clamp(-SPACING * 0.4, max + SPACING * 0.4);
        }
    }

    /// Bırakınca en yakın istasyon; farklıysa onu çal
    pub fn drag_end(&mut self, n: usize, cur: Option<usize>) -> Option<Command> {
        self.drag.take()?;
        let i = ((self.offset / SPACING).round().max(0.0) as usize).min(n.max(1) - 1);
        self.target = i as f32 * SPACING;
        (cur != Some(i) && n > 0).then_some(Command::Play(i))
    }

    pub fn tap(&self, x: i32, y: i32) -> Option<Option<Command>> {
        if y < BT_Y - 6 {
            return None;
        }
        let k = BUTTONS.iter().position(|(bx, bw)| x >= *bx && x < bx + bw)?;
        Some(match k {
            0 => Some(Command::VolumeDelta(-5)),
            1 => Some(Command::Toggle),
            2 => Some(Command::VolumeDelta(5)),
            _ => None, // MENU: pencereyi arayüz açar
        })
    }
}

/// Kadran yüzü: krem zemin, −20..+3 ölçeği, kırmızı bölge, yazılar
fn draw_face(f: &mut Framebuffer, x: i32, label: &str) {
    gfx::rrect(f, x, 0, M_W, M_H, 12, FACE);
    let (cx, cy) = ((x + M_W / 2) as f32, PIVOT_DY);
    let r = ARC_R;
    let zero = vu_angle(vu_scale(0.0));
    gfx::arc_aa(f, cx, cy, r, 1.6, A_MIN, A_MAX, INK);
    gfx::arc_aa(f, cx, cy, r + 5.0, 7.0, zero, A_MAX, RED);
    for (vu, txt) in [(-20, "20"), (-10, "10"), (-7, "7"), (-5, "5"), (-3, "3"), (-1, "1"), (0, "0"), (1, "1"), (2, "2"), (3, "3")] {
        let a = vu_angle(vu_scale(vu as f32));
        let (s, c) = (a.sin(), a.cos());
        let col = if vu > 0 { RED } else { INK };
        gfx::line_aa(f, cx + s * (r - 10.0), cy - c * (r - 10.0), cx + s * r, cy - c * r, 1.6, col);
        let (tx, ty) = (cx + s * (r - 22.0), cy - c * (r - 22.0));
        gfx::text_c(f, &F_B12, tx as i32, ty as i32 + 5, txt, col);
    }
    gfx::text_c(f, &F_B16, cx as i32, 136, "VU", INK);
    gfx::text(f, &F_B14, x + 16, M_H - 14, label, INK);
    // İbre göbeği
    gfx::rrect(f, x + M_W / 2 - 36, M_H - 22, 72, 22, 8, rgb(0x2a1f14));
}
