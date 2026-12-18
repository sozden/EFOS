//! Radio: Radio Touch'ın üç teması (kapak, tuner, deck), tam ekran.
//! Asıl iş radyo hizmetinde (crate::radio); bu yalnız ekran ve dokunma köprüsü.
//! Ana ekrana dönüş: alttan yukarı ya da üstten aşağı kaydırma.

use super::{c, Action, App, Ctx, Touch};
use crate::fonts::*;
use crate::gfx;
use crate::lcd::{Framebuffer, H, W};

pub struct RadioApp;

impl Drop for RadioApp {
    fn drop(&mut self) {
        if let Some(r) = crate::radio::get() {
            r.ui_leave();
        }
    }
}

impl App for RadioApp {
    fn enter(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        match crate::radio::get() {
            Some(r) => {
                if r.ui_enter(fb) {
                    r.autoplay();
                } else {
                    gfx::fill(fb, 0, 0, W as i32, H as i32, c::BG);
                    gfx::text_c(fb, &F_B22, 400, 230, "Not enough memory for the radio screen", c::TX);
                    gfx::text_c(fb, &F_R16, 400, 262, "Close the Panadapter or wait a moment · swipe up to go home", c::MU);
                }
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
            // Ana ekrana dönüş tuşu
            let (hx, hy, hw, hh) = crate::radio::ui_c::HOME;
            let on_home = |x: i32, y: i32| x >= hx && x < hx + hw && y >= hy - 4 && y < hy + hh + 4;
            if !r.ui_list_open() {
                match t {
                    Touch::Down(x, y) | Touch::Move(x, y) if on_home(x, y) => return Action::None,
                    Touch::Up(x, y) if on_home(x, y) => {
                        r.ui_touch(None);
                        return Action::Home;
                    }
                    _ => {}
                }
            }
            let pt = match t {
                Touch::Down(x, y) | Touch::Move(x, y) => Some((x.max(0) as u16, y.max(0) as u16)),
                Touch::Up(..) => None,
            };
            r.ui_touch(pt);
        }
        Action::None
    }
}
