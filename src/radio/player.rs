//! Oynatıcı denetimi: komutları işler, yayın oturumlarını başlatır/durdurur.

use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use log::{error, info};

use crate::radio::pipe::Pipe;
use crate::radio::state::{Command, NowPlaying, PlayState, Shared, BRIGHTNESS_MAX, NIGHT_OFF, SLEEP_STEPS, TONE_MAX_DB};
use crate::radio::storage::{Storage, K_ART, K_BASS, K_BRIGHTNESS, K_NIGHT_END, K_NIGHT_START, K_TREBLE, K_WSHOW};
use crate::radio::stream;

pub fn run(shared: Arc<Shared>, pipe: Arc<Pipe>, storage: Arc<Storage>, rx: Receiver<Command>) {
    let mut volume_dirty: Option<Instant> = None;

    loop {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(cmd) => {
                info!("Komut: {cmd:?}");
                match cmd {
                    Command::Play(i) => play(&shared, &pipe, &storage, i),
                    Command::Stop => {
                        stop(&shared, &pipe);
                        cancel_sleep(&shared);
                    }
                    Command::Toggle => {
                        let (state, idx) = {
                            let n = shared.now.lock().unwrap();
                            (n.state, n.index)
                        };
                        if matches!(state, PlayState::Stopped | PlayState::Error) {
                            let i = idx.or_else(|| storage.last_station()).unwrap_or(0);
                            play(&shared, &pipe, &storage, i);
                        } else {
                            stop(&shared, &pipe);
                            cancel_sleep(&shared);
                        }
                    }
                    Command::SetSleep(m) => shared.set_sleep(m.min(240)),
                    Command::SleepCycle => {
                        // Zamanlayıcı çalışıyorsa bir sonraki adıma, değilse 15 dk'ya geç
                        let cur = shared.sleep_minutes.load(Ordering::Relaxed);
                        let pos = SLEEP_STEPS.iter().position(|&s| s == cur).unwrap_or(0);
                        shared.set_sleep(SLEEP_STEPS[(pos + 1) % SLEEP_STEPS.len()]);
                    }
                    Command::SetLeveling(on) => {
                        shared.leveling.store(on, Ordering::Relaxed);
                        storage.set_leveling(on);
                    }
                    Command::SetBrightness(b) => {
                        let b = b.clamp(1, BRIGHTNESS_MAX);
                        shared.brightness.store(b, Ordering::Relaxed);
                        storage.set_u8_setting(K_BRIGHTNESS, b);
                    }
                    Command::SetView(v) => {
                        shared.view.store(v as u8, Ordering::Relaxed);
                        storage.set_view(v as u8);
                    }
                    Command::SetTone(b, t) => {
                        let (b, t) = (b.clamp(-TONE_MAX_DB, TONE_MAX_DB), t.clamp(-TONE_MAX_DB, TONE_MAX_DB));
                        shared.bass_db.store(b, Ordering::Relaxed);
                        shared.treble_db.store(t, Ordering::Relaxed);
                        storage.set_u8_setting(K_BASS, (b + 64) as u8);
                        storage.set_u8_setting(K_TREBLE, (t + 64) as u8);
                    }
                    Command::SetWeatherShow(on) => {
                        shared.weather_show.store(on, Ordering::Relaxed);
                        storage.set_u8_setting(K_WSHOW, on as u8);
                    }
                    Command::SetArt(on) => {
                        shared.art_enabled.store(on, Ordering::Relaxed);
                        if !on {
                            *shared.art.lock().unwrap() = None;
                        }
                        storage.set_u8_setting(K_ART, on as u8);
                    }
                    Command::SetNight(start, end) => {
                        let start = if start == NIGHT_OFF { NIGHT_OFF } else { start % 24 };
                        let end = end % 24;
                        shared.night_start.store(start, Ordering::Relaxed);
                        shared.night_end.store(end, Ordering::Relaxed);
                        storage.set_u8_setting(K_NIGHT_START, start);
                        storage.set_u8_setting(K_NIGHT_END, end);
                    }
                    Command::Next | Command::Prev => {
                        let n = shared.stations.lock().unwrap().len();
                        if n > 0 {
                            let cur = shared.now.lock().unwrap().index.unwrap_or(0) as i32;
                            let d = if matches!(cmd, Command::Next) { 1 } else { -1 };
                            play(&shared, &pipe, &storage, (cur + d).rem_euclid(n as i32) as usize);
                        }
                    }
                    Command::SetVolume(v) => {
                        set_volume(&shared, v as i32);
                        volume_dirty = Some(Instant::now());
                    }
                    Command::VolumeDelta(d) => {
                        set_volume(&shared, shared.volume() as i32 + d as i32);
                        volume_dirty = Some(Instant::now());
                    }
                    Command::ToggleView => {
                        let next = shared.view().next();
                        shared.view.store(next as u8, Ordering::Relaxed);
                        storage.set_view(next as u8);
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }

        // Uyku zamanlayıcısı doldu: ses son dakikada ses görevinde kısıldı, şimdi durdur
        if shared.sleep_remaining_s() == Some(0) {
            info!("Uyku zamanlayıcısı doldu, durduruluyor");
            stop(&shared, &pipe);
            cancel_sleep(&shared);
        }

        // Flash'ı yıpratmamak için ses seviyesini değişiklik durulunca kaydet
        if let Some(t) = volume_dirty {
            if t.elapsed() > Duration::from_secs(3) {
                storage.set_volume(shared.volume());
                volume_dirty = None;
            }
        }
    }
}

/// Zamanlayıcıyı sessizce kapat (ekranda bildirim göstermeden)
fn cancel_sleep(shared: &Shared) {
    *shared.sleep_deadline_us.lock().unwrap() = 0;
    shared.sleep_minutes.store(0, Ordering::Relaxed);
}

fn set_volume(shared: &Shared, v: i32) {
    shared.volume.store(v.clamp(0, 100) as u8, Ordering::Relaxed);
    *shared.last_volume_change.lock().unwrap() = Some(Instant::now());
}

fn play(shared: &Arc<Shared>, pipe: &Arc<Pipe>, storage: &Storage, index: usize) {
    let Some(st) = shared.stations.lock().unwrap().get(index).cloned() else {
        return;
    };
    let session = shared.session.fetch_add(1, Ordering::SeqCst) + 1;
    pipe.end();
    *shared.playing_since.lock().unwrap() = None;
    *shared.art.lock().unwrap() = None;
    *shared.now.lock().unwrap() = NowPlaying {
        index: Some(index),
        station: st.name.clone(),
        url: st.url.clone(),
        state: PlayState::Connecting,
        ..Default::default()
    };
    storage.set_last_station(index);

    let sh = shared.clone();
    let p = pipe.clone();
    // EFOS: yığın PSRAM'de. İç RAM'de 12 KB'lık yığın, eski yayın görevi henüz
    // kapanmadan yenisi açılınca yer bulamıyor ve kart çöküyordu.
    let res = crate::task::spawn_psram(c"stream", 12 * 1024, 5, esp_idf_svc::hal::cpu::Core::Core0, move || {
        stream::run(sh, p, session, st.url)
    });
    if let Err(e) = res {
        error!("Yayın görevi başlatılamadı: {e}");
        shared.set_state(session, PlayState::Error);
    }
}

fn stop(shared: &Shared, pipe: &Pipe) {
    shared.session.fetch_add(1, Ordering::SeqCst);
    pipe.end();
    *shared.playing_since.lock().unwrap() = None;
    *shared.art.lock().unwrap() = None;
    let mut now = shared.now.lock().unwrap();
    now.state = PlayState::Stopped;
    now.title.clear();
    now.error.clear();
    now.bitrate_kbps = 0;
    now.sample_rate = 0;
}
