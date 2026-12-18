#![allow(dead_code)]
//! Çizgi simgeler: 24×24 birimlik bir ızgarada tanımlanır, istenen boyuta
//! ölçeklenip kenarları yumuşatılarak çizilir (tasarım taslağındaki SVG'lerin karşılığı).

use core::f32::consts::PI;

use crate::gfx;
use crate::lcd::Framebuffer;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Pan,
    Radio,
    Meter,
    Globe,
    Clock,
    Folder,
    Gear,
    Wifi,
    Key,
    Dx,
    Chip,
    Term,
    Ft8,
    Calc,
    Home,
    Music,
    File,
    Up,
    Sd,
    Note,
    Brush,
}

enum P {
    /// Doğru parçası
    L(f32, f32, f32, f32),
    /// Kırık çizgi
    Pl(&'static [(f32, f32)]),
    /// Çember
    C(f32, f32, f32),
    /// Yay: merkez, yarıçap, açılar (dikeyden saat yönüne, radyan)
    A(f32, f32, f32, f32, f32),
    /// Yuvarlak köşeli dikdörtgen: x, y, w, h, r
    R(f32, f32, f32, f32, f32),
    /// Dolu nokta
    D(f32, f32, f32),
    /// Kübik Bezier eğrisi
    Bz([(f32, f32); 4]),
}

use P::*;

fn parts(i: Icon) -> &'static [P] {
    match i {
        Icon::Pan => &[
            L(2.0, 19.0, 22.0, 19.0),
            Pl(&[(3.0, 17.0), (6.0, 13.0), (8.0, 15.0), (11.0, 7.0), (13.0, 13.0), (15.0, 10.0), (17.0, 14.0), (19.0, 13.0), (21.0, 17.0)]),
        ],
        Icon::Radio => &[
            R(3.0, 8.0, 18.0, 12.0, 2.0),
            L(7.0, 8.0, 16.0, 3.0),
            C(15.5, 14.0, 3.0),
            L(6.0, 12.0, 10.0, 12.0),
            L(6.0, 15.0, 10.0, 15.0),
        ],
        Icon::Meter => &[A(12.0, 17.0, 9.0, -PI / 2.0, PI / 2.0), L(12.0, 17.0, 16.0, 11.0), D(12.0, 17.0, 1.4)],
        Icon::Globe => &[
            C(12.0, 12.0, 9.0),
            L(3.0, 12.0, 21.0, 12.0),
            Bz([(12.0, 3.0), (15.0, 6.0), (15.0, 18.0), (12.0, 21.0)]),
            Bz([(12.0, 3.0), (9.0, 6.0), (9.0, 18.0), (12.0, 21.0)]),
        ],
        Icon::Clock => &[C(12.0, 12.0, 9.0), Pl(&[(12.0, 7.0), (12.0, 12.0), (15.0, 14.0)])],
        Icon::Folder => &[Pl(&[
            (3.0, 17.0), (3.0, 7.0), (3.6, 5.6), (5.0, 5.0), (9.0, 5.0), (11.0, 7.0), (19.0, 7.0), (20.4, 7.6),
            (21.0, 9.0), (21.0, 17.0), (20.4, 18.4), (19.0, 19.0), (5.0, 19.0), (3.6, 18.4), (3.0, 17.0),
        ])],
        Icon::Gear => &[
            C(12.0, 12.0, 3.0),
            L(12.0, 2.0, 12.0, 5.0),
            L(12.0, 19.0, 12.0, 22.0),
            L(2.0, 12.0, 5.0, 12.0),
            L(19.0, 12.0, 22.0, 12.0),
            L(4.9, 4.9, 7.0, 7.0),
            L(17.0, 17.0, 19.1, 19.1),
            L(4.9, 19.1, 7.0, 17.0),
            L(17.0, 7.0, 19.1, 4.9),
        ],
        Icon::Wifi => &[
            A(12.0, 20.18, 15.0, -0.73, 0.73),
            A(12.0, 19.64, 10.0, -0.775, 0.775),
            A(12.0, 19.57, 5.0, -0.775, 0.775),
            D(12.0, 19.0, 1.3),
        ],
        Icon::Key => &[
            L(4.0, 18.0, 20.0, 18.0),
            Pl(&[(6.0, 18.0), (6.0, 15.0), (18.0, 15.0), (18.0, 18.0)]),
            L(9.0, 15.0, 15.0, 7.0),
            C(15.5, 6.5, 1.5),
        ],
        Icon::Dx => &[
            L(12.0, 21.0, 12.0, 9.0),
            Pl(&[(8.0, 21.0), (12.0, 9.0), (16.0, 21.0)]),
            A(12.0, 10.9, 7.0, -0.795, 0.795),
            A(12.0, 10.85, 10.5, -0.796, 0.796),
        ],
        Icon::Chip => &[
            R(6.0, 6.0, 12.0, 12.0, 1.5),
            L(9.0, 2.0, 9.0, 6.0),
            L(15.0, 2.0, 15.0, 6.0),
            L(9.0, 18.0, 9.0, 22.0),
            L(15.0, 18.0, 15.0, 22.0),
            L(2.0, 9.0, 6.0, 9.0),
            L(2.0, 15.0, 6.0, 15.0),
            L(18.0, 9.0, 22.0, 9.0),
            L(18.0, 15.0, 22.0, 15.0),
        ],
        Icon::Term => &[R(3.0, 4.0, 18.0, 16.0, 2.0), Pl(&[(7.0, 9.0), (10.0, 12.0), (7.0, 15.0)]), L(12.0, 15.0, 17.0, 15.0)],
        Icon::Ft8 => &[
            R(3.0, 4.0, 18.0, 16.0, 2.0),
            L(6.0, 9.0, 10.0, 9.0),
            L(6.0, 13.0, 13.0, 13.0),
            L(6.0, 17.0, 11.0, 17.0),
            L(15.0, 9.0, 18.0, 9.0),
        ],
        Icon::Calc => &[
            R(5.0, 3.0, 14.0, 18.0, 2.0),
            L(8.0, 7.0, 16.0, 7.0),
            D(8.5, 12.0, 1.1),
            D(12.0, 12.0, 1.1),
            D(15.5, 12.0, 1.1),
            D(8.5, 16.0, 1.1),
            D(12.0, 16.0, 1.1),
            D(15.5, 16.0, 1.1),
        ],
        Icon::Home => &[Pl(&[(3.0, 11.0), (12.0, 4.0), (21.0, 11.0)]), Pl(&[(5.0, 10.0), (5.0, 20.0), (19.0, 20.0), (19.0, 10.0)])],
        Icon::Note => &[
            R(5.0, 3.0, 14.0, 18.0, 2.0),
            L(8.0, 8.0, 16.0, 8.0),
            L(8.0, 12.0, 16.0, 12.0),
            L(8.0, 16.0, 13.0, 16.0),
        ],
        Icon::Brush => &[
            Bz([(12.0, 3.0), (3.0, 3.0), (2.0, 13.0), (6.0, 18.0)]),
            Bz([(6.0, 18.0), (9.0, 22.0), (13.0, 20.0), (13.0, 17.0)]),
            Bz([(13.0, 17.0), (13.0, 14.0), (19.0, 15.0), (21.0, 11.0)]),
            Bz([(21.0, 11.0), (22.0, 6.0), (18.0, 3.0), (12.0, 3.0)]),
            D(8.0, 9.0, 1.4),
            D(12.0, 7.0, 1.4),
            D(16.0, 9.0, 1.4),
            D(8.0, 14.0, 1.4),
        ],
        Icon::Music => &[Pl(&[(9.0, 18.0), (9.0, 5.0), (20.0, 3.0), (20.0, 16.0)]), C(6.5, 18.0, 2.5), C(17.5, 16.0, 2.5)],
        Icon::File => &[
            Pl(&[(6.0, 3.0), (14.0, 3.0), (19.0, 8.0), (19.0, 21.0), (6.0, 21.0), (6.0, 3.0)]),
            Pl(&[(14.0, 3.0), (14.0, 8.0), (19.0, 8.0)]),
        ],
        Icon::Up => &[Pl(&[(6.0, 11.0), (12.0, 5.0), (18.0, 11.0)]), L(12.0, 5.0, 12.0, 19.0)],
        Icon::Sd => &[
            Pl(&[(6.0, 3.0), (15.0, 3.0), (19.0, 7.0), (19.0, 21.0), (6.0, 21.0), (6.0, 3.0)]),
            L(9.0, 3.0, 9.0, 7.0),
            L(12.0, 3.0, 12.0, 7.0),
            L(15.0, 4.0, 15.0, 7.0),
        ],
    }
}

/// Simgeyi (x, y) sol üst köşesine `size` piksel boyunda çizer
pub fn draw(fb: &mut Framebuffer, icon: Icon, x: i32, y: i32, size: i32, color: u16, stroke: f32) {
    let s = size as f32 / 24.0;
    let (ox, oy) = (x as f32, y as f32);
    let w = stroke * s;
    let pt = |px: f32, py: f32| (ox + px * s, oy + py * s);
    for p in parts(icon) {
        match *p {
            L(x0, y0, x1, y1) => {
                let (a, b) = (pt(x0, y0), pt(x1, y1));
                gfx::line_aa(fb, a.0, a.1, b.0, b.1, w, color);
            }
            Pl(pts) => polyline(fb, pts.iter().map(|&(a, b)| pt(a, b)), w, color),
            C(cx, cy, r) => {
                let c = pt(cx, cy);
                gfx::arc_aa(fb, c.0, c.1, r * s, w, -PI - 0.01, PI + 0.01, color);
            }
            A(cx, cy, r, a0, a1) => {
                let c = pt(cx, cy);
                gfx::arc_aa(fb, c.0, c.1, r * s, w, a0, a1, color);
                // Yay uçlarını yuvarla
                for a in [a0, a1] {
                    let (ex, ey) = (c.0 + r * s * a.sin(), c.1 - r * s * a.cos());
                    gfx::disc(fb, ex, ey, w / 2.0, color);
                }
            }
            R(rx, ry, rw, rh, rr) => {
                // Dört kenar ve dört köşe yayı
                let (x0, y0, x1, y1) = (rx, ry, rx + rw, ry + rh);
                for (a, b, c, d) in [
                    (x0 + rr, y0, x1 - rr, y0),
                    (x0 + rr, y1, x1 - rr, y1),
                    (x0, y0 + rr, x0, y1 - rr),
                    (x1, y0 + rr, x1, y1 - rr),
                ] {
                    let (p, q) = (pt(a, b), pt(c, d));
                    gfx::line_aa(fb, p.0, p.1, q.0, q.1, w, color);
                }
                for (cx, cy, a0, a1) in [
                    (x0 + rr, y0 + rr, -PI / 2.0, 0.0),
                    (x1 - rr, y0 + rr, 0.0, PI / 2.0),
                    (x1 - rr, y1 - rr, PI / 2.0, PI),
                    (x0 + rr, y1 - rr, -PI, -PI / 2.0),
                ] {
                    let c = pt(cx, cy);
                    gfx::arc_aa(fb, c.0, c.1, rr * s, w, a0 - 0.05, a1 + 0.05, color);
                }
            }
            D(cx, cy, r) => {
                let c = pt(cx, cy);
                gfx::disc(fb, c.0, c.1, r * s, color);
            }
            Bz(b) => {
                let n = 16;
                let it = (0..=n).map(|k| {
                    let t = k as f32 / n as f32;
                    let u = 1.0 - t;
                    let bx = u * u * u * b[0].0 + 3.0 * u * u * t * b[1].0 + 3.0 * u * t * t * b[2].0 + t * t * t * b[3].0;
                    let by = u * u * u * b[0].1 + 3.0 * u * u * t * b[1].1 + 3.0 * u * t * t * b[2].1 + t * t * t * b[3].1;
                    pt(bx, by)
                });
                polyline(fb, it, w, color);
            }
        }
    }
}

fn polyline(fb: &mut Framebuffer, pts: impl Iterator<Item = (f32, f32)>, w: f32, color: u16) {
    let mut prev: Option<(f32, f32)> = None;
    for p in pts {
        if let Some(q) = prev {
            gfx::line_aa(fb, q.0, q.1, p.0, p.1, w, color);
        }
        // Birleşim noktaları yuvarlak olsun (line_aa uçları zaten yuvarlak)
        prev = Some(p);
    }
}
