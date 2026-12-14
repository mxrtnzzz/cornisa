//! Notification-area icons of other programs.
//!
//! Windows has no public way to list them. `Shell_NotifyIcon` sends each icon in a `WM_COPYDATA`
//! message to the topmost window of class `Shell_TrayWnd`, so this module owns an invisible one
//! above Explorer's, notes what goes by and forwards every message to Explorer. Explorer's own tray
//! therefore stays complete, and takes over by itself the moment this process ends.
//!
//! The message layout is not documented (it has been stable since Windows XP): every field is
//! bounds-checked and an unknown layout is only forwarded.
//!
//! It runs on its own thread: programs wait for the answer, so it must never wait for drawing.

use crate::icons::icon_pixels;
use crate::notify::Listeners;
use crate::windows_list::{hwnd, process_id};
use crate::{taskbar, Pixels};
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, Once};
use windows::core::{w, BOOL};
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const MAGIC: u32 = 0x3475_3423;
const WM_START: u32 = WM_APP + 1;

const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIM_SETVERSION: u32 = 4;
const NIF_MESSAGE: u32 = 1;
const NIF_ICON: u32 = 2;
const NIF_TIP: u32 = 4;
const NIF_STATE: u32 = 8;
const NIF_GUID: u32 = 0x20;
const NIS_HIDDEN: u32 = 1;

#[derive(Clone)]
pub struct TrayIcon {
    /// Stays the same while the icon lives.
    pub key: u64,
    pub tip: String,
    pub pixels: Option<Pixels>,
    /// Changes whenever `pixels` does.
    pub revision: u32,
    hidden: bool,
    window: isize,
    id: u32,
    guid: u128,
    callback: u32,
    version: u32,
}

static ICONS: Mutex<Vec<TrayIcon>> = Mutex::new(Vec::new());
static HOST: AtomicIsize = AtomicIsize::new(0);
static THREAD: AtomicU32 = AtomicU32::new(0);
static LISTENERS: Listeners = Listeners::new();
static NEXT_KEY: AtomicU32 = AtomicU32::new(1);

/// One `Shell_NotifyIcon` call. `None` = the call leaves that field alone.
#[derive(Debug, PartialEq)]
struct Call {
    message: u32,
    window: isize,
    id: u32,
    guid: u128,
    callback: Option<u32>,
    icon: Option<isize>,
    tip: Option<String>,
    hidden: Option<bool>,
    version: u32,
}

/// The payload: magic, NIM_* message and NOTIFYICONDATAW with 32-bit handles, also from 64-bit
/// programs. Older programs send shorter versions of the structure.
fn parse(blob: &[u8]) -> Option<Call> {
    let u32_at = |at: usize| Some(u32::from_le_bytes(blob.get(at..at + 4)?.try_into().ok()?));
    if u32_at(0)? != MAGIC {
        return None;
    }
    const DATA: usize = 8;
    let field = |at: usize| u32_at(DATA + at);
    let flags = field(12)?;
    let tip = || {
        let raw = blob.get(DATA + 24..(DATA + 24 + 256).min(blob.len()))?;
        let chars = raw.chunks(2).filter(|c| c.len() == 2).map(|c| u16::from_le_bytes([c[0], c[1]]));
        Some(String::from_utf16_lossy(&chars.take_while(|&c| c != 0).collect::<Vec<_>>()))
    };
    let guid = blob.get(DATA + 936..DATA + 952).map_or(0, |b| u128::from_le_bytes(b.try_into().unwrap()));
    let (state, mask) = (field(280).unwrap_or(0), field(284).unwrap_or(0));
    Some(Call {
        message: u32_at(4)?,
        // Window handles are 32-bit values that extend with their sign.
        window: field(4)? as i32 as isize,
        id: field(8)?,
        guid: if flags & NIF_GUID != 0 { guid } else { 0 },
        callback: if flags & NIF_MESSAGE != 0 { field(16) } else { None },
        icon: if flags & NIF_ICON != 0 { field(20).map(|v| v as i32 as isize) } else { None },
        tip: if flags & NIF_TIP != 0 { tip() } else { None },
        hidden: (flags & NIF_STATE != 0 && mask & NIS_HIDDEN != 0).then_some(state & NIS_HIDDEN != 0),
        version: field(800).unwrap_or(0),
    })
}

/// Explorer's own icons that the bar replaces: volume, network, battery and action centre.
fn is_system(guid: u128) -> bool {
    // {7820AE73..76-23E3-4229-82C1-E41CB67D5B9C}; the first field leads in little-endian order.
    let b = guid.to_le_bytes();
    (0x7820_AE73..=0x7820_AE76).contains(&u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn record(c: Call) -> bool {
    let mut icons = ICONS.lock().unwrap();
    let same = |i: &TrayIcon| if c.guid != 0 { i.guid == c.guid } else { i.window == c.window && i.id == c.id };
    let at = icons.iter().position(same);
    match c.message {
        NIM_DELETE => {
            let Some(at) = at else { return false };
            icons.remove(at);
        }
        NIM_SETVERSION => {
            let Some(at) = at else { return false };
            icons[at].version = c.version;
            return false;
        }
        NIM_ADD | NIM_MODIFY => {
            // A change to an icon we never saw: it was added before we were here.
            let at = at.unwrap_or_else(|| {
                icons.push(TrayIcon {
                    key: NEXT_KEY.fetch_add(1, Relaxed) as u64,
                    tip: String::new(),
                    pixels: None,
                    revision: 0,
                    hidden: false,
                    window: c.window,
                    id: c.id,
                    guid: c.guid,
                    callback: 0,
                    version: 0,
                });
                icons.len() - 1
            });
            let i = &mut icons[at];
            // The program may have restarted with another window.
            (i.window, i.id) = (c.window, c.id);
            if let Some(v) = c.callback {
                i.callback = v;
            }
            if let Some(t) = c.tip {
                i.tip = t;
            }
            if let Some(h) = c.hidden {
                i.hidden = h;
            }
            if let Some(h) = c.icon {
                // Copied now: the program may destroy its icon as soon as we answer.
                i.pixels = icon_pixels(h);
                i.revision += 1;
            }
        }
        _ => return false,
    }
    true
}

/// Icons to show. Those whose program is gone without saying goodbye are dropped.
pub fn icons() -> Vec<TrayIcon> {
    let mut icons = ICONS.lock().unwrap();
    icons.retain(|i| unsafe { IsWindow(Some(hwnd(i.window))).as_bool() });
    icons.iter().filter(|i| !i.hidden && i.pixels.is_some() && !is_system(i.guid)).cloned().collect()
}

#[derive(Clone, Copy, PartialEq)]
pub enum Click {
    Left,
    Double,
    Right,
}

/// Tell the program its icon was clicked, exactly as Explorer would.
pub fn click(key: u64, how: Click, x: i32, y: i32) {
    let Some(i) = ICONS.lock().unwrap().iter().find(|i| i.key == key).cloned() else { return };
    if i.callback == 0 {
        return;
    }
    const NIN_SELECT: u32 = WM_USER;
    let modern = i.version >= 3;
    let events: &[u32] = match (how, modern) {
        (Click::Left, true) => &[WM_LBUTTONDOWN, WM_LBUTTONUP, NIN_SELECT],
        (Click::Left, false) => &[WM_LBUTTONDOWN, WM_LBUTTONUP],
        (Click::Double, _) => &[WM_LBUTTONDBLCLK, WM_LBUTTONUP],
        (Click::Right, true) => &[WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU],
        (Click::Right, false) => &[WM_RBUTTONDOWN, WM_RBUTTONUP],
    };
    unsafe {
        // Without this the program's menu would not close when clicking elsewhere.
        let _ = AllowSetForegroundWindow(process_id(hwnd(i.window)));
        for &e in events {
            let (wp, lp) = click_params(i.version, i.id, e, x, y);
            let _ = SendNotifyMessageW(hwnd(i.window), i.callback, WPARAM(wp), LPARAM(lp));
        }
    }
}

fn click_params(version: u32, id: u32, event: u32, x: i32, y: i32) -> (usize, isize) {
    let pack = |lo: u32, hi: u32| (lo & 0xffff) | (hi & 0xffff) << 16;
    if version >= 4 {
        (pack(x as u32, y as u32) as usize, pack(event, id) as isize)
    } else {
        (id as usize, event as isize)
    }
}

/// `listener` gets `message` whenever an icon changes. Starts with the first listener.
pub fn listen(listener: HWND, message: u32) {
    static START: Once = Once::new();
    LISTENERS.add(listener, message);
    START.call_once(|| {
        let _ = std::thread::Builder::new().name("tray".into()).spawn(|| unsafe { thread() });
    });
}

/// Explorer has a (new) taskbar.
pub fn explorer_restarted() {
    unsafe { _ = PostThreadMessageW(THREAD.load(Relaxed), WM_START, WPARAM(0), LPARAM(0)) };
}

/// Programs talk to the topmost window of the class: make sure it is ours.
pub fn stay_on_top() {
    let host = HOST.load(Relaxed);
    if host != 0 && unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.is_ok_and(|h| h.0 as isize != host) {
        unsafe { raise(hwnd(host)) };
    }
}

/// Run something with Explorer's taskbar, not ours, as the one that programs find.
pub fn aside<T>(f: impl FnOnce() -> T) -> T {
    let host = HOST.load(Relaxed);
    if host == 0 {
        return f();
    }
    unsafe { _ = SetWindowPos(hwnd(host), Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE) };
    let out = f();
    unsafe { raise(hwnd(host)) };
    out
}

unsafe fn raise(host: HWND) {
    // At Explorer's place: programs that align something with the taskbar still find the right spot.
    let mut r = RECT::default();
    unsafe {
        if let Some(real) = taskbar::find() {
            let _ = GetWindowRect(real, &mut r);
        }
        let f = SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        let _ = SetWindowPos(host, Some(HWND_TOPMOST), r.left, r.top, r.right - r.left, r.bottom - r.top, f);
    }
}

unsafe fn thread() {
    unsafe {
        THREAD.store(GetCurrentThreadId(), Relaxed);
        let instance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: w!("Shell_TrayWnd"),
            ..Default::default()
        });
        let mut msg = MSG::default();
        loop {
            let Some(real) = taskbar::find() else {
                // No Explorer: never stand where a starting one would look for its own taskbar.
                if !wait_for_start(&mut msg) {
                    return;
                }
                continue;
            };
            let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
            let class = w!("Shell_TrayWnd");
            let Ok(host) = CreateWindowExW(ex, class, None, WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None)
            else {
                return;
            };
            HOST.store(host.0 as isize, Relaxed);
            raise(host);
            ask_for_icons(process_id(real));

            let explorer = OpenProcess(PROCESS_SYNCHRONIZE, false, process_id(real)).unwrap_or_default();
            let handles = [explorer];
            let watched: Option<&[HANDLE]> = (!explorer.is_invalid()).then_some(&handles);
            'serve: loop {
                let n = watched.map_or(0, |w| w.len() as u32);
                let woke = MsgWaitForMultipleObjects(watched, false, INFINITE, QS_ALLINPUT);
                if woke.0 != WAIT_OBJECT_0.0 + n {
                    break;
                }
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return;
                    }
                    if msg.message == WM_START && taskbar::find() != Some(real) {
                        break 'serve;
                    }
                    DispatchMessageW(&msg);
                }
            }
            HOST.store(0, Relaxed);
            let _ = DestroyWindow(host);
            let _ = CloseHandle(explorer);
        }
    }
}

unsafe fn wait_for_start(msg: &mut MSG) -> bool {
    unsafe {
        while GetMessageW(msg, None, 0, 0).0 > 0 {
            if msg.message == WM_START {
                return true;
            }
            DispatchMessageW(msg);
        }
    }
    false
}

/// Ask every program to add its icon again, the way Explorer does when it restarts.
unsafe fn ask_for_icons(explorer: u32) {
    unsafe extern "system" fn each(h: HWND, p: LPARAM) -> BOOL {
        let (message, explorer) = unsafe { *(p.0 as *const (u32, u32)) };
        let pid = process_id(h);
        if pid != explorer && pid != unsafe { GetCurrentProcessId() } && !is_guardian(h) {
            unsafe { _ = SendNotifyMessageW(h, message, WPARAM(0), LPARAM(0)) };
        }
        true.into()
    }
    unsafe {
        let data = (RegisterWindowMessageW(w!("TaskbarCreated")), explorer);
        let _ = EnumWindows(Some(each), LPARAM(&data as *const _ as isize));
    }
}

fn is_guardian(h: HWND) -> bool {
    crate::windows_list::class(h) == "Cornisa.Guardian"
}

unsafe fn forward(msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    let Some(real) = taskbar::find() else { return 0 };
    let mut answer = 0usize;
    unsafe { SendMessageTimeoutW(real, msg, wp, lp, SMTO_ABORTIFHUNG, 3000, Some(&mut answer)) };
    answer as isize
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_COPYDATA => {
                let answer = forward(msg, wp, lp);
                let data = &*(lp.0 as *const COPYDATASTRUCT);
                // 1 = notification icons; the rest (app bars, icon positions) is Explorer's business.
                if data.dwData != 1 || data.lpData.is_null() {
                    return LRESULT(answer);
                }
                let blob = std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize);
                let Some(call) = parse(blob) else { return LRESULT(answer) };
                let adding = call.message == NIM_ADD;
                if record(call) {
                    LISTENERS.tell(0);
                }
                // Explorer refuses to add what it already has, but for the program it did work.
                LRESULT(if adding { 1 } else { answer })
            }
            // Requests some programs send to the taskbar, like showing the desktop.
            WM_COMMAND | WM_SYSCOMMAND | WM_USER..=0xBFFF => LRESULT(forward(msg, wp, lp)),
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blob(message: u32, flags: u32, len: usize) -> Vec<u8> {
        let mut b = vec![0u8; len];
        let mut put = |at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put(0, MAGIC);
        put(4, message);
        put(8 + 4, 0x1234);
        put(8 + 8, 7);
        put(8 + 12, flags);
        put(8 + 16, 0x8001);
        for (i, c) in "Hola".encode_utf16().enumerate() {
            b[32 + i * 2..34 + i * 2].copy_from_slice(&c.to_le_bytes());
        }
        b
    }

    #[test]
    fn only_flagged_fields_are_read() {
        let c = parse(&blob(NIM_ADD, NIF_MESSAGE | NIF_TIP, 964)).unwrap();
        assert_eq!((c.window, c.id, c.callback, c.tip.as_deref()), (0x1234, 7, Some(0x8001), Some("Hola")));
        assert_eq!((c.icon, c.hidden, c.guid), (None, None, 0));
    }

    #[test]
    fn short_and_foreign_messages_are_safe() {
        let full = blob(NIM_ADD, 0xff, 964);
        for n in 0..full.len() {
            parse(&full[..n]);
        }
        assert!(parse(&full[..20]).is_none());
        assert!(parse(&[0; 964]).is_none());
        // The structure of Windows 95 programs ends after a 64-character tip.
        assert_eq!(parse(&full[..8 + 24 + 64]).unwrap().tip.as_deref(), Some("Hola"));
    }

    #[test]
    fn clicks_follow_the_icon_version() {
        assert_eq!(click_params(0, 7, WM_LBUTTONUP, 100, 200), (7, WM_LBUTTONUP as isize));
        let (w, l) = click_params(4, 7, WM_CONTEXTMENU, 100, 200);
        assert_eq!((w & 0xffff, w >> 16), (100, 200));
        assert_eq!((l & 0xffff, l >> 16), (WM_CONTEXTMENU as isize, 7));
    }
}
