//! Radio: Radio Touch'ın üç teması (kapak, tuner, deck), tam ekran.
//! Asıl iş radyo hizmetinde (crate::radio); bu yalnız ekran ve dokunma köprüsü.
//! Ana ekrana dönüş: alttan yukarı ya da üstten aşağı kaydırma.

use super::{c, Action, App, Ctx, Touch};
use crate::fonts::*;
use crate::gfx;
use crate::lcd::{Framebuffer, H, W};

pub struct RadioApp;

impl App for RadioApp {
    fn enter(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        match crate::radio::get() {
            Some(r) => {
                r.ui_enter(fb);
                r.autoplay();
            }
            None => {
                gfx::fill(fb, 0, 0, W as i32, H as i32, c::BG);
                gfx::text_c(fb, &F_B22, 400, 230, "Radio service is not running", c::TX);
                gfx::text_c(fb, &F_R16, 400, 262, "Swipe up to go home", c::MU);
            }
        }
    }

    fn tick(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        if let Some(r) = crate::radio::get() {
            r.ui_frame(fb);
        }
    }

    fn touch(&mut self, t: Touch, _fb: &mut Framebuffer, _cx: &Ctx) -> Action {
        if let Some(r) = crate::radio::get() {
            let pt = match t {
                Touch::Down(x, y) | Touch::Move(x, y) => Some((x.max(0) as u16, y.max(0) as u16)),
                Touch::Up(..) => None,
            };
            r.ui_touch(pt);
        }
        Action::None
    }
}
