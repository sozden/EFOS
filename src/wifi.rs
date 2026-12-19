//! Wi-Fi: kayıtlı ağa bağlanma, bağlanamazsa kurulum erişim noktası.

use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::Result;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::modem::Modem;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::wifi::{
    AccessPointConfiguration, AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi, WifiEvent,
};
use log::{info, warn};

use crate::state::{NetMode, Shared};

pub const SETUP_SSID: &str = "EFOS-Setup";

/// İsteğe bağlı sabit adres: NVS "ip_host" (1-254) ise DHCP ile bağlanılır, sonra
/// aynı /24 alt ağda bu son bayta geçilir (ağ geçidi, maske, DNS DHCP'den alınır).
/// 0 ya da yoksa yalnız DHCP. Web sayfasının Wi-Fi bölümünden ayarlanır.
pub const K_IP_HOST: &str = "ip_host";

/// DHCP'den gelen ağ bilgisiyle aynı alt ağda sabit adrese geç
fn pin_ip(wifi: &Wifi, host: u8) -> Option<std::net::Ipv4Addr> {
    use esp_idf_svc::handle::RawHandle;
    use esp_idf_svc::sys::*;
    let h = wifi.wifi().sta_netif().handle() as *mut esp_netif_t;
    unsafe {
        let mut info: esp_netif_ip_info_t = core::mem::zeroed();
        if esp_netif_get_ip_info(h, &mut info) != 0 {
            return None;
        }
        let o = info.ip.addr.to_le_bytes();
        let target = [o[0], o[1], o[2], host];
        if info.netmask.addr.to_le_bytes() != [255, 255, 255, 0] {
            warn!("Alt ağ /24 değil, sabit adres kullanılmıyor");
            return None;
        }
        if o == target {
            return Some(target.into());
        }
        // DNS'leri DHCP durmadan önce sakla
        let mut dns: [esp_netif_dns_info_t; 2] = core::mem::zeroed();
        esp_netif_get_dns_info(h, esp_netif_dns_type_t_ESP_NETIF_DNS_MAIN, &mut dns[0]);
        esp_netif_get_dns_info(h, esp_netif_dns_type_t_ESP_NETIF_DNS_BACKUP, &mut dns[1]);
        esp_netif_dhcpc_stop(h);
        info.ip.addr = u32::from_le_bytes(target);
        if esp_netif_set_ip_info(h, &info) != 0 {
            warn!("Sabit adres atanamadı, DHCP'ye dönülüyor");
            esp_netif_dhcpc_start(h);
            return None;
        }
        esp_netif_set_dns_info(h, esp_netif_dns_type_t_ESP_NETIF_DNS_MAIN, &mut dns[0]);
        if dns[1].ip.u_addr.ip4.addr != 0 {
            esp_netif_set_dns_info(h, esp_netif_dns_type_t_ESP_NETIF_DNS_BACKUP, &mut dns[1]);
        }
    }
    let ip: std::net::Ipv4Addr = [0, 0, 0, 0].into();
    let ip = wifi.wifi().sta_netif().get_ip_info().map(|i| i.ip).unwrap_or(ip);
    info!("Sabit adres: {ip} (DHCP kapalı)");
    Some(ip)
}

/// Açılışta taranan ağ adları (kurulum sayfasında listelenir)
pub fn scanned() -> &'static Mutex<Vec<String>> {
    static S: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Vec::new()))
}

/// Son bağlantı kopma/ret nedeni (wifi_err_reason_t), 0 = yok
static REASON: AtomicU16 = AtomicU16::new(0);

/// Kayıtlı ağa neden bağlanılamadığı (Ayarlar ekranı ve web sayfası gösterir).
/// Kodlar kesin teşhis değildir: yanlış şifre de zayıf sinyal de 15/204 verebilir.
fn reason_text(reason: u16) -> &'static str {
    match reason {
        2 | 15 | 202 | 204 => "Check the password",
        201 | 212 => "Network not found (2.4 GHz only)",
        210 | 211 => "Security type not supported",
        0 => "No address from router",
        _ => "Could not connect",
    }
}

pub type Wifi = BlockingWifi<EspWifi<'static>>;

pub fn start(
    modem: Modem<'static>,
    sysloop: EspSystemEventLoop,
    nvs: EspDefaultNvsPartition,
    creds: Option<(String, String)>,
    fixed_host: u8,
    shared: &Shared,
) -> Result<Wifi> {
    // Ret nedenini sakla; abonelik program boyunca yaşar
    match sysloop.subscribe::<WifiEvent, _>(|e| {
        if let WifiEvent::StaDisconnected(d) = e {
            REASON.store(d.reason(), Ordering::Relaxed);
            warn!("Wi-Fi bağlantısı yok, neden kodu {}", d.reason());
        }
    }) {
        Ok(s) => core::mem::forget(s),
        Err(e) => warn!("Wi-Fi olayları izlenemiyor: {e}"),
    }

    let mut wifi = BlockingWifi::wrap(EspWifi::new(modem, sysloop.clone(), Some(nvs))?, sysloop)?;

    // Önce tarama yap (hem kurulum sayfası için hem de bağlantı için)
    wifi.set_configuration(&Configuration::Client(ClientConfiguration::default()))?;
    wifi.start()?;
    // Kayıtlı ağın taramadaki hali (güvenlik türü, güç): hata iletisinde gösterilir
    let mut seen = "not seen".to_string();
    match wifi.scan() {
        Ok(aps) => {
            if let Some((ssid, _)) = &creds {
                let best = aps.iter().filter(|a| a.ssid.as_str() == ssid).max_by_key(|a| a.signal_strength);
                if let Some(a) = best {
                    let auth = a.auth_method.map_or("unknown security".into(), |m| format!("{m:?}").replace("Personal", ""));
                    seen = format!("{auth}, {} dBm", a.signal_strength);
                }
            }
            // Kanal doluluğu tanısı: her ağın kanalı ve gücü
            let mut by_ch = [0u8; 15];
            for a in aps.iter() {
                let ch = (a.channel as usize).min(14);
                by_ch[ch] += 1;
                info!("Ağ: {:<24} kanal {:>2} {:>4} dBm", a.ssid.as_str(), a.channel, a.signal_strength);
            }
            info!("Kanal başına ağ sayısı (1-13): {:?}", &by_ch[1..14]);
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
                // En düşük kabul edilen tür: eski modemler yalnız WPA sunabiliyor
                AuthMethod::WPA
            },
            ..Default::default()
        };
        wifi.set_configuration(&Configuration::Client(cfg))?;
        for attempt in 1..=3 {
            info!("'{ssid}' ağına bağlanılıyor ({attempt}/3)");
            REASON.store(0, Ordering::Relaxed);
            if wifi.connect().is_ok() && wifi.wait_netif_up().is_ok() {
                let ip = wifi.wifi().sta_netif().get_ip_info()?.ip;
                info!("Bağlandı, DHCP adresi: {ip}");
                let ip = if fixed_host != 0 { pin_ip(&wifi, fixed_host).unwrap_or(ip) } else { ip };
                // Güç tasarrufu kapalı: kart hep USB'den beslenir; açıkken yanıtlar
                // işaret aralığını bekliyor (ping 300-1000 ms, ekran görüntüsü kopuyor)
                let ps = unsafe { esp_idf_svc::sys::esp_wifi_set_ps(esp_idf_svc::sys::wifi_ps_type_t_WIFI_PS_NONE) };
                info!("Wi-Fi güç tasarrufu kapatıldı ({ps})");
                let mut net = shared.net.lock().unwrap();
                net.mode = NetMode::Station;
                net.fail = None;
                net.ip = ip.to_string();
                return Ok(wifi);
            }
            // Ayrılmadan önce nedeni al (kapatma da kopma olayı üretir)
            let r = REASON.load(Ordering::Relaxed);
            // Belirsiz bir sonraki neden, açıklayıcı olan öncekini silmesin
            if attempt == 1 || !matches!(reason_text(r), "Could not connect" | "No address from router") {
                shared.net.lock().unwrap().fail = Some((ssid.clone(), format!("{} ({r}, {seen})", reason_text(r))));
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
