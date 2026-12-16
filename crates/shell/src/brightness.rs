//! Brightness of a laptop's own screen, the one its keys change. Windows reaches it through WMI;
//! monitors on a cable are not there, and Windows' own panel leaves them out as well.

use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::Mutex;
use windows::core::{w, Error, Result, BSTR};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Wmi::*;

/// For tests on a computer without such a screen.
static PRETEND: AtomicU8 = AtomicU8::new(70);
/// The level to set next, and whether a thread is setting one. Dragging asks for many levels; only
/// the last one waiting matters.
static WANTED: Mutex<(Option<u8>, bool)> = Mutex::new((None, false));

/// Percent; `None` without a screen of its own.
pub fn level() -> Option<u8> {
    if crate::net::pretend() {
        return Some(PRETEND.load(Relaxed));
    }
    let read = || -> Result<u8> { unsafe {
        let o = first(&connect()?, "WmiMonitorBrightness")?;
        let mut v = VARIANT::default();
        o.Get(w!("CurrentBrightness"), 0, &mut v, None, None)?;
        Ok(u8::try_from(i32::try_from(&v)?).unwrap_or(0))
    } };
    read().ok().map(|v| v.min(100))
}

/// Returns at once: Windows takes its time.
pub fn set(percent: u8) {
    if crate::net::pretend() {
        return PRETEND.store(percent, Relaxed);
    }
    let mut w = WANTED.lock().unwrap();
    w.0 = Some(percent);
    if std::mem::replace(&mut w.1, true) {
        return;
    }
    let work = || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        loop {
            let next = {
                let mut w = WANTED.lock().unwrap();
                w.1 = w.0.is_some();
                w.0.take()
            };
            let Some(v) = next else { break };
            if let Err(e) = apply(v) {
                cornisa_config::note!("cornisa: brightness: {e}");
            }
        }
    };
    if std::thread::Builder::new().name("brightness".into()).spawn(work).is_err() {
        *WANTED.lock().unwrap() = (None, false);
    }
}

unsafe fn connect() -> Result<IWbemServices> {
    unsafe {
        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
        let none = BSTR::new();
        let s = locator.ConnectServer(&BSTR::from("ROOT\\WMI"), &none, &none, &none, 0, &none, None)?;
        // Without it, Windows lets this process only look at the screen's settings, not change them.
        CoSetProxyBlanket(
            &s,
            10, // Windows' own sign-in (RPC_C_AUTHN_WINNT)
            0,
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )?;
        Ok(s)
    }
}

unsafe fn first(s: &IWbemServices, class: &str) -> Result<IWbemClassObject> {
    unsafe {
        let query = BSTR::from(format!("SELECT * FROM {class}"));
        let rows = s.ExecQuery(&BSTR::from("WQL"), &query, WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY, None)?;
        let (mut row, mut n) = ([None], 0);
        rows.Next(WBEM_INFINITE, &mut row, &mut n).ok()?;
        row[0].take().ok_or_else(|| Error::from(E_FAIL))
    }
}

unsafe fn apply(percent: u8) -> Result<()> {
    unsafe {
        let s = connect()?;
        let mut path = VARIANT::default();
        first(&s, "WmiMonitorBrightnessMethods")?.Get(w!("__PATH"), 0, &mut path, None, None)?;
        let mut class = None;
        s.GetObject(&BSTR::from("WmiMonitorBrightnessMethods"), WBEM_GENERIC_FLAG_TYPE(0), None, Some(&mut class), None)?;
        let mut input = None;
        class.ok_or_else(|| Error::from(E_FAIL))?.GetMethod(w!("WmiSetBrightness"), 0, &mut input, std::ptr::null_mut())?;
        let input = input.ok_or_else(|| Error::from(E_FAIL))?.SpawnInstance(0)?;
        // WMI's own types: its whole numbers of 32 bits travel as signed ones.
        input.Put(w!("Timeout"), 0, &VARIANT::from(1i32), 0)?;
        input.Put(w!("Brightness"), 0, &VARIANT::from(percent), 0)?;
        s.ExecMethod(&BSTR::try_from(&path)?, &BSTR::from("WmiSetBrightness"), WBEM_GENERIC_FLAG_TYPE(0), None, &input, None, None)
    }
}

#[cfg(test)]
mod tests {
    /// A desktop computer has none, and asking must not fail or hang.
    #[test]
    #[ignore = "depends on the computer"]
    fn asks_windows() {
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        let t = std::time::Instant::now();
        println!("brightness {:?} in {:?}", super::level(), t.elapsed());
    }
}
