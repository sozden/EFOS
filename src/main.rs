//! EFOS (Efsane OS) — Waveshare ESP32-S3-Touch-LCD-4.3 için dokunmatik telsiz odası işletim sistemi.
//!
//! Kabuk (shell.rs) ana ekranı ve uygulamalar arası geçişi yönetir; uygulamalar
//! (apps/) açılırken oluşturulur, kapanınca belleklerini geri verir.
//! Ekran, dokunmatik ve yazı altyapısı QMXPan / Radio Touch'tan.
//!
//! Görevler:
//!   ana       → dokunma, uzaktan komutlar, ekran (~30 kare/s)    [çekirdek 0]
//!   wifi_sup  → bağlantı bekçisi, sinyal gücü
//!   web       → web sayfası ve JSON API (ESP-IDF httpd görevi)

mod apps;
mod board;
mod cw;
mod dsp;
mod cwdec;
mod iq;
mod morse;
mod monitor;
mod diag;
mod ft8;
mod qmx;
mod dx;
mod fonts;
mod logo;
mod gfx;
mod homecache;
mod icons;
mod lcd;
mod radio;
mod sd;
mod shell;
mod state;
mod storage;
mod task;
mod touch;
mod web;
mod wifi;

use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::hal::delay::FreeRtos;
use esp_idf_svc::hal::i2c::{I2cConfig, I2cDriver};
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::hal::units::Hertz;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::sntp::EspSntp;
use log::{info, warn};

use apps::{Ctx, Touch};
use state::{NetMode, Remote, Shared};

const HOSTNAME: &str = "efos";

fn main() -> anyhow::Result<()> {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();
    info!("EFOS {} başlıyor", env!("CARGO_PKG_VERSION"));
    unsafe { esp_idf_svc::sys::vTaskPrioritySet(core::ptr::null_mut(), 4) };

    let p = Peripherals::take()?;
    let mut i2c = I2cDriver::new(p.i2c0, p.pins.gpio8, p.pins.gpio9, &I2cConfig::new().baudrate(Hertz(400_000)))?;
    let mut exp = board::Expander::init(&mut i2c)?;
    board::reset_touch(&mut i2c, &mut exp, p.pins.gpio4.into())?;
    let mut tp = touch::Gt911::probe(&mut i2c);
    // SD kartın CS'i genişleticide: kalıcı olarak seçili tut (SPI hattında tek aygıt)
    exp.set(&mut i2c, board::EXIO_SD_CS, false)?;

    // OTA işaretlemesi ekran başlamadan önce (QMXPan dersi: önbellek donarken
    // RGB kesmesi PSRAM'i okursa kart çöker)
    match esp_idf_svc::ota::EspOta::new().and_then(|mut o| o.mark_running_slot_valid()) {
        Ok(()) => info!("Yazılım sağlam olarak işaretlendi"),
        Err(e) => warn!("OTA işaretleme: {e}"),
    }
    let mut fb = lcd::init()?;
    // Uygulama şeritleri ve radyo ekranı için ortak büyük tampon: bellek
    // parçalanmadan önce ayrılıp havuza konur
    drop(apps::Strip::new(apps::HEADER, (480 - apps::HEADER) as usize));
    gfx::fill(&mut fb, 0, 0, lcd::W as i32, lcd::H as i32, gfx::rgb(0x0b0e15));
    gfx::blit_alpha(&mut fb, 320, 110, logo::BIG);
    gfx::text_c(&mut fb, &fonts::F_B28, 400, 320, "EFOS", gfx::rgb(0xeef2f8));
    gfx::text_c(&mut fb, &fonts::F_R16, 400, 348, "Efsane OS", gfx::rgb(0xa9b8d0));

    let sysloop = EspSystemEventLoop::take()?;
    let nvs = EspDefaultNvsPartition::take()?;
    let storage = Arc::new(storage::Storage::new(nvs.clone())?);
    let tz = storage.tz_min();
    storage::apply_tz(tz);
    let shared = Shared::new(tz, storage.call(), storage.grid());

    // SD kart (yoksa sorun değil; Dosyalar uygulaması yeniden dener)
    match sd::mount(&shared) {
        Ok(()) => info!("SD kart bağlandı: {}", sd::ROOT),
        Err(e) => warn!("SD kart bağlanamadı: {e}"),
    }

    // Radyo hizmeti (Radio Touch): USB ses kartı, akış, çözücü; çalma Play ile başlar
    if let Err(e) = radio::start(nvs.clone()) {
        warn!("Radyo hizmeti başlatılamadı: {e:#}");
    }
    // QMX (USB CAT): radyo USB host sürücülerini kurduktan sonra
    qmx::start();
    ft8::start();

    // Ana ekran katmanı (Wi-Fi bağlanırken hazırlansın diye önce)
    let mut shell = shell::Shell::new();

    // --- Wi-Fi ---
    let creds = storage.wifi();
    let fixed_host = storage.get_u32(wifi::K_IP_HOST).filter(|h| (1..=254).contains(h)).unwrap_or(0) as u8;
    let wifi = wifi::start(p.modem, sysloop, nvs, creds, fixed_host, &shared)?;
    let station = shared.net.lock().unwrap().mode == NetMode::Station;

    let (rtx, rrx) = mpsc::channel::<Remote>();
    let _server = web::start(shared.clone(), storage.clone(), rtx)?;
    let _sntp = if station { Some(EspSntp::new_default()?) } else { None };
    let _mdns = if station { start_mdns() } else { None };
    {
        let (w, sh) = (Arc::new(Mutex::new(wifi)), shared.clone());
        task::spawn_psram(c"wifi_sup", 6 * 1024, 3, Core::Core0, move || wifi::supervise(w, sh))?;
    }

    let cx = Ctx { shared: shared.clone(), storage: storage.clone() };
    shell.go_home(&mut fb);

    // --- Ana döngü ---
    let mut finger: Option<(i32, i32)> = None;
    let mut last_draw = Instant::now() - Duration::from_secs(1);
    let mut last_mem = Instant::now();
    let mut last_sync = Instant::now();
    diag::start();
    loop {
        diag::beat(diag::MAIN, 1);
        // Uzaktan komutlar (web sayfası / testler)
        while let Ok(cmd) = rrx.try_recv() {
            match cmd {
                Remote::Tap(x, y) => {
                    shell.touch(Touch::Down(x, y), &mut fb, &cx);
                    FreeRtos::delay_ms(80);
                    shell.touch(Touch::Up(x, y), &mut fb, &cx);
                }
                Remote::Swipe(x0, y0, x1, y1) => {
                    shell.touch(Touch::Down(x0, y0), &mut fb, &cx);
                    for k in 1..=8 {
                        let (x, y) = (x0 + (x1 - x0) * k / 8, y0 + (y1 - y0) * k / 8);
                        FreeRtos::delay_ms(20);
                        shell.touch(Touch::Move(x, y), &mut fb, &cx);
                    }
                    shell.touch(Touch::Up(x1, y1), &mut fb, &cx);
                }
                Remote::Home => shell.go_home(&mut fb),
                Remote::Open(id) => {
                    if !shell.open_id(&mut fb, &id, &cx) {
                        warn!("Bilinmeyen uygulama: {id}");
                    }
                }
            }
        }

        // Dokunmatik: basma / sürükleme / bırakma olaylarına çevir
        diag::beat(diag::MAIN, 2);
        if let Some(t) = tp.as_mut() {
            if let Some(pt) = t.poll(&mut i2c) {
                match (pt, finger) {
                    (Some((x, y)), None) => {
                        let (x, y) = (x as i32, y as i32);
                        finger = Some((x, y));
                        shell.touch(Touch::Down(x, y), &mut fb, &cx);
                    }
                    (Some((x, y)), Some(prev)) => {
                        let (x, y) = (x as i32, y as i32);
                        if (x, y) != prev {
                            finger = Some((x, y));
                            shell.touch(Touch::Move(x, y), &mut fb, &cx);
                        }
                    }
                    (None, Some((x, y))) => {
                        finger = None;
                        shell.touch(Touch::Up(x, y), &mut fb, &cx);
                    }
                    (None, None) => {}
                }
            }
        }

        if last_draw.elapsed() >= Duration::from_millis(33) && !lcd::FREEZE.load(Ordering::SeqCst) {
            last_draw = Instant::now();
            diag::beat(diag::MAIN, 3);
            shell.frame(&mut fb, &cx);
            diag::beat(diag::MAIN, 4);
        }

        if last_sync.elapsed() >= Duration::from_secs(1) {
            last_sync = Instant::now();
            diag::beat(diag::MAIN, 5);
            radio::sync_net(&shared);
        }

        if last_mem.elapsed() >= Duration::from_secs(60) {
            last_mem = Instant::now();
            let int = unsafe { esp_idf_svc::sys::extra::heap_caps_get_free_size(esp_idf_svc::sys::extra::MALLOC_CAP_INTERNAL) };
            let (ps, big) = unsafe {
                use esp_idf_svc::sys::extra::{heap_caps_get_free_size, heap_caps_get_largest_free_block, MALLOC_CAP_SPIRAM};
                (heap_caps_get_free_size(MALLOC_CAP_SPIRAM), heap_caps_get_largest_free_block(MALLOC_CAP_SPIRAM))
            };
            info!(
                "Bellek: iç RAM {} KB boş, PSRAM {} KB boş (en büyük parça {} KB), uygulama: {:?}",
                int / 1024,
                ps / 1024,
                big / 1024,
                shell.current_id()
            );
        }
        FreeRtos::delay_ms(10);
    }
}

fn start_mdns() -> Option<esp_idf_svc::mdns::EspMdns> {
    let mut mdns = match esp_idf_svc::mdns::EspMdns::take() {
        Ok(m) => m,
        Err(e) => {
            warn!("mDNS başlatılamadı: {e}");
            return None;
        }
    };
    let _ = mdns.set_hostname(HOSTNAME);
    let _ = mdns.set_instance_name("EFOS");
    let _ = mdns.add_service(None, "_http", "_tcp", 80, &[]);
    info!("mDNS: http://{HOSTNAME}.local");
    Some(mdns)
}
