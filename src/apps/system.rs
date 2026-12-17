//! Sistem bilgisi: yazılım, işlemci, bellek, ağ, SD kart.

use std::sync::atomic::Ordering::Relaxed;

use super::{c, App, Ctx, Rect, Strip, HEADER};
use crate::lcd::Framebuffer;
use crate::sd;
use crate::state::NetMode;
use esp_idf_svc::sys;

const L: Rect = Rect::new(20, HEADER + 14, 370, 408);
const R: Rect = Rect::new(410, HEADER + 14, 370, 408);
const ROW: i32 = 34;

pub struct System {
    strip: Strip,
    sig: String,
    chip: String,
    reset: &'static str,
}

impl System {
    pub fn new() -> Self {
        let mut info: sys::extra::esp_chip_info_t = unsafe { core::mem::zeroed() };
        unsafe { sys::extra::esp_chip_info(&mut info) };
        let rev = info.revision;
        Self {
            strip: Strip::new(HEADER, (480 - HEADER) as usize),
            sig: String::new(),
            chip: format!("ESP32-S3 rev {}.{} · {} cores", rev / 100, rev % 100, info.cores),
            reset: reset_reason(),
        }
    }
}

fn reset_reason() -> &'static str {
    match unsafe { sys::esp_reset_reason() } {
        sys::esp_reset_reason_t_ESP_RST_POWERON => "power on",
        sys::esp_reset_reason_t_ESP_RST_SW => "software restart",
        sys::esp_reset_reason_t_ESP_RST_PANIC => "crash (panic)",
        sys::esp_reset_reason_t_ESP_RST_INT_WDT | sys::esp_reset_reason_t_ESP_RST_TASK_WDT | sys::esp_reset_reason_t_ESP_RST_WDT => "watchdog",
        sys::esp_reset_reason_t_ESP_RST_BROWNOUT => "brownout",
        sys::esp_reset_reason_t_ESP_RST_EXT => "reset button",
        _ => "other",
    }
}

fn kb(b: usize) -> String {
    if b >= 1024 * 1024 {
        format!("{:.2} MB", b as f64 / 1048576.0)
    } else {
        format!("{} KB", b / 1024)
    }
}

impl App for System {
    fn enter(&mut self, fb: &mut Framebuffer, _cx: &Ctx) {
        super::card(fb, L, "DEVICE");
        super::card(fb, R, "MEMORY · NETWORK · STORAGE");
        self.sig.clear();
    }

    fn tick(&mut self, fb: &mut Framebuffer, cx: &Ctx) {
        let up = unsafe { sys::esp_timer_get_time() } / 1_000_000;
        let sig = format!("{up}");
        if sig == self.sig {
            return;
        }
        self.sig = sig;

        let caps = |c: u32| unsafe { sys::extra::heap_caps_get_free_size(c) as usize };
        let int_free = caps(sys::extra::MALLOC_CAP_INTERNAL);
        let int_min = unsafe { sys::extra::heap_caps_get_minimum_free_size(sys::extra::MALLOC_CAP_INTERNAL) } as usize;
        let ps_free = caps(sys::extra::MALLOC_CAP_SPIRAM);
        let ps_total = unsafe { sys::extra::heap_caps_get_total_size(sys::extra::MALLOC_CAP_SPIRAM) } as usize;
        let mut flash: u32 = 0;
        unsafe { sys::esp_flash_get_size(core::ptr::null_mut(), &mut flash) };

        let left: Vec<(&str, String)> = vec![
            ("Firmware", format!("ShackOS {}", env!("CARGO_PKG_VERSION"))),
            ("Chip", self.chip.clone()),
            ("CPU", "240 MHz".into()),
            ("Flash", format!("{} MB", flash / 1048576)),
            ("Display", "800 × 480 RGB565".into()),
            ("Touch", "GT911".into()),
            ("Uptime", format!("{}d {:02}:{:02}:{:02}", up / 86400, up / 3600 % 24, up / 60 % 60, up % 60)),
            ("Last reset", self.reset.into()),
        ];
        let net = cx.shared.net.lock().unwrap().clone();
        let mode = match net.mode {
            NetMode::Station => "connected",
            NetMode::SetupAp => "setup AP",
            NetMode::Off => "off",
        };
        let sd = cx.shared.sd.lock().unwrap().clone();
        let (sd_card, sd_space) = match (sd, sd::mounted()) {
            (Some(i), true) => (format!("{} · {}", i.name, sd::human(i.total)), format!("{} free", sd::human(i.free))),
            _ => ("not mounted".into(), "–".into()),
        };
        let right: Vec<(&str, String)> = vec![
            ("Internal RAM", format!("{} free", kb(int_free))),
            ("  lowest", kb(int_min)),
            ("PSRAM", format!("{} / {}", kb(ps_free), kb(ps_total))),
            ("Wi-Fi", format!("{} · {}", net.ssid, mode)),
            ("IP", net.ip.clone()),
            ("Signal", format!("{} dBm", cx.shared.rssi.load(Relaxed))),
            ("SD card", sd_card),
            ("SD space", sd_space),
        ];
        for (card, rows) in [(L, left), (R, right)] {
            let body = Rect::new(card.x + 8, card.y + 36, card.w - 16, card.h - 44);
            self.strip.region(fb, body, c::CARD, |s, o| {
                for (i, (k, v)) in rows.iter().enumerate() {
                    let y = body.y + 26 + i as i32 * ROW + o;
                    super::kv(s, card.x + 16, card.w - 32, y, k, v);
                    if i + 1 < rows.len() {
                        crate::gfx::fill(s, card.x + 16, y + 11, card.w - 32, 1, c::LINE);
                    }
                }
            });
        }
    }
}
