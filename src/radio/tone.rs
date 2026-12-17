//! Ton kontrolü: bas (150 Hz alçak raf) ve tiz (6 kHz yüksek raf) filtreleri.
//! RBJ "Audio EQ Cookbook" raf filtreleri, eğim S = 1; kanal başına ayrı durum.

const BASS_HZ: f32 = 150.0;
const TREBLE_HZ: f32 = 6000.0;

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn shelf(high: bool, f0: f32, gain_db: f32, rate: f32) -> Self {
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f32::consts::PI * f0 / rate;
        let (sn, cs) = w0.sin_cos();
        let alpha = sn / 2.0 * std::f32::consts::SQRT_2;
        let k = 2.0 * a.sqrt() * alpha;
        let (b0, b1, b2, a0, a1, a2) = if high {
            (
                a * ((a + 1.0) + (a - 1.0) * cs + k),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cs),
                a * ((a + 1.0) + (a - 1.0) * cs - k),
                (a + 1.0) - (a - 1.0) * cs + k,
                2.0 * ((a - 1.0) - (a + 1.0) * cs),
                (a + 1.0) - (a - 1.0) * cs - k,
            )
        } else {
            (
                a * ((a + 1.0) - (a - 1.0) * cs + k),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cs),
                a * ((a + 1.0) - (a - 1.0) * cs - k),
                (a + 1.0) + (a - 1.0) * cs + k,
                -2.0 * ((a - 1.0) + (a + 1.0) * cs),
                (a + 1.0) + (a - 1.0) * cs - k,
            )
        };
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// Doğrudan biçim II (devrik)
    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

pub struct Tone {
    bass: i32,
    treble: i32,
    rate: u32,
    /// [kanal][0 = bas, 1 = tiz]
    f: [[Biquad; 2]; 2],
}

impl Tone {
    pub fn new() -> Self {
        Self {
            bass: 0,
            treble: 0,
            rate: 0,
            f: [[Biquad::default(); 2]; 2],
        }
    }

    /// Ayar ya da örnekleme hızı değiştiyse katsayıları yeniden hesapla
    #[inline(never)]
    pub fn configure(&mut self, bass: i32, treble: i32, rate: u32) {
        if (bass, treble, rate) == (self.bass, self.treble, self.rate) || rate == 0 {
            return;
        }
        self.bass = bass;
        self.treble = treble;
        self.rate = rate;
        let b = Biquad::shelf(false, BASS_HZ, bass as f32, rate as f32);
        let t = Biquad::shelf(true, TREBLE_HZ.min(rate as f32 * 0.4), treble as f32, rate as f32);
        self.f = [[b, t], [b, t]];
    }

    pub fn active(&self) -> bool {
        self.bass != 0 || self.treble != 0
    }

    #[inline]
    pub fn process(&mut self, x: f32, ch: usize) -> f32 {
        let [b, t] = &mut self.f[ch];
        let y = if self.bass != 0 { b.run(x) } else { x };
        if self.treble != 0 {
            t.run(y)
        } else {
            y
        }
    }
}
