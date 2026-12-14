//! The screens of this computer.

use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromWindow, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    /// Windows' name for it (`\\.\DISPLAY1`): stays the same while it is connected.
    pub name: String,
    pub rect: RECT,
    pub primary: bool,
}

/// The whole screen this window is on.
pub fn under(window: HWND) -> RECT {
    let mut i = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { _ = GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut i) };
    i.rcMonitor
}

/// Primary first.
pub fn all() -> Vec<Monitor> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, p: LPARAM) -> BOOL {
        let mut i = MONITORINFOEXW::default();
        i.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        unsafe {
            if GetMonitorInfoW(m, &mut i as *mut _ as *mut MONITORINFO).as_bool() {
                let end = i.szDevice.iter().position(|&c| c == 0).unwrap_or(i.szDevice.len());
                (*(p.0 as *mut Vec<Monitor>)).push(Monitor {
                    name: String::from_utf16_lossy(&i.szDevice[..end]),
                    rect: i.monitorInfo.rcMonitor,
                    primary: i.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                });
            }
        }
        true.into()
    }
    let mut out: Vec<Monitor> = Vec::new();
    unsafe { _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut out as *mut _ as isize)) };
    out.sort_by_key(|m| !m.primary);
    if std::env::var_os("CORNISA_TEST_SPLIT").is_some() {
        split_first(&mut out);
    }
    out
}

/// Tests on a computer with one screen: pretend its halves are two.
fn split_first(all: &mut Vec<Monitor>) {
    if let Some(m) = all.first_mut() {
        let middle = (m.rect.left + m.rect.right) / 2;
        let right = RECT { left: middle, ..m.rect };
        m.rect.right = middle;
        all.insert(1, Monitor { name: "test".into(), rect: right, primary: false });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_do_not_overlap() {
        let rect = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
        let mut all = vec![Monitor { name: "a".into(), rect, primary: true }];
        split_first(&mut all);
        assert_eq!((all[0].rect.right, all[1].rect.left, all[1].rect.right), (1280, 1280, 2560));
        assert!(all[0].primary && !all[1].primary);
    }
}
