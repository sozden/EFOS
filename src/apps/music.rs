//! Müzik: SD karttaki /music klasöründen (yoksa kökten) MP3/AAC/FLAC çalar.
//! Çalma radyo hizmetinin çözücüsü ve ses kartı üzerinden olur; uygulama
//! kapansa da sürer, parça bitince sıradakine geçer.

use super::{c, Action, App, Ctx, Rect, Strip, Touch, HEADER};
use crate::fonts::*;
use crate::gfx::{self, rgb};
use crate::icons::{self, Icon};
use crate::lcd::{Framebuffer, W};
use crate::radio::player::{file_idx, QUEUE};
use crate::radio::state::{Command, PlayState};
use crate::sd;

const BAR: Rect = Rect::new(0, HEADER, 800, 44);
const LIST: Rect = Rect::new(0, HEADER + 44, 800, 300);
const CARD: Rect = Rect::new(0, HEADER + 344, 800, 480 - HEADER - 344);
const ROW: i32 = 48;
const PREV: Rect = Rect::new(470, HEADER + 360, 70, 60);
const PLAY: Rect = Rect::new(546, HEADER + 360, 90, 60);
const NEXT: Rect = Rect::new(642, HEADER + 360, 70, 60);
const VOL_DN: Rect = Rect::new(724, HEADER + 352, 64, 36);
const VOL_UP: Rect = Rect::new(724, HEADER + 394, 64, 36);

fn is_audio(n: &str) -> bool {
    let l = n.to_ascii_lowercase();
    l.ends_with(".mp3") || l.ends_with(".aac") || l.ends_with(".flac")
}

/// Klasörü (en çok 2 alt düzey) tarar
fn scan(dir: &str, depth: u32, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut v: Vec<_> = rd.flatten().collect();
    v.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    for e in v {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "System Volume Information" {
            continue;
        }
        let p = format!("{dir}/{name}");
        let is_dir = e.metadata().map(|m| m.is_dir()).unwrap_or(false);
        if is_dir {
            if depth > 0 {
                scan(&p, depth - 1, out);
            }
        } else if is_audio(&name) && out.len() < 500 {
            out.push(p);
        }
    }
}

fn label(path: &str) -> String {
    let n = path.strip_prefix("/sd/music/").or_else(|| path.strip_prefix("/sd/")).unwrap_or(path);
    n.rsplit_once('.').map(|(a, _)| a).unwrap_or(n).to_string()
}

pub struct Music {
    strip: Strip,
    files: Vec<String>,
    folder: &'static str,
    scroll: i32,
    drag: Option<(i32, i32)>,
    dragging: bool,
    pressed: Option<usize>,
    btn: Option<Rect>,
    sig: String,
}

impl Music {
    pub fn new() -> Self {
        Self {
            strip: Strip::new(HEADER, (480 - HEADER) as usize),
            files: Vec::new(),
            folder: "/music",
            scroll: 0,
            drag: None,
            dragging: false,
            pressed: None,
            btn: None,
            sig: String::new(),
        }
    }

    fn load(&mut self) {
        self.files.clear();
        if std::fs::metadata("/sd/music").map(|m| m.is_dir()).unwrap_or(false) {
            scan("/sd/music", 2, &mut self.files);
            self.folder = "/music";
        }
        if self.files.is_empty() {
            scan(sd::ROOT, 1, &mut self.files);
            self.folder = "SD card";
        }
    }

    /// Çalan dosya bu listede mi (kuyruk bu listeyse)
    fn playing_index(&self) -> Option<usize> {
        let q = QUEUE.lock().unwrap();
        let i = file_idx()?;
        let p = q.get(i)?;
        self.files.iter().position(|f| f == p)
    }

    fn draw_bar(&mut self, fb: &mut Framebuffer) {
        let t = if sd::mounted() {
            format!("{} tracks · {}", self.files.len(), self.folder)
        } else {
            "No SD card".into()
        };
        self.strip.region(fb, BAR, rgb(0x101722), |s, o| {
            let y = BAR.y + o;
            gfx::fill(s, 0, y + BAR.h - 1, W as i32, 1, c::LINE);
            icons::draw(s, Icon::Music, 20, y + 10, 24, c::BLUE, 2.0);
            gfx::text(s, &F_B18, 56, y + 29, &t, c::TX);
            gfx::text_r(s, &F_R14, 784, y + 28, "MP3 · AAC · FLAC", c::MU);
        });
    }

    fn draw_list(&mut self, fb: &mut Framebuffer) {
        let (files, scroll, pressed) = (&self.files, self.scroll, self.pressed);
        let cur = self.playing_index();
        let mounted = sd::mounted();
        self.strip.region(fb, LIST, c::BG, |s, o| {
            let top = LIST.y + o;
            if !mounted {
                gfx::text_c(s, &F_R18, 400, top + 130, "Insert a FAT32 microSD card with music.", c::MU);
                return;
            }
            if files.is_empty() {
                gfx::text_c(s, &F_B18, 400, top + 120, "No music found", c::TX);
                gfx::text_c(s, &F_R16, 400, top + 148, "Copy .mp3 files to a /music folder on the SD card.", c::MU);
                return;
            }
            for (i, f) in files.iter().enumerate() {
                let y = top + i as i32 * ROW - scroll;
                if y + ROW < top {
                    continue;
                }
                if y > top + LIST.h {
                    break;
                }
                if pressed == Some(i) {
                    gfx::fill(s, 0, y, W as i32, ROW, c::CARD2);
                }
                let on = cur == Some(i);
                gfx::text_r(s, &F_R14, 46, y + 30, &format!("{}", i + 1), if on { c::BLUE } else { c::DIM });
                gfx::text(s, if on { &F_B18 } else { &F_R18 }, 62, y + 31, &gfx::fit(&F_R18, &label(f), 700), if on { c::BLUE } else { c::TX });
                gfx::fill(s, 62, y + ROW - 1, W as i32 - 62, 1, rgb(0x182131));
            }
        });
    }

    fn now(&self) -> (String, String, bool, u8) {
        let Some(r) = crate::radio::get() else { return ("No audio service".into(), String::new(), false, 0) };
        let n = r.shared.now.lock().unwrap().clone();
        let file = file_idx().is_some();
        let vol = r.shared.volume();
        if !file {
            let st = if r.playing() { format!("Radio: {}", n.station) } else { "Nothing playing".into() };
            return (st, "Tap a track to play".into(), false, vol);
        }
        let state = match n.state {
            PlayState::Playing => {
                let mut s = format!("Playing · {}", n.codec.label());
                if n.bitrate_kbps > 0 {
                    s += &format!(" · {} kbps", n.bitrate_kbps);
                }
                s
            }
            PlayState::Connecting | PlayState::Buffering => "Loading…".into(),
            PlayState::Error => format!("Error: {}", n.error),
            _ => "Stopped".into(),
        };
        let playing = matches!(n.state, PlayState::Playing | PlayState::Connecting | PlayState::Buffering);
        (n.station, state, playing, vol)
    }

    fn draw_card(&mut self, fb: &mut Framebuffer, force: bool) {
        let (title, state, playing, vol) = self.now();
        let has_card = crate::radio::get().is_some_and(|r| r.card.lock().unwrap().is_some());
        let sig = format!("{title}|{state}|{playing}|{vol}|{has_card}|{:?}", self.btn);
        if !force && sig == self.sig {
            return;
        }
        self.sig = sig;
        let btn = self.btn;
        self.strip.region(fb, CARD, rgb(0x121a28), |s, o| {
            let y = CARD.y + o;
            gfx::fill(s, 0, y, W as i32, 1, c::LINE);
            gfx::text(s, &F_B22, 20, y + 38, &gfx::fit(&F_B22, &title, 430), c::TX);
            let line = format!("{state} · Volume {vol}");
            gfx::text(s, &F_R16, 20, y + 64, &gfx::fit(&F_R16, &line, 430), c::MU);
            if !has_card {
                gfx::text(s, &F_R14, 20, y + 84, "No USB sound card: plug one into the hub", c::AMBER);
            }
            let b = |s: &mut Framebuffer, r: Rect, primary: bool| {
                let bg = if btn == Some(r) { rgb(0x33415a) } else if primary { rgb(0x2563c9) } else { c::CARD2 };
                gfx::rrect(s, r.x, r.y + o, r.w, r.h, 12, bg);
            };
            b(s, PREV, false);
            b(s, PLAY, true);
            b(s, NEXT, false);
            b(s, VOL_DN, false);
            b(s, VOL_UP, false);
            // Önceki / sonraki: üçgenler
            let (cy, px) = ((PREV.y + o + PREV.h / 2), PREV.x + PREV.w / 2);
            gfx::fill(s, px - 12, cy - 10, 3, 20, c::TX);
            gfx::tri(s, [(px + 10, cy - 10), (px + 10, cy + 10), (px - 8, cy)], c::TX);
            let nx = NEXT.x + NEXT.w / 2;
            gfx::fill(s, nx + 10, cy - 10, 3, 20, c::TX);
            gfx::tri(s, [(nx - 10, cy - 10), (nx - 10, cy + 10), (nx + 8, cy)], c::TX);
            let px = PLAY.x + PLAY.w / 2;
            if playing {
                gfx::fill(s, px - 10, cy - 10, 20, 20, c::TX);
            } else {
                gfx::tri(s, [(px - 8, cy - 13), (px - 8, cy + 13), (px + 13, cy)], c::TX);
            }
            gfx::text_c(s, &F_B22, VOL_DN.x + VOL_DN.w / 2, VOL_DN.y + o + 26, "−", c::TX);
            gfx::text_c(s, &F_B22, VOL_UP.x + VOL_UP.w / 2, VOL_UP.y + o + 27, "+", c::TX);
        });
    }

    fn send(&self, cmd: Command) {
        if let Some(r) = crate::radio::get() {
            r.send(cmd);
        }
    }

    fn play(&mut self, i: usize) {
        *QUEUE.lock().unwrap() = self.files.clone();
        self.send(Command::PlayFile(i));
    }

    fn press(&mut self, r: Rect) {
        let (_, _, playing, _) = self.now();
        let file = file_idx().is_some();
        if r == PLAY {
            if !file {
                if !self.files.is_empty() {
                    self.play(0);
                }
            } else if playing {
                self.send(Command::Stop);
            } else {
                self.send(Command::Toggle);
            }
        } else if r == PREV || r == NEXT {
            if file {
                self.send(if r == PREV { Command::Prev } else { Command::Next });
            }
        } else if r == VOL_DN {
            self.send(Command::VolumeDelta(-5));
        } else if r == VOL_UP {
            self.send(Command::VolumeDelta(5));
        }
    }
}

impl App for Music {
    fn enter(&mut self, fb: &mut Framebuffer, cx: &Ctx) {
        if !sd::mounted() {
            let _ = sd::mount(&cx.shared);
        }
        if sd::mounted() {
            self.load();
        }
        // Çalan parçayı görünür yap
        if let Some(i) = self.playing_index() {
            self.scroll = ((i as i32 - 2) * ROW).clamp(0, (self.files.len() as i32 * ROW - LIST.h).max(0));
        }
        self.draw_bar(fb);
        self.draw_list(fb);
        self.draw_card(fb, true);
    }

    fn tick(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        let before = self.sig.clone();
        self.draw_card(fb, false);
        if self.sig != before {
            // Parça değişmiş olabilir: listedeki vurgu da yenilensin
            self.draw_list(fb);
        }
    }

    fn touch(&mut self, t: Touch, fb: &mut Framebuffer, _cx: &Ctx) -> Action {
        let buttons = [PREV, PLAY, NEXT, VOL_DN, VOL_UP];
        match t {
            Touch::Down(x, y) => {
                if let Some(r) = buttons.into_iter().find(|r| r.hit(x, y)) {
                    self.btn = Some(r);
                    self.draw_card(fb, true);
                } else if LIST.hit(x, y) {
                    self.drag = Some((y, self.scroll));
                    self.dragging = false;
                    let i = ((y - LIST.y + self.scroll) / ROW) as usize;
                    if i < self.files.len() {
                        self.pressed = Some(i);
                        self.draw_list(fb);
                    }
                }
            }
            Touch::Move(_, y) => {
                if let Some((y0, s0)) = self.drag {
                    if (y - y0).abs() > 10 {
                        self.dragging = true;
                        if self.pressed.take().is_some() {
                            self.draw_list(fb);
                        }
                    }
                    if self.dragging {
                        let max = (self.files.len() as i32 * ROW - LIST.h).max(0);
                        let ns = (s0 - (y - y0)).clamp(0, max);
                        if ns != self.scroll {
                            self.scroll = ns;
                            self.draw_list(fb);
                        }
                    }
                }
            }
            Touch::Up(x, y) => {
                if let Some(r) = self.btn.take() {
                    if r.hit(x, y) {
                        self.press(r);
                    }
                    self.draw_card(fb, true);
                    return Action::None;
                }
                let tapped = self.pressed.take();
                let was_drag = self.dragging;
                self.drag = None;
                self.dragging = false;
                if let (Some(i), false) = (tapped, was_drag) {
                    self.play(i);
                }
                if tapped.is_some() {
                    self.draw_list(fb);
                }
            }
        }
        Action::None
    }
}
