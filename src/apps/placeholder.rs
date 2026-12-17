//! Henüz hazır olmayan uygulamalar için "yakında" ekranı.

use super::{c, App, AppInfo, Ctx};
use crate::fonts::*;
use crate::gfx;
use crate::icons;
use crate::lcd::Framebuffer;

pub struct Placeholder {
    info: &'static AppInfo,
}

impl Placeholder {
    pub fn new(info: &'static AppInfo) -> Self {
        Self { info }
    }
}

fn blurb(id: &str) -> &'static str {
    match id {
        "pan" => "Spectrum and waterfall from a QMX / QMX+ on the USB port.",
        "radio" => "Internet radio through a USB sound card (from Radio Touch).",
        "meters" => "Classic SWR, power and S-meter dials over CAT.",
        "prop" => "Gray line map and solar data (SFI, K, A).",
        "dx" => "Live DX cluster spots for your bands.",
        "ft8" => "FT8 decodes and a simple log on the SD card.",
        "cw" => "Morse practice with the speaker or a paddle.",
        "rfcalc" => "Handy RF formulas: dipole length, L/C, SWR, dB.",
        _ => "",
    }
}

impl App for Placeholder {
    fn enter(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        let a = self.info;
        let (x, y, s) = (400 - 60, 120, 120);
        gfx::shadow(fb, x, y + 6, s, s, 30, 14, 0.5);
        gfx::rbox(fb, x, y, s, s, 30, a.colors.0, a.colors.1, 1.0);
        icons::draw(fb, a.icon, x + 28, y + 28, 64, gfx::rgb(0xffffff), 1.8);
        gfx::text_c(fb, &F_B28, 400, 300, a.name, c::TX);
        gfx::text_c(fb, &F_R18, 400, 334, blurb(a.id), c::MU);
        gfx::rrect(fb, 400 - 90, 362, 180, 34, 17, c::CARD2);
        gfx::text_c(fb, &F_B16, 400, 385, "Coming in stage 2", c::AMBER);
        gfx::text_c(fb, &F_R14, 400, 452, "Swipe up from the bottom edge or tap the house to go home", c::DIM);
    }
}
