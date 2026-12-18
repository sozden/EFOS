//! Çözücü görevi: halka tampondan sıkıştırılmış veriyi alır, çözer, ton ve
//! ses seviyesini uygular, VU/spektrumu hesaplar ve USB ses kartına yazar.
//! (RadyoRS'un I2S çıkışlı ses görevinden uyarlandı.)

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use log::{error, info, warn};

use crate::radio::decoder::{Decoder, Info, Step};
use crate::radio::leveler::Leveler;
use crate::radio::pipe::Pipe;
use crate::radio::spectrum::Analyzer;
use crate::radio::state::{PlayState, Shared};
use crate::radio::storage::Storage;
use crate::radio::tone::Tone;
use crate::radio::usb::Speaker;

pub type SharedSpeaker = Arc<Mutex<Option<Speaker>>>;

/// Uyku zamanlayıcısının sonunda sesin kısılma süresi (µs)
const SLEEP_FADE_US: f32 = 60_000_000.0;
/// Öğrenilen istasyon seviyesinin ara kayıt aralığı
const LEVEL_SAVE_EVERY: Duration = Duration::from_secs(5 * 60);

/// Çalmaya başlamadan önce tamponda olması istenen veri (128 kbps'de ~3 s)
const PREBUFFER: usize = 48 * 1024;
/// Tampon boşalınca yeniden başlamak için gereken veri
const REBUFFER: usize = 32 * 1024;

/// Ses seviyesi eğrisi (0..=100 → doğrusal kazanç), kulağa doğrusal gelen karesel eğri.
fn gain(volume: u8) -> f32 {
    let v = volume.min(100) as f32 / 100.0;
    v * v
}

/// Ses kartının desteklemediği hızlar (ör. 22.05/24/32 kHz) için doğrusal
/// ara değerlemeli yeniden örnekleyici (stereo, kayan noktalı)
struct Resampler {
    // Xtensa LLVM f64'te "Cannot select" hatası veriyor: f32 (konum her blokta sıfıra yakın tutulur)
    step: f32,
    pos: f32,
    prev: [f32; 2],
}

impl Resampler {
    fn new(from: u32, to: u32) -> Self {
        Self { step: from as f32 / to as f32, pos: 0.0, prev: [0.0; 2] }
    }

    /// `inp` serpiştirilmiş stereo; çıktı `out`a eklenir
    #[inline(never)]
    fn run(&mut self, inp: &[f32], out: &mut Vec<f32>) {
        let frames = inp.len() / 2;
        let at = |i: isize, c: usize, prev: &[f32; 2]| if i < 0 { prev[c] } else { inp[i as usize * 2 + c] };
        while self.pos < frames as f32 {
            let i = self.pos as isize;
            let f = self.pos - i as f32;
            for c in 0..2 {
                let a = at(i - 1, c, &self.prev);
                let b = at(i, c, &self.prev);
                out.push(a + (b - a) * f);
            }
            self.pos += self.step;
        }
        self.pos -= frames as f32;
        if frames > 0 {
            self.prev = [inp[(frames - 1) * 2], inp[(frames - 1) * 2 + 1]];
        }
    }
}

/// Kartın açılacağı hız: kaynak hızı destekleniyorsa o, yoksa 48 kHz (yeniden örneklenir)
fn card_rate(sp: &Speaker, src: u32) -> u32 {
    if sp.supports(src) {
        src
    } else {
        48_000
    }
}

pub fn run(shared: Arc<Shared>, pipe: Arc<Pipe>, storage: Arc<Storage>, speaker: SharedSpeaker) {
    let mut inbuf = vec![0u8; 16 * 1024];
    let mut pcm: Vec<u8> = Vec::with_capacity(16 * 1024);
    // Ton sonrası stereo örnekler (kayan noktalı)
    let mut work: Vec<f32> = Vec::with_capacity(8 * 1024);
    let mut resampled: Vec<f32> = Vec::with_capacity(8 * 1024);
    let mut out: Vec<u8> = Vec::with_capacity(32 * 1024);
    let mut analyzer = Analyzer::new();

    let mut idle = 0u32;
    loop {
        let Some(job) = pipe.wait_job(Duration::from_millis(500)) else {
            shared.clear_vu();
            // Radyo 3 s boşta ve CW çalmıyorsa ses kartı akışını kapat
            // (USB kanalı QMX'in sesine/FT8'e geri verilir)
            idle += 1;
            if idle >= 6 && !crate::cw::busy() && !crate::monitor::busy() {
                if let Some(sp) = speaker.lock().unwrap().as_mut() {
                    if sp.stream.is_some() {
                        info!("Ses kartı akışı boşta, durduruldu");
                        sp.stop();
                    }
                }
            }
            continue;
        };
        idle = 0;
        let session = job.session;
        let alive = || pipe.current().map(|j| j.session) == Some(session);
        // Yayın görevi vazgeçti (akış bitti, veri yok) ama iş duruyor: yeni iş ya da
        // veri gelene kadar bekle. Beklemeden dönmek bu görevi sonsuz döngüye sokup
        // çekirdeği kilitliyordu.
        if pipe.is_eof() && pipe.len() == 0 {
            while alive() && pipe.is_eof() && pipe.len() == 0 {
                std::thread::sleep(Duration::from_millis(200));
            }
            continue;
        }

        let mut dec = match Decoder::new(job.codec) {
            Ok(d) => d,
            Err(e) => {
                error!("Çözücü: {e:#}");
                {
                    let mut now = shared.now.lock().unwrap();
                    if shared.session.load(Ordering::SeqCst) == session {
                        now.state = PlayState::Error;
                        now.error = format!("{e}");
                    }
                }
                while alive() {
                    std::thread::sleep(Duration::from_millis(100));
                }
                continue;
            }
        };

        shared.set_state(session, PlayState::Buffering);
        if pipe.wait_fill(session, PREBUFFER, Duration::from_secs(20)).is_none() {
            continue;
        }
        shared.set_state(session, PlayState::Playing);

        let mut have = 0usize;
        let mut info: Option<Info> = None;
        let mut errors = 0u32;
        // Kaynak hızı → kart hızı (eşitse None)
        let mut resampler: Option<Resampler> = None;
        let mut out_rate = 0u32;

        // Ses dengeleme: istasyonun öğrenilmiş seviyesiyle başla
        let station_key = {
            let now = shared.now.lock().unwrap();
            (!now.url.is_empty()).then(|| crate::radio::station_key(&now.url))
        };
        let mut saved_db = station_key.and_then(|k| storage.station_loudness(k));
        let enabled = shared.leveling.load(Ordering::Relaxed);
        let mut leveler = Leveler::new(saved_db.map(|d| d as f32), enabled);
        if let Some(db) = saved_db {
            info!("İstasyon seviyesi bellekten: {db} dBFS, kazanç {:+.1} dB", leveler.gain_db());
        }
        let mut last_total = 0.0f32;
        let mut tone = Tone::new();
        let mut last_save = std::time::Instant::now();

        'play: loop {
            if !alive() {
                break;
            }
            // Girdi tamponunu doldur
            if have < inbuf.len() {
                match pipe.read(session, &mut inbuf[have..], Duration::from_millis(50)) {
                    None => break 'play,
                    Some(0) if have == 0 => {
                        if pipe.is_eof() {
                            break 'play;
                        }
                        warn!("Tampon boşaldı, bekleniyor");
                        shared.set_state(session, PlayState::Buffering);
                        shared.clear_vu();
                        if pipe.wait_fill(session, REBUFFER, Duration::from_secs(20)).is_none() {
                            break 'play;
                        }
                        shared.set_state(session, PlayState::Playing);
                        continue;
                    }
                    Some(n) => have += n,
                }
            }

            let consumed = match dec.decode(&inbuf[..have], false) {
                Ok(Step::NeedMore) => {
                    if have == inbuf.len() {
                        // Tampon dolu ama çözücü kare bulamıyor: veriyi at
                        have = 0;
                    }
                    continue;
                }
                Ok(Step::Ok { consumed, pcm: p }) => {
                    pcm.clear();
                    pcm.extend_from_slice(p);
                    if p.is_empty() {
                        errors += 1;
                    } else {
                        errors = 0;
                    }
                    consumed
                }
                Err(e) => {
                    error!("Çözme hatası: {e:#}");
                    break 'play;
                }
            };
            inbuf.copy_within(consumed..have, 0);
            have -= consumed;

            if errors > 2000 {
                let mut now = shared.now.lock().unwrap();
                now.state = PlayState::Error;
                now.error = "stream cannot be decoded".into();
                break 'play;
            }
            if pcm.is_empty() {
                continue;
            }

            // Biçim bilgisi (ilk karede ya da biçim değişince)
            let new_info = dec.info();
            let fmt = |x: &Option<Info>| x.map(|i| (i.sample_rate, i.channels, i.bits));
            if new_info.is_some() && fmt(&new_info) != fmt(&info) {
                info = new_info;
                let i = info.unwrap();
                info!("Biçim: {} Hz, {} kanal, {} bit, bit hızı {}", i.sample_rate, i.channels, i.bits, i.bitrate);
                let mut now = shared.now.lock().unwrap();
                if shared.session.load(Ordering::SeqCst) == session {
                    now.sample_rate = i.sample_rate;
                    now.channels = i.channels;
                    if now.bitrate_kbps == 0 && i.bitrate > 0 {
                        now.bitrate_kbps = if i.bitrate >= 1000 { i.bitrate / 1000 } else { i.bitrate };
                    }
                }
                out_rate = 0; // kart akışını yeniden ayarla
            }
            let Some(i) = info else { continue };
            if i.bits != 16 {
                continue;
            }

            // Ses kartı akışını kaynağa göre (yeniden) başlat
            if out_rate == 0 {
                let mut g = speaker.lock().unwrap();
                if let Some(sp) = g.as_mut() {
                    let r = card_rate(sp, i.sample_rate);
                    match sp.start(r) {
                        Ok(_) => {
                            out_rate = r;
                            resampler = (r != i.sample_rate).then(|| Resampler::new(i.sample_rate, r));
                            if resampler.is_some() {
                                info!("Yeniden örnekleme: {} → {r} Hz", i.sample_rate);
                            }
                        }
                        Err(e) => error!("Ses kartı akışı: {e:#}"),
                    }
                }
            }

            // --- 1. Ton kontrolü ve seviye ölçümü (stereo kayan noktalı) ---
            tone.configure(
                shared.bass_db.load(Ordering::Relaxed),
                shared.treble_db.load(Ordering::Relaxed),
                i.sample_rate,
            );
            let tone_on = tone.active();
            let mut sumsq = [0f32; 2];
            let mut count = [0u32; 2];
            let mut peak = 0f32;
            work.clear();
            for (k, b) in pcm.chunks_exact(2).enumerate() {
                let s = i16::from_le_bytes([b[0], b[1]]) as f32;
                let ch = if i.channels == 1 { 0 } else { k & 1 };
                let f = if tone_on { tone.process(s, ch) } else { s };
                work.push(f);
                if i.channels == 1 {
                    work.push(f);
                }
                sumsq[ch] += f * f;
                count[ch] += 1;
                peak = peak.max(f.abs());
            }
            if i.channels == 1 {
                sumsq[1] = sumsq[0];
                count[1] = count[0];
            }
            let frames = count[0].max(1);
            let fs2 = 32768.0f32 * 32768.0;
            let mean_sq = (sumsq[0] + sumsq[1]) / (count[0] + count[1]).max(1) as f32 / fs2;
            let dur = frames as f32 / i.sample_rate.max(1) as f32;

            // --- 2. Dengeleme, ses seviyesi ve uyku karartması → tek çarpan ---
            let enabled = shared.leveling.load(Ordering::Relaxed);
            let level = leveler.update(mean_sq, peak / 32768.0, dur, enabled);
            shared
                .level_gain_db10
                .store((leveler.gain_db() * 10.0) as i32, Ordering::Relaxed);
            let total = level * gain(shared.volume()) * sleep_fade(&shared);

            // --- 3. Gerekirse yeniden örnekle, çarpanı blok boyunca yumuşakça uygula ---
            let samples: &[f32] = match resampler.as_mut() {
                Some(r) => {
                    resampled.clear();
                    r.run(&work, &mut resampled);
                    &resampled
                }
                None => &work,
            };
            out.clear();
            let n = samples.len();
            let step = (total - last_total) / n.max(1) as f32;
            let mut g = last_total;
            for &s in samples {
                g += step;
                let v = (s * g).clamp(-32768.0, 32767.0) as i16;
                out.extend_from_slice(&v.to_le_bytes());
            }
            last_total = total;

            // VU: ses düğmesinden bağımsız, dengelenmiş yayın seviyesi (0..1000)
            for ch in 0..2 {
                let rms = if count[ch] > 0 {
                    (sumsq[ch] / count[ch] as f32).sqrt() / 32768.0 * level
                } else {
                    0.0
                };
                let vu = if ch == 0 { &shared.vu_l } else { &shared.vu_r };
                vu.store((rms * 1000.0).min(1000.0) as u16, Ordering::Relaxed);
            }

            if last_save.elapsed() > LEVEL_SAVE_EVERY {
                save_loudness(&storage, station_key, &leveler, &mut saved_db);
                last_save = std::time::Instant::now();
            }
            if let Some(bands) = analyzer.feed(&pcm, i.channels, i.sample_rate) {
                *shared.spectrum.lock().unwrap() = bands;
                let mut wf = shared.waterfall.lock().unwrap();
                if wf.len() >= 16 {
                    wf.pop_front();
                }
                wf.push_back(analyzer.last_fine);
            }

            // --- 4. Ses kartına yaz (halka tampon doluysa bekler: hızı kart belirler) ---
            write_out(&speaker, &out, dur, &alive);
            shared
                .buffer_pct
                .store((pipe.len() * 100 / crate::radio::pipe::CAPACITY) as u8, Ordering::Relaxed);
        }

        save_loudness(&storage, station_key, &leveler, &mut saved_db);
        // Dosya sonuna gelindi: oynatıcı kuyrukta sıradakine geçer
        if pipe.is_eof() && shared.session.load(Ordering::SeqCst) == session && crate::radio::player::file_idx().is_some() {
            shared.set_state(session, PlayState::Stopped);
            crate::radio::player::ENDED.store(session, Ordering::Relaxed);
        }
        shared.clear_vu();
        shared.level_gain_db10.store(0, Ordering::Relaxed);
        drop(dec);
    }
}

/// PCM'i ses kartına yazar. Kart yoksa ya da akış açık değilse, çalma hızını
/// korumak için blok süresi kadar bekler (yayın tamponu taşmasın).
/// (Ayrı işlev ve black_box: Xtensa LLVM "Cannot select Constant<-4096>" hatası)
#[inline(never)]
fn write_out(speaker: &SharedSpeaker, out: &[u8], dur: f32, alive: &dyn Fn() -> bool) {
    let mut left = out;
    // Parça parça yaz: kilit uzun süre tutulmasın
    while !left.is_empty() {
        let n = left.len().min(core::hint::black_box(4096));
        let ok = {
            let g = speaker.lock().unwrap();
            match g.as_ref() {
                Some(sp) if sp.stream.is_some() => Some(sp.write(&left[..n], 100)),
                _ => None,
            }
        };
        match ok {
            Some(true) => left = &left[n..],
            Some(false) => {
                if !alive() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            None => {
                std::thread::sleep(Duration::from_secs_f32(dur.min(0.2)));
                return;
            }
        }
    }
}

/// Uyku zamanlayıcısının son dakikasında ses yavaşça kısılır (1 → 0).
fn sleep_fade(shared: &Shared) -> f32 {
    let d = *shared.sleep_deadline_us.lock().unwrap();
    if d == 0 {
        return 1.0;
    }
    let rem = d.saturating_sub(crate::radio::state::now_us()) as f32;
    let f = (rem / SLEEP_FADE_US).min(1.0);
    f * f
}

/// Öğrenilen seviye kayıtlı olandan en az 1 dB farklıysa NVS'ye yaz
fn save_loudness(storage: &Storage, key: Option<u32>, lev: &Leveler, saved: &mut Option<i8>) {
    let (Some(key), true, Some(db)) = (key, lev.learned_enough(), lev.loudness_db()) else {
        return;
    };
    let db = (db + 0.5).floor().clamp(-60.0, 0.0) as i8;
    if saved.map(|s| (s - db).abs() >= 1).unwrap_or(true) {
        storage.set_station_loudness(key, db);
        info!("İstasyon seviyesi kaydedildi: {db} dBFS");
        *saved = Some(db);
    }
}
