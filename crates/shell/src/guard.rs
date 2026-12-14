//! Messages between the bar and its guardian, a tiny separate process. Only the guardian hides the
//! taskbar, so whoever hides it is always alive to bring it back.

use windows::Win32::UI::WindowsAndMessaging::WM_APP;

pub const GUARDIAN_CLASS: windows::core::PCWSTR = windows::core::w!("Cornisa.Guardian");

/// Registered message: the settings file changed, read it again. From the settings window to a bar.
pub const RELOAD: windows::core::PCWSTR = windows::core::w!("Cornisa.Reload");
pub const BAR_CLASS: windows::core::PCWSTR = windows::core::w!("Cornisa.Bar");

/// Bar to guardian: wParam = the wanted `taskbar::Mode`, lParam = 1 for every screen, 0 for the main one.
pub const WM_SET_MODE: u32 = WM_APP + 20;

/// Guardian to bar: wParam = the `taskbar::Mode` now in force.
pub const WM_MODE: u32 = WM_APP + 21;

/// Guardian to bar, once, when it is ready: wParam = its window, lParam = a `READY_*` value.
pub const WM_HELLO: u32 = WM_APP + 22;

/// The guardian is running and the emergency shortcut works.
pub const READY_OK: isize = 1;
/// Another program owns the emergency shortcut: the taskbar will not be hidden.
pub const READY_NO_HOTKEY: isize = 2;
