//! The shortcuts of Windows' own menus, for Cornisa's: the Windows key alone, Win+A, Win+N, Win+V,
//! Win+X, Win+1 to Win+0, Alt+Tab and the volume keys. Everything else stays Windows'.
//!
//! Windows has no setting for this, so a keyboard hook is needed. It only looks for those
//! combinations; no key is stored or sent anywhere. If this process ever hangs, Windows skips the
//! hook by itself.

use crate::windows_list::hwnd;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::Relaxed};
use std::sync::Once;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Marks the keys sent from here.
const OURS: usize = 0x436F_726E;
const WM_PASS: u32 = WM_APP + 1;
/// A shortcut that works comes back in a few milliseconds.
const SIGNAL_WAIT_MS: u32 = 80;

/// What was pressed. The listener gets its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Chord {
    Start,
    Quick,
    Notices,
    Tools,
    Clipboard,
    /// Alt+Tab pressed, or pressed again while its window is open.
    Next,
    Back,
    Up,
    Down,
    /// Alt released: go to the chosen window.
    Commit,
    Cancel,
    /// Close the chosen window.
    Close,
    Louder,
    Quieter,
    Mute,
    /// Win and a digit: the application at that place on the bar, which goes with it.
    App,
}

impl Chord {
    const ALL: [Chord; 16] = [
        Chord::Start, Chord::Quick, Chord::Notices, Chord::Tools, Chord::Clipboard, Chord::Next, Chord::Back, Chord::Up,
        Chord::Down, Chord::Commit, Chord::Cancel, Chord::Close, Chord::Louder, Chord::Quieter, Chord::Mute,
        Chord::App,
    ];

    pub fn from_number(n: usize) -> Option<Self> {
        Self::ALL.get(n).copied()
    }

    /// Its bit for `set_enabled`. `Next` stands for all of Alt+Tab and `Louder` for the volume keys.
    pub const fn bit(self) -> u32 {
        1 << self as u32
    }
}

static ON: AtomicU32 = AtomicU32::new(0);
static DOWN: AtomicBool = AtomicBool::new(false);
static ALONE: AtomicBool = AtomicBool::new(false);
/// The key that goes with Win or Alt in our shortcuts.
static SIGNAL: AtomicU32 = AtomicU32::new(0);
/// What the next signal is for.
static WANTED: AtomicU32 = AtomicU32::new(0);
/// Place on the bar of the last Win and digit, from 0, and `NEW` when Shift was down too.
static NUMBER: AtomicU32 = AtomicU32::new(0);
/// Added to a place: open another window instead.
pub const NEW: usize = 1 << 8;
/// A key we kept from Windows: its release is kept too.
static HELD: AtomicU32 = AtomicU32::new(0);
/// The Alt+Tab window is open.
static SWITCHING: AtomicBool = AtomicBool::new(false);
/// Signals sent whose shortcut has not come back yet.
static SENT: AtomicU32 = AtomicU32::new(0);
static THREAD: AtomicU32 = AtomicU32::new(0);
static LISTENER: (AtomicIsize, AtomicU32) = (AtomicIsize::new(0), AtomicU32::new(0));

/// `listener` gets `message` with the number of a `Chord`.
pub fn listen(listener: HWND, message: u32) {
    static START: Once = Once::new();
    LISTENER.0.store(listener.0 as isize, Relaxed);
    LISTENER.1.store(message, Relaxed);
    START.call_once(|| {
        // Its own thread: every key of the computer waits for the hook's answer.
        let _ = std::thread::Builder::new().name("win-key".into()).spawn(|| unsafe { thread() });
    });
}

/// The ones to take, as `Chord::bit`s.
pub fn set_enabled(bits: u32) {
    ON.store(bits, Relaxed);
}

/// The Alt+Tab window closed for some other reason than the keyboard.
pub fn switch_ended() {
    SWITCHING.store(false, Relaxed);
}

pub fn alt_is_down() -> bool {
    is_down(VK_MENU)
}

/// Press Ctrl+V for the window in front.
pub fn paste() {
    let keys = [
        input(VK_CONTROL, KEYBD_EVENT_FLAGS(0)),
        input(VK_V, KEYBD_EVENT_FLAGS(0)),
        input(VK_V, KEYEVENTF_KEYUP),
        input(VK_CONTROL, KEYEVENTF_KEYUP),
    ];
    unsafe { SendInput(&keys, std::mem::size_of::<INPUT>() as i32) };
}

fn on(c: Chord) -> bool {
    ON.load(Relaxed) & c.bit() != 0
}

fn is_down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(key.0 as i32) < 0 }
}

fn input(key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, dwFlags: flags, dwExtraInfo: OURS, ..Default::default() } },
    }
}

/// The listener gets the place of a `Chord::App` with it.
fn tell(chord: u32) {
    let (w, m) = (LISTENER.0.load(Relaxed), LISTENER.1.load(Relaxed));
    let number = LPARAM(NUMBER.load(Relaxed) as isize);
    unsafe { _ = PostMessageW(Some(hwnd(w)), m, WPARAM(chord as usize), number) };
}

/// Through this thread's queue, so it cannot overtake a shortcut that is on its way.
fn pass(c: Chord) {
    unsafe { _ = PostThreadMessageW(THREAD.load(Relaxed), WM_PASS, WPARAM(c as usize), LPARAM(0)) };
}

unsafe fn thread() {
    unsafe {
        THREAD.store(GetCurrentThreadId(), Relaxed);
        // The menus are asked for with a shortcut of our own, Win (or Alt) and a key no keyboard
        // has: Windows lets whoever receives a shortcut come to the front, and with a key in between
        // it does not open its own menu. Other programs do the same, so take the first free one.
        let sets = [MOD_WIN, MOD_ALT, MOD_ALT | MOD_SHIFT];
        let take = |key: &u16| {
            let got = sets.iter().zip(1..).take_while(|(m, id)| RegisterHotKey(None, *id, **m | MOD_NOREPEAT, *key as u32).is_ok());
            let n = got.count() as i32;
            if n < sets.len() as i32 {
                (1..=n).for_each(|id| _ = UnregisterHotKey(None, id));
            }
            n == sets.len() as i32
        };
        let Some(key) = (0x88..=0x8F).chain([0xE8, 0x97, 0x98]).chain((VK_F13.0..=VK_F24.0).rev()).find(take) else {
            return cornisa_config::note!("cornisa: the shortcuts stay with Windows: no free key");
        };
        SIGNAL.store(key as u32, Relaxed);
        let Ok(hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), None, 0) else { return };
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            match msg.message {
                // One that comes after its wait was already answered.
                WM_HOTKEY if SENT.load(Relaxed) == 0 => {}
                WM_HOTKEY => {
                    SENT.fetch_sub(1, Relaxed);
                    let _ = AllowSetForegroundWindow(std::process::id());
                    tell(WANTED.swap(Chord::Start as u32, Relaxed));
                }
                WM_TIMER => {
                    let _ = KillTimer(None, msg.wParam.0);
                    if SENT.swap(0, Relaxed) > 0 {
                        tell(WANTED.swap(Chord::Start as u32, Relaxed));
                    }
                }
                WM_PASS => tell(msg.wParam.0 as u32),
                _ => _ = DispatchMessageW(&msg),
            }
        }
        let _ = UnhookWindowsHookEx(hook);
    }
}

/// Ask for a menu with our own shortcut. False when Windows did not take the keys.
fn signal(chord: Chord) -> bool {
    let key = VIRTUAL_KEY(SIGNAL.load(Relaxed) as u16);
    if key.0 == 0 {
        return false;
    }
    WANTED.store(chord as u32, Relaxed);
    let keys = [input(key, KEYBD_EVENT_FLAGS(0)), input(key, KEYEVENTF_KEYUP)];
    unsafe {
        // Some games switch off every shortcut of other programs while they are in front. The keys
        // are gone from Windows by then, so without the shortcut the menu is opened all the same.
        SENT.fetch_add(1, Relaxed);
        let sent = SendInput(&keys, std::mem::size_of::<INPUT>() as i32) == 2;
        if sent {
            SetTimer(None, 0, SIGNAL_WAIT_MS, None);
        } else {
            SENT.fetch_sub(1, Relaxed);
        }
        sent
    }
}

/// What a pressed key means for us, if anything; done here. True = keep it from Windows.
fn pressed(key: VIRTUAL_KEY) -> bool {
    let win = is_down(VK_LWIN) || is_down(VK_RWIN);
    let (control, shift, alt) = (is_down(VK_CONTROL), is_down(VK_SHIFT), is_down(VK_MENU));
    let held = HELD.load(Relaxed) == key.0 as u32;

    if SWITCHING.load(Relaxed) {
        if !alt {
            // Its release never reached us, as when a window of an administrator was in front.
            SWITCHING.store(false, Relaxed);
            pass(Chord::Commit);
            return false;
        }
        let c = match key {
            VK_TAB if shift => Chord::Back,
            VK_TAB | VK_RIGHT => Chord::Next,
            VK_LEFT => Chord::Back,
            VK_UP => Chord::Up,
            VK_DOWN => Chord::Down,
            VK_RETURN | VK_SPACE => Chord::Commit,
            VK_ESCAPE => Chord::Cancel,
            VK_DELETE => Chord::Close,
            _ => return false,
        };
        if matches!(c, Chord::Commit | Chord::Cancel) {
            SWITCHING.store(false, Relaxed);
        }
        pass(c);
        return true;
    }
    if key == VK_TAB && alt && !win && !control && on(Chord::Next) {
        let sent = held || signal(if shift { Chord::Back } else { Chord::Next });
        SWITCHING.store(sent && !held, Relaxed);
        return sent;
    }
    if on(Chord::Louder) {
        let c = match key {
            VK_VOLUME_UP => Some(Chord::Louder),
            VK_VOLUME_DOWN => Some(Chord::Quieter),
            VK_VOLUME_MUTE => Some(Chord::Mute),
            _ => None,
        };
        if let Some(c) = c {
            // Held down it repeats, which is right for the level but not for mute.
            if c != Chord::Mute || !held {
                pass(c);
            }
            return true;
        }
    }
    // Win+1 is the first application on the bar, and Win+0 the tenth.
    let digit = (VK_0.0..=VK_9.0).contains(&key.0).then(|| (key.0 + 9 - VK_0.0) as usize % 10);
    if let Some(place) = digit.filter(|_| win && !control && !alt && on(Chord::App)) {
        if !held {
            NUMBER.store((place + if shift { NEW } else { 0 }) as u32, Relaxed);
        }
        return held || signal(Chord::App);
    }
    if win && !control && !shift && !alt {
        let c = match key {
            VK_A => Chord::Quick,
            VK_N => Chord::Notices,
            VK_X => Chord::Tools,
            VK_V => Chord::Clipboard,
            _ => return false,
        };
        return on(c) && (held || signal(c));
    }
    false
}

unsafe extern "system" fn on_key(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
    if code == HC_ACTION as i32 && k.dwExtraInfo != OURS {
        let key = VIRTUAL_KEY(k.vkCode as u16);
        let down = matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let is_win = key == VK_LWIN || key == VK_RWIN;
        if !is_win {
            ALONE.store(false, Relaxed);
            if down && pressed(key) {
                HELD.store(key.0 as u32, Relaxed);
                return LRESULT(1);
            }
            if !down && HELD.load(Relaxed) == key.0 as u32 {
                HELD.store(0, Relaxed);
                return LRESULT(1);
            }
            let is_alt = matches!(key, VK_LMENU | VK_RMENU | VK_MENU);
            if !down && is_alt && SWITCHING.swap(false, Relaxed) {
                pass(Chord::Commit);
            }
        } else if down {
            // Held down, it repeats.
            if !DOWN.swap(true, Relaxed) {
                ALONE.store(true, Relaxed);
            }
        } else {
            DOWN.store(false, Relaxed);
            if ALONE.swap(false, Relaxed) && on(Chord::Start) && signal(Chord::Start) {
                let up = [input(key, KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY)];
                // This release is replaced by one after our signal.
                if unsafe { SendInput(&up, std::mem::size_of::<INPUT>() as i32) } == 1 {
                    return LRESULT(1);
                }
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}
