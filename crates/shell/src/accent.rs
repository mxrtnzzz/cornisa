//! The user's accent colour, chosen in Windows' Personalisation settings.

use windows::core::w;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

/// Red, green and blue from 0 to 1; Windows' own blue when it says nothing.
pub fn colour() -> (f32, f32, f32) {
    let mut v = 0u32;
    let mut len = 4u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\DWM"),
            w!("AccentColor"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut _),
            Some(&mut len),
        )
    };
    if read.is_err() {
        return (0.0, 0.47, 0.83);
    }
    // Kept as alpha, blue, green, red.
    let c = |shift: u32| ((v >> shift) & 0xff) as f32 / 255.0;
    (c(0), c(8), c(16))
}
