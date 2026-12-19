//! Meters: QMX'ten CAT ile okunan frekans, mod, S-metre ve gönderme ölçümleri.
//! Yalnız okur; telsizi göndermeye geçirmez.

use std::time::{Duration, Instant};

use super::{c, App, Ctx, Rect, Strip, HEADER};
use crate::fonts::*;
use crate::gfx;
use crate::lcd::Framebuffer;
use crate::qmx;

const FREQ: Rect = Rect::new(12, HEADER + 12, 776, 124);
const SM: Rect = Rect::new(12, HEADER + 148, 776, 126);
const TXC: Rect = Rect::new(12, HEADER + 286, 776, 138);

/// QMX'in SM yanıtı dB gibi davranıyor (S birimi 6 dB varsayıldı). S9'un ham
/// karşılığı QMX'in kendi ekranındaki çubukla karşılaştırılarak tahmin edildi
/// (20 m gürültüde ham 54-60 ≈ S6-S7); kesin kalibrasyon değil.
const SM_S9: f32 = 73.0;
const SM_DB_PER_S: f32 = 6.0;
/// S-metre çubuğunun parça sayısı
const SEGS: i32 = 50;

/// Ham SM → çubuk konumu 0..1 (S9 = 0.6, S9+40 = 1)
fn sm_pos(raw: f32) -> f32 {
    if raw <= SM_S9 {
        let s = 9.0 + (raw - SM_S9) / SM_DB_PER_S;
        (s.max(0.0) / 9.0 * 0.6).clamp(0.0, 0.6)
    } else {
        0.6 + 0.4 * ((raw - SM_S9) / 40.0).min(1.0)
    }
}

pub struct Meters {
    strip: Strip,
    gen: u32,
    /// Ekranda gösterilen S değeri (yumuşatılmış)
    sm_shown: f32,
    last_draw: Instant,
    /// Üç kartın son çizilen içeriği: aynıysa yeniden çizilmez
    shown: [String; 3],
}

impl Meters {
    pub fn new() -> Self {
        Self {
            strip: Strip::new(HEADER, (480 - HEADER) as usize),
            gen: u32::MAX,
            sm_shown: 0.0,
            last_draw: Instant::now(),
            shown: Default::default(),
        }
    }

    fn draw(&mut self, fb: &mut Framebuffer) {
        let st = qmx::state();
        let sm = st.smeter.map(|v| sm_pos(v as f32)).unwrap_or(0.0);
        self.sm_shown = if sm > self.sm_shown { sm } else { self.sm_shown * 0.7 + sm * 0.3 };
        let smv = self.sm_shown;
        // Her kart yalnız içeriği değişince çizilir (tam ekran çizimi pahalı)
        let sigs = [
            format!("{} {:?} {}", st.connected, st.freq, st.mode),
            format!("{} {:?} {}", st.connected, st.smeter, (smv * SEGS as f32).round() as i32),
            format!("{} {} {:?} {:?}", st.connected, st.tx, st.power.filter(|_| st.tx), st.swr.filter(|_| st.tx)),
        ];
        let dirty: [bool; 3] = std::array::from_fn(|i| sigs[i] != self.shown[i]);
        self.shown = sigs;
        let r = |r: Rect, o: i32| Rect::new(r.x, r.y + o, r.w, r.h);

        if dirty[0] {
            self.strip.rows(fb, FREQ.y, FREQ.h, |f, o| {
            // --- Frekans ---
            super::card(f, r(FREQ, o), "FREQUENCY");
            if !st.connected {
                gfx::text(f, &F_B22, FREQ.x + 20, FREQ.y + 70 + o, "QMX not connected", c::AMBER);
                gfx::text(f, &F_R16, FREQ.x + 20, FREQ.y + 100 + o,
                    "Plug the QMX into the USB hub. If it was plugged in while EFOS restarted, switch the QMX off and on.", c::MU);
            } else {
                let txt = match st.freq {
                    Some(hz) => format!("{}.{:03}.{:03}", hz / 1_000_000, hz / 1000 % 1000, hz % 1000),
                    None => "-".into(),
                };
                let x = gfx::text(f, &F_N64, FREQ.x + 20, FREQ.y + 104 + o, &txt, c::TX);
                gfx::text(f, &F_R22, x + 12, FREQ.y + 104 + o, "MHz", c::MU);
                if !st.mode.is_empty() {
                    let w = gfx::text_w(&F_B22, &st.mode) + 36;
                    let (px, py) = (FREQ.x + FREQ.w - w - 20, FREQ.y + 52 + o);
                    gfx::rrect(f, px, py, w, 44, 22, c::CARD2);
                    gfx::text_c(f, &F_B22, px + w / 2, py + 31, &st.mode, c::BLUE);
                }
                if let Some(band) = crate::dx::band(st.freq.unwrap_or(0) as f64 / 1000.0) {
                    gfx::text_r(f, &F_R16, FREQ.x + FREQ.w - 20, FREQ.y + 24 + o, &format!("{band} m"), c::MU);
                }
            }

            });
        }
        if dirty[1] {
            self.strip.rows(fb, SM.y, SM.h, |f, o| {
            // --- S-metre ---
            super::card(f, r(SM, o), "SIGNAL");
            let (bx, by, bw, bh) = (SM.x + 20, SM.y + 56 + o, SM.w - 200, 26);
            // Ölçek: S1..S9 çubuğun %60'ı, +10..+40 kalan %40'ı
            let segs = SEGS;
            let sw = bw / segs;
            let lit = (smv * segs as f32).round() as i32;
            for s in 0..segs {
                let on = s < lit && st.connected;
                let col = match (on, s >= segs * 6 / 10) {
                    (false, _) => c::CARD2,
                    (true, false) => c::GREEN,
                    (true, true) => c::RED,
                };
                gfx::fill(f, bx + s * sw, by, sw - 2, bh, col);
            }
            for (i, l) in ["1", "3", "5", "7", "9", "+20", "+40"].iter().enumerate() {
                let p = if i < 5 { (i as f32 * 2.0 + 1.0) / 9.0 * 0.6 } else { 0.6 + 0.4 * ((i - 4) as f32 / 2.0) };
                let x = bx + (p * bw as f32) as i32;
                gfx::text_c(f, &F_R14, x.min(bx + bw - 14), by + bh + 22, l, c::MU);
            }
            let (big, small) = match (st.connected, st.smeter) {
                (true, Some(v)) => (s_units(sm_pos(v as f32)), format!("raw {v}")),
                _ => ("-".to_string(), String::new()),
            };
            gfx::text_c(f, &F_B28, SM.x + SM.w - 90, SM.y + 76 + o, &big, c::TX);
            gfx::text_c(f, &F_R14, SM.x + SM.w - 90, SM.y + 104 + o, &small, c::DIM);

            });
        }
        if dirty[2] {
            self.strip.rows(fb, TXC.y, TXC.h, |f, o| {
            // --- Gönderme ---
            super::card(f, r(TXC, o), "TRANSMIT");
            let (label, col) = if st.tx { ("TX", c::RED) } else { ("RX", c::GREEN) };
            gfx::rrect(f, TXC.x + TXC.w - 96, TXC.y + 12 + o, 76, 34, 17, if st.connected { col } else { c::CARD2 });
            gfx::text_c(f, &F_B18, TXC.x + TXC.w - 58, TXC.y + 36 + o, label, c::BG);
            let pw = if st.tx { st.power } else { None };
            let sw_ = if st.tx { st.swr } else { None };
            bar(f, TXC.x + 20, TXC.y + 64 + o, "POWER", pw.map(|p| p / 10.0), &pw.map_or("-".into(), |p| format!("{p:.1} W")), c::AMBER);
            bar(f, TXC.x + 20, TXC.y + 108 + o, "SWR", sw_.map(|s| (s - 1.0) / 2.0), &sw_.map_or("-".into(), |s| format!("{s:.1}")),
                if sw_.unwrap_or(1.0) > 2.0 { c::RED } else { c::GREEN });
            if !st.tx {
                gfx::text_r(f, &F_R14, TXC.x + TXC.w - 116, TXC.y + 36 + o, "power and SWR appear while the QMX transmits", c::DIM);
            }
            });
        }
    }
}

fn bar(f: &mut Framebuffer, x: i32, y: i32, label: &str, v: Option<f32>, txt: &str, col: u16) {
    gfx::text(f, &F_B14, x, y + 16, label, c::MU);
    let (bx, bw) = (x + 90, 440);
    gfx::rrect(f, bx, y, bw, 22, 6, c::CARD2);
    if let Some(v) = v {
        let w = (v.clamp(0.0, 1.0) * bw as f32) as i32;
        if w > 6 {
            gfx::rrect(f, bx, y, w, 22, 6, col);
        }
    }
    gfx::text(f, &F_B18, bx + bw + 20, y + 18, txt, c::TX);
}

/// 0..1 (S9+40 = 1, S9 = 0.6) → "S7", "S9+20"
fn s_units(p: f32) -> String {
    let p = p.clamp(0.0, 1.0);
    if p <= 0.6 {
        format!("S{}", ((p / 0.6) * 9.0).round().max(0.0) as i32)
    } else {
        format!("S9+{}", (((p - 0.6) / 0.4) * 40.0 / 10.0).round() as i32 * 10)
    }
}

impl App for Meters {
    fn enter(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        qmx::set_fast(true);
        super::clear(fb);
        self.draw(fb);
    }

    fn tick(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        // QMX saniyede 10-15 yanıt verir; her birinde çizmek işlemci 0'ı dolduruyordu.
        // En çok saniyede 5 kez çiz (S-metre sönümü için değişiklik olmasa da bak)
        let g = qmx::generation();
        if self.last_draw.elapsed() >= Duration::from_millis(200) && (g != self.gen || self.sm_shown > 0.001) {
            self.gen = g;
            self.last_draw = Instant::now();
            self.draw(fb);
        }
    }
}

impl Drop for Meters {
    fn drop(&mut self) {
        qmx::set_fast(false);
    }
}
