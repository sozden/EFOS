//! Albüm kapağı: çalan şarkının kapağı iTunes aramasından bulunur, ESP32-S3
//! ROM'undaki TJpgDec ile çözülür ve 224×224 RGB565'e küçültülür (RadyoRS'ta
//! 48×48 gri tondu). Kapağın baskın renginden arayüz için bir vurgu rengi çıkarılır.
//!
//! Yalnızca "Sanatçı - Şarkı" biçimindeki başlıklar aranır; dönen sonucun sanatçısı
//! ya da şarkı adı başlıkta geçmiyorsa kapak kullanılmaz (yanlış kapak gösterilmesin).
//! Son kapaklar bellekte tutulur, aynı şarkı tekrar çalınca yeniden indirilmez.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use log::{info, warn};

use crate::radio::state::{PlayState, Shared};

// EFOS: her kapak ~100 KB PSRAM; Radio Touch'taki 24 kapak (2,4 MB) EFOS'ta
// belleği ~15 şarkıda bitiriyordu
const CACHE: usize = 4;
const MAX_JSON: usize = 32 * 1024;
const MAX_JPEG: usize = 96 * 1024;
/// Ekrandaki kapak boyutu (piksel)
pub const ART: usize = 224;

/// Ekrana hazır kapak: hangi başlığa ait olduğu, ART×ART RGB565 ve vurgu rengi
#[derive(Clone)]
pub struct Art {
    pub title: String,
    pub pixels: std::sync::Arc<Vec<u16>>,
    /// Kapağın en canlı baskın rengi (RGB565): arayüz vurgusu
    pub accent: u16,
    /// Web arayüzünde gösterilecek kapak adresi
    pub url: String,
}

pub fn run(shared: Arc<Shared>) {
    let mut last_title = String::new();
    // (başlık, sonuç) — sonuç yoksa da tutulur ki aynı şey tekrar aranmasın
    let mut cache: VecDeque<(String, Option<Art>)> = VecDeque::new();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let (title, playing) = {
            let n = shared.now.lock().unwrap();
            (n.title.clone(), n.state == PlayState::Playing)
        };
        if !shared.art_enabled.load(Ordering::Relaxed) || !playing || title == last_title {
            continue;
        }
        last_title = title.clone();

        let found = if let Some((_, a)) = cache.iter().find(|(t, _)| *t == title) {
            a.clone()
        } else {
            let a = match query(&title) {
                Some(q) => match lookup(&title, &q) {
                    Ok(a) => a,
                    Err(e) => {
                        warn!("Kapak alınamadı: {e:#}");
                        // Ağ hatasıysa önbelleğe yazma, bir sonraki seferde yeniden dene
                        last_title.clear();
                        continue;
                    }
                },
                None => None,
            };
            if cache.len() >= CACHE {
                cache.pop_front();
            }
            cache.push_back((title.clone(), a.clone()));
            a
        };
        // Bu arada şarkı değiştiyse eski kapağı yazma
        if shared.now.lock().unwrap().title == title {
            *shared.art.lock().unwrap() = found;
        }
    }
}

/// Konuk sanatçıları at: "P!nk f./Cash Cash" → "P!nk" (iTunes bunlarla sonuç vermiyor)
fn main_artist(a: &str) -> &str {
    let lower = a.to_lowercase();
    let cut = [" feat", " ft.", " ft ", " f./", " f.", " & ", " x ", " vs", ",", " with "]
        .iter()
        .filter_map(|sep| lower.find(sep))
        .min()
        .unwrap_or(a.len());
    // Küçük harfe çevirmek bayt konumlarını değiştirmişse (ör. İ) bütün adı kullan
    a.get(..cut).unwrap_or(a).trim()
}

/// "Sanatçı - Şarkı" başlığından arama metni; reklam/anons gibi başlıklar için None
fn query(title: &str) -> Option<String> {
    let (artist, song) = title.split_once(" - ")?;
    let artist = main_artist(artist);
    // Parantez içlerini at: "(Radio Edit)", "[Live]" ...
    let clean = |s: &str| strip_brackets(s).split_whitespace().collect::<Vec<_>>().join(" ");
    let (a, s) = (clean(artist), clean(song));
    (a.chars().count() >= 2 && s.chars().count() >= 2).then(|| format!("{a} {s}"))
}

/// Küçük harfli, yalnızca harf/rakamdan oluşan kelimeler ("P!nk" → "pnk")
fn words(s: &str) -> Vec<String> {
    s.split_whitespace()
        .map(|w| w.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>())
        .filter(|w| !w.is_empty())
        .collect()
}

/// Parantez/köşeli parantez içini at: "Can We Pretend (feat. X)" → "Can We Pretend"
fn strip_brackets(s: &str) -> String {
    let mut out = String::new();
    let mut depth = 0i32;
    for c in s.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// iTunes sonucu bu başlığa mı ait: şarkı adının (parantez dışı) bütün kelimeleri
/// ve sanatçı adının en az bir kelimesi başlıkta geçmeli
fn matches(title: &str, artist: &str, track: &str) -> bool {
    let t = words(title);
    let tw = words(&strip_brackets(track));
    let aw = words(artist);
    !tw.is_empty() && tw.iter().all(|w| t.contains(w)) && aw.iter().any(|w| w.len() >= 2 && t.contains(w))
}

fn lookup(title: &str, q: &str) -> Result<Option<Art>> {
    let url = format!(
        "https://itunes.apple.com/search?media=music&entity=song&limit=3&term={}",
        encode(q)
    );
    let (_, body) = http_get(&url, MAX_JSON)?;
    let v: serde_json::Value = serde_json::from_slice(&body)?;
    // Başlıkla gerçekten eşleşen ilk sonuç
    let hit = v["results"].as_array().and_then(|r| {
        r.iter().find(|it| {
            matches(
                title,
                it["artistName"].as_str().unwrap_or(""),
                it["trackName"].as_str().unwrap_or(""),
            )
        })
    });
    let Some(art_url) = hit.and_then(|it| it["artworkUrl100"].as_str()) else {
        info!("Kapak bulunamadı: {title}");
        return Ok(None);
    };
    // iTunes adresindeki boyut istenen boyutla değiştirilebiliyor
    let big = art_url.replace("100x100bb", "300x300bb");
    let (ctype, jpeg) = http_get(&big, MAX_JPEG)?;
    if !ctype.contains("jpeg") && !jpeg.starts_with(&[0xFF, 0xD8]) {
        return Err(anyhow!("not a JPEG ({ctype})"));
    }
    let (pixels, accent) = match jpeg_to_rgb565(&jpeg) {
        Ok(p) => p,
        Err(e) => {
            // Desteklenmeyen JPEG (ör. progresif): kapak yok say
            warn!("Kapak çözülemedi: {e}");
            return Ok(None);
        }
    };
    info!("Kapak bulundu: {title}");
    Ok(Some(Art {
        title: title.to_string(),
        pixels: std::sync::Arc::new(pixels),
        accent,
        url: art_url.to_string(),
    }))
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn http_get(url: &str, max: usize) -> Result<(String, Vec<u8>)> {
    use esp_idf_svc::http::client::{Configuration as HttpConfig, EspHttpConnection, FollowRedirectsPolicy};
    let mut conn = EspHttpConnection::new(&HttpConfig {
        buffer_size: Some(4096),
        buffer_size_tx: Some(1024),
        timeout: Some(Duration::from_secs(10)),
        follow_redirects_policy: FollowRedirectsPolicy::FollowAll,
        crt_bundle_attach: Some(esp_idf_svc::sys::esp_crt_bundle_attach),
        ..Default::default()
    })?;
    conn.initiate_request(esp_idf_svc::http::Method::Get, url, &[("User-Agent", "RadioTouch")])?;
    conn.initiate_response()?;
    let status = conn.status();
    if status != 200 {
        return Err(anyhow!("HTTP {status}"));
    }
    let ctype = conn.header("Content-Type").unwrap_or("").to_ascii_lowercase();
    let mut body = Vec::new();
    let mut buf = [0u8; 2048];
    loop {
        let n = conn.read(&mut buf).map_err(|e| anyhow!("read: {e}"))?;
        if n == 0 {
            break;
        }
        if body.len() + n > max {
            return Err(anyhow!("response too large"));
        }
        if body.try_reserve(n).is_err() {
            return Err(anyhow!("not enough memory"));
        }
        body.extend_from_slice(&buf[..n]);
    }
    Ok((ctype, body))
}

// ---------------------------------------------------------------- JPEG (ROM TJpgDec)

/// esp32s3/rom/tjpgd.h içindeki JDEC ile aynı yerleşim
#[repr(C)]
struct Jdec {
    dctr: u32,
    dptr: *mut u8,
    inbuf: *mut u8,
    dmsk: u8,
    scale: u8,
    msx: u8,
    msy: u8,
    qtid: [u8; 3],
    dcv: [i16; 3],
    nrst: u16,
    width: u32,
    height: u32,
    huffbits: [[*mut u8; 2]; 2],
    huffcode: [[*mut u16; 2]; 2],
    huffdata: [[*mut u8; 2]; 2],
    qttbl: [*mut i32; 4],
    workbuf: *mut c_void,
    mcubuf: *mut u8,
    pool: *mut c_void,
    sz_pool: u32,
    infunc: *mut c_void,
    device: *mut c_void,
}

#[repr(C)]
struct JRect {
    left: u16,
    right: u16,
    top: u16,
    bottom: u16,
}

type InFn = extern "C" fn(*mut Jdec, *mut u8, u32) -> u32;
type OutFn = extern "C" fn(*mut Jdec, *mut c_void, *mut JRect) -> u32;

extern "C" {
    fn jd_prepare(jd: *mut Jdec, infunc: InFn, pool: *mut c_void, sz_pool: u32, dev: *mut c_void) -> i32;
    fn jd_decomp(jd: *mut Jdec, outfunc: OutFn, scale: u8) -> i32;
}

struct Ctx<'a> {
    data: &'a [u8],
    pos: usize,
    /// Çıkış: RGB888, satır satır
    rgb: Vec<u8>,
    w: usize,
}

extern "C" fn jd_input(jd: *mut Jdec, buf: *mut u8, n: u32) -> u32 {
    let ctx = unsafe { &mut *((*jd).device as *mut Ctx) };
    let n = (n as usize).min(ctx.data.len() - ctx.pos);
    if !buf.is_null() {
        unsafe { core::ptr::copy_nonoverlapping(ctx.data.as_ptr().add(ctx.pos), buf, n) };
    }
    ctx.pos += n;
    n as u32
}

extern "C" fn jd_output(jd: *mut Jdec, bitmap: *mut c_void, rect: *mut JRect) -> u32 {
    let ctx = unsafe { &mut *((*jd).device as *mut Ctx) };
    let r = unsafe { &*rect };
    let (w, h) = ((r.right - r.left + 1) as usize, (r.bottom - r.top + 1) as usize);
    let rgb = unsafe { core::slice::from_raw_parts(bitmap as *const u8, w * h * 3) };
    for y in 0..h {
        for x in 0..w {
            let p = &rgb[(y * w + x) * 3..(y * w + x) * 3 + 3];
            let (gx, gy) = (r.left as usize + x, r.top as usize + y);
            let i = (gy * ctx.w + gx) * 3;
            if gx < ctx.w && i + 3 <= ctx.rgb.len() {
                ctx.rgb[i..i + 3].copy_from_slice(p);
            }
        }
    }
    1
}

/// JPEG → ART×ART RGB565 ve vurgu rengi
pub fn jpeg_to_rgb565(jpeg: &[u8]) -> Result<(Vec<u16>, u16)> {
    let mut pool = vec![0u8; 4096];
    let mut ctx = Ctx {
        data: jpeg,
        pos: 0,
        rgb: Vec::new(),
        w: 0,
    };
    let mut jd: Jdec = unsafe { core::mem::zeroed() };
    jd.device = &mut ctx as *mut Ctx as *mut c_void;
    let r = unsafe {
        jd_prepare(&mut jd, jd_input, pool.as_mut_ptr() as *mut c_void, pool.len() as u32, jd.device)
    };
    if r != 0 {
        return Err(anyhow!("jd_prepare error {r}"));
    }
    // Hedeften en az iki kat büyükse yarı ölçekte çöz (bellek ve süre)
    let mut scale = 0u8;
    while scale < 3 && (jd.width >> (scale + 1)) as usize >= ART && (jd.height >> (scale + 1)) as usize >= ART {
        scale += 1;
    }
    let (w, h) = ((jd.width >> scale) as usize, (jd.height >> scale) as usize);
    if w < 8 || h < 8 || w * h > 640 * 640 {
        return Err(anyhow!("unexpected size {}x{}", jd.width, jd.height));
    }
    ctx.w = w;
    let mut rgb = Vec::new();
    if rgb.try_reserve_exact(w * h * 3).is_err() {
        return Err(anyhow!("not enough memory for {w}x{h}"));
    }
    rgb.resize(w * h * 3, 0);
    ctx.rgb = rgb;
    let r = unsafe { jd_decomp(&mut jd, jd_output, scale) };
    if r != 0 {
        return Err(anyhow!("jd_decomp error {r}"));
    }
    Ok(resize(&ctx.rgb, w, h))
}

/// Alan ortalamasıyla (büyütmede en yakın komşu) ART×ART'a getir; vurgu rengini bul
fn resize(src: &[u8], w: usize, h: usize) -> (Vec<u16>, u16) {
    let mut out = vec![0u16; ART * ART];
    // Vurgu: 4 bitlik renk kutularında doygunlukla ağırlıklı sayım
    let mut hist = vec![0f32; 4096];
    for y in 0..ART {
        let (y0, y1) = (y * h / ART, ((y + 1) * h / ART).max(y * h / ART + 1).min(h));
        for x in 0..ART {
            let (x0, x1) = (x * w / ART, ((x + 1) * w / ART).max(x * w / ART + 1).min(w));
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            for yy in y0..y1 {
                for xx in x0..x1 {
                    let i = (yy * w + xx) * 3;
                    r += src[i] as u32;
                    g += src[i + 1] as u32;
                    b += src[i + 2] as u32;
                    n += 1;
                }
            }
            let n = n.max(1);
            let (r, g, b) = (r / n, g / n, b / n);
            out[y * ART + x] = (((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3)) as u16;
            let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
            let sat = if mx == 0 { 0.0 } else { (mx - mn) as f32 / mx as f32 };
            // Çok koyu ve çok açık pikseller vurgu olmasın
            if (48..=245).contains(&mx) {
                hist[((r >> 4) << 8 | (g >> 4) << 4 | (b >> 4)) as usize] += sat * sat;
            }
        }
    }
    let best = hist
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
        .filter(|(_, v)| **v > 40.0)
        .map(|(i, _)| i as u32);
    let accent = match best {
        Some(i) => {
            // Kutunun ortası; koyu zeminde okunsun diye parlaklığı yükselt
            let (mut r, mut g, mut b) = (((i >> 8) & 15) * 16 + 8, ((i >> 4) & 15) * 16 + 8, (i & 15) * 16 + 8);
            let mx = r.max(g).max(b).max(1);
            if mx < 200 {
                r = r * 220 / mx;
                g = g * 220 / mx;
                b = b * 220 / mx;
            }
            (((r.min(255) >> 3) << 11) | ((g.min(255) >> 2) << 5) | (b.min(255) >> 3)) as u16
        }
        None => crate::radio::gfx::th::CY,
    };
    (out, accent)
}
