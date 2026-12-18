//! Notlar: SD karttaki /sd/notes klasöründe düz metin notlar. Liste ve
//! ekran klavyeli basit düzenleyici. Kapatınca / geri dönünce kaydedilir.

use super::kbd::{Kbd, Key, KB_Y};
use super::{button, c, Action, App, Btn, Ctx, Rect, Strip, Touch, HEADER};
use crate::fonts::*;
use crate::gfx;
use crate::icons::{self, Icon};
use crate::lcd::{Framebuffer, W};
use crate::sd;

const DIR: &str = "/sd/notes";
const BAR: Rect = Rect::new(0, HEADER, 800, 52);
const BODY_Y: i32 = HEADER + 52;
const ROW: i32 = 58;
const LINE_H: i32 = 27;
const TEXT_X: i32 = 20;
const TEXT_W: i32 = 760;
const MAX_LEN: usize = 32 * 1024;

const NEW_BTN: Rect = Rect::new(640, HEADER + 7, 148, 38);
const BACK_BTN: Rect = Rect::new(8, HEADER + 7, 100, 38);
const KEYS_BTN: Rect = Rect::new(560, HEADER + 7, 110, 38);
const DEL_BTN: Rect = Rect::new(678, HEADER + 7, 110, 38);

struct Item {
    file: String,
    title: String,
    size: u64,
}

pub struct Notes {
    strip: Strip,
    kbd: Option<Kbd>,
    items: Vec<Item>,
    /// Açık not: dosya adı (yeni notta None) ve metin
    edit: Option<(Option<String>, String)>,
    dirty: bool,
    kb_on: bool,
    scroll: i32,
    drag: Option<(i32, i32)>,
    dragging: bool,
    pressed: Option<usize>,
    btn: Option<Rect>,
    confirm_del: bool,
    note: String,
}

fn title_of(text: &str) -> String {
    let t = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if t.is_empty() { "Empty note".into() } else { t.chars().take(60).collect() }
}

/// Metni satırlara kırar; satır sonları korunur
fn wrap(text: &str) -> Vec<String> {
    let f = &F_R18;
    let mut out = Vec::new();
    for raw in text.split('\n') {
        let mut cur = String::new();
        for word in raw.split_inclusive(' ') {
            if !cur.is_empty() && gfx::text_w(f, &cur) + gfx::text_w(f, word.trim_end()) > TEXT_W {
                out.push(std::mem::take(&mut cur));
            }
            if gfx::text_w(f, word) > TEXT_W {
                for ch in word.chars() {
                    let mut b = [0u8; 4];
                    if gfx::text_w(f, &cur) + gfx::text_w(f, ch.encode_utf8(&mut b)) > TEXT_W {
                        out.push(std::mem::take(&mut cur));
                    }
                    cur.push(ch);
                }
            } else {
                cur.push_str(word);
            }
        }
        out.push(cur);
    }
    out
}

impl Notes {
    pub fn new() -> Self {
        Self {
            strip: Strip::new(HEADER, (480 - HEADER) as usize),
            kbd: None,
            items: Vec::new(),
            edit: None,
            dirty: false,
            kb_on: true,
            scroll: 0,
            drag: None,
            dragging: false,
            pressed: None,
            btn: None,
            confirm_del: false,
            note: String::new(),
        }
    }

    fn load(&mut self) {
        self.items.clear();
        let _ = std::fs::create_dir_all(DIR);
        let Ok(rd) = std::fs::read_dir(DIR) else {
            self.note = "Cannot read /sd/notes".into();
            return;
        };
        for e in rd.flatten() {
            let file = e.file_name().to_string_lossy().to_string();
            if !file.to_ascii_lowercase().ends_with(".txt") {
                continue;
            }
            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
            let head = std::fs::read(format!("{DIR}/{file}"))
                .map(|b| String::from_utf8_lossy(&b[..b.len().min(400)]).to_string())
                .unwrap_or_default();
            self.items.push(Item { file, title: title_of(&head), size });
        }
        // Adlar zaman damgası: yeniler üstte
        self.items.sort_by(|a, b| b.file.cmp(&a.file));
        self.note.clear();
    }

    fn open(&mut self, i: Option<usize>) {
        let (file, text) = match i.and_then(|i| self.items.get(i)) {
            Some(it) => {
                let t = std::fs::read(format!("{DIR}/{}", it.file))
                    .map(|b| String::from_utf8_lossy(&b).to_string())
                    .unwrap_or_default();
                (Some(it.file.clone()), t)
            }
            None => (None, String::new()),
        };
        self.edit = Some((file, text));
        self.dirty = false;
        self.kb_on = true;
        self.confirm_del = false;
        self.scroll = i32::MAX;
        if self.kbd.is_none() {
            self.kbd = Some(Kbd::new());
        }
    }

    /// Açık notu kaydeder (boşsa siler)
    fn save(&mut self) {
        let Some((file, text)) = self.edit.as_mut() else { return };
        if !self.dirty {
            return;
        }
        let empty = text.trim().is_empty();
        if empty {
            if let Some(f) = file.take() {
                let _ = std::fs::remove_file(format!("{DIR}/{f}"));
            }
        } else {
            let name = file.get_or_insert_with(|| {
                let t = super::tm(super::now_secs(), 0);
                format!("{:04}{:02}{:02}-{:02}{:02}{:02}.txt", t.year, t.mon, t.mday, t.h, t.m, t.s)
            });
            let _ = std::fs::create_dir_all(DIR);
            if let Err(e) = std::fs::write(format!("{DIR}/{name}"), text.as_bytes()) {
                log::warn!("Not kaydedilemedi: {e}");
                self.note = format!("Save failed: {e}");
                return;
            }
            log::info!("Not kaydedildi: {name} ({} bayt)", text.len());
        }
        self.dirty = false;
    }

    fn close_editor(&mut self) {
        self.save();
        self.edit = None;
        self.kbd = None;
        self.scroll = 0;
        self.load();
    }

    fn body_bottom(&self) -> i32 {
        if self.edit.is_some() && self.kb_on { KB_Y } else { 480 }
    }

    fn draw_bar(&mut self, fb: &mut Framebuffer) {
        let btn = self.btn;
        let editing = self.edit.is_some();
        let title = match &self.edit {
            Some((_, t)) => title_of(t),
            None => format!("{} notes", self.items.len()),
        };
        let note = self.note.clone();
        let (kb_on, confirm) = (self.kb_on, self.confirm_del);
        self.strip.region(fb, BAR, gfx::rgb(0x101722), |s, o| {
            let y = BAR.y + o;
            gfx::fill(s, 0, y + BAR.h - 1, W as i32, 1, c::LINE);
            let st = |r: Rect, base: Btn| if btn == Some(r) { Btn::Pressed } else { base };
            let sh = |r: Rect| Rect::new(r.x, r.y + o, r.w, r.h);
            if editing {
                button(s, sh(BACK_BTN), "< Notes", st(BACK_BTN, Btn::Normal));
                let t = if note.is_empty() { title } else { note };
                gfx::text(s, &F_B18, 124, y + 33, &gfx::fit(&F_B18, &t, 420), c::TX);
                button(s, sh(KEYS_BTN), if kb_on { "Hide keys" } else { "Keyboard" }, st(KEYS_BTN, Btn::Normal));
                button(s, sh(DEL_BTN), if confirm { "Sure?" } else { "Delete" }, st(DEL_BTN, Btn::Danger));
            } else {
                icons::draw(s, Icon::Note, 20, y + 13, 26, c::AMBER, 2.0);
                let t = if note.is_empty() { title } else { note };
                gfx::text(s, &F_B18, 60, y + 33, &t, c::TX);
                button(s, sh(NEW_BTN), "+ New note", st(NEW_BTN, Btn::Primary));
            }
        });
    }

    fn draw_body(&mut self, fb: &mut Framebuffer) {
        let bottom = self.body_bottom();
        let area = Rect::new(0, BODY_Y, 800, bottom - BODY_Y);
        if !sd::mounted() {
            self.strip.region(fb, area, c::BG, |s, o| {
                icons::draw(s, Icon::Sd, 368, 150 + o, 64, c::DIM, 1.6);
                gfx::text_c(s, &F_B22, 400, 258 + o, "No SD card", c::TX);
                gfx::text_c(s, &F_R16, 400, 284 + o, "Notes are kept in /notes on a FAT32 microSD card.", c::MU);
            });
            return;
        }
        if let Some((_, text)) = &self.edit {
            let lines = wrap(text);
            let vis = (area.h - 16) / LINE_H;
            let max = (lines.len() as i32 - vis).max(0) * LINE_H;
            self.scroll = self.scroll.clamp(0, max);
            let scroll = self.scroll;
            self.strip.region(fb, area, c::BG, |s, o| {
                let top = area.y + o + 8;
                let first = (scroll / LINE_H) as usize;
                let mut last = (0, top);
                for (i, l) in lines.iter().enumerate().skip(first) {
                    let y = top + (i as i32) * LINE_H - scroll;
                    if y + LINE_H > top + area.h - 8 {
                        break;
                    }
                    let x = gfx::text(s, &F_R18, TEXT_X, y + 20, l, c::TX);
                    last = (x, y);
                }
                // İmleç: metnin sonunda
                if lines.len() as i32 * LINE_H - scroll <= area.h - 16 {
                    gfx::fill(s, last.0 + 1, last.1 + 3, 2, 22, c::BLUE);
                }
                if text.is_empty() {
                    gfx::text(s, &F_R18, TEXT_X + 8, top + 20, "Start typing…", c::DIM);
                }
            });
            return;
        }
        let (items, scroll, pressed) = (&self.items, self.scroll, self.pressed);
        self.strip.region(fb, area, c::BG, |s, o| {
            let top = area.y + o;
            if items.is_empty() {
                gfx::text_c(s, &F_R18, 400, top + 140, "No notes yet. Tap \"+ New note\".", c::MU);
                return;
            }
            for (i, it) in items.iter().enumerate() {
                let y = top + i as i32 * ROW - scroll;
                if y + ROW < top {
                    continue;
                }
                if y > top + area.h {
                    break;
                }
                if pressed == Some(i) {
                    gfx::fill(s, 0, y, W as i32, ROW, c::CARD2);
                }
                gfx::text(s, &F_R18, 22, y + 26, &gfx::fit(&F_R18, &it.title, 600), c::TX);
                // 20261218-143015.txt → 2026-12-18 14:30
                let f = &it.file;
                let when = if f.len() >= 15 {
                    format!("{}-{}-{} {}:{} UTC", &f[0..4], &f[4..6], &f[6..8], &f[9..11], &f[11..13])
                } else {
                    f.clone()
                };
                gfx::text(s, &F_R14, 22, y + 47, &when, c::MU);
                gfx::text_r(s, &F_R14, 780, y + 34, &sd::human(it.size), c::MU);
                gfx::fill(s, 22, y + ROW - 1, W as i32 - 22, 1, gfx::rgb(0x182131));
            }
        });
    }

    fn draw_all(&mut self, fb: &mut Framebuffer) {
        self.draw_bar(fb);
        self.draw_body(fb);
        if self.edit.is_some() && self.kb_on {
            if let Some(k) = self.kbd.as_mut() {
                k.draw(fb);
            }
        }
    }

    fn type_key(&mut self, k: Key, fb: &mut Framebuffer) {
        let Some((_, text)) = self.edit.as_mut() else { return };
        match k {
            Key::Char(ch) if text.len() < MAX_LEN => text.push(ch),
            Key::Enter if text.len() < MAX_LEN => text.push('\n'),
            Key::Back => {
                text.pop();
            }
            _ => return,
        }
        self.dirty = true;
        self.confirm_del = false;
        self.scroll = i32::MAX;
        self.draw_body(fb);
        if text_title_changed(self) {
            self.draw_bar(fb);
        }
    }

    fn bar_buttons(&self) -> Vec<Rect> {
        if self.edit.is_some() { vec![BACK_BTN, KEYS_BTN, DEL_BTN] } else { vec![NEW_BTN] }
    }

    fn press_button(&mut self, r: Rect, fb: &mut Framebuffer) {
        if r == NEW_BTN {
            self.open(None);
        } else if r == BACK_BTN {
            self.close_editor();
        } else if r == KEYS_BTN {
            self.kb_on = !self.kb_on;
            self.scroll = i32::MAX;
        } else if r == DEL_BTN {
            if !self.confirm_del {
                self.confirm_del = true;
            } else {
                if let Some((Some(f), _)) = &self.edit {
                    let _ = std::fs::remove_file(format!("{DIR}/{f}"));
                    log::info!("Not silindi: {f}");
                }
                self.dirty = false;
                self.edit = None;
                self.kbd = None;
                self.confirm_del = false;
                self.scroll = 0;
                self.load();
            }
        }
        self.draw_all(fb);
    }
}

/// Başlık (ilk satır) yazarken değişebilir: her tuşta çubuğu yenilemek yerine
/// yalnız metnin ilk satırındayken yenile
fn text_title_changed(n: &Notes) -> bool {
    n.edit.as_ref().is_some_and(|(_, t)| !t.contains('\n') || t.ends_with('\n'))
}

impl App for Notes {
    fn enter(&mut self, fb: &mut Framebuffer, cx: &Ctx) {
        if !sd::mounted() {
            let _ = sd::mount(&cx.shared);
        }
        if sd::mounted() {
            self.load();
        }
        self.draw_all(fb);
    }

    fn touch(&mut self, t: Touch, fb: &mut Framebuffer, _cx: &Ctx) -> Action {
        if !sd::mounted() {
            return Action::None;
        }
        // Klavye
        if self.edit.is_some() && self.kb_on {
            let on_kb = match t {
                Touch::Down(_, y) => Kbd::hit(y),
                _ => self.drag.is_none() && self.btn.is_none(),
            };
            if on_kb {
                if let Some(k) = self.kbd.as_mut().and_then(|k| k.touch(t, fb)) {
                    self.type_key(k, fb);
                }
                return Action::None;
            }
        }
        match t {
            Touch::Down(x, y) => {
                if let Some(r) = self.bar_buttons().into_iter().find(|r| r.hit(x, y)) {
                    self.btn = Some(r);
                    self.draw_bar(fb);
                    return Action::None;
                }
                if y >= BODY_Y && y < self.body_bottom() {
                    self.drag = Some((y, self.scroll));
                    self.dragging = false;
                    if self.edit.is_none() {
                        let i = ((y - BODY_Y + self.scroll) / ROW) as usize;
                        if i < self.items.len() {
                            self.pressed = Some(i);
                            self.draw_body(fb);
                        }
                    }
                }
            }
            Touch::Move(_, y) => {
                if let Some((y0, s0)) = self.drag {
                    if (y - y0).abs() > 10 {
                        self.dragging = true;
                        if self.pressed.take().is_some() {
                            self.draw_body(fb);
                        }
                    }
                    if self.dragging {
                        // Düzenleyicide kaydırma sınırı çizerken uygulanır
                        let max = if self.edit.is_some() {
                            i32::MAX / 2
                        } else {
                            (self.items.len() as i32 * ROW - (480 - BODY_Y)).max(0)
                        };
                        let ns = (s0.min(max) - (y - y0)).clamp(0, max);
                        if ns != self.scroll {
                            self.scroll = ns;
                            self.draw_body(fb);
                        }
                    }
                }
            }
            Touch::Up(x, y) => {
                if let Some(r) = self.btn.take() {
                    if r.hit(x, y) {
                        self.press_button(r, fb);
                    } else {
                        self.draw_bar(fb);
                    }
                    return Action::None;
                }
                let tapped = self.pressed.take();
                let was_drag = self.dragging;
                self.drag = None;
                self.dragging = false;
                if was_drag {
                    return Action::None;
                }
                if self.edit.is_some() {
                    // Metne dokunmak klavyeyi açar
                    if !self.kb_on {
                        self.kb_on = true;
                        self.scroll = i32::MAX;
                        self.draw_all(fb);
                    }
                } else if let Some(i) = tapped {
                    self.open(Some(i));
                    self.draw_all(fb);
                }
            }
        }
        Action::None
    }
}

impl Drop for Notes {
    fn drop(&mut self) {
        self.save();
    }
}
