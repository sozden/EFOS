//! Hesap makinesi: dört işlem, yüzde, işaret, geri silme ve geçmiş listesi.
//! Telefon hesap makinesi gibi: işlem tuşuna basınca önceki sonuç hesaplanır.

use super::{c, Action, App, Ctx, Rect, Strip, Touch, HEADER};
use crate::fonts::*;
use crate::gfx::{self, rgb};
use crate::lcd::Framebuffer;

const DISP: Rect = Rect::new(16, HEADER + 12, 480, 104);
const KX: i32 = 16;
const KY: i32 = HEADER + 128;
const KW: i32 = 114;
const KH: i32 = 54;
const KG: i32 = 8;
const HIST: Rect = Rect::new(512, HEADER + 12, 272, 412);
const HROW: i32 = 54;
const HTOP: i32 = HIST.y + 40;
const MAX_HIST: usize = 30;

const KEYS: [[&str; 4]; 5] = [
    ["C", "+/-", "%", "÷"],
    ["7", "8", "9", "×"],
    ["4", "5", "6", "−"],
    ["1", "2", "3", "+"],
    ["0", ".", "Del", "="],
];

fn key_rect(r: usize, col: usize) -> Rect {
    Rect::new(KX + col as i32 * (KW + KG), KY + r as i32 * (KH + KG), KW, KH)
}

/// En çok 12 anlamlı basamak, gereksiz sıfırlar atılmış
fn fmt(v: f64) -> String {
    if !v.is_finite() {
        return "Error".into();
    }
    let a = v.abs();
    if a != 0.0 && !(1e-9..1e15).contains(&a) {
        let s = format!("{v:.9e}");
        // 1.230000000e5 → 1.23e5
        return match s.split_once('e') {
            Some((m, e)) => format!("{}e{e}", m.trim_end_matches('0').trim_end_matches('.')),
            None => s,
        };
    }
    let int_digits = if a < 1.0 { 1 } else { a.log10().floor() as i32 + 1 };
    let dec = (12 - int_digits).clamp(0, 12) as usize;
    let mut s = format!("{v:.dec$}");
    if s.contains('.') {
        s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    if s == "-0" {
        s = "0".into();
    }
    s
}

fn apply(a: f64, op: char, b: f64) -> f64 {
    match op {
        '+' => a + b,
        '−' => a - b,
        '×' => a * b,
        '÷' => {
            if b == 0.0 {
                f64::NAN
            } else {
                a / b
            }
        }
        _ => b,
    }
}

pub struct Calc {
    strip: Strip,
    cur: String,
    acc: Option<f64>,
    op: Option<char>,
    /// Kullanıcı şu an sayı yazıyor (işlem tuşundan sonra ilk rakam yeni sayı başlatır)
    typing: bool,
    expr: String,
    err: bool,
    /// (işlem, sonuç)
    history: Vec<(String, String)>,
    pressed: Option<(usize, usize)>,
    hist_pressed: Option<usize>,
}

impl Calc {
    pub fn new() -> Self {
        Self {
            strip: Strip::new(HEADER, (480 - HEADER) as usize),
            cur: "0".into(),
            acc: None,
            op: None,
            typing: false,
            expr: String::new(),
            err: false,
            history: Vec::new(),
            pressed: None,
            hist_pressed: None,
        }
    }

    fn value(&self) -> f64 {
        self.cur.parse().unwrap_or(0.0)
    }

    fn reset(&mut self) {
        self.cur = "0".into();
        self.acc = None;
        self.op = None;
        self.typing = false;
        self.expr.clear();
        self.err = false;
    }

    fn set_result(&mut self, v: f64) {
        if v.is_finite() {
            self.cur = fmt(v);
        } else {
            self.cur = "Error".into();
            self.err = true;
            self.acc = None;
            self.op = None;
        }
    }

    fn key(&mut self, k: &str) {
        if self.err && k != "C" {
            self.reset();
            if !k.chars().all(|c| c.is_ascii_digit() || c == '.') {
                return;
            }
        }
        match k {
            "C" => self.reset(),
            "Del" => {
                if self.typing {
                    self.cur.pop();
                    if self.cur.is_empty() || self.cur == "-" {
                        self.cur = "0".into();
                    }
                }
            }
            "+/-" => {
                if self.cur != "0" {
                    self.cur = match self.cur.strip_prefix('-') {
                        Some(r) => r.to_string(),
                        None => format!("-{}", self.cur),
                    };
                }
            }
            "%" => {
                let v = self.value();
                let r = match (self.acc, self.op) {
                    (Some(a), Some('+' | '−')) => a * v / 100.0,
                    _ => v / 100.0,
                };
                self.set_result(r);
                self.typing = true;
            }
            "." => {
                if !self.typing {
                    self.cur = "0.".into();
                    self.typing = true;
                } else if !self.cur.contains('.') {
                    self.cur.push('.');
                }
            }
            "=" => {
                if let (Some(a), Some(op)) = (self.acc, self.op) {
                    let b = self.value();
                    let r = apply(a, op, b);
                    self.expr = format!("{} {op} {} =", fmt(a), fmt(b));
                    self.set_result(r);
                    if !self.err {
                        self.history.insert(0, (self.expr.clone(), self.cur.clone()));
                        self.history.truncate(MAX_HIST);
                    }
                    self.acc = None;
                    self.op = None;
                    self.typing = false;
                }
            }
            "÷" | "×" | "−" | "+" => {
                let op = k.chars().next().unwrap();
                match (self.acc, self.op) {
                    (Some(a), Some(prev)) if self.typing => {
                        let r = apply(a, prev, self.value());
                        self.set_result(r);
                        if self.err {
                            return;
                        }
                        self.acc = Some(r);
                    }
                    (Some(_), Some(_)) => {} // yalnız işlem değişti
                    _ => self.acc = Some(self.value()),
                }
                self.op = Some(op);
                self.typing = false;
                self.expr = format!("{} {op}", fmt(self.acc.unwrap_or(0.0)));
            }
            d => {
                if !self.typing {
                    self.cur = d.into();
                    self.typing = true;
                    if self.op.is_none() {
                        self.expr.clear();
                    }
                } else if self.cur.chars().filter(|c| c.is_ascii_digit()).count() < 15 {
                    if self.cur == "0" {
                        self.cur = d.into();
                    } else if self.cur == "-0" {
                        self.cur = format!("-{d}");
                    } else {
                        self.cur.push_str(d);
                    }
                }
            }
        }
    }

    fn draw_key(s: &mut Framebuffer, r: Rect, k: &str, o: i32, pressed: bool, active_op: bool) {
        let is_op = matches!(k, "÷" | "×" | "−" | "+");
        let bg = if pressed {
            rgb(0x3d5a8a)
        } else if k == "=" {
            rgb(0x2563c9)
        } else if active_op {
            rgb(0x3a6fc4)
        } else if is_op {
            rgb(0x24395c)
        } else if k == "C" {
            rgb(0x6b2a2a)
        } else if matches!(k, "+/-" | "%" | "Del") {
            rgb(0x222c3e)
        } else {
            c::CARD2
        };
        gfx::rrect(s, r.x, r.y + o, r.w, r.h, 12, bg);
        let f = if k.chars().all(|c| c.is_ascii_digit() || c == '.') || is_op || k == "=" { &F_B28 } else { &F_B18 };
        let dy = if f.top > 20 { 11 } else { 7 };
        gfx::text_c(s, f, r.x + r.w / 2, r.y + r.h / 2 + dy + o, k, c::TX);
    }

    fn draw(&mut self, fb: &mut Framebuffer) {
        let (cur, expr, pressed, hp) = (self.cur.clone(), self.expr.clone(), self.pressed, self.hist_pressed);
        let active = if self.typing { None } else { self.op };
        let hist = &self.history;
        self.strip.draw(fb, |s| {
            let o = -HEADER;
            super::clear_area(s, o);
            // Gösterge
            let d = DISP;
            gfx::rrect(s, d.x, d.y + o, d.w, d.h, 14, c::CARD);
            gfx::text_r(s, &F_R18, d.x + d.w - 18, d.y + 28 + o, &expr, c::MU);
            let big_ok = cur.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-');
            if big_ok && gfx::text_w(&F_N64, &cur) <= d.w - 36 {
                gfx::text_r(s, &F_N64, d.x + d.w - 18, d.y + d.h - 14 + o, &cur, c::TX);
            } else {
                let t = gfx::fit(&F_B28, &cur, d.w - 36);
                gfx::text_r(s, &F_B28, d.x + d.w - 18, d.y + d.h - 22 + o, &t, if cur == "Error" { c::RED } else { c::TX });
            }
            // Tuşlar
            for (r, row) in KEYS.iter().enumerate() {
                for (col, k) in row.iter().enumerate() {
                    let on = active.is_some_and(|a| k.starts_with(a));
                    Self::draw_key(s, key_rect(r, col), k, o, pressed == Some((r, col)), on);
                }
            }
            // Geçmiş
            let h = HIST;
            gfx::rrect(s, h.x, h.y + o, h.w, h.h, 14, c::CARD);
            gfx::text(s, &F_B14, h.x + 16, h.y + 26 + o, "HISTORY", c::MU);
            if hist.is_empty() {
                gfx::text(s, &F_R14, h.x + 16, h.y + 62 + o, "Results appear here.", c::DIM);
                gfx::text(s, &F_R14, h.x + 16, h.y + 82 + o, "Tap one to use it again.", c::DIM);
            }
            for (i, (e, r)) in hist.iter().enumerate() {
                let y = HTOP + i as i32 * HROW + o;
                if y + HROW > h.y + h.h + o {
                    break;
                }
                if hp == Some(i) {
                    gfx::fill(s, h.x + 6, y, h.w - 12, HROW, c::CARD2);
                }
                gfx::text_r(s, &F_R14, h.x + h.w - 16, y + 20, &gfx::fit(&F_R14, e, h.w - 32), c::MU);
                gfx::text_r(s, &F_B18, h.x + h.w - 16, y + 44, &gfx::fit(&F_B18, r, h.w - 32), c::TX);
                gfx::fill(s, h.x + 16, y + HROW - 1, h.w - 32, 1, c::LINE);
            }
        });
    }

    fn hit(&self, x: i32, y: i32) -> Option<(usize, usize)> {
        for r in 0..KEYS.len() {
            for col in 0..4 {
                if key_rect(r, col).hit(x, y) {
                    return Some((r, col));
                }
            }
        }
        None
    }

    fn hist_hit(&self, x: i32, y: i32) -> Option<usize> {
        if !HIST.hit(x, y) || y < HTOP {
            return None;
        }
        let i = ((y - HTOP) / HROW) as usize;
        (i < self.history.len()).then_some(i)
    }
}

impl App for Calc {
    fn enter(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        self.draw(fb);
    }

    fn touch(&mut self, t: Touch, fb: &mut Framebuffer, _cx: &Ctx) -> Action {
        match t {
            Touch::Down(x, y) => {
                if let Some((r, col)) = self.hit(x, y) {
                    self.pressed = Some((r, col));
                    Self::draw_key(fb, key_rect(r, col), KEYS[r][col], 0, true, false);
                } else if let Some(i) = self.hist_hit(x, y) {
                    self.hist_pressed = Some(i);
                    self.draw(fb);
                }
            }
            Touch::Move(x, y) => {
                if let Some((r, col)) = self.pressed {
                    if !key_rect(r, col).hit(x, y) {
                        self.pressed = None;
                        self.draw(fb);
                    }
                }
            }
            Touch::Up(x, y) => {
                if let Some((r, col)) = self.pressed.take() {
                    if key_rect(r, col).hit(x, y) {
                        self.key(KEYS[r][col]);
                    }
                    self.draw(fb);
                } else if let Some(i) = self.hist_pressed.take() {
                    if self.hist_hit(x, y) == Some(i) {
                        // Geçmişteki sonucu yeni sayı olarak kullan
                        if self.err {
                            self.reset();
                        }
                        self.cur = self.history[i].1.clone();
                        self.typing = true;
                        if self.op.is_none() {
                            self.expr.clear();
                        }
                    }
                    self.draw(fb);
                }
            }
        }
        Action::None
    }
}
