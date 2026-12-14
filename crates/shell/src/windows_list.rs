//! Open application windows, with the same rules as Alt+Tab.

use std::ffi::c_void;
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT};
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Debug)]
pub struct AppWindow {
    pub hwnd: isize,
    pub title: String,
    pub minimized: bool,
    /// Visible frame, without the invisible resize borders.
    pub rect: RECT,
}

pub fn hwnd(h: isize) -> HWND {
    HWND(h as *mut c_void)
}

pub fn title(h: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetWindowTextW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn class(h: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn process_id(h: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

pub fn exe_path(pid: u32) -> Option<String> {
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let r = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        r.ok()?;
        Some(String::from_utf16_lossy(&buf[..n as usize]))
    }
}

/// The application a process belongs to, when it was installed as a package (from the Store, mostly).
pub fn package_app(pid: u32) -> Option<String> {
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 256];
        let mut n = buf.len() as u32;
        let r = GetApplicationUserModelId(p, &mut n, Some(PWSTR(buf.as_mut_ptr())));
        let _ = CloseHandle(p);
        (r.is_ok() && n > 1).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]))
    }
}

/// Hidden by DWM: other virtual desktops and suspended Store apps.
fn cloaked(h: HWND) -> bool {
    let mut v = 0u32;
    unsafe { DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut v as *mut _ as *mut c_void, 4).is_ok() && v != 0 }
}

pub fn frame(h: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        let size = std::mem::size_of::<RECT>() as u32;
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut c_void, size).is_err() {
            let _ = GetWindowRect(h, &mut r);
        }
    }
    r
}

/// Does this window belong on a taskbar?
fn is_app_window(h: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(h).as_bool() || GetWindowTextLengthW(h) == 0 {
            return false;
        }
        let ex = WINDOW_EX_STYLE(GetWindowLongPtrW(h, GWL_EXSTYLE) as u32);
        let forced = ex.contains(WS_EX_APPWINDOW);
        let owned = GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid());
        if !forced && (ex.contains(WS_EX_TOOLWINDOW) || ex.contains(WS_EX_NOACTIVATE) || owned) {
            return false;
        }
        !cloaked(h) && class(h) != "Progman"
    }
}

/// Topmost first.
pub fn list() -> Vec<AppWindow> {
    unsafe extern "system" fn each(h: HWND, p: LPARAM) -> BOOL {
        let out = unsafe { &mut *(p.0 as *mut Vec<AppWindow>) };
        if is_app_window(h) {
            let minimized = unsafe { IsIconic(h).as_bool() };
            out.push(AppWindow { hwnd: h.0 as isize, title: title(h), minimized, rect: frame(h) });
        }
        true.into()
    }
    let mut out: Vec<AppWindow> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

/// Bring a window forward, or minimize it when it is already the active one.
pub fn activate_or_minimize(h: isize, is_active: bool) {
    let h = hwnd(h);
    unsafe {
        if is_active && !IsIconic(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_MINIMIZE);
            return;
        }
        if IsIconic(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
        }
        let _ = SetForegroundWindow(GetLastActivePopup(h));
    }
}

/// Put a window of ours in front and give it the keyboard. A game in full screen only lets go of the
/// screen when another window really takes its place, and Windows may refuse that to a program that
/// did not receive the last key or click. An empty input of our own makes it the one that did.
pub fn take_front(h: HWND) -> bool {
    unsafe {
        let ahead = || SetForegroundWindow(h).as_bool() && GetForegroundWindow() == h;
        ahead() || {
            SendInput(&[INPUT::default()], std::mem::size_of::<INPUT>() as i32);
            ahead()
        }
    }
}

/// Bring a window forward while the pointer carries something from another program.
pub fn bring_under_drag(h: isize) {
    activate_or_minimize(h, false);
    take_front(unsafe { GetLastActivePopup(hwnd(h)) });
}

/// Ask a window to close, as its own close button would (it may show a "save?" prompt).
pub fn close(h: isize) {
    unsafe {
        let _ = PostMessageW(Some(hwnd(h)), WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0));
    }
}

/// Does this window cover the whole monitor, as a game or a video does?
fn fills(h: HWND, monitor: &RECT) -> bool {
    if h.is_invalid() || cloaked(h) {
        return false;
    }
    // Layers that let every click through, such as the frame of a program that records the screen or an
    // overlay: whatever is below is what the user sees.
    let ex = WINDOW_EX_STYLE(unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } as u32);
    if ex.contains(WS_EX_TRANSPARENT | WS_EX_LAYERED) {
        return false;
    }
    // With no strip reserved, a maximized window covers the monitor too, but it keeps its frame.
    let style = WINDOW_STYLE(unsafe { GetWindowLongPtrW(h, GWL_STYLE) } as u32);
    if unsafe { IsZoomed(h).as_bool() } && (style & (WS_CAPTION | WS_THICKFRAME)).0 != 0 {
        return false;
    }
    let shell = ["Progman", "WorkerW", "Shell_TrayWnd", "XamlExplorerHostIslandWindow", "Windows.UI.Core.CoreWindow"];
    crate::covers(&frame(h), monitor) && !shell.contains(&class(h).as_str())
}

/// Is something in full screen on this monitor? `list` is topmost first. A game stays so while the
/// user works on another screen.
pub fn fullscreen_on(list: &[AppWindow], monitor: &RECT) -> bool {
    let top = list.iter().find(|w| !w.minimized && on_monitor(w, monitor));
    fills(unsafe { GetForegroundWindow() }, monitor) || top.is_some_and(|w| fills(hwnd(w.hwnd), monitor))
}

/// Is most of this window on this monitor? A minimized one counts where it would return to.
pub fn on_monitor(w: &AppWindow, monitor: &RECT) -> bool {
    let mut r = w.rect;
    if w.minimized {
        let mut p = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        if unsafe { GetWindowPlacement(hwnd(w.hwnd), &mut p) }.is_ok() {
            r = p.rcNormalPosition;
        }
    }
    let (x, y) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
    x >= monitor.left && x < monitor.right && y >= monitor.top && y < monitor.bottom
}
