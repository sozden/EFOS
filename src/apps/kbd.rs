//! Ekran klavyesi (Türkçe Q): ekranın altında 4 sıra. Uygulama `touch` ile
//! dokunuşları verir, dönen `Key` ile metni günceller.

use super::{c, Rect, Touch};
use crate::fonts::*;
use crate::gfx::{self, rgb};
use crate::icons::{self, Icon};
use crate::lcd::Framebuffer;

pub const KB_H: i32 = 232;
pub const KB_Y: i32 = 480 - KB_H;
const PITCH_Y: i32 = 56;
const KEY_H: i32 = 48;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key {
    Char(char),
    Back,
    Enter,
}

#[derive(Clone, Copy, PartialEq)]
enum K {
    Ch(char),
    Shift,
    Back,
    Mode,
    Space,
    Enter,
}

const L0: &str = "qwertyuıopğü";
const L1: &str = "asdfghjklşi";
const L2: &str = "zxcvbnmöç";
const S0: &str = "1234567890";
const S1: &str = "-/:;()&@\"'";
const S2: &str = ".,?!#%+=*";

/// Klavye tuşu: yeri ve işi
struct Cap {
    r: Rect,
    k: K,
}

pub struct Kbd {
    shift: bool,
    sym: bool,
    caps: Vec<Cap>,
    pressed: Option<usize>,
}

fn upper(ch: char) -> char {
    match ch {
        'i' => 'İ',
        'ı' => 'I',
        _ => ch.to_uppercase().next().unwrap_or(ch),
    }
}

impl Kbd {
    pub fn new() -> Self {
        let mut k = Self { shift: false, sym: false, caps: Vec::new(), pressed: None };
        k.layout();
        k
    }

    fn layout(&mut self) {
        self.caps.clear();
        let rows: [&str; 3] = if self.sym { [S0, S1, S2] } else { [L0, L1, L2] };
        let pitch = 800 / 12; // 66
        for (ri, row) in rows.iter().enumerate() {
            let n = row.chars().count() as i32;
            let y = KB_Y + 8 + ri as i32 * PITCH_Y;
            // Üçüncü sırada solda Shift (ya da boşluk), sağda Sil tuşu
            let (x0, avail) = if ri == 2 { (pitch + pitch / 2, 800 - 3 * pitch) } else { (0, 800) };
            let step = if ri == 2 { avail / n } else { pitch };
            let start = x0 + (avail - step * n) / 2;
            for (i, ch) in row.chars().enumerate() {
                let x = start + i as i32 * step;
                self.caps.push(Cap { r: Rect::new(x + 3, y, step - 6, KEY_H), k: K::Ch(ch) });
            }
            if ri == 2 {
                let w = pitch + pitch / 2 - 6;
                self.caps.push(Cap { r: Rect::new(3, y, w, KEY_H), k: if self.sym { K::Mode } else { K::Shift } });
                self.caps.push(Cap { r: Rect::new(800 - w - 3, y, w, KEY_H), k: K::Back });
            }
        }
        let y = KB_Y + 8 + 3 * PITCH_Y;
        self.caps.push(Cap { r: Rect::new(3, y, 120, KEY_H), k: K::Mode });
        self.caps.push(Cap { r: Rect::new(129, y, 66, KEY_H), k: K::Ch(',') });
        self.caps.push(Cap { r: Rect::new(201, y, 404, KEY_H), k: K::Space });
        self.caps.push(Cap { r: Rect::new(611, y, 66, KEY_H), k: K::Ch('.') });
        self.caps.push(Cap { r: Rect::new(683, y, 114, KEY_H), k: K::Enter });
    }

    fn label(&self, k: K) -> String {
        match k {
            K::Ch(ch) => if self.shift { upper(ch).to_string() } else { ch.to_string() },
            K::Shift => String::new(),
            K::Back => "Del".into(),
            K::Mode => if self.sym { "ABC".into() } else { "123".into() },
            K::Space => "space".into(),
            K::Enter => "Enter".into(),
        }
    }

    fn draw_cap(&self, s: &mut Framebuffer, i: usize, o: i32) {
        let cap = &self.caps[i];
        let r = cap.r;
        let y = r.y + o;
        let special = !matches!(cap.k, K::Ch(_) | K::Space);
        let bg = if self.pressed == Some(i) {
            rgb(0x3d5a8a)
        } else if cap.k == K::Shift && self.shift {
            rgb(0x2563c9)
        } else if special {
            rgb(0x222c3e)
        } else {
            rgb(0x2b3546)
        };
        gfx::rrect(s, r.x, y, r.w, r.h, 8, bg);
        if cap.k == K::Shift {
            icons::draw(s, Icon::Up, r.x + r.w / 2 - 12, y + 12, 24, c::TX, 2.2);
            return;
        }
        let t = self.label(cap.k);
        let (f, col) = match cap.k {
            K::Ch(_) => (&F_R22, c::TX),
            K::Space => (&F_R16, c::MU),
            _ => (&F_B16, c::TX),
        };
        gfx::text_c(s, f, r.x + r.w / 2, y + r.h / 2 + if matches!(cap.k, K::Ch(_)) { 8 } else { 6 }, &t, col);
    }

    /// Doğrudan ekrana çizer (ayrı katman yok: PSRAM dar)
    pub fn draw(&mut self, fb: &mut Framebuffer) {
        gfx::fill(fb, 0, KB_Y, 800, KB_H, rgb(0x121a28));
        gfx::fill(fb, 0, KB_Y, 800, 1, c::LINE);
        for i in 0..self.caps.len() {
            self.draw_cap(fb, i, 0);
        }
    }

    fn redraw_cap(&self, fb: &mut Framebuffer, i: usize) {
        let r = self.caps[i].r;
        gfx::fill(fb, r.x, r.y, r.w, r.h, rgb(0x121a28));
        self.draw_cap(fb, i, 0);
    }

    pub fn hit(y: i32) -> bool {
        y >= KB_Y
    }

    /// Dokunuşu işler; bir tuş bırakılınca onu döndürür
    pub fn touch(&mut self, t: Touch, fb: &mut Framebuffer) -> Option<Key> {
        match t {
            Touch::Down(x, y) => {
                let i = self.caps.iter().position(|c| c.r.hit(x, y));
                if let Some(i) = i {
                    self.pressed = Some(i);
                    self.redraw_cap(fb, i);
                }
                None
            }
            Touch::Move(x, y) => {
                if let Some(i) = self.pressed {
                    if !self.caps[i].r.hit(x, y) {
                        self.pressed = None;
                        self.redraw_cap(fb, i);
                    }
                }
                None
            }
            Touch::Up(..) => {
                let i = self.pressed.take()?;
                let k = self.caps[i].k;
                let out = match k {
                    K::Ch(ch) => {
                        let ch = if self.shift { upper(ch) } else { ch };
                        if self.shift {
                            self.shift = false;
                            self.draw(fb);
                        } else {
                            self.redraw_cap(fb, i);
                        }
                        Some(Key::Char(ch))
                    }
                    K::Space => {
                        self.redraw_cap(fb, i);
                        Some(Key::Char(' '))
                    }
                    K::Back => {
                        self.redraw_cap(fb, i);
                        Some(Key::Back)
                    }
                    K::Enter => {
                        self.redraw_cap(fb, i);
                        Some(Key::Enter)
                    }
                    K::Shift => {
                        self.shift = !self.shift;
                        self.draw(fb);
                        None
                    }
                    K::Mode => {
                        self.sym = !self.sym;
                        self.shift = false;
                        self.layout();
                        self.draw(fb);
                        None
                    }
                };
                out
            }
        }
    }
}
