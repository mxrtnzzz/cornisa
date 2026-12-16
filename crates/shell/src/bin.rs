//! The Recycle Bin: how much it holds, sending files to it and emptying it.

use windows::core::{PCWSTR, HSTRING};
use windows::Win32::UI::Shell::*;

/// What Explorer opens to show it.
pub const FOLDER: &str = "shell:RecycleBinFolder";
/// The shell's name for it, which gives its icon (full or empty, as it is now).
pub const ITEM: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";

/// How many things it holds, and their size in bytes, on every drive.
pub fn state() -> Option<(u64, u64)> {
    let mut info = SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info).ok()? };
    Some((info.i64NumItems.max(0) as u64, info.i64Size.max(0) as u64))
}

/// Sends files and folders to it, where they can still be restored. On a thread of its own: Windows may show its progress.
pub fn recycle(paths: Vec<String>) {
    if paths.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        // A list of paths, each ended by a nul and the whole by another.
        let mut from: Vec<u16> = paths.iter().flat_map(|p| p.encode_utf16().chain([0])).collect();
        from.push(0);
        let mut op = SHFILEOPSTRUCTW {
            wFunc: FO_DELETE,
            pFrom: PCWSTR(from.as_ptr()),
            fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0) as u16,
            ..Default::default()
        };
        let failed = unsafe { SHFileOperationW(&mut op) };
        if failed != 0 {
            cornisa_config::note!("cornisa: not sent to the Recycle Bin ({failed:#x})");
        }
    });
}

/// Empties it, once the user agrees in Windows' own question: what is in it is then gone for good.
pub fn empty() {
    std::thread::spawn(|| unsafe {
        let _ = SHEmptyRecycleBinW(None, &HSTRING::new(), 0);
    });
}

/// A size as people say it: "340 MB", "1,2 GB".
pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 || v >= 10.0 {
        format!("{:.0} {}", v, UNITS[unit])
    } else {
        format!("{:.1} {}", v, UNITS[unit]).replace('.', ",")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_people_say_them() {
        assert_eq!(size_text(0), "0 bytes");
        assert_eq!(size_text(1536), "1,5 KB");
        assert_eq!(size_text(340 * 1024 * 1024), "340 MB");
        assert_eq!(size_text(1288490189), "1,2 GB");
    }
}
