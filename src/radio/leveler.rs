//! Otomatik ses seviyesi dengeleme.
//!
//! Yayının uzun süreli ortalama gücü (RMS) ölçülür ve hedef seviyeye
//! yaklaştırılır: yüksek basan istasyonlar kısılır, kısık olanlar yükseltilir
//! (en fazla ±9 dB). Kazanç yavaş değişir, böylece şarkı içi dinamikler bozulmaz.
//! Yükseltme sırasında tepelerin kırpılmaması için blok tabanlı bir sınırlayıcı
//! (anında yakalama, yavaş bırakma) vardır.
//!
//! İstasyonun öğrenilen seviyesi saklanır; aynı istasyon tekrar açılınca kazanç
//! ilk andan doğru olur ve ses zıplamaz.

/// Hedef ortalama seviye (dBFS RMS). Ticari yayınlar genelde −8..−11,
/// kamu yayınları −16..−20 civarındadır.
const TARGET_DB: f32 = -13.0;
const MAX_BOOST_DB: f32 = 9.0;
const MAX_CUT_DB: f32 = 9.0;
/// Bu seviyenin altındaki bloklar (sessizlik, konuşma araları) ölçüme katılmaz
const GATE_DB: f32 = -45.0;
/// Ortalama güç için zaman sabitleri: ilk saniyelerde hızlı, sonra yavaş
const TAU_FAST_S: f32 = 1.5;
const TAU_SLOW_S: f32 = 10.0;
/// Bellek yokken hızlı öğrenme süresi
const FAST_PHASE_S: f32 = 5.0;
/// Kazancın en fazla değişim hızı (dB/s)
const SLEW_FAST_DB_S: f32 = 8.0;
const SLEW_SLOW_DB_S: f32 = 1.0;
/// Sınırlayıcı: tepe tavanı ve bırakma hızı
const LIMIT_CEIL: f32 = 0.95;
const LIMIT_RELEASE_DB_S: f32 = 4.0;

pub struct Leveler {
    /// Ortalama güç (tam ölçek = 1.0), henüz ölçüm yoksa None
    ms: Option<f32>,
    /// Kapıdan geçen toplam ölçüm süresi (s)
    learned_s: f32,
    seeded: bool,
    gain_db: f32,
    limit: f32,
}

fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

impl Leveler {
    /// `seed`: istasyonun daha önce öğrenilmiş seviyesi (dBFS)
    pub fn new(seed: Option<f32>, enabled: bool) -> Self {
        let ms = seed.map(|db| 10f32.powf(db / 10.0));
        let gain_db = match (seed, enabled) {
            (Some(db), true) => (TARGET_DB - db).clamp(-MAX_CUT_DB, MAX_BOOST_DB),
            _ => 0.0,
        };
        Self {
            ms,
            learned_s: 0.0,
            seeded: seed.is_some(),
            gain_db,
            limit: 1.0,
        }
    }

    /// Bir blok işler. `mean_sq`: bloğun ortalama karesi (tam ölçek = 1.0),
    /// `peak`: mutlak tepe (0..1), `dur`: blok süresi (s).
    /// Uygulanacak toplam çarpanı (dengeleme × sınırlayıcı) döndürür.
    #[inline(never)]
    pub fn update(&mut self, mean_sq: f32, peak: f32, dur: f32, enabled: bool) -> f32 {
        let fast = !self.seeded && self.learned_s < FAST_PHASE_S;
        if mean_sq > 10f32.powf(GATE_DB / 10.0) {
            let tau = if fast { TAU_FAST_S } else { TAU_SLOW_S };
            let a = (dur / tau).min(1.0);
            self.ms = Some(match self.ms {
                Some(m) => m + a * (mean_sq - m),
                None => mean_sq,
            });
            self.learned_s += dur;
        }

        let desired = match (enabled, self.loudness_db()) {
            (true, Some(db)) => (TARGET_DB - db).clamp(-MAX_CUT_DB, MAX_BOOST_DB),
            _ => 0.0,
        };
        let rate = if fast || !enabled { SLEW_FAST_DB_S } else { SLEW_SLOW_DB_S };
        let step = rate * dur;
        self.gain_db += (desired - self.gain_db).clamp(-step, step);
        let lin = db_to_lin(self.gain_db);

        // Sınırlayıcı: tepe tavanı aşacaksa hemen kıs, sonra yavaşça bırak
        let p = peak * lin;
        let want = if p > LIMIT_CEIL { LIMIT_CEIL / p } else { 1.0 };
        if want < self.limit {
            self.limit = want;
        } else {
            self.limit = (self.limit * db_to_lin(LIMIT_RELEASE_DB_S * dur)).min(want).min(1.0);
        }
        lin * self.limit
    }

    /// Öğrenilen ortalama seviye (dBFS RMS)
    pub fn loudness_db(&self) -> Option<f32> {
        self.ms.filter(|&m| m > 0.0).map(|m| 10.0 * m.log10())
    }

    /// Şu an uygulanan dengeleme kazancı (dB, sınırlayıcı hariç)
    pub fn gain_db(&self) -> f32 {
        self.gain_db
    }

    /// Kaydetmeye değecek kadar ölçüm yapıldı mı
    pub fn learned_enough(&self) -> bool {
        self.learned_s >= 30.0
    }
}
