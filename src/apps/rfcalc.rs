//! RF Calc: LC rezonansı, SWR, güç dönüşümü, anten boyları, koaksiyel kaybı.
//!
//! Solda hesap seçimi, ortada alanlar ve sonuçlar, sağda sayı tuş takımı.
//! Bir alana dokunup değer girilir; diğer alanlar ve sonuçlar hemen hesaplanır.

use super::{c, App, Action, Ctx, Rect, Strip, Touch, HEADER};
use crate::fonts::*;
use crate::gfx;
use crate::lcd::Framebuffer;

use std::f64::consts::PI;

const TABS: [&str; 5] = ["LC resonance", "SWR", "Power", "Antenna", "Coax loss"];
const KEYS: [[&str; 4]; 4] = [["7", "8", "9", "DEL"], ["4", "5", "6", "C"], ["1", "2", "3", "+/-"], ["0", "", ".", ""]];

const FX: i32 = 200;
const FW: i32 = 324;
const FY: i32 = HEADER + 14;
const FH: i32 = 56;
const FSTEP: i32 = 64;
const KX: i32 = 540;
const KW: i32 = 56;
const KH: i32 = 70;
const KGAP: i32 = 6;

/// Koaksiyel kablolar: (ad, k1, k2) → dB/100 m ≈ k1·√f + k2·f (f MHz). Yaklaşık katalog değerleri.
const CABLES: [(&str, f64, f64); 6] = [
    ("RG-58", 1.434, 0.0066),
    ("RG-8X", 1.041, 0.0009),
    ("H-155", 1.100, 0.0019),
    ("RG-213", 0.606, 0.0084),
    ("Aircell 7", 0.574, 0.0086),
    ("LMR-400", 0.410, 0.0001),
];

fn tab_rect(i: usize) -> Rect {
    Rect::new(16, FY + i as i32 * 80, 168, 70)
}
fn field_rect(i: usize) -> Rect {
    Rect::new(FX, FY + i as i32 * FSTEP, FW, FH)
}
fn key_rect(r: usize, col: usize) -> Rect {
    let w = if r == 3 && col == 0 { KW * 2 + KGAP } else { KW };
    Rect::new(KX + col as i32 * (KW + KGAP), FY + r as i32 * (KH + KGAP), w, KH)
}

/// 4 anlamlı basamak, gereksiz sıfırlar atılmış
pub fn num(v: f64) -> String {
    if !v.is_finite() {
        return "–".into();
    }
    let a = v.abs();
    let dec = if a >= 1000.0 {
        0
    } else if a >= 100.0 {
        1
    } else if a >= 10.0 {
        2
    } else if a >= 1.0 {
        3
    } else {
        4
    };
    let s = format!("{v:.dec$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

struct Field {
    label: &'static str,
    unit: &'static str,
    text: String,
}

impl Field {
    fn new(label: &'static str, unit: &'static str, v: &str) -> Self {
        Self { label, unit, text: v.into() }
    }
    fn val(&self) -> Option<f64> {
        self.text.parse::<f64>().ok().filter(|v| v.is_finite())
    }
}

pub struct RfCalc {
    strip: Strip,
    tab: usize,
    fields: Vec<Field>,
    sel: usize,
    /// Kullanıcının en son düzenlediği iki alan (LC'de üçüncüsü hesaplanır)
    edited: [usize; 2],
    cable: usize,
    pressed: Option<(u8, usize, usize)>,
    /// Alan seçilince ilk tuş eski değeri siler
    fresh: bool,
}

impl RfCalc {
    pub fn new() -> Self {
        let mut s = Self {
            strip: Strip::new(HEADER, (480 - HEADER) as usize),
            tab: 0,
            fields: Vec::new(),
            sel: 0,
            edited: [0, 1],
            cable: 0,
            pressed: None,
            fresh: true,
        };
        s.set_tab(0);
        s
    }

    fn set_tab(&mut self, t: usize) {
        self.tab = t;
        self.fields = match t {
            0 => vec![Field::new("Inductance L", "uH", "10"), Field::new("Capacitance C", "pF", "100"), Field::new("Frequency f", "MHz", "")],
            1 => vec![Field::new("SWR", ":1", "1.5"), Field::new("Forward power", "W", "100"), Field::new("Reflected power", "W", "")],
            2 => vec![Field::new("Power", "W", "100"), Field::new("Power", "dBm", ""), Field::new("Power", "dBW", ""), Field::new("Voltage (50 ohm)", "Vrms", "")],
            3 => vec![Field::new("Frequency", "MHz", "14.2")],
            _ => vec![Field::new("Frequency", "MHz", "14.2"), Field::new("Cable length", "m", "20"), Field::new("Power in", "W", "100")],
        };
        self.sel = 0;
        self.edited = [0, 1];
        self.fresh = true;
        self.solve(0);
    }

    /// `src` alanı değişti: bağlı alanları güncelle
    fn solve(&mut self, src: usize) {
        let v: Vec<Option<f64>> = self.fields.iter().map(|f| f.val()).collect();
        let set = |fields: &mut Vec<Field>, i: usize, x: f64| fields[i].text = num(x);
        match self.tab {
            0 => {
                if self.edited[1] != src {
                    self.edited = [self.edited[1], src];
                }
                // Son düzenlenmeyen alan hesaplanır
                let out = (0..3).find(|i| !self.edited.contains(i)).unwrap_or(2);
                let (l, c, f) = (v[0].map(|x| x * 1e-6), v[1].map(|x| x * 1e-12), v[2].map(|x| x * 1e6));
                let w2 = |f: f64| (2.0 * PI * f).powi(2);
                match out {
                    2 => if let (Some(l), Some(c)) = (l, c) { if l > 0.0 && c > 0.0 { set(&mut self.fields, 2, 1.0 / (2.0 * PI * (l * c).sqrt()) / 1e6) } },
                    1 => if let (Some(l), Some(f)) = (l, f) { if l > 0.0 && f > 0.0 { set(&mut self.fields, 1, 1.0 / (w2(f) * l) * 1e12) } },
                    _ => if let (Some(c), Some(f)) = (c, f) { if c > 0.0 && f > 0.0 { set(&mut self.fields, 0, 1.0 / (w2(f) * c) * 1e6) } },
                }
            }
            1 => {
                if src == 2 {
                    if let (Some(fw), Some(rf)) = (v[1], v[2]) {
                        if fw > 0.0 && rf >= 0.0 && rf < fw {
                            let g = (rf / fw).sqrt();
                            set(&mut self.fields, 0, (1.0 + g) / (1.0 - g));
                        }
                    }
                } else if let (Some(s), Some(fw)) = (v[0], v[1]) {
                    if s >= 1.0 {
                        let g = (s - 1.0) / (s + 1.0);
                        set(&mut self.fields, 2, fw * g * g);
                    }
                }
            }
            2 => {
                let w = match (src, v[src]) {
                    (0, Some(x)) => Some(x),
                    (1, Some(x)) => Some(10f64.powf((x - 30.0) / 10.0)),
                    (2, Some(x)) => Some(10f64.powf(x / 10.0)),
                    (3, Some(x)) => Some(x * x / 50.0),
                    _ => None,
                };
                if let Some(w) = w.filter(|w| *w > 0.0) {
                    for i in 0..4 {
                        if i == src {
                            continue;
                        }
                        let x = match i {
                            0 => w,
                            1 => 10.0 * w.log10() + 30.0,
                            2 => 10.0 * w.log10(),
                            _ => (w * 50.0).sqrt(),
                        };
                        set(&mut self.fields, i, x);
                    }
                }
            }
            _ => {}
        }
    }

    /// Sonuç satırları (ad, değer)
    fn results(&self) -> Vec<(String, String)> {
        let v: Vec<Option<f64>> = self.fields.iter().map(|f| f.val()).collect();
        let mut r = Vec::new();
        match self.tab {
            0 => {
                if let (Some(l), Some(c)) = (v[0], v[1]) {
                    let (l, c) = (l * 1e-6, c * 1e-12);
                    if l > 0.0 && c > 0.0 {
                        let f = 1.0 / (2.0 * PI * (l * c).sqrt());
                        r.push(("XL = XC at f".into(), format!("{} ohm", num(2.0 * PI * f * l))));
                        r.push(("Wavelength".into(), format!("{} m", num(299.792458e6 / f))));
                    }
                }
                r.push(("Enter any two; the third is computed".into(), String::new()));
            }
            1 => {
                if let Some(s) = v[0].filter(|s| *s >= 1.0) {
                    let g = (s - 1.0) / (s + 1.0);
                    let rl = if g > 0.0 { format!("{} dB", num(-20.0 * g.log10())) } else { "inf".into() };
                    r.push(("Reflection coeff. |G|".into(), num(g)));
                    r.push(("Return loss".into(), rl));
                    r.push(("Mismatch loss".into(), format!("{} dB", num(-10.0 * (1.0 - g * g).log10()))));
                    r.push(("Reflected power".into(), format!("{} %", num(g * g * 100.0))));
                    if let Some(fw) = v[1] {
                        r.push(("Delivered power".into(), format!("{} W", num(fw * (1.0 - g * g)))));
                    }
                }
            }
            2 => {
                if let Some(w) = v[0].filter(|w| *w > 0.0) {
                    r.push(("Peak-to-peak voltage".into(), format!("{} Vpp", num((w * 50.0).sqrt() * 2.0 * 2f64.sqrt()))));
                    r.push(("Current (50 ohm)".into(), format!("{} A", num((w / 50.0).sqrt()))));
                    r.push(("S-units (S9 = -73 dBm)".into(), {
                        let dbm = 10.0 * w.log10() + 30.0;
                        let s = 9.0 + (dbm + 73.0) / 6.0;
                        if dbm > -73.0 { format!("S9+{}", num(dbm + 73.0)) } else { format!("S{}", num(s.max(0.0).round())) }
                    }));
                }
            }
            3 => {
                if let Some(f) = v[0].filter(|f| *f > 0.0) {
                    let wl = 299.792458 / f;
                    r.push(("Wavelength".into(), format!("{} m", num(wl))));
                    r.push(("Half-wave dipole (×0.95)".into(), format!("{} m", num(wl / 2.0 * 0.95))));
                    r.push(("  each leg".into(), format!("{} m", num(wl / 4.0 * 0.95))));
                    r.push(("Quarter-wave vertical".into(), format!("{} m", num(wl / 4.0 * 0.95))));
                    r.push(("5/8-wave vertical".into(), format!("{} m", num(wl * 0.625 * 0.95))));
                    r.push(("End-fed half-wave".into(), format!("{} m", num(wl / 2.0 * 0.97))));
                    r.push(("Full-wave loop".into(), format!("{} m", num(wl * 1.02))));
                }
            }
            _ => {
                let (name, k1, k2) = CABLES[self.cable];
                if let (Some(f), Some(len)) = (v[0], v[1]) {
                    if f > 0.0 && len >= 0.0 {
                        let per100 = k1 * f.sqrt() + k2 * f;
                        let loss = per100 * len / 100.0;
                        r.push((format!("{name} at {} MHz", num(f)), format!("{} dB/100 m", num(per100))));
                        r.push(("Cable loss".into(), format!("{} dB", num(loss))));
                        let out = 10f64.powf(-loss / 10.0);
                        r.push(("Efficiency".into(), format!("{} %", num(out * 100.0))));
                        if let Some(p) = v[2] {
                            r.push(("Power at antenna".into(), format!("{} W", num(p * out))));
                        }
                    }
                }
                r.push(("Approximate catalogue values".into(), String::new()));
            }
        }
        r
    }

    fn draw(&mut self, fb: &mut Framebuffer) {
        let results = self.results();
        let (tab, sel, cable, pressed) = (self.tab, self.sel, self.cable, self.pressed);
        let fields: Vec<(String, String, String)> =
            self.fields.iter().map(|f| (f.label.to_string(), f.unit.to_string(), f.text.clone())).collect();
        self.strip.draw(fb, |s| {
            let o = -HEADER;
            super::clear_area(s, o);
            // Hesap seçimi
            for (i, t) in TABS.iter().enumerate() {
                let r = tab_rect(i);
                let on = i == tab;
                let bg = if on { c::BLUE } else if pressed == Some((0, i, 0)) { gfx::rgb(0x33415a) } else { c::CARD };
                gfx::rrect(s, r.x, r.y + o, r.w, r.h, 10, bg);
                gfx::text_c(s, &F_B16, r.x + r.w / 2, r.y + 42 + o, t, c::TX);
            }
            // Alanlar (+ koaksiyelde kablo seçimi)
            let mut n = fields.len();
            for (i, (label, unit, text)) in fields.iter().enumerate() {
                let r = field_rect(i);
                let on = i == sel;
                gfx::rrect(s, r.x, r.y + o, r.w, r.h, 10, if on { c::CARD2 } else { c::CARD });
                if on {
                    gfx::rrect(s, r.x, r.y + o, 4, r.h, 2, c::BLUE);
                }
                gfx::text(s, &F_R14, r.x + 14, r.y + 20 + o, label, c::MU);
                let shown = if text.is_empty() { "–" } else { text.as_str() };
                gfx::text(s, &F_B22, r.x + 14, r.y + 46 + o, shown, if on { c::TX } else { gfx::rgb(0xc9d3e4) });
                gfx::text_r(s, &F_R16, r.x + r.w - 14, r.y + 44 + o, unit, c::MU);
            }
            if tab == 4 {
                let r = field_rect(n);
                gfx::rrect(s, r.x, r.y + o, r.w, r.h, 10, if pressed == Some((2, 0, 0)) { gfx::rgb(0x33415a) } else { c::CARD });
                gfx::text(s, &F_R14, r.x + 14, r.y + 20 + o, "Cable (tap to change)", c::MU);
                gfx::text(s, &F_B22, r.x + 14, r.y + 46 + o, CABLES[cable].0, c::AMBER);
                n += 1;
            }
            // Sonuçlar
            let ry = FY + n as i32 * FSTEP;
            let rh = 480 - 14 - ry;
            gfx::rrect(s, FX, ry + o, FW, rh, 10, c::CARD);
            let step = ((rh - 16) / results.len().max(1) as i32).min(30);
            for (i, (k, v)) in results.iter().enumerate() {
                let y = ry + 26 + i as i32 * step + o;
                if v.is_empty() {
                    gfx::text(s, &F_R14, FX + 14, y, &gfx::fit(&F_R14, k, FW - 28), c::DIM);
                } else {
                    gfx::text(s, &F_R16, FX + 14, y, &gfx::fit(&F_R16, k, FW - 150), c::MU);
                    gfx::text_r(s, &F_B16, FX + FW - 14, y, v, c::GREEN);
                }
            }
            // Tuş takımı
            for (ri, row) in KEYS.iter().enumerate() {
                for (ci, k) in row.iter().enumerate() {
                    if k.is_empty() {
                        continue;
                    }
                    let r = key_rect(ri, ci);
                    let bg = if pressed == Some((1, ri, ci)) {
                        gfx::rgb(0x33415a)
                    } else if k.len() > 1 || *k == "C" {
                        c::CARD
                    } else {
                        c::CARD2
                    };
                    gfx::rrect(s, r.x, r.y + o, r.w, r.h, 10, bg);
                    let f = if k.len() > 1 { &F_B16 } else { &F_B28 };
                    gfx::text_c(s, f, r.x + r.w / 2, r.y + r.h / 2 + if k.len() > 1 { 6 } else { 10 } + o, k, c::TX);
                }
            }
            gfx::text_c(s, &F_R14, KX + 121, FY + 4 * (KH + KGAP) + 24 + o, "Tap a field, then type", c::DIM);
        });
    }

    fn hit(&self, x: i32, y: i32) -> Option<(u8, usize, usize)> {
        if let Some(i) = (0..TABS.len()).find(|&i| tab_rect(i).hit(x, y)) {
            return Some((0, i, 0));
        }
        for (ri, row) in KEYS.iter().enumerate() {
            for (ci, k) in row.iter().enumerate() {
                if !k.is_empty() && key_rect(ri, ci).hit(x, y) {
                    return Some((1, ri, ci));
                }
            }
        }
        if let Some(i) = (0..self.fields.len()).find(|&i| field_rect(i).hit(x, y)) {
            return Some((3, i, 0));
        }
        if self.tab == 4 && field_rect(self.fields.len()).hit(x, y) {
            return Some((2, 0, 0));
        }
        None
    }

    fn key(&mut self, k: &str) {
        let f = &mut self.fields[self.sel];
        if self.fresh && !matches!(k, "DEL" | "+/-") {
            f.text.clear();
        }
        self.fresh = false;
        match k {
            "DEL" => {
                f.text.pop();
            }
            "C" => f.text.clear(),
            "+/-" => {
                if let Some(t) = f.text.strip_prefix('-') {
                    f.text = t.to_string();
                } else if !f.text.is_empty() {
                    f.text.insert(0, '-');
                }
            }
            "." => {
                if !f.text.contains('.') && f.text.len() < 12 {
                    if f.text.is_empty() || f.text == "-" {
                        f.text.push('0');
                    }
                    f.text.push('.');
                }
            }
            d => {
                if f.text.len() < 12 {
                    f.text.push_str(d);
                }
            }
        }
        let sel = self.sel;
        self.solve(sel);
    }
}

impl App for RfCalc {
    fn enter(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        self.draw(fb);
    }

    fn touch(&mut self, t: Touch, fb: &mut Framebuffer, _cx: &Ctx) -> Action {
        match t {
            Touch::Down(x, y) => {
                self.pressed = self.hit(x, y);
                if self.pressed.is_some() {
                    self.draw(fb);
                }
            }
            Touch::Up(x, y) => {
                let p = self.pressed.take();
                if p.is_some() && p == self.hit(x, y) {
                    match p {
                        Some((0, i, _)) => self.set_tab(i),
                        Some((1, r, c)) => self.key(KEYS[r][c]),
                        Some((2, ..)) => self.cable = (self.cable + 1) % CABLES.len(),
                        Some((3, i, _)) => {
                            self.sel = i;
                            self.fresh = true;
                        }
                        _ => {}
                    }
                }
                self.draw(fb);
            }
            Touch::Move(..) => {}
        }
        Action::None
    }
}
