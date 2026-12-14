//! Hides Explorer's taskbar and brings it back. Nothing here injects code or edits the registry.
//!
//! Hiding the window is enough in normal use, and it leaves no trace: Explorer keeps the taskbar's
//! strip reserved and the bar is drawn over it. Only when the bar auto-hides must that strip be
//! released too; that takes Windows' own "automatically hide the taskbar" setting, which Explorer
//! remembers, so its original value is saved to a file before it is changed.

use crate::windows_list::{class, process_id};
use std::path::PathBuf;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Mode {
    /// Exactly as the user had it.
    Shown = 0,
    /// Hidden; its strip of the screen stays reserved.
    Hidden = 1,
    /// Hidden, and windows may use its strip.
    Released = 2,
}

impl Mode {
    pub fn from_usize(v: usize) -> Self {
        match v {
            1 => Mode::Hidden,
            2 => Mode::Released,
            _ => Mode::Shown,
        }
    }
}

pub const CLASS: &str = "Shell_TrayWnd";

/// Explorer's main taskbar. Other programs may own windows of the same class.
pub fn find() -> Option<HWND> {
    unsafe {
        let explorer = process_id(GetShellWindow());
        let mut at = None;
        loop {
            let h = FindWindowExW(None, at, w!("Shell_TrayWnd"), None).ok().filter(|h| !h.is_invalid())?;
            if explorer == 0 || process_id(h) == explorer {
                return Some(h);
            }
            at = Some(h);
        }
    }
}

/// The taskbars Windows can show on the other screens.
fn find_others() -> Vec<HWND> {
    let mut out: Vec<HWND> = Vec::new();
    unsafe {
        while let Ok(h) = FindWindowExW(None, out.last().copied(), w!("Shell_SecondaryTrayWnd"), None) {
            if h.is_invalid() {
                break;
            }
            out.push(h);
        }
    }
    out
}

/// The main taskbar and, with `all`, those of the other screens.
fn these(all: bool) -> Vec<HWND> {
    find().into_iter().chain(if all { find_others() } else { Vec::new() }).collect()
}

pub fn is_taskbar(h: HWND) -> bool {
    [CLASS, "Shell_SecondaryTrayWnd"].contains(&class(h).as_str())
}

pub fn is_visible(all: bool) -> bool {
    these(all).iter().any(|h| unsafe { IsWindowVisible(*h).as_bool() })
}

/// Apply a mode. Safe to repeat: it only acts on what differs. `all`: there is a bar on every
/// screen, so every taskbar goes; otherwise the other screens keep theirs.
pub fn apply(mode: Mode, all: bool) {
    if mode != Mode::Shown && !all {
        show(find_others());
    }
    match mode {
        Mode::Shown => {
            restore_autohide();
            show_window();
        }
        Mode::Hidden => {
            restore_autohide();
            hide_window(all);
        }
        Mode::Released => {
            let now = state();
            if now & ABS_AUTOHIDE == 0 {
                // No record, no change: a crash could not be repaired.
                if save_original(now) {
                    set_state(now | ABS_AUTOHIDE);
                }
            }
            hide_window(all);
        }
    }
}

pub fn show_window() {
    show(these(true));
}

fn show(taskbars: Vec<HWND>) {
    for h in taskbars {
        unsafe {
            if !IsWindowVisible(h).as_bool() {
                // Async: a busy Explorer must never block the caller.
                let _ = ShowWindowAsync(h, SW_SHOWNA);
            }
        }
    }
}

pub fn hide_window(all: bool) {
    for h in these(all) {
        unsafe {
            if IsWindowVisible(h).as_bool() {
                let _ = ShowWindowAsync(h, SW_HIDE);
            }
        }
    }
}

fn data() -> APPBARDATA {
    APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: find().unwrap_or_default(),
        ..Default::default()
    }
}

fn state() -> u32 {
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data()) as u32 }
}

fn set_state(state: u32) {
    let mut d = data();
    d.lParam = LPARAM(state as isize);
    unsafe { SHAppBarMessage(ABM_SETSTATE, &mut d) };
}

fn record() -> Option<PathBuf> {
    let own = std::env::var_os("CORNISA_DATA_DIR").map(PathBuf::from);
    let folder = own.or_else(|| Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Cornisa")));
    Some(folder?.join("taskbar-original.txt"))
}

/// An existing record wins: it is from a run that never got to restore.
fn save_original(state: u32) -> bool {
    let Some(path) = record() else { return false };
    if path.exists() {
        return true;
    }
    path.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) && std::fs::write(path, state.to_string()).is_ok()
}

fn restore_autohide() {
    let Some(path) = record() else { return };
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    // Without a taskbar (Explorer restarting) the message goes nowhere: keep the record for later.
    if find().is_none() {
        return;
    }
    if let Ok(original) = text.trim().parse::<u32>() {
        if state() != original {
            set_state(original);
        }
    }
    let _ = std::fs::remove_file(path);
}
