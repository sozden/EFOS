//! Spektrum analizörü: 2048 noktalı FFT, Hann penceresi, 64 logaritmik bant.
//!
//! Çözülen PCM örnekleri (ses seviyesi uygulanmadan önce) mono'ya indirgenir,
//! pencere dolunca FFT alınır ve bantların seviyesi 0..=255 olarak döndürülür.
//! 44,1 kHz'de saniyede ~21 güncelleme; ekran araya yumuşatma koyar.

pub const N: usize = 2048;
pub const BANDS: usize = 64;
/// Şelale için ince bantlar (760 px / 4 px)
pub const FINE: usize = 190;
const FINE_LO: f32 = 40.0;

/// En alçak ve en yüksek bant frekansları (Hz)
const F_LO: f32 = 50.0;
const F_HI: f32 = 16_000.0;
/// Gösterilen dinamik aralık (dBFS)
const DB_FLOOR: f32 = -66.0;
const DB_TOP: f32 = -6.0;
/// Müzikte tizlerin enerjisi doğal olarak düşük; oktav başına bu kadar dB
/// eğim eklenince spektrum daha dengeli görünür (1 kHz referans).
const TILT_DB_PER_OCT: f32 = 3.0;

pub struct Analyzer {
    buf: Vec<f32>,
    fill: usize,
    window: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    cos: Vec<f32>,
    sin: Vec<f32>,
    rev: Vec<u16>,
    rate: u32,
    /// Her bant için [başlangıç, bitiş) FFT kutuları ve eğim kazancı
    bands: Vec<(usize, usize, f32)>,
    /// Şelale bantları (bas bölgede komşu bantlar aynı kutuyu paylaşabilir)
    fine: Vec<(usize, usize, f32)>,
    /// Son pencerenin şelale satırı
    pub last_fine: [u8; FINE],
}

impl Analyzer {
    pub fn new() -> Self {
        let window = (0..N)
            .map(|i| {
                let x = core::f32::consts::PI * 2.0 * i as f32 / (N - 1) as f32;
                0.5 - 0.5 * x.cos()
            })
            .collect();
        let cos = (0..N / 2)
            .map(|k| (core::f32::consts::PI * 2.0 * k as f32 / N as f32).cos())
            .collect();
        let sin = (0..N / 2)
            .map(|k| -(core::f32::consts::PI * 2.0 * k as f32 / N as f32).sin())
            .collect();
        let bits = N.trailing_zeros();
        let rev = (0..N)
            .map(|i| ((i as u32).reverse_bits() >> (32 - bits)) as u16)
            .collect();
        Self {
            buf: vec![0.0; N],
            fill: 0,
            window,
            re: vec![0.0; N],
            im: vec![0.0; N],
            cos,
            sin,
            rev,
            rate: 0,
            bands: Vec::new(),
            fine: Vec::new(),
            last_fine: [0; FINE],
        }
    }

    fn set_rate(&mut self, rate: u32) {
        self.rate = rate;
        self.fill = 0;
        let nyq = rate as f32 / 2.0;
        let hi = F_HI.min(nyq * 0.95);
        let bin_hz = rate as f32 / N as f32;
        let ratio = (hi / F_LO).powf(1.0 / BANDS as f32);
        let mut prev_end = 1usize;
        self.bands = (0..BANDS)
            .map(|b| {
                let f0 = F_LO * ratio.powi(b as i32);
                let f1 = f0 * ratio;
                // Bas bölgede birkaç bant aynı kutuya düşer; her bandın en az
                // bir kendi kutusu olsun diye sınırlar ileri kaydırılır
                let start = ((f0 / bin_hz) as usize).max(prev_end).min(N / 2 - 1);
                let end = ((f1 / bin_hz).ceil() as usize).max(start + 1).min(N / 2);
                prev_end = end;
                let fc = (f0 * f1).sqrt();
                let tilt_db = TILT_DB_PER_OCT * (fc / 1000.0).log2();
                (start, end, 10f32.powf(tilt_db / 20.0))
            })
            .collect();
        let fr = (hi / FINE_LO).powf(1.0 / FINE as f32);
        self.fine = (0..FINE)
            .map(|b| {
                let f0 = FINE_LO * fr.powi(b as i32);
                let f1 = f0 * fr;
                let start = ((f0 / bin_hz) as usize).clamp(1, N / 2 - 1);
                let end = ((f1 / bin_hz).ceil() as usize).max(start + 1).min(N / 2);
                let tilt_db = TILT_DB_PER_OCT * ((f0 * f1).sqrt() / 1000.0).log2();
                (start, end, 10f32.powf(tilt_db / 20.0))
            })
            .collect();
    }

    /// 16 bit PCM (küçük sonlu, iç içe kanallar) ekler. Bir pencere dolunca
    /// bant seviyelerini döndürür.
    #[inline(never)]
    pub fn feed(&mut self, pcm: &[u8], channels: u8, rate: u32) -> Option<[u8; BANDS]> {
        if rate != self.rate {
            self.set_rate(rate);
        }
        let ch = channels.max(1) as usize;
        let mut result = None;
        for frame in pcm.chunks_exact(2 * ch) {
            let mut sum = 0i32;
            for c in 0..ch {
                sum += i16::from_le_bytes([frame[2 * c], frame[2 * c + 1]]) as i32;
            }
            self.buf[self.fill] = sum as f32 / (ch as f32 * 32768.0);
            self.fill += 1;
            if self.fill == N {
                self.fill = 0;
                result = Some(self.compute());
            }
        }
        result
    }

    fn compute(&mut self) -> [u8; BANDS] {
        for i in 0..N {
            let j = self.rev[i] as usize;
            self.re[j] = self.buf[i] * self.window[i];
            self.im[j] = 0.0;
        }
        // Yerinde, yinelemeli radix-2 FFT
        let mut size = 2;
        while size <= N {
            let half = size / 2;
            let step = N / size;
            for start in (0..N).step_by(size) {
                for k in 0..half {
                    let (wr, wi) = (self.cos[k * step], self.sin[k * step]);
                    let a = start + k;
                    let b = a + half;
                    let tr = self.re[b] * wr - self.im[b] * wi;
                    let ti = self.re[b] * wi + self.im[b] * wr;
                    self.re[b] = self.re[a] - tr;
                    self.im[b] = self.im[a] - ti;
                    self.re[a] += tr;
                    self.im[a] += ti;
                }
            }
            size *= 2;
        }

        // Tam ölçekli sinüs, Hann penceresiyle N/4 genliğe karşılık gelir
        let norm = 4.0 / N as f32;
        let level = |re: &[f32], im: &[f32], s: usize, e: usize, gain: f32| {
            let mut m2 = 0f32;
            for k in s..e {
                m2 = m2.max(re[k] * re[k] + im[k] * im[k]);
            }
            let mag = m2.sqrt() * norm * gain;
            let db = if mag > 1e-7 { 20.0 * mag.log10() } else { -120.0 };
            (((db - DB_FLOOR) / (DB_TOP - DB_FLOOR)).clamp(0.0, 1.0) * 255.0) as u8
        };
        let mut out = [0u8; BANDS];
        for (b, &(s, e, gain)) in self.bands.iter().enumerate() {
            out[b] = level(&self.re, &self.im, s, e, gain);
        }
        for (b, &(s, e, gain)) in self.fine.iter().enumerate() {
            self.last_fine[b] = level(&self.re, &self.im, s, e, gain);
        }
        out
    }
}
