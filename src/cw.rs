//! Mors (CW) çalıcı: metni ses kartından tonla çalar.
//!
//! Radyonun ses kartını kullanır; çalarken radyoyu durdurmak uygulamanın işidir.
//! Kart o an hangi hızda açıksa o hızda üretir (radyonun hız bilgisi bozulmasın);
//! açık değilse 48 kHz (yoksa 44,1 kHz) açar.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

use log::{info, warn};

/// Koch sırası
pub const KOCH: &str = "KMRSUAPTLOWI.NJEF0Y,VG5/Q9ZH38B?427C1D6X";

pub fn code(c: char) -> Option<&'static str> {
    Some(match c.to_ascii_uppercase() {
        'A' => ".-", 'B' => "-...", 'C' => "-.-.", 'D' => "-..", 'E' => ".", 'F' => "..-.",
        'G' => "--.", 'H' => "....", 'I' => "..", 'J' => ".---", 'K' => "-.-", 'L' => ".-..",
        'M' => "--", 'N' => "-.", 'O' => "---", 'P' => ".--.", 'Q' => "--.-", 'R' => ".-.",
        'S' => "...", 'T' => "-", 'U' => "..-", 'V' => "...-", 'W' => ".--", 'X' => "-..-",
        'Y' => "-.--", 'Z' => "--..",
        '0' => "-----", '1' => ".----", '2' => "..---", '3' => "...--", '4' => "....-",
        '5' => ".....", '6' => "-....", '7' => "--...", '8' => "---..", '9' => "----.",
        '.' => ".-.-.-", ',' => "--..--", '?' => "..--..", '/' => "-..-.", '=' => "-...-",
        _ => return None,
    })
}

#[derive(Clone, Copy)]
pub struct Params {
    /// Harf hızı (WPM)
    pub wpm: u32,
    /// Etkin hız (Farnsworth; harf arası boşluklar uzar). wpm'den büyükse wpm.
    pub eff: u32,
    pub tone_hz: u32,
}

static BUSY: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
static GEN: AtomicU32 = AtomicU32::new(0);

/// Çalıyor mu
pub fn busy() -> bool {
    BUSY.load(Relaxed)
}

/// Her çalma bitince artar (arayüz yeniden çizsin)
pub fn generation() -> u32 {
    GEN.load(Relaxed)
}

/// Çalmakta olanı kes
pub fn stop() {
    STOP.store(true, Relaxed);
}

fn tx() -> &'static Mutex<Option<Sender<(String, Params)>>> {
    static T: OnceLock<Mutex<Option<Sender<(String, Params)>>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(None))
}

/// Metni çal (öncekini keser). false: ses kartı yok
pub fn play(text: &str, p: Params) -> bool {
    let Some(radio) = crate::radio::get() else { return false };
    if radio.speaker.lock().unwrap().is_none() {
        return false;
    }
    let mut g = tx().lock().unwrap();
    if g.is_none() {
        let (s, r) = mpsc::channel();
        let ok = crate::task::spawn_psram(c"cw", 8 * 1024, 12, esp_idf_svc::hal::cpu::Core::Core1, move || run(r));
        if ok.is_err() {
            warn!("CW görevi açılamadı");
            return false;
        }
        *g = Some(s);
    }
    STOP.store(true, Relaxed);
    BUSY.store(true, Relaxed);
    g.as_ref().unwrap().send((text.to_string(), p)).is_ok()
}

fn run(rx: Receiver<(String, Params)>) {
    while let Ok((mut text, mut p)) = rx.recv() {
        // Kuyrukta daha yenisi varsa yalnız onu çal
        while let Ok((t, q)) = rx.try_recv() {
            text = t;
            p = q;
        }
        STOP.store(false, Relaxed);
        BUSY.store(true, Relaxed);
        if let Err(e) = play_text(&text, p) {
            warn!("CW: {e}");
        }
        BUSY.store(false, Relaxed);
        GEN.fetch_add(1, Relaxed);
    }
}

fn play_text(text: &str, p: Params) -> anyhow::Result<()> {
    let radio = crate::radio::get().ok_or_else(|| anyhow::anyhow!("no radio service"))?;
    let speaker = radio.speaker.clone();
    // Akış hızı: açıksa olduğu gibi
    let (rate, ch) = {
        let mut g = speaker.lock().unwrap();
        let sp = g.as_mut().ok_or_else(|| anyhow::anyhow!("no sound card"))?;
        match sp.stream {
            Some(s) => s,
            None => {
                let r = if sp.supports(48_000) { 48_000 } else { 44_100 };
                let ch = sp.start(r)?;
                (r, ch)
            }
        }
    };
    let gain = {
        let v = radio.shared.volume().min(100) as f32 / 100.0;
        v * v * 0.5
    };
    let dit = 1.2 / p.wpm.max(5) as f32;
    // Farnsworth: harf ve kelime arası boşluklar etkin hıza göre uzar
    let eff = p.eff.clamp(4, p.wpm.max(5)) as f32;
    let wpm = p.wpm.max(5) as f32;
    let fdit = if eff < wpm { (60.0 * wpm - 37.2 * eff) / (eff * wpm) / 19.0 } else { dit };

    let mut out = Synth::new(rate, ch, p.tone_hz as f32, gain);
    info!("CW: \"{text}\" {} WPM (etkin {}) {} Hz, {rate} Hz", p.wpm, p.eff, p.tone_hz);
    let mut first = true;
    for word in text.split_whitespace() {
        if !first {
            out.silence(fdit * 7.0, &speaker)?;
        }
        first = false;
        for (i, c) in word.chars().enumerate() {
            let Some(code) = code(c) else { continue };
            if i > 0 {
                out.silence(fdit * 3.0, &speaker)?;
            }
            for (j, e) in code.chars().enumerate() {
                if j > 0 {
                    out.silence(dit, &speaker)?;
                }
                out.tone(if e == '-' { dit * 3.0 } else { dit }, &speaker)?;
            }
        }
    }
    // Kartın tamponu boşalsın diye kısa sessizlik
    out.silence(0.15, &speaker)?;
    Ok(())
}

struct Synth {
    rate: f32,
    ch: u8,
    hz: f32,
    gain: f32,
    phase: f32,
    buf: Vec<u8>,
}

impl Synth {
    fn new(rate: u32, ch: u8, hz: f32, gain: f32) -> Self {
        Self { rate: rate as f32, ch, hz, gain, phase: 0.0, buf: Vec::with_capacity(8192) }
    }

    fn push(&mut self, v: f32) {
        let s = (v * 32767.0) as i16;
        for _ in 0..self.ch {
            self.buf.extend_from_slice(&s.to_le_bytes());
        }
    }

    /// Yükselme/alçalma 5 ms (yükseltilmiş kosinüs): tık sesi olmasın
    fn tone(&mut self, dur: f32, sp: &crate::radio::audio::SharedSpeaker) -> anyhow::Result<()> {
        let n = (dur * self.rate) as usize;
        let ramp = ((0.005 * self.rate) as usize).min(n / 2).max(1);
        let w = 2.0 * core::f32::consts::PI * self.hz / self.rate;
        for k in 0..n {
            let env = if k < ramp {
                0.5 - 0.5 * (core::f32::consts::PI * k as f32 / ramp as f32).cos()
            } else if k >= n - ramp {
                0.5 - 0.5 * (core::f32::consts::PI * (n - k) as f32 / ramp as f32).cos()
            } else {
                1.0
            };
            let v = self.phase.sin() * env * self.gain;
            self.phase += w;
            if self.phase > 2.0 * core::f32::consts::PI {
                self.phase -= 2.0 * core::f32::consts::PI;
            }
            self.push(v);
            if self.buf.len() >= 4096 {
                self.flush(sp)?;
            }
        }
        Ok(())
    }

    fn silence(&mut self, dur: f32, sp: &crate::radio::audio::SharedSpeaker) -> anyhow::Result<()> {
        let n = (dur * self.rate) as usize;
        for _ in 0..n {
            self.push(0.0);
            if self.buf.len() >= 4096 {
                self.flush(sp)?;
            }
        }
        self.flush(sp)
    }

    fn flush(&mut self, sp: &crate::radio::audio::SharedSpeaker) -> anyhow::Result<()> {
        let mut off = 0;
        while off < self.buf.len() {
            if STOP.load(Relaxed) {
                self.buf.clear();
                return Err(anyhow::anyhow!("stopped"));
            }
            let n = (self.buf.len() - off).min(core::hint::black_box(4096));
            let ok = {
                let g = sp.lock().unwrap();
                match g.as_ref() {
                    Some(s) if s.stream.is_some() => s.write(&self.buf[off..off + n], 50),
                    _ => return Err(anyhow::anyhow!("sound card gone")),
                }
            };
            if ok {
                off += n;
            } else {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        self.buf.clear();
        Ok(())
    }
}
