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

/// Görev listesi: yığın boşluğu, yığının yeri (iç RAM / PSRAM), çekirdek ve
/// `ms` süresindeki işlemci payı (%). Web: GET /api/diag?ms=1000
pub fn tasks_json(ms: u32) -> serde_json::Value {
    use esp_idf_svc::sys::{uxTaskGetNumberOfTasks, uxTaskGetSystemState, TaskStatus_t};
    use serde_json::json;
    fn snap() -> (Vec<TaskStatus_t>, u32) {
        let n = unsafe { uxTaskGetNumberOfTasks() } as usize + 4;
        let mut v: Vec<TaskStatus_t> = Vec::with_capacity(n);
        let mut total = 0u32;
        let got = unsafe { uxTaskGetSystemState(v.as_mut_ptr(), n as u32, &mut total) } as usize;
        unsafe { v.set_len(got) };
        (v, total)
    }
    let (a, ta) = snap();
    std::thread::sleep(std::time::Duration::from_millis(ms.clamp(100, 5000) as u64));
    let (b, tb) = snap();
    let span = tb.wrapping_sub(ta).max(1) as f32;
    let mut list: Vec<serde_json::Value> = b
        .iter()
        .map(|t| {
            let name = unsafe { core::ffi::CStr::from_ptr(t.pcTaskName) }.to_string_lossy().into_owned();
            let prev = a.iter().find(|p| p.xHandle == t.xHandle).map(|p| p.ulRunTimeCounter).unwrap_or(t.ulRunTimeCounter);
            let cpu = t.ulRunTimeCounter.wrapping_sub(prev) as f32 * 100.0 / span;
            let base = t.pxStackBase as usize;
            json!({
                "name": name,
                "prio": t.uxCurrentPriority,
                "core": if t.xCoreID > 1 { -1 } else { t.xCoreID as i32 },
                "free_stack": t.usStackHighWaterMark,
                "stack_int": base >= 0x3FC0_0000,
                "cpu": (cpu * 10.0).round() / 10.0,
            })
        })
        .collect();
    list.sort_by(|x, y| y["cpu"].as_f64().partial_cmp(&x["cpu"].as_f64()).unwrap_or(core::cmp::Ordering::Equal));
    let caps = |c: u32| unsafe {
        use esp_idf_svc::sys::extra as e;
        (e::heap_caps_get_free_size(c), e::heap_caps_get_minimum_free_size(c), e::heap_caps_get_largest_free_block(c))
    };
    let (i_free, i_min, i_big) = caps(esp_idf_svc::sys::extra::MALLOC_CAP_INTERNAL);
    let (p_free, p_min, p_big) = caps(esp_idf_svc::sys::extra::MALLOC_CAP_SPIRAM);
    json!({
        "internal": {"free": i_free, "min": i_min, "largest": i_big},
        "psram": {"free": p_free, "min": p_min, "largest": p_big},
        "tasks": list,
    })
}
