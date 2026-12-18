//! Çizim: beyaz tuval, renkler, üç fırça boyu, silgi. Resimler SD'de
//! /sd/paint altına 24 bit BMP olarak kaydedilir (çıkarken de otomatik).

use std::io::Write;

use super::{c, Action, App, Ctx, Rect, Strip, Touch, HEADER};
use crate::fonts::*;
use crate::gfx::{self, rgb};
use crate::lcd::{Framebuffer, W};
use crate::sd;

const DIR: &str = "/sd/paint";
const CW: i32 = 712;
const CY: i32 = HEADER;
const CH: i32 = 392;
const STATUS: Rect = Rect::new(0, CY + CH, CW, 480 - CY - CH);
const TOOL_X: i32 = CW;
const PAPER: u16 = rgb(0xffffff);

const COLORS: [u32; 10] = [
    0x111111, 0xffffff, 0xe53935, 0xfb8c00, 0xfdd835, 0x43a047, 0x00acc1, 0x1e88e5, 0x8e24aa, 0xd81b60,
];
const SIZES: [f32; 3] = [3.0, 8.0, 18.0];

fn swatch(i: usize) -> Rect {
    Rect::new(TOOL_X + 8 + (i as i32 % 2) * 40, CY + 8 + (i as i32 / 2) * 42, 34, 34)
}
fn size_r(i: usize) -> Rect {
    Rect::new(TOOL_X + 4 + i as i32 * 27, CY + 222, 27, 36)
}
const ERASER: Rect = Rect::new(TOOL_X + 6, CY + 266, 76, 32);
const CLEAR: Rect = Rect::new(TOOL_X + 6, CY + 304, 76, 32);
const OPEN: Rect = Rect::new(TOOL_X + 6, CY + 342, 76, 32);
const SAVE: Rect = Rect::new(TOOL_X + 6, CY + 380, 76, 32);
/// Açma listesi (tuvalin üstünde)
const PICK_ROW: i32 = 52;
const PICK_TOP: i32 = CY + 52;
const CANCEL: Rect = Rect::new(CW - 130, CY + 8, 118, 36);

pub struct Paint {
    /// Tuval: tam genişlikte katman, yalnız ilk CW sütunu ve CH satırı kullanılır
    canvas: Strip,
    color: usize,
    size: usize,
    eraser: bool,
    last: Option<(f32, f32)>,
    dirty: bool,
    status: String,
    confirm_clear: bool,
    /// Açılan (ya da kaydedilen) dosya: Save bunun üstüne yazar
    file: Option<String>,
    /// Açma listesi açıksa: dosyalar, kaydırma, sürükleme başlangıcı
    pick: Option<(Vec<String>, i32)>,
    pick_drag: Option<(i32, i32, bool)>,
}

impl Paint {
    pub fn new() -> Self {
        // Diğer uygulamalarla aynı boy: havuzdaki tampon yeniden kullanılır
        let mut canvas = Strip::new(CY, (480 - CY) as usize);
        gfx::fill(&mut canvas.layer, 0, 0, W as i32, CH, PAPER);
        Self { canvas, color: 0, size: 1, eraser: false, last: None, dirty: false, status: String::new(), confirm_clear: false, file: None, pick: None, pick_drag: None }
    }

    fn ink(&self) -> u16 {
        if self.eraser { PAPER } else { rgb(COLORS[self.color]) }
    }

    fn width(&self) -> f32 {
        if self.eraser { SIZES[self.size] * 2.0 } else { SIZES[self.size] }
    }

    /// Tuvalin bir dikdörtgenini ekrana kopyalar
    fn show(&self, fb: &mut Framebuffer, x0: i32, y0: i32, x1: i32, y1: i32) {
        let (x0, x1) = (x0.max(0), x1.min(CW));
        let (y0, y1) = (y0.max(0), y1.min(CH));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for y in y0..y1 {
            let a = y as usize * W + x0 as usize;
            let b = (y + CY) as usize * W + x0 as usize;
            let n = (x1 - x0) as usize;
            fb.buf[b..b + n].copy_from_slice(&self.canvas.layer.buf[a..a + n]);
        }
    }

    fn stroke(&mut self, fb: &mut Framebuffer, x: f32, y: f32) {
        let (w, col) = (self.width(), self.ink());
        let (px, py) = self.last.unwrap_or((x, y));
        let l = &mut self.canvas.layer;
        if (px, py) == (x, y) {
            gfx::disc(l, x, y, w / 2.0, col);
        } else {
            gfx::line_aa(l, px, py, x, y, w, col);
        }
        // Tuval dışına (araç çubuğu sütunlarına) taşan boyayı sil
        let r = (w / 2.0 + 2.0) as i32;
        let (bx0, bx1) = (px.min(x) as i32 - r, px.max(x) as i32 + r);
        let (by0, by1) = (py.min(y) as i32 - r, py.max(y) as i32 + r);
        if bx1 >= CW {
            gfx::fill(l, CW, by0.max(0), W as i32 - CW, (by1 - by0.max(0)).max(0), PAPER);
        }
        self.last = Some((x, y));
        self.dirty = true;
        self.show(fb, bx0, by0, bx1 + 1, by1 + 1);
    }

    fn draw_tools(&self, fb: &mut Framebuffer) {
        gfx::fill(fb, TOOL_X, CY, W as i32 - TOOL_X, 480 - CY, rgb(0x121a28));
        gfx::fill(fb, TOOL_X, CY, 1, 480 - CY, c::LINE);
        for (i, &col) in COLORS.iter().enumerate() {
            let r = swatch(i);
            let sel = !self.eraser && i == self.color;
            if sel {
                gfx::rrect(fb, r.x - 3, r.y - 3, r.w + 6, r.h + 6, 10, c::BLUE);
            }
            gfx::rrect(fb, r.x, r.y, r.w, r.h, 8, rgb(0x3a4458));
            gfx::rrect(fb, r.x + 1, r.y + 1, r.w - 2, r.h - 2, 7, rgb(col));
        }
        for (i, &s) in SIZES.iter().enumerate() {
            let r = size_r(i);
            if i == self.size {
                gfx::rrect(fb, r.x + 1, r.y, r.w - 2, r.h, 8, rgb(0x2b3a55));
            }
            gfx::disc(fb, (r.x + r.w / 2) as f32, (r.y + r.h / 2) as f32, (s / 2.0).min(11.0), c::TX);
        }
        let btn = |fb: &mut Framebuffer, r: Rect, t: &str, on: bool, col: u16| {
            gfx::rrect(fb, r.x, r.y, r.w, r.h, 8, if on { rgb(0x2563c9) } else { col });
            gfx::text_c(fb, &F_B14, r.x + r.w / 2, r.y + r.h / 2 + 5, t, c::TX);
        };
        btn(fb, ERASER, "Eraser", self.eraser, c::CARD2);
        btn(fb, CLEAR, if self.confirm_clear { "Sure?" } else { "Clear" }, false, rgb(0x7a2a2a));
        btn(fb, OPEN, "Open", self.pick.is_some(), c::CARD2);
        btn(fb, SAVE, "Save", false, rgb(0x2f8f5b));
    }

    fn draw_status(&self, fb: &mut Framebuffer) {
        let r = STATUS;
        gfx::fill(fb, r.x, r.y, r.w, r.h, rgb(0x101722));
        gfx::fill(fb, r.x, r.y, r.w, 1, c::LINE);
        let t = if !self.status.is_empty() {
            self.status.clone()
        } else if !sd::mounted() {
            "No SD card: drawings cannot be saved".into()
        } else {
            "Draw with your finger · saved to /paint on exit · swipe up from here to go home".into()
        };
        gfx::text(fb, &F_R14, 14, r.y + 28, &gfx::fit(&F_R14, &t, CW - 28), c::MU);
    }

    /// Tuvali 24 bit BMP olarak kaydeder; dosya adını döndürür
    fn save(&mut self) -> anyhow::Result<String> {
        if !sd::mounted() {
            anyhow::bail!("no SD card");
        }
        std::fs::create_dir_all(DIR)?;
        let t = super::tm(super::now_secs(), 0);
        let name = self
            .file
            .clone()
            .unwrap_or_else(|| format!("{:04}{:02}{:02}-{:02}{:02}{:02}.bmp", t.year, t.mon, t.mday, t.h, t.m, t.s));
        let (w, h) = (CW as usize, CH as usize);
        let row = (w * 3).div_ceil(4) * 4;
        let size = 54 + row * h;
        let mut hdr = Vec::with_capacity(54);
        hdr.extend_from_slice(b"BM");
        hdr.extend_from_slice(&(size as u32).to_le_bytes());
        hdr.extend_from_slice(&0u32.to_le_bytes());
        hdr.extend_from_slice(&54u32.to_le_bytes());
        hdr.extend_from_slice(&40u32.to_le_bytes());
        hdr.extend_from_slice(&(w as i32).to_le_bytes());
        hdr.extend_from_slice(&(h as i32).to_le_bytes());
        hdr.extend_from_slice(&1u16.to_le_bytes());
        hdr.extend_from_slice(&24u16.to_le_bytes());
        hdr.extend_from_slice(&0u32.to_le_bytes());
        hdr.extend_from_slice(&((row * h) as u32).to_le_bytes());
        hdr.extend_from_slice(&2835u32.to_le_bytes());
        hdr.extend_from_slice(&2835u32.to_le_bytes());
        hdr.extend_from_slice(&[0u8; 8]);
        let mut f = std::io::BufWriter::with_capacity(8192, std::fs::File::create(format!("{DIR}/{name}"))?);
        f.write_all(&hdr)?;
        let mut line = vec![0u8; row];
        for y in (0..h).rev() {
            for x in 0..w {
                let p = self.canvas.layer.buf[y * W + x];
                let (r, g, b) = ((p >> 11) & 31, (p >> 5) & 63, p & 31);
                line[x * 3] = ((b << 3) | (b >> 2)) as u8;
                line[x * 3 + 1] = ((g << 2) | (g >> 4)) as u8;
                line[x * 3 + 2] = ((r << 3) | (r >> 2)) as u8;
            }
            f.write_all(&line)?;
        }
        f.flush()?;
        self.dirty = false;
        self.file = Some(name.clone());
        log::info!("Resim kaydedildi: {name}");
        Ok(name)
    }

    fn tool_tap(&mut self, x: i32, y: i32, fb: &mut Framebuffer) {
        if self.pick.is_some() && !OPEN.hit(x, y) {
            self.close_pick(fb);
        }
        let was_confirm = self.confirm_clear;
        self.confirm_clear = false;
        if let Some(i) = (0..COLORS.len()).find(|&i| swatch(i).hit(x, y)) {
            self.color = i;
            self.eraser = false;
        } else if let Some(i) = (0..SIZES.len()).find(|&i| size_r(i).hit(x, y)) {
            self.size = i;
        } else if ERASER.hit(x, y) {
            self.eraser = !self.eraser;
        } else if CLEAR.hit(x, y) {
            if was_confirm {
                gfx::fill(&mut self.canvas.layer, 0, 0, W as i32, CH, PAPER);
                self.show(fb, 0, 0, CW, CH);
                self.dirty = false;
                self.file = None; // temizlenince yeni çizim
                self.status = "Canvas cleared".into();
                self.draw_status(fb);
            } else {
                self.confirm_clear = true;
            }
        } else if OPEN.hit(x, y) {
            if self.pick.is_some() {
                self.close_pick(fb);
            } else {
                self.open_pick(fb);
            }
        } else if SAVE.hit(x, y) {
            self.status = match self.save() {
                Ok(n) => format!("Saved /paint/{n}"),
                Err(e) => format!("Save failed: {e}"),
            };
            self.draw_status(fb);
        }
        self.draw_tools(fb);
    }
}

impl Paint {
    fn open_pick(&mut self, fb: &mut Framebuffer) {
        let mut v: Vec<String> = std::fs::read_dir(DIR)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .filter(|n| n.to_ascii_lowercase().ends_with(".bmp"))
                    .collect()
            })
            .unwrap_or_default();
        v.sort_by(|a, b| b.cmp(a)); // yeniler üstte
        self.pick = Some((v, 0));
        self.draw_pick(fb);
    }

    fn close_pick(&mut self, fb: &mut Framebuffer) {
        self.pick = None;
        self.pick_drag = None;
        self.show(fb, 0, 0, CW, CH);
    }

    fn draw_pick(&self, fb: &mut Framebuffer) {
        let Some((files, scroll)) = &self.pick else { return };
        gfx::fill(fb, 0, CY, CW, CH, c::BG);
        gfx::fill(fb, 0, CY + 51, CW, 1, c::LINE);
        gfx::text(fb, &F_B18, 18, CY + 33, "Open drawing", c::TX);
        gfx::rrect(fb, CANCEL.x, CANCEL.y, CANCEL.w, CANCEL.h, 10, c::CARD2);
        gfx::text_c(fb, &F_B16, CANCEL.x + CANCEL.w / 2, CANCEL.y + 24, "Cancel", c::TX);
        if files.is_empty() {
            gfx::text_c(fb, &F_R16, CW / 2, CY + 180, "No saved drawings in /paint yet.", c::MU);
            return;
        }
        let bottom = CY + CH;
        for (i, n) in files.iter().enumerate() {
            let y = PICK_TOP + i as i32 * PICK_ROW - scroll;
            if y < PICK_TOP - PICK_ROW + 1 {
                continue;
            }
            if y + PICK_ROW > bottom {
                break;
            }
            // 20261218-150717.bmp → 2026-12-18 15:07:17 UTC
            let t = if n.len() >= 15 && n.as_bytes()[8] == b'-' {
                format!("{}-{}-{}  {}:{}:{} UTC", &n[0..4], &n[4..6], &n[6..8], &n[9..11], &n[11..13], &n[13..15])
            } else {
                n.clone()
            };
            let cur = self.file.as_deref() == Some(n.as_str());
            gfx::text(fb, &F_R18, 22, y + 33, &t, if cur { c::BLUE } else { c::TX });
            gfx::text_r(fb, &F_R14, CW - 18, y + 32, n, c::DIM);
            gfx::fill(fb, 22, y + PICK_ROW - 1, CW - 44, 1, rgb(0x182131));
        }
    }

    /// Seçilen resmi tuvale yükler (önce açık çizim değiştiyse kaydedilir)
    fn load(&mut self, name: &str, fb: &mut Framebuffer) {
        if self.dirty {
            if let Err(e) = self.save() {
                log::warn!("Resim kaydedilemedi: {e}");
            }
        }
        let p = format!("{DIR}/{name}");
        gfx::fill(&mut self.canvas.layer, 0, 0, W as i32, CH, PAPER);
        self.status = match super::files::draw_bmp(&mut self.canvas.layer, &p, Rect::new(0, 0, CW, CH)) {
            Ok(()) => {
                self.file = Some(name.to_string());
                self.dirty = false;
                format!("Opened /paint/{name} · Save updates this file")
            }
            Err(e) => format!("Cannot open {name}: {e}"),
        };
        self.pick = None;
        self.show(fb, 0, 0, CW, CH);
        self.draw_tools(fb);
        self.draw_status(fb);
    }

    fn pick_touch(&mut self, t: Touch, fb: &mut Framebuffer) {
        match t {
            Touch::Down(x, y) => {
                if CANCEL.hit(x, y) {
                    self.close_pick(fb);
                    self.draw_tools(fb);
                    return;
                }
                if let Some((_, s)) = &self.pick {
                    self.pick_drag = Some((y, *s, false));
                }
            }
            Touch::Move(_, y) => {
                if let (Some((y0, s0, moved)), Some((files, scroll))) = (self.pick_drag.as_mut(), self.pick.as_mut()) {
                    if (y - *y0).abs() > 10 {
                        *moved = true;
                    }
                    if *moved {
                        let max = (files.len() as i32 * PICK_ROW - (CH - 52)).max(0);
                        let ns = (*s0 - (y - *y0)).clamp(0, max);
                        if ns != *scroll {
                            *scroll = ns;
                            self.draw_pick(fb);
                        }
                    }
                }
            }
            Touch::Up(_, y) => {
                let Some((_, _, moved)) = self.pick_drag.take() else { return };
                if moved || y < PICK_TOP {
                    return;
                }
                let name = self.pick.as_ref().and_then(|(files, scroll)| {
                    let i = ((y - PICK_TOP + scroll) / PICK_ROW) as usize;
                    files.get(i).cloned()
                });
                if let Some(n) = name {
                    self.load(&n, fb);
                }
            }
        }
    }
}

impl App for Paint {
    fn enter(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        self.show(fb, 0, 0, CW, CH);
        self.draw_tools(fb);
        self.draw_status(fb);
    }

    fn touch(&mut self, t: Touch, fb: &mut Framebuffer, _cx: &Ctx) -> Action {
        match t {
            _ if self.pick.is_some() && !matches!(t, Touch::Down(x, _) if x >= TOOL_X) && self.last.is_none() => {
                self.pick_touch(t, fb);
            }
            Touch::Down(x, y) => {
                if x < CW && y >= CY && y < CY + CH {
                    self.last = None;
                    self.stroke(fb, x as f32, (y - CY) as f32);
                } else if x >= TOOL_X {
                    self.tool_tap(x, y, fb);
                }
            }
            Touch::Move(x, y) => {
                if self.last.is_some() {
                    let (x, y) = (x.clamp(0, CW - 1), (y - CY).clamp(0, CH - 1));
                    self.stroke(fb, x as f32, y as f32);
                }
            }
            Touch::Up(..) => self.last = None,
        }
        Action::None
    }
}

impl Drop for Paint {
    fn drop(&mut self) {
        if self.dirty && sd::mounted() {
            if let Err(e) = self.save() {
                log::warn!("Resim kaydedilemedi: {e}");
            }
        }
    }
}
