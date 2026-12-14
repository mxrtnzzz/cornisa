//! The refracting rim, ported from Luces (`ui/src/lib/glass.ts`): a displacement map computed
//! from the signed distance to a rounded rectangle. Near the border the backdrop is sampled from
//! further inside, following the slope of a convex edge; the centre is untouched.

/// Keeps the mapping monotonic: the rim never folds over itself.
const FOLD_SAFE: f32 = 0.9;

/// Width of the refracting rim, px. `scale` is the monitor's DPI scale.
pub fn bezel(w: f32, h: f32, radius: f32, scale: f32) -> f32 {
    radius.min(w.min(h) * 0.42).min(28.0 * scale).max(6.0)
}

/// Displacement amplitude for a rim of width `bezel` and a strength of 0..=1.
pub fn amplitude(bezel: f32, strength: f32) -> f32 {
    FOLD_SAFE * bezel * strength
}

/// BGRA map: R = x shift, G = y shift, 128 = none.
pub fn displacement_map(w: usize, h: usize, radius: f32, scale: f32) -> Vec<u8> {
    let (fw, fh) = (w as f32, h as f32);
    let r = radius.min(fw / 2.0).min(fh / 2.0);
    let b = bezel(fw, fh, r, scale);
    let (hx, hy) = (fw / 2.0 - r, fh / 2.0 - r);
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        let py = y as f32 + 0.5 - fh / 2.0;
        for x in 0..w {
            let px = x as f32 + 0.5 - fw / 2.0;
            let (qx, qy) = (px.abs() - hx, py.abs() - hy);
            let (dist, nx, ny) = if qx > 0.0 && qy > 0.0 {
                let len = qx.hypot(qy);
                (len - r, qx / len * px.signum(), qy / len * py.signum())
            } else if qx > qy {
                (qx - r, px.signum(), 0.0)
            } else {
                (qy - r, 0.0, py.signum())
            };
            let depth = -dist;
            let m = if (0.0..b).contains(&depth) { (1.0 - depth / b).powi(2) } else { 0.0 };
            let i = (y * w + x) * 4;
            out[i] = 128;
            out[i + 1] = (128.0 - ny * m * 127.0).round() as u8;
            out[i + 2] = (128.0 - nx * m * 127.0).round() as u8;
            out[i + 3] = 255;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(map: &[u8], w: usize, x: usize, y: usize) -> (u8, u8) {
        let i = (y * w + x) * 4;
        (map[i + 2], map[i + 1])
    }

    #[test]
    fn centre_is_untouched_and_edges_sample_inwards() {
        let (w, h) = (400, 60);
        let m = displacement_map(w, h, 30.0, 1.0);
        assert_eq!(at(&m, w, 200, 30), (128, 128));
        let (x, y) = at(&m, w, 200, 0);
        assert!(x == 128 && y > 200, "top edge must sample downwards, got {x},{y}");
        assert!(at(&m, w, 200, 59).1 < 56, "bottom edge must sample upwards");
        assert!(at(&m, w, 0, 30).0 > 200, "left edge must sample to the right");
    }

    #[test]
    fn mapping_never_folds() {
        // Sample position = depth + D(depth) must grow with depth, even at full strength.
        let b = 24.0;
        let a = amplitude(b, 1.0) / 2.0;
        let pos = |d: f32| d + a * (1.0 - d / b).powi(2);
        assert!((0..23).all(|i| pos(i as f32 + 1.0) > pos(i as f32)));
    }
}
