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

pub fn state_locked() -> i32 {
    crate::diag::locked_pub(&STATE)
}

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

static ADDR: AtomicU32 = AtomicU32::new(0);
/// Bildirilen ses girişi arayüzleri (adres, arayüz); QMX'inki seçilir
static RX_IFACES: Mutex<Vec<(u8, u8)>> = Mutex::new(Vec::new());
static AUDIO_GONE: AtomicBool = AtomicBool::new(false);
/// QMX I/Q modunda mı (Q91): ses yerine I/Q gelir, FT8 için çözülmesi gerekir
static IQ_MODE: AtomicBool = AtomicBool::new(false);

/// Panadapter'den alış ayarı: yalnız FA (frekans) ve MD (mod) komutları.
/// TX komutu buradan asla gönderilmez.
static WRITES: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn tune(hz: u64) {
    if (100_000..=60_000_000).contains(&hz) {
        WRITES.lock().unwrap().push(format!("FA{hz:011};"));
        let mut st = STATE.lock().unwrap();
        st.freq = Some(hz);
        GEN.fetch_add(1, Relaxed);
    }
}

/// Mod: 1 LSB, 2 USB, 3 CW, 5 AM (QMX 1_04_001+, yalnız alma), 6 DIGI
pub fn set_mode(code: u8) {
    if matches!(code, 1 | 2 | 3 | 5 | 6) {
        WRITES.lock().unwrap().push(format!("MD{code};"));
        STATE.lock().unwrap().mode = mode_name(&code.to_string()).to_string();
        GEN.fetch_add(1, Relaxed);
    }
}

pub fn iq_mode() -> bool {
    IQ_MODE.load(Relaxed)
}

/// QMX ses girişi açık mı (radyo/müzik çalarken kapanır)
pub fn audio_on() -> bool {
    AUDIO_ON.load(Relaxed)
}

/// TX ölçüm isteği: (ayar Hz, ton Hz, süre ms) ve sonucu
static TXTEST: Mutex<Option<(u64, u32, u32)>> = Mutex::new(None);
static TXRES: Mutex<Option<String>> = Mutex::new(None);

/// Kısa TX ile güç/SWR ölçer (yalnız 20 m, ≤4 s). Sonucu bekler (≤15 s).
pub fn tx_test(dial: u64, tone: u32, ms: u32) -> Result<String, &'static str> {
    if !(14_000_000..=14_347_000).contains(&dial) || !(300..=2_900).contains(&tone) || ms > 4_000 {
        return Err("sınır dışı (yalnız 20 m, ton 300-2900 Hz, ≤4000 ms)");
    }
    if !STATE.lock().unwrap().connected {
        return Err("QMX bağlı değil");
    }
    *TXRES.lock().unwrap() = None;
    *TXTEST.lock().unwrap() = Some((dial, tone, ms));
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(100));
        if let Some(r) = TXRES.lock().unwrap().take() {
            return Ok(r);
        }
    }
    Err("zaman aşımı")
}

/// Komut gönderir, bekler, gelen yanıtları döndürür
fn ask(c: &Cat, cmd: &str, wait_ms: u64) -> Vec<String> {
    let _ = take_replies();
    c.send(cmd);
    std::thread::sleep(Duration::from_millis(wait_ms));
    take_replies()
}

fn val<'a>(rs: &'a [String], k: &str) -> Option<&'a str> {
    rs.iter().rev().find(|r| r.starts_with(k)).map(|r| &r[k.len()..])
}

fn run_tx_test(c: &Cat, dial: u64, tone: u32, ms: u32) -> String {
    let before = ask(c, "FA;QB;QC;TQ;", 300);
    let prev_fa = val(&before, "FA").and_then(|v| v.parse::<u64>().ok());
    let qb = val(&before, "QB").unwrap_or("0").to_string();
    let qc = val(&before, "QC").unwrap_or("").to_string();
    if val(&before, "TQ") != Some("0") {
        return format!("İPTAL: QMX alışta görünmüyor ({before:?})");
    }
    // QMX kendi güvenliği: CAT sessiz kalırsa 5 s'de alışa döner
    ask(c, "QB1;QC5;", 150);
    let set = ask(c, &format!("FA{dial:011};FA;"), 400);
    if val(&set, "FA").and_then(|v| v.parse::<u64>().ok()) != Some(dial) {
        ask(c, &format!("QB{qb};"), 100);
        return format!("İPTAL: frekans ayarlanamadı ({set:?})");
    }
    info!("TX TESTİ: {dial} Hz + {tone} Hz ton, {ms} ms");
    let mut pw: Vec<u32> = Vec::new();
    let mut sw: Vec<u32> = Vec::new();
    ask(c, "TX;", 60);
    ask(c, &format!("TA{tone}.00;"), 250);
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(ms as u64) {
        let r = ask(c, "PC;SW;", 250);
        if let Some(p) = val(&r, "PC").and_then(|v| v.parse().ok()) {
            pw.push(p);
        }
        if let Some(s) = val(&r, "SW").and_then(|v| v.parse().ok()) {
            sw.push(s);
        }
    }
    ask(c, "TA0;", 20);
    let after = ask(c, "RX;TQ;", 200);
    let rx_ok = val(&after, "TQ") == Some("0");
    if !rx_ok {
        ask(c, "RX;", 200);
    }
    if let Some(f) = prev_fa {
        ask(c, &format!("FA{f:011};"), 150);
    }
    ask(c, &format!("QB{qb};{}", if qc.is_empty() { String::new() } else { format!("QC{qc};") }), 150);
    let pmax = pw.iter().copied().max();
    let smin = sw.iter().copied().filter(|&s| s > 0).min();
    let r = format!(
        "güç örnekleri {pw:?} (0.1 W), SWR örnekleri {sw:?} (0.01); en yüksek güç {} W, SWR {}; alışa dönüş {}",
        pmax.map(|p| format!("{:.1}", p as f32 / 10.0)).unwrap_or("-".into()),
        smin.map(|s| format!("{:.2}", s as f32 / 100.0)).unwrap_or("-".into()),
        if rx_ok { "tamam" } else { "RX yeniden gönderildi" }
    );
    info!("TX TESTİ sonucu: {r}");
    r
}

/// Hoparlör (ses kartı) çalmak istiyor: USB host kanalları yetmediği için
/// (S3'te 8 kanal) QMX ses girişi bu sürede kapatılır, sonra yeniden açılır.
static SPK_WANT: AtomicBool = AtomicBool::new(false);
static AUDIO_ON: AtomicBool = AtomicBool::new(false);
/// true: hoparlör açılınca QMX sesi kapanmaz. CDC bildirim ucu kapatıldığından
/// (components/usb_host_cdc_acm) hub + CAT + QMX ses + ses kartı 8 kanala sığıyor.
pub static SHARE: AtomicBool = AtomicBool::new(true);

/// Ses kartı akışı başlamadan önce çağrılır; QMX sesi kapanana dek (≤1.5 s) bekler.
pub fn speaker_claim() {
    if SHARE.load(Relaxed) {
        return;
    }
    SPK_WANT.store(true, Relaxed);
    let t = Instant::now();
    while AUDIO_ON.load(Relaxed) && t.elapsed() < Duration::from_millis(1500) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Ses kartı akışı durdu: QMX sesi yeniden açılabilir.
pub fn speaker_release() {
    SPK_WANT.store(false, Relaxed);
}

/// USB tanı istemcisi QMX'i gördü
pub fn attached(addr: u8) {
    info!("QMX takıldı (adres {addr})");
    ADDR.store(addr as u32, Relaxed);
    ATTACHED.store(true, Relaxed);
}

/// UAC sürücüsü bir ses girişi arayüzü bildirdi
pub fn rx_found(addr: u8, iface: u8) {
    RX_IFACES.lock().unwrap().push((addr, iface));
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
        "Q9" => {
            let on = v.trim() == "1";
            if IQ_MODE.swap(on, Relaxed) != on {
                info!("QMX I/Q modu: {}", if on { "açık (FT8 için I/Q çözülecek)" } else { "kapalı (normal ses)" });
            }
            return false;
        }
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
    let mut audio: Option<audio::Stream> = None;
    let mut audio_retry = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(50));
        crate::diag::beat(crate::diag::QMX, 1);
        if AUDIO_GONE.swap(false, Relaxed) {
            if let Some(a) = audio.take() {
                a.close();
            }
            AUDIO_ON.store(false, Relaxed);
        }
        if SPK_WANT.load(Relaxed) {
            if let Some(a) = audio.take() {
                info!("QMX ses girişi hoparlör için kapatıldı (FT8 duraklar)");
                a.close();
                audio_retry = Instant::now() + Duration::from_secs(1);
            }
            AUDIO_ON.store(false, Relaxed);
        }
        // QMX'in ses girişini aç (FT8 için)
        if audio.is_none() && cat.is_some() && !SPK_WANT.load(Relaxed) && Instant::now() >= audio_retry {
            let qa = ADDR.load(Relaxed) as u8;
            let found = RX_IFACES.lock().unwrap().iter().copied().find(|&(a, _)| a == qa);
            if let Some((a, i)) = found {
                audio_retry = Instant::now() + Duration::from_secs(10);
                match audio::Stream::open(a, i) {
                    Ok(s) => {
                        AUDIO_ON.store(true, Relaxed);
                        audio = Some(s)
                    }
                    Err(e) => warn!("QMX ses girişi açılamadı: {e:#}"),
                }
            }
        }
        if GONE.swap(false, Relaxed) && cat.is_some() {
            info!("QMX çıkarıldı");
            cat = None;
            if let Some(a) = audio.take() {
                a.close();
            }
            AUDIO_ON.store(false, Relaxed);
            RX_IFACES.lock().unwrap().retain(|&(a, _)| a as u32 != ADDR.load(Relaxed));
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
                    c.send("FA;MD;SM;Q9;");
                    cat = Some(c);
                    STATE.lock().unwrap().connected = true;
                    GEN.fetch_add(1, Relaxed);
                }
                Err(e) => warn!("QMX CAT portu açılamadı: {e}"),
            }
            continue;
        }
        let c = cat.as_ref().unwrap();
        if let Some((d, t, ms)) = TXTEST.lock().unwrap().take() {
            let r = run_tx_test(c, d, t, ms);
            *TXRES.lock().unwrap() = Some(r);
            GEN.fetch_add(1, Relaxed);
        }
        let w: Vec<String> = WRITES.lock().unwrap().drain(..).collect();
        if !w.is_empty() {
            let s = w.concat();
            info!("QMX ayar: {s}");
            c.send(&s);
            last_poll = Instant::now(); // eski frekans yanıtı hemen gelmesin
        }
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
            } else if polls % 5 == 0 {
                "FA;MD;SM;Q9;"
            } else {
                "FA;MD;SM;"
            };
            if !c.send(q) {
                warn!("QMX'e yazılamadı");
            }
        }
        if let Some(f) = STATE.lock().unwrap().freq {
            crate::ft8::DIAL.store(f as u32, Relaxed);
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

/// QMX'in USB ses girişi (normal modda alınan ses, 48 kHz) → 12 kHz → FT8
mod audio {
    use super::*;

    pub struct Stream {
        h: usize,
        stop: std::sync::Arc<AtomicBool>,
    }

    unsafe extern "C" fn dev_cb(_h: x::uac_host_device_handle_t, event: x::uac_host_device_event_t, _a: *mut c_void) {
        if event == x::uac_host_device_event_t_UAC_HOST_DRIVER_EVENT_DISCONNECTED {
            AUDIO_GONE.store(true, Relaxed);
        }
    }

    impl Stream {
        pub fn open(addr: u8, iface: u8) -> anyhow::Result<Self> {
            unsafe {
                let mut dc: x::uac_host_device_config_t = core::mem::zeroed();
                dc.addr = addr;
                dc.iface_num = iface;
                dc.buffer_size = 48_000 * 2 * 4 / 10; // ~100 ms
                dc.buffer_threshold = 0;
                dc.callback = Some(dev_cb);
                let mut h: x::uac_host_device_handle_t = null_mut();
                esp!(x::uac_host_device_open(&dc, &mut h))?;
                let mut info: x::uac_host_dev_info_t = core::mem::zeroed();
                esp!(x::uac_host_get_device_info(h, &mut info))?;
                let mut chosen: Option<(u8, u8, u8)> = None;
                for alt in 1..=info.iface_alt_num {
                    let mut p: x::uac_host_dev_alt_param_t = core::mem::zeroed();
                    if x::uac_host_get_device_alt_param(h, alt, &mut p) != 0 {
                        continue;
                    }
                    let has48 = if p.sample_freq_type > 0 {
                        let n = (p.sample_freq_type as usize).min(p.__bindgen_anon_1.sample_freq.len());
                        p.__bindgen_anon_1.sample_freq[..n].contains(&48_000)
                    } else {
                        let r = p.__bindgen_anon_1.__bindgen_anon_1;
                        (r.sample_freq_lower..=r.sample_freq_upper).contains(&48_000)
                    };
                    info!("QMX ses alt {alt}: {} kanal, {} bit, 48 kHz {}", p.channels, p.bit_resolution, has48);
                    if has48 && chosen.is_none() {
                        chosen = Some((p.channels, p.bit_resolution, p.subframe_size));
                    }
                }
                let Some((ch, bits, sub)) = chosen else {
                    x::uac_host_device_close(h);
                    anyhow::bail!("no 48 kHz format");
                };
                let mut sc: x::uac_host_stream_config_t = core::mem::zeroed();
                sc.channels = ch;
                sc.bit_resolution = bits;
                sc.sample_freq = 48_000;
                if let Err(e) = esp!(x::uac_host_device_start(h, &sc)) {
                    x::uac_host_device_close(h);
                    return Err(e.into());
                }
                info!("QMX ses akışı: 48 kHz, {ch} kanal, {bits} bit");
                let stop = std::sync::Arc::new(AtomicBool::new(false));
                let st = stop.clone();
                let hu = h as usize;
                crate::task::spawn_psram(c"qmx_rx", 32 * 1024, 6, esp_idf_svc::hal::cpu::Core::Core1, move || {
                    reader(hu, ch as usize, sub as usize, st)
                })?;
                Ok(Self { h: hu, stop })
            }
        }

        pub fn close(self) {
            self.stop.store(true, Relaxed);
            std::thread::sleep(Duration::from_millis(150));
            unsafe {
                let h = self.h as x::uac_host_device_handle_t;
                x::uac_host_device_stop(h);
                x::uac_host_device_close(h);
            }
            info!("QMX ses akışı kapatıldı");
        }
    }

    fn sample(b: &[u8], sub: usize) -> f32 {
        match sub {
            2 => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
            3 => (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0,
            _ => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
        }
    }

    /// 48 → 12 kHz: 4 kat seyreltme, 33 dallı pencereli sinc alçak geçiren (kesim 4.5 kHz)
    struct Decim4 {
        taps: [f32; 33],
        hist: [f32; 33],
        pos: usize,
        n: u32,
    }

    impl Decim4 {
        fn new() -> Self {
            let mut taps = [0f32; 33];
            let fc = 4_500.0 / 48_000.0;
            let mut sum = 0.0;
            for (i, t) in taps.iter_mut().enumerate() {
                let m = i as f32 - 16.0;
                let sinc = if m == 0.0 { 2.0 * fc } else { (2.0 * core::f32::consts::PI * fc * m).sin() / (core::f32::consts::PI * m) };
                let w = 0.54 - 0.46 * (2.0 * core::f32::consts::PI * i as f32 / 32.0).cos();
                *t = sinc * w;
                sum += *t;
            }
            for t in taps.iter_mut() {
                *t /= sum;
            }
            Self { taps, hist: [0.0; 33], pos: 0, n: 0 }
        }

        #[inline(never)]
        fn push(&mut self, x: f32) -> Option<f32> {
            self.hist[self.pos] = x;
            self.pos = (self.pos + 1) % 33;
            self.n += 1;
            if self.n % 4 != 0 {
                return None;
            }
            let mut acc = 0.0;
            for k in 0..33 {
                acc += self.taps[k] * self.hist[(self.pos + k) % 33];
            }
            Some(acc)
        }
    }

    /// I/Q (48 kHz, ayar frekansı LO+12 kHz'de) → USB sesi 12 kHz:
    /// ayar+1.5 kHz 0'a indirilir, ±1.7 kHz süzülür, 4 kat seyreltilir,
    /// sonra 1.5 kHz'e geri çıkarılıp gerçek kısım alınır (ses 0..3 kHz).
    struct IqDemod {
        taps: [f32; 129],
        hi: [f32; 129],
        hq: [f32; 129],
        pos: usize,
        n: u32,
        lo: (f32, f32),
        lo_step: (f32, f32),
        up: (f32, f32),
        up_step: (f32, f32),
    }

    impl IqDemod {
        const IF_HZ: f32 = 12_000.0;
        const MID: f32 = 1_500.0;

        fn new() -> Self {
            let mut taps = [0f32; 129];
            let fc = 1_600.0 / 48_000.0;
            let mut sum = 0.0;
            for (i, t) in taps.iter_mut().enumerate() {
                let m = i as f32 - 64.0;
                let sinc = if m == 0.0 { 2.0 * fc } else { (2.0 * core::f32::consts::PI * fc * m).sin() / (core::f32::consts::PI * m) };
                let w = 0.42 - 0.5 * (2.0 * core::f32::consts::PI * i as f32 / 128.0).cos() + 0.08 * (4.0 * core::f32::consts::PI * i as f32 / 128.0).cos();
                *t = sinc * w;
                sum += *t;
            }
            for t in taps.iter_mut() {
                *t /= sum;
            }
            let ang = |f: f32, rate: f32| {
                let a = 2.0 * core::f32::consts::PI * f / rate;
                (a.cos(), a.sin())
            };
            Self {
                taps,
                hi: [0.0; 129],
                hq: [0.0; 129],
                pos: 0,
                n: 0,
                lo: (1.0, 0.0),
                lo_step: ang(-(Self::IF_HZ + Self::MID), 48_000.0),
                up: (1.0, 0.0),
                up_step: ang(Self::MID, 12_000.0),
            }
        }

        fn rot(p: (f32, f32), s: (f32, f32)) -> (f32, f32) {
            (p.0 * s.0 - p.1 * s.1, p.0 * s.1 + p.1 * s.0)
        }

        #[inline(never)]
        fn push(&mut self, i: f32, q: f32) -> Option<f32> {
            // Karıştır: (i + jq)·lo
            let (li, lq) = self.lo;
            self.hi[self.pos] = i * li - q * lq;
            self.hq[self.pos] = i * lq + q * li;
            self.pos = (self.pos + 1) % 129;
            self.lo = Self::rot(self.lo, self.lo_step);
            self.n += 1;
            if self.n % 4 != 0 {
                return None;
            }
            // Fazörün genliği yuvarlama hatasıyla kaymasın
            let m = (self.lo.0 * self.lo.0 + self.lo.1 * self.lo.1).sqrt();
            self.lo = (self.lo.0 / m, self.lo.1 / m);
            let (mut si, mut sq) = (0.0f32, 0.0f32);
            for k in 0..129 {
                let j = (self.pos + k) % 129;
                si += self.taps[k] * self.hi[j];
                sq += self.taps[k] * self.hq[j];
            }
            let (ui, uq) = self.up;
            self.up = Self::rot(self.up, self.up_step);
            let m = (self.up.0 * self.up.0 + self.up.1 * self.up.1).sqrt();
            self.up = (self.up.0 / m, self.up.1 / m);
            Some(si * ui - sq * uq)
        }
    }

    /// Dinleme için ses üreteci (çıkış 12 kHz)
    enum Mon {
        Ssb(crate::iq::Demod),
        Am(crate::iq::Decim, f32, f32),
    }

    impl Mon {
        fn new(mode: &str) -> Self {
            // Ayar frekansının LO'ya uzaklığı: 12 kHz, CW'de 12.7 kHz
            let t = 0.05; // gürültü tabanı RMS hedefi
            match mode {
                "LSB" | "DIGI-R" => Mon::Ssb(crate::iq::Demod::new(12_000.0 - 1_500.0, 1_450.0, 4, -1_500.0, t)),
                "CW" | "CW-R" => Mon::Ssb(crate::iq::Demod::new(12_700.0, 250.0, 4, 700.0, t)),
                "AM" => Mon::Am(crate::iq::Decim::new(12_000.0, 4), 0.0, 1e-3),
                _ => Mon::Ssb(crate::iq::Demod::new(12_000.0 + 1_500.0, 1_450.0, 4, 1_500.0, t)),
            }
        }

        #[inline]
        fn push(&mut self, i: f32, q: f32) -> Option<f32> {
            match self {
                Mon::Ssb(d) => d.push(i, q),
                Mon::Am(d, dc, lvl) => {
                    let (zi, zq) = d.push(i, q)?;
                    let a = (zi * zi + zq * zq).sqrt();
                    // Taşıyıcı (DC) atılır, seviye yavaşça 0.3'e getirilir
                    *dc += (a - *dc) * 0.002;
                    *lvl += (*dc - *lvl) * 0.0005;
                    Some((a - *dc) / lvl.max(1e-9) * 0.3)
                }
            }
        }
    }

    fn reader(h: usize, ch: usize, sub: usize, stop: std::sync::Arc<AtomicBool>) {
        let frame = ch * sub;
        let mut buf = vec![0u8; frame * 480]; // 10 ms
        let mut dec = Decim4::new();
        let mut iq = IqDemod::new();
        let mut fft: Option<crate::dsp::Analyzer> = None;
        // Panadapter yakınlaştırması: ayar frekansı 0 Hz'e indirilip seyreltilir
        let (mut zoom, mut if_hz) = (1u32, 0u32);
        let mut zdec: Option<crate::iq::Decim> = None;
        // CW çözücü: ayar frekansındaki sinyal → 700 Hz ton, 6 kHz
        let mut cw: Option<(crate::iq::Demod, crate::cwdec::Decoder)> = None;
        let mut cw_t = Instant::now();
        // Dinleme (hoparlör): moda göre 12 kHz ses
        let mut mon: Option<(String, Mon)> = None;
        let mut mon_out: Vec<f32> = Vec::with_capacity(256);
        let mut out: Vec<f32> = Vec::with_capacity(256);
        let (mut peak, mut t_log) = (0f32, Instant::now());
        while !stop.load(Relaxed) {
            let mut got: u32 = 0;
            crate::diag::beat(crate::diag::READER, 1);
            let r = unsafe {
                x::uac_host_device_read(h as x::uac_host_device_handle_t, buf.as_mut_ptr(), buf.len() as u32, &mut got, 50)
            };
            crate::diag::beat(crate::diag::READER, 2);
            if r != 0 && r != esp_idf_svc::sys::ESP_ERR_TIMEOUT {
                std::thread::sleep(Duration::from_millis(20));
            }
            let got = got as usize;
            let iq_mode = IQ_MODE.load(Relaxed) && ch >= 2;
            // Panadapter açıkken FFT'ye de ver (kapalıyken belleği bırak)
            let pan = iq_mode && crate::dsp::ACTIVE.load(Relaxed);
            // Yer yoksa FFT kurulmaz (sonra yeniden denenir): ayırma hatası kartı çökertir
            let room = unsafe {
                esp_idf_svc::sys::heap_caps_get_largest_free_block(esp_idf_svc::sys::MALLOC_CAP_SPIRAM)
            } >= 128 * 1024;
            if pan && fft.is_none() && room {
                fft = Some(crate::dsp::Analyzer::new());
                zoom = 0; // aşağıda yeniden kurulsun
            } else if !pan && fft.is_some() {
                fft = None;
                zdec = None;
            }
            let want_z = crate::dsp::ZOOM.load(Relaxed).clamp(1, 16);
            let want_if = crate::dsp::IF_HZ.load(Relaxed);
            if let Some(a) = fft.as_mut() {
                if want_z != zoom || want_if != if_hz {
                    let center = want_if as f32;
                    zdec = (want_z > 1).then(|| crate::iq::Decim::new(center, want_z as usize));
                    a.set_zoom(want_z, if want_z > 1 { center } else { 0.0 });
                }
            }
            let cw_on = pan && crate::cwdec::ON.load(Relaxed);
            if cw_on && (cw.is_none() || want_if != if_hz) {
                cw = Some((
                    crate::iq::Demod::new(want_if as f32, 900.0, 8, 700.0, 100.0),
                    crate::cwdec::Decoder::new(700.0, true, 6),
                ));
            } else if !cw_on && cw.is_some() {
                cw = None;
            }
            zoom = want_z;
            if_hz = want_if;
            if iq_mode && crate::monitor::wanted() {
                let m = STATE.lock().unwrap().mode.clone();
                if mon.as_ref().map(|(k, _)| k != &m).unwrap_or(true) {
                    mon = Some((m.clone(), Mon::new(&m)));
                }
            } else if mon.is_some() {
                mon = None;
            }
            for f in buf[..got - got % frame].chunks_exact(frame) {
                let v = sample(&f[..sub], sub);
                peak = peak.max(v.abs());
                let a = if iq_mode {
                    let q = sample(&f[sub..2 * sub], sub);
                    if let Some(a) = fft.as_mut() {
                        match zdec.as_mut() {
                            Some(z) => {
                                if let Some((zi, zq)) = z.push(v, q) {
                                    a.push(zi, zq);
                                }
                            }
                            None => a.push(v, q),
                        }
                    }
                    if let Some((_, m)) = mon.as_mut() {
                        if let Some(s) = m.push(v, q) {
                            mon_out.push(s);
                        }
                    }
                    if let Some((dm, dc)) = cw.as_mut() {
                        if let Some(s) = dm.push(v, q) {
                            dc.push(s);
                        }
                    }
                    iq.push(v, q)
                } else {
                    dec.push(v)
                };
                if let Some(a) = a {
                    out.push(a);
                }
            }
            if !mon_out.is_empty() {
                crate::diag::beat(crate::diag::READER, 3);
                crate::monitor::push(&mon_out);
                mon_out.clear();
            }
            // CW çözücü çıktısını ~10 kez/s paylaş
            if let Some((_, dc)) = cw.as_mut() {
                if cw_t.elapsed() >= Duration::from_millis(100) {
                    cw_t = Instant::now();
                    if !dc.out.is_empty() {
                        let mut t = crate::cwdec::TEXT.lock().unwrap();
                        t.push_str(&dc.out);
                        if t.len() > 400 {
                            let cut = t.len() - 300;
                            let cut = (cut..t.len()).find(|&i| t.is_char_boundary(i)).unwrap_or(t.len());
                            t.drain(..cut);
                        }
                        dc.out.clear();
                    }
                    *crate::cwdec::STAT.lock().unwrap() = crate::cwdec::Stat {
                        wpm: dc.wpm().round() as u32,
                        tone_hz: dc.freq.round() as u32,
                        snr_db: dc.snr_db.max(0.0).round() as u32,
                        key: dc.tone(),
                    };
                }
            }
            if out.len() >= 240 {
                // FT8 yalnız USB/DIGI'de anlamlı: diğer modlarda dilim toplanmaz
                // (her dilim ~360 KB PSRAM tutar)
                let m = STATE.lock().unwrap().mode.clone();
                if matches!(m.as_str(), "USB" | "DIGI") {
                    crate::ft8::feed(core::mem::replace(&mut out, Vec::with_capacity(256)), crate::ft8::now_unix());
                } else {
                    out.clear();
                }
            }
            if t_log.elapsed() >= Duration::from_secs(30) {
                info!("QMX ses: tepe {:.1} dBFS", 20.0 * peak.max(1e-9).log10());
                peak = 0.0;
                t_log = Instant::now();
            }
        }
    }
}
