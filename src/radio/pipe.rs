//! Ağdan okunan sıkıştırılmış ses verisi için halka tampon (PSRAM'de).
//!
//! Okuyucu görev yazar, çözücü görev okur. Her veri bir oturuma aittir;
//! istasyon değişince tampon temizlenir ve eski oturumun yazdıkları atılır.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use crate::radio::state::Codec;

pub const CAPACITY: usize = 512 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Job {
    pub session: u32,
    pub codec: Codec,
}

struct Inner {
    data: VecDeque<u8>,
    job: Option<Job>,
    eof: bool,
}

pub struct Pipe {
    inner: Mutex<Inner>,
    cv: Condvar,
}

impl Pipe {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner {
                data: VecDeque::with_capacity(CAPACITY),
                job: None,
                eof: false,
            }),
            cv: Condvar::new(),
        }
    }

    /// Yeni yayın başlat: tamponu temizle ve çözücüye haber ver.
    pub fn begin(&self, job: Job) {
        let mut g = self.inner.lock().unwrap();
        g.data.clear();
        g.job = Some(job);
        g.eof = false;
        self.cv.notify_all();
    }

    /// Çalmayı durdur.
    pub fn end(&self) {
        let mut g = self.inner.lock().unwrap();
        g.data.clear();
        g.job = None;
        g.eof = false;
        self.cv.notify_all();
    }

    pub fn set_eof(&self, session: u32) {
        let mut g = self.inner.lock().unwrap();
        if g.job.map(|j| j.session) == Some(session) {
            g.eof = true;
            self.cv.notify_all();
        }
    }

    /// Veriyi yaz; yer yoksa bekler. Oturum değiştiyse `false` döner.
    pub fn write(&self, session: u32, mut data: &[u8]) -> bool {
        while !data.is_empty() {
            let mut g = self.inner.lock().unwrap();
            loop {
                if g.job.map(|j| j.session) != Some(session) {
                    return false;
                }
                if g.data.len() < CAPACITY {
                    break;
                }
                g = self
                    .cv
                    .wait_timeout(g, Duration::from_millis(200))
                    .unwrap()
                    .0;
            }
            let n = (CAPACITY - g.data.len()).min(data.len());
            g.data.extend(&data[..n]);
            data = &data[n..];
            self.cv.notify_all();
        }
        true
    }

    /// Çözücünün bekleyeceği işi döndürür (yoksa zaman aşımına kadar bekler).
    pub fn wait_job(&self, timeout: Duration) -> Option<Job> {
        let g = self.inner.lock().unwrap();
        let (g, _) = self
            .cv
            .wait_timeout_while(g, timeout, |g| g.job.is_none())
            .unwrap();
        g.job
    }

    pub fn current(&self) -> Option<Job> {
        self.inner.lock().unwrap().job
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().data.len()
    }

    /// En az `min` bayt (ya da akış sonu) olana kadar bekler.
    /// Oturum değişirse `None`, aksi halde mevcut bayt sayısı.
    pub fn wait_fill(&self, session: u32, min: usize, timeout: Duration) -> Option<usize> {
        let g = self.inner.lock().unwrap();
        let (g, _) = self
            .cv
            .wait_timeout_while(g, timeout, |g| {
                g.job.map(|j| j.session) == Some(session) && g.data.len() < min && !g.eof
            })
            .unwrap();
        if g.job.map(|j| j.session) != Some(session) {
            None
        } else {
            Some(g.data.len())
        }
    }

    /// En fazla `out.len()` bayt okur. Oturum değiştiyse `None`.
    /// Akış bittiyse ve veri yoksa `Some(0)`.
    #[inline(never)]
    pub fn read(&self, session: u32, out: &mut [u8], timeout: Duration) -> Option<usize> {
        let g = self.inner.lock().unwrap();
        let (mut g, _) = self
            .cv
            .wait_timeout_while(g, timeout, |g| {
                g.job.map(|j| j.session) == Some(session) && g.data.is_empty() && !g.eof
            })
            .unwrap();
        if g.job.map(|j| j.session) != Some(session) {
            return None;
        }
        let n = out.len().min(g.data.len());
        let (a, b) = g.data.as_slices();
        if n <= a.len() {
            out[..n].copy_from_slice(&a[..n]);
        } else {
            out[..a.len()].copy_from_slice(a);
            out[a.len()..n].copy_from_slice(&b[..n - a.len()]);
        }
        g.data.drain(..n);
        self.cv.notify_all();
        Some(n)
    }

    pub fn is_eof(&self) -> bool {
        self.inner.lock().unwrap().eof
    }
}
