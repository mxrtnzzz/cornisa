//! Application icons, from the best source available.

use crate::windows_list::hwnd;
use crate::Pixels;
use std::ffi::c_void;
use windows::core::HSTRING;
use windows::Win32::Foundation::{HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Largest size the shell offers.
const JUMBO: i32 = 256;

/// Square icon of at most `side` physical pixels, reduced from the best picture available: the
/// application's own, else the one of its window.
pub fn load(target: Option<&str>, window: Option<isize>, side: u32) -> Option<Pixels> {
    target.and_then(|t| shell_image(t, JUMBO).filter(|p| !is_framed(p)).or_else(|| shell_image(t, 48))).or_else(|| window_icon(hwnd(window?)))?.fit(side)
}

/// When a program only has small icons, Windows answers a big request with one of them in the middle
/// of an empty square with a thin frame.
fn is_framed(p: &Pixels) -> bool {
    let (w, h) = (p.width as usize, p.height as usize);
    if w < 128 || h < 128 {
        return false;
    }
    let solid = |x: usize, y: usize| p.data[(y * w + x) * 4 + 3] > 8;
    let (mut l, mut t, mut r, mut b) = (w, h, 0, 0);
    for i in (0..w * h).filter(|i| solid(i % w, i / w)) {
        (l, t, r, b) = (l.min(i % w), t.min(i / w), r.max(i % w), b.max(i / w));
    }
    if r < l + 100 || b < t + 100 {
        return false;
    }
    // How much of a square `d` px inside the outline is painted: all of the outer line and nothing
    // a little further in.
    let painted = |d: usize| {
        let (l, t, r, b) = (l + d, t + d, r - d, b - d);
        let n = (l..=r).filter(|&x| solid(x, t)).count() + (l..=r).filter(|&x| solid(x, b)).count()
            + (t..=b).filter(|&y| solid(l, y)).count() + (t..=b).filter(|&y| solid(r, y)).count();
        n as f32 / (2 * (r - l + b - t + 2)) as f32
    };
    painted(0) > 0.9 && painted(12) < 0.05
}

fn shell_image(path: &str, size: i32) -> Option<Pixels> {
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let bmp = item.GetImage(SIZE { cx: size, cy: size }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK).ok()?;
        let px = bitmap_pixels(bmp);
        let _ = DeleteObject(bmp.into());
        px
    }
}

fn window_icon(h: HWND) -> Option<Pixels> {
    unsafe {
        let mut res = 0usize;
        // A hung window must not hang the bar.
        SendMessageTimeoutW(h, WM_GETICON, WPARAM(ICON_BIG as usize), LPARAM(0), SMTO_ABORTIFHUNG, 80, Some(&mut res));
        if res == 0 {
            res = GetClassLongPtrW(h, GCLP_HICON);
        }
        if res == 0 {
            return None;
        }
        icon_pixels(res as isize)
    }
}

/// Copy of an icon. It stays its owner's: only the bitmaps we get copies of are destroyed here.
pub fn icon_pixels(icon: isize) -> Option<Pixels> {
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(HICON(icon as *mut c_void), &mut info).ok()?;
        let colour = if info.hbmColor.is_invalid() { None } else { bitmap_pixels(info.hbmColor) };
        let mask = bitmap_pixels(info.hbmMask);
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
        let mut px = colour?;
        if px.data.iter().skip(3).step_by(4).all(|&a| a == 0) {
            // Old icons keep their transparency in the mask: white there means see-through.
            let mask = mask.filter(|m| m.data.len() == px.data.len())?;
            for (c, m) in px.data.as_chunks_mut::<4>().0.iter_mut().zip(mask.data.as_chunks::<4>().0) {
                c[3] = 255 - m[0];
            }
        }
        for c in px.data.as_chunks_mut::<4>().0 {
            let a = c[3] as u32;
            for v in &mut c[..3] {
                *v = (*v as u32 * a / 255) as u8;
            }
        }
        Some(px)
    }
}

/// 32-bit top-down copy of a bitmap. Shell images are already premultiplied.
unsafe fn bitmap_pixels(bmp: HBITMAP) -> Option<Pixels> {
    unsafe {
        let mut b = BITMAP::default();
        if GetObjectW(bmp.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut b as *mut _ as *mut c_void)) == 0 {
            return None;
        }
        let (w, h) = (b.bmWidth, b.bmHeight.abs());
        if w <= 0 || h <= 0 || w > 1024 || h > 1024 {
            return None;
        }
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut data = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let n = GetDIBits(dc, bmp, 0, h as u32, Some(data.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        (n != 0).then_some(Pixels { width: w as u32, height: h as u32, data })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(paint: impl Fn(usize, usize) -> bool) -> Pixels {
        let data = (0..256 * 256).flat_map(|i| [if paint(i % 256, i / 256) { 255u8 } else { 0 }; 4]).collect();
        Pixels { width: 256, height: 256, data }
    }

    #[test]
    fn only_small_icons_in_a_frame_are_rejected() {
        let edge = |x: usize, y: usize| x == 0 || y == 0 || x == 255 || y == 255;
        let small = |x: usize, y: usize| (112..144).contains(&x) && (112..144).contains(&y);
        assert!(is_framed(&picture(|x, y| edge(x, y) || small(x, y))));
        assert!(!is_framed(&picture(|_, _| true)));
        assert!(!is_framed(&picture(|x, y| (x as f32 - 128.0).hypot(y as f32 - 128.0) < 120.0)));
    }
}
