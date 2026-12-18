//! QMX dinleme: I/Q'dan seçili moda göre ses üretilir (qmx okuyucusu, 12 kHz)
//! ve ses kartından çalınır. Radyo ya da CW çalarken susar.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::Duration;

use log::{info, warn};

/// Kullanıcı açtı mı (Panadapter'daki AUDIO düğmesi)
pub static ON: AtomicBool = AtomicBool::new(false);
/// Ses kartına şu an yazıyor mu
static ACTIVE: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);

pub const RATE: u32 = 12_000;
static RING: Mutex<VecDeque<f32>> = Mutex::new(VecDeque::new());

/// Ses kartını kullanıyor mu (radyonun boşta kapatıcısı için)
pub fn ring_locked() -> i32 {
    crate::diag::locked_pub(&RING)
}

pub fn busy() -> bool {
    ACTIVE.load(Relaxed)
}

/// Okuyucu ses üretmeli mi
pub fn wanted() -> bool {
    ON.load(Relaxed) && STARTED.load(Relaxed)
}

pub fn push(s: &[f32]) {
    let mut r = RING.lock().unwrap();
    r.extend(s.iter().copied());
    // Saat kayması: kuyruk 0,4 s'yi geçerse 0,15 s'ye indir
    if r.len() > RATE as usize * 2 / 5 {
        let drop = r.len() - RATE as usize * 3 / 20;
        r.drain(..drop);
    }
}

pub fn start() {
    if STARTED.swap(true, Relaxed) {
        return;
    }
    if crate::task::spawn_psram(c"monitor", 8 * 1024, 10, esp_idf_svc::hal::cpu::Core::Core1, run).is_err() {
        warn!("Dinleme görevi açılamadı");
        STARTED.store(false, Relaxed);
    }
}

fn blocked() -> bool {
    !ON.load(Relaxed)
        || crate::cw::busy()
        || crate::radio::get().is_none_or(|r| r.playing())
        || !crate::qmx::audio_on()
}

fn run() {
    let mut out: Vec<u8> = Vec::with_capacity(8 * 1024);
    let mut chunk: Vec<f32> = Vec::with_capacity(512);
    let mut pos = 0f32; // ara değerleme konumu (giriş örneği cinsinden)
    let mut prev = 0f32;
    let mut primed = false;
    loop {
        crate::diag::beat(crate::diag::MON, 1);
        if blocked() {
            if ACTIVE.swap(false, Relaxed) {
                info!("QMX dinleme durdu");
            }
            RING.lock().unwrap().clear();
            primed = false;
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        let Some(radio) = crate::radio::get() else { continue };
        crate::diag::beat(crate::diag::MON, 2);
        // Akışı aç (radyo kapatmışsa yeniden)
        let fmt = {
            let mut g = radio.speaker.lock().unwrap();
            match g.as_mut() {
                None => None,
                Some(sp) => match sp.stream {
                    Some(s) => Some(s),
                    None => {
                        let r = if sp.supports(48_000) { 48_000 } else { 44_100 };
                        match sp.start(r) {
                            Ok(ch) => Some((r, ch)),
                            Err(e) => {
                                warn!("Dinleme: ses kartı açılamadı: {e:#}");
                                None
                            }
                        }
                    }
                },
            }
        };
        let Some((rate, ch)) = fmt else {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        };
        if !ACTIVE.swap(true, Relaxed) {
            info!("QMX dinleme: {rate} Hz, {ch} kanal");
        }
        // Kuyruktan ~20 ms al; boşaldıysa 100 ms dolana dek bekle
        {
            let mut r = RING.lock().unwrap();
            let need = if primed { 240 } else { 1200 };
            if r.len() < need {
                if r.is_empty() {
                    primed = false;
                }
                drop(r);
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            primed = true;
            chunk.clear();
            let n = r.len().min(480);
            chunk.extend(r.drain(..n));
        }
        let vol = radio.shared.volume().min(100) as f32 / 100.0;
        let g = vol * vol;
        // 12 kHz → kart hızı, doğrusal ara değerleme
        let step = RATE as f32 / rate as f32;
        out.clear();
        while (pos as usize) < chunk.len() {
            let k = pos as usize;
            let a = if k == 0 { prev } else { chunk[k - 1] };
            let b = chunk[k];
            let f = pos - k as f32;
            let v = (a + (b - a) * f) * g;
            // Yumuşak sınırlayıcı: güçlü sinyalde kırpma sesi olmasın
            let v = v / (1.0 + v.abs());
            let s = (v * 32000.0) as i16;
            for _ in 0..ch {
                out.extend_from_slice(&s.to_le_bytes());
            }
            pos += step;
        }
        pos -= chunk.len() as f32;
        prev = *chunk.last().unwrap_or(&0.0);
        crate::diag::beat(crate::diag::MON, 3);
        let g = radio.speaker.lock().unwrap();
        crate::diag::beat(crate::diag::MON, 4);
        if let Some(sp) = g.as_ref() {
            sp.write(&out, 100);
        }
        crate::diag::beat(crate::diag::MON, 5);
    }
}
