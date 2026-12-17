//! HLS (HTTP Live Streaming) desteği.
//!
//! Ana listeden (#EXT-X-STREAM-INF) uygun ses kalitesini seçer, medya listesini
//! düzenli olarak yeniler ve yeni parçaları sırayla indirir. Parça biçimleri:
//!   - Paketlenmiş ses (.aac/.mp3), başında ID3 zaman damgası olabilir (ör. TRT)
//!   - MPEG-TS (.ts) içinde AAC (ADTS) ya da MP3
//! fMP4 (#EXT-X-MAP) parçaları desteklenmez.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use log::{info, warn};

use crate::radio::pipe::{Job, Pipe};
use crate::radio::state::{Codec, PlayState, Shared};
use crate::radio::stream::{connect, read_some};

/// Liste ya da parça indirirken okunacak en büyük liste boyutu
const MAX_PLAYLIST: usize = 64 * 1024;
/// Canlı yayında baştan değil, sondan bu kadar parça geriden başla.
/// TRT'de liste güncellemeleri toplu geldiği için 2 parça (~12 s) tamponu
/// %15'e kadar düşürüyordu; 3 parça ~6 s daha pay bırakır.
const LIVE_START_BACK: u64 = 3;

pub fn is_hls(text: &str) -> bool {
    text.contains("#EXT-X-")
}

/// Göreli adresi liste adresine göre çözer.
pub fn resolve(base: &str, rel: &str) -> String {
    let rel = rel.trim();
    if rel.starts_with("http://") || rel.starts_with("https://") {
        return rel.to_string();
    }
    let base = base.split('?').next().unwrap_or(base);
    if let Some(stripped) = rel.strip_prefix('/') {
        // Kök göreli: şema + sunucu + yol
        let scheme_end = base.find("://").map(|i| i + 3).unwrap_or(0);
        let host_end = base[scheme_end..].find('/').map(|i| scheme_end + i).unwrap_or(base.len());
        return format!("{}/{}", &base[..host_end], stripped);
    }
    let dir = &base[..base.rfind('/').map(|i| i + 1).unwrap_or(base.len())];
    format!("{dir}{rel}")
}

fn attr<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let i = line.find(&format!("{name}="))? + name.len() + 1;
    let rest = &line[i..];
    if let Some(r) = rest.strip_prefix('"') {
        r.split('"').next()
    } else {
        rest.split(',').next()
    }
}

/// Ana listeden çalınacak kaliteyi seçer: yalnız ses içerenlerden 128 kbps'e
/// en yakın olanı; yoksa en düşük bant genişliklisini.
fn pick_variant(base: &str, text: &str) -> Option<(String, u32)> {
    let mut cands: Vec<(String, u32, bool)> = Vec::new();
    let mut lines = text.lines().map(str::trim);
    while let Some(l) = lines.next() {
        if let Some(rest) = l.strip_prefix("#EXT-X-STREAM-INF:") {
            let bw: u32 = attr(rest, "BANDWIDTH").and_then(|v| v.parse().ok()).unwrap_or(0);
            let codecs = attr(rest, "CODECS").unwrap_or("").to_ascii_lowercase();
            let audio_only = !codecs.contains("avc") && !codecs.contains("hvc") && !codecs.contains("hev");
            if let Some(uri) = lines.by_ref().find(|x| !x.is_empty() && !x.starts_with('#')) {
                cands.push((resolve(base, uri), bw, audio_only));
            }
        }
    }
    let pool: Vec<_> = if cands.iter().any(|c| c.2) {
        cands.into_iter().filter(|c| c.2).collect()
    } else {
        cands
    };
    pool.into_iter()
        .min_by_key(|c| (c.1 as i64 - 128_000).unsigned_abs())
        .map(|c| (c.0, c.1))
}

struct Media {
    target: f32,
    segments: Vec<(u64, String)>,
    endlist: bool,
    has_map: bool,
}

fn parse_media(base: &str, text: &str) -> Media {
    let mut target = 6.0;
    let mut seq: u64 = 0;
    let mut segments = Vec::new();
    let mut endlist = false;
    let mut has_map = false;
    for l in text.lines().map(str::trim) {
        if let Some(v) = l.strip_prefix("#EXT-X-TARGETDURATION:") {
            target = v.trim().parse().unwrap_or(6.0);
        } else if let Some(v) = l.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            seq = v.trim().parse().unwrap_or(0);
        } else if l.starts_with("#EXT-X-ENDLIST") {
            endlist = true;
        } else if l.starts_with("#EXT-X-MAP") {
            has_map = true;
        } else if !l.is_empty() && !l.starts_with('#') {
            segments.push((seq, resolve(base, l)));
            seq += 1;
        }
    }
    Media { target, segments, endlist, has_map }
}

fn fetch_text(url: &str) -> Result<String> {
    let mut conn = connect(url)?;
    let mut body = Vec::new();
    let mut buf = [0u8; 2048];
    loop {
        let n = read_some(&mut conn, &mut buf)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
        if body.len() > MAX_PLAYLIST {
            bail!("HLS playlist too large");
        }
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

// ---------------------------------------------------------------------------
// Parça okuyucu: ID3 etiketlerini atar, TS ise ses akışını ayıklar
// ---------------------------------------------------------------------------

#[derive(PartialEq, Eq, Clone, Copy)]
enum Mode {
    Unknown,
    Raw,
    Ts,
}

struct SegmentReader {
    mode: Mode,
    pending: Vec<u8>,
    ts: TsDemux,
}

impl SegmentReader {
    fn new() -> Self {
        Self {
            mode: Mode::Unknown,
            pending: Vec::new(),
            ts: TsDemux::default(),
        }
    }

    /// Yeni parça başlıyor (TS tablo bilgisi korunur)
    fn next_segment(&mut self) {
        self.mode = Mode::Unknown;
        self.pending.clear();
        self.ts.partial.clear();
    }

    fn feed(&mut self, d: &[u8], out: &mut Vec<u8>) {
        if self.mode != Mode::Unknown {
            self.process(d, out);
            return;
        }
        self.pending.extend_from_slice(d);
        loop {
            if self.pending.len() < 10 {
                return;
            }
            if &self.pending[..3] == b"ID3" {
                // ID3v2: 10 bayt başlık + "syncsafe" boyut (+ varsa 10 bayt altlık)
                let p = &self.pending;
                let size = ((p[6] as usize & 0x7F) << 21)
                    | ((p[7] as usize & 0x7F) << 14)
                    | ((p[8] as usize & 0x7F) << 7)
                    | (p[9] as usize & 0x7F);
                let total = 10 + size + if p[5] & 0x10 != 0 { 10 } else { 0 };
                if self.pending.len() < total {
                    return; // etiketin tamamı gelsin
                }
                self.pending.drain(..total);
                continue;
            }
            self.mode = if self.pending[0] == 0x47 { Mode::Ts } else { Mode::Raw };
            let data = std::mem::take(&mut self.pending);
            self.process(&data, out);
            return;
        }
    }

    fn process(&mut self, d: &[u8], out: &mut Vec<u8>) {
        match self.mode {
            Mode::Ts => self.ts.feed(d, out),
            _ => out.extend_from_slice(d),
        }
    }

    /// Ayıklanan sesin kodeki (TS'de akış türünden, düz seste çerçeve başlığından)
    fn codec(&self, first: &[u8]) -> Option<Codec> {
        if self.mode == Mode::Ts {
            return match self.ts.stream_type {
                0x0F => Some(Codec::Aac),
                0x03 | 0x04 => Some(Codec::Mp3),
                _ => None,
            };
        }
        if first.len() < 2 || first[0] != 0xFF {
            return Some(Codec::Aac);
        }
        // ADTS'de katman bitleri 00; MP3 çerçevelerinde değil
        if first[1] & 0xF6 == 0xF0 {
            Some(Codec::Aac)
        } else if first[1] & 0xE0 == 0xE0 {
            Some(Codec::Mp3)
        } else {
            Some(Codec::Aac)
        }
    }
}

/// En basit MPEG-TS ayıklayıcı: PAT → PMT → ilk ses akışının PES yükü
#[derive(Default)]
struct TsDemux {
    partial: Vec<u8>,
    pmt_pid: Option<u16>,
    audio_pid: Option<u16>,
    stream_type: u8,
}

impl TsDemux {
    fn feed(&mut self, d: &[u8], out: &mut Vec<u8>) {
        self.partial.extend_from_slice(d);
        let mut i = 0;
        while i + 188 <= self.partial.len() {
            if self.partial[i] != 0x47 {
                i += 1; // eşitlemeyi yeniden bul
                continue;
            }
            let pkt: [u8; 188] = self.partial[i..i + 188].try_into().unwrap();
            self.packet(&pkt, out);
            i += 188;
        }
        self.partial.drain(..i);
    }

    fn section(payload: &[u8]) -> Option<&[u8]> {
        let ptr = *payload.first()? as usize;
        payload.get(1 + ptr..)
    }

    fn packet(&mut self, p: &[u8; 188], out: &mut Vec<u8>) {
        let pusi = p[1] & 0x40 != 0;
        let pid = (((p[1] & 0x1F) as u16) << 8) | p[2] as u16;
        let afc = (p[3] >> 4) & 3;
        let mut i = 4usize;
        if afc == 2 || afc == 3 {
            i += 1 + p[4] as usize;
        }
        if afc == 0 || afc == 2 || i >= 188 {
            return;
        }
        let payload = &p[i..];

        if pid == 0 && pusi {
            // PAT: ilk programın PMT PID'i
            let Some(t) = Self::section(payload) else { return };
            if t.len() < 8 {
                return;
            }
            let len = (((t[1] & 0x0F) as usize) << 8) | t[2] as usize;
            let end = (3 + len).saturating_sub(4).min(t.len());
            let mut j = 8;
            while j + 4 <= end {
                let prog = ((t[j] as u16) << 8) | t[j + 1] as u16;
                let ppid = (((t[j + 2] & 0x1F) as u16) << 8) | t[j + 3] as u16;
                if prog != 0 {
                    self.pmt_pid = Some(ppid);
                    break;
                }
                j += 4;
            }
        } else if Some(pid) == self.pmt_pid && pusi && self.audio_pid.is_none() {
            // PMT: ilk ses akışı
            let Some(t) = Self::section(payload) else { return };
            if t.len() < 12 {
                return;
            }
            let len = (((t[1] & 0x0F) as usize) << 8) | t[2] as usize;
            let end = (3 + len).saturating_sub(4).min(t.len());
            let info_len = (((t[10] & 0x0F) as usize) << 8) | t[11] as usize;
            let mut j = 12 + info_len;
            while j + 5 <= end {
                let st = t[j];
                let epid = (((t[j + 1] & 0x1F) as u16) << 8) | t[j + 2] as u16;
                let es_len = (((t[j + 3] & 0x0F) as usize) << 8) | t[j + 4] as usize;
                if matches!(st, 0x0F | 0x03 | 0x04) {
                    self.audio_pid = Some(epid);
                    self.stream_type = st;
                    info!("HLS/TS ses akışı: PID {epid}, tür 0x{st:02X}");
                    break;
                }
                j += 5 + es_len;
            }
        } else if Some(pid) == self.audio_pid {
            let mut data = payload;
            if pusi && data.len() >= 9 && data[..3] == [0, 0, 1] {
                // PES başlığını atla
                let skip = 9 + data[8] as usize;
                data = data.get(skip..).unwrap_or(&[]);
            }
            out.extend_from_slice(data);
        }
    }
}

// ---------------------------------------------------------------------------

fn alive(shared: &Shared, session: u32) -> bool {
    shared.session.load(Ordering::SeqCst) == session
}

/// HLS yayınını çalar. `url` ve `text` ilk indirilen listedir (ana ya da medya).
/// Oturum değişince `Ok(())` döner.
pub fn run(shared: &Shared, pipe: &Pipe, session: u32, url: String, text: String) -> Result<()> {
    let (mut media_url, mut text) = (url, text);
    let mut kbps = 0;
    if text.contains("#EXT-X-STREAM-INF") {
        let (u, bw) = pick_variant(&media_url, &text)
            .ok_or_else(|| anyhow!("no playable variant in the HLS playlist"))?;
        info!("HLS kalite: {} kbps → {u}", bw / 1000);
        kbps = bw / 1000;
        media_url = u;
        text = fetch_text(&media_url)?;
    }

    let mut reader = SegmentReader::new();
    let mut next: Option<u64> = None;
    let mut started = false;
    let mut early: Vec<u8> = Vec::new(); // kodek belli olana kadar biriken ses
    let mut out: Vec<u8> = Vec::with_capacity(8192);
    let mut buf = vec![0u8; 4096];
    let mut failures = 0;

    loop {
        if !alive(shared, session) {
            return Ok(());
        }
        let media = parse_media(&media_url, &text);
        if media.has_map {
            bail!("HLS streams with fMP4 segments are not supported");
        }
        if media.segments.is_empty() {
            bail!("empty HLS playlist");
        }
        let first = media.segments[0].0;
        let last = media.segments[media.segments.len() - 1].0;
        let mut n = next.unwrap_or(if media.endlist { first } else { last.saturating_sub(LIVE_START_BACK).max(first) });
        if n < first {
            warn!("HLS: geride kalındı, {} parça atlanıyor", first - n);
            n = first;
        }
        let loaded_at = Instant::now();
        let mut got_new = false;

        for (seq, seg_url) in media.segments.iter().filter(|s| s.0 >= n) {
            if !alive(shared, session) {
                return Ok(());
            }
            reader.next_segment();
            let result = (|| -> Result<bool> {
                let mut conn = connect(seg_url)?;
                loop {
                    let k = read_some(&mut conn, &mut buf)?;
                    if k == 0 {
                        return Ok(true);
                    }
                    out.clear();
                    reader.feed(&buf[..k], &mut out);
                    if out.is_empty() {
                        continue;
                    }
                    if !started {
                        early.extend_from_slice(&out);
                        if early.len() < 4 {
                            continue;
                        }
                        let codec = reader
                            .codec(&early)
                            .ok_or_else(|| anyhow!("unsupported audio format in HLS stream"))?;
                        info!("HLS yayın: {:?}, {} kbps", codec, kbps);
                        {
                            let mut now = shared.now.lock().unwrap();
                            if !alive(shared, session) {
                                return Ok(false);
                            }
                            now.codec = codec;
                            if kbps > 0 {
                                now.bitrate_kbps = kbps;
                            }
                            now.error.clear();
                            now.state = PlayState::Buffering;
                        }
                        pipe.begin(Job { session, codec });
                        started = true;
                        if !pipe.write(session, &early) {
                            return Ok(false);
                        }
                        early.clear();
                    } else if !pipe.write(session, &out) {
                        return Ok(false);
                    }
                }
            })();
            match result {
                Ok(true) => failures = 0,
                Ok(false) => return Ok(()), // oturum değişti
                Err(e) => {
                    failures += 1;
                    warn!("HLS parça {seq} indirilemedi: {e:#}");
                    if failures >= 4 {
                        return Err(e);
                    }
                }
            }
            next = Some(seq + 1);
            got_new = true;
        }

        if media.endlist && next.map(|x| x > last).unwrap_or(false) {
            pipe.set_eof(session);
            return Ok(());
        }

        // Listeyi yenilemeden önce bekle: yeni parça geldiyse hedef sürenin
        // yarısı, gelmediyse bir hedef süre (canlı yayın kuralı)
        let wait = Duration::from_secs_f32(if got_new { media.target * 0.5 } else { media.target });
        while loaded_at.elapsed() < wait {
            if !alive(shared, session) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        text = fetch_text(&media_url)?;
    }
}
