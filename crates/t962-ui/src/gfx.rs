use core::convert::Infallible;
use core::fmt::Display;
use embedded_graphics_core::{pixelcolor::BinaryColor, prelude::*};
use u8g2_fonts::{FontRenderer, fonts::*, types::*};

pub const W: i32 = 128;
pub const H: i32 = 64;
pub type Pages = [[u8; 128]; 8];

/// Frame buffer in the display's own layout. A set bit is a lit pixel.
pub struct Fb {
    pub px: Pages,
}

/// How far text reaches from its left edge.
pub fn width(f: &FontRenderer, s: impl Display) -> i32 {
    f.get_rendered_dimensions(format_args!("{s}"), Point::zero(), VerticalPosition::Baseline)
        .ok()
        .and_then(|d| d.bounding_box)
        .map_or(0, |b| b.top_left.x + b.size.width as i32)
}

impl OriginDimensions for Fb {
    fn size(&self) -> Size {
        Size::new(W as u32, H as u32)
    }
}

impl DrawTarget for Fb {
    type Color = BinaryColor;
    type Error = Infallible;
    fn draw_iter<I: IntoIterator<Item = Pixel<BinaryColor>>>(
        &mut self,
        px: I,
    ) -> Result<(), Infallible> {
        for Pixel(p, c) in px {
            self.set(p.x, p.y, c == BinaryColor::On)
        }
        Ok(())
    }
}

const BAYER: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

const SIN: [i8; 65] = [
    0, 3, 6, 9, 12, 16, 19, 22, 25, 28, 31, 34, 37, 40, 43, 46, 49, 51, 54, 57, 60, 63, 65, 68, 71,
    73, 76, 78, 81, 83, 85, 88, 90, 92, 94, 96, 98, 100, 102, 104, 106, 107, 109, 111, 112, 113,
    115, 116, 117, 118, 120, 121, 122, 122, 123, 124, 125, 125, 126, 126, 126, 127, 127, 127, 127,
];

/// Sine of `a`/256 of a turn, scaled to 127.
pub fn sin(a: i32) -> i32 {
    let a = a & 255;
    let q = (a & 127) as usize;
    let v = SIN[if q > 64 { 128 - q } else { q }] as i32;
    if a > 127 { -v } else { v }
}

pub fn cos(a: i32) -> i32 {
    sin(a + 64)
}

pub fn hash(n: u32) -> u32 {
    let n = n.wrapping_mul(0x9E37_79B1);
    let n = (n ^ (n >> 15)).wrapping_mul(0x85EB_CA77);
    n ^ (n >> 13)
}

pub static SMALL: FontRenderer = FontRenderer::new::<u8g2_font_haxrcorp4089_tr>();
pub static BOLD: FontRenderer = FontRenderer::new::<u8g2_font_helvB08_tr>();
pub static TITLE: FontRenderer = FontRenderer::new::<u8g2_font_helvB14_tr>();
pub static NUM18: FontRenderer = FontRenderer::new::<u8g2_font_logisoso18_tn>();
pub static NUM24: FontRenderer = FontRenderer::new::<u8g2_font_logisoso24_tn>();
pub static MONO: FontRenderer = FontRenderer::new::<u8g2_font_t0_12b_tr>();
pub static TINY: FontRenderer = FontRenderer::new::<u8g2_font_6x10_tr>();
pub static CODE: FontRenderer = FontRenderer::new::<u8g2_font_9x15B_tr>();
pub static NUM32: FontRenderer = FontRenderer::new::<u8g2_font_logisoso32_tn>();

#[derive(Clone, Copy)]
pub enum Align {
    Left,
    Center,
    Right,
}

impl Fb {
    pub const fn new() -> Self {
        Fb { px: [[0; 128]; 8] }
    }

    pub fn clear(&mut self) {
        self.px = [[0; 128]; 8];
    }

    #[inline]
    pub fn set(&mut self, x: i32, y: i32, on: bool) {
        if (x as u32) < W as u32 && (y as u32) < H as u32 {
            let b = &mut self.px[y as usize >> 3][x as usize];
            let m = 1 << (y & 7);
            if on { *b |= m } else { *b &= !m }
        }
    }

    pub fn flip(&mut self, x: i32, y: i32) {
        if (x as u32) < W as u32 && (y as u32) < H as u32 {
            self.px[y as usize >> 3][x as usize] ^= 1 << (y & 7);
        }
    }

    /// Writes a pixel lit in proportion to `level`, 0 to 64.
    #[inline]
    pub fn shade(&mut self, x: i32, y: i32, level: i32) {
        self.set(
            x,
            y,
            level > BAYER[(y & 7) as usize][(x & 7) as usize] as i32,
        );
    }

    /// Like `shade`, but only ever adds light.
    #[inline]
    pub fn glow(&mut self, x: i32, y: i32, level: i32) {
        if level > BAYER[(y & 7) as usize][(x & 7) as usize] as i32 {
            self.set(x, y, true)
        }
    }

    pub fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, on: bool) {
        for yy in y..y + h {
            for xx in x..x + w {
                self.set(xx, yy, on)
            }
        }
    }

    pub fn pill(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.rect(x + 1, y, w - 2, h, true);
        self.rect(x, y + 1, w, h - 2, true);
    }

    pub fn disc(&mut self, cx: i32, cy: i32, r: i32, on: bool) {
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy <= r * r + r {
                    self.set(cx + dx, cy + dy, on)
                }
            }
        }
    }

    pub fn line(&mut self, mut x: i32, mut y: i32, x1: i32, y1: i32, on: bool) {
        let (dx, dy) = ((x1 - x).abs(), -(y1 - y).abs());
        let (sx, sy) = ((x1 - x).signum(), (y1 - y).signum());
        let mut e = dx + dy;
        loop {
            self.set(x, y, on);
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * e;
            if e2 >= dy {
                e += dy;
                x += sx;
            }
            if e2 <= dx {
                e += dx;
                y += sy;
            }
        }
    }

    /// Draws text and returns the x just past it.
    pub fn text(
        &mut self,
        f: &FontRenderer,
        s: impl Display,
        x: i32,
        y: i32,
        a: Align,
        on: bool,
    ) -> i32 {
        let h = match a {
            Align::Left => HorizontalAlignment::Left,
            Align::Center => HorizontalAlignment::Center,
            Align::Right => HorizontalAlignment::Right,
        };
        let c = FontColor::Transparent(if on {
            BinaryColor::On
        } else {
            BinaryColor::Off
        });
        match f.render_aligned(
            format_args!("{s}"),
            Point::new(x, y),
            VerticalPosition::Baseline,
            h,
            c,
            self,
        ) {
            Ok(Some(b)) => b.top_left.x + b.size.width as i32,
            _ => x,
        }
    }

    /// Lit text with a dark outline, readable over any artwork.
    pub fn label(&mut self, f: &FontRenderer, s: impl Display, x: i32, y: i32, a: Align) -> i32 {
        let mut mask = Fb::new();
        let end = mask.text(f, s, x, y, a, true);
        self.stamp(&mask);
        end
    }

    /// Number followed by a drawn degree ring and the unit.
    pub fn degrees(&mut self, f: &FontRenderer, n: i32, unit: char, x: i32, y: i32, top: i32) {
        let big = y - top > 20;
        let mut mask = Fb::new();
        let e = mask.text(f, n, x, y, Align::Left, true);
        let (r, cx) = if big { (3, e + 5) } else { (2, e + 3) };
        mask.disc(cx, top + r, r, true);
        mask.disc(cx, top + r, r - if big { 2 } else { 1 }, false);
        let font = if big { &BOLD } else { &SMALL };
        mask.text(font, unit, cx + r + 2, top + if big { 9 } else { 7 }, Align::Left, true);
        self.stamp(&mask);
    }

    /// Lights the pixels of `mask` and darkens a two-pixel border around them.
    pub fn stamp(&mut self, mask: &Fb) {
        let halo = mask.grown().grown();
        for ((d, m), h) in self.px.iter_mut().zip(&mask.px).zip(&halo.px) {
            for x in 0..128 {
                d[x] = d[x] & !h[x] | m[x]
            }
        }
    }

    fn grown(&self) -> Fb {
        let mut out = Fb::new();
        for p in 0..8 {
            for x in 0..128 {
                let c = self.px[p][x];
                let up = if p > 0 { self.px[p - 1][x] >> 7 } else { 0 };
                let down = if p < 7 { self.px[p + 1][x] << 7 } else { 0 };
                let side = if x > 0 { self.px[p][x - 1] } else { 0 }
                    | if x < 127 { self.px[p][x + 1] } else { 0 };
                out.px[p][x] = c | c << 1 | c >> 1 | up | down | side;
            }
        }
        out
    }

    /// Replaces this frame with `from` wherever the dissolve has not reached yet. `k` runs 0 to 64.
    pub fn dissolve(&mut self, from: &Pages, k: i32) {
        let mut keep = [0u8; 8];
        for (x, m) in keep.iter_mut().enumerate() {
            for (y, row) in BAYER.iter().enumerate() {
                if row[x] as i32 >= k {
                    *m |= 1 << y
                }
            }
        }
        for (r, f) in self.px.iter_mut().zip(from) {
            for (x, (b, o)) in r.iter_mut().zip(f).enumerate() {
                let m = keep[x & 7];
                *b = *b & !m | o & m;
            }
        }
    }
}
