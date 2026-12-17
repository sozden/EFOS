//! ICY metaverisi için karakter kodlaması çözümü.
//!
//! Yayınların çoğu UTF-8 gönderir, ama Türk istasyonlarında Windows-1254
//! (ISO-8859-9 benzeri) sık görülür. UTF-8 geçersizse 1254 olarak çözülür.

pub fn decode_meta(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| cp1254(b)).collect(),
    }
}

fn cp1254(b: u8) -> char {
    match b {
        0xD0 => 'Ğ',
        0xDD => 'İ',
        0xDE => 'Ş',
        0xF0 => 'ğ',
        0xFD => 'ı',
        0xFE => 'ş',
        0x80 => '€',
        0x91 | 0x92 => '\'',
        0x93 | 0x94 => '"',
        0x96 | 0x97 => '-',
        0x80..=0x9F => '?',
        _ => b as char, // Latin-1 ile aynı
    }
}

/// `StreamTitle='Sanatçı - Şarkı';StreamUrl='';` içinden başlığı çıkarır.
pub fn parse_stream_title(meta: &str) -> Option<String> {
    let start = meta.find("StreamTitle='")? + "StreamTitle='".len();
    let rest = &meta[start..];
    let end = rest.find("';").unwrap_or(rest.len());
    let t = rest[..end].trim();
    Some(t.to_string())
}

/// Basit JSON/HTML kaçışı gerektirmeyen tek satırlık metin temizliği.
pub fn clean_line(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}
