//! QMX / QMX+ telsizi: USB CDC seri portundan CAT ile okuma.
//!
//! Yalnız sorgu komutları gönderilir (FA; MD; SM; …); bu hizmet telsizi asla
//! göndermeye (TX) geçirmez. USB hub'a takılı ses kartıyla birlikte çalışır.
//!
//! Bilinen QMX huyu: kart yeniden başlarken QMX takılıysa QMX'in USB'si
//! kilitlenir; QMX 12 V'tan kapatılıp açılınca yeniden tanınır.

use core::ffi::c_void;
use core::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use esp_idf_svc::sys::{esp, extra as x, EspError};
use log::{info, warn};

pub const VID: u16 = 0x0483;
pub const PID: u16 = 0xA34C;

pub fn is_qmx(vid: u16, pid: u16) -> bool {
    vid == VID && pid == PID
}

#[derive(Clone, Default, Debug)]
pub struct State {
    /// CAT portu açık
    pub connected: bool,
    /// VFO A (Hz)
    pub freq: Option<u64>,
    pub mode: String,
    /// SM yanıtı (ham, 0000..)
    pub smeter: Option<u32>,
    /// Gönderiyor mu (TQ)
    pub tx: bool,
    /// Gönderme gücü (W, PC) ve SWR (SW) — yalnız gönderirken anlamlı
    pub power: Option<f32>,
    pub swr: Option<f32>,
    /// Son başarılı yanıt
    pub last_rx: Option<Instant>,
}

static STATE: Mutex<State> = Mutex::new(State {
    connected: false,
    freq: None,
    mode: String::new(),
    smeter: None,
    tx: false,
    power: None,
    swr: None,
    last_rx: None,
});
static GEN: AtomicU32 = AtomicU32::new(0);
static ATTACHED: AtomicBool = AtomicBool::new(false);
static GONE: AtomicBool = AtomicBool::new(false);
static RX: Mutex<String> = Mutex::new(String::new());
/// Meters açıkken daha sık sorulur
static FAST: AtomicBool = AtomicBool::new(false);
/// Web'den gelen tek seferlik sorgu ve yanıtı
static PROBE: Mutex<Option<String>> = Mutex::new(None);
static PROBE_RX: Mutex<String> = Mutex::new(String::new());

pub fn state() -> State {
    STATE.lock().unwrap().clone()
}

/// Durum her değiştiğinde artar
pub fn generation() -> u32 {
    GEN.load(Relaxed)
}

pub fn set_fast(on: bool) {
    FAST.store(on, Relaxed)
}

/// USB tanı istemcisi QMX'i gördü
pub fn attached() {
    info!("QMX takıldı");
    ATTACHED.store(true, Relaxed);
}

/// Yalnız okuma komutlarına izin verilir (gönderme/ayar değiştiren komutlar reddedilir)
fn read_only(cmd: &str) -> bool {
    cmd.split(';').filter(|c| !c.is_empty()).all(|c| {
        let c = c.trim();
        c.len() >= 2 && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '|' || ch == ' ')
            && c.len() <= 2 + if c.starts_with("MM") { 40 } else { 0 }
    })
}

/// Web tanısı: salt okunur sorgu gönder, ~400 ms içinde gelen yanıtı döndür
pub fn probe(cmd: &str) -> Result<String, &'static str> {
    if !read_only(cmd) {
        return Err("only query commands (two letters + ';') are allowed");
    }
    if !STATE.lock().unwrap().connected {
        return Err("QMX not connected");
    }
    PROBE_RX.lock().unwrap().clear();
    *PROBE.lock().unwrap() = Some(cmd.to_string());
    std::thread::sleep(Duration::from_millis(500));
    Ok(PROBE_RX.lock().unwrap().clone())
}

unsafe extern "C" fn data_cb(data: *const u8, len: usize, _arg: *mut c_void) -> bool {
    let s = String::from_utf8_lossy(core::slice::from_raw_parts(data, len)).to_string();
    {
        let mut p = PROBE_RX.lock().unwrap();
        if p.len() < 1024 {
            p.push_str(&s);
        }
    }
    let mut rx = RX.lock().unwrap();
    rx.push_str(&s);
    if rx.len() > 1024 {
        let cut = rx.len() - 512;
        rx.drain(..cut);
    }
    true
}

unsafe extern "C" fn event_cb(ev: *const x::cdc_acm_host_dev_event_data_t, _arg: *mut c_void) {
    let ev = &*ev;
    if ev.type_ == x::cdc_acm_host_dev_event_t_CDC_ACM_HOST_DEVICE_DISCONNECTED {
        GONE.store(true, Relaxed);
    } else if ev.type_ == x::cdc_acm_host_dev_event_t_CDC_ACM_HOST_ERROR {
        warn!("QMX CDC hata: {}", ev.data.error);
    }
}

struct Cat(x::cdc_acm_dev_hdl_t);

impl Cat {
    fn open(iface: u8) -> Result<Self, EspError> {
        unsafe {
            let mut oc: x::cdc_acm_host_open_config_t = core::mem::zeroed();
            // Hub'da ses kartı da var: yalnız QMX seçilsin
            oc.vid = VID;
            oc.pid = PID;
            oc.interface_idx = iface;
            oc.connection_timeout_ms = 1000;
            oc.out_buffer_size = 64;
            oc.in_buffer_size = 64;
            oc.event_cb = Some(event_cb);
            oc.data_cb = Some(data_cb);
            let mut h: x::cdc_acm_dev_hdl_t = null_mut();
            esp!(x::cdc_acm_host_open_v2(&oc, &mut h))?;
            Ok(Self(h))
        }
    }

    fn send(&self, cmd: &str) -> bool {
        unsafe { x::cdc_acm_host_data_tx_blocking(self.0, cmd.as_ptr(), cmd.len(), 200) == 0 }
    }
}

impl Drop for Cat {
    fn drop(&mut self) {
        unsafe {
            x::cdc_acm_host_close(self.0);
        }
    }
}

/// Tampondaki tam yanıtları (";" ile biten) çıkarır
fn take_replies() -> Vec<String> {
    let mut rx = RX.lock().unwrap();
    let Some(end) = rx.rfind(';') else { return Vec::new() };
    let done: String = rx.drain(..=end).collect();
    done.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

fn mode_name(code: &str) -> &'static str {
    match code.trim() {
        "1" => "LSB",
        "2" => "USB",
        "3" => "CW",
        "4" => "FM",
        "5" => "AM",
        "6" => "DIGI",
        "7" => "CW-R",
        "9" => "DIGI-R",
        _ => "?",
    }
}

fn apply(st: &mut State, r: &str) -> bool {
    let (k, v) = r.split_at(2.min(r.len()));
    let mut new = st.clone();
    match k {
        "FA" if v.len() == 11 => new.freq = v.parse().ok(),
        "MD" => new.mode = mode_name(v).to_string(),
        "SM" => new.smeter = v.trim().parse().ok(),
        "TQ" => new.tx = v.trim() == "1",
        "PC" => new.power = v.trim().parse().ok(),
        "SW" => new.swr = v.trim().parse::<f32>().ok(),
        _ => return false,
    }
    let changed = new.freq != st.freq || new.mode != st.mode || new.smeter != st.smeter
        || new.tx != st.tx || new.power != st.power || new.swr != st.swr;
    *st = new;
    st.last_rx = Some(Instant::now());
    changed
}

/// Hizmeti başlatır (USB host önceden kurulmuş olmalı)
pub fn start() {
    let r = crate::task::spawn_psram(c"qmx", 6 * 1024, 4, esp_idf_svc::hal::cpu::Core::Core0, run);
    if r.is_err() {
        warn!("QMX görevi başlatılamadı");
    }
}

fn run() {
    let mut cat: Option<Cat> = None;
    let mut next_try = Instant::now();
    let mut last_poll = Instant::now();
    let mut polls: u32 = 0;
    let mut logged: Vec<String> = Vec::new();
    loop {
        std::thread::sleep(Duration::from_millis(50));
        if GONE.swap(false, Relaxed) && cat.is_some() {
            info!("QMX çıkarıldı");
            cat = None;
            ATTACHED.store(false, Relaxed);
            *STATE.lock().unwrap() = State::default();
            GEN.fetch_add(1, Relaxed);
        }
        if cat.is_none() {
            if !ATTACHED.load(Relaxed) || Instant::now() < next_try {
                continue;
            }
            next_try = Instant::now() + Duration::from_secs(3);
            match Cat::open(0) {
                Ok(c) => {
                    info!("QMX CAT portu açıldı");
                    RX.lock().unwrap().clear();
                    c.send("FA;MD;SM;");
                    cat = Some(c);
                    STATE.lock().unwrap().connected = true;
                    GEN.fetch_add(1, Relaxed);
                }
                Err(e) => warn!("QMX CAT portu açılamadı: {e}"),
            }
            continue;
        }
        let c = cat.as_ref().unwrap();
        if let Some(p) = PROBE.lock().unwrap().take() {
            info!("QMX sorgu: {p}");
            c.send(&p);
        }
        let period = if FAST.load(Relaxed) { 200 } else { 1000 };
        if last_poll.elapsed() >= Duration::from_millis(period) {
            last_poll = Instant::now();
            polls += 1;
            // SM her seferinde; frekans/mod daha seyrek; TX durumu Meters açıkken
            let q = if FAST.load(Relaxed) {
                if polls % 3 == 0 { "FA;MD;SM;TQ;" } else { "SM;TQ;PC;SW;" }
            } else {
                "FA;MD;SM;"
            };
            if !c.send(q) {
                warn!("QMX'e yazılamadı");
            }
        }
        let replies = take_replies();
        if replies.is_empty() {
            continue;
        }
        let mut st = STATE.lock().unwrap();
        let mut changed = false;
        for r in &replies {
            // Tanı: her yanıt türünün ilk örneğini kayda yaz
            let k: String = r.chars().take(2).collect();
            if !logged.contains(&k) {
                info!("QMX yanıtı: {r}");
                logged.push(k);
            }
            changed |= apply(&mut st, r);
        }
        drop(st);
        if changed {
            GEN.fetch_add(1, Relaxed);
        }
    }
}
