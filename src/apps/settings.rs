//! Ayarlar: ağ, saat dilimi, istasyon, SD kart, yeniden başlatma.

use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use super::{button, c, kv, Action, App, Btn, Ctx, Rect, Strip, Touch, HEADER};
use crate::fonts::*;
use crate::gfx;
use crate::lcd::Framebuffer;
use crate::sd;
use crate::state::NetMode;
use crate::storage;

const NET: Rect = Rect::new(20, HEADER + 14, 370, 240);
const SDC: Rect = Rect::new(20, HEADER + 268, 370, 154);
const TZ: Rect = Rect::new(410, HEADER + 14, 370, 120);
const STA: Rect = Rect::new(410, HEADER + 148, 370, 120);
const SYS: Rect = Rect::new(410, HEADER + 282, 370, 140);

const B_FORGET: Rect = Rect::new(36, NET.y + NET.h - 62, 338, 46);
const B_TZ_MINUS: Rect = Rect::new(426, TZ.y + 44, 64, 56);
const B_TZ_PLUS: Rect = Rect::new(700, TZ.y + 44, 64, 56);
const B_SD: Rect = Rect::new(36, SDC.y + SDC.h - 62, 338, 46);
const B_RESTART: Rect = Rect::new(426, SYS.y + SYS.h - 62, 338, 46);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum B {
    Forget,
    TzMinus,
    TzPlus,
    Sd,
    Restart,
}

const BUTTONS: [(B, Rect); 5] =
    [(B::Forget, B_FORGET), (B::TzMinus, B_TZ_MINUS), (B::TzPlus, B_TZ_PLUS), (B::Sd, B_SD), (B::Restart, B_RESTART)];

pub struct Settings {
    strip: Strip,
    sig: String,
    pressed: Option<B>,
    /// İkinci dokunuşla onay bekleyen tuş
    confirm: Option<(B, Instant)>,
    sd_msg: String,
}

impl Settings {
    pub fn new() -> Self {
        Self {
            strip: Strip::new(HEADER, (480 - HEADER) as usize),
            sig: String::new(),
            pressed: None,
            confirm: None,
            sd_msg: String::new(),
        }
    }

    fn label(&self, b: B) -> &'static str {
        let armed = matches!(self.confirm, Some((x, _)) if x == b);
        match b {
            B::Forget if armed => "Tap again to forget",
            B::Forget => "Forget Wi-Fi network",
            B::Restart if armed => "Tap again to restart",
            B::Restart => "Restart",
            B::Sd if sd::mounted() => "Refresh",
            B::Sd => "Mount SD card",
            B::TzMinus => "−",
            B::TzPlus => "+",
        }
    }

    fn draw_button(&self, fb: &mut Framebuffer, b: B, r: Rect) {
        let armed = matches!(self.confirm, Some((x, _)) if x == b);
        let style = if self.pressed == Some(b) {
            Btn::Pressed
        } else if armed {
            Btn::Danger
        } else {
            Btn::Normal
        };
        // Kart zeminine yeniden çiz (köşeler temiz kalsın)
        gfx::fill(fb, r.x, r.y, r.w, r.h, c::CARD);
        if matches!(b, B::TzMinus | B::TzPlus) {
            gfx::rrect(fb, r.x, r.y, r.w, r.h, 10, if style == Btn::Pressed { gfx::rgb(0x33415a) } else { c::CARD2 });
            gfx::text_c(fb, &F_B28, r.x + r.w / 2, r.y + 38, self.label(b), c::TX);
        } else {
            button(fb, r, self.label(b), style);
        }
    }

    fn redraw_buttons(&self, fb: &mut Framebuffer) {
        for (b, r) in BUTTONS {
            self.draw_button(fb, b, r);
        }
    }

    fn act(&mut self, b: B, fb: &mut Framebuffer, cx: &Ctx) {
        match b {
            B::TzMinus | B::TzPlus => {
                let d = if b == B::TzPlus { 30 } else { -30 };
                let v = (cx.shared.tz_min.load(Relaxed) + d).clamp(-12 * 60, 14 * 60);
                cx.shared.tz_min.store(v, Relaxed);
                storage::apply_tz(v);
                let _ = cx.storage.set_tz_min(v);
            }
            B::Sd => {
                self.sd_msg = match sd::mount(&cx.shared) {
                    Ok(()) => String::new(),
                    Err(e) => format!("Failed: {e}"),
                };
            }
            B::Forget | B::Restart => {
                let armed = matches!(self.confirm, Some((x, t)) if x == b && t.elapsed() < Duration::from_secs(4));
                if !armed {
                    self.confirm = Some((b, Instant::now()));
                } else {
                    self.confirm = None;
                    if b == B::Forget {
                        let _ = cx.storage.set_wifi("", "");
                        log::info!("Wi-Fi bilgisi silindi, kurulum moduna geçiliyor");
                    }
                    gfx::fill(fb, 0, HEADER, 800, 480 - HEADER, c::BG);
                    gfx::text_c(fb, &F_B28, 400, 270, "Restarting…", c::TX);
                    std::thread::sleep(Duration::from_millis(300));
                    unsafe { esp_idf_svc::sys::esp_restart() };
                }
            }
        }
        self.sig.clear();
    }
}

impl App for Settings {
    fn enter(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        super::card(fb, NET, "NETWORK");
        super::card(fb, SDC, "SD CARD");
        super::card(fb, TZ, "TIME ZONE");
        super::card(fb, STA, "STATION");
        super::card(fb, SYS, "SYSTEM");
        self.redraw_buttons(fb);
        self.sig.clear();
    }

    fn tick(&mut self, fb: &mut Framebuffer, cx: &Ctx) {
        // Onay süresi dolduysa tuşu eski haline getir
        if let Some((b, t)) = self.confirm {
            if t.elapsed() > Duration::from_secs(4) {
                self.confirm = None;
                let r = BUTTONS.iter().find(|x| x.0 == b).unwrap().1;
                self.draw_button(fb, b, r);
            }
        }
        let sh = &cx.shared;
        let net = sh.net.lock().unwrap().clone();
        let tz = sh.tz_min.load(Relaxed);
        let call = sh.call.lock().unwrap().clone();
        let grid = sh.grid.lock().unwrap().clone();
        let sdi = sh.sd.lock().unwrap().clone();
        let sig = format!("{net:?}|{tz}|{call}|{grid}|{sdi:?}|{}|{}", sd::mounted(), self.sd_msg);
        if sig == self.sig {
            return;
        }
        self.sig = sig;

        // Ağ
        let body = Rect::new(NET.x + 8, NET.y + 34, NET.w - 16, B_FORGET.y - NET.y - 40);
        self.strip.region(fb, body, c::CARD, |s, o| {
            let (x, w) = (NET.x + 16, NET.w - 32);
            let mode = match net.mode {
                NetMode::Station => "Connected",
                NetMode::SetupAp => "Setup access point",
                NetMode::Off => "Off",
            };
            kv(s, x, w, NET.y + 58 + o, "Network", &net.ssid);
            kv(s, x, w, NET.y + 88 + o, "Status", mode);
            kv(s, x, w, NET.y + 118 + o, "Address", &net.ip);
            let hint = match net.mode {
                NetMode::SetupAp if net.fail.is_some() => {
                    let (n, why) = net.fail.as_ref().unwrap();
                    format!("{n}: {why}")
                }
                NetMode::SetupAp => format!("Join \"{}\" and open http://{}/", net.ssid, net.ip),
                _ => format!("Change it from a browser: http://{}/", net.ip),
            };
            gfx::text(s, &F_R14, x, NET.y + 152 + o, &gfx::fit(&F_R14, &hint, w), if net.fail.is_some() { c::AMBER } else { c::DIM });
        });

        // Saat dilimi
        let tzr = Rect::new(B_TZ_MINUS.x + B_TZ_MINUS.w + 4, TZ.y + 40, B_TZ_PLUS.x - B_TZ_MINUS.x - B_TZ_MINUS.w - 8, 64);
        self.strip.region(fb, tzr, c::CARD, |s, o| {
            let cxm = tzr.x + tzr.w / 2;
            gfx::text_c(s, &F_B28, cxm, TZ.y + 78 + o, &super::tz_label(tz), c::TX);
            let now = super::now_secs();
            let l = super::tm(now, tz);
            let t = if super::time_valid() { format!("Local time {:02}:{:02}", l.h, l.m) } else { String::new() };
            gfx::text_c(s, &F_R14, cxm, TZ.y + 100 + o, &t, c::MU);
        });

        // İstasyon
        let body = Rect::new(STA.x + 8, STA.y + 34, STA.w - 16, STA.h - 40);
        self.strip.region(fb, body, c::CARD, |s, o| {
            let (x, w) = (STA.x + 16, STA.w - 32);
            kv(s, x, w, STA.y + 58 + o, "Callsign", if call.is_empty() { "–" } else { &call });
            kv(s, x, w, STA.y + 86 + o, "Grid", if grid.is_empty() { "–" } else { &grid });
            gfx::text(s, &F_R14, x, STA.y + 110 + o, "Edit them on the web page", c::DIM);
        });

        // SD kart
        let body = Rect::new(SDC.x + 8, SDC.y + 34, SDC.w - 16, B_SD.y - SDC.y - 40);
        let msg = self.sd_msg.clone();
        self.strip.region(fb, body, c::CARD, |s, o| {
            let (x, w) = (SDC.x + 16, SDC.w - 32);
            match (&sdi, sd::mounted()) {
                (Some(i), true) => {
                    kv(s, x, w, SDC.y + 58 + o, "Card", &format!("{} · {}", i.name, sd::human(i.total)));
                    kv(s, x, w, SDC.y + 84 + o, "Free", &sd::human(i.free));
                }
                _ => {
                    let m = if msg.is_empty() { "No card mounted".to_string() } else { msg.clone() };
                    gfx::text(s, &F_R16, x, SDC.y + 66 + o, &gfx::fit(&F_R16, &m, w), c::MU);
                }
            }
        });
        // SD tuşunun yazısı bağlanınca değişir
        self.draw_button(fb, B::Sd, B_SD);

        // Sistem
        let body = Rect::new(SYS.x + 8, SYS.y + 34, SYS.w - 16, B_RESTART.y - SYS.y - 40);
        self.strip.region(fb, body, c::CARD, |s, o| {
            kv(s, SYS.x + 16, SYS.w - 32, SYS.y + 58 + o, "Firmware", &format!("EFOS {}", env!("CARGO_PKG_VERSION")));
        });
    }

    fn touch(&mut self, t: Touch, fb: &mut Framebuffer, cx: &Ctx) -> Action {
        match t {
            Touch::Down(x, y) => {
                if let Some(&(b, r)) = BUTTONS.iter().find(|(_, r)| r.hit(x, y)) {
                    self.pressed = Some(b);
                    self.draw_button(fb, b, r);
                }
            }
            Touch::Move(x, y) => {
                if let Some(b) = self.pressed {
                    let r = BUTTONS.iter().find(|q| q.0 == b).unwrap().1;
                    if !r.hit(x, y) {
                        self.pressed = None;
                        self.draw_button(fb, b, r);
                    }
                }
            }
            Touch::Up(x, y) => {
                if let Some(b) = self.pressed.take() {
                    let r = BUTTONS.iter().find(|q| q.0 == b).unwrap().1;
                    if r.hit(x, y) {
                        self.act(b, fb, cx);
                    }
                    self.redraw_buttons(fb);
                }
            }
        }
        Action::None
    }
}
