//! Donma tanısı: görevlerin kalp atışları ve aşamaları. Biri 5 sn'den uzun
//! susarsa, bellek ayırmadan (esp_rom_printf) durumu seri porta yazar.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

pub const MAIN: usize = 0;
pub const READER: usize = 1;
pub const MON: usize = 2;
pub const QMX: usize = 3;
const NAMES: [&core::ffi::CStr; 4] = [c"main", c"qmx_rx", c"monitor", c"qmx"];

static BEAT: [AtomicU32; 4] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];
static STAGE: [AtomicU32; 4] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];

fn now_ms() -> u32 {
    (unsafe { esp_idf_svc::sys::esp_timer_get_time() } / 1000) as u32
}

/// Görev çalışıyor; `stage`: şu an hangi adımda
#[inline]
pub fn beat(task: usize, stage: u32) {
    BEAT[task].store(now_ms(), Relaxed);
    STAGE[task].store(stage, Relaxed);
}

pub fn start() {
    let _ = crate::task::spawn(c"diag", 3 * 1024, 20, esp_idf_svc::hal::cpu::Core::Core1, run);
}

fn locked<T>(m: &std::sync::Mutex<T>) -> i32 {
    match m.try_lock() {
        Ok(_) => 0,
        Err(std::sync::TryLockError::WouldBlock) => 1,
        Err(_) => 2,
    }
}

fn run() {
    let mut reported = [false; 4];
    loop {
        std::thread::sleep(std::time::Duration::from_secs(2));
        let t = now_ms();
        for i in 0..4 {
            let b = BEAT[i].load(Relaxed);
            if b == 0 {
                continue;
            }
            let age = t.wrapping_sub(b);
            if age > 5000 && !reported[i] {
                reported[i] = true;
                let (st, sp, now) = crate::radio::get()
                    .map(|r| (locked(&r.speaker), 0, locked(&r.shared.now)))
                    .unwrap_or((-1, 0, -1));
                let _ = sp;
                unsafe {
                    esp_idf_svc::sys::esp_rom_printf(
                        c"DIAG: %s durdu (%d ms, asama %d) | kilitler: qmxSTATE %d SPECTRUM %d RING %d speaker %d radioNow %d\n".as_ptr(),
                        NAMES[i].as_ptr(),
                        age as i32,
                        STAGE[i].load(Relaxed) as i32,
                        crate::qmx::state_locked(),
                        locked(&crate::dsp::SPECTRUM),
                        crate::monitor::ring_locked(),
                        st,
                        now,
                    );
                }
            } else if age <= 5000 && reported[i] {
                reported[i] = false;
                unsafe {
                    esp_idf_svc::sys::esp_rom_printf(c"DIAG: %s yeniden calisiyor\n".as_ptr(), NAMES[i].as_ptr());
                }
            }
        }
    }
}

pub fn locked_pub<T>(m: &std::sync::Mutex<T>) -> i32 {
    locked(m)
}
