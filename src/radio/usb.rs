//! USB host: hub üzerindeki USB ses kartına (UAC hoparlör arayüzü) ses gönderme.
//!
//! Sürücü geri çağrıları kendi görevlerinde çalışır; olayları bir kanalla
//! ana döngüye iletiriz, aygıt açma/kapama orada yapılır.

use core::ffi::c_void;
use core::ptr::null_mut;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

use esp_idf_svc::sys::{esp, extra as x};
use log::{info, warn};

pub enum Ev {
    /// Ses kartında hoparlör (TX) arayüzü bulundu
    SpeakerFound { addr: u8, iface: u8 },
    /// Ses arayüzü çıkarıldı (tutamaç)
    Gone(usize),
}

static EV_TX: OnceLock<Mutex<Sender<Ev>>> = OnceLock::new();

fn send(e: Ev) {
    if let Some(tx) = EV_TX.get() {
        let _ = tx.lock().unwrap().send(e);
    }
}

/// USB host kütüphanesini (hub desteği sdkconfig'te açık) ve UAC sürücüsünü kurar.
pub fn start() -> anyhow::Result<Receiver<Ev>> {
    let (tx, rx) = channel();
    let _ = EV_TX.set(Mutex::new(tx));

    unsafe {
        let mut cfg: x::usb_host_config_t = core::mem::zeroed();
        cfg.intr_flags = esp_idf_svc::sys::ESP_INTR_FLAG_LEVEL1 as _;
        esp!(x::usb_host_install(&cfg))?;
    }

    // USB host kütüphanesinin olay döngüsü (hub numaralandırması da burada döner)
    crate::task::spawn(c"usb_lib", 4096, 5, esp_idf_svc::hal::cpu::Core::Core0, || loop {
        let mut flags: u32 = 0;
        unsafe {
            x::usb_host_lib_handle_events(u32::MAX, &mut flags);
        }
    })?;

    // Tanı: takılan her aygıtın tanımlayıcılarını kayda yaz
    crate::task::spawn(c"usb_diag", 4096, 4, esp_idf_svc::hal::cpu::Core::Core0, diag_client)?;

    unsafe {
        let mut ucfg: x::uac_host_driver_config_t = core::mem::zeroed();
        ucfg.create_background_task = true;
        ucfg.task_priority = 5;
        ucfg.stack_size = 4096;
        ucfg.core_id = 0;
        ucfg.callback = Some(uac_driver_cb);
        esp!(x::uac_host_install(&ucfg))?;

        // QMX'in CAT seri portu
        let mut ccfg: x::cdc_acm_host_driver_config_t = core::mem::zeroed();
        ccfg.driver_task_stack_size = 4096;
        ccfg.driver_task_priority = 10;
        ccfg.xCoreID = 0;
        esp!(x::cdc_acm_host_install(&ccfg))?;
    }
    info!("USB host hazır (hub desteği açık), ses kartı bekleniyor");
    Ok(rx)
}

static NEW_ADDR: Mutex<Vec<u8>> = Mutex::new(Vec::new());

unsafe extern "C" fn diag_cb(msg: *const x::usb_host_client_event_msg_t, _arg: *mut c_void) {
    if (*msg).event == x::usb_host_client_event_t_USB_HOST_CLIENT_EVENT_NEW_DEV {
        NEW_ADDR.lock().unwrap().push((*msg).__bindgen_anon_1.new_dev.address);
    }
}

fn diag_client() {
    unsafe {
        let mut cc: x::usb_host_client_config_t = core::mem::zeroed();
        cc.is_synchronous = false;
        cc.max_num_event_msg = 5;
        cc.__bindgen_anon_1.async_.client_event_callback = Some(diag_cb);
        let mut ch: x::usb_host_client_handle_t = null_mut();
        if x::usb_host_client_register(&cc, &mut ch) != 0 {
            warn!("Tanı istemcisi kurulamadı");
            return;
        }
        loop {
            x::usb_host_client_handle_events(ch, 100);
            let addrs: Vec<u8> = core::mem::take(&mut *NEW_ADDR.lock().unwrap());
            for a in addrs {
                let mut dev: x::usb_device_handle_t = null_mut();
                if x::usb_host_device_open(ch, a, &mut dev) != 0 {
                    continue;
                }
                let mut dd: *const x::usb_device_desc_t = core::ptr::null();
                if x::usb_host_get_device_descriptor(dev, &mut dd) == 0 && !dd.is_null() {
                    let d = (*dd).__bindgen_anon_1;
                    let (vid, pid, cls) = (d.idVendor, d.idProduct, d.bDeviceClass);
                    info!("USB aygıt {a}: {vid:04x}:{pid:04x} sınıf {cls}");
                    if crate::qmx::is_qmx(vid, pid) {
                        crate::qmx::attached(a);
                    }
                }
                let mut cd: *const x::usb_config_desc_t = core::ptr::null();
                let mut speakers = Vec::new();
                if x::usb_host_get_active_config_descriptor(dev, &mut cd) == 0 && !cd.is_null() {
                    let total = (*cd).__bindgen_anon_1.wTotalLength as usize;
                    speakers = find_speaker_ifaces(core::slice::from_raw_parts(cd as *const u8, total));
                }
                x::usb_host_device_close(ch, dev);
                // usb_host_uac 1.5.0 bazı kartlarda (ör. Realtek 0bda:4e28) mikrofondan
                // sonraki hoparlör arayüzünü bildirmiyor; kendimiz buluyoruz.
                // Ana döngü aynı aygıtı iki kez açmaz.
                for iface in speakers {
                    info!("Tanımlayıcıda hoparlör arayüzü: adres {a}, arayüz {iface}");
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    send(Ev::SpeakerFound { addr: a, iface });
                }
            }
        }
    }
}

/// Yapılandırma tanımlayıcısında OUT uç noktası olan ses akışı (sınıf 1, alt sınıf 2)
/// arayüzlerinin numaraları
fn find_speaker_ifaces(cfg: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut i, mut cur) = (0usize, None::<(u8, u8, u8)>); // (numara, sınıf, alt sınıf)
    while i + 2 <= cfg.len() {
        let len = cfg[i] as usize;
        if len < 2 || i + len > cfg.len() {
            break;
        }
        match cfg[i + 1] {
            4 if len >= 9 => cur = Some((cfg[i + 2], cfg[i + 5], cfg[i + 6])),
            5 if len >= 7 => {
                if let Some((n, 1, 2)) = cur {
                    if cfg[i + 2] & 0x80 == 0 && !out.contains(&n) {
                        out.push(n);
                    }
                }
            }
            _ => {}
        }
        i += len;
    }
    out
}

unsafe extern "C" fn uac_driver_cb(
    addr: u8,
    iface: u8,
    event: x::uac_host_driver_event_t,
    _arg: *mut c_void,
) {
    if event == x::uac_host_driver_event_t_UAC_HOST_DRIVER_EVENT_TX_CONNECTED {
        send(Ev::SpeakerFound { addr, iface });
    } else {
        info!("UAC: adres {addr} arayüz {iface}: olay {event} (ses girişi)");
        if event == x::uac_host_driver_event_t_UAC_HOST_DRIVER_EVENT_RX_CONNECTED {
            crate::qmx::rx_found(addr, iface);
        }
    }
}

unsafe extern "C" fn uac_device_cb(
    h: x::uac_host_device_handle_t,
    event: x::uac_host_device_event_t,
    _arg: *mut c_void,
) {
    if event == x::uac_host_device_event_t_UAC_HOST_DRIVER_EVENT_DISCONNECTED {
        send(Ev::Gone(h as usize));
    } else if event == x::uac_host_device_event_t_UAC_HOST_DEVICE_EVENT_TRANSFER_ERROR {
        warn!("UAC aktarım hatası");
    }
}

/// Ses kartının desteklediği bir biçim (alternatif ayar)
#[derive(Clone, Debug)]
pub struct AltFormat {
    pub channels: u8,
    pub bits: u8,
    pub subframe: u8,
    /// Ayrık frekanslar; sürekli aralıkta (alt, üst) çifti `range`'de
    pub freqs: Vec<u32>,
    pub range: Option<(u32, u32)>,
}

impl AltFormat {
    fn supports(&self, rate: u32) -> bool {
        self.freqs.contains(&rate) || self.range.is_some_and(|(a, b)| (a..=b).contains(&rate))
    }
}

/// Açık hoparlör akışı
pub struct Speaker {
    h: usize,
    pub name: String,
    pub formats: Vec<AltFormat>,
    /// Şu anki akış: (örnekleme hızı, kanal sayısı); durdurulmuşsa None
    pub stream: Option<(u32, u8)>,
    /// Kartın kendi ses düzeyi: ayar yalnız akış açıkken kabul edildiği için
    /// her akış başlangıcında yeniden uygulanır
    pub card_volume: u8,
}

unsafe impl Send for Speaker {}

fn wstr(w: &[x::wchar_t]) -> String {
    w.iter()
        .take_while(|&&c| c != 0)
        .filter_map(|&c| char::from_u32(c as u32))
        .collect::<String>()
        .trim()
        .to_string()
}

impl Speaker {
    pub fn handle(&self) -> usize {
        self.h
    }

    /// Bu hızda 16 bit akış açılabilir mi
    pub fn supports(&self, rate: u32) -> bool {
        self.formats.iter().any(|f| f.bits == 16 && f.supports(rate))
    }

    /// Ses arayüzünü açar ve biçimlerini okur; akışı henüz başlatmaz.
    pub fn open(addr: u8, iface: u8) -> anyhow::Result<Self> {
        unsafe {
            let mut dc: x::uac_host_device_config_t = core::mem::zeroed();
            dc.addr = addr;
            dc.iface_num = iface;
            // ~200 ms (48 kHz stereo 16 bit); kod çözücü saniyede ~40 kez yazar
            dc.buffer_size = 48_000 * 4 / 5;
            dc.buffer_threshold = 0;
            dc.callback = Some(uac_device_cb);
            let mut h: x::uac_host_device_handle_t = null_mut();
            esp!(x::uac_host_device_open(&dc, &mut h))?;
            x::uac_host_printf_device_param(h);

            let mut di: x::uac_host_dev_info_t = core::mem::zeroed();
            esp!(x::uac_host_get_device_info(h, &mut di))?;
            let mut name = wstr(&di.iProduct);
            if name.is_empty() {
                name = format!("USB audio {:04x}:{:04x}", di.VID, di.PID);
            }

            let mut formats = Vec::new();
            for alt in 1..=di.iface_alt_num {
                let mut p: x::uac_host_dev_alt_param_t = core::mem::zeroed();
                if x::uac_host_get_device_alt_param(h, alt, &mut p) != 0 {
                    continue;
                }
                let (freqs, range) = if p.sample_freq_type > 0 {
                    let n = (p.sample_freq_type as usize).min(p.__bindgen_anon_1.sample_freq.len());
                    (p.__bindgen_anon_1.sample_freq[..n].to_vec(), None)
                } else {
                    let r = p.__bindgen_anon_1.__bindgen_anon_1;
                    (Vec::new(), Some((r.sample_freq_lower, r.sample_freq_upper)))
                };
                let f = AltFormat {
                    channels: p.channels,
                    bits: p.bit_resolution,
                    subframe: p.subframe_size,
                    freqs,
                    range,
                };
                info!("Ses kartı alt {alt}: {f:?}");
                formats.push(f);
            }
            // QMX'in ses arayüzü ses kartı değildir (radyo sesi oraya gitmesin)
            if crate::qmx::is_qmx(di.VID, di.PID) {
                x::uac_host_device_close(h);
                anyhow::bail!("QMX");
            }
            info!("Ses kartı açıldı: {name} ({:04x}:{:04x})", di.VID, di.PID);
            Ok(Self { h: h as usize, name, formats, stream: None, card_volume: 80 })
        }
    }

    /// Akışı verilen hızda 16 bit başlatır (çalışıyorsa önce durdurur).
    /// Stereo destekleniyorsa stereo, yoksa mono açılır; kanal sayısını döndürür.
    pub fn start(&mut self, rate: u32) -> anyhow::Result<u8> {
        if self.stream.map(|s| s.0) == Some(rate) {
            return Ok(self.stream.unwrap().1);
        }
        self.stop();
        let pick = |ch: u8| self.formats.iter().find(|f| f.channels == ch && f.bits == 16 && f.supports(rate));
        let f = pick(2)
            .or_else(|| pick(1))
            .ok_or_else(|| anyhow::anyhow!("ses kartı {rate} Hz 16 bit desteklemiyor"))?;
        let ch = f.channels;
        crate::qmx::speaker_claim();
        unsafe {
            let mut sc: x::uac_host_stream_config_t = core::mem::zeroed();
            sc.channels = ch;
            sc.bit_resolution = 16;
            sc.sample_freq = rate;
            if let Err(e) = esp!(x::uac_host_device_start(self.h as x::uac_host_device_handle_t, &sc)) {
                crate::qmx::speaker_release();
                return Err(e.into());
            }
        }
        info!("Ses kartı akışı: {rate} Hz, {ch} kanal, 16 bit");
        self.stream = Some((rate, ch));
        self.set_volume(self.card_volume);
        Ok(ch)
    }

    pub fn stop(&mut self) {
        if self.stream.take().is_some() {
            unsafe {
                x::uac_host_device_stop(self.h as x::uac_host_device_handle_t);
            }
            crate::qmx::speaker_release();
        }
    }

    /// PCM (16 bit, akışın kanal sayısında) yazar; tampon doluysa en çok `timeout_ms` bekler.
    pub fn write(&self, pcm: &[u8], timeout_ms: u32) -> bool {
        unsafe {
            x::uac_host_device_write(
                self.h as x::uac_host_device_handle_t,
                pcm.as_ptr() as *mut u8,
                pcm.len() as u32,
                timeout_ms,
            ) == 0
        }
    }

    /// Ses kartının kendi ses düzeyi (0-100); desteklemiyorsa false.
    /// Bazı kartlar açılışta sessizde gelir: sessizliği de kaldırır.
    pub fn set_volume(&self, v: u8) -> bool {
        let h = self.h as x::uac_host_device_handle_t;
        unsafe {
            let m = x::uac_host_device_set_mute(h, false);
            let r = x::uac_host_device_set_volume(h, v.min(100));
            let (mut muted, mut vol) = (true, 0u8);
            let gm = x::uac_host_device_get_mute(h, &mut muted);
            let gv = x::uac_host_device_get_volume(h, &mut vol);
            info!("Ses kartı: mute kaldır {m}, düzey {r}; okunan mute {muted} ({gm}), düzey {vol} ({gv})");
            r == 0
        }
    }

    pub fn close(mut self) {
        self.stop();
        unsafe {
            x::uac_host_device_close(self.h as x::uac_host_device_handle_t);
        }
    }
}
