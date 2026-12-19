//! Kabuk: ana ekran (tasarım A — ana ekran + alt çubuk), durum şeridi,
//! uygulama başlığı, uygulamalar arası geçiş ve hareketler.
//!
//! Ana ekranın durağan kısmı (renk geçişli zemin, simgeler, alt çubuk) açılışta
//! bir kez ekran dışı bir katmana çizilir; ekrana dönüşte kopyalanır. Saat,
//! durum çipleri ve bilgi satırları değiştikçe yalnız kendi bölgeleri yenilenir.

use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

use crate::apps::{self, c, Action, App, Ctx, Rect, Strip, Touch, APPS, DOCK, HEADER};
use crate::fonts::*;
use crate::gfx::{self, rgb};
use crate::icons::{self, Icon};
use crate::lcd::{Framebuffer, H, W};
use crate::sd;
use crate::state::NetMode;

const BAR_H: i32 = 34;
const TILE: i32 = 70;
const GRID_X: i32 = 40;
const GRID_Y: i32 = 170;
const COL_W: i32 = 120;
const ROW_H: i32 = 108;
const DOCK_R: Rect = Rect::new(150, 392, 500, 76);
const DOCK_TILE: i32 = 58;

/// Saat ve tarih bölgesi; bilgi satırları bölgesi
const CLOCK_R: Rect = Rect::new(30, 40, 430, 118);
const INFO_R: Rect = Rect::new(460, 40, 310, 110);

/// Alttan yukarı kaydırma: bu yükseklikten başlayan ve en az şu kadar yükselen hareket
const SWIPE_ZONE: i32 = 440;
const SWIPE_MIN: i32 = 60;
/// Tam ekran uygulamalarda üstten aşağı kaydırmanın başlayabileceği şerit
const TOP_ZONE: i32 = 36;
/// Dokunma sayılması için en çok kayma
const TAP_SLOP: i32 = 24;

const HOME_FG: u16 = rgb(0xeef2f8);
const HOME_MU: u16 = rgb(0xa9b8d0);

struct Slot {
    r: Rect,
    app: usize,
    radius: i32,
}

/// Bir sayfadaki karo sayısı (6 × 2)
const PER_PAGE: usize = 12;
/// Sayfa noktalarının yeri (ızgara ile alt çubuk arası)
const DOTS_Y: i32 = 381;
/// Yatay kaydırma ile sayfa değiştirme eşiği
const PAGE_SWIPE: i32 = 80;

pub fn pages() -> usize {
    APPS.len().div_ceil(PER_PAGE)
}

pub struct Shell {
    /// Ana ekran katmanı: yalnız ana ekrandayken var; uygulama açılınca tampon
    /// havuza döner ve uygulama onu kullanır (ana ekran görüntüsü flash önbelleğinde)
    base: Option<Strip>,
    page: usize,
    strip_top: Strip,
    slots: Vec<Slot>,
    cur: Option<(usize, Box<dyn App>)>,
    // Hareket izleme
    down: Option<(i32, i32)>,
    last: (i32, i32),
    pressed: Option<usize>,
    header_pressed: bool,
    // Değişince yeniden çizilen içeriklerin imzaları
    sig_clock: String,
    sig_info: String,
    sig_bar: String,
    sig_header: String,
    started: Instant,
}

impl Shell {
    pub fn new() -> Self {
        let mut base = Strip::new(0, H);
        let slots = render_page(&mut base.layer, 0);
        Self {
            base: Some(base),
            page: 0,
            strip_top: Strip::new(0, 160),
            slots,
            cur: None,
            down: None,
            last: (0, 0),
            pressed: None,
            header_pressed: false,
            sig_clock: String::new(),
            sig_info: String::new(),
            sig_bar: String::new(),
            sig_header: String::new(),
            started: Instant::now(),
        }
    }

    fn base(&self) -> &Framebuffer {
        &self.base.as_ref().expect("ana ekran katmanı yok").layer
    }

    pub fn current_id(&self) -> Option<&'static str> {
        self.cur.as_ref().map(|(i, _)| APPS[*i].id)
    }

    /// Ana ekranı baştan gösterir
    pub fn go_home(&mut self, fb: &mut Framebuffer) {
        self.cur = None; // uygulama düşer, belleği (tam ekran tampon) havuza döner
        if self.base.is_none() {
            let mut b = Strip::new(0, H);
            self.slots = render_page(&mut b.layer, self.page);
            self.base = Some(b);
        }
        fb.buf.copy_from_slice(&self.base().buf);
        self.sig_clock.clear();
        self.sig_info.clear();
        self.sig_bar.clear();
        self.pressed = None;
    }

    pub fn open(&mut self, fb: &mut Framebuffer, idx: usize, cx: &Ctx) {
        let info = &APPS[idx];
        log::info!("Uygulama açılıyor: {}", info.name);
        self.cur = None;
        self.base = None; // tam ekran tampon uygulamaya kalsın
        let mut app = (info.make)(info);
        self.sig_header.clear();
        if !info.full {
            draw_header(fb, info.name, cx, &mut self.sig_header, true);
            apps::clear(fb);
        }
        app.enter(fb, cx);
        self.cur = Some((idx, app));
    }

    pub fn open_id(&mut self, fb: &mut Framebuffer, id: &str, cx: &Ctx) -> bool {
        match apps::find(id) {
            Some(i) => {
                self.open(fb, i, cx);
                true
            }
            None => false,
        }
    }

    /// Her karede çağrılır
    pub fn frame(&mut self, fb: &mut Framebuffer, cx: &Ctx) {
        match self.cur.as_mut() {
            Some((idx, app)) => {
                if !APPS[*idx].full {
                    draw_header(fb, APPS[*idx].name, cx, &mut self.sig_header, false);
                }
                app.tick(fb, cx);
            }
            None => self.home_frame(fb, cx),
        }
    }

    pub fn touch(&mut self, t: Touch, fb: &mut Framebuffer, cx: &Ctx) {
        // Alttan yukarı kaydırma her yerde ana ekrana döndürür
        match t {
            Touch::Down(x, y) => {
                self.down = Some((x, y));
                self.last = (x, y);
            }
            Touch::Move(x, y) => self.last = (x, y),
            Touch::Up(x, y) => {
                self.last = (x, y);
                if let Some((_, y0)) = self.down {
                    // Tam ekran uygulamalarda üstten aşağı kaydırma da eve döndürür
                    let full = self.cur.as_ref().is_some_and(|(i, _)| APPS[*i].full);
                    let up = y0 >= SWIPE_ZONE && y0 - y >= SWIPE_MIN;
                    let down = full && y0 < TOP_ZONE && y - y0 >= SWIPE_MIN;
                    if self.cur.is_some() && (up || down) {
                        self.down = None;
                        self.go_home(fb);
                        return;
                    }
                }
            }
        }

        if self.cur.is_some() {
            self.app_touch(t, fb, cx);
        } else {
            self.home_touch(t, fb, cx);
        }
        if let Touch::Up(..) = t {
            self.down = None;
        }
    }

    fn moved_far(&self) -> bool {
        self.down
            .map(|(x0, y0)| (self.last.0 - x0).abs() > TAP_SLOP || (self.last.1 - y0).abs() > TAP_SLOP)
            .unwrap_or(true)
    }

    fn app_touch(&mut self, t: Touch, fb: &mut Framebuffer, cx: &Ctx) {
        // Başlıktaki ev tuşu (sol 72 piksel)
        let home_btn = Rect::new(0, 0, 72, HEADER);
        let full = self.cur.as_ref().is_some_and(|(i, _)| APPS[*i].full);
        match t {
            Touch::Down(x, y) if !full && home_btn.hit(x, y) => {
                self.header_pressed = true;
                gfx::rrect(fb, 8, 5, 52, 34, 8, rgb(0x2b3a55));
                icons::draw(fb, Icon::Home, 22, 10, 24, c::TX, 2.0);
                return;
            }
            Touch::Move(..) if self.header_pressed => return,
            Touch::Up(x, y) if self.header_pressed => {
                self.header_pressed = false;
                if home_btn.hit(x, y) && !self.moved_far() {
                    self.go_home(fb);
                } else {
                    self.sig_header.clear();
                }
                return;
            }
            _ => {}
        }
        if let Some((_, app)) = self.cur.as_mut() {
            if let Action::Home = app.touch(t, fb, cx) {
                self.go_home(fb);
            }
        }
    }

    /// Sayfa değiştirir: yalnız ızgara bölgesinin zemini yeniden boyanır
    fn set_page(&mut self, fb: &mut Framebuffer, p: usize) {
        if p == self.page || p >= pages() {
            return;
        }
        self.page = p;
        let Some(b) = self.base.as_mut() else { return };
        self.slots = render_page(&mut b.layer, p);
        let (y0, y1) = ((GRID_Y - 10) as usize, (DOTS_Y + 6) as usize);
        fb.buf[y0 * W..y1 * W].copy_from_slice(&self.base().buf[y0 * W..y1 * W]);
    }

    fn home_touch(&mut self, t: Touch, fb: &mut Framebuffer, cx: &Ctx) {
        // Yatay kaydırma: sayfa değiştir
        if let (Touch::Up(x, y), Some((x0, y0))) = (t, self.down) {
            let (dx, dy) = (x - x0, y - y0);
            if dx.abs() >= PAGE_SWIPE && dy.abs() < dx.abs() && y0 < DOCK_R.y {
                self.release(fb);
                let p = if dx < 0 { self.page + 1 } else { self.page.saturating_sub(1) };
                self.set_page(fb, p);
                return;
            }
        }
        match t {
            Touch::Down(x, y) => {
                if let Some(i) = self.slots.iter().position(|s| s.r.hit(x, y)) {
                    self.pressed = Some(i);
                    let s = &self.slots[i];
                    press_overlay(fb, s.r, s.radius);
                }
            }
            Touch::Move(..) => {
                if self.pressed.is_some() && self.moved_far() {
                    self.release(fb);
                }
            }
            Touch::Up(x, y) => {
                if let Some(i) = self.pressed {
                    let (hit, app) = (self.slots[i].r.hit(x, y), self.slots[i].app);
                    self.release(fb);
                    if hit && !self.moved_far() {
                        self.open(fb, app, cx);
                    }
                }
            }
        }
    }

    fn release(&mut self, fb: &mut Framebuffer) {
        if let Some(i) = self.pressed.take() {
            let r = self.slots[i].r;
            gfx::copy_rect(fb, self.base(), r.x, r.y, r.w, r.h);
        }
    }

    fn home_frame(&mut self, fb: &mut Framebuffer, cx: &Ctx) {
        let sh = &cx.shared;
        let tz = sh.tz_min.load(Relaxed);
        let now = apps::now_secs();
        let valid = apps::time_valid();

        // --- Saat ve tarih ---
        let u = apps::tm(now, 0);
        let l = apps::tm(now, tz);
        let grid = sh.grid.lock().unwrap().clone();
        let clock = if valid { format!("{:02}:{:02}", u.h, u.m) } else { "--:--".into() };
        let date = if valid {
            let mut d = format!(
                "{}, {} {} · Local {:02}:{:02}",
                apps::WEEKDAYS[u.wday as usize],
                u.mday,
                apps::MONTHS[(u.mon - 1) as usize],
                l.h,
                l.m
            );
            if !grid.is_empty() {
                d += " · ";
                d += &grid;
            }
            d
        } else {
            "Waiting for network time…".into()
        };
        let sig = format!("{clock}|{date}");
        if sig != self.sig_clock {
            self.sig_clock = sig;
            let base = &self.base.as_ref().expect("ana ekran katmanı yok").layer;
            self.strip_top.draw_over(fb, |s| {
                gfx::copy_rect(s, base, CLOCK_R.x, CLOCK_R.y, CLOCK_R.w, CLOCK_R.h);
                let bl = 52 + F_N64.top as i32;
                let x = gfx::text(s, &F_N64, 40, bl, &clock, HOME_FG);
                gfx::text(s, &F_R28, x + 8, bl, "UTC", HOME_MU);
                gfx::text(s, &F_R18, 42, bl + 34, &date, HOME_MU);
            });
        }

        // --- Sağ üst bilgi satırları ---
        let net = sh.net.lock().unwrap().clone();
        let rssi = sh.rssi.load(Relaxed);
        let (l1, l2) = match net.mode {
            NetMode::Station => ("efos.local".to_string(), format!("{} · {} dBm", net.ip, rssi)),
            NetMode::SetupAp => ("Setup mode".to_string(), format!("Join {} · {}", net.ssid, net.ip)),
            NetMode::Off => ("No network".to_string(), String::new()),
        };
        let up = self.started.elapsed().as_secs();
        let l3 = if up < 3600 {
            format!("Up {} min", up / 60)
        } else {
            format!("Up {} h {} min", up / 3600, up / 60 % 60)
        };
        let sig = format!("{l1}|{l2}|{l3}");
        if sig != self.sig_info {
            self.sig_info = sig;
            let base = &self.base.as_ref().expect("ana ekran katmanı yok").layer;
            self.strip_top.draw_over(fb, |s| {
                gfx::copy_rect(s, base, INFO_R.x, INFO_R.y, INFO_R.w, INFO_R.h);
                gfx::text_r(s, &F_B18, 760, 76, &l1, HOME_FG);
                gfx::text_r(s, &F_R16, 760, 100, &l2, HOME_MU);
                gfx::text_r(s, &F_R16, 760, 124, &l3, HOME_MU);
            });
        }

        // --- Durum şeridi ---
        let sd = sh.sd.lock().unwrap().clone();
        let sd_txt = match (&sd, sd::mounted()) {
            (Some(i), true) => format!("SD {} free", sd::human(i.free)),
            _ => "No SD".to_string(),
        };
        let wifi_txt = match net.mode {
            NetMode::Station => net.ssid.clone(),
            NetMode::SetupAp => "Setup AP".into(),
            NetMode::Off => "Offline".into(),
        };
        // USB çipi: ses kartı takılı mı, radyo çalıyor mu
        let (usb_txt, usb_ok) = match crate::radio::get() {
            Some(r) if r.card.lock().unwrap().is_some() => (if r.playing() { "Radio on" } else { "USB audio" }, true),
            Some(r) if r.playing() => ("Radio on", true),
            _ => ("USB –", false),
        };
        let sig = format!("{sd_txt}|{wifi_txt}|{}|{usb_txt}", net.mode == NetMode::Station);
        if sig != self.sig_bar {
            self.sig_bar = sig;
            let base = &self.base.as_ref().expect("ana ekran katmanı yok").layer;
            let online = net.mode == NetMode::Station;
            let sd_ok = sd::mounted();
            self.strip_top.draw_over(fb, |s| {
                gfx::copy_rect(s, base, 0, 0, W as i32, BAR_H);
                // Sağdan sola: ağ adı, Wi-Fi simgesi, SD çipi, USB çipi
                let mut x = 784;
                let w = gfx::text_w(&F_R16, &wifi_txt);
                gfx::text(s, &F_R16, x - w, 23, &wifi_txt, HOME_FG);
                x -= w + 26;
                let col = if online { HOME_FG } else { rgb(0x6b7a94) };
                icons::draw(s, Icon::Wifi, x, 7, 20, col, 2.0);
                x -= 14;
                x = chip(s, x, &sd_txt, sd_ok);
                chip(s, x - 10, usb_txt, usb_ok);
            });
        }
    }
}

/// Sağ kenarı `right` olan hap biçimli çip; sol kenarını döndürür
fn chip(fb: &mut Framebuffer, right: i32, txt: &str, ok: bool) -> i32 {
    let w = gfx::text_w(&F_R14, txt) + 18;
    let x = right - w;
    if ok {
        gfx::rbox(fb, x, 7, w, 21, 10, 0x2f8f5b, 0x2f8f5b, 0.33);
        gfx::text(fb, &F_R14, x + 9, 22, txt, rgb(0x9fe0b8));
    } else {
        gfx::rbox(fb, x, 7, w, 21, 10, 0xffffff, 0xffffff, 0.10);
        gfx::text(fb, &F_R14, x + 9, 22, txt, rgb(0xc4cede));
    }
    x
}

/// Basılı karo: üstüne yarı saydam koyu katman
fn press_overlay(fb: &mut Framebuffer, r: Rect, radius: i32) {
    let _ = radius;
    gfx::tint(fb, r.x, r.y, r.w, r.h, 0, 80);
}

/// Uygulama başlığı: ev tuşu, ad, sağda UTC saati ve ağ durumu
fn draw_header(fb: &mut Framebuffer, title: &str, cx: &Ctx, sig: &mut String, force: bool) {
    let now = apps::now_secs();
    let u = apps::tm(now, 0);
    let t = if apps::time_valid() { format!("{:02}:{:02} UTC", u.h, u.m) } else { "--:-- UTC".into() };
    let online = cx.shared.net.lock().unwrap().mode == NetMode::Station;
    let s = format!("{title}|{t}|{online}");
    if !force && *sig == s {
        return;
    }
    *sig = s;
    gfx::fill(fb, 0, 0, W as i32, HEADER, rgb(0x121a28));
    gfx::fill(fb, 0, HEADER - 1, W as i32, 1, c::LINE);
    icons::draw(fb, Icon::Home, 22, 10, 24, c::TX, 2.0);
    gfx::fill(fb, 72, 10, 1, 24, c::LINE);
    gfx::text(fb, &F_B22, 88, 30, title, c::TX);
    let x = 784 - gfx::text_w(&F_R16, &t);
    gfx::text(fb, &F_R16, x, 28, &t, c::MU);
    icons::draw(fb, Icon::Wifi, x - 30, 11, 20, if online { c::TX } else { c::DIM }, 2.0);
}

/// Ana ekranın durağan katmanı; dokunulabilir karoların listesini döndürür
/// Zemin: sol üstten yayılan elips biçimli renk geçişi (#23406b → #121a2b → #0b0e15)
fn paint_bg(fb: &mut Framebuffer, y0: i32, y1: i32) {
    let (c0, c1, c2) = (gfx::rgb_f(0x23406b), gfx::rgb_f(0x121a2b), gfx::rgb_f(0x0b0e15));
    let (cx, rx, ry) = (240.0f32, 560.0 * 1.414, 480.0 * 1.414);
    for y in y0.max(0) as usize..(y1 as usize).min(H) {
        for x in 0..W {
            let dx = (x as f32 - cx) / rx;
            let dy = y as f32 / ry;
            let t = (dx * dx + dy * dy).sqrt();
            let col = if t < 0.55 { gfx::mix3(c0, c1, t / 0.55) } else { gfx::mix3(c1, c2, ((t - 0.55) / 0.45).min(1.0)) };
            fb.buf[y * W + x] = gfx::dither565(col, x, y);
        }
    }
}

/// Bir sayfanın karoları ve sayfa noktaları
fn draw_grid(fb: &mut Framebuffer, page: usize) -> Vec<Slot> {
    let mut slots = Vec::new();
    for (i, a) in APPS.iter().enumerate().skip(page * PER_PAGE).take(PER_PAGE) {
        let k = (i - page * PER_PAGE) as i32;
        let (col, row) = (k % 6, k / 6);
        let x = GRID_X + col * COL_W + (COL_W - TILE) / 2;
        let y = GRID_Y + row * ROW_H;
        tile(fb, x, y, TILE, 18, a);
        gfx::text_c(fb, &F_R14, x + TILE / 2, y + TILE + 22, a.name, rgb(0xdfe6f0));
        slots.push(Slot { r: Rect::new(x - 20, y - 4, TILE + 40, TILE + 32), app: i, radius: 18 });
    }
    let n = pages() as i32;
    if n > 1 {
        for p in 0..n {
            let x = 400 - (n - 1) * 9 + p * 18;
            let col = if p as usize == page { rgb(0xe8eef8) } else { rgb(0x56637c) };
            gfx::disc(fb, x as f32, DOTS_Y as f32, 3.5, col);
        }
    }
    slots
}

/// Sayfayı katmana koyar: flash önbelleğinden (hızlı) ya da çizip önbelleğe yazarak
fn render_page(fb: &mut Framebuffer, page: usize) -> Vec<Slot> {
    if crate::homecache::load(page, fb.buf) {
        // Karoların yerleri çizmeden hesaplanır (geçici küçük katmana çizilmez)
        return slots_for(page);
    }
    let slots = build_home(fb, page);
    crate::homecache::store(page, fb.buf);
    slots
}

/// Bir sayfanın dokunma bölgeleri (draw_grid ve build_home ile aynı yerleşim)
fn slots_for(page: usize) -> Vec<Slot> {
    let mut slots = Vec::new();
    for i in (page * PER_PAGE..APPS.len()).take(PER_PAGE) {
        let k = (i - page * PER_PAGE) as i32;
        let (col, row) = (k % 6, k / 6);
        let x = GRID_X + col * COL_W + (COL_W - TILE) / 2;
        let y = GRID_Y + row * ROW_H;
        slots.push(Slot { r: Rect::new(x - 20, y - 4, TILE + 40, TILE + 32), app: i, radius: 18 });
    }
    let d = DOCK_R;
    let gap = (d.w - DOCK_TILE * DOCK.len() as i32) as f32 / DOCK.len() as f32;
    for (k, id) in DOCK.iter().enumerate() {
        let Some(i) = apps::find(id) else { continue };
        let x = d.x + (gap / 2.0 + k as f32 * (DOCK_TILE as f32 + gap)) as i32;
        let y = d.y + (d.h - DOCK_TILE) / 2;
        slots.push(Slot { r: Rect::new(x - 6, y - 6, DOCK_TILE + 12, DOCK_TILE + 12), app: i, radius: 15 });
    }
    slots
}

fn build_home(fb: &mut Framebuffer, page: usize) -> Vec<Slot> {
    let t0 = Instant::now();
    paint_bg(fb, 0, H as i32);

    gfx::blit_alpha(fb, 10, 8, crate::logo::SMALL);
    gfx::text(fb, &F_B16, 44, 23, "EFOS", HOME_FG);

    let mut slots = draw_grid(fb, page);

    // Alt çubuk: yarı saydam cam şerit
    let d = DOCK_R;
    gfx::shadow(fb, d.x, d.y + 6, d.w, d.h, 24, 14, 0.35);
    gfx::rbox(fb, d.x, d.y, d.w, d.h, 24, 0xffffff, 0xffffff, 0.19);
    gfx::rbox(fb, d.x, d.y + 1, d.w, d.h - 1, 24, 0x1a2436, 0x141b29, 0.55);
    let gap = (d.w - DOCK_TILE * DOCK.len() as i32) as f32 / DOCK.len() as f32;
    for (k, id) in DOCK.iter().enumerate() {
        let Some(i) = apps::find(id) else { continue };
        let x = d.x + (gap / 2.0 + k as f32 * (DOCK_TILE as f32 + gap)) as i32;
        let y = d.y + (d.h - DOCK_TILE) / 2;
        tile(fb, x, y, DOCK_TILE, 15, &APPS[i]);
        slots.push(Slot { r: Rect::new(x - 6, y - 6, DOCK_TILE + 12, DOCK_TILE + 12), app: i, radius: 15 });
    }
    log::info!("Ana ekran hazırlandı: {} ms", t0.elapsed().as_millis());
    slots
}

/// Simge karosu: gölge, üst kenarda ince parlama, renk geçişi, beyaz çizgi simge
fn tile(fb: &mut Framebuffer, x: i32, y: i32, size: i32, r: i32, a: &apps::AppInfo) {
    gfx::shadow(fb, x, y + 4, size, size, r, 10, 0.45);
    gfx::rbox(fb, x, y, size, size, r, 0xffffff, 0xffffff, 0.30);
    gfx::rbox(fb, x, y + 1, size, size - 1, r, a.colors.0, a.colors.1, 1.0);
    let isz = size * 38 / 70;
    let off = (size - isz) / 2;
    let col = if a.ready { rgb(0xffffff) } else { rgb(0xe6ebf2) };
    icons::draw(fb, a.icon, x + off, y + off, isz, col, 1.8);
}
