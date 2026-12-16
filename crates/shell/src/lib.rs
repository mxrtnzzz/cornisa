//! Everything the bar needs to know about the Windows shell. No drawing here.

pub mod appbar;
pub mod accent;
pub mod apps;
pub mod audio;
pub mod autostart;
pub mod battery;
pub mod bluetooth;
pub mod brightness;
pub mod clipboard;
pub mod drops;
pub mod games;
pub mod guard;
pub mod icons;
pub mod jump;
pub mod media;
pub mod monitors;
pub mod net;
pub mod notices;
pub mod notify;
pub mod start;
pub mod stats;
pub mod taskbar;
pub mod thumbs;
pub mod tray;
pub mod wallpaper;
pub mod bin;
pub mod weather;
pub mod wifi;
pub mod win_key;
pub mod windows_list;

use windows::Win32::Foundation::RECT;

pub fn intersects(a: &RECT, b: &RECT) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

pub fn covers(outer: &RECT, inner: &RECT) -> bool {
    outer.left <= inner.left && outer.top <= inner.top && outer.right >= inner.right && outer.bottom >= inner.bottom
}

/// BGRA, premultiplied, top-down.
#[derive(Clone, PartialEq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Pixels {
    /// Trim the empty margins, centre the rest in a square and shrink it to at most `side` px.
    /// Every source pixel counts in the average, so fine details survive the reduction.
    /// Small images keep their size: enlarging them here would only blur them.
    pub fn fit(&self, side: u32) -> Option<Pixels> {
        let (w, h) = (self.width as usize, self.height as usize);
        let (mut l, mut t, mut r, mut b) = (w, h, 0, 0);
        for (i, c) in self.data.as_chunks::<4>().0.iter().enumerate() {
            if c[3] > 8 {
                let (x, y) = (i % w, i / w);
                (l, t, r, b) = (l.min(x), t.min(y), r.max(x + 1), b.max(y + 1));
            }
        }
        if r <= l {
            return None;
        }
        let square = (r - l).max(b - t);
        let side = side.min(square as u32) as usize;
        // Top-left of the square in source pixels; it may start outside the image.
        let (ox, oy) = ((l + r) as f32 / 2.0 - square as f32 / 2.0, (t + b) as f32 / 2.0 - square as f32 / 2.0);
        let step = square as f32 / side as f32;

        // Source pixels, with their weights, covered by output pixel `i`.
        let cover = |i: usize, origin: f32, max: usize| -> Vec<(usize, f32)> {
            let (a, z) = (origin + i as f32 * step, origin + (i + 1) as f32 * step);
            (a.floor() as i32..z.ceil() as i32)
                .filter(|&s| s >= 0 && (s as usize) < max)
                .map(|s| (s as usize, (z.min(s as f32 + 1.0) - a.max(s as f32)) / step))
                .collect()
        };
        let cols: Vec<_> = (0..side).map(|x| cover(x, ox, w)).collect();
        let mut data = Vec::with_capacity(side * side * 4);
        for y in 0..side {
            let rows = cover(y, oy, h);
            for col in &cols {
                let mut sum = [0f32; 4];
                for &(sy, wy) in &rows {
                    for &(sx, wx) in col {
                        let i = (sy * w + sx) * 4;
                        for (acc, v) in sum.iter_mut().zip(&self.data[i..i + 4]) {
                            *acc += *v as f32 * wx * wy;
                        }
                    }
                }
                data.extend(sum.map(|v| v.round().min(255.0) as u8));
            }
        }
        Some(Pixels { width: side as u32, height: side as u32, data })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(size: u32, from: u32, to: u32) -> Pixels {
        let data = (0..size * size)
            .flat_map(|i| {
                let inside = (from..to).contains(&(i % size)) && (from..to).contains(&(i / size));
                [if inside { 255u8 } else { 0 }; 4]
            })
            .collect();
        Pixels { width: size, height: size, data }
    }

    #[test]
    fn margins_are_trimmed_and_solid_colour_survives() {
        let p = block(256, 64, 192).fit(70).unwrap();
        assert_eq!((p.width, p.height), (70, 70));
        assert!(p.data.iter().all(|&v| v == 255));
    }

    #[test]
    fn small_icons_are_not_enlarged_and_empty_ones_are_refused() {
        assert_eq!(block(256, 100, 132).fit(70).unwrap().width, 32);
        assert!(block(32, 0, 0).fit(70).is_none());
    }
}
