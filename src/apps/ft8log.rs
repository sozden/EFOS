//! FT8 Log: QMX'in sesinden kartta çözülen FT8 mesajları (en yeni üstte).
//! CQ'lar yeşil, bizim çağrı işaretimizi içerenler kehribar; ülke cty.dat'tan.

use super::{c, App, Action, Ctx, Rect, Strip, Touch, HEADER};
use crate::fonts::*;
use crate::ft8;
use crate::gfx;
use crate::lcd::Framebuffer;

const TOP_Y: i32 = HEADER + 10;
const LIST_Y: i32 = HEADER + 62;
const ROW: i32 = 30;
const ROWS: usize = 12;
const FILTER: Rect = Rect::new(640, HEADER + 10, 148, 42);

pub struct Ft8Log {
    strip: Strip,
    gen: u32,
    qmx_gen: u32,
    cq_only: bool,
    pressed: bool,
    call: String,
    drawn: std::time::Instant,
}

impl Ft8Log {
    pub fn new() -> Self {
        Self { strip: Strip::new(HEADER, (480 - HEADER) as usize), gen: u32::MAX, qmx_gen: u32::MAX, cq_only: false, pressed: false, call: String::new(), drawn: std::time::Instant::now() }
    }

    fn draw(&mut self, fb: &mut Framebuffer) {
        let st = crate::ft8::STATUS.lock().unwrap().clone();
        let msgs: Vec<ft8::Msg> = ft8::MSGS
            .lock()
            .unwrap()
            .iter()
            .filter(|m| !self.cq_only || m.text.starts_with("CQ "))
            .take(ROWS)
            .cloned()
            .collect();
        let q = crate::qmx::state();
        let (cq_only, pressed, call) = (self.cq_only, self.pressed, self.call.clone());
        self.strip.draw(fb, |s| {
            let o = -HEADER;
            super::clear_area(s, o);
            // --- Durum şeridi ---
            gfx::rrect(s, 12, TOP_Y + o, 616, 42, 10, c::CARD);
            let (line, col) = if !q.connected {
                ("QMX not connected".to_string(), c::AMBER)
            } else if !st.time_ok {
                ("Waiting for clock (internet time)".to_string(), c::AMBER)
            } else {
                let f = q.freq.map_or("-".into(), |hz| format!("{}.{:03} MHz", hz / 1_000_000, hz / 1000 % 1000));
                let band = q.freq.and_then(|hz| crate::dx::band(hz as f64 / 1000.0)).map_or(String::new(), |b| format!("{b} m · "));
                let last = if st.last_slot.len() == 6 {
                    format!("{}:{}:{} · {} decodes · {:.1} s", &st.last_slot[0..2], &st.last_slot[2..4], &st.last_slot[4..6], st.count, st.decode_ms as f32 / 1000.0)
                } else {
                    "listening… first decode at the end of the slot".into()
                };
                (format!("{band}{f} · {} · {last}", q.mode), c::TX)
            };
            gfx::text(s, &F_R16, 26, TOP_Y + 27 + o, &gfx::fit(&F_R16, &line, 590), col);
            let bg = if cq_only { c::BLUE } else if pressed { gfx::rgb(0x33415a) } else { c::CARD2 };
            gfx::rrect(s, FILTER.x, FILTER.y + o, FILTER.w, FILTER.h, 10, bg);
            gfx::text_c(s, &F_B16, FILTER.x + FILTER.w / 2, FILTER.y + 27 + o, if cq_only { "CQ only" } else { "All" }, c::TX);

            // --- Başlık ---
            let hy = LIST_Y + 14 + o;
            for (x, t, right) in [(20, "UTC", false), (138, "dB", true), (190, "DT", true), (252, "Hz", true), (276, "MESSAGE", false), (780, "COUNTRY", true)] {
                if right {
                    gfx::text_r(s, &F_B14, x, hy, t, c::DIM);
                } else {
                    gfx::text(s, &F_B14, x, hy, t, c::DIM);
                }
            }
            if msgs.is_empty() {
                let t = if q.connected { "No decodes yet. Tune the QMX to an FT8 frequency (e.g. 14.074 USB / DIGI)." } else { "Connect the QMX to the USB hub." };
                gfx::text_c(s, &F_R16, 400, 270 + o, t, c::MU);
            }
            let mut prev_slot = String::new();
            for (i, m) in msgs.iter().enumerate() {
                let y = LIST_Y + 24 + i as i32 * ROW + o;
                if i % 2 == 0 {
                    gfx::fill(s, 12, y, 776, ROW, c::CARD);
                }
                let by = y + 21;
                let utc = if m.slot != prev_slot && m.slot.len() == 6 {
                    format!("{}:{}:{}", &m.slot[0..2], &m.slot[2..4], &m.slot[4..6])
                } else if m.slot == "TEST" && m.slot != prev_slot {
                    "TEST".into()
                } else {
                    String::new()
                };
                prev_slot = m.slot.clone();
                gfx::text(s, &F_R16, 20, by, &utc, c::MU);
                gfx::text_r(s, &F_R16, 138, by, &format!("{:+}", m.snr), c::TX);
                gfx::text_r(s, &F_R16, 190, by, &format!("{:+.1}", m.dt), c::MU);
                gfx::text_r(s, &F_R16, 252, by, &format!("{:.0}", m.freq), c::MU);
                let mine = !call.is_empty() && m.text.split_whitespace().any(|w| w.trim_matches(|ch| ch == '<' || ch == '>') == call);
                let col = if mine { c::AMBER } else if m.text.starts_with("CQ ") { c::GREEN } else { c::TX };
                gfx::text(s, &F_B16, 276, by, &gfx::fit(&F_B16, &m.text, 330), col);
                let country = m.sender().map(|cs| crate::dx::country(&cs)).unwrap_or("");
                gfx::text_r(s, &F_R14, 780, by, &gfx::fit(&F_R14, country, 160), c::MU);
            }
        });
    }
}

impl App for Ft8Log {
    fn enter(&mut self, fb: &mut Framebuffer, cx: &Ctx) {
        self.call = cx.shared.call.lock().unwrap().to_uppercase();
        self.draw(fb);
    }

    fn tick(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        let g = ft8::GEN.load(std::sync::atomic::Ordering::Relaxed);
        let q = crate::qmx::generation();
        // QMX durumu (frekans) her değişiklikte değil, en çok 2 sn'de bir yansısın
        let qmx_due = q != self.qmx_gen && self.drawn.elapsed() >= std::time::Duration::from_secs(2);
        if g != self.gen || qmx_due {
            self.gen = g;
            self.qmx_gen = q;
            self.drawn = std::time::Instant::now();
            self.draw(fb);
        }
    }

    fn touch(&mut self, t: Touch, fb: &mut Framebuffer, _cx: &Ctx) -> Action {
        match t {
            Touch::Down(x, y) => {
                if FILTER.hit(x, y) {
                    self.pressed = true;
                    self.draw(fb);
                }
            }
            Touch::Up(x, y) => {
                if std::mem::take(&mut self.pressed) {
                    if FILTER.hit(x, y) {
                        self.cq_only = !self.cq_only;
                    }
                    self.draw(fb);
                }
            }
            Touch::Move(..) => {}
        }
        Action::None
    }
}
