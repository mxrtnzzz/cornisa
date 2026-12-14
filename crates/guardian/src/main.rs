//! Cornisa's guardian: hides the Windows taskbar for the bar, and gives it back whenever the bar
//! exits, crashes, is killed or stops responding, or when Ctrl+Alt+Shift+R is pressed.
//!
//! `cornisa-guardian <bar pid> <bar window>` is how the bar starts it. Run without arguments (a
//! double click) it just restores the taskbar.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use cornisa_shell::guard::*;
use cornisa_shell::taskbar::{self, Mode};
use cornisa_shell::windows_list::{hwnd, process_id};
use std::cell::{Cell, RefCell};
use windows::core::{w, Result};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const TIMER_PING: usize = 1;
const TIMER_REHIDE: usize = 2;
/// No system event tells that a program hangs, so it has to be asked, but only while it matters.
const PING_EVERY_MS: u32 = 4000;
const PING_WAIT_MS: u32 = 2000;
/// Consecutive missed answers before the bar counts as hung.
const MISSES: u32 = 2;

struct Guardian {
    window: HWND,
    bar: HWND,
    process: HANDLE,
    mode: Cell<Mode>,
    /// The bar covers every screen, not just the main one.
    all: Cell<bool>,
    hotkey: Cell<bool>,
    misses: Cell<u32>,
    /// The taskbar is on its way back: do not hide it again.
    rescuing: Cell<bool>,
    taskbar_created: u32,
    /// Tells when Explorer shows its taskbar again (it does so when Start opens).
    shown_hook: RefCell<Option<HWINEVENTHOOK>>,
}

thread_local! {
    static GUARDIAN: RefCell<Option<std::rc::Rc<Guardian>>> = const { RefCell::new(None) };
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Started twice on purpose: the parent of the second copy is gone, so ending the bar's whole
    // process tree in Task Manager does not take the guardian with it.
    if let [flag, pid, window] = args.as_slice() {
        if flag == "--detach" {
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).args([pid, window]).spawn();
            }
            return;
        }
    }
    let parsed = match args.as_slice() {
        [pid, window] => pid.parse::<u32>().ok().zip(window.parse::<isize>().ok()),
        _ => None,
    };
    // Whatever happens below, the taskbar is put back before this process ends.
    std::panic::set_hook(Box::new(|p| {
        taskbar::apply(Mode::Shown, true);
        cornisa_config::note!("cornisa-guardian: {p}");
    }));
    if let Some((pid, window)) = parsed {
        if let Err(e) = run(pid, window) {
            cornisa_config::note!("cornisa-guardian: {e}");
        }
    }
    taskbar::apply(Mode::Shown, true);
}

fn run(pid: u32, bar: isize) -> Result<()> {
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid)?;
        // A pid can be reused: make sure the window belongs to that process.
        if process_id(hwnd(bar)) != pid {
            return Ok(());
        }
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: GUARDIAN_CLASS,
            ..Default::default()
        });
        // A hidden top-level window, not a message-only one: those get no broadcasts.
        let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let window =
            CreateWindowExW(ex, GUARDIAN_CLASS, w!("Cornisa"), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None)?;
        let g = std::rc::Rc::new(Guardian {
            window,
            bar: hwnd(bar),
            process,
            mode: Cell::new(Mode::Shown),
            all: Cell::new(false),
            hotkey: Cell::new(false),
            misses: Cell::new(0),
            rescuing: Cell::new(false),
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            shown_hook: RefCell::new(None),
        });
        GUARDIAN.set(Some(g.clone()));

        // A run that was killed along with its guardian may have left the taskbar hidden.
        taskbar::apply(Mode::Shown, true);
        g.hotkey.set(register_hotkey(window));
        let ready = if g.hotkey.get() { READY_OK } else { READY_NO_HOTKEY };
        let _ = PostMessageW(Some(g.bar), WM_HELLO, WPARAM(window.0 as usize), LPARAM(ready));
        g.message_loop();
        g.unhook();
        GUARDIAN.set(None);
        Ok(())
    }
}

unsafe fn register_hotkey(window: HWND) -> bool {
    // The previous guardian may still be on its way out.
    for _ in 0..10 {
        let keys = MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT;
        if unsafe { RegisterHotKey(Some(window), 1, keys, b'R' as u32) }.is_ok() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    false
}

impl Guardian {
    /// Sleep until there is a message or the bar's process ends, for whatever reason.
    fn message_loop(&self) {
        let mut msg = MSG::default();
        loop {
            unsafe {
                let woke = MsgWaitForMultipleObjects(Some(&[self.process]), false, INFINITE, QS_ALLINPUT);
                if woke != WAIT_EVENT(WAIT_OBJECT_0.0 + 1) {
                    return;
                }
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return;
                    }
                    DispatchMessageW(&msg);
                }
            }
        }
    }

    fn tell_bar(&self) {
        unsafe { _ = PostMessageW(Some(self.bar), WM_MODE, WPARAM(self.mode.get() as usize), LPARAM(0)) };
    }

    fn set_mode(&self, mode: Mode) {
        // Never hide the taskbar without a working way back.
        let mode = if self.hotkey.get() { mode } else { Mode::Shown };
        self.mode.set(mode);
        self.rescuing.set(false);
        self.misses.set(0);
        taskbar::apply(mode, self.all.get());
        unsafe {
            if mode == Mode::Shown {
                self.unhook();
                let _ = KillTimer(Some(self.window), TIMER_PING);
            } else {
                self.hook();
                SetTimer(Some(self.window), TIMER_PING, PING_EVERY_MS, None);
            }
        }
        self.tell_bar();
    }

    fn hook(&self) {
        self.unhook();
        let pid = taskbar::find().map_or(0, process_id);
        if pid != 0 {
            let (e, f) = (EVENT_OBJECT_SHOW, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
            *self.shown_hook.borrow_mut() = Some(unsafe { SetWinEventHook(e, e, None, Some(on_show), pid, 0, f) });
        }
    }

    fn unhook(&self) {
        if let Some(h) = self.shown_hook.borrow_mut().take() {
            unsafe { _ = UnhookWinEvent(h) };
        }
    }

    fn responds(&self) -> bool {
        let r = unsafe {
            SendMessageTimeoutW(self.bar, WM_NULL, WPARAM(0), LPARAM(0), SMTO_NORMAL, PING_WAIT_MS, None)
        };
        r.0 != 0
    }

    /// A frozen bar would stay painted over the taskbar, so it has to go. Its exit ends
    /// `message_loop`, and the taskbar is restored on the way out.
    ///
    /// It goes first: while it exists, requests to the taskbar pass through its tray window and
    /// would wait for it.
    fn end_bar(&self) {
        self.rescuing.set(true);
        taskbar::show_window();
        unsafe { _ = TerminateProcess(self.process, 2) };
    }

    fn ping(&self) {
        if self.responds() {
            self.misses.set(0);
            if self.mode.get() != Mode::Shown && taskbar::is_visible(self.all.get()) {
                taskbar::hide_window(self.all.get());
            }
            return;
        }
        self.misses.set(self.misses.get() + 1);
        if self.misses.get() >= MISSES {
            self.end_bar();
        }
    }

    fn emergency(&self) {
        self.rescuing.set(true);
        taskbar::show_window();
        if self.responds() {
            self.set_mode(Mode::Shown);
        } else {
            self.end_bar();
        }
    }
}

unsafe extern "system" fn on_show(_: HWINEVENTHOOK, _: u32, h: HWND, object: i32, child: i32, _: u32, _: u32) {
    if object == OBJID_WINDOW.0 && child == 0 && taskbar::is_taskbar(h) {
        with(|g| {
            if g.mode.get() != Mode::Shown && !g.rescuing.get() {
                taskbar::hide_window(g.all.get());
            }
        });
    }
}

fn with(f: impl FnOnce(&Guardian)) {
    let g = GUARDIAN.with_borrow(|g| g.clone());
    if let Some(g) = g {
        f(&g);
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => with(|g| g.emergency()),
        WM_SET_MODE => with(|g| {
            g.all.set(lp.0 != 0);
            g.set_mode(Mode::from_usize(wp.0));
        }),
        WM_TIMER if wp.0 == TIMER_PING => with(|g| g.ping()),
        WM_TIMER if wp.0 == TIMER_REHIDE => with(|g| {
            unsafe { _ = KillTimer(Some(h), TIMER_REHIDE) };
            if g.mode.get() != Mode::Shown {
                g.set_mode(g.mode.get());
            }
        }),
        // Signing out or shutting down: leave everything as it was.
        WM_ENDSESSION if wp.0 != 0 => taskbar::apply(Mode::Shown, true),
        _ => {
            with(|g| {
                // Explorer restarted with a new, visible taskbar. Let it finish starting.
                if msg == g.taskbar_created && msg != 0 {
                    unsafe { SetTimer(Some(h), TIMER_REHIDE, 1000, None) };
                }
            });
            return unsafe { DefWindowProcW(h, msg, wp, lp) };
        }
    }
    LRESULT(0)
}
