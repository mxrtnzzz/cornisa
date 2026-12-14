//! What went wrong, in `cornisa.log` beside the settings: the programs have no console to say it in.

use std::fs::OpenOptions;
use std::io::Write;
use std::sync::Mutex;

/// From here on it starts again, and the old one is kept aside.
const FULL: u64 = 256 * 1024;

static LAST: Mutex<String> = Mutex::new(String::new());

#[link(name = "kernel32")]
extern "system" {
    /// Year, month, day of the week, day, hour, minute, second, millisecond.
    fn GetLocalTime(time: *mut [u16; 8]);
}

/// Write a line with the time. Like `eprintln!`, and without a console it is the way to see it.
#[macro_export]
macro_rules! note {
    ($($a:tt)*) => { $crate::log::write(&format!($($a)*)) };
}

pub fn write(what: &str) {
    if cfg!(debug_assertions) {
        return eprintln!("{what}");
    }
    // Something that fails again and again is told once. A lock left by a panic still works.
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last != what {
        *last = what.to_owned();
        let _ = append(what);
    }
}

fn append(what: &str) -> Option<()> {
    let path = crate::Config::folder()?.join(crate::LOG);
    std::fs::create_dir_all(path.parent()?).ok()?;
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > FULL) {
        let _ = std::fs::rename(&path, path.with_file_name(crate::OLD_LOG));
    }
    let mut t = [0u16; 8];
    unsafe { GetLocalTime(&mut t) };
    let line = format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}  {what}\r\n", t[0], t[1], t[3], t[4], t[5], t[6]);
    // In one go: the bar and its guardian share the file.
    OpenOptions::new().create(true).append(true).open(path).ok()?.write_all(line.as_bytes()).ok()
}
