//! Wi-Fi: kayıtlı ağa bağlanma, bağlanamazsa kurulum erişim noktası.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::Result;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::modem::Modem;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::wifi::{
    AccessPointConfiguration, AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi,
};
use log::{info, warn};

use crate::state::{NetMode, Shared};

pub const SETUP_SSID: &str = "SHACK-Setup";

/// Açılışta taranan ağ adları (kurulum sayfasında listelenir)
pub fn scanned() -> &'static Mutex<Vec<String>> {
    static S: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Vec::new()))
}

pub type Wifi = BlockingWifi<EspWifi<'static>>;

pub fn start(
    modem: Modem<'static>,
    sysloop: EspSystemEventLoop,
    nvs: EspDefaultNvsPartition,
    creds: Option<(String, String)>,
    shared: &Shared,
) -> Result<Wifi> {
    let mut wifi = BlockingWifi::wrap(EspWifi::new(modem, sysloop.clone(), Some(nvs))?, sysloop)?;

    // Önce tarama yap (hem kurulum sayfası için hem de bağlantı için)
    wifi.set_configuration(&Configuration::Client(ClientConfiguration::default()))?;
    wifi.start()?;
    match wifi.scan() {
        Ok(aps) => {
            let mut names: Vec<String> = aps
                .iter()
                .map(|a| a.ssid.to_string())
                .filter(|s| !s.is_empty())
                .collect();
            names.sort();
            names.dedup();
            info!("{} ağ bulundu", names.len());
            *scanned().lock().unwrap() = names;
        }
        Err(e) => warn!("Tarama başarısız: {e}"),
    }

    if let Some((ssid, pass)) = creds {
        shared.net.lock().unwrap().ssid = ssid.clone();
        let cfg = ClientConfiguration {
            ssid: ssid.as_str().try_into().unwrap_or_default(),
            password: pass.as_str().try_into().unwrap_or_default(),
            auth_method: if pass.is_empty() {
                AuthMethod::None
            } else {
                AuthMethod::WPA2Personal
            },
            ..Default::default()
        };
        wifi.set_configuration(&Configuration::Client(cfg))?;
        for attempt in 1..=3 {
            info!("'{ssid}' ağına bağlanılıyor ({attempt}/3)");
            if wifi.connect().is_ok() && wifi.wait_netif_up().is_ok() {
                let ip = wifi.wifi().sta_netif().get_ip_info()?.ip;
                info!("Bağlandı, IP: {ip}");
                let mut net = shared.net.lock().unwrap();
                net.mode = NetMode::Station;
                net.ip = ip.to_string();
                return Ok(wifi);
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        warn!("Kayıtlı ağa bağlanılamadı, kurulum moduna geçiliyor");
    }

    // Kurulum erişim noktası (açık ağ, yalnızca ilk kurulum için)
    wifi.stop()?;
    wifi.set_configuration(&Configuration::AccessPoint(AccessPointConfiguration {
        ssid: SETUP_SSID.try_into().unwrap(),
        auth_method: AuthMethod::None,
        channel: 6,
        max_connections: 4,
        ..Default::default()
    }))?;
    wifi.start()?;
    wifi.wait_netif_up()?;
    let ip = wifi.wifi().ap_netif().get_ip_info()?.ip;
    info!("Kurulum ağı '{SETUP_SSID}' açık, IP: {ip}");
    let mut net = shared.net.lock().unwrap();
    net.mode = NetMode::SetupAp;
    net.ssid = SETUP_SSID.into();
    net.ip = ip.to_string();
    Ok(wifi)
}

/// İstasyon modunda bağlantıyı izler, koparsa yeniden bağlanır, RSSI'yi günceller.
pub fn supervise(wifi: Arc<Mutex<Wifi>>, shared: Arc<Shared>) {
    loop {
        std::thread::sleep(Duration::from_secs(3));
        if shared.net.lock().unwrap().mode != NetMode::Station {
            continue;
        }
        let mut w = wifi.lock().unwrap();
        if w.is_connected().unwrap_or(false) {
            let mut ap: esp_idf_svc::sys::wifi_ap_record_t = unsafe { core::mem::zeroed() };
            if unsafe { esp_idf_svc::sys::esp_wifi_sta_get_ap_info(&mut ap) } == 0 {
                shared.rssi.store(ap.rssi as i32, Ordering::Relaxed);
            }
        } else {
            warn!("Wi-Fi koptu, yeniden bağlanılıyor");
            shared.rssi.store(-100, Ordering::Relaxed);
            if w.connect().is_ok() && w.wait_netif_up().is_ok() {
                if let Ok(info) = w.wifi().sta_netif().get_ip_info() {
                    shared.net.lock().unwrap().ip = info.ip.to_string();
                }
                info!("Wi-Fi yeniden bağlandı");
            }
        }
    }
}
