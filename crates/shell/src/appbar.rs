//! Reserves the bar's strip of the screen through the documented AppBar API, so maximized
//! windows stop above it.

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::UI::Shell::*;

pub struct AppBar {
    hwnd: HWND,
}

fn data(hwnd: HWND) -> APPBARDATA {
    APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: hwnd, ..Default::default() }
}

/// Windows hands these requests to the topmost window of the taskbar's class, which is our own tray
/// window. From our own process they carry a plain pointer that Explorer cannot read, so that
/// window steps aside meanwhile.
unsafe fn message(what: u32, d: &mut APPBARDATA) -> usize {
    crate::tray::aside(|| unsafe { SHAppBarMessage(what, d) })
}

impl AppBar {
    /// The shell sends `callback` (ABN_*) to `hwnd`.
    pub fn register(hwnd: HWND, callback: u32) -> Option<Self> {
        let mut d = data(hwnd);
        d.uCallbackMessage = callback;
        (unsafe { message(ABM_NEW, &mut d) } != 0).then_some(Self { hwnd })
    }

    /// Keep `thickness` px free at the very bottom of `monitor`, counting the strip that the hidden
    /// Windows taskbar still reserves. Returns that area. 0 gives our part back.
    pub fn reserve_over_taskbar(&self, monitor: RECT, thickness: i32) -> RECT {
        let mut d = data(self.hwnd);
        d.uEdge = ABE_BOTTOM;
        d.rc = RECT { top: monitor.bottom - thickness.max(1), ..monitor };
        unsafe {
            message(ABM_QUERYPOS, &mut d);
            let taken = monitor.bottom - d.rc.bottom;
            d.rc.top = d.rc.bottom - (thickness - taken).max(0);
            message(ABM_SETPOS, &mut d);
        }
        RECT { top: monitor.bottom - thickness, ..monitor }
    }

    /// Reserve `thickness` px at the bottom of `monitor`, above the bars already there.
    pub fn reserve_bottom(&self, monitor: RECT, thickness: i32) -> RECT {
        let mut d = data(self.hwnd);
        d.uEdge = ABE_BOTTOM;
        d.rc = RECT { top: monitor.bottom - thickness, ..monitor };
        unsafe {
            message(ABM_QUERYPOS, &mut d);
            d.rc.top = d.rc.bottom - thickness;
            message(ABM_SETPOS, &mut d);
        }
        d.rc
    }

    /// Reserve `thickness` px at the top of `monitor`, below the bars already there.
    pub fn reserve_top(&self, monitor: RECT, thickness: i32) -> RECT {
        let mut d = data(self.hwnd);
        d.uEdge = ABE_TOP;
        d.rc = RECT { bottom: monitor.top + thickness.max(1), ..monitor };
        unsafe {
            message(ABM_QUERYPOS, &mut d);
            d.rc.bottom = d.rc.top + thickness;
            message(ABM_SETPOS, &mut d);
        }
        d.rc
    }

    pub fn position_changed(&self) {
        let mut d = data(self.hwnd);
        d.lParam = LPARAM(0);
        unsafe { message(ABM_WINDOWPOSCHANGED, &mut d) };
    }
}

impl Drop for AppBar {
    fn drop(&mut self) {
        unsafe { message(ABM_REMOVE, &mut data(self.hwnd)) };
    }
}
