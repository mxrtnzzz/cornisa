//! The bar's side of the guardian: start it, talk to it, and notice if it goes away.

use crate::app::WM_GUARDIAN_GONE;
use cornisa_shell::guard::WM_SET_MODE;
use cornisa_shell::taskbar::Mode;
use cornisa_shell::windows_list::{hwnd, process_id};
use std::ffi::c_void;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, WPARAM};
use windows::Win32::System::Threading::{
    OpenProcess, RegisterWaitForSingleObject, UnregisterWaitEx, INFINITE, PROCESS_SYNCHRONIZE, WT_EXECUTEONLYONCE,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

const MAX_RESTARTS: u32 = 3;

pub struct Guardian {
    bar: HWND,
    window: Option<HWND>,
    /// The wait on its process, and the process itself.
    watch: Option<(HANDLE, HANDLE)>,
    restarts: u32,
}

/// Runs on a system thread when the guardian's process ends.
unsafe extern "system" fn gone(bar: *mut c_void, _: bool) {
    unsafe { _ = PostMessageW(Some(HWND(bar)), WM_GUARDIAN_GONE, WPARAM(0), LPARAM(0)) };
}

impl Guardian {
    pub fn new(bar: HWND) -> Self {
        Self { bar, window: None, watch: None, restarts: 0 }
    }

    /// It answers with `WM_HELLO`. Until then, the Windows taskbar is not touched.
    pub fn start(&self) {
        let args = ["--detach".to_owned(), std::process::id().to_string(), (self.bar.0 as isize).to_string()];
        let started = std::env::current_exe()
            .and_then(|exe| std::process::Command::new(exe.with_file_name("cornisa-guardian.exe")).args(args).spawn());
        if let Err(e) = started {
            cornisa_config::note!("cornisa: no guardian, the Windows taskbar stays visible: {e}");
        }
    }

    pub fn restart(&mut self) {
        self.forget();
        if self.restarts < MAX_RESTARTS {
            self.restarts += 1;
            self.start();
        }
    }

    pub fn connected(&mut self, window: isize) {
        self.forget();
        let window = hwnd(window);
        unsafe {
            let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, process_id(window)) else { return };
            let mut wait = HANDLE::default();
            let bar = Some(self.bar.0 as *const c_void);
            if RegisterWaitForSingleObject(&mut wait, process, Some(gone), bar, INFINITE, WT_EXECUTEONLYONCE).is_err() {
                let _ = CloseHandle(process);
                return;
            }
            self.watch = Some((wait, process));
        }
        self.window = Some(window);
    }

    /// `all`: there is a bar on every screen.
    pub fn set_mode(&self, mode: Mode, all: bool) {
        if let Some(w) = self.window {
            unsafe { _ = PostMessageW(Some(w), WM_SET_MODE, WPARAM(mode as usize), LPARAM(all as isize)) };
        }
    }

    fn forget(&mut self) {
        self.window = None;
        if let Some((wait, process)) = self.watch.take() {
            unsafe {
                // Waits for a callback in progress, so none can run after this.
                let _ = UnregisterWaitEx(wait, Some(INVALID_HANDLE_VALUE));
                let _ = CloseHandle(process);
            }
        }
    }
}

impl Drop for Guardian {
    fn drop(&mut self) {
        self.forget();
    }
}
