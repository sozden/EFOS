//! DX Cluster hizmeti: telnet ile cluster'a bağlanır, ilanları (spot) toplar.
//!
//! İlk açılışta başlar ve arka planda bağlı kalır; kopunca yeniden bağlanır.
//! Ülke adı AD1C'nin cty.dat dosyasından (flash'a gömülü) en uzun önek
//! eşleşmesiyle bulunur.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use log::{info, warn};

/// Cluster sunucuları: önce İtalya (IZ7AUH, DXSpider), ulaşılamazsa İngiltere
const NODES: [(&str, u16); 2] = [("dx.iz7auh.net", 8000), ("dxspider.co.uk", 7300)];
const MAX_SPOTS: usize = 150;

static CTY: &str = include_str!("../assets/cty.dat");

#[derive(Clone)]
pub struct Spot {
    /// "HHMM" UTC
    pub time: String,
    pub khz: f64,
    pub dx: String,
    pub spotter: String,
    pub comment: String,
    pub country: &'static str,
}

#[derive(Default)]
pub struct Store {
    pub spots: VecDeque<Spot>,
    /// Bağlı (ya da bağlanılmaya çalışılan) sunucu
    pub host: &'static str,
    pub status: String,
    pub gen: u32,
}

pub fn store() -> &'static Mutex<Store> {
    static S: OnceLock<Mutex<Store>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Store { status: "connecting…".into(), ..Default::default() }))
}

fn set_status(s: &str) {
    let mut st = store().lock().unwrap();
    st.status = s.to_string();
    st.gen += 1;
}

/// Hizmeti bir kez başlatır
pub fn start(call: String) {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let call = Arc::new(call);
    let r = crate::task::spawn_psram(c"dxc", 12 * 1024, 3, esp_idf_svc::hal::cpu::Core::Core0, move || {
        let mut wait = 5;
        let mut node = 0;
        loop {
            let (host, port) = NODES[node];
            store().lock().unwrap().host = host;
            match session(&call, host, port) {
                Ok(()) => {
                    warn!("DX cluster bağlantısı kapandı");
                    wait = 5;
                }
                Err(e) => {
                    warn!("DX cluster {host}: {e}");
                    set_status(&format!("offline: {e}"));
                    wait = (wait * 2).min(120);
                    // Sıradaki sunucuyu dene
                    node = (node + 1) % NODES.len();
                }
            }
            std::thread::sleep(Duration::from_secs(wait));
        }
    });
    if r.is_err() {
        set_status("no memory for connection");
    }
}

fn session(call: &str, host: &str, port: u16) -> std::io::Result<()> {
    set_status("connecting…");
    let addr = (host, port)
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| std::io::Error::other("no address"))?;
    let mut sock = TcpStream::connect_timeout(&addr, Duration::from_secs(10))?;
    sock.set_read_timeout(Some(Duration::from_secs(15)))?;

    // Giriş isteğini bekle ("login:" ya da "call:")
    let mut banner = Vec::new();
    let mut buf = [0u8; 512];
    loop {
        let n = sock.read(&mut buf)?;
        if n == 0 {
            return Err(std::io::Error::other("closed during login"));
        }
        banner.extend_from_slice(&buf[..n]);
        let t = String::from_utf8_lossy(&banner).to_ascii_lowercase();
        if t.contains("login:") || t.contains("call:") {
            break;
        }
        if banner.len() > 16 * 1024 {
            return Err(std::io::Error::other("no login prompt"));
        }
    }
    // Son 40 ilanı iste (DXSpider'da skimmer/RBN ilanları zaten kapalı gelir)
    sock.write_all(format!("{call}\r\n").as_bytes())?;
    std::thread::sleep(Duration::from_secs(2));
    sock.write_all(b"sh/dx 40\r\n")?;
    info!("DX cluster: {host} bağlandı ({call})");
    set_status("connected");

    sock.set_read_timeout(Some(Duration::from_secs(300)))?;
    let mut r = BufReader::new(sock);
    let mut line = Vec::new();
    loop {
        line.clear();
        match r.read_until(b'\n', &mut line) {
            Ok(0) => return Ok(()),
            Ok(_) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                // Sessizlik: bağlantı canlı mı diye boş satır gönder
                r.get_mut().write_all(b"\r\n")?;
                continue;
            }
            Err(e) => return Err(e),
        }
        let text = String::from_utf8_lossy(&line);
        if let Some(sp) = parse(text.trim_end()) {
            let mut st = store().lock().unwrap();
            // sh/dx eskiden yeniye değil, yeniden eskiye gelir; zamana göre sırala
            let pos = st.spots.iter().position(|s| s.time <= sp.time).unwrap_or(st.spots.len());
            if !st.spots.iter().any(|s| s.dx == sp.dx && (s.khz - sp.khz).abs() < 0.6 && s.time == sp.time) {
                st.spots.insert(pos, sp);
                st.spots.truncate(MAX_SPOTS);
                st.gen += 1;
            }
        }
    }
}

/// İki biçim:
/// canlı:  `DX de SP5XYZ:     14025.0  K1ABC        CW 599          0912Z`
/// sh/dx:  `14025.0  K1ABC      18-Dec-2026 0912Z  CW 599            <SP5XYZ>`
fn parse(l: &str) -> Option<Spot> {
    if let Some(rest) = l.strip_prefix("DX de ") {
        let (spotter, rest) = rest.split_once(':')?;
        let mut it = rest.split_whitespace();
        let khz: f64 = it.next()?.parse().ok()?;
        let dx = it.next()?.to_string();
        let words: Vec<&str> = it.collect();
        // Saat ("0912Z") sondan aranır; ardından grid kare gelebilir (DXSpider)
        let is_time = |w: &&str| w.len() == 5 && w.ends_with('Z') && w[..4].bytes().all(|b| b.is_ascii_digit());
        let (time, comment) = match words.iter().rposition(|w| is_time(w)) {
            Some(i) => (words[i][..4].to_string(), words[..i].join(" ")),
            None => (String::new(), words.join(" ")),
        };
        return Some(spot(time, khz, dx, spotter.trim().to_string(), comment));
    }
    let mut it = l.split_whitespace();
    let khz: f64 = it.next()?.parse().ok()?;
    if khz < 1000.0 {
        return None;
    }
    let dx = it.next()?.to_string();
    let date = it.next()?;
    if date.len() < 9 || !date.contains('-') {
        return None;
    }
    let t = it.next()?;
    if t.len() != 5 || !t.ends_with('Z') {
        return None;
    }
    let words: Vec<&str> = it.collect();
    let (spotter, comment) = match words.last() {
        Some(s) if s.starts_with('<') && s.ends_with('>') => {
            (s.trim_matches(|c| c == '<' || c == '>').to_string(), words[..words.len() - 1].join(" "))
        }
        _ => (String::new(), words.join(" ")),
    };
    Some(spot(t[..4].to_string(), khz, dx, spotter, comment))
}

fn spot(time: String, khz: f64, dx: String, spotter: String, comment: String) -> Spot {
    let country = country(&dx);
    Spot { time, khz, dx, spotter, comment, country }
}

/// kHz → bant adı
pub fn band(khz: f64) -> Option<&'static str> {
    const B: [(f64, f64, &str); 12] = [
        (1800.0, 2000.0, "160"),
        (3500.0, 4000.0, "80"),
        (5250.0, 5450.0, "60"),
        (7000.0, 7300.0, "40"),
        (10100.0, 10150.0, "30"),
        (14000.0, 14350.0, "20"),
        (18068.0, 18168.0, "17"),
        (21000.0, 21450.0, "15"),
        (24890.0, 24990.0, "12"),
        (28000.0, 29700.0, "10"),
        (50000.0, 54000.0, "6"),
        (144000.0, 148000.0, "2"),
    ];
    B.iter().find(|(lo, hi, _)| khz >= *lo && khz <= *hi).map(|b| b.2)
}

// ---------------------------------------------------------------- ülke

/// Çağrı işaretinin ülkesi (cty.dat, en uzun önek; "=" tam eşleşme)
pub fn country(call: &str) -> &'static str {
    static CACHE: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let call = call.to_ascii_uppercase();
    if let Some(c) = cache.lock().unwrap().get(&call) {
        return c;
    }
    let found = lookup(&base_call(&call), &call);
    let mut m = cache.lock().unwrap();
    if m.len() > 400 {
        m.clear();
    }
    m.insert(call, found);
    found
}

/// Taşınabilir ekleri ayıkla: K1ABC/P → K1ABC, DL/K1ABC → DL, K1ABC/3 → K1ABC
fn base_call(call: &str) -> String {
    let parts: Vec<&str> = call.split('/').collect();
    match parts.as_slice() {
        [one] => one.to_string(),
        [a, b] => {
            let suffix = ["P", "M", "MM", "AM", "QRP", "A", "B"];
            if suffix.contains(b) || (b.len() == 1 && b.chars().all(|c| c.is_ascii_digit())) {
                a.to_string()
            } else if a.len() <= b.len() {
                a.to_string()
            } else {
                b.to_string()
            }
        }
        [a, b, ..] => if a.len() <= b.len() { a.to_string() } else { b.to_string() },
        [] => String::new(),
    }
}

/// cty.dat dizini: önekler ve tam çağrılar, sıralı (bir kez kurulur, ~90 KB PSRAM).
/// Eskiden her yeni çağrıda 107 KB'lık metin baştan taranıyordu (DX görevi %15 işlemci).
struct Index {
    names: Vec<&'static str>,
    prefix: Vec<(&'static str, u16)>,
    exact: Vec<(&'static str, u16)>,
}

fn index() -> &'static Index {
    static I: OnceLock<Index> = OnceLock::new();
    I.get_or_init(|| {
        let mut ix = Index { names: Vec::new(), prefix: Vec::new(), exact: Vec::new() };
        let mut in_list = false;
        for line in CTY.lines() {
            if !in_list {
                // Ülke satırı: "Ad:  cq:  itu: ..."
                if let Some(i) = line.find(':') {
                    ix.names.push(line[..i].trim());
                    in_list = true;
                }
                continue;
            }
            let n = (ix.names.len() - 1) as u16;
            let end = line.trim_end().ends_with(';');
            for tok in line.split([',', ';']) {
                // Ek bilgileri at: (cq) [itu] <lat/lon> {kıta} ~tz~
                let t = tok.trim().split(['(', '[', '<', '{', '~']).next().unwrap_or("");
                if let Some(e) = t.strip_prefix('=') {
                    ix.exact.push((e, n));
                } else if !t.is_empty() {
                    ix.prefix.push((t, n));
                }
            }
            if end {
                in_list = false;
            }
        }
        // Aynı önek birden çok ülkede varsa ilk geçen kalsın (eski taramayla aynı)
        ix.prefix.sort_by(|a, b| a.0.cmp(b.0));
        ix.prefix.dedup_by(|b, a| a.0 == b.0);
        ix.exact.sort_by(|a, b| a.0.cmp(b.0));
        ix.exact.dedup_by(|b, a| a.0 == b.0);
        ix.prefix.shrink_to_fit();
        ix.exact.shrink_to_fit();
        ix
    })
}

fn lookup(base: &str, full: &str) -> &'static str {
    let ix = index();
    let find = |v: &[(&'static str, u16)], k: &str| v.binary_search_by(|e| e.0.cmp(k)).ok().map(|i| ix.names[v[i].1 as usize]);
    if let Some(n) = find(&ix.exact, full) {
        return n;
    }
    // En uzun önek
    for len in (1..=base.len()).rev() {
        if !base.is_char_boundary(len) {
            continue;
        }
        if let Some(n) = find(&ix.prefix, &base[..len]) {
            return n;
        }
    }
    ""
}
