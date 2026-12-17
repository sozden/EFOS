//! Büyük saat: yerel saat, UTC ve istasyon bilgisi.

use std::sync::atomic::Ordering::Relaxed;

use super::{c, App, Ctx, Rect, Strip, HEADER};
use crate::fonts::*;
use crate::gfx;
use crate::lcd::Framebuffer;

const BIG: Rect = Rect::new(0, HEADER + 10, 800, 200);
const CARDS_Y: i32 = 300;

pub struct Clock {
    strip: Strip,
    sig: String,
}

impl Clock {
    pub fn new() -> Self {
        Self { strip: Strip::new(HEADER, (480 - HEADER) as usize), sig: String::new() }
    }
}

impl App for Clock {
    fn enter(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        let w = 360;
        super::card(fb, Rect::new(30, CARDS_Y, w, 150), "UTC");
        super::card(fb, Rect::new(800 - 30 - w, CARDS_Y, w, 150), "STATION");
        self.sig.clear();
    }

    fn tick(&mut self, fb: &mut Framebuffer, cx: &Ctx) {
        let now = super::now_secs();
        let tz = cx.shared.tz_min.load(Relaxed);
        let valid = super::time_valid();
        let l = super::tm(now, tz);
        let u = super::tm(now, 0);
        let sig = format!("{now}|{tz}|{valid}");
        if sig == self.sig {
            return;
        }
        self.sig = sig;
        let call = cx.shared.call.lock().unwrap().clone();
        let grid = cx.shared.grid.lock().unwrap().clone();

        let (hm, ss) = if valid { (format!("{:02}:{:02}", l.h, l.m), format!(":{:02}", l.s)) } else { ("--:--".into(), ":--".into()) };
        let date = if valid {
            format!("{}, {} {} {} · {}", super::WEEKDAYS[l.wday as usize], l.mday, super::MONTHS[(l.mon - 1) as usize], l.year, super::tz_label(tz))
        } else {
            "Time not set yet (needs Wi-Fi)".into()
        };
        let utc = if valid { format!("{:02}:{:02}:{:02}", u.h, u.m, u.s) } else { "--:--:--".into() };
        let udate = if valid { format!("{}-{:02}-{:02}", u.year, u.mon, u.mday) } else { String::new() };

        self.strip.region(fb, BIG, c::BG, |s, o| {
            let w1 = gfx::text_w(&F_N120, &hm);
            let w2 = gfx::text_w(&F_N64, &ss);
            let x = 400 - (w1 + w2) / 2;
            let bl = BIG.y + 10 + F_N120.top as i32 + o;
            let x2 = gfx::text(s, &F_N120, x, bl, &hm, c::TX);
            gfx::text(s, &F_N64, x2, bl, &ss, c::MU);
            gfx::text_c(s, &F_R22, 400, bl + 52, &date, c::MU);
        });
        let ur = Rect::new(46, CARDS_Y + 34, 330, 100);
        self.strip.region(fb, ur, c::CARD, |s, o| {
            gfx::text(s, &F_N64, 46, CARDS_Y + 34 + F_N64.top as i32 + o, &utc, c::AMBER);
            gfx::text(s, &F_R18, 48, CARDS_Y + 128 + o, &udate, c::MU);
        });
        let sr = Rect::new(426, CARDS_Y + 34, 330, 100);
        self.strip.region(fb, sr, c::CARD, |s, o| {
            let call = if call.is_empty() { "No callsign".to_string() } else { call.clone() };
            gfx::text(s, &F_B28, 426, CARDS_Y + 70 + o, &call, c::TX);
            let g = if grid.is_empty() { "Grid not set · use the web page".to_string() } else { format!("Grid {grid}") };
            gfx::text(s, &F_R18, 426, CARDS_Y + 104 + o, &g, c::MU);
        });
    }
}
