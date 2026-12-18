//! DX Cluster: canlı DX ilanları, banda göre süzme.

use std::time::{Duration, Instant};

use super::{c, App, Action, Ctx, Rect, Strip, Touch, HEADER};
use crate::dx;
use crate::fonts::*;
use crate::gfx;
use crate::lcd::Framebuffer;

const BANDS: [&str; 12] = ["All", "160", "80", "60", "40", "30", "20", "17", "15", "12", "10", "6"];
const FY: i32 = HEADER + 10;
const FH: i32 = 40;
const LIST_Y: i32 = FY + FH + 10;
const ROW: i32 = 30;
const ROWS: usize = 11;
const STATUS_Y: i32 = 474;

fn band_rect(i: usize) -> Rect {
    let w = 60;
    Rect::new(16 + i as i32 * (w + 4), FY, w, FH)
}

pub struct DxApp {
    strip: Strip,
    band: usize,
    gen: u32,
    pressed: Option<usize>,
    minute: u64,
    started: Instant,
    last_draw: Instant,
}

impl DxApp {
    pub fn new() -> Self {
        Self {
            strip: Strip::new(HEADER, (480 - HEADER) as usize),
            band: 0,
            gen: u32::MAX,
            pressed: None,
            minute: 0,
            started: Instant::now(),
            last_draw: Instant::now() - Duration::from_secs(2),
        }
    }

    fn draw(&mut self, fb: &mut Framebuffer) {
        self.last_draw = Instant::now();
        let (spots, status, total): (Vec<dx::Spot>, String, usize) = {
            let st = dx::store().lock().unwrap();
            let want = BANDS[self.band];
            let list = st
                .spots
                .iter()
                .filter(|s| self.band == 0 || dx::band(s.khz) == Some(want))
                .take(ROWS)
                .cloned()
                .collect();
            (list, format!("{} · {}", st.host, st.status), st.spots.len())
        };
        let (band, pressed) = (self.band, self.pressed);
        self.strip.draw(fb, |s| {
            let o = -HEADER;
            super::clear_area(s, o);
            // Bant tuşları
            for (i, b) in BANDS.iter().enumerate() {
                let r = band_rect(i);
                let sel = i == band;
                let bg = if sel { c::BLUE } else if pressed == Some(i) { gfx::rgb(0x33415a) } else { c::CARD2 };
                gfx::rrect(s, r.x, r.y + o, r.w, r.h, 8, bg);
                gfx::text_c(s, &F_B16, r.x + r.w / 2, r.y + 26 + o, b, c::TX);
            }
            // Başlık satırı
            let hy = LIST_Y + 14 + o;
            for (x, t, right) in [(20, "UTC", false), (160, "kHz", true), (176, "DX", false), (300, "COUNTRY", false), (486, "COMMENT", false), (780, "SPOTTER", true)] {
                if right {
                    gfx::text_r(s, &F_B14, x, hy, t, c::DIM);
                } else {
                    gfx::text(s, &F_B14, x, hy, t, c::DIM);
                }
            }
            if spots.is_empty() {
                let msg = if total == 0 { "Waiting for spots…" } else { "No spots on this band yet" };
                gfx::text_c(s, &F_R18, 400, 280 + o, msg, c::MU);
            }
            for (i, sp) in spots.iter().enumerate() {
                let y = LIST_Y + 24 + i as i32 * ROW + o;
                if i % 2 == 0 {
                    gfx::fill(s, 12, y, 776, ROW, c::CARD);
                }
                let by = y + 21;
                gfx::text(s, &F_R16, 20, by, &sp.time, c::MU);
                gfx::text_r(s, &F_R16, 160, by, &format!("{:.1}", sp.khz), c::AMBER);
                gfx::text(s, &F_B16, 176, by, &gfx::fit(&F_B16, &sp.dx, 118), c::TX);
                gfx::text(s, &F_R16, 300, by, &gfx::fit(&F_R16, sp.country, 178), c::GREEN);
                gfx::text(s, &F_R14, 486, by, &gfx::fit(&F_R14, &sp.comment, 200), c::MU);
                gfx::text_r(s, &F_R14, 780, by, &gfx::fit(&F_R14, &sp.spotter, 86), c::DIM);
            }
            let st = format!("{status} · {total} spots");
            gfx::text(s, &F_R14, 20, STATUS_Y + o, &st, if status.ends_with("connected") { c::DIM } else { c::AMBER });
        });
    }
}

impl App for DxApp {
    fn enter(&mut self, fb: &mut Framebuffer, cx: &Ctx) {
        let call = cx.shared.call.lock().unwrap().clone();
        dx::start(if call.is_empty() { "NOCALL".into() } else { call });
        self.gen = u32::MAX;
        self.tick(fb, cx);
    }

    fn tick(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        let gen = dx::store().lock().unwrap().gen;
        let minute = self.started.elapsed().as_secs() / 60;
        // Canlı kümede saniyede birkaç ilan gelir: en çok saniyede bir çiz
        // (her ilanda çizmek işlemci 0'ı doldurup izleme köpeğini tetikliyordu)
        let due = self.last_draw.elapsed() >= Duration::from_millis(1000);
        if (gen != self.gen && due) || minute != self.minute {
            self.gen = gen;
            self.minute = minute;
            self.draw(fb);
        }
    }

    fn touch(&mut self, t: Touch, fb: &mut Framebuffer, _cx: &Ctx) -> Action {
        let hit = |x: i32, y: i32| (0..BANDS.len()).find(|&i| band_rect(i).hit(x, y));
        match t {
            Touch::Down(x, y) => {
                self.pressed = hit(x, y);
                if self.pressed.is_some() {
                    self.draw(fb);
                }
            }
            Touch::Up(x, y) => {
                if let (Some(p), Some(h)) = (self.pressed.take(), hit(x, y)) {
                    if p == h {
                        self.band = h;
                    }
                }
                self.draw(fb);
            }
            Touch::Move(..) => {}
        }
        Action::None
    }
}
