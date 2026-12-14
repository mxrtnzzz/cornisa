//! Windows that want to hear about a change: one bar per monitor.

use crate::windows_list::hwnd;
use std::sync::Mutex;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, PostMessageW};

pub struct Listeners(Mutex<Vec<(isize, u32)>>);

impl Listeners {
    pub const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    pub fn add(&self, window: HWND, message: u32) {
        let mut all = self.0.lock().unwrap();
        // Bars come and go with their monitors.
        all.retain(|(w, _)| unsafe { IsWindow(Some(hwnd(*w))).as_bool() });
        all.push((window.0 as isize, message));
    }

    /// Post each listener its message, with `what` in wParam.
    pub fn tell(&self, what: usize) {
        for (w, m) in self.0.lock().unwrap().iter() {
            unsafe { _ = PostMessageW(Some(hwnd(*w)), *m, WPARAM(what), LPARAM(0)) };
        }
    }
}

impl Default for Listeners {
    fn default() -> Self {
        Self::new()
    }
}
