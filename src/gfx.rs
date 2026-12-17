#![allow(dead_code)]
//! Tema renkleri ve çizim yardımcıları: yumuşatılmış (4 bit) yazı, yuvarlak köşeli
//! paneller, RGB565 renk karışımı. Renk dili QRP DDS projesinden.

use crate::lcd::{Framebuffer, W};

/// 0xRRGGBB → RGB565
pub const fn rgb(hex: u32) -> u16 {
    let r = (hex >> 16) & 0xFF;
    let g = (hex >> 8) & 0xFF;
    let b = hex & 0xFF;
    (((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3)) as u16
}

/// İki RGB565 rengi karıştırır: a = 0 → bg, 255 → fg
#[inline]
pub fn blend(bg: u16, fg: u16, a: u32) -> u16 {
    if a == 0 {
        return bg;
    }
    if a >= 255 {
        return fg;
    }
    let (br, bgc, bb) = ((bg >> 11) as u32, ((bg >> 5) & 0x3F) as u32, (bg & 0x1F) as u32);
    let (fr, fg_, fb) = ((fg >> 11) as u32, ((fg >> 5) & 0x3F) as u32, (fg & 0x1F) as u32);
    let r = (br * (255 - a) + fr * a) / 255;
    let g = (bgc * (255 - a) + fg_ * a) / 255;
    let b = (bb * (255 - a) + fb * a) / 255;
    ((r << 11) | (g << 5) | b) as u16
}

pub struct Glyph {
    pub off: u32,
    pub w: u8,
    pub h: u8,
    pub xo: i8,
    pub yo: i8,
    pub adv: u8,
}

pub struct Font {
    pub bmp: &'static [u8],
    pub gl: &'static [Glyph],
    pub cp: &'static [u16],
    pub top: u8,
    pub bottom: u8,
}

impl Font {
    pub fn has(&self, c: char) -> bool {
        self.glyph(c).is_some()
    }

    fn glyph(&self, c: char) -> Option<&Glyph> {
        let cp = c as u32;
        if cp > 0xFFFF {
            return None;
        }
        self.cp.binary_search(&(cp as u16)).ok().map(|i| &self.gl[i])
    }
}

/// Yazının piksel genişliği
pub fn text_w(f: &Font, s: &str) -> i32 {
    s.chars()
        .map(|c| f.glyph(c).or_else(|| f.glyph('?')).map_or(0, |g| g.adv as i32))
        .sum()
}

/// Yazıyı (x, taban çizgisi y) noktasından çizer, bitiş x'ini döndürür.
pub fn text(fb: &mut Framebuffer, f: &Font, x: i32, y: i32, s: &str, color: u16) -> i32 {
    let mut cx = x;
    for c in s.chars() {
        let Some(g) = f.glyph(c).or_else(|| f.glyph('?')) else { continue };
        let gx = cx + g.xo as i32;
        let gy = y + g.yo as i32;
        let row_bytes = (g.w as usize).div_ceil(2);
        for r in 0..g.h as i32 {
            let py = gy + r;
            if py < 0 || py >= fb.h as i32 {
                continue;
            }
            let base = g.off as usize + r as usize * row_bytes;
            for col in 0..g.w as i32 {
                let px = gx + col;
                if px < 0 || px >= W as i32 {
                    continue;
                }
                let byte = f.bmp[base + col as usize / 2];
                let lev = if col % 2 == 0 { byte >> 4 } else { byte & 0x0F } as u32;
                if lev == 0 {
                    continue;
                }
                let i = py as usize * W + px as usize;
                fb.buf[i] = blend(fb.buf[i], color, lev * 17);
            }
        }
        cx += g.adv as i32;
    }
    cx
}

/// Ortalanmış yazı
pub fn text_c(fb: &mut Framebuffer, f: &Font, cx: i32, y: i32, s: &str, color: u16) {
    let w = text_w(f, s);
    text(fb, f, cx - w / 2, y, s, color);
}

/// Sağa dayalı yazı (x = sağ kenar)
pub fn text_r(fb: &mut Framebuffer, f: &Font, x: i32, y: i32, s: &str, color: u16) {
    let w = text_w(f, s);
    text(fb, f, x - w, y, s, color);
}

pub fn fill(fb: &mut Framebuffer, x: i32, y: i32, w: i32, h: i32, c: u16) {
    let x0 = x.max(0) as usize;
    let x1 = (x + w).min(W as i32).max(0) as usize;
    let y0 = y.max(0) as usize;
    let y1 = (y + h).min(fb.h as i32).max(0) as usize;
    if x0 >= x1 {
        return;
    }
    for yy in y0..y1 {
        fb.buf[yy * W + x0..yy * W + x1].fill(c);
    }
}

/// Yuvarlak köşeli dolu dikdörtgen; köşeler yumuşatılmış.
pub fn rrect(fb: &mut Framebuffer, x: i32, y: i32, w: i32, h: i32, r: i32, c: u16) {
    let r = r.min(w / 2).min(h / 2).max(0);
    if r == 0 {
        fill(fb, x, y, w, h, c);
        return;
    }
    // Orta gövde
    fill(fb, x, y + r, w, h - 2 * r, c);
    fill(fb, x + r, y, w - 2 * r, r, c);
    fill(fb, x + r, y + h - r, w - 2 * r, r, c);
    // Dört köşe: piksel merkezinin köşe çemberine uzaklığına göre kaplama
    let rf = r as f32;
    for dy in 0..r {
        for dx in 0..r {
            let fx = rf - dx as f32 - 0.5;
            let fy = rf - dy as f32 - 0.5;
            let d = (fx * fx + fy * fy).sqrt();
            let cov = (rf - d + 0.5).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let a = (cov * 255.0) as u32;
            for (px, py) in [
                (x + dx, y + dy),
                (x + w - 1 - dx, y + dy),
                (x + dx, y + h - 1 - dy),
                (x + w - 1 - dx, y + h - 1 - dy),
            ] {
                if px >= 0 && py >= 0 && (px as usize) < W && (py as usize) < fb.h {
                    let i = py as usize * W + px as usize;
                    fb.buf[i] = blend(fb.buf[i], c, a);
                }
            }
        }
    }
}

/// Dolu üçgen (köşeler tam sayı); simgeler için, kenar yumuşatması yok
pub fn tri(fb: &mut Framebuffer, p: [(i32, i32); 3], c: u16) {
    let ymin = p.iter().map(|q| q.1).min().unwrap().max(0);
    let ymax = p.iter().map(|q| q.1).max().unwrap().min(fb.h as i32 - 1);
    for y in ymin..=ymax {
        let yf = y as f32 + 0.5;
        let (mut xl, mut xr) = (f32::MAX, f32::MIN);
        for k in 0..3 {
            let (a, b) = (p[k], p[(k + 1) % 3]);
            let (y0, y1) = (a.1 as f32, b.1 as f32);
            if (yf >= y0.min(y1)) && (yf < y0.max(y1)) {
                let x = a.0 as f32 + (yf - y0) / (y1 - y0) * (b.0 - a.0) as f32;
                xl = xl.min(x);
                xr = xr.max(x);
            }
        }
        if xl <= xr {
            fill(fb, xl.round() as i32, y, (xr - xl).round() as i32, 1, c);
        }
    }
}

/// w×h RGB565 görüntüyü (x, y) noktasına kopyalar
pub fn blit(fb: &mut Framebuffer, x: i32, y: i32, w: usize, h: usize, px: &[u16]) {
    for r in 0..h {
        let yy = y + r as i32;
        if yy < 0 || yy >= fb.h as i32 || x < 0 || x as usize + w > W {
            continue;
        }
        let d = yy as usize * W + x as usize;
        fb.buf[d..d + w].copy_from_slice(&px[r * w..r * w + w]);
    }
}

/// Bir katmanın dikdörtgen bölgesini aynı yere, başka bir katmana kopyalar
pub fn copy_rect(dst: &mut Framebuffer, src: &Framebuffer, x: i32, y: i32, w: i32, h: i32) {
    let x0 = x.max(0) as usize;
    let x1 = (x + w).min(W as i32).max(0) as usize;
    let y1 = ((y + h).min(dst.h as i32).min(src.h as i32)).max(0) as usize;
    for yy in y.max(0) as usize..y1 {
        let i = yy * W;
        dst.buf[i + x0..i + x1].copy_from_slice(&src.buf[i + x0..i + x1]);
    }
}

/// Yazı sığmazsa sonunu "…" ile kısaltır
pub fn fit(f: &Font, s: &str, max_w: i32) -> String {
    if text_w(f, s) <= max_w {
        return s.to_string();
    }
    let ell = if f.has('…') { "…" } else { "..." };
    let mut out: String = s.to_string();
    while !out.is_empty() && text_w(f, &out) + text_w(f, ell) > max_w {
        out.pop();
    }
    out.trim_end().to_string() + ell
}

/// Kenarları yumuşatılmış kalın çizgi (piksel merkezinin doğru parçasına uzaklığıyla)
pub fn line_aa(fb: &mut Framebuffer, x0: f32, y0: f32, x1: f32, y1: f32, w: f32, c: u16) {
    let r = w / 2.0 + 1.0;
    let (bx0, bx1) = ((x0.min(x1) - r).floor() as i32, (x0.max(x1) + r).ceil() as i32);
    let (by0, by1) = ((y0.min(y1) - r).floor() as i32, (y0.max(y1) + r).ceil() as i32);
    let (dx, dy) = (x1 - x0, y1 - y0);
    let len2 = (dx * dx + dy * dy).max(1e-6);
    for y in by0.max(0)..=by1.min(fb.h as i32 - 1) {
        for x in bx0.max(0)..=bx1.min(W as i32 - 1) {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let t = (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0);
            let (ex, ey) = (px - (x0 + t * dx), py - (y0 + t * dy));
            let d = (ex * ex + ey * ey).sqrt();
            let cov = (w / 2.0 - d + 0.5).clamp(0.0, 1.0);
            if cov > 0.0 {
                let i = y as usize * W + x as usize;
                fb.buf[i] = blend(fb.buf[i], c, (cov * 255.0) as u32);
            }
        }
    }
}

/// Merkezi (cx, cy), yarıçapı r, kalınlığı w olan yay; açılar dikeyden saat yönüne
/// (radyan, a0 < a1). Kadranlar için; her piksel için açı hesaplar (yavaş, bir kez çizilir).
pub fn arc_aa(fb: &mut Framebuffer, cx: f32, cy: f32, r: f32, w: f32, a0: f32, a1: f32, c: u16) {
    let rr = r + w;
    for y in (cy - rr).floor().max(0.0) as i32..=((cy + rr).ceil() as i32).min(fb.h as i32 - 1) {
        for x in (cx - rr).floor().max(0.0) as i32..=((cx + rr).ceil() as i32).min(W as i32 - 1) {
            let (px, py) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let a = px.atan2(-py);
            if a < a0 || a > a1 {
                continue;
            }
            let d = ((px * px + py * py).sqrt() - r).abs();
            let cov = (w / 2.0 - d + 0.5).clamp(0.0, 1.0);
            if cov > 0.0 {
                let i = y as usize * W + x as usize;
                fb.buf[i] = blend(fb.buf[i], c, (cov * 255.0) as u32);
            }
        }
    }
}

/// Yumuşatılmış dolu daire
pub fn disc(fb: &mut Framebuffer, cx: f32, cy: f32, r: f32, c: u16) {
    for y in (cy - r - 1.0).max(0.0) as i32..=((cy + r + 1.0) as i32).min(fb.h as i32 - 1) {
        for x in (cx - r - 1.0).max(0.0) as i32..=((cx + r + 1.0) as i32).min(W as i32 - 1) {
            let (px, py) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let cov = (r - (px * px + py * py).sqrt() + 0.5).clamp(0.0, 1.0);
            if cov > 0.0 {
                let i = y as usize * W + x as usize;
                fb.buf[i] = blend(fb.buf[i], c, (cov * 255.0) as u32);
            }
        }
    }
}

/// Yazıyı bir kaplama haritasına döker: (genişlik, yükseklik, 0..15 değerler).
/// Yükseklik fontun top + bottom'udur, taban çizgisi `top` satırındadır.
/// Dot-matrix bant her değeri bir LED noktası olarak gösterir.
pub fn raster(f: &Font, s: &str) -> (usize, usize, Vec<u8>) {
    let w = text_w(f, s).max(1) as usize;
    let h = (f.top as usize + f.bottom as usize).max(1);
    let mut out = vec![0u8; w * h];
    let mut cx = 0i32;
    for c in s.chars() {
        let Some(g) = f.glyph(c).or_else(|| f.glyph('?')) else { continue };
        let row_bytes = (g.w as usize).div_ceil(2);
        for r in 0..g.h as i32 {
            let y = f.top as i32 + g.yo as i32 + r;
            if y < 0 || y >= h as i32 {
                continue;
            }
            for col in 0..g.w as i32 {
                let x = cx + g.xo as i32 + col;
                if x < 0 || x >= w as i32 {
                    continue;
                }
                let byte = f.bmp[g.off as usize + r as usize * row_bytes + col as usize / 2];
                let lev = if col % 2 == 0 { byte >> 4 } else { byte & 0x0F };
                let i = y as usize * w + x as usize;
                out[i] = out[i].max(lev);
            }
        }
        cx += g.adv as i32;
    }
    (w, h, out)
}

// ---------------------------------------------------------------------------
// EFOS ekleri: renk geçişleri (titreşimli, RGB565'te bant oluşmasın),
// yarı saydam ve renk geçişli yuvarlak kutular, gölge.

/// 4×4 Bayer eşikleri (0..15)
const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

/// 0xRRGGBB → (r, g, b) 0..255
pub fn rgb_f(hex: u32) -> [f32; 3] {
    [((hex >> 16) & 0xFF) as f32, ((hex >> 8) & 0xFF) as f32, (hex & 0xFF) as f32]
}

pub fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// 0..255 renk → titreşimli RGB565 (x, y pikselin konumu)
#[inline]
pub fn dither565(c: [f32; 3], x: usize, y: usize) -> u16 {
    let t = BAYER[y & 3][x & 3] as f32 / 16.0;
    let q = |v: f32, levels: f32| -> u32 {
        let s = (v.clamp(0.0, 255.0) / 255.0) * levels;
        ((s + t).floor()).min(levels) as u32
    };
    ((q(c[0], 31.0) << 11) | (q(c[1], 63.0) << 5) | q(c[2], 31.0)) as u16
}

/// RGB565 → 0..255 renk
pub fn unpack(c: u16) -> [f32; 3] {
    [
        ((c >> 11) as f32) * 255.0 / 31.0,
        (((c >> 5) & 0x3F) as f32) * 255.0 / 63.0,
        ((c & 0x1F) as f32) * 255.0 / 31.0,
    ]
}

/// Yuvarlak köşeli kutunun kaplaması (işaretli uzaklık, kenar yumuşatmalı)
#[inline]
fn rbox_cov(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let (hw, hh) = (w / 2.0, h / 2.0);
    let qx = ((px - (x + hw)).abs() - (hw - r)).max(0.0);
    let qy = ((py - (y + hh)).abs() - (hh - r)).max(0.0);
    let d = (qx * qx + qy * qy).sqrt() - r;
    (0.5 - d).clamp(0.0, 1.0)
}

/// Yuvarlak köşeli kutu: üstten alta `top` → `bot` renk geçişi, `alpha` 0..1 saydamlık.
/// Yavaştır (her pikselde kök alır); yalnız önceden hazırlanan katmanlarda kullanılır.
pub fn rbox(fb: &mut Framebuffer, x: i32, y: i32, w: i32, h: i32, r: i32, top: u32, bot: u32, alpha: f32) {
    let (ct, cb) = (rgb_f(top), rgb_f(bot));
    let r = (r.min(w / 2).min(h / 2)) as f32;
    for yy in y.max(0)..(y + h).min(fb.h as i32) {
        let t = (yy - y) as f32 / (h - 1).max(1) as f32;
        let c = mix3(ct, cb, t);
        for xx in x.max(0)..(x + w).min(W as i32) {
            let cov = rbox_cov(xx as f32 + 0.5, yy as f32 + 0.5, x as f32, y as f32, w as f32, h as f32, r);
            if cov <= 0.0 {
                continue;
            }
            let a = cov * alpha;
            let i = yy as usize * W + xx as usize;
            let bg = unpack(fb.buf[i]);
            fb.buf[i] = dither565(mix3(bg, c, a), xx as usize, yy as usize);
        }
    }
}

/// Yumuşak gölge: kutunun bulanık siyah izi (`spread` piksel), en koyu yerde `alpha`
pub fn shadow(fb: &mut Framebuffer, x: i32, y: i32, w: i32, h: i32, r: i32, spread: i32, alpha: f32) {
    let s = spread as f32;
    let r = (r.min(w / 2).min(h / 2)) as f32;
    for yy in (y - spread).max(0)..(y + h + spread).min(fb.h as i32) {
        for xx in (x - spread).max(0)..(x + w + spread).min(W as i32) {
            let (px, py) = (xx as f32 + 0.5, yy as f32 + 0.5);
            let (hw, hh) = (w as f32 / 2.0, h as f32 / 2.0);
            let qx = ((px - (x as f32 + hw)).abs() - (hw - r)).max(0.0);
            let qy = ((py - (y as f32 + hh)).abs() - (hh - r)).max(0.0);
            let d = (qx * qx + qy * qy).sqrt() - r;
            let k = (1.0 - (d + s * 0.3) / s).clamp(0.0, 1.0);
            if k <= 0.0 {
                continue;
            }
            let a = alpha * k * k;
            let i = yy as usize * W + xx as usize;
            let bg = unpack(fb.buf[i]);
            fb.buf[i] = dither565(mix3(bg, [0.0, 0.0, 0.0], a), xx as usize, yy as usize);
        }
    }
}

/// Bölgeyi bir renge doğru karartır/boyar (basılı tuş görünümü); hızlı, tam sayı
pub fn tint(fb: &mut Framebuffer, x: i32, y: i32, w: i32, h: i32, c: u16, a: u32) {
    for yy in y.max(0)..(y + h).min(fb.h as i32) {
        for xx in x.max(0)..(x + w).min(W as i32) {
            let i = yy as usize * W + xx as usize;
            fb.buf[i] = blend(fb.buf[i], c, a);
        }
    }
}

/// tools/logo.ps1 biçimindeki saydam görüntüyü çizer:
/// [w u16][h u16] + piksel başına RGB565 (2 bayt, küçük uçlu) + alfa (1 bayt)
pub fn blit_alpha(fb: &mut Framebuffer, x: i32, y: i32, img: &[u8]) {
    let w = u16::from_le_bytes([img[0], img[1]]) as i32;
    let h = u16::from_le_bytes([img[2], img[3]]) as i32;
    let px = &img[4..];
    for r in 0..h {
        let yy = y + r;
        if yy < 0 || yy >= fb.h as i32 {
            continue;
        }
        for c in 0..w {
            let xx = x + c;
            if xx < 0 || xx >= W as i32 {
                continue;
            }
            let i = ((r * w + c) * 3) as usize;
            let a = px[i + 2] as u32;
            if a == 0 {
                continue;
            }
            let col = u16::from_le_bytes([px[i], px[i + 1]]);
            let d = yy as usize * W + xx as usize;
            fb.buf[d] = blend(fb.buf[d], col, a);
        }
    }
}
