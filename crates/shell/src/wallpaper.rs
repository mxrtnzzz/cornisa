//! The part of the desktop wallpaper that lies behind the bar. Reading the image file gives the
//! glass something to refract without ever capturing the screen.

use crate::windows_list::process_id;
use crate::Pixels;
use windows::core::{w, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, GENERIC_READ, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Where an image of `img` px lands on a screen rect, for each wallpaper mode.
pub fn placement(img: (u32, u32), screen: RECT, pos: DESKTOP_WALLPAPER_POSITION) -> RECT {
    let (iw, ih) = (img.0 as f64, img.1 as f64);
    let (sw, sh) = ((screen.right - screen.left) as f64, (screen.bottom - screen.top) as f64);
    let (w, h) = match pos {
        DWPOS_STRETCH => (sw, sh),
        DWPOS_FIT => {
            let k = (sw / iw).min(sh / ih);
            (iw * k, ih * k)
        }
        DWPOS_CENTER | DWPOS_TILE => (iw, ih),
        _ => {
            let k = (sw / iw).max(sh / ih);
            (iw * k, ih * k)
        }
    };
    let left = screen.left + ((sw - w) / 2.0).round() as i32;
    let top = screen.top + ((sh - h) / 2.0).round() as i32;
    RECT { left, top, right: left + w.round() as i32, bottom: top + h.round() as i32 }
}

/// Wallpaper pixels behind `area` (screen px). `None` when there is no readable picture.
pub fn behind(area: RECT, monitor: RECT) -> Option<Pixels> {
    unsafe {
        let dw: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL).ok()?;
        let pos = dw.GetPosition().unwrap_or(DWPOS_FILL);
        let bg = dw.GetBackgroundColor().unwrap_or(COLORREF(0)).0;
        let mut path = String::new();
        for i in 0..dw.GetMonitorDevicePathCount().ok()? {
            let Ok(id) = dw.GetMonitorDevicePathAt(i) else { continue };
            if dw.GetMonitorRECT(PCWSTR(id.0)).is_ok_and(|r| r == monitor) {
                if let Ok(p) = dw.GetWallpaper(PCWSTR(id.0)) {
                    path = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                }
            }
            CoTaskMemFree(Some(id.0 as *const _));
        }
        if path.is_empty() {
            return None;
        }
        let screen = if pos == DWPOS_SPAN { virtual_screen() } else { monitor };
        decode(&path, area, screen, pos, bg).ok()
    }
}


/// What the wallpaper is now: its file on every screen, with the file's size and time, and how it is placed. Changes
/// when the picture does, even when nobody announces it (some programs change the wallpaper without telling anyone).
pub fn fingerprint() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    unsafe {
        let Ok(dw) = CoCreateInstance::<_, IDesktopWallpaper>(&DesktopWallpaper, None, CLSCTX_ALL) else { return 0 };
        dw.GetPosition().map(|p| p.0).unwrap_or(-1).hash(&mut h);
        dw.GetBackgroundColor().map(|c| c.0).unwrap_or(0).hash(&mut h);
        for i in 0..dw.GetMonitorDevicePathCount().unwrap_or(0) {
            let Ok(id) = dw.GetMonitorDevicePathAt(i) else { continue };
            if let Ok(p) = dw.GetWallpaper(PCWSTR(id.0)) {
                let path = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as *const _));
                if let Ok(m) = std::fs::metadata(&path) {
                    (m.len(), m.modified().ok()).hash(&mut h);
                }
                path.hash(&mut h);
            }
            CoTaskMemFree(Some(id.0 as *const _));
        }
    }
    h.finish()
}
fn virtual_screen() -> RECT {
    unsafe {
        let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        RECT {
            left: x,
            top: y,
            right: x + GetSystemMetrics(SM_CXVIRTUALSCREEN),
            bottom: y + GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    }
}

unsafe fn decode(
    path: &str,
    area: RECT,
    screen: RECT,
    pos: DESKTOP_WALLPAPER_POSITION,
    bg: u32,
) -> windows::core::Result<Pixels> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let dec =
            wic.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = dec.GetFrame(0)?;
        let (mut iw, mut ih) = (0, 0);
        frame.GetSize(&mut iw, &mut ih)?;
        let at = placement((iw, ih), screen, pos);

        let (w, h) = ((area.right - area.left) as usize, (area.bottom - area.top) as usize);
        // COLORREF is 0x00BBGGRR.
        let solid = [(bg >> 16) as u8, (bg >> 8) as u8, bg as u8, 255];
        let mut data: Vec<u8> = solid.iter().copied().cycle().take(w * h * 4).collect();

        let hit = RECT {
            left: area.left.max(at.left),
            top: area.top.max(at.top),
            right: area.right.min(at.right),
            bottom: area.bottom.min(at.bottom),
        };
        if hit.left < hit.right && hit.top < hit.bottom {
            let scaler = wic.CreateBitmapScaler()?;
            let (dw, dh) = ((at.right - at.left) as u32, (at.bottom - at.top) as u32);
            scaler.Initialize(&frame, dw, dh, WICBitmapInterpolationModeFant)?;
            let conv = wic.CreateFormatConverter()?;
            let fmt = &GUID_WICPixelFormat32bppPBGRA;
            conv.Initialize(&scaler, fmt, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            let (cw, ch) = ((hit.right - hit.left) as usize, (hit.bottom - hit.top) as usize);
            let src = WICRect {
                X: hit.left - at.left,
                Y: hit.top - at.top,
                Width: cw as i32,
                Height: ch as i32,
            };
            let mut buf = vec![0u8; cw * ch * 4];
            conv.CopyPixels(&src, (cw * 4) as u32, &mut buf)?;
            let (ox, oy) = ((hit.left - area.left) as usize, (hit.top - area.top) as usize);
            for y in 0..ch {
                let d = ((oy + y) * w + ox) * 4;
                data[d..d + cw * 4].copy_from_slice(&buf[y * cw * 4..(y + 1) * cw * 4]);
            }
        }
        Ok(Pixels { width: w as u32, height: h as u32, data })
    }
}

/// Is another program (Wallpaper Engine, Lively...) drawing the desktop? Such programs put their
/// window inside the desktop's, where otherwise only Explorer has windows.
pub fn is_animated() -> bool {
    // Lets the tests see the other kind of glass on a computer with such a program.
    if std::env::var_os("CORNISA_TEST").is_some_and(|v| v == "still") {
        return false;
    }
    struct Search {
        explorer: u32,
        found: bool,
    }
    unsafe extern "system" fn child(h: HWND, p: LPARAM) -> BOOL {
        let s = unsafe { &mut *(p.0 as *mut Search) };
        if unsafe { IsWindowVisible(h).as_bool() } && process_id(h) != s.explorer {
            s.found = true;
        }
        (!s.found).into()
    }
    unsafe {
        let Ok(progman) = FindWindowW(w!("Progman"), None) else { return false };
        let mut s = Search { explorer: process_id(progman), found: false };
        let p = LPARAM(&mut s as *mut _ as isize);
        let _ = EnumChildWindows(Some(progman), Some(child), p);
        let mut worker = HWND::default();
        while let Ok(next) = FindWindowExW(None, Some(worker), w!("WorkerW"), None) {
            if next.is_invalid() || s.found {
                break;
            }
            worker = next;
            let _ = EnumChildWindows(Some(worker), Some(child), p);
        }
        s.found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: RECT = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };

    #[test]
    fn fill_covers_the_screen_and_fit_stays_inside() {
        let fill = placement((1000, 1000), SCREEN, DWPOS_FILL);
        assert!(crate::covers(&fill, &SCREEN));
        let fit = placement((1000, 1000), SCREEN, DWPOS_FIT);
        assert!(crate::covers(&SCREEN, &fit));
        assert_eq!(fit.bottom - fit.top, 1440);
    }

    #[test]
    fn centre_keeps_the_size_on_offset_monitors() {
        let m = RECT { left: 2560, top: 100, right: 4480, bottom: 1180 };
        let r = placement((800, 600), m, DWPOS_CENTER);
        assert_eq!((r.right - r.left, r.bottom - r.top), (800, 600));
        assert_eq!(r.left, 2560 + 560);
    }
}

#[cfg(test)]
mod here {
    use super::*;

    #[test]
    #[ignore = "reads this computer's wallpaper"]
    fn the_wallpaper_here_is_read() {
        unsafe { _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
        let m = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
        let t = std::time::Instant::now();
        let p = behind(RECT { left: 40, top: 40, right: 400, bottom: 200 }, m);
        let p = p.expect("no wallpaper read");
        let n = (p.width * p.height) as u64;
        let sum = p.data.chunks(4).fold([0u64; 4], |mut s, c| { for i in 0..4 { s[i] += c[i] as u64 } s });
        println!("{}x{} average bgra {:?} in {:?}", p.width, p.height, sum.map(|v| v / n), t.elapsed());
    }
}
