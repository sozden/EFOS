//! Dosyalar: SD karttaki klasörleri gezme, metin dosyalarını okuma.

use super::{button, c, Action, App, Btn, Ctx, Rect, Strip, Touch, HEADER};
use crate::fonts::*;
use crate::gfx;
use crate::icons::{self, Icon};
use crate::lcd::{Framebuffer, W};
use crate::sd;

const BAR: Rect = Rect::new(0, HEADER, 800, 48);
const LIST: Rect = Rect::new(0, HEADER + 48, 800, 480 - HEADER - 48);
const ROW: i32 = 52;
const UP_BTN: Rect = Rect::new(0, HEADER, 70, 48);
const RETRY: Rect = Rect::new(300, 300, 200, 50);
/// Görüntüleyicide açılacak en büyük dosya
const MAX_VIEW: u64 = 64 * 1024;
const LINE_H: i32 = 24;

struct Entry {
    name: String,
    dir: bool,
    size: u64,
}

pub struct Files {
    strip: Strip,
    path: String,
    entries: Vec<Entry>,
    scroll: i32,
    drag: Option<(i32, i32)>,
    dragging: bool,
    pressed: Option<usize>,
    /// Açık metin dosyası: (ad, satırlar)
    view: Option<(String, Vec<String>)>,
    /// Açık resim (BMP) yolu
    image: Option<String>,
    note: String,
    retry_pressed: bool,
    /// "14.2 GB free" gibi
    free: String,
}

impl Files {
    pub fn new() -> Self {
        Self {
            strip: Strip::new(HEADER, (480 - HEADER) as usize),
            path: sd::ROOT.into(),
            entries: Vec::new(),
            scroll: 0,
            drag: None,
            dragging: false,
            pressed: None,
            view: None,
            image: None,
            note: String::new(),
            retry_pressed: false,
            free: String::new(),
        }
    }

    fn load(&mut self) {
        self.entries.clear();
        self.scroll = 0;
        match std::fs::read_dir(&self.path) {
            Ok(rd) => {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().to_string();
                    if name.starts_with('.') || name == "System Volume Information" {
                        continue;
                    }
                    let md = e.metadata().ok();
                    let dir = md.as_ref().map(|m| m.is_dir()).unwrap_or(false);
                    let size = md.map(|m| m.len()).unwrap_or(0);
                    self.entries.push(Entry { name, dir, size });
                }
                self.entries.sort_by(|a, b| b.dir.cmp(&a.dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
                self.note.clear();
            }
            Err(e) => self.note = format!("Cannot read folder: {e}"),
        }
    }

    fn content_h(&self) -> i32 {
        match &self.view {
            Some((_, lines)) => lines.len() as i32 * LINE_H + 24,
            None => self.entries.len() as i32 * ROW,
        }
    }

    fn max_scroll(&self) -> i32 {
        (self.content_h() - LIST.h).max(0)
    }

    fn draw_all(&mut self, fb: &mut Framebuffer) {
        self.draw_bar(fb);
        self.draw_list(fb);
    }

    fn draw_bar(&mut self, fb: &mut Framebuffer) {
        let at_root = self.path == sd::ROOT && self.view.is_none();
        let title = match &self.view {
            Some((n, _)) => n.clone(),
            None => self.path.clone(),
        };
        let right = if !self.note.is_empty() {
            self.note.clone()
        } else {
            match self.view {
                Some(_) => String::new(),
                None => {
                    if sd::mounted() { format!("{} items · {}", self.entries.len(), self.free) } else { String::new() }
                }
            }
        };
        self.strip.region(fb, BAR, gfx::rgb(0x101722), |s, o| {
            let y = BAR.y + o;
            gfx::fill(s, 0, y + BAR.h - 1, W as i32, 1, c::LINE);
            let mut x = 20;
            if !at_root {
                icons::draw(s, Icon::Up, 22, y + 12, 24, c::BLUE, 2.2);
                gfx::fill(s, UP_BTN.w, y + 10, 1, 28, c::LINE);
                x = UP_BTN.w + 14;
            }
            let rw = gfx::text_w(&F_R14, &right);
            gfx::text(s, &F_B18, x, y + 31, &gfx::fit(&F_B18, &title, 780 - x - rw - 20), c::TX);
            gfx::text_r(s, &F_R14, 784, y + 30, &right, if self.note.is_empty() { c::MU } else { c::AMBER });
        });
    }

    fn draw_list(&mut self, fb: &mut Framebuffer) {
        if !sd::mounted() {
            self.strip.region(fb, LIST, c::BG, |s, o| {
                icons::draw(s, Icon::Sd, 368, 150 + o, 64, c::DIM, 1.6);
                gfx::text_c(s, &F_B22, 400, 258 + o, "No SD card", c::TX);
                gfx::text_c(s, &F_R16, 400, 284 + o, "Insert a FAT32 microSD card, then try again.", c::MU);
            });
            button(fb, RETRY, "Try again", if self.retry_pressed { Btn::Pressed } else { Btn::Primary });
            return;
        }
        let scroll = self.scroll;
        let pressed = self.pressed;
        let entries = &self.entries;
        let view = &self.view;
        let image = &self.image;
        self.strip.region(fb, LIST, c::BG, |s, o| {
            let top = LIST.y + o;
            if let Some(p) = image {
                if let Err(e) = draw_bmp(s, p, Rect::new(LIST.x, top, LIST.w, LIST.h)) {
                    gfx::text_c(s, &F_R16, 400, top + 120, &format!("Cannot show image: {e}"), c::AMBER);
                }
                return;
            }
            // Şeridin liste bölgesi dışına taşan satırlar kırpılmalı: önce çiz, sonra
            // üst/alt taşmaları kabuk bölgesine yazılmaz (region yalnız LIST'i kopyalar)
            if let Some((_, lines)) = view {
                let first = (scroll / LINE_H).max(0) as usize;
                for (i, l) in lines.iter().enumerate().skip(first) {
                    let y = top + 12 + (i as i32) * LINE_H - scroll + 17;
                    if y - LINE_H > top + LIST.h {
                        break;
                    }
                    gfx::text(s, &F_R16, 20, y, l, c::TX);
                }
                return;
            }
            if entries.is_empty() {
                gfx::text_c(s, &F_R18, 400, top + 120, "This folder is empty", c::MU);
                return;
            }
            let first = (scroll / ROW).max(0) as usize;
            for (i, e) in entries.iter().enumerate().skip(first) {
                let y = top + i as i32 * ROW - scroll;
                if y > top + LIST.h {
                    break;
                }
                if pressed == Some(i) {
                    gfx::fill(s, 0, y, W as i32, ROW, c::CARD2);
                }
                let (ic, col) = if e.dir { (Icon::Folder, c::AMBER) } else { (Icon::File, c::MU) };
                icons::draw(s, ic, 22, y + 12, 28, col, 2.0);
                gfx::text(s, &F_R18, 66, y + 33, &gfx::fit(&F_R18, &e.name, 560), c::TX);
                let right = if e.dir { ">".to_string() } else { sd::human(e.size) };
                let f = if e.dir { &F_B22 } else { &F_R14 };
                gfx::text_r(s, f, 780, y + 33, &right, c::MU);
                gfx::fill(s, 66, y + ROW - 1, W as i32 - 66, 1, gfx::rgb(0x182131));
            }
        });
        // Kaydırma çubuğu
        let max = self.max_scroll();
        if max > 0 {
            let h = (LIST.h * LIST.h / self.content_h()).max(30);
            let y = LIST.y + (LIST.h - h) * self.scroll / max;
            gfx::rrect(fb, W as i32 - 6, y, 4, h, 2, c::DIM);
        }
    }

    fn open(&mut self, i: usize) {
        let Some(e) = self.entries.get(i) else { return };
        let p = format!("{}/{}", self.path, e.name);
        if e.dir {
            self.path = p;
            self.load();
            return;
        }
        if e.name.to_ascii_lowercase().ends_with(".bmp") {
            match bmp_info(&p) {
                Ok(_) => {
                    self.view = Some((e.name.clone(), Vec::new()));
                    self.image = Some(p);
                    self.scroll = 0;
                    self.note.clear();
                }
                Err(err) => self.note = format!("Cannot show {}: {err}", e.name),
            }
            return;
        }
        if e.size > MAX_VIEW {
            self.note = format!("{} is too large to show ({})", e.name, sd::human(e.size));
            return;
        }
        match std::fs::read(&p) {
            Ok(b) => {
                let printable = b.iter().filter(|&&x| x >= 9 && x != 0x7f).count();
                if !b.is_empty() && printable * 10 < b.len() * 9 {
                    self.note = format!("{} is not a text file", e.name);
                    return;
                }
                let text = String::from_utf8_lossy(&b);
                self.view = Some((e.name.clone(), wrap(&text, 760)));
                self.scroll = 0;
                self.note.clear();
            }
            Err(err) => self.note = format!("Cannot open: {err}"),
        }
    }

    fn update_free(&mut self, cx: &Ctx) {
        if sd::mounted() {
            sd::refresh(&cx.shared);
        }
        self.free = match cx.shared.sd.lock().unwrap().as_ref() {
            Some(i) => format!("{} free", sd::human(i.free)),
            None => String::new(),
        };
    }

    fn back(&mut self) {
        if self.view.take().is_some() {
            self.image = None;
            self.note.clear();
            return;
        }
        if let Some(i) = self.path.rfind('/') {
            if self.path != sd::ROOT {
                self.path.truncate(i);
                if self.path.is_empty() || !self.path.starts_with(sd::ROOT) {
                    self.path = sd::ROOT.into();
                }
                self.load();
            }
        }
    }
}

/// BMP başlığı: (veri başı, genişlik, yükseklik (+ alttan yukarı), bayt/piksel)
fn bmp_info(p: &str) -> anyhow::Result<(u64, usize, i32, usize)> {
    use std::io::Read;
    let mut h = [0u8; 54];
    std::fs::File::open(p)?.read_exact(&mut h)?;
    let u32_at = |i: usize| u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
    if &h[0..2] != b"BM" {
        anyhow::bail!("not a BMP file");
    }
    let (off, w, hh) = (u32_at(10) as u64, u32_at(18) as i32, u32_at(22) as i32);
    let bpp = u16::from_le_bytes([h[28], h[29]]);
    let comp = u32_at(30);
    if !(bpp == 24 || bpp == 32) || !(comp == 0 || (comp == 3 && bpp == 32)) || w <= 0 || w > 4096 || hh == 0 || hh.abs() > 4096 {
        anyhow::bail!("only 24/32-bit uncompressed BMP");
    }
    Ok((off, w as usize, hh, bpp as usize / 8))
}

/// BMP'yi alana sığacak biçimde (gerekirse küçülterek) ortalayıp çizer.
/// Satır satır okunur: tüm resim belleğe alınmaz.
pub(crate) fn draw_bmp(fb: &mut Framebuffer, p: &str, area: Rect) -> anyhow::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let (off, w, h, bpp) = bmp_info(p)?;
    let ha = h.unsigned_abs() as usize;
    let row = (w * bpp).div_ceil(4) * 4;
    let k = (area.w as f32 / w as f32).min(area.h as f32 / ha as f32).min(1.0);
    let (dw, dh) = (((w as f32 * k) as i32).max(1), ((ha as f32 * k) as i32).max(1));
    let (x0, y0) = (area.x + (area.w - dw) / 2, area.y + (area.h - dh) / 2);
    let mut f = std::io::BufReader::with_capacity(4096, std::fs::File::open(p)?);
    let mut line = vec![0u8; row];
    let mut last_sy = usize::MAX;
    for dy in 0..dh {
        let sy = (dy as usize * ha / dh as usize).min(ha - 1);
        if sy != last_sy {
            let fy = if h > 0 { ha - 1 - sy } else { sy };
            f.seek(SeekFrom::Start(off + (fy * row) as u64))?;
            f.read_exact(&mut line)?;
            last_sy = sy;
        }
        let y = y0 + dy;
        if y < 0 || y >= fb.h as i32 {
            continue;
        }
        for dx in 0..dw {
            let sx = (dx as usize * w / dw as usize).min(w - 1) * bpp;
            let (b, g, r) = (line[sx] as u16, line[sx + 1] as u16, line[sx + 2] as u16);
            fb.buf[y as usize * W + (x0 + dx) as usize] = ((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3);
        }
    }
    Ok(())
}

/// Metni satırlara böler, genişliği aşan satırları sözcük sınırından kırar
fn wrap(text: &str, max_w: i32) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.replace('\t', "    ");
        if gfx::text_w(&F_R16, &line) <= max_w {
            out.push(line);
            continue;
        }
        let mut cur = String::new();
        for word in line.split_inclusive(' ') {
            if gfx::text_w(&F_R16, &cur) + gfx::text_w(&F_R16, word) > max_w && !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            // Tek başına sığmayan uzun sözcük: harf harf kır
            if gfx::text_w(&F_R16, word) > max_w {
                for ch in word.chars() {
                    if gfx::text_w(&F_R16, &cur) + gfx::text_w(&F_R16, ch.encode_utf8(&mut [0; 4])) > max_w {
                        out.push(std::mem::take(&mut cur));
                    }
                    cur.push(ch);
                }
            } else {
                cur.push_str(word);
            }
        }
        out.push(cur);
        if out.len() > 4000 {
            break;
        }
    }
    out
}

impl App for Files {
    fn enter(&mut self, fb: &mut Framebuffer, cx: &Ctx) {
        if !sd::mounted() {
            let _ = sd::mount(&cx.shared);
        }
        if sd::mounted() {
            self.load();
        }
        self.update_free(cx);
        self.draw_all(fb);
    }

    fn touch(&mut self, t: Touch, fb: &mut Framebuffer, cx: &Ctx) -> Action {
        if !sd::mounted() {
            match t {
                Touch::Down(x, y) if RETRY.hit(x, y) => {
                    self.retry_pressed = true;
                    self.draw_list(fb);
                }
                Touch::Up(x, y) if self.retry_pressed => {
                    self.retry_pressed = false;
                    if RETRY.hit(x, y) {
                        if let Err(e) = sd::mount(&cx.shared) {
                            self.note = format!("{e}");
                        } else {
                            self.load();
                            self.update_free(cx);
                        }
                    }
                    self.draw_all(fb);
                }
                _ => {}
            }
            return Action::None;
        }
        match t {
            Touch::Down(x, y) => {
                if UP_BTN.hit(x, y) && !(self.path == sd::ROOT && self.view.is_none()) {
                    self.back();
                    self.draw_all(fb);
                    return Action::None;
                }
                if LIST.hit(x, y) {
                    self.drag = Some((y, self.scroll));
                    self.dragging = false;
                    if self.view.is_none() {
                        let i = ((y - LIST.y + self.scroll) / ROW) as usize;
                        if i < self.entries.len() {
                            self.pressed = Some(i);
                            self.draw_list(fb);
                        }
                    }
                }
            }
            Touch::Move(_, y) => {
                if let Some((y0, s0)) = self.drag {
                    if (y - y0).abs() > 10 {
                        self.dragging = true;
                        self.pressed = None;
                    }
                    if self.dragging {
                        let ns = (s0 - (y - y0)).clamp(0, self.max_scroll());
                        if ns != self.scroll {
                            self.scroll = ns;
                            self.draw_list(fb);
                        }
                    }
                }
            }
            Touch::Up(..) => {
                let tapped = self.pressed.take();
                self.drag = None;
                if let (Some(i), false) = (tapped, self.dragging) {
                    self.open(i);
                    self.draw_all(fb);
                } else if tapped.is_some() {
                    self.draw_list(fb);
                }
            }
        }
        Action::None
    }
}
