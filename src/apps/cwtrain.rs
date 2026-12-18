//! CW Trainer: Koch yöntemiyle mors eğitimi.
//!
//! Copy: bir harf çalınır, ekrandaki harflerden doğrusuna dokunulur; doğruysa
//! sıradaki gelir, yanlışsa doğrusu gösterilip yeniden çalınır. Son 50 cevapta
//! %90'a ulaşınca bir sonraki derse geçmek önerilir.
//! Groups: 5 harflik 5 grup çalınır, sonra metin gösterilir.
//! Ayarlar (ders, hız, etkin hız, ton) bu oturum boyunca saklanır.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::{c, App, Action, Ctx, Rect, Strip, Touch, HEADER};
use crate::cw::{self, Params, KOCH};
use crate::fonts::*;
use crate::gfx;
use crate::lcd::Framebuffer;

#[derive(Clone, Copy)]
struct Settings {
    lesson: usize,
    wpm: u32,
    eff: u32,
    tone: u32,
    groups: bool,
}

static SETTINGS: Mutex<Settings> = Mutex::new(Settings { lesson: 2, wpm: 20, eff: 12, tone: 600, groups: false });

const CTL_Y: i32 = HEADER + 12;
const CTL_H: i32 = 62;
const MID_Y: i32 = CTL_Y + CTL_H + 10;
const MID_H: i32 = 96;
const GRID_Y: i32 = MID_Y + MID_H + 10;
const COLS: usize = 10;
const KW: i32 = 74;
const KH: i32 = 52;

fn ctl_rect(i: usize) -> Rect {
    Rect::new(12 + i as i32 * 196, CTL_Y, 188, CTL_H)
}
fn minus_rect(i: usize) -> Rect {
    let r = ctl_rect(i);
    Rect::new(r.x + 4, r.y + 14, 48, r.h - 18)
}
fn plus_rect(i: usize) -> Rect {
    let r = ctl_rect(i);
    Rect::new(r.x + r.w - 52, r.y + 14, 48, r.h - 18)
}
fn key_rect(i: usize) -> Rect {
    Rect::new(12 + (i % COLS) as i32 * (KW + 4), GRID_Y + (i / COLS) as i32 * (KH + 6), KW, KH)
}
const PLAY: Rect = Rect::new(456, MID_Y + 10, 156, 76);
const MODE: Rect = Rect::new(624, MID_Y + 10, 164, 76);
// Groups modunda
const SHOW: Rect = Rect::new(456, GRID_Y + 160, 156, 64);

fn rand(n: usize) -> usize {
    (unsafe { esp_idf_svc::sys::esp_random() } as usize) % n.max(1)
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Minus(usize),
    Plus(usize),
    Key(usize),
    Play,
    Mode,
    Show,
}

pub struct CwTrainer {
    strip: Strip,
    s: Settings,
    /// Çalınan (cevap bekleyen) harf
    cur: Option<char>,
    /// Son cevap: (dokunulan, doğru harf)
    last: Option<(char, char)>,
    hist: VecDeque<bool>,
    /// Bu zamanda sıradaki harf çalınsın
    next_at: Option<Instant>,
    group_text: String,
    shown: bool,
    pressed: Option<Hit>,
    radio_was_playing: bool,
    no_card: bool,
    cw_gen: u32,
    busy: bool,
}

impl CwTrainer {
    pub fn new() -> Self {
        Self {
            strip: Strip::new(HEADER, (480 - HEADER) as usize),
            s: *SETTINGS.lock().unwrap(),
            cur: None,
            last: None,
            hist: VecDeque::new(),
            next_at: None,
            group_text: String::new(),
            shown: false,
            pressed: None,
            radio_was_playing: false,
            no_card: false,
            cw_gen: 0,
            busy: false,
        }
    }

    fn chars(&self) -> Vec<char> {
        KOCH.chars().take(self.s.lesson).collect()
    }

    fn params(&self) -> Params {
        Params { wpm: self.s.wpm, eff: self.s.eff, tone_hz: self.s.tone }
    }

    fn play(&mut self, text: &str) {
        self.no_card = !cw::play(text, self.params());
        self.busy = !self.no_card;
    }

    fn next_char(&mut self) {
        let set = self.chars();
        // Yeni öğrenilen harf daha sık gelsin
        let ch = if set.len() > 2 && rand(10) < 3 { *set.last().unwrap() } else { set[rand(set.len())] };
        self.cur = Some(ch);
        self.play(&ch.to_string());
    }

    fn new_groups(&mut self) {
        let set = self.chars();
        let mut t = String::new();
        for g in 0..5 {
            if g > 0 {
                t.push(' ');
            }
            for _ in 0..5 {
                t.push(set[rand(set.len())]);
            }
        }
        self.group_text = t;
        self.shown = false;
        let txt = self.group_text.clone();
        self.play(&txt);
    }

    fn accuracy(&self) -> Option<u32> {
        if self.hist.is_empty() {
            return None;
        }
        Some((self.hist.iter().filter(|b| **b).count() * 100 / self.hist.len()) as u32)
    }

    fn adjust(&mut self, i: usize, d: i32) {
        let s = &mut self.s;
        match i {
            0 => {
                s.lesson = (s.lesson as i32 + d).clamp(2, KOCH.len() as i32) as usize;
                self.hist.clear();
                self.last = None;
            }
            1 => {
                s.wpm = (s.wpm as i32 + d).clamp(10, 40) as u32;
                s.eff = s.eff.min(s.wpm);
            }
            2 => s.eff = (s.eff as i32 + d).clamp(5, s.wpm as i32) as u32,
            _ => s.tone = (s.tone as i32 + d * 50).clamp(400, 1000) as u32,
        }
        *SETTINGS.lock().unwrap() = *s;
    }

    fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        for i in 0..4 {
            if minus_rect(i).hit(x, y) {
                return Some(Hit::Minus(i));
            }
            if plus_rect(i).hit(x, y) {
                return Some(Hit::Plus(i));
            }
        }
        if PLAY.hit(x, y) {
            return Some(Hit::Play);
        }
        if MODE.hit(x, y) {
            return Some(Hit::Mode);
        }
        if self.s.groups {
            if SHOW.hit(x, y) {
                return Some(Hit::Show);
            }
        } else if let Some(i) = (0..self.s.lesson).find(|&i| key_rect(i).hit(x, y)) {
            return Some(Hit::Key(i));
        }
        None
    }

    fn draw(&mut self, fb: &mut Framebuffer) {
        let s = self.s;
        let set = self.chars();
        let (last, cur, pressed, acc, n) = (self.last, self.cur, self.pressed, self.accuracy(), self.hist.len());
        let (busy, no_card, shown) = (self.busy, self.no_card, self.shown);
        let group_text = self.group_text.clone();
        self.strip.draw(fb, |f| {
            let o = -HEADER;
            super::clear_area(f, o);
            let pbg = |h: Hit| if pressed == Some(h) { gfx::rgb(0x33415a) } else { c::CARD2 };

            // --- Ayarlar ---
            let vals = [
                ("LESSON", format!("{}", s.lesson)),
                ("SPEED WPM", format!("{}", s.wpm)),
                ("EFFECTIVE", format!("{}", s.eff)),
                ("TONE Hz", format!("{}", s.tone)),
            ];
            for (i, (label, v)) in vals.iter().enumerate() {
                let r = ctl_rect(i);
                gfx::rrect(f, r.x, r.y + o, r.w, r.h, 10, c::CARD);
                gfx::text_c(f, &F_B14, r.x + r.w / 2, r.y + 16 + o, label, c::MU);
                gfx::text_c(f, &F_B22, r.x + r.w / 2, r.y + 48 + o, v, c::TX);
                for (rr, t, h) in [(minus_rect(i), "-", Hit::Minus(i)), (plus_rect(i), "+", Hit::Plus(i))] {
                    gfx::rrect(f, rr.x, rr.y + o, rr.w, rr.h, 8, pbg(h));
                    gfx::text_c(f, &F_B22, rr.x + rr.w / 2, rr.y + rr.h / 2 + 8 + o, t, c::TX);
                }
            }

            // --- Orta şerit ---
            gfx::rrect(f, 12, MID_Y + o, 432, MID_H, 12, c::CARD);
            if no_card {
                gfx::text(f, &F_B18, 30, MID_Y + 44 + o, "No USB sound card", c::AMBER);
                gfx::text(f, &F_R14, 30, MID_Y + 68 + o, "Plug in the sound card to hear CW", c::MU);
            } else if s.groups {
                gfx::text(f, &F_B18, 30, MID_Y + 40 + o, "Groups: 5 × 5 characters", c::TX);
                let t = if busy { "Playing… copy on paper" } else if shown { "Compare with your copy" } else { "Tap Play, then Show" };
                gfx::text(f, &F_R16, 30, MID_Y + 68 + o, t, c::MU);
            } else {
                match last {
                    Some((tap, right)) => {
                        let ok = tap == right;
                        let col = if ok { c::GREEN } else { c::RED };
                        gfx::text(f, &F_B28, 34, MID_Y + 60 + o, &right.to_string(), col);
                        let code = cw::code(right).unwrap_or("").replace('.', "·").replace('-', "−");
                        gfx::text(f, &F_B22, 80, MID_Y + 58 + o, &code, col);
                        if !ok {
                            gfx::text(f, &F_R14, 34, MID_Y + 84 + o, &format!("you tapped {tap}"), c::MU);
                        }
                    }
                    None => {
                        let t = if cur.is_some() { "Listen and tap the character" } else { "Tap Start" };
                        gfx::text(f, &F_B18, 30, MID_Y + 56 + o, t, c::TX);
                    }
                }
                let score = match acc {
                    Some(a) => format!("{a}% of last {n}"),
                    None => "no answers yet".into(),
                };
                gfx::text_r(f, &F_B18, 428, MID_Y + 40 + o, &score, if acc.unwrap_or(0) >= 90 { c::GREEN } else { c::TX });
                if acc.unwrap_or(0) >= 90 && n >= 50 && s.lesson < KOCH.len() {
                    gfx::text_r(f, &F_R14, 428, MID_Y + 64 + o, "Ready for the next lesson (+)", c::GREEN);
                } else if s.lesson > 2 {
                    gfx::text_r(f, &F_R14, 428, MID_Y + 64 + o, &format!("new: {}", set.last().unwrap()), c::AMBER);
                }
            }
            let play_label = if s.groups {
                if busy { "Stop" } else { "Play" }
            } else if cur.is_some() {
                "Replay"
            } else {
                "Start"
            };
            gfx::rrect(f, PLAY.x, PLAY.y + o, PLAY.w, PLAY.h, 12, if pressed == Some(Hit::Play) { gfx::rgb(0x33415a) } else { c::BLUE });
            gfx::text_c(f, &F_B22, PLAY.x + PLAY.w / 2, PLAY.y + 46 + o, play_label, c::TX);
            gfx::rrect(f, MODE.x, MODE.y + o, MODE.w, MODE.h, 12, pbg(Hit::Mode));
            gfx::text_c(f, &F_R14, MODE.x + MODE.w / 2, MODE.y + 28 + o, "MODE", c::MU);
            gfx::text_c(f, &F_B22, MODE.x + MODE.w / 2, MODE.y + 56 + o, if s.groups { "Groups" } else { "Copy" }, c::TX);

            // --- Alt bölüm ---
            if s.groups {
                gfx::rrect(f, 12, GRID_Y + o, 776, 150, 12, c::CARD);
                if shown && !group_text.is_empty() {
                    gfx::text_c(f, &F_B28, 400, GRID_Y + 88 + o, &group_text, c::TX);
                } else {
                    gfx::text_c(f, &F_R18, 400, GRID_Y + 84 + o, "Text is hidden until you tap Show", c::DIM);
                }
                gfx::rrect(f, SHOW.x, SHOW.y + o, SHOW.w, SHOW.h, 12, pbg(Hit::Show));
                gfx::text_c(f, &F_B22, SHOW.x + SHOW.w / 2, SHOW.y + 40 + o, "Show", c::TX);
                gfx::text(f, &F_R14, 24, GRID_Y + 196 + o, &format!("Characters: {}", set.iter().collect::<String>()), c::MU);
            } else {
                for (i, ch) in set.iter().enumerate() {
                    let r = key_rect(i);
                    let newest = i + 1 == set.len() && set.len() > 2;
                    gfx::rrect(f, r.x, r.y + o, r.w, r.h, 8, pbg(Hit::Key(i)));
                    gfx::text_c(f, &F_B22, r.x + r.w / 2, r.y + 35 + o, &ch.to_string(), if newest { c::AMBER } else { c::TX });
                }
            }
        });
    }
}

impl App for CwTrainer {
    fn enter(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        // Radyo çalıyorsa sustur; çıkışta yeniden başlatılır
        if let Some(r) = crate::radio::get() {
            if r.playing() {
                self.radio_was_playing = true;
                r.send(crate::radio::state::Command::Stop);
            }
        }
        self.cw_gen = cw::generation();
        self.draw(fb);
    }

    fn tick(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        let g = cw::generation();
        let mut dirty = false;
        if g != self.cw_gen {
            self.cw_gen = g;
            self.busy = cw::busy();
            dirty = true;
        }
        if self.next_at.is_some_and(|t| Instant::now() >= t) {
            self.next_at = None;
            self.last = None;
            self.next_char();
            dirty = true;
        }
        if dirty {
            self.draw(fb);
        }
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
                    match p.unwrap() {
                        Hit::Minus(i) => self.adjust(i, -1),
                        Hit::Plus(i) => self.adjust(i, 1),
                        Hit::Mode => {
                            cw::stop();
                            self.s.groups = !self.s.groups;
                            *SETTINGS.lock().unwrap() = self.s;
                            self.cur = None;
                            self.last = None;
                            self.next_at = None;
                            self.busy = false;
                        }
                        Hit::Play => {
                            if self.s.groups {
                                if self.busy {
                                    cw::stop();
                                    self.busy = false;
                                } else {
                                    self.new_groups();
                                }
                            } else if let Some(ch) = self.cur {
                                self.play(&ch.to_string());
                            } else {
                                self.next_char();
                            }
                        }
                        Hit::Show => self.shown = true,
                        Hit::Key(i) => {
                            if let (Some(right), None) = (self.cur, self.next_at) {
                                let tap = self.chars()[i];
                                let ok = tap == right;
                                self.last = Some((tap, right));
                                self.hist.push_back(ok);
                                if self.hist.len() > 50 {
                                    self.hist.pop_front();
                                }
                                if ok {
                                    self.next_at = Some(Instant::now() + Duration::from_millis(500));
                                } else {
                                    // Doğrusunu yeniden dinlet, sonra sıradaki
                                    self.play(&right.to_string());
                                    self.next_at = Some(Instant::now() + Duration::from_millis(1800));
                                }
                            }
                        }
                    }
                }
                self.draw(fb);
            }
            Touch::Move(..) => {}
        }
        Action::None
    }
}

impl Drop for CwTrainer {
    fn drop(&mut self) {
        cw::stop();
        if self.radio_was_playing {
            if let Some(r) = crate::radio::get() {
                r.send(crate::radio::state::Command::Toggle);
            }
        }
    }
}
