//! Uygulama çerçevesi: her uygulama açılırken oluşturulur, kapanınca düşer
//! (belleği geri verir). Kabuk üstte 44 piksellik başlık şeridini çizer;
//! uygulama yalnız altındaki alanı (y ≥ HEADER) kullanır.

pub mod calc;
pub mod clock;
pub mod cwtrain;
pub mod dx;
pub mod files;
pub mod ft8log;
pub mod kbd;
pub mod meters;
pub mod music;
pub mod notes;
pub mod paint;
pub mod pan;
pub mod placeholder;
pub mod prop;
pub mod radio;
pub mod rfcalc;
pub mod settings;
pub mod system;

use std::sync::Arc;

use crate::fonts::*;
use crate::gfx::{self, rgb, Font};
use crate::icons::Icon;
use crate::lcd::{Framebuffer, W};
use crate::state::Shared;
use crate::storage::Storage;

pub const HEADER: i32 = 44;

/// Uygulama alanının renkleri
#[allow(dead_code)]
pub mod c {
    use crate::gfx::rgb;
    pub const BG: u16 = rgb(0x0b0f17);
    pub const CARD: u16 = rgb(0x151c28);
    pub const CARD2: u16 = rgb(0x1c2535);
    pub const LINE: u16 = rgb(0x263247);
    pub const TX: u16 = rgb(0xe8eef8);
    pub const MU: u16 = rgb(0x8494b2);
    pub const DIM: u16 = rgb(0x56637c);
    pub const BLUE: u16 = rgb(0x4d9bff);
    pub const GREEN: u16 = rgb(0x3fcf8e);
    pub const AMBER: u16 = rgb(0xf0b450);
    pub const RED: u16 = rgb(0xf87171);
}

#[derive(Clone, Copy, Debug)]
pub enum Touch {
    Down(i32, i32),
    Move(i32, i32),
    Up(i32, i32),
}

#[allow(dead_code)]
pub enum Action {
    None,
    Home,
}

pub struct Ctx {
    pub shared: Arc<Shared>,
    pub storage: Arc<Storage>,
}

pub trait App {
    /// Açılışta bir kez: uygulama alanını baştan çizer
    fn enter(&mut self, fb: &mut Framebuffer, cx: &Ctx);
    /// Saniyede ~30 kez: değişen yerleri günceller
    fn tick(&mut self, _fb: &mut Framebuffer, _cx: &Ctx) {}
    fn touch(&mut self, _t: Touch, _fb: &mut Framebuffer, _cx: &Ctx) -> Action {
        Action::None
    }
}

pub struct AppInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub icon: Icon,
    /// Simge karosunun renk geçişi (üst, alt)
    pub colors: (u32, u32),
    /// Bu aşamada hazır mı (değilse "yakında" ekranı açılır)
    pub ready: bool,
    /// Tam ekran: kabuk başlık şeridi çizmez (dönüş kaydırmayla)
    pub full: bool,
    pub make: fn(&'static AppInfo) -> Box<dyn App>,
}

#[allow(dead_code)]
fn ph(i: &'static AppInfo) -> Box<dyn App> {
    Box::new(placeholder::Placeholder::new(i))
}

/// Ana ekrandaki sıra
pub static APPS: [AppInfo; 16] = [
    AppInfo { id: "pan", name: "Panadapter", icon: Icon::Pan, colors: (0x2f7de0, 0x1c58b0), ready: true, full: false, make: |_| Box::new(pan::Pan::new()) },
    AppInfo { id: "radio", name: "Radio", icon: Icon::Radio, colors: (0xe0632f, 0xb0421c), ready: true, full: true, make: |_| Box::new(radio::RadioApp) },
    AppInfo { id: "meters", name: "Meters", icon: Icon::Meter, colors: (0xd8a43a, 0xa87a1e), ready: true, full: false, make: |_| Box::new(meters::Meters::new()) },
    AppInfo { id: "prop", name: "Propagation", icon: Icon::Globe, colors: (0x2fb08a, 0x1c8064), ready: true, full: false, make: |_| Box::new(prop::Prop::new()) },
    AppInfo { id: "dx", name: "DX Cluster", icon: Icon::Dx, colors: (0x8a5ae0, 0x6236b0), ready: true, full: false, make: |_| Box::new(dx::DxApp::new()) },
    AppInfo { id: "ft8", name: "FT8 Log", icon: Icon::Ft8, colors: (0x3a9ab0, 0x1e7084), ready: true, full: false, make: |_| Box::new(ft8log::Ft8Log::new()) },
    AppInfo { id: "clock", name: "Clock", icon: Icon::Clock, colors: (0x5a6170, 0x3a404c), ready: true, full: false, make: |_| Box::new(clock::Clock::new()) },
    AppInfo { id: "cw", name: "CW Trainer", icon: Icon::Key, colors: (0xc94a6e, 0x99304f), ready: true, full: false, make: |_| Box::new(cwtrain::CwTrainer::new()) },
    AppInfo { id: "rfcalc", name: "RF Calc", icon: Icon::Calc, colors: (0x5a6170, 0x3a404c), ready: true, full: false, make: |_| Box::new(rfcalc::RfCalc::new()) },
    AppInfo { id: "files", name: "Files", icon: Icon::Folder, colors: (0xd8a43a, 0xa87a1e), ready: true, full: false, make: |_| Box::new(files::Files::new()) },
    AppInfo { id: "settings", name: "Settings", icon: Icon::Gear, colors: (0x3e4656, 0x262c38), ready: true, full: false, make: |_| Box::new(settings::Settings::new()) },
    AppInfo { id: "system", name: "System", icon: Icon::Chip, colors: (0x3e4656, 0x262c38), ready: true, full: false, make: |_| Box::new(system::System::new()) },
    // 2. sayfa
    AppInfo { id: "notes", name: "Notes", icon: Icon::Note, colors: (0xf0b429, 0xc08a10), ready: true, full: false, make: |_| Box::new(notes::Notes::new()) },
    AppInfo { id: "paint", name: "Paint", icon: Icon::Brush, colors: (0xe0507a, 0xb02e58), ready: true, full: false, make: |_| Box::new(paint::Paint::new()) },
    AppInfo { id: "calc", name: "Calculator", icon: Icon::Calc, colors: (0x3fae6a, 0x2a8050), ready: true, full: false, make: |_| Box::new(calc::Calc::new()) },
    AppInfo { id: "music", name: "Music", icon: Icon::Music, colors: (0x4a6ee0, 0x2c4cb0), ready: true, full: false, make: |_| Box::new(music::Music::new()) },
];

/// Alt çubuktaki uygulamalar
pub const DOCK: [&str; 4] = ["pan", "radio", "files", "settings"];

pub fn find(id: &str) -> Option<usize> {
    APPS.iter().position(|a| a.id == id)
}

// ---------------------------------------------------------------------------
// Ortak çizim parçaları

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn hit(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Uygulama alanını temizler
pub fn clear(fb: &mut Framebuffer) {
    gfx::fill(fb, 0, HEADER, W as i32, fb.h as i32 - HEADER, c::BG);
}

/// Başlıklı kart çerçevesi
pub fn card(fb: &mut Framebuffer, r: Rect, title: &str) {
    gfx::rrect(fb, r.x, r.y, r.w, r.h, 12, c::CARD);
    if !title.is_empty() {
        gfx::text(fb, &F_B14, r.x + 16, r.y + 24, title, c::MU);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    Normal,
    Primary,
    Danger,
    Pressed,
}

pub fn button(fb: &mut Framebuffer, r: Rect, label: &str, style: Btn) {
    let (bg, fg) = match style {
        Btn::Normal => (c::CARD2, c::TX),
        Btn::Primary => (rgb(0x2563c9), c::TX),
        Btn::Danger => (rgb(0x7a2a2a), c::TX),
        Btn::Pressed => (rgb(0x33415a), c::TX),
    };
    gfx::rrect(fb, r.x, r.y, r.w, r.h, 10, bg);
    let f: &Font = &F_B16;
    gfx::text_c(fb, f, r.x + r.w / 2, r.y + r.h / 2 + 6, label, fg);
}

/// Anahtar–değer satırı: anahtar solda soluk, değer sağda
pub fn kv(fb: &mut Framebuffer, x: i32, w: i32, y: i32, k: &str, v: &str) {
    gfx::text(fb, &F_R16, x, y, k, c::MU);
    let v = gfx::fit(&F_R16, v, w - 150);
    gfx::text_r(fb, &F_R16, x + w, y, &v, c::TX);
}

/// Ekran dışı şerit: titremesiz güncelleme için önce buraya çizilir, sonra kopyalanır.
pub struct Strip {
    pub y0: i32,
    pub layer: Framebuffer,
    /// Havuzdan alınan tamponun kullanılmayan kuyruğu (bırakılınca birleştirilir)
    rest: &'static mut [u16],
}

/// Büyük şeritler tam ekran boyunda ayrılır: uygulama şeritleri (436 satır) ve
/// radyonun tam ekran katmanı (480 satır) aynı tamponu sırayla kullanır.
const BIG_ROWS: usize = 480;

/// Kullanılmayan şerit tamponları. `Framebuffer::layer` belleği ömür boyu ayırır
/// (geri vermez); uygulamalar her açılışta yeni şerit istediği için tamponlar
/// burada saklanıp yeniden kullanılır. Yoksa her açılış ~680 KB PSRAM yitirir.
static POOL: std::sync::Mutex<Vec<&'static mut [u16]>> = std::sync::Mutex::new(Vec::new());

impl Strip {
    pub fn new(y0: i32, h: usize) -> Self {
        Self::try_new(y0, h).expect("şerit tamponu için bellek yok")
    }

    /// Bellek yoksa None (çökmek yerine uyarı gösterilebilir)
    pub fn try_new(y0: i32, h: usize) -> Option<Self> {
        let need = h * W;
        let reused = {
            let mut pool = POOL.lock().unwrap();
            // En küçük yeten tampon (küçük şeritler büyük tamponu kapmasın)
            pool.iter()
                .enumerate()
                .filter(|(_, b)| b.len() >= need && (h >= 400 || b.len() < 400 * W))
                .min_by_key(|(_, b)| b.len())
                .map(|(i, _)| i)
                .map(|i| pool.swap_remove(i))
        };
        let buf: &'static mut [u16] = match reused {
            Some(b) => b,
            None => {
                let size = if h >= 400 { BIG_ROWS.max(h) * W } else { need };
                let mut v: Vec<u16> = Vec::new();
                if v.try_reserve_exact(size).is_err() {
                    log::warn!("Şerit için {} KB ayrılamadı", size * 2 / 1024);
                    return None;
                }
                v.resize(size, c::BG);
                Box::leak(v.into_boxed_slice())
            }
        };
        let (a, rest) = buf.split_at_mut(need);
        Some(Self { y0, layer: Framebuffer { buf: a, h }, rest })
    }

    /// Şeridi zemin rengiyle temizler, çizdirir, ekrana yazar (şeridin tamamı).
    /// Çizim işlevi şeridin kendi koordinatlarıyla (y - y0) çalışır.
    pub fn draw(&mut self, fb: &mut Framebuffer, f: impl FnOnce(&mut Framebuffer)) {
        let h = self.layer.h;
        let o = self.y0 as usize * W;
        self.layer.buf.fill(c::BG);
        f(&mut self.layer);
        fb.buf[o..o + h * W].copy_from_slice(&self.layer.buf);
    }

    /// `draw` gibi, ama ekrandaki içeriğin üstüne çizer: işlevin dokunmadığı yerler kalır
    /// (ana ekranın üst şeridi saat, bilgi ve durumu ayrı ayrı günceller).
    pub fn draw_over(&mut self, fb: &mut Framebuffer, f: impl FnOnce(&mut Framebuffer)) {
        let h = self.layer.h;
        let o = self.y0 as usize * W;
        self.layer.buf.copy_from_slice(&fb.buf[o..o + h * W]);
        f(&mut self.layer);
        fb.buf[o..o + h * W].copy_from_slice(&self.layer.buf);
    }

    /// Yalnız ekranın y..y+h satırlarını (tam genişlik) yeniden çizer; işlev y kaymasını alır.
    /// Tam ekran çizimi PSRAM'de ~2 MB taşır; küçük değişiklikler için bu kullanılır.
    pub fn rows(&mut self, fb: &mut Framebuffer, y: i32, h: i32, f: impl FnOnce(&mut Framebuffer, i32)) {
        let n = h as usize * W;
        let o = y as usize * W;
        self.layer.buf[..n].fill(c::BG);
        f(&mut self.layer, -y);
        fb.buf[o..o + n].copy_from_slice(&self.layer.buf[..n]);
    }

    /// Bir bölgeyi şerit içinde, zemini `bg` ile boyayıp yeniden çizer
    pub fn region(&mut self, fb: &mut Framebuffer, r: Rect, bg: u16, f: impl FnOnce(&mut Framebuffer, i32)) {
        let y0 = self.y0;
        let (ly, h) = (r.y - y0, r.h);
        let o0 = (r.y as usize) * W;
        let n = h as usize * W;
        let lo = ly as usize * W;
        self.layer.buf[lo..lo + n].copy_from_slice(&fb.buf[o0..o0 + n]);
        gfx::fill(&mut self.layer, r.x, ly, r.w, h, bg);
        f(&mut self.layer, -y0);
        // Yalnız bölgenin sütunlarını geri yaz
        for yy in 0..h as usize {
            let a = (ly as usize + yy) * W + r.x.max(0) as usize;
            let b = (r.y as usize + yy) * W + r.x.max(0) as usize;
            let len = r.w.min(W as i32 - r.x) as usize;
            fb.buf[b..b + len].copy_from_slice(&self.layer.buf[a..a + len]);
        }
    }
}

/// Yerel ve UTC zaman (çözülmüş)
pub struct Tm {
    pub h: i32,
    pub m: i32,
    pub s: i32,
    pub wday: i32,
    pub mday: i32,
    pub mon: i32,
    pub year: i32,
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Saat kurulmuş mu (SNTP gelmeden 1970'tedir)
pub fn time_valid() -> bool {
    now_secs() > 1_700_000_000
}

/// Unix zamanını (saniye) takvime çevirir; `off_min` dakika eklenir
pub fn tm(t: i64, off_min: i32) -> Tm {
    let t = t + off_min as i64 * 60;
    let days = t.div_euclid(86400);
    let sod = t.rem_euclid(86400);
    // Howard Hinnant'ın tarih algoritması
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    Tm {
        h: (sod / 3600) as i32,
        m: (sod / 60 % 60) as i32,
        s: (sod % 60) as i32,
        wday: ((days + 4).rem_euclid(7)) as i32, // 1970-01-01 perşembe
        mday: d as i32,
        mon: m as i32,
        year: y as i32,
    }
}

pub const WEEKDAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
pub const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];

/// "UTC+3", "UTC+5:30", "UTC−4"
pub fn tz_label(min: i32) -> String {
    let sign = if min < 0 { "−" } else { "+" };
    let a = min.abs();
    if a % 60 == 0 {
        format!("UTC{sign}{}", a / 60)
    } else {
        format!("UTC{sign}{}:{:02}", a / 60, a % 60)
    }
}

impl Drop for Strip {
    fn drop(&mut self) {
        let a = std::mem::take(&mut self.layer.buf);
        let r = std::mem::take(&mut self.rest);
        let len = a.len() + r.len();
        if len > 0 {
            // a ve r aynı tamponun art arda iki parçası: yeniden birleştir
            let ptr = if a.is_empty() { r.as_mut_ptr() } else { a.as_mut_ptr() };
            let buf = unsafe { core::slice::from_raw_parts_mut(ptr, len) };
            POOL.lock().unwrap().push(buf);
        }
    }
}
