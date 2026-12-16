//! The bar's window and message loop. Nothing is polled: the thread sleeps in `GetMessage` and only
//! runs a frame loop while something is actually moving.

use crate::motion::Spring;
use crate::backdrop::Backdrop;
use crate::calendar::{self, Month};
use crate::popup::{self, Action, Body, Card, Hit, Page, Player, Popup, Quick, Row, Side};
use crate::render::{
    music_buttons, battery_glyph, net_glyph, sound_glyph, Button, WidgetBody, WidgetDraw, IconDraw, PopupDraw, Rect, Renderer, Scene, ICON, SHADOW, START,
};
use crate::board::Board;
use crate::pane::Pane;
use crate::prefs::Prefs;
use crate::start_menu::{Place, StartMenu};
use crate::switcher::Switcher;
use cornisa_config::{Align, Bars, Config, Edge, Pin, Widget as Kind, Windows};
use crate::guardian::Guardian;
use cornisa_shell::taskbar::{self, Mode};
use cornisa_shell::battery::{self, Battery};
use cornisa_shell::audio::{AppVolume, Audio, DEVICES_CHANGED};
use cornisa_shell::jump;
use cornisa_shell::media::{self, Command, Media};
use cornisa_shell::monitors::{self, Monitor};
use cornisa_shell::net::{Link, Net};
use cornisa_shell::start::{self, Power};
use cornisa_shell::stats::{self, Cpu, Gpu};
use cornisa_shell::thumbs::Thumb;
use cornisa_shell::win_key::Chord;
use cornisa_shell::{appbar::AppBar, apps, brightness, drops, guard, icons, intersects, net, tray, wallpaper, win_key, windows_list as wl, Pixels};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};
use windows::core::{w, Error, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::{GetDateFormatEx, GetTimeFormatEx, ENUM_DATE_FORMATS_FLAGS, TIME_NOSECONDS};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_HOSTBACKDROPBRUSH};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, DeleteObject, SetWindowRgn, RGN_OR,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, TerminateProcess,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ABN_POSCHANGED;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::UI::Composition::Compositor;

const WM_APPBAR: u32 = WM_APP + 1;
pub const WM_GUARDIAN_GONE: u32 = WM_APP + 2;
const WM_TRAY: u32 = WM_APP + 3;
const WM_NET: u32 = WM_APP + 4;
const WM_AUDIO: u32 = WM_APP + 5;
const WM_WALLPAPER_FRAME: u32 = WM_APP + 6;
const WM_MEDIA: u32 = WM_APP + 7;
const WM_CHORD: u32 = WM_APP + 8;
pub const WM_START_DATA: u32 = WM_APP + 9;
const TIMER_REFRESH: usize = 1;
const TIMER_CLOCK: usize = 2;
const TIMER_WALLPAPER: usize = 3;
const TIMER_EXPLORER: usize = 4;
const TIMER_REVEAL: usize = 5;
const TIMER_CONCEAL: usize = 6;
const TIMER_HOVER: usize = 7;
const TIMER_AWAY: usize = 8;
const TIMER_VOLUME: usize = 9;
const TIMER_STATS: usize = 10;
const TIMER_PLAYER: usize = 11;
const TIMER_MONITORS: usize = 12;

// Logical pixels.
/// The bar's thickness. Its real size comes from `App::scale`, which includes the user's choice.
const BAR: f32 = 56.0;
const CELL: f32 = 44.0;
const GAP: f32 = 2.0;
/// Buttons of the system area.
const BUTTON: f32 = 34.0;
/// Widths of the widgets, and the space between them.
const MUSIC: f32 = 196.0;
const METER: f32 = 50.0;
const WIDGET_GAP: f32 = 4.0;
/// Volume change of one wheel notch.
const NOTCH: f32 = 0.04;
/// And of a press of a volume key, in notches.
const KEY_STEP: f32 = 0.5;
/// Room above the bar for its panel. Clicks there reach whatever is behind: see `update_region`.
const ABOVE: f32 = popup::MAX_H + popup::LIFT;
/// A window flashes to ask for the user.
const HSHELL_FLASH: u32 = 0x8006;
/// How long a hidden bar comes out when that happens, ms.
const CALL_SHOWN: u32 = 4000;
/// How long files rest on an icon before its window comes forward, ms.
const CARRY_WAIT: u32 = 500;
/// How far the pointer moves before a press becomes a drag.
const DRAG: f32 = 7.0;
/// What stays at the screen edge to catch the pointer while the bar is hidden, physical px.
const EDGE: i32 = 2;

/// The system area, left to right.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sys {
    Tray,
    Net,
    Sound,
    Battery,
    Clock,
    /// These two are at the other end, before the applications.
    Start,
    Search,
}

const SYSTEM: [Sys; 7] = [Sys::Tray, Sys::Net, Sys::Sound, Sys::Battery, Sys::Clock, Sys::Start, Sys::Search];

impl Sys {
    /// Owner name of its panel; applications never start with '#'.
    fn owner(self) -> &'static str {
        ["#tray", "#quick", "#quick", "#quick", "#calendar", "#start", "#start"][self as usize]
    }
    fn tip_owner(self) -> &'static str {
        ["#tip-tray", "#tip-net", "#tip-sound", "#tip-battery", "#tip-clock", "#tip-start", "#tip-search"][self as usize]
    }
}

/// What the pointer is on.
#[derive(Clone, Copy, PartialEq)]
enum Spot {
    Item(usize),
    Widget(usize),
    Sys(Sys),
}

#[derive(Clone)]
pub enum Event {
    /// Windows may have changed. Bursts are merged by a short timer.
    Changed,
    Refresh,
    Clock,
    WallpaperSoon,
    Wallpaper,
    Display,
    AppBarMoved,
    ExplorerSoon,
    Explorer,
    /// The guardian is ready: its window, and whether the emergency shortcut works.
    Hello(isize, bool),
    GuardianGone,
    Mode(Mode),
    ModeIs(Mode),
    Reveal,
    Conceal,
    Move(f32, f32),
    Leave,
    /// Something is carried over the bar, in screen px; `None` once it is gone.
    Carry(Option<(i32, i32)>),
    Down(f32, f32),
    Up(f32, f32),
    Middle(f32, f32),
    Context(f32, f32),
    /// The pointer rested on an icon.
    Hover,
    /// The pointer has been away from the panel for a while.
    Away,
    Key(u16),
    /// Another window took the keyboard.
    Deactivated,
    CaptureLost,
    /// Wheel notches, and the pointer in screen px.
    Wheel(f32, i32, i32),
    /// The volume panel has been up long enough.
    VolumeDone,
    Tray,
    Net,
    /// Plugged in or not, or quite another level.
    Battery,
    Audio(usize),
    /// The animated wallpaper moved.
    WallpaperFrame,
    Media,
    /// Time to read the meters.
    Stats,
    /// The song advances on the open panel.
    PlayerTick,
    /// Screens were connected, removed or rearranged.
    Monitors,
    /// Open or close the Start menu; `true` for search.
    Start(bool),
    /// Open Cornisa's settings.
    Prefs,
    /// A shortcut of one of Windows' menus, or a click that does the same.
    Chord(Chord),
    /// Win and a digit: place on the bar from 0, and whether to open another window.
    Number(usize, bool),
    /// A window of ours has something new to show.
    StartData,
    Char(u16),
    /// Another bar, with this window, changed the settings.
    Config(isize, Box<Config>),
}

thread_local! {
    // The window procedure only queues: almost any Win32 call can re-enter it.
    /// With the window each event is for; 0 = every bar.
    static EVENTS: RefCell<VecDeque<(isize, Event)>> = const { RefCell::new(VecDeque::new()) };
    /// Windows by when they were last in front. What is always on top must not come first in Alt+Tab.
    static RECENT: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
    /// Windows asking for the user, until they come to the front.
    static CALLING: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
    /// The meters are the same on every screen: read once for all.
    static METERS: RefCell<Meters> = RefCell::new(Meters::default());
    static SHELL_MESSAGE: Cell<u32> = const { Cell::new(0) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
    static RELOAD: Cell<u32> = const { Cell::new(0) };
}

/// Windows runs hooks and sent messages inside `GetMessage` without returning from it, so a queued
/// event has to wake the loop itself or it would wait for some unrelated message.
pub fn push(to: isize, e: Event) {
    let first = EVENTS.with_borrow_mut(|q| {
        q.push_back((to, e));
        q.len() == 1
    });
    if first {
        unsafe { _ = PostThreadMessageW(GetCurrentThreadId(), WM_NULL, WPARAM(0), LPARAM(0)) };
    }
}

/// The window to give the keyboard back to: the one in front, or the last that was when it is ours.
pub fn outside() -> isize {
    let fg = unsafe { GetForegroundWindow() };
    if is_ours(fg) { RECENT.with_borrow(|r| r.first().copied().unwrap_or(0)) } else { fg.0 as isize }
}

#[derive(Default)]
struct Meters {
    cpu: Cpu,
    /// Only for those who show it: its counters take some memory.
    gpu: Option<Gpu>,
    values: [Option<f32>; 3],
    memory: stats::Memory,
    read: Option<Instant>,
}

impl Meters {
    fn read(&mut self, gpu: bool) -> [Option<f32>; 3] {
        // Several bars ask at about the same time.
        if self.read.is_some_and(|t| t.elapsed().as_millis() < 900) {
            return self.values;
        }
        self.read = Some(Instant::now());
        if !gpu {
            self.gpu = None;
        } else if self.gpu.is_none() {
            self.gpu = Some(Gpu::new());
        }
        self.memory = stats::memory();
        let ram = self.memory.used as f32 / self.memory.total.max(1) as f32 * 100.0;
        // Right after starting there is nothing to compare with: keep the last figures.
        let cpu = self.cpu.read().or(self.values[0]);
        self.values = [cpu, self.gpu.as_ref().and_then(|g| g.read()), Some(ram)];
        self.values
    }
}

struct WidgetState {
    kind: Kind,
    /// Relative to the bar's left edge.
    x: Spring,
    /// 0 when it has nothing to show, like music when nothing plays.
    w: Spring,
    hover: Spring,
}

impl WidgetState {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            x: Spring::new(f32::NAN, 320.0, 0.12),
            w: Spring::new(0.0, 320.0, 0.12),
            hover: Spring::new(0.0, 300.0, 0.0),
        }
    }
}

/// A widget in the hand.
struct Held {
    kind: Kind,
    from: (f32, f32),
    grip: f32,
    moving: bool,
}

/// An application: pinned, open or both.
struct Item {
    app: apps::App,
    pinned: bool,
    windows: Vec<isize>,
    /// At least one window is not minimized.
    on_screen: bool,
    /// The window asking for the user.
    calling: Option<isize>,
    /// How lit it is for that.
    call: Spring,
    /// Kept to upload the icon again after the graphics device is lost.
    pixels: Option<Pixels>,
    icon: Option<ID2D1Bitmap1>,
    /// Relative to the bar's left edge.
    x: Spring,
    scale: Spring,
    hover: Spring,
    opacity: Spring,
}

struct Drag {
    /// Id of the application being dragged.
    id: String,
    from: (f32, f32),
    /// Pointer position inside the icon's cell.
    grip: f32,
    moving: bool,
}

/// One bar, on one screen.
struct App {
    hwnd: HWND,
    /// The bar of the primary screen also deals with the guardian.
    main: bool,
    /// Name of its screen.
    screen: String,
    start_open: bool,
    widgets: Vec<WidgetState>,
    held: Option<Held>,
    hot_widget: Option<usize>,
    pressed_widget: Option<usize>,
    /// Button of the music widget under the pointer.
    music_button: Option<usize>,
    media: Option<Media>,
    listening: bool,
    /// Uploaded album cover, and its revision.
    art: Option<(u32, Option<ID2D1Bitmap1>)>,
    meters: [Option<f32>; 3],
    ticking: bool,
    cfg: Config,
    compositor: Compositor,
    renderer: Option<Renderer>,
    appbar: Option<AppBar>,
    monitor: RECT,
    /// The window, in screen px. It spans the monitor; its region is cut to the bar.
    frame: RECT,
    region: Vec<RECT>,
    scale: f32,
    items: Vec<Item>,
    active: isize,
    bar_x: Spring,
    bar_w: Spring,
    blob_left: Spring,
    blob_right: Spring,
    blob_shown: bool,
    lens: Spring,
    light: Spring,
    light_at: (f32, f32),
    tracking: bool,
    hot: Option<usize>,
    pressed: Option<usize>,
    drag: Option<Drag>,
    popup: Option<Popup>,
    /// The pointer carries files or the like from another program.
    carrying: bool,
    /// The icon was just clicked: no preview until the pointer goes elsewhere.
    quiet: bool,
    /// The panel is about to close unless the pointer comes back.
    leaving: bool,
    /// Recent files and tasks of the application whose menu is open.
    jump: Vec<jump::Item>,
    /// Those still being read, for the application with this id.
    reading: Option<(String, Receiver<jump::List>)>,
    /// The window in front before a menu took the keyboard.
    before_menu: isize,
    /// Asking a window for its application is slow, and the answer does not change.
    known: HashMap<isize, apps::App>,
    titles: HashMap<isize, String>,
    audio: Option<Audio>,
    level: Option<(f32, bool)>,
    /// Sound of the application under the pointer, looked up at the first wheel notch.
    mixer: Option<(String, Option<AppVolume>)>,
    net: Net,
    battery: Option<Battery>,
    /// What the panel of network and sound shows.
    page: Page,
    /// Uploaded tray icons, by key and revision.
    tray: HashMap<u64, (u32, Option<ID2D1Bitmap1>)>,
    last_tray_click: Option<(u64, Instant)>,
    hot_sys: Option<Sys>,
    pressed_sys: Option<Sys>,
    sys_hover: [Spring; 7],
    /// Brightness of a laptop's own screen, 0..=1.
    bright: Option<f32>,
    /// The slider in the hand.
    sliding: Option<Hit>,
    /// The wallpaper is drawn by another program, and may move.
    live: bool,
    backdrop: Option<Backdrop>,
    /// The bar's top edge in the window, logical pixels.
    bar_y: f32,
    time: String,
    date: String,
    clock_w: f32,
    hidden: bool,
    /// A menu of ours is open on this screen: the bar shows with it, even over a game.
    called: bool,
    dirty: bool,
    moving: bool,
    follow: Option<(u32, HWINEVENTHOOK)>,
    guardian: Guardian,
    /// What the guardian last did with the Windows taskbar.
    mode: Mode,
    /// 1 = in place, 0 = slid out of the screen.
    shown: Spring,
    reveal_pending: bool,
}

pub fn run() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _mutex = CreateMutexW(None, true, w!("Local\\Cornisa.Bar"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        // The compositor needs a dispatcher queue on its thread.
        let _queue = CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        })?;

        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = w!("Cornisa.Bar");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class,
            ..Default::default()
        });
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("Cornisa.Start"),
            ..Default::default()
        });
        SHELL_MESSAGE.set(RegisterWindowMessageW(w!("SHELLHOOK")));
        TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        RELOAD.set(RegisterWindowMessageW(guard::RELOAD));

        let mut hub = Hub { compositor: Compositor::new()?, bars: Vec::new(), start: None, panes: Vec::new() };
        let mut cfg = Config::load();
        for p in &mut cfg.pinned {
            if let Some(t) = apps::instead_of(&p.target) {
                (p.id, p.target) = (apps::id_of(&t), t);
            }
        }
        hub.add(None, cfg)?;
        // Window list changes, straight from the shell. One bar hears them for all.
        let _ = RegisterShellHookWindow(hub.bars[0].hwnd);
        let hook = |min, max| {
            SetWinEventHook(min, max, None, Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS)
        };
        let hooks = [
            hook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            hook(EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
            hook(EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            hook(EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ];
        hub.match_screens();
        hub.bars[0].guardian.start();
        win_key::listen(hub.bars[0].hwnd, WM_CHORD);
        hub.main_loop();

        for h in hooks {
            let _ = UnhookWinEvent(h);
        }
        // Gives back the screen space, the hooks and the windows.
        drop(hub);
        // Nothing is left to save, and unloading the graphics driver and the rest takes Windows a
        // second, which the user would spend without any taskbar.
        let _ = TerminateProcess(GetCurrentProcess(), 0);
        Ok(())
    }
}

fn create_start_window(title: PCWSTR) -> Result<HWND> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let ex = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        let class = w!("Cornisa.Start");
        let hwnd = CreateWindowExW(ex, class, title, WS_POPUP, 0, 0, 10, 10, None, None, Some(instance), None)?;
        let on = 1i32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &on as *const _ as *const _, 4);
        Ok(hwnd)
    }
}

fn create_window() -> Result<HWND> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let ex = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
        let (class, title) = (w!("Cornisa.Bar"), w!("Cornisa"));
        let hwnd = CreateWindowExW(ex, class, title, WS_POPUP, 0, 0, 10, 10, None, None, Some(instance), None)?;
        let on = 1i32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &on as *const _ as *const _, 4);
        Ok(hwnd)
    }
}

/// All the bars. They share the thread, the graphics device and the settings.
struct Hub {
    compositor: Compositor,
    /// The first one is always the primary screen's.
    bars: Vec<App>,
    start: Option<StartMenu>,
    /// The other menus of ours that are open or fading out.
    panes: Vec<Box<dyn Pane>>,
}

impl Hub {
    /// `screen`: `None` for the bar that follows the primary screen.
    fn add(&mut self, screen: Option<String>, cfg: Config) -> Result<()> {
        let hwnd = create_window()?;
        let mut app = App::new(hwnd, self.compositor.clone(), screen, cfg)?;
        let me = hwnd.0 as isize;
        if let Err(e) = drops::listen(hwnd, move |at| push(me, Event::Carry(at))) {
            cornisa_config::note!("cornisa: files cannot be carried over the bar: {e}");
        }
        app.sync_widgets();
        app.refresh();
        app.settle();
        app.render();
        tray::listen(hwnd, WM_TRAY);
        net::listen(hwnd, WM_NET);
        if !app.hidden {
            unsafe { _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        }
        self.bars.push(app);
        Ok(())
    }

    /// `to`: the bar whose button was clicked, or 0 for the Windows key.
    fn toggle_start(&mut self, to: isize, search: bool) {
        if let Some(s) = self.start.as_mut().filter(|s| !s.closing()) {
            return s.close(true);
        }
        let place = self.bars[self.bar_for(to)].beside(None);
        // The old one may still be fading out.
        self.start = None;
        let opened = create_start_window(w!("Inicio"))
            .and_then(|w| StartMenu::new(w, &self.compositor, self.bars[0].cfg.clone(), place, search));
        match opened {
            Ok(s) => self.start = Some(s),
            Err(e) => cornisa_config::note!("cornisa: no Start menu: {e}"),
        }
        for b in &mut self.bars {
            b.close_popup();
        }
    }

    /// The bar with this window, else the one on the screen of the pointer.
    fn bar_for(&self, to: isize) -> usize {
        let mut p = POINT::default();
        unsafe { _ = GetCursorPos(&mut p) };
        let under = |b: &App| p.x >= b.monitor.left && p.x < b.monitor.right && p.y >= b.monitor.top && p.y < b.monitor.bottom;
        let clicked = self.bars.iter().position(|b| b.hwnd.0 as isize == to);
        clicked.or_else(|| self.bars.iter().position(under)).unwrap_or(0)
    }

    /// The shortcuts to take from Windows now. Over a game in full screen the volume stays Windows':
    /// showing the bar for it would take the screen from the game.
    fn shortcuts(&self) -> u32 {
        if std::env::var_os("CORNISA_TEST").is_some() {
            return 0;
        }
        let (c, bar) = (&self.bars[0].cfg, self.bars.iter().any(|b| !b.hidden));
        let sound = self.bars[0].level.is_some();
        let all = [
            (Chord::Start, c.win_key),
            (Chord::Quick, c.menus.quick),
            (Chord::Tools, c.menus.tools),
            (Chord::Notices, c.menus.notices),
            (Chord::Clipboard, c.menus.clipboard),
            (Chord::Next, c.menus.switcher),
            (Chord::Louder, c.menus.volume && bar && sound),
            (Chord::App, c.menus.numbers),
        ];
        all.iter().filter(|(_, on)| *on).map(|(c, _)| c.bit()).sum()
    }

    fn chord(&mut self, to: isize, c: Chord) {
        let at = self.bar_for(to);
        match c {
            Chord::Start => self.toggle_start(to, false),
            Chord::Quick | Chord::Tools => {
                self.bars[at].call(true);
                self.bars[at].chord(c);
            }
            Chord::Louder | Chord::Quieter | Chord::Mute => {
                let at = if self.bars[at].hidden { self.bars.iter().position(|b| !b.hidden) } else { Some(at) };
                if let Some(i) = at {
                    self.bars[i].chord(c);
                }
            }
            Chord::Notices | Chord::Clipboard => {
                if let Some(p) = self.panes.iter_mut().find(|p| p.chord() == Some(c) && !p.stage().closing()) {
                    return p.stage_mut().close(true);
                }
                let place = self.bars[at].beside((c == Chord::Notices).then_some(Sys::Clock));
                let cfg = self.bars[0].cfg.clone();
                let title = if c == Chord::Notices { w!("Notificaciones") } else { w!("Portapapeles") };
                let made = create_start_window(title).and_then(|w| Board::new(w, &self.compositor, &cfg, place, c));
                self.opened(made.map(|b| Box::new(b) as Box<dyn Pane>));
            }
            _ => {
                let open = self.panes.iter_mut().find(|p| p.chord() == Some(Chord::Next) && !p.stage().closing());
                match open {
                    Some(p) => p.handle(Event::Chord(c)),
                    None if matches!(c, Chord::Next | Chord::Back) => self.switch(at, c),
                    // Alt was released before there was anything to show.
                    None => {}
                }
            }
        }
    }

    /// Alt+Tab.
    fn switch(&mut self, at: usize, c: Chord) {
        let mut list = wl::list();
        RECENT.with_borrow(|r| list.sort_by_key(|w| r.iter().position(|h| *h == w.hwnd).unwrap_or(usize::MAX)));
        let n = list.len();
        let first = list.first().is_some_and(|w| w.hwnd == unsafe { GetForegroundWindow() }.0 as isize);
        let chosen = match c {
            _ if n == 0 => return win_key::switch_ended(),
            Chord::Back => n - 1,
            // From the desktop, the last used window; else the one before this.
            _ => (first as usize).min(n - 1),
        };
        // A quick tap: no time to show anything.
        if !win_key::alt_is_down() && std::env::var_os("CORNISA_TEST").is_none() {
            win_key::switch_ended();
            return wl::activate_or_minimize(list[chosen].hwnd, false);
        }
        let items = self.bars.iter().flat_map(|b| &b.items);
        let icons = items.flat_map(|i| i.windows.iter().filter_map(|w| Some((*w, i.icon.clone()?)))).collect();
        let (cfg, bar) = (&self.bars[0].cfg, &self.bars[at]);
        let made = create_start_window(w!("Cambiar de ventana"))
            .and_then(|w| Switcher::new(w, &self.compositor, cfg, bar.monitor, bar.scale / bar.zoom(), list, icons, chosen));
        if made.is_err() {
            win_key::switch_ended();
        }
        self.opened(made.map(|b| Box::new(b) as Box<dyn Pane>));
    }

    /// Open the settings, or bring them back to the middle of the screen.
    fn prefs(&mut self, to: isize) {
        self.panes.retain(|p| p.chord().is_some());
        let (cfg, bar) = (&self.bars[0].cfg, &self.bars[self.bar_for(to)]);
        let (scale, several) = (bar.scale / bar.zoom(), monitors::all().len() > 1);
        let made = create_start_window(w!("Ajustes de Cornisa"))
            .and_then(|w| Prefs::new(w, &self.compositor, cfg, bar.monitor, scale, several));
        self.opened(made.map(|p| Box::new(p) as Box<dyn Pane>));
    }

    /// The screen changed. A game in full screen does that when it lets go, right after one of our
    /// menus opens over it: the menu stays, or opens again when its place is no longer the same.
    /// False when nothing is left to do about this window.
    fn moved(&mut self, to: isize) -> bool {
        let window = wl::hwnd(to);
        let again = if let Some(s) = self.start.as_mut().filter(|s| s.window == window) {
            if s.screen == monitors::under(window) || s.closing() {
                return false;
            }
            s.close(false);
            Some(Event::Start(s.searching))
        } else if let Some(p) = self.panes.iter_mut().find(|p| p.stage().window == window) {
            if p.stage().screen == monitors::under(window) || p.stage().closing() {
                return false;
            }
            match p.chord() {
                Some(c @ (Chord::Notices | Chord::Clipboard)) => {
                    p.stage_mut().close(false);
                    Some(Event::Chord(c))
                }
                _ => return true,
            }
        } else {
            return true;
        };
        for b in &mut self.bars {
            b.place();
        }
        if let Some(e) = again {
            push(0, e);
        }
        false
    }

    fn opened(&mut self, made: Result<Box<dyn Pane>>) {
        match made {
            Ok(p) => self.panes.push(p),
            Err(e) => cornisa_config::note!("cornisa: menu not opened: {e}"),
        }
        for b in &mut self.bars {
            b.close_popup();
        }
    }

    /// Have a bar on each screen that should have one, and no others.
    fn match_screens(&mut self) {
        let cfg = self.bars[0].cfg.clone();
        let wanted: Vec<String> = match cfg.bars {
            Bars::Primary => Vec::new(),
            Bars::All => monitors::all().into_iter().filter(|m| !m.primary).map(|m| m.name).collect(),
        };
        let mut i = 1;
        while i < self.bars.len() {
            if wanted.contains(&self.bars[i].screen) {
                i += 1;
            } else {
                self.bars.remove(i);
            }
        }
        for name in wanted {
            if !self.bars[1..].iter().any(|b| b.screen == name) {
                let mode = self.bars[0].mode;
                match self.add(Some(name), cfg.clone()) {
                    Ok(()) => self.bars.last_mut().expect("just added").mode_changed(mode),
                    Err(e) => cornisa_config::note!("cornisa: no bar on a screen: {e}"),
                }
            }
        }
    }

    fn main_loop(&mut self) {
        let mut msg = MSG::default();
        let mut last = Instant::now();
        loop {
            win_key::set_enabled(self.shortcuts());
            let moving = self.bars.iter().any(|b| b.moving)
                || self.start.as_ref().is_some_and(|s| s.moving)
                || self.panes.iter().any(|p| p.stage().moving);
            unsafe {
                if moving {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        if msg.message == WM_QUIT {
                            return;
                        }
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                } else {
                    if GetMessageW(&mut msg, None, 0, 0).0 <= 0 {
                        return;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            while let Some((to, e)) = EVENTS.with_borrow_mut(|q| q.pop_front()) {
                if let Event::Start(search) = e {
                    self.toggle_start(to, search);
                    continue;
                }
                if let Event::Chord(c) = e {
                    self.chord(to, c);
                    continue;
                }
                if let Event::Number(place, new) = e {
                    let at = self.bar_for(to);
                    self.bars[at].number(place, new);
                    continue;
                }
                if let Event::Prefs = e {
                    self.prefs(to);
                    continue;
                }
                if matches!(e, Event::Display) && !self.moved(to) {
                    continue;
                }
                if let Event::Config(..) = e {
                    self.panes.iter_mut().for_each(|p| p.handle(e.clone()));
                }
                if let Some(p) = self.panes.iter_mut().find(|p| p.stage().window.0 as isize == to) {
                    p.handle(e);
                    continue;
                }
                let screens = matches!(e, Event::Monitors | Event::Config(..));
                if let Some(s) = self.start.as_mut().filter(|s| s.window.0 as isize == to || (to == 0 && screens)) {
                    s.handle(e.clone());
                }
                for b in self.bars.iter_mut().filter(|b| to == 0 || b.hwnd.0 as isize == to) {
                    b.handle(e.clone());
                }
                if screens {
                    self.match_screens();
                }
            }
            let now = Instant::now();
            // After a rest, the first frame must not jump by the whole idle time.
            let dt = if moving { (now - last).as_secs_f32() } else { 1.0 / 240.0 };
            last = now;
            if let Some(s) = &mut self.start {
                s.step(dt);
                if s.moving || s.dirty {
                    s.render();
                }
                if s.gone() {
                    self.start = None;
                }
                let open = self.start.as_ref().is_some_and(|s| !s.closing());
                for b in &mut self.bars {
                    b.dirty |= b.start_open != open;
                    b.start_open = open;
                }
            }
            for p in &mut self.panes {
                let moving = p.step(dt);
                p.stage_mut().moving = moving;
                if moving || p.stage().dirty {
                    p.render();
                }
            }
            self.panes.retain(|p| !p.stage().gone());
            let mut open: Vec<RECT> = self.start.iter().filter(|s| !s.closing()).map(|s| s.screen).collect();
            let menus = self.panes.iter().filter(|p| !p.stage().closing() && p.chord() != Some(Chord::Next));
            open.extend(menus.map(|p| p.stage().screen));
            for b in &mut self.bars {
                b.call(b.stays_open() || open.contains(&b.monitor));
                b.moving = b.step(dt) && !b.hidden;
                if b.moving || b.dirty {
                    b.render();
                }
            }
        }
    }
}

unsafe extern "system" fn on_event(_: HWINEVENTHOOK, event: u32, h: HWND, object: i32, child: i32, _: u32, _: u32) {
    if object == OBJID_WINDOW.0 && child == 0 && !h.is_invalid() {
        if event == EVENT_SYSTEM_FOREGROUND {
            RECENT.with_borrow_mut(|r| {
                r.retain(|w| *w != h.0 as isize);
                r.insert(0, h.0 as isize);
                r.truncate(200);
            });
        }
        push(0, Event::Changed);
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (x, y) = ((lp.0 & 0xffff) as i16 as f32, ((lp.0 >> 16) & 0xffff) as i16 as f32);
    let me = h.0 as isize;
    match msg {
        WM_MOUSEMOVE => push(me, Event::Move(x, y)),
        WM_MOUSELEAVE => push(me, Event::Leave),
        WM_LBUTTONDOWN => push(me, Event::Down(x, y)),
        WM_LBUTTONUP => push(me, Event::Up(x, y)),
        WM_RBUTTONUP => push(me, Event::Context(x, y)),
        WM_MBUTTONUP => push(me, Event::Middle(x, y)),
        WM_CAPTURECHANGED => push(me, Event::CaptureLost),
        WM_KEYDOWN => push(me, Event::Key(wp.0 as u16)),
        WM_CHAR => push(me, Event::Char(wp.0 as u16)),
        WM_CHORD => {
            match Chord::from_number(wp.0) {
                Some(Chord::App) => push(0, Event::Number(lp.0 as usize % win_key::NEW, lp.0 as usize >= win_key::NEW)),
                Some(c) => push(0, Event::Chord(c)),
                None => {}
            }
        }
        // Alt alone would put the window into a menu mode nobody sees.
        WM_SYSCOMMAND if wp.0 as u32 & 0xfff0 == SC_KEYMENU => {}
        WM_START_DATA => push(me, Event::StartData),
        WM_ACTIVATE if wp.0 as u32 & 0xffff == WA_INACTIVE => push(me, Event::Deactivated),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER => match wp.0 {
            TIMER_REFRESH => push(me, Event::Refresh),
            TIMER_CLOCK => push(me, Event::Clock),
            TIMER_WALLPAPER => push(me, Event::Wallpaper),
            TIMER_EXPLORER => push(me, Event::Explorer),
            TIMER_REVEAL => push(me, Event::Reveal),
            TIMER_CONCEAL => push(me, Event::Conceal),
            TIMER_HOVER => push(me, Event::Hover),
            TIMER_AWAY => push(me, Event::Away),
            TIMER_VOLUME => push(me, Event::VolumeDone),
            TIMER_STATS => push(me, Event::Stats),
            TIMER_PLAYER => push(me, Event::PlayerTick),
            TIMER_MONITORS => push(me, Event::Monitors),
            _ => {}
        },
        WM_TIMECHANGE => push(me, Event::Clock),
        WM_DISPLAYCHANGE | WM_DPICHANGED => push(me, Event::Display),
        WM_SETTINGCHANGE if wp.0 as u32 == SPI_SETDESKWALLPAPER.0 => push(me, Event::WallpaperSoon),
        WM_APPBAR if wp.0 as u32 == ABN_POSCHANGED => push(me, Event::AppBarMoved),
        WM_APPBAR => push(me, Event::Changed),
        guard::WM_HELLO => push(me, Event::Hello(wp.0 as isize, lp.0 == guard::READY_OK)),
        guard::WM_MODE => push(me, Event::Mode(Mode::from_usize(wp.0))),
        WM_MOUSEWHEEL => push(me, Event::Wheel((wp.0 >> 16) as i16 as f32 / 120.0, x as i32, y as i32)),
        WM_TRAY => push(me, Event::Tray),
        WM_NET => push(me, Event::Net),
        WM_POWERBROADCAST => {
            push(me, Event::Battery);
            return LRESULT(1);
        }
        WM_AUDIO => push(me, Event::Audio(wp.0)),
        WM_MEDIA => push(me, Event::Media),
        WM_WALLPAPER_FRAME => push(me, Event::WallpaperFrame),
        WM_GUARDIAN_GONE => push(me, Event::GuardianGone),
        // Closing one bar closes Cornisa; a bar whose screen goes away is destroyed without this.
        WM_CLOSE => unsafe { PostQuitMessage(0) },
        _ if msg == RELOAD.get() && msg != 0 => {
            if let Some(c) = Config::read() {
                push(0, Event::Config(0, Box::new(c)));
            }
        }
        _ if msg == TASKBAR_CREATED.get() && msg != 0 => push(me, Event::ExplorerSoon),
        _ if msg == SHELL_MESSAGE.get() && msg != 0 => {
            if wp.0 as u32 == HSHELL_FLASH {
                // A dialog calls for its owner, which is the one on the bar.
                let root = unsafe { GetAncestor(wl::hwnd(lp.0), GA_ROOTOWNER) }.0 as isize;
                CALLING.with_borrow_mut(|c| {
                    if root != 0 && !c.contains(&root) {
                        c.push(root);
                    }
                });
            }
            push(0, Event::Changed);
        }
        _ => return unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
    LRESULT(0)
}

fn is_ours(h: HWND) -> bool {
    wl::process_id(h) == unsafe { GetCurrentProcessId() }
}

impl App {
    fn new(hwnd: HWND, compositor: Compositor, screen: Option<String>, cfg: Config) -> Result<Self> {
        let mut app = App {
            hwnd,
            main: screen.is_none(),
            screen: screen.unwrap_or_default(),
            start_open: false,
            widgets: Vec::new(),
            held: None,
            hot_widget: None,
            pressed_widget: None,
            music_button: None,
            media: None,
            listening: false,
            art: None,
            meters: [None; 3],
            ticking: false,
            cfg,
            compositor,
            renderer: None,
            appbar: AppBar::register(hwnd, WM_APPBAR),
            monitor: RECT::default(),
            frame: RECT::default(),
            region: Vec::new(),
            scale: 1.0,
            items: Vec::new(),
            active: 0,
            bar_x: Spring::new(0.0, 320.0, 0.12),
            bar_w: Spring::new(0.0, 320.0, 0.12),
            blob_left: Spring::new(0.0, 420.0, 0.22),
            blob_right: Spring::new(0.0, 420.0, 0.22),
            blob_shown: false,
            lens: Spring::new(1.0, 160.0, 0.0),
            light: Spring::new(0.0, 260.0, 0.0),
            light_at: (0.0, 0.0),
            tracking: false,
            hot: None,
            pressed: None,
            drag: None,
            popup: None,
            carrying: false,
            quiet: false,
            leaving: false,
            jump: Vec::new(),
            reading: None,
            before_menu: 0,
            known: HashMap::new(),
            titles: HashMap::new(),
            audio: Audio::new(hwnd, WM_AUDIO).inspect_err(|e| cornisa_config::note!("cornisa: no sound: {e}")).ok(),
            level: None,
            mixer: None,
            net: Net::default(),
            battery: battery::state(),
            page: Page::Main,
            tray: HashMap::new(),
            last_tray_click: None,
            hot_sys: None,
            pressed_sys: None,
            sys_hover: [Spring::new(0.0, 300.0, 0.0); 7],
            bright: None,
            sliding: None,
            live: false,
            backdrop: None,
            bar_y: 0.0,
            time: String::new(),
            date: String::new(),
            clock_w: 60.0,
            hidden: false,
            called: false,
            dirty: true,
            moving: false,
            follow: None,
            guardian: Guardian::new(hwnd),
            mode: Mode::Shown,
            shown: Spring::new(1.0, 300.0, 0.05),
            reveal_pending: false,
        };
        app.place();
        app.rebuild_renderer()?;
        app.load_pins();
        app.level = app.audio.as_ref().and_then(|a| a.level());
        app.tick_clock();
        Ok(app)
    }

    /// Find the monitor and its scale, then take the strip.
    fn place(&mut self) {
        let all = monitors::all();
        let found = all.iter().find(|m| if self.main { m.primary } else { m.name == self.screen });
        // A screen that has just gone: `match_screens` will remove this bar.
        let Some(Monitor { rect, .. }) = found.or(all.first()) else { return };
        self.monitor = *rect;
        unsafe {
            // Moving first gives the window the right monitor's DPI.
            let f = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE;
            let _ = SetWindowPos(self.hwnd, None, self.monitor.left, self.monitor.top, 0, 0, f);
            self.scale = GetDpiForWindow(self.hwnd).max(96) as f32 / 96.0 * self.zoom();
        }
        self.reserve();
    }

    /// Reserve the strip at the bottom of the screen and put the window over it.
    fn reserve(&mut self) {
        let px = |v: f32| (v * self.scale).round() as i32;
        let (margin, top) = (self.margin(), self.cfg.edge == Edge::Top);
        let strip = px(BAR + 2.0 * margin);
        let rc = match &self.appbar {
            // Two pretended halves of a screen share its edge: only one can reserve it.
            _ if !self.main && std::env::var_os("CORNISA_TEST_SPLIT").is_some() => self.monitor,
            Some(a) if top => a.reserve_top(self.monitor, if self.slides() { 0 } else { strip }),
            Some(a) if self.mode == Mode::Shown => a.reserve_bottom(self.monitor, strip),
            Some(a) => a.reserve_over_taskbar(self.monitor, if self.slides() { 0 } else { strip }),
            None => self.monitor,
        };
        let size = px(BAR + margin + SHADOW + ABOVE);
        let f = if top { RECT { bottom: rc.top + size, ..rc } } else { RECT { top: rc.bottom - size, ..rc } };
        // On a whole pixel, so the bar's edges stay sharp.
        let y = if top { px(margin) } else { size - px(margin) - px(BAR) };
        self.bar_y = y as f32 / self.scale;
        unsafe {
            let (w, h) = (f.right - f.left, f.bottom - f.top);
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), f.left, f.top, w, h, SWP_NOACTIVATE);
        }
        self.frame = f;
    }

    /// The user's size, over the standard one.
    fn zoom(&self) -> f32 {
        self.cfg.height / BAR
    }

    /// Gap to the screen edge. It is the user's own figure, so it does not grow with the bar.
    fn margin(&self) -> f32 {
        self.cfg.margin / self.zoom()
    }

    /// Where panels open.
    fn side(&self) -> Side {
        match self.cfg.edge {
            Edge::Bottom => Side::Above(self.bar_y),
            Edge::Top => Side::Below(self.bar_y + BAR),
        }
    }

    /// Is the bar hiding itself? Only once the Windows taskbar is out of the way.
    fn slides(&self) -> bool {
        self.cfg.autohide && self.mode == Mode::Released
    }

    fn wanted_mode(&self) -> Mode {
        // With the bar at the top, the hidden taskbar must not keep its strip at the bottom either.
        match (self.cfg.hide_taskbar, self.cfg.autohide || self.cfg.edge == Edge::Top) {
            (false, _) => Mode::Shown,
            (true, false) => Mode::Hidden,
            (true, true) => Mode::Released,
        }
    }

    /// The taskbar came or went: move to the right place.
    fn mode_changed(&mut self, mode: Mode) {
        self.mode = mode;
        let before = self.frame;
        self.reserve();
        if before != self.frame {
            self.load_wallpaper();
        }
        if self.slides() {
            self.conceal_soon();
        } else {
            self.shown.target = 1.0;
        }
        self.refresh();
    }

    /// A menu of ours opened or closed on this screen.
    fn call(&mut self, called: bool) {
        if called != self.called {
            self.called = called;
            self.refresh();
        }
    }

    fn conceal_soon(&self) {
        unsafe { SetTimer(Some(self.hwnd), TIMER_CONCEAL, 600, None) };
    }

    fn rebuild_renderer(&mut self) -> Result<()> {
        // A window holds a single composition target: drop the old one first.
        self.renderer = None;
        self.backdrop = None;
        let size = ((self.frame.right - self.frame.left) as u32, (self.frame.bottom - self.frame.top) as u32);
        let r = Renderer::new(self.hwnd, &self.compositor, size, self.scale, &self.cfg)?;
        for i in &mut self.items {
            i.icon = i.pixels.as_ref().and_then(|p| r.bitmap(p).ok());
        }
        self.tray.clear();
        self.art = None;
        self.renderer = Some(r);
        self.upload_art();
        self.load_wallpaper();
        Ok(())
    }

    /// The strip of desktop behind the bar, screen px.
    fn strip(&self) -> RECT {
        let y = |v: f32| self.frame.top + (v * self.scale) as i32;
        match self.cfg.edge {
            Edge::Bottom => RECT { top: y(self.bar_y - SHADOW), ..self.frame },
            Edge::Top => RECT { bottom: y(self.bar_y + BAR + SHADOW), ..self.frame },
        }
    }

    /// Watch an animated wallpaper, but only while it shows through the bar.
    fn follow_wallpaper(&mut self) {
        let liquid = self.cfg.glass.style == cornisa_config::GlassStyle::Liquid;
        let wanted = self.live && liquid && !self.hidden && self.lens.target == 1.0;
        if !wanted {
            self.backdrop = None;
        } else if self.backdrop.is_none() {
            let area = self.strip();
            let Some(r) = &self.renderer else { return };
            match Backdrop::start(r.device(), area, self.hwnd, WM_WALLPAPER_FRAME) {
                Ok(b) => self.backdrop = Some(b),
                // The glass stays clear, without blur.
                Err(e) => cornisa_config::note!("cornisa: the wallpaper cannot be followed: {e}"),
            }
        }
    }

    fn load_wallpaper(&mut self) {
        let area = self.strip();
        self.backdrop = None;
        self.live = wallpaper::is_animated();
        let strip = if self.live { None } else { wallpaper::behind(area, self.monitor) };
        if let Some(r) = &mut self.renderer {
            r.set_wallpaper(strip.as_ref(), area.top - self.frame.top, self.live);
        }
        self.follow_wallpaper();
        self.dirty = true;
    }

    fn tick_clock(&mut self) {
        let mut buf = [0u16; 80];
        let text = |b: &[u16], n: i32| String::from_utf16_lossy(&b[..(n - 1).max(0) as usize]);
        unsafe {
            // The user's own regional formats.
            let n = GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, None, PCWSTR::null(), Some(&mut buf));
            self.time = text(&buf, n);
            let f = ENUM_DATE_FORMATS_FLAGS(0);
            let n = GetDateFormatEx(PCWSTR::null(), f, None, w!("ddd d MMM"), Some(&mut buf), PCWSTR::null());
            self.date = text(&buf, n);
            // Sleep until the next minute starts.
            let t = GetLocalTime();
            let into = t.wSecond as u32 * 1000 + t.wMilliseconds as u32;
            SetTimer(Some(self.hwnd), TIMER_CLOCK, 60_020 - into.min(59_999), None);
        }
        self.read_battery();
        if let Some(r) = &self.renderer {
            self.clock_w = r.clock_width(&self.time, &self.date);
        }
        self.layout();
        self.dirty = true;
    }

    fn new_item(&self, app: apps::App, window: Option<isize>, pinned: bool, first: bool) -> Item {
        // Twice the drawn size: sharp at rest, and still sharp while it grows.
        let size = (ICON * self.scale).round() as u32 * 2;
        let pixels = icons::load(app.target.as_deref(), window, size);
        let mut item = Item {
            app,
            pinned,
            windows: Vec::new(),
            on_screen: false,
            calling: None,
            call: Spring::new(0.0, 120.0, 0.0),
            icon: pixels.as_ref().and_then(|p| self.renderer.as_ref()?.bitmap(p).ok()),
            pixels,
            x: Spring::new(f32::NAN, 320.0, 0.12),
            scale: Spring::new(if first { 1.0 } else { 0.4 }, 420.0, 0.35),
            hover: Spring::new(0.0, 300.0, 0.0),
            opacity: Spring::new(if first { 1.0 } else { 0.0 }, 220.0, 0.0),
        };
        (item.scale.target, item.opacity.target) = (1.0, 1.0);
        item
    }

    fn load_pins(&mut self) {
        for p in self.cfg.pinned.clone() {
            if !self.items.iter().any(|i| i.app.id == p.id) {
                let item = self.new_item(apps::App { id: p.id, name: p.name, target: Some(p.target) }, None, true, true);
                self.items.push(item);
            }
        }
    }

    fn save_config(&mut self) {
        let pin = |i: &Item| Some(Pin { id: i.app.id.clone(), name: i.app.name.clone(), target: i.app.target.clone()? });
        self.cfg.pinned = self.items.iter().filter(|i| i.pinned).filter_map(pin).collect();
        if let Err(e) = self.cfg.save() {
            cornisa_config::note!("cornisa: settings not saved: {e}");
        }
        push(0, Event::Config(self.hwnd.0 as isize, Box::new(self.cfg.clone())));
    }

    /// Settings changed, here (`own`) or on another bar.
    fn apply_config(&mut self, cfg: Config, own: bool) {
        // Dragging a slider of the settings does this many times a second.
        if !own && (Config { glass: self.cfg.glass.clone(), ..cfg.clone() }) == self.cfg {
            self.cfg = cfg;
            if let Some(r) = &mut self.renderer {
                r.set_glass(&self.cfg.glass);
            }
            self.follow_wallpaper();
            self.dirty = true;
            return;
        }
        if !own {
            let shape = |c: &Config| (c.height, c.margin, c.edge);
            let reshaped = shape(&cfg) != shape(&self.cfg);
            self.cfg = cfg;
            if reshaped {
                self.popup = None;
                self.place();
                let _ = self.rebuild_renderer();
                self.tick_clock();
                for i in &mut self.items {
                    i.x.value = f32::NAN;
                }
            } else if let Some(r) = &mut self.renderer {
                r.set_glass(&self.cfg.glass);
            }
            let place = |id: &str, pins: &[Pin]| pins.iter().position(|p| p.id == id);
            for i in &mut self.items {
                i.pinned = place(&i.app.id, &self.cfg.pinned).is_some();
            }
            self.load_pins();
            let pins = &self.cfg.pinned;
            self.items.sort_by_key(|i| place(&i.app.id, pins).unwrap_or(usize::MAX));
        }
        self.sync_widgets();
        // Also reserves the right space, shows or hides the bar and reads the windows again.
        self.mode_changed(self.mode);
        if self.main {
            self.guardian.set_mode(self.wanted_mode(), self.cfg.bars == Bars::All);
        }
    }

    /// Have the widgets of the settings, in their order.
    fn sync_widgets(&mut self) {
        self.widgets.retain(|w| self.cfg.widgets.contains(&w.kind));
        for k in &self.cfg.widgets {
            if !self.widgets.iter().any(|w| w.kind == *k) {
                self.widgets.push(WidgetState::new(*k));
            }
        }
        if !self.listening && self.cfg.widgets.contains(&Kind::Music) {
            self.listening = true;
            media::listen(self.hwnd, WM_MEDIA);
        }
        let order = &self.cfg.widgets;
        self.widgets.sort_by_key(|w| order.iter().position(|k| *k == w.kind));
        (self.hot_widget, self.pressed_widget, self.held) = (None, None, None);
        self.run_meters();
        self.layout();
        self.dirty = true;
    }

    /// The meters have no events to wait for, so they are read every two seconds, but only while
    /// somebody can see them.
    fn run_meters(&mut self) {
        let shown = self.widgets.iter().any(|w| w.kind != Kind::Music);
        let wanted = shown && !self.hidden && self.shown.target == 1.0;
        if wanted && !self.ticking {
            self.read_meters();
            unsafe { SetCoalescableTimer(Some(self.hwnd), TIMER_STATS, 2000, None, 200) };
        } else if !wanted && self.ticking {
            self.stop_timer(TIMER_STATS);
        }
        self.ticking = wanted;
    }

    fn read_meters(&mut self) {
        let gpu = self.widgets.iter().any(|w| w.kind == Kind::Gpu);
        let now = METERS.with_borrow_mut(|m| m.read(gpu));
        // Drawing again for a change nobody can see would be a waste.
        let seen = |v: [Option<f32>; 3]| v.map(|v| v.map(|v| v.round() as i32));
        if seen(now) != seen(self.meters) {
            self.dirty = true;
        }
        self.meters = now;
    }

    fn upload_art(&mut self) {
        let Some(m) = &self.media else { return };
        if self.art.as_ref().is_none_or(|(r, _)| *r != m.art_revision) {
            let b = m.art.as_ref().and_then(|p| self.renderer.as_ref()?.bitmap(p).ok());
            self.art = Some((m.art_revision, b));
        }
    }

    fn media_changed(&mut self) {
        self.media = media::state();
        self.upload_art();
        if let Some(Popup { body: Body::Music(p), .. }) = &mut self.popup {
            match &self.media {
                Some(m) => p.media = m.without_art(),
                None => self.close_popup(),
            }
        }
        self.run_player();
        self.layout();
        self.dirty = true;
    }

    /// Move the progress of the open music panel once a second.
    fn run_player(&self) {
        let open = matches!(&self.popup, Some(p @ Popup { body: Body::Music(m), .. }) if !p.closing() && m.media.playing);
        if open {
            unsafe { SetTimer(Some(self.hwnd), TIMER_PLAYER, 1000, None) };
        } else {
            self.stop_timer(TIMER_PLAYER);
        }
    }

    fn widget_w(&self, k: Kind) -> f32 {
        match k {
            Kind::Music if self.media.is_none() => 0.0,
            Kind::Music => MUSIC,
            _ => METER,
        }
    }

    fn widget_rect(&self, i: usize) -> Rect {
        let (b, w) = (self.bar(), &self.widgets[i]);
        Rect { x: b.x + w.x.value, y: b.y + (b.h - CELL) / 2.0, w: w.w.value, h: CELL }
    }

    fn widget_hit(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.widgets.len()).find(|&i| self.widget_rect(i).contains(x, y))
    }

    fn set_hot_widget(&mut self, hot: Option<usize>, x: f32, y: f32) {
        self.music_button = hot.filter(|&i| self.widgets[i].kind == Kind::Music).and_then(|i| {
            let i = music_buttons(self.widget_rect(i)).iter().position(|r| r.contains(x, y))?;
            let m = self.media.as_ref()?;
            [m.can_previous, true, m.can_next][i].then_some(i)
        });
        if hot != self.hot_widget {
            self.hot_widget = hot;
            self.quiet = false;
            for (i, w) in self.widgets.iter_mut().enumerate() {
                w.hover.target = if hot == Some(i) { 1.0 } else { 0.0 };
            }
        }
    }

    fn widget_centre(&self, i: usize) -> f32 {
        self.bar_x.target + self.widgets[i].x.target + self.widgets[i].w.target / 2.0
    }

    fn click_widget(&mut self, i: usize) {
        self.quiet = true;
        if self.widgets[i].kind != Kind::Music {
            self.close_popup();
            return apps::launch("taskmgr.exe");
        }
        if let Some(b) = self.music_button {
            return media::command([Command::Previous, Command::Toggle, Command::Next][b]);
        }
        if self.stays_open() && self.popup.as_ref().is_some_and(|p| p.owner == "#music") {
            return self.dismiss_menu();
        }
        if let Some(m) = &self.media {
            let body = Body::Music(Player { media: m.without_art(), seek: None });
            self.show_panel("#music".into(), body, self.widget_centre(i));
            self.run_player();
        }
    }

    /// Returns whether a widget is being dragged.
    fn drag_widget_to(&mut self, x: f32, y: f32) -> bool {
        let Some(h) = &mut self.held else { return false };
        if !h.moving {
            if (x - h.from.0).hypot(y - h.from.1) < DRAG {
                return false;
            }
            h.moving = true;
            self.pressed_widget = None;
            self.quiet = true;
        }
        let (kind, grip) = (h.kind, h.grip);
        self.close_popup();
        let Some(from) = self.widgets.iter().position(|w| w.kind == kind) else { return false };
        let (first, last) = (self.widgets[0].x.target, self.widgets.last().expect("not empty"));
        let end = last.x.target + last.w.target;
        let w = self.widgets[from].w.target;
        let left = (x - self.bar_x.value - grip).clamp(first - 8.0, (end - w).max(first) + 8.0);
        // It takes a neighbour's place once its middle passes the neighbour's.
        let middle = left + w / 2.0;
        let others = self.widgets.iter().enumerate().filter(|(i, _)| *i != from);
        let to = others.filter(|(_, o)| o.x.target + o.w.target / 2.0 < middle).count();
        if to != from {
            let held = self.widgets.remove(from);
            self.widgets.insert(to, held);
            self.hot_widget = Some(to);
        }
        self.widgets[to].x.snap(left);
        self.layout();
        self.dirty = true;
        true
    }

    fn end_widget_drag(&mut self) -> bool {
        let moved = self.held.take().is_some_and(|h| h.moving);
        if moved {
            self.cfg.widgets = self.widgets.iter().map(|w| w.kind).collect();
            self.layout();
            self.save_config();
        }
        moved
    }

    /// Re-read the open windows.
    fn refresh(&mut self) {
        let list = wl::list();
        let fg = unsafe { GetForegroundWindow() };
        let known = |h: isize| list.iter().any(|w| w.hwnd == h);
        if !is_ours(fg) {
            // Dialogs count as their owner.
            let root = unsafe { GetAncestor(fg, GA_ROOTOWNER) };
            self.active = [fg.0 as isize, root.0 as isize].into_iter().find(|&h| known(h)).unwrap_or(0);
        }

        let hot = self.hot.and_then(|i| self.items.get(i)).map(|i| i.app.id.clone());
        let pressed = self.pressed.and_then(|i| self.items.get(i)).map(|i| i.app.id.clone());
        self.known.retain(|h, _| known(*h));
        self.titles = list.iter().map(|w| (w.hwnd, w.title.clone())).collect();
        let first = self.items.iter().all(|i| i.windows.is_empty()) && self.active_item().is_none() && !self.hidden;
        for i in &mut self.items {
            i.windows.retain(|h| known(*h));
            i.on_screen = false;
        }
        let own = self.cfg.windows == Windows::Own;
        if own {
            for i in &mut self.items {
                i.windows.retain(|h| list.iter().any(|w| w.hwnd == *h && wl::on_monitor(w, &self.monitor)));
            }
        }
        // The list comes topmost first: the oldest windows go first on the bar.
        for w in list.iter().rev().filter(|w| !own || wl::on_monitor(w, &self.monitor)) {
            let app = self.known.entry(w.hwnd).or_insert_with(|| apps::identify(w.hwnd)).clone();
            let at = match self.items.iter().position(|i| i.app.id == app.id) {
                Some(at) => at,
                None => {
                    let item = self.new_item(app, Some(w.hwnd), false, first);
                    self.items.push(item);
                    self.items.len() - 1
                }
            };
            let item = &mut self.items[at];
            if !item.windows.contains(&w.hwnd) {
                item.windows.push(w.hwnd);
            }
            item.on_screen |= !w.minimized;
        }
        self.items.retain(|i| i.pinned || !i.windows.is_empty());
        let calling = CALLING.with_borrow_mut(|c| {
            c.retain(|&h| h != self.active && unsafe { IsWindow(Some(wl::hwnd(h))) }.as_bool());
            c.clone()
        });
        let mut called = false;
        for i in &mut self.items {
            let calls = i.windows.iter().copied().find(|h| calling.contains(h));
            if calls.is_some() && i.calling.is_none() {
                // A hop to catch the eye, once; then it just stays lit.
                i.scale.value = 0.7;
                called = true;
            }
            i.calling = calls;
            i.call.target = if calls.is_some() { 1.0 } else { 0.0 };
        }
        if called && self.slides() {
            // Come out for a moment, so it is seen.
            self.shown.target = 1.0;
            unsafe { SetTimer(Some(self.hwnd), TIMER_CONCEAL, CALL_SHOWN, None) };
        }
        let find = |id: Option<String>| id.and_then(|id| self.items.iter().position(|i| i.app.id == id));
        (self.hot, self.pressed) = (find(hot), find(pressed));
        if self.drag.as_ref().is_some_and(|d| !self.items.iter().any(|i| i.app.id == d.id)) {
            self.drag = None;
        }
        self.refresh_popup();
        tray::stay_on_top();
        self.layout();

        // Show the real blur as soon as a window slides behind the bar.
        let b = self.bar_px();
        let over = list.iter().any(|w| !w.minimized && intersects(&w.rect, &b));
        self.lens.target = if over { 0.0 } else { 1.0 };

        // Wallpaper programs come and go without a notice of their own.
        if wallpaper::is_animated() != self.live {
            self.load_wallpaper();
        }

        let hide = !self.called && wl::fullscreen_on(&list, &self.monitor);
        if hide != self.hidden {
            self.hidden = hide;
            unsafe {
                if hide {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                } else {
                    // Above a game that is also always on top.
                    let f = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
                    let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, f);
                }
            }
        }
        self.follow_wallpaper();
        self.run_meters();
        if self.main {
            self.follow_foreground(fg);
        }
        self.dirty = true;
    }

    /// Location events arrive in floods (every caret and cursor move), so only listen to the
    /// process in front.
    fn follow_foreground(&mut self, fg: HWND) {
        let pid = wl::process_id(fg);
        if is_ours(fg) || self.follow.is_some_and(|(p, _)| p == pid) {
            return;
        }
        unsafe {
            if let Some((_, h)) = self.follow.take() {
                let _ = UnhookWinEvent(h);
            }
            if pid != 0 {
                let (e, f) = (EVENT_OBJECT_LOCATIONCHANGE, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
                self.follow = Some((pid, SetWinEventHook(e, e, None, Some(on_event), pid, 0, f)));
            }
        }
    }

    fn sys_rect(&self, s: Sys) -> Rect {
        let b = self.bar();
        let clock = b.x + b.w - 20.0 - self.clock_w;
        let first = clock - 12.0 - self.system_w();
        let y = b.y + (b.h - BUTTON) / 2.0;
        // A button that is off has no size, so it can never be hit.
        let lead = |on: bool, before: f32| Rect { x: b.x + 10.0 + before, y, w: if on { BUTTON } else { 0.0 }, h: BUTTON };
        match s {
            Sys::Start => lead(self.cfg.start_button, 0.0),
            Sys::Search => lead(self.cfg.search_button, if self.cfg.start_button { BUTTON } else { 0.0 }),
            Sys::Clock => Rect { x: clock - 8.0, y: b.y + 7.0, w: self.clock_w + 18.0, h: b.h - 14.0 },
            Sys::Battery if self.battery.is_none() => Rect { x: first + 3.0 * BUTTON, y, w: 0.0, h: BUTTON },
            _ => Rect { x: first + s as usize as f32 * BUTTON, y: b.y + (b.h - BUTTON) / 2.0, w: BUTTON, h: BUTTON },
        }
    }

    /// Space taken by the buttons before the clock.
    fn system_w(&self) -> f32 {
        (3 + self.battery.is_some() as u32) as f32 * BUTTON
    }

    /// Space taken by the Start and search buttons.
    fn lead(&self) -> f32 {
        let n = self.cfg.start_button as u32 + self.cfg.search_button as u32;
        if n > 0 { n as f32 * BUTTON + 6.0 } else { 0.0 }
    }

    fn sys_hit(&self, x: f32, y: f32) -> Option<Sys> {
        SYSTEM.into_iter().find(|&s| self.sys_rect(s).contains(x, y))
    }

    fn spot(&self) -> Option<Spot> {
        self.hot.map(Spot::Item).or(self.hot_widget.map(Spot::Widget)).or(self.hot_sys.map(Spot::Sys))
    }

    fn owner_of(&self, s: Spot) -> String {
        match s {
            Spot::Item(i) => self.items[i].app.id.clone(),
            Spot::Widget(i) => format!("#tip-{:?}", self.widgets[i].kind),
            Spot::Sys(s) => s.tip_owner().to_owned(),
        }
    }

    /// Left edge of the first widget, relative to the bar.
    fn widgets_start(&self) -> f32 {
        self.widgets.iter().map(|w| w.x.value).fold(f32::MAX, f32::min)
    }

    fn active_item(&self) -> Option<usize> {
        self.items.iter().position(|i| i.windows.contains(&self.active))
    }

    fn bar(&self) -> Rect {
        Rect { x: self.bar_x.value, y: self.bar_y, w: self.bar_w.value, h: BAR }
    }

    /// The bar at its final size, in screen px.
    fn bar_px(&self) -> RECT {
        let k = self.scale;
        let (x, y) = (self.frame.left as f32 + self.bar_x.target * k, self.frame.top as f32 + self.bar_y * k);
        let (right, bottom) = (x + self.bar_w.target * k, y + BAR * k);
        RECT { left: x as i32, top: y as i32, right: right as i32, bottom: bottom as i32 }
    }

    fn layout(&mut self) {
        let pad = (BAR - CELL) / 2.0 + self.lead();
        let n = self.items.len() as f32;
        // Icons, the separator between two gaps, the system buttons, the clock and the round end.
        let mut at = if n > 0.0 { pad + n * CELL + (n - 1.0) * GAP + 20.0 } else { 12.0 + self.lead() };
        let widths: Vec<f32> = self.widgets.iter().map(|w| self.widget_w(w.kind)).collect();
        let start = at;
        for (w, width) in self.widgets.iter_mut().zip(widths) {
            if w.x.value.is_nan() {
                w.x.snap(at);
            }
            (w.x.target, w.w.target) = (at, width);
            at += if width > 0.0 { width + WIDGET_GAP } else { 0.0 };
        }
        if at > start {
            at += 16.0;
        }
        let apps = at + self.system_w() + 12.0;
        let total = (self.frame.right - self.frame.left) as f32 / self.scale;
        let w = (apps + self.clock_w + 20.0).min(total - 2.0 * SHADOW).round();
        self.bar_w.target = w;
        let edge = self.margin().max(SHADOW);
        self.bar_x.target = match self.cfg.align {
            Align::Left => edge,
            Align::Center => (total - w) / 2.0,
            Align::Right => total - w - edge,
        }
        .round();
        for (i, it) in self.items.iter_mut().enumerate() {
            let x = pad + i as f32 * (CELL + GAP);
            if it.x.value.is_nan() {
                it.x.snap(x);
            }
            it.x.target = x;
        }

        let dragged = self.drag.as_ref().filter(|d| d.moving).map(|d| d.id.clone());
        let active = self.active_item().map(|i| &self.items[i]);
        if let Some(i) = active.filter(|i| dragged.as_ref() == Some(&i.app.id)) {
            // The drop sticks to the icon in the hand.
            let l = i.x.value;
            self.blob_left.snap(l);
            self.blob_right.snap(l + CELL);
            self.blob_shown = true;
            return;
        }
        let active = active.map(|i| i.x.target);
        if let Some(l) = active {
            let r = l + CELL;
            if !self.blob_shown {
                self.blob_left.snap(l + CELL / 2.0);
                self.blob_right.snap(l + CELL / 2.0);
            } else if l != self.blob_left.target {
                // The leading edge is quicker than the trailing one: the drop stretches.
                let to_right = l > self.blob_left.target;
                self.blob_left.set_stiffness(if to_right { 190.0 } else { 520.0 }, 0.22);
                self.blob_right.set_stiffness(if to_right { 520.0 } else { 190.0 }, 0.22);
            }
            (self.blob_left.target, self.blob_right.target) = (l, r);
        } else if self.blob_shown {
            let mid = (self.blob_left.target + self.blob_right.target) / 2.0;
            (self.blob_left.target, self.blob_right.target) = (mid, mid);
        }
        self.blob_shown = active.is_some();
    }

    /// Jump to the final state, without animating.
    fn settle(&mut self) {
        for s in [&mut self.bar_x, &mut self.bar_w, &mut self.blob_left, &mut self.blob_right, &mut self.lens] {
            s.snap(s.target);
        }
        for w in &mut self.widgets {
            w.x.snap(w.x.target);
            w.w.snap(w.w.target);
        }
    }

    fn step(&mut self, dt: f32) -> bool {
        let mut moving = false;
        for s in [&mut self.bar_x, &mut self.bar_w, &mut self.blob_left, &mut self.blob_right] {
            moving |= s.step(dt, 0.05);
        }
        for s in [&mut self.lens, &mut self.light, &mut self.shown].into_iter().chain(&mut self.sys_hover) {
            moving |= s.step(dt, 0.004);
        }
        if let Some(p) = &mut self.popup {
            moving |= p.step(dt);
            if p.gone() {
                self.popup = None;
                moving = true;
            }
        }
        let kind = self.held.as_ref().filter(|h| h.moving).map(|h| h.kind);
        for w in &mut self.widgets {
            if kind != Some(w.kind) {
                moving |= w.x.step(dt, 0.05);
            }
            moving |= w.w.step(dt, 0.05) | w.hover.step(dt, 0.004);
        }
        let held = self.drag.as_ref().filter(|d| d.moving).map(|d| d.id.as_str());
        for i in &mut self.items {
            if held != Some(i.app.id.as_str()) {
                moving |= i.x.step(dt, 0.05);
            }
            for s in [&mut i.scale, &mut i.hover, &mut i.opacity, &mut i.call] {
                moving |= s.step(dt, 0.003);
            }
        }
        moving
    }

    fn cell(&self, i: usize) -> Rect {
        let b = self.bar();
        Rect { x: b.x + self.items[i].x.value, y: b.y + (b.h - CELL) / 2.0, w: CELL, h: CELL }
    }

    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.items.len()).find(|&i| self.cell(i).contains(x, y))
    }

    /// Clicks beside the bar must reach the desktop, so the window is cut to the bar's area.
    fn update_region(&mut self) {
        let k = self.scale;
        let left = self.bar_x.value.min(self.bar_x.target);
        let right = (self.bar_x.value + self.bar_w.value).max(self.bar_x.target + self.bar_w.target);
        let bottom = self.frame.bottom - self.frame.top;
        let away = self.shown.target == 0.0 && self.shown.value == 0.0;
        let top = self.cfg.edge == Edge::Top;
        let mut parts = vec![RECT {
            left: ((left - SHADOW) * k) as i32,
            top: match (top, away) {
                (true, _) => 0,
                (_, true) => bottom - EDGE,
                _ => ((self.bar_y - SHADOW) * k) as i32,
            },
            right: ((right + SHADOW) * k) as i32,
            bottom: match (top, away) {
                (false, _) => bottom,
                (_, true) => EDGE,
                _ => ((self.bar_y + BAR + SHADOW) * k) as i32,
            },
        }];
        if let Some(p) = &self.popup {
            // The panel now and where it is heading, with its shadow.
            for r in [p.rect(self.side()), p.zone(self.side())] {
                parts.push(RECT {
                    left: ((r.x - SHADOW) * k) as i32,
                    top: if top { ((self.bar_y + BAR) * k) as i32 } else { ((r.y - SHADOW) * k) as i32 },
                    right: ((r.x + r.w + SHADOW) * k) as i32,
                    bottom: if top { ((r.y + r.h + SHADOW) * k) as i32 } else { (self.bar_y * k) as i32 },
                });
            }
        }
        if parts != self.region {
            unsafe {
                let all = CreateRectRgn(0, 0, 0, 0);
                for r in &parts {
                    let one = CreateRectRgn(r.left, r.top, r.right, r.bottom);
                    CombineRgn(Some(all), Some(all), Some(one), RGN_OR);
                    let _ = DeleteObject(one.into());
                }
                // Windows owns the region from here on.
                SetWindowRgn(self.hwnd, Some(all), false);
            }
            self.region = parts;
        }
    }

    fn render(&mut self) {
        self.dirty = false;
        if self.hidden {
            return;
        }
        self.update_region();
        let (bar, side) = (self.bar(), self.side());
        let held = self.drag.as_ref().filter(|d| d.moving).map(|d| d.id.as_str());
        let active = self.active_item();
        // The icon in the hand goes last, over the others.
        let (over, under): (Vec<_>, Vec<_>) =
            self.items.iter().enumerate().partition(|(_, i)| held == Some(i.app.id.as_str()));
        let icons = under.into_iter().chain(over).map(|(i, it)| IconDraw {
            bitmap: it.icon.as_ref(),
            cell: self.cell(i),
            scale: it.scale.value,
            hover: it.hover.value,
            opacity: it.opacity.value.clamp(0.0, 1.0),
            active: active == Some(i),
            windows: it.windows.len(),
            on_screen: it.on_screen,
            call: it.call.value.clamp(0.0, 1.0),
            letter: it.app.name.chars().next().unwrap_or('?'),
        });
        let places: Vec<(Rect, f32)> =
            self.widgets.iter().enumerate().map(|(i, w)| (self.widget_rect(i), self.widget_w(w.kind).max(METER))).collect();
        let (media, meters, hot) = (self.media.as_ref(), self.meters, self.music_button);
        let art = self.art.as_ref().and_then(|(_, b)| b.as_ref());
        let meter = |label, v: usize| WidgetBody::Meter { label, value: meters[v] };
        let widgets = self.widgets.iter().zip(places).map(|(w, (at, full))| WidgetDraw {
            at,
            hover: w.hover.value.clamp(0.0, 1.0),
            opacity: (w.w.value / full).clamp(0.0, 1.0),
            body: match w.kind {
                Kind::Cpu => meter("CPU", 0),
                Kind::Gpu => meter("GPU", 1),
                Kind::Ram => meter("RAM", 2),
                _ => WidgetBody::Music {
                    title: media.map_or("", |m| &m.title),
                    artist: media.map_or("", |m| &m.artist),
                    playing: media.is_some_and(|m| m.playing),
                    art,
                    enabled: media.map_or([false; 3], |m| [m.can_previous, true, m.can_next]),
                    hot,
                },
            },
        });
        let widgets = widgets.collect();
        // The longer the drop stretches, the thinner it gets.
        let bw = (self.blob_right.value - self.blob_left.value).max(0.0);
        let bh = if bw > CELL { CELL * (CELL / bw).powf(0.35).max(0.72) } else { bw };
        let clock = Rect { x: bar.x + bar.w - 20.0 - self.clock_w, y: bar.y, w: self.clock_w, h: bar.h };
        let scene = Scene {
            bar,
            lens: self.lens.value.clamp(0.0, 1.0),
            light: self.light_at,
            light_strength: self.light.value.clamp(0.0, 1.0),
            blob: Rect { x: bar.x + self.blob_left.value, y: bar.y + (bar.h - bh) / 2.0, w: bw, h: bh },
            icons: icons.collect(),
            separators: {
                let widgets = self.widgets.iter().map(|w| w.w.value).sum::<f32>();
                let before = (!self.items.is_empty() && widgets > 1.0).then(|| bar.x + self.widgets_start() - 10.0);
                let after = (!self.items.is_empty() || widgets > 1.0).then(|| self.sys_rect(Sys::Tray).x - 7.0);
                before.into_iter().chain(after).collect()
            },
            widgets,
            buttons: [
                (Sys::Tray, if self.cfg.edge == Edge::Top { "\u{e70d}" } else { "\u{e70e}" }),
                (Sys::Net, net_glyph(&self.net)),
                (Sys::Sound, sound_glyph(self.level)),
                (Sys::Battery, self.battery.as_ref().map_or("", battery_glyph)),
                (Sys::Start, START),
                (Sys::Search, "\u{e721}"),
            ]
                .into_iter()
                .filter(|(s, _)| self.sys_rect(*s).w > 0.0)
                .map(|(s, glyph)| Button {
                    at: self.sys_rect(s),
                    glyph,
                    hover: self.sys_hover[s as usize].value,
                    lit: (s == Sys::Start && self.start_open)
                        || self.stays_open() && self.popup.as_ref().is_some_and(|p| p.owner == s.owner()),
                })
                .collect(),
            clock_hover: self.sys_hover[Sys::Clock as usize].value,
            clock_area: self.sys_rect(Sys::Clock),
            clock,
            time: &self.time,
            date: &self.date,
            popup: self.popup.as_ref().map(|p| PopupDraw {
                popup: p,
                rect: p.rect(side),
                icon: self.items.iter().find(|i| i.app.id == p.owner).and_then(|i| i.icon.as_ref()),
                tray: &self.tray,
                art: self.art.as_ref().and_then(|(_, b)| b.as_ref()),
            }),
        };
        if let Some(p) = &scene.popup {
            p.place_thumbs(self.scale);
        }
        let shown = self.shown.value;
        let travel = BAR + self.margin() + SHADOW;
        let travel = if self.cfg.edge == Edge::Top { -travel } else { travel };
        let drawn = match &mut self.renderer {
            Some(r) => r.set_slide(travel * (1.0 - shown), shown.clamp(0.0, 1.0)).and_then(|_| r.draw(&scene)),
            None => Err(Error::empty()),
        };
        if let Err(e) = drawn {
            cornisa_config::note!("cornisa: rebuilding the renderer: {e}");
            let _ = self.rebuild_renderer();
            // Draw again shortly; the driver may still be restarting.
            unsafe { SetTimer(Some(self.hwnd), TIMER_REFRESH, 500, None) };
        }
    }

    fn set_hot(&mut self, hot: Option<usize>) {
        if hot != self.hot {
            self.hot = hot;
            self.pressed = None;
            self.quiet = false;
            self.mixer = None;
            self.update_targets();
        }
    }

    fn set_hot_sys(&mut self, hot: Option<Sys>) {
        if hot != self.hot_sys {
            self.hot_sys = hot;
            self.quiet = false;
            for s in SYSTEM {
                self.sys_hover[s as usize].target = if hot == Some(s) { 1.0 } else { 0.0 };
            }
        }
    }

    fn popup_open(&self) -> bool {
        self.popup.as_ref().is_some_and(|p| !p.closing())
    }

    /// A panel opened by a click, which stays until dismissed.
    fn stays_open(&self) -> bool {
        self.popup.as_ref().is_some_and(|p| p.stays() && !p.closing())
    }

    fn show_popup(&mut self, owner: String, body: Body, centre: f32) {
        self.leave_list();
        let text = self.renderer.as_ref().map_or(0.0, |r| r.popup_width(&body));
        let room = (self.frame.right - self.frame.left) as f32 / self.scale;
        match &mut self.popup {
            Some(p) if !p.closing() => p.change(owner, body, centre, text, room),
            p => *p = Some(Popup::new(owner, body, centre, text, room)),
        }
        self.stop_timer(TIMER_HOVER);
        self.stay_in_popup();
        self.dirty = true;
    }

    fn close_popup(&mut self) {
        self.leave_list();
        self.stop_timer(TIMER_HOVER);
        self.stay_in_popup();
        if let Some(p) = &mut self.popup {
            p.open.target = 0.0;
            p.hot = None;
            self.dirty = true;
            if self.slides() && !self.tracking {
                self.conceal_soon();
            }
        }
    }

    fn cards(&self, item: &Item) -> Body {
        if item.windows.is_empty() {
            return Body::Name(item.app.name.clone());
        }
        let card = |&h: &isize| Card {
            hwnd: h,
            title: self.titles.get(&h).cloned().unwrap_or_default(),
            thumb: Thumb::new(self.hwnd, h),
        };
        Body::Cards(item.windows.iter().map(card).collect())
    }

    fn centre_of(&self, i: usize) -> f32 {
        self.bar_x.target + self.items[i].x.target + CELL / 2.0
    }

    /// What shows when the pointer rests on something.
    fn hint(&mut self, s: Spot) {
        match s {
            Spot::Item(i) => self.preview(i),
            // Its buttons and its panel already say it all.
            Spot::Widget(i) if self.widgets[i].kind == Kind::Music => {
                if let Some(m) = &self.media {
                    let by = if m.artist.is_empty() { String::new() } else { format!(" · {}", m.artist) };
                    let body = Body::Name(format!("{}{by}", m.title));
                    self.show_popup(self.owner_of(s), body, self.widget_centre(i));
                }
            }
            Spot::Widget(i) => {
                let percent = |v: Option<f32>| v.map_or("sin datos".to_owned(), |v| format!("{v:.0} %"));
                let gb = |b: u64| format!("{:.1}", b as f64 / (1u64 << 30) as f64).replace('.', ",");
                let text = match self.widgets[i].kind {
                    Kind::Cpu => format!("Procesador: {}", percent(self.meters[0])),
                    Kind::Gpu => format!("Gráfica: {}", percent(self.meters[1])),
                    _ => {
                        let m = METERS.with_borrow(|m| m.memory);
                        format!("Memoria: {} de {} GB", gb(m.used), gb(m.total))
                    }
                };
                self.show_popup(self.owner_of(s), Body::Name(text), self.widget_centre(i));
            }
            Spot::Sys(s) => {
                let text = match s {
                    Sys::Tray => "Iconos de la bandeja".to_owned(),
                    Sys::Start => "Inicio".to_owned(),
                    Sys::Search => "Buscar".to_owned(),
                    Sys::Net if self.net.link == Link::None => "Sin conexión".to_owned(),
                    Sys::Net if !self.net.internet => format!("{} (sin Internet)", self.net.name),
                    Sys::Net => self.net.name.clone(),
                    Sys::Sound => match self.level {
                        Some((_, true)) => "Silenciado".to_owned(),
                        Some((v, _)) => format!("Volumen: {:.0} %", v * 100.0),
                        None => "Sin salida de sonido".to_owned(),
                    },
                    Sys::Battery => self.battery.map(|b| format!("Batería: {} % · {}", b.percent, b.text())).unwrap_or_default(),
                    Sys::Clock => {
                        let (y, m, d) = calendar::today();
                        // No picture: the user's own long or short date would be ambiguous here.
                        calendar::format_date(y, m, d, w!("dddd, d MMMM yyyy"))
                    }
                };
                self.show_popup(s.tip_owner().to_owned(), Body::Name(text), self.sys_centre(s));
            }
        }
    }

    /// Where a menu opens next to this bar: over one of its buttons, or in the middle.
    fn beside(&self, s: Option<Sys>) -> Place {
        let at = self.bar_px();
        let top = self.cfg.edge == Edge::Top;
        let over = s.map(|s| self.frame.left + (self.sys_centre(s) * self.scale) as i32);
        Place {
            monitor: self.monitor,
            centre: over.unwrap_or((at.left + at.right) / 2),
            edge: if top { at.bottom } else { at.top },
            top,
            scale: self.scale / self.zoom(),
        }
    }

    /// Shortcuts whose panel belongs to the bar.
    fn chord(&mut self, c: Chord) {
        if self.slides() {
            self.shown.target = 1.0;
            self.dirty = true;
        }
        match c {
            Chord::Quick => self.click_sys(Sys::Net),
            Chord::Tools => {
                if self.stays_open() && self.popup.as_ref().is_some_and(|p| p.owner == TOOLS_OWNER) {
                    return self.dismiss_menu();
                }
                self.show_panel(TOOLS_OWNER.into(), tools_menu(), self.sys_centre(Sys::Start));
            }
            _ => {
                let (Some(a), Some((v, muted))) = (&self.audio, self.level) else { return };
                match c {
                    Chord::Mute => a.toggle_mute(),
                    // As Windows: two points at a time.
                    Chord::Louder => a.set_level(turned(v, KEY_STEP)),
                    // A lower level must not bring the sound back.
                    _ if muted => {}
                    _ => a.set_level(turned(v, -KEY_STEP)),
                }
                self.read_volume();
                if !self.stays_open() {
                    let body = Body::Volume { name: "Volumen".into(), level: self.level };
                    self.show_volume(Sys::Sound.tip_owner().into(), body, self.sys_centre(Sys::Sound));
                }
            }
        }
    }

    fn sys_centre(&self, s: Sys) -> f32 {
        // Where it will be once the bar has settled.
        let r = self.sys_rect(s);
        let end = self.bar_x.target + self.bar_w.target - (self.bar_x.value + self.bar_w.value);
        r.x + r.w / 2.0 + end
    }

    /// Open the panel of a button, or close it when it is the one showing.
    fn click_sys(&mut self, s: Sys) {
        self.quiet = true;
        if matches!(s, Sys::Start | Sys::Search) {
            return push(self.hwnd.0 as isize, Event::Start(s == Sys::Search));
        }
        if s == Sys::Clock && self.cfg.menus.notices {
            return push(self.hwnd.0 as isize, Event::Chord(Chord::Notices));
        }
        if self.stays_open() && self.popup.as_ref().is_some_and(|p| p.owner == s.owner()) {
            return self.dismiss_menu();
        }
        self.leave_list();
        let body = match s {
            Sys::Tray => self.tray_body(),
            Sys::Net | Sys::Sound | Sys::Battery => {
                // Only read here: the keys may have changed it in the meantime.
                self.bright = brightness::level().map(|v| v as f32 / 100.0);
                self.quick_body()
            }
            _ => Body::Calendar(Month::current()),
        };
        self.show_panel(s.owner().to_owned(), body, self.sys_centre(s));
    }

    fn quick_body(&self) -> Body {
        let devices = self.audio.as_ref().map(|a| a.outputs()).unwrap_or_default();
        Body::Quick(Quick { page: self.page, battery: self.battery, net: self.net.clone(), sound: self.level, light: self.bright, devices })
    }

    fn tray_body(&mut self) -> Body {
        let icons = tray::icons();
        self.tray.retain(|k, _| icons.iter().any(|i| i.key == *k));
        // Twice the drawn size, as with applications.
        let side = (20.0 * self.scale).round() as u32 * 2;
        for i in &icons {
            if self.tray.get(&i.key).is_none_or(|(r, _)| *r != i.revision) {
                let px = i.pixels.as_ref().and_then(|p| p.fit(side));
                let bitmap = px.and_then(|p| self.renderer.as_ref()?.bitmap(&p).ok());
                self.tray.insert(i.key, (i.revision, bitmap));
            }
        }
        Body::Tray(icons.into_iter().map(|i| (i.key, i.tip)).collect())
    }

    /// Go to a list of the panel of network and sound, or back from it.
    fn turn_page(&mut self, page: Page) {
        self.page = page;
        net::watch(page.switch());
        self.refresh_panel(Sys::Net.owner());
    }

    /// The panel closes, or shows something else.
    fn leave_list(&mut self) {
        if self.page != Page::Main {
            self.page = Page::Main;
            net::watch(None);
        }
    }

    fn read_battery(&mut self) {
        let now = battery::state();
        if now != self.battery {
            self.battery = now;
            self.layout();
            self.refresh_panel(Sys::Battery.owner());
            self.dirty = true;
        }
    }

    /// Replace the contents of an open panel after the system changed under it.
    fn refresh_panel(&mut self, owner: &str) {
        if !self.stays_open() || self.popup.as_ref().is_none_or(|p| p.owner != owner) {
            return;
        }
        let body = if owner == Sys::Tray.owner() { self.tray_body() } else { self.quick_body() };
        let room = (self.frame.right - self.frame.left) as f32 / self.scale;
        let side = self.side();
        if let Some(p) = &mut self.popup {
            let hot = p.hot;
            let centre = p.centre();
            p.change(owner.to_owned(), body, centre, 0.0, room);
            p.hot = hot.filter(|h| p.part(p.rect(side), *h).is_some());
        }
        self.dirty = true;
    }

    fn set_light(&mut self, v: f32) {
        if self.bright != Some(v) {
            self.bright = Some(v);
            brightness::set((v * 100.0) as u8);
            self.refresh_panel(Sys::Net.owner());
        }
    }

    fn set_volume(&mut self, level: f32) {
        if let Some(a) = &self.audio {
            a.set_level(level);
        }
        self.read_volume();
    }

    /// The slider of the open panel moved.
    fn slide_to(&mut self, which: Hit, v: f32) {
        let v = (v.clamp(0.0, 1.0) * 100.0).round() / 100.0;
        match &mut self.popup {
            Some(Popup { body: Body::Quick(_), .. }) if which == Hit::Light => self.set_light(v),
            Some(Popup { body: Body::Quick(_), .. }) => self.set_volume(v),
            Some(Popup { body: Body::Menu(rows), .. }) => {
                for r in rows.iter_mut().filter(|r| r.action == Action::Softness) {
                    r.value = Some(v);
                }
                self.cfg.glass.set_softness(v);
                if let Some(r) = &mut self.renderer {
                    r.set_softness(v);
                }
                self.dirty = true;
            }
            // Sent to the player on release: most of them stutter when asked for many positions.
            Some(Popup { body: Body::Music(p), .. }) => {
                p.seek = Some(v);
                self.dirty = true;
            }
            _ => {}
        }
    }

    fn read_volume(&mut self) {
        self.level = self.audio.as_ref().and_then(|a| a.level());
        if let Some(Popup { body: Body::Quick(q), .. }) = &mut self.popup {
            q.sound = self.level;
        }
        if let Some(Popup { body: Body::Volume { level, .. }, owner, .. }) = &mut self.popup {
            if owner == Sys::Sound.tip_owner() {
                *level = self.level;
            }
        }
        self.dirty = true;
    }

    /// The wheel over an application changes its own volume; over the speaker, everything's.
    fn wheel(&mut self, notches: f32, x: f32, y: f32) {
        let side = self.side();
        if let Some(p) = self.popup.as_mut().filter(|p| p.stays() && !p.closing()) {
            if p.zone(side).contains(x, y) {
                match &mut p.body {
                    Body::Calendar(m) => *m = m.moved(if notches > 0.0 { -1 } else { 1 }),
                    Body::Quick(_) => {
                        if let Some((v, _)) = self.level {
                            self.set_volume(v + notches * NOTCH);
                        }
                    }
                    _ => {}
                }
                self.dirty = true;
                return;
            }
        }
        if self.sys_hit(x, y) == Some(Sys::Sound) {
            if let Some((v, _)) = self.level {
                self.set_volume(turned(v, notches));
            }
            if !self.stays_open() {
                let body = Body::Volume { name: "Volumen".into(), level: self.level };
                self.show_volume(Sys::Sound.tip_owner().into(), body, self.sys_centre(Sys::Sound));
            }
        } else if let Some(i) = self.widget_hit(x, y).filter(|_| !self.stays_open()) {
            let Some(m) = self.media.as_ref().filter(|_| self.widgets[i].kind == Kind::Music) else { return };
            let (id, source) = (format!("player:{}", m.source), m.source.clone());
            if self.mixer.as_ref().is_none_or(|(k, v)| *k != id || v.is_none()) {
                self.mixer = Some((id, self.audio.as_ref().and_then(|a| a.player(&source))));
            }
            let level = self.turn_mixer(notches);
            let body = Body::Volume { name: "Volumen de la música".into(), level };
            self.show_volume(self.owner_of(Spot::Widget(i)), body, self.widget_centre(i));
        } else if let Some(i) = self.hit(x, y).filter(|_| !self.stays_open()) {
            let item = &self.items[i];
            let id = item.app.id.clone();
            if self.mixer.as_ref().is_none_or(|(m, v)| *m != id || v.is_none()) {
                self.mixer = Some((id.clone(), self.audio.as_ref().and_then(|a| a.app(&item.windows))));
            }
            let level = self.turn_mixer(notches);
            let body = Body::Volume { name: item.app.name.clone(), level };
            self.show_volume(id, body, self.centre_of(i));
        }
    }

    /// Change the volume of the application last looked up.
    fn turn_mixer(&self, notches: f32) -> Option<(f32, bool)> {
        let (_, sound) = self.mixer.as_ref()?;
        let sound = sound.as_ref()?;
        let (v, muted) = sound.level();
        // Coming back from silence starts at the bottom, not at the old level.
        sound.set_level(turned(if muted { 0.0 } else { v }, notches));
        Some(sound.level())
    }

    fn show_volume(&mut self, owner: String, body: Body, centre: f32) {
        self.show_popup(owner, body, centre);
        self.quiet = true;
        unsafe { SetTimer(Some(self.hwnd), TIMER_VOLUME, 1400, None) };
    }

    fn click_tray(&mut self, key: u64, right: bool) {
        let mut p = POINT::default();
        unsafe { _ = GetCursorPos(&mut p) };
        let soon = std::time::Duration::from_millis(unsafe { GetDoubleClickTime() } as u64);
        let again = self.last_tray_click.take().is_some_and(|(k, t)| k == key && t.elapsed() < soon);
        let how = match (right, again) {
            (true, _) => tray::Click::Right,
            (_, true) => tray::Click::Double,
            _ => tray::Click::Left,
        };
        if how == tray::Click::Left {
            self.last_tray_click = Some((key, Instant::now()));
        }
        tray::click(key, how, p.x, p.y);
    }

    fn preview(&mut self, i: usize) {
        let body = self.cards(&self.items[i]);
        self.show_popup(self.items[i].app.id.clone(), body, self.centre_of(i));
    }

    /// Windows opened, closed or renamed while their previews are showing.
    fn refresh_popup(&mut self) {
        let Some(p) = self.popup.as_mut().filter(|p| !p.closing() && !p.owner.is_empty() && !p.owner.starts_with('#')) else { return };
        let Some(i) = self.items.iter().position(|i| i.app.id == p.owner) else { return self.close_popup() };
        let same = match &mut p.body {
            Body::Name(_) => self.items[i].windows.is_empty(),
            Body::Cards(cards) => {
                for c in cards.iter_mut() {
                    if let Some(t) = self.titles.get(&c.hwnd) {
                        c.title.clone_from(t);
                    }
                }
                cards.iter().map(|c| c.hwnd).eq(self.items[i].windows.iter().copied())
            }
            _ => true,
        };
        if !same {
            self.preview(i);
        }
    }

    fn open_menu(&mut self, item: Option<usize>, x: f32) {
        let (owner, rows, centre) = match item {
            Some(i) => {
                let id = self.items[i].app.id.clone();
                let jump = self.jump_of(i);
                let mut rows = self.jump_rows(jump);
                let it = &self.items[i];
                let n = it.windows.len();
                if it.app.target.is_some() {
                    let divided = !rows.is_empty();
                    let open = if n > 0 { "Abrir otra ventana" } else { "Abrir" };
                    rows.push(Row { divided, ..Row::new(open, Action::Open) });
                    rows.push(Row::new(if it.pinned { "Desfijar de Cornisa" } else { "Fijar en Cornisa" }, Action::TogglePin));
                }
                if n > 0 {
                    let label = if n == 1 { "Cerrar ventana".into() } else { format!("Cerrar las {n} ventanas") };
                    rows.push(Row { divided: !rows.is_empty(), ..Row::new(label, Action::CloseAll) });
                }
                (id, rows, self.centre_of(i))
            }
            None => {
                let replaced = self.mode != Mode::Shown;
                let rows = vec![
                    Row { value: Some(self.cfg.glass.softness()), ..Row::new("Difuminado", Action::Softness) },
                    Row { divided: true, checked: replaced, ..Row::new("Ocultar la barra de Windows", Action::HideTaskbar) },
                    Row {
                        checked: self.cfg.autohide,
                        enabled: replaced,
                        ..Row::new("Ocultar Cornisa automáticamente", Action::AutoHide)
                    },
                    Row { divided: true, ..Row::new("Ajustes…", Action::Prefs) },
                    Row::new("Salir de Cornisa", Action::Quit),
                ];
                (String::new(), rows, x)
            }
        };
        if !rows.is_empty() {
            self.show_panel(owner, Body::Menu(rows), centre);
        }
    }

    /// Recent files and tasks of an application. Nearly always there at once; when Windows takes
    /// longer the menu opens without them, and they join it as soon as they come.
    fn jump_of(&mut self, i: usize) -> jump::List {
        let (app, window) = (self.items[i].app.clone(), self.hwnd.0 as isize);
        let id = app.id.clone();
        if let Some((_, r)) = self.reading.take_if(|(of, _)| *of == id) {
            if let Ok(l) = r.try_recv() {
                return l;
            }
        }
        let (send, receive) = channel();
        std::thread::spawn(move || {
            let _ = send.send(jump::list(&app, popup::EXTRA_ROWS));
            unsafe { _ = PostMessageW(Some(wl::hwnd(window)), WM_START_DATA, WPARAM(0), LPARAM(0)) };
        });
        match receive.recv_timeout(Duration::from_millis(120)) {
            Ok(l) => l,
            Err(_) => {
                self.reading = Some((id, receive));
                jump::List::default()
            }
        }
    }

    /// The tasks come last, next to the other commands.
    fn jump_rows(&mut self, mut l: jump::List) -> Vec<Row> {
        if l.places.is_empty() {
            // With files there is also a title, and they leave room for a few tasks.
            l.tasks.truncate(if l.recent.is_empty() { popup::EXTRA_ROWS } else { 3 });
            l.recent.truncate(popup::EXTRA_ROWS - 1 - l.tasks.len().min(popup::EXTRA_ROWS - 1));
        } else {
            l.places.truncate(popup::PLACES);
            l.recent.truncate(popup::EXPLORER_RECENT);
            l.tasks.clear();
        }
        self.jump.clear();
        let mut rows: Vec<Row> = Vec::new();
        for (title, items) in [("", l.places), ("Recientes", l.recent), ("", l.tasks)] {
            let mut divided = !rows.is_empty();
            if !title.is_empty() && !items.is_empty() {
                rows.push(Row { enabled: false, divided, ..Row::new(title, Action::Jump(usize::MAX)) });
                divided = false;
            }
            for item in items {
                rows.push(Row { divided, ..Row::new(&item.name, Action::Jump(self.jump.len())) });
                self.jump.push(item);
                divided = false;
            }
        }
        rows
    }

    /// Show a panel that stays until the user is done with it.
    fn show_panel(&mut self, owner: String, body: Body, centre: f32) {
        // Taking the keyboard is what lets Escape, the arrows or a click elsewhere close the menu.
        unsafe {
            // Also from another menu of ours, which closes when it loses it.
            let fg = GetForegroundWindow();
            if fg != self.hwnd {
                self.before_menu = fg.0 as isize;
                wl::take_front(self.hwnd);
            }
        }
        self.show_popup(owner, body, centre);
    }

    /// Close the menu and give the keyboard back to the window that had it.
    fn dismiss_menu(&mut self) {
        self.close_popup();
        unsafe {
            if GetForegroundWindow() == self.hwnd {
                let before = wl::hwnd(self.before_menu);
                // A menu of ours that has closed since then.
                let there = IsWindowVisible(before).as_bool();
                let _ = SetForegroundWindow(if there { before } else { wl::hwnd(outside()) });
            }
        }
    }

    fn run_action(&mut self, action: Action) {
        if action == Action::PowerMenu {
            let old = self.popup.as_ref().map(|p| (p.owner.clone(), p.centre()));
            let (owner, centre) = old.unwrap_or_default();
            return self.show_popup(owner, power_menu(), centre);
        }
        let owner = self.popup.as_ref().map(|p| p.owner.clone()).unwrap_or_default();
        let item = self.items.iter().position(|i| i.app.id == owner);
        if matches!(action, Action::Open | Action::Jump(_) | Action::Tool(_) | Action::Prefs) {
            // Keep the foreground: Windows only lets the program in front bring another one forward.
            self.close_popup();
        } else {
            self.dismiss_menu();
        }
        match (action, item) {
            (Action::Open, Some(i)) => self.launch(i),
            (Action::Jump(n), Some(i)) => {
                if let Some(item) = self.jump.get(n) {
                    jump::open(item, &self.items[i].app);
                }
            }
            (Action::TogglePin, Some(i)) => {
                self.items[i].pinned = !self.items[i].pinned;
                self.save_config();
                self.refresh();
            }
            (Action::CloseAll, Some(i)) => self.items[i].windows.iter().for_each(|h| wl::close(*h)),
            (Action::HideTaskbar | Action::AutoHide, _) => {
                if action == Action::HideTaskbar {
                    self.cfg.hide_taskbar = self.mode == Mode::Shown;
                } else {
                    self.cfg.autohide = !self.cfg.autohide;
                }
                self.save_config();
            }
            (Action::Prefs, _) => push(self.hwnd.0 as isize, Event::Prefs),
            (Action::Tool(i), _) => (TOOLS[i].1)(),
            (Action::Power(p), _) => start::power(p),
            (Action::Quit, _) => unsafe { PostQuitMessage(0) },
            _ => {}
        }
    }

    fn launch(&mut self, i: usize) {
        if let Some(t) = &self.items[i].app.target {
            apps::launch(t);
            // A small hop tells that the click was understood while the program loads.
            self.items[i].scale.value = 0.8;
            self.dirty = true;
        }
    }

    /// Win and a digit, as Windows does: open the application, bring its window or minimize it; with
    /// several windows, go through them in turn. `new` (with Shift) always opens another one.
    fn number(&mut self, place: usize, new: bool) {
        let Some(item) = self.items.get(place) else { return };
        if self.slides() {
            // Show which icon the key was for.
            self.shown.target = 1.0;
            unsafe { SetTimer(Some(self.hwnd), TIMER_CONCEAL, CALL_SHOWN, None) };
        }
        let windows = item.windows.clone();
        if new || windows.is_empty() {
            return self.launch(place);
        }
        let last = || RECENT.with_borrow(|r| windows.iter().min_by_key(|h| r.iter().position(|w| w == *h).unwrap_or(usize::MAX)).copied());
        let window = match windows.iter().position(|h| *h == self.active) {
            Some(i) if windows.len() > 1 => windows[(i + 1) % windows.len()],
            Some(i) => windows[i],
            None => last().unwrap_or(windows[0]),
        };
        wl::activate_or_minimize(window, window == self.active);
        self.items[place].scale.value = 0.8;
        self.close_popup();
        self.dirty = true;
    }

    fn click_item(&mut self, i: usize) {
        self.quiet = true;
        // Straight to the window that asks, even among several.
        if let Some(h) = self.items[i].calling {
            wl::activate_or_minimize(h, false);
            self.close_popup();
            return;
        }
        match self.items[i].windows.as_slice() {
            [] => {
                self.launch(i);
                self.close_popup();
            }
            [h] => {
                wl::activate_or_minimize(*h, *h == self.active);
                self.close_popup();
            }
            // Several windows: let the user choose.
            _ => self.preview(i),
        }
    }

    fn click_popup(&mut self, hit: Hit) {
        let Some(p) = &self.popup else { return };
        match (&p.body, hit) {
            (Body::Cards(c), Hit::Card(i)) => {
                wl::activate_or_minimize(c[i].hwnd, false);
                self.quiet = true;
                self.close_popup();
            }
            (Body::Cards(c), Hit::Close(i)) => wl::close(c[i].hwnd),
            (Body::Menu(r), Hit::Row(i)) => self.run_action(r[i].action),
            (Body::Music(_), Hit::Previous) => media::command(Command::Previous),
            (Body::Music(_), Hit::Toggle) => media::command(Command::Toggle),
            (Body::Music(_), Hit::Next) => media::command(Command::Next),
            (Body::Tray(icons), Hit::Tray(i)) => self.click_tray(icons[i].0, false),
            (Body::Calendar(m), Hit::PreviousMonth | Hit::NextMonth | Hit::ThisMonth) => {
                let month = match hit {
                    Hit::PreviousMonth => m.moved(-1),
                    Hit::NextMonth => m.moved(1),
                    _ => Month::current(),
                };
                if let Some(p) = &mut self.popup {
                    p.body = Body::Calendar(month);
                }
                self.dirty = true;
            }
            (Body::Quick(q), _) => match hit {
                Hit::Mute => {
                    if let Some(a) = &self.audio {
                        a.toggle_mute();
                    }
                    self.read_volume();
                }
                Hit::Device(i) => {
                    if let Some(a) = &self.audio {
                        a.use_output(&q.devices[i].id);
                    }
                }
                Hit::Switch(i) => {
                    let (which, on) = q.net.switches[i];
                    net::set_switch(which, !on);
                }
                Hit::More(i) => self.turn_page(Page::of(q.net.switches[i].0)),
                Hit::Back => self.turn_page(Page::Main),
                // With Wi-Fi, the list of networks is right here.
                Hit::Network if q.net.switches.iter().any(|(s, _)| *s == net::Switch::Wifi) => self.turn_page(Page::Wifi),
                Hit::Entry(i) if q.page == Page::Wifi => {
                    let Some(n) = q.net.networks.all().get(i) else { return };
                    if n.connected || n.can_join() {
                        net::use_network(n);
                    } else {
                        // Its password is for Windows to ask.
                        apps::launch("ms-availablenetworks:");
                        self.close_popup();
                    }
                }
                Hit::Entry(i) => {
                    let Some(d) = q.net.devices.all().get(i) else { return };
                    if d.sound {
                        net::use_device(d);
                    } else {
                        apps::launch("ms-settings:bluetooth");
                        self.close_popup();
                    }
                }
                Hit::Note if !q.denied() => {}
                Hit::Network | Hit::NetworkSettings | Hit::SoundSettings | Hit::ListSettings | Hit::Note | Hit::Battery => {
                    let (denied, page) = (q.denied(), q.page);
                    apps::launch(match hit {
                        Hit::SoundSettings => "ms-settings:sound",
                        Hit::Battery => "ms-settings:powersleep",
                        _ if denied => "ms-settings:privacy-location",
                        Hit::ListSettings if page == Page::Wifi => "ms-settings:network-wifi",
                        Hit::ListSettings => "ms-settings:bluetooth",
                        _ => "ms-settings:network",
                    });
                    self.close_popup();
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn stop_timer(&self, id: usize) {
        unsafe { _ = KillTimer(Some(self.hwnd), id) };
    }

    /// Give the pointer a moment to cross the gap between the bar and the panel.
    fn leave_popup(&mut self) {
        if self.popup_open() && !self.stays_open() && !self.leaving {
            self.leaving = true;
            unsafe { SetTimer(Some(self.hwnd), TIMER_AWAY, 250, None) };
        }
    }

    fn stay_in_popup(&mut self) {
        self.leaving = false;
        self.stop_timer(TIMER_AWAY);
    }

    /// The pointer moved: light up what is under it and decide whether a preview should come or go.
    fn point_at(&mut self, x: f32, y: f32) {
        let side = self.side();
        let mut in_zone = false;
        if let Some(p) = self.popup.as_mut().filter(|p| !p.closing()) {
            in_zone = p.zone(side).contains(x, y);
            let hit = p.hit(side, x, y);
            // The keyboard's choice stays until the pointer picks another row.
            if hit.is_some() || !p.is_menu() {
                p.hot = hit;
            }
        }
        let before = self.spot();
        self.set_hot(self.hit(x, y));
        self.set_hot_widget(self.widget_hit(x, y), x, y);
        self.set_hot_sys(self.sys_hit(x, y));
        if self.stays_open() {
            return;
        }
        let now = self.spot();
        let own = now.is_some_and(|s| {
            let owner = self.owner_of(s);
            self.popup.as_ref().is_some_and(|p| p.owner == owner)
        });
        if in_zone || (own && self.popup_open()) {
            self.stay_in_popup();
        } else if let Some(s) = now.filter(|_| !self.quiet) {
            if now != before {
                // Just passing by with files must not bring windows forward.
                if self.popup_open() && !self.carrying {
                    self.hint(s);
                } else {
                    let wait = if self.carrying { CARRY_WAIT } else { 350 };
                    unsafe { SetTimer(Some(self.hwnd), TIMER_HOVER, wait, None) };
                }
            }
        } else if now.is_none() {
            self.stop_timer(TIMER_HOVER);
            self.leave_popup();
        }
    }

    /// The pointer touched the edge where the bar hides. Returns whether the bar is still hidden.
    fn reveal_soon(&mut self) -> bool {
        let away = self.shown.target == 0.0;
        // Wait a moment: the pointer may just be passing by the edge.
        if away && !self.reveal_pending {
            self.reveal_pending = true;
            unsafe { SetTimer(Some(self.hwnd), TIMER_REVEAL, 120, None) };
        }
        away
    }

    /// Something is carried over the bar. Resting on an icon brings its window forward, to drop it there.
    fn carry(&mut self, x: f32, y: f32) {
        (self.carrying, self.tracking) = (true, true);
        if self.reveal_soon() {
            return;
        }
        let card = |a: &Self| a.popup.as_ref().and_then(|p| p.hot);
        let before = card(self);
        self.point_at(x, y);
        if card(self) != before {
            unsafe { SetTimer(Some(self.hwnd), TIMER_HOVER, CARRY_WAIT, None) };
        }
        self.dirty = true;
    }

    /// What is carried rested on an icon or a preview. Returns whether that brought a window forward.
    fn carried_to(&mut self) -> bool {
        let open = self.popup.as_ref().filter(|p| !p.closing());
        let window = match (open, self.hot) {
            (Some(Popup { body: Body::Cards(c), hot: Some(Hit::Card(i) | Hit::Close(i)), .. }), _) => Some(c[*i].hwnd),
            // Among several, the user chooses in the previews.
            (_, Some(i)) => Some(self.items[i].windows.as_slice()).filter(|w| w.len() == 1).map(|w| w[0]),
            _ => None,
        };
        if let Some(h) = window {
            wl::bring_under_drag(h);
            self.quiet = true;
            self.close_popup();
        }
        window.is_some()
    }

    /// Returns whether an icon is being dragged.
    fn drag_to(&mut self, x: f32, y: f32) -> bool {
        let Some(d) = &mut self.drag else { return false };
        if !d.moving {
            if (x - d.from.0).hypot(y - d.from.1) < DRAG {
                return false;
            }
            d.moving = true;
            self.pressed = None;
            self.quiet = true;
        }
        let (id, grip) = (d.id.clone(), d.grip);
        self.close_popup();
        let Some(from) = self.items.iter().position(|i| i.app.id == id) else { return false };
        let pad = (BAR - CELL) / 2.0 + self.lead();
        let last = (self.items.len() - 1) as f32;
        let left = (x - self.bar_x.value - grip).clamp(pad - 8.0, pad + last * (CELL + GAP) + 8.0);
        let to = ((left - pad) / (CELL + GAP)).round().clamp(0.0, last) as usize;
        if to != from {
            let item = self.items.remove(from);
            self.items.insert(to, item);
            self.hot = Some(to);
        }
        self.items[to].x.snap(left);
        self.layout();
        self.items[to].scale.target = 1.14;
        self.dirty = true;
        true
    }

    fn end_drag(&mut self) -> bool {
        let moved = self.drag.take().is_some_and(|d| d.moving);
        if moved {
            self.layout();
            self.update_targets();
            self.save_config();
        }
        moved
    }

    fn update_targets(&mut self) {
        for (i, it) in self.items.iter_mut().enumerate() {
            let hot = self.hot == Some(i);
            it.hover.target = if hot { 1.0 } else { 0.0 };
            // As in Luces: grow a little on hover, squish on press.
            it.scale.target = match (self.pressed == Some(i), hot) {
                (true, _) => 0.9,
                (_, true) => 1.08,
                _ => 1.0,
            };
        }
        self.dirty = true;
    }

    fn handle(&mut self, e: Event) {
        match e {
            Event::Changed => unsafe {
                SetTimer(Some(self.hwnd), TIMER_REFRESH, 50, None);
            },
            Event::Refresh => {
                unsafe { _ = KillTimer(Some(self.hwnd), TIMER_REFRESH) };
                self.refresh();
            }
            Event::Clock => self.tick_clock(),
            Event::WallpaperSoon => unsafe {
                SetTimer(Some(self.hwnd), TIMER_WALLPAPER, 400, None);
            },
            Event::Wallpaper => {
                unsafe { _ = KillTimer(Some(self.hwnd), TIMER_WALLPAPER) };
                self.load_wallpaper();
            }
            Event::Display => {
                self.place();
                let _ = self.rebuild_renderer();
                self.tick_clock();
                self.refresh();
                self.settle();
                // Windows announces a change of screens in several steps.
                if self.main {
                    unsafe { SetTimer(Some(self.hwnd), TIMER_MONITORS, 800, None) };
                }
            }
            Event::Monitors => self.stop_timer(TIMER_MONITORS),
            Event::Config(from, cfg) => self.apply_config(*cfg, from == self.hwnd.0 as isize),
            Event::Media => self.media_changed(),
            Event::Stats => self.read_meters(),
            // For the Start menu.
            Event::StartData => {
                let open = self.popup.as_ref().filter(|p| p.is_menu() && !p.closing()).map(|p| p.owner.clone());
                let wanted = self.reading.as_ref().is_some_and(|(of, _)| Some(of) == open.as_ref());
                let item = open.and_then(|o| self.items.iter().position(|i| i.app.id == o));
                match item {
                    Some(i) if wanted => self.open_menu(Some(i), 0.0),
                    _ => self.reading = None,
                }
            }
            Event::Start(_) | Event::Prefs | Event::Chord(_) | Event::Number(..) | Event::Char(_) => {}
            Event::PlayerTick => {
                self.run_player();
                self.dirty = true;
            }
            Event::AppBarMoved => {
                let before = self.frame;
                self.reserve();
                if before != self.frame {
                    self.load_wallpaper();
                }
            }
            Event::Move(x, y) => {
                let (x, y) = (x / self.scale, y / self.scale);
                if !self.tracking {
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    // Automated tests post pointer messages while the real pointer is elsewhere.
                    let test = std::env::var_os("CORNISA_TEST").is_some();
                    self.tracking = test || unsafe { TrackMouseEvent(&mut t) }.is_ok();
                }
                if let Some(which) = self.sliding {
                    if let Some(v) = self.popup.as_ref().and_then(|p| p.slider_value(self.side(), which, x)) {
                        self.slide_to(which, v);
                    }
                    return;
                }
                if self.drag_to(x, y) || self.drag_widget_to(x, y) {
                    return;
                }
                if self.reveal_soon() {
                    return;
                }
                let inside = self.bar().contains(x, y);
                self.light.target = if inside { 1.0 } else { 0.0 };
                if inside {
                    self.light_at = (x, y);
                }
                self.point_at(x, y);
                self.dirty = true;
            }
            Event::Carry(Some((x, y))) => {
                let at = ((x - self.frame.left) as f32 / self.scale, (y - self.frame.top) as f32 / self.scale);
                self.carry(at.0, at.1);
            }
            Event::Carry(None) => {
                self.carrying = false;
                self.handle(Event::Leave);
            }
            Event::Leave => {
                self.tracking = false;
                if self.slides() {
                    self.conceal_soon();
                }
                self.light.target = 0.0;
                self.set_hot(None);
                self.set_hot_widget(None, 0.0, 0.0);
                self.set_hot_sys(None);
                self.stop_timer(TIMER_HOVER);
                self.leave_popup();
                self.dirty = true;
            }
            Event::ExplorerSoon => unsafe {
                SetTimer(Some(self.hwnd), TIMER_EXPLORER, 1500, None);
            },
            Event::Explorer => {
                // A new Explorer knows nothing about our strip.
                unsafe { _ = KillTimer(Some(self.hwnd), TIMER_EXPLORER) };
                self.appbar = None;
                self.appbar = AppBar::register(self.hwnd, WM_APPBAR);
                self.mode_changed(self.mode);
                self.load_wallpaper();
                if self.main {
                    tray::explorer_restarted();
                }
            }
            Event::Hello(window, shortcut) => {
                self.guardian.connected(window);
                if shortcut {
                    self.guardian.set_mode(self.wanted_mode(), self.cfg.bars == Bars::All);
                } else if self.cfg.hide_taskbar {
                    warn_shortcut_taken();
                }
            }
            Event::Mode(mode) => {
                self.mode_changed(mode);
                // The guardian only talks to the main bar.
                push(0, Event::ModeIs(mode));
            }
            Event::ModeIs(mode) => {
                if self.mode != mode {
                    self.mode_changed(mode);
                }
            }
            Event::GuardianGone => {
                // Nobody is watching any more: give the taskbar back, then try again.
                taskbar::apply(Mode::Shown, true);
                self.mode_changed(Mode::Shown);
                push(0, Event::ModeIs(Mode::Shown));
                self.guardian.restart();
            }
            Event::Reveal => {
                unsafe { _ = KillTimer(Some(self.hwnd), TIMER_REVEAL) };
                self.reveal_pending = false;
                if self.tracking {
                    self.shown.target = 1.0;
                    self.run_meters();
                    self.dirty = true;
                }
            }
            Event::Conceal => {
                unsafe { _ = KillTimer(Some(self.hwnd), TIMER_CONCEAL) };
                if self.slides() && !self.tracking && !self.popup_open() {
                    self.shown.target = 0.0;
                    self.run_meters();
                    self.dirty = true;
                }
            }
            Event::Down(x, y) => {
                let (x, y) = (x / self.scale, y / self.scale);
                self.pressed = self.hit(x, y);
                self.pressed_sys = self.sys_hit(x, y);
                self.pressed_widget = self.widget_hit(x, y);
                if let Some(i) = self.pressed_widget {
                    self.set_hot_widget(Some(i), x, y);
                    let grip = x - self.widget_rect(i).x;
                    self.held = Some(Held { kind: self.widgets[i].kind, from: (x, y), grip, moving: false });
                    unsafe { SetCapture(self.hwnd) };
                }
                let part = self.popup.as_ref().and_then(|p| p.hit(self.side(), x, y));
                if matches!(part, Some(Hit::Slider | Hit::Light | Hit::RowSlider(_) | Hit::Seek)) {
                    self.sliding = part;
                    unsafe { SetCapture(self.hwnd) };
                    push(self.hwnd.0 as isize, Event::Move(x * self.scale, y * self.scale));
                }
                if let Some(i) = self.pressed {
                    let grip = x - self.cell(i).x;
                    self.drag = Some(Drag { id: self.items[i].app.id.clone(), from: (x, y), grip, moving: false });
                    unsafe { SetCapture(self.hwnd) };
                }
                self.update_targets();
            }
            Event::Up(x, y) => {
                let (x, y) = (x / self.scale, y / self.scale);
                let slid = self.sliding.take().is_some();
                if slid && self.popup.as_ref().is_some_and(|p| p.is_menu()) {
                    self.save_config();
                }
                if let Some(Popup { body: Body::Music(p), .. }) = &mut self.popup {
                    if let Some(v) = p.seek.take() {
                        let to = p.media.length.mul_f32(v);
                        p.media.jump(to);
                        media::command(Command::Seek(to));
                        self.dirty = true;
                    }
                }
                let dragged = self.end_drag() | self.end_widget_drag() | slid;
                unsafe { _ = ReleaseCapture() };
                let pressed = self.pressed.take();
                let pressed_sys = self.pressed_sys.take();
                let pressed_widget = self.pressed_widget.take();
                if !dragged {
                    let hit = self.popup.as_ref().and_then(|p| p.hit(self.side(), x, y));
                    let menu = self.stays_open();
                    if let Some(hit) = hit {
                        self.click_popup(hit);
                    } else if let Some(i) = pressed.filter(|i| self.hit(x, y) == Some(*i)) {
                        if menu {
                            self.dismiss_menu();
                        }
                        self.click_item(i);
                    } else if let Some(i) = pressed_widget.filter(|i| self.widget_hit(x, y) == Some(*i)) {
                        self.click_widget(i);
                    } else if let Some(s) = pressed_sys.filter(|s| self.sys_hit(x, y) == Some(*s)) {
                        self.click_sys(s);
                    } else if menu && !self.popup.as_ref().is_some_and(|p| p.zone(self.side()).contains(x, y)) {
                        self.dismiss_menu();
                    }
                }
                self.update_targets();
            }
            Event::Middle(x, y) => {
                if let Some(i) = self.hit(x / self.scale, y / self.scale) {
                    self.launch(i);
                }
            }
            Event::Context(x, y) => {
                let (x, y) = (x / self.scale, y / self.scale);
                let icon = match (self.popup.as_ref(), self.popup.as_ref().and_then(|p| p.hit(self.side(), x, y))) {
                    (Some(Popup { body: Body::Tray(icons), .. }), Some(Hit::Tray(i))) => Some(icons[i].0),
                    _ => None,
                };
                if let Some(key) = icon {
                    self.click_tray(key, true);
                } else if self.drag.is_none() && self.cfg.menus.tools && self.sys_hit(x, y) == Some(Sys::Start) {
                    self.chord(Chord::Tools);
                } else if self.drag.is_none() && self.bar().contains(x, y) {
                    self.open_menu(self.hit(x, y), x);
                }
            }
            Event::Hover => {
                self.stop_timer(TIMER_HOVER);
                if self.carrying && self.carried_to() {
                    return;
                }
                if let Some(s) = self.spot().filter(|_| !self.quiet && self.pressed.is_none() && !self.stays_open()) {
                    self.hint(s);
                }
            }
            Event::Away => {
                self.stay_in_popup();
                if !self.stays_open() {
                    self.close_popup();
                }
            }
            Event::Key(key) if self.stays_open() => {
                let Some(p) = &mut self.popup else { return };
                match VIRTUAL_KEY(key) {
                    VK_ESCAPE => self.dismiss_menu(),
                    VK_DOWN | VK_TAB => p.hot = p.next_row(true),
                    VK_UP => p.hot = p.next_row(false),
                    VK_RETURN | VK_SPACE => {
                        if let Some(hit) = p.hot {
                            self.click_popup(hit);
                        }
                    }
                    _ => {}
                }
                self.dirty = true;
            }
            Event::Key(_) => {}
            Event::Deactivated => {
                if self.stays_open() {
                    self.close_popup();
                }
            }
            Event::CaptureLost => {
                self.sliding = None;
                self.end_drag();
                self.end_widget_drag();
            }
            Event::Wheel(notches, x, y) => {
                let (x, y) = ((x - self.frame.left) as f32 / self.scale, (y - self.frame.top) as f32 / self.scale);
                if self.shown.target > 0.0 {
                    self.wheel(notches, x, y);
                }
            }
            Event::VolumeDone => {
                self.stop_timer(TIMER_VOLUME);
                if matches!(&self.popup, Some(Popup { body: Body::Volume { .. }, .. })) {
                    self.close_popup();
                }
            }
            Event::Tray => self.refresh_panel(Sys::Tray.owner()),
            Event::WallpaperFrame => {
                let Some(b) = self.backdrop.as_ref().filter(|b| b.take()) else { return };
                let top = self.strip().top - self.frame.top;
                if let Some(r) = &mut self.renderer {
                    if let Err(e) = r.set_live_strip(&b.strip, top) {
                        cornisa_config::note!("cornisa: wallpaper picture not used: {e}");
                    }
                }
                self.dirty = true;
            }
            Event::Battery => self.read_battery(),
            Event::Net => {
                self.net = net::state();
                self.refresh_panel(Sys::Net.owner());
                self.dirty = true;
            }
            Event::Audio(what) => {
                if what == DEVICES_CHANGED {
                    if let Some(a) = &mut self.audio {
                        a.reconnect();
                    }
                    self.mixer = None;
                }
                self.read_volume();
                if what == DEVICES_CHANGED {
                    self.refresh_panel(Sys::Sound.owner());
                }
            }
        }
    }

}

const TOOLS_OWNER: &str = "#tools";

/// Name, what it does, and whether a line goes above it.
type Tool = (&'static str, fn(), bool);

/// The menu of Win+X.
const TOOLS: [Tool; 9] = [
    ("Terminal", || apps::launch("wt.exe"), false),
    ("Terminal (administrador)", || start::run_as_admin("wt.exe"), false),
    ("Administrador de tareas", || apps::launch("taskmgr.exe"), false),
    ("Aplicaciones instaladas", || apps::launch("ms-settings:appsfeatures"), true),
    ("Administrador de dispositivos", || apps::launch("devmgmt.msc"), false),
    ("Administración de discos", || apps::launch("diskmgmt.msc"), false),
    ("Información del sistema", || apps::launch("ms-settings:about"), false),
    ("Ejecutar…", start::run_box, true),
    ("Mostrar el escritorio", start::show_desktop, false),
];

fn tools_menu() -> Body {
    let mut rows: Vec<Row> =
        TOOLS.iter().enumerate().map(|(i, (t, _, line))| Row { divided: *line, ..Row::new(*t, Action::Tool(i)) }).collect();
    rows.push(Row::new("Apagar o cerrar…", Action::PowerMenu));
    Body::Menu(rows)
}

fn power_menu() -> Body {
    let all = [
        ("Bloquear", Power::Lock),
        ("Suspender", Power::Sleep),
        ("Cerrar sesión", Power::SignOut),
        ("Reiniciar", Power::Restart),
        ("Apagar", Power::Shutdown),
    ];
    Body::Menu(all.map(|(t, p)| Row::new(t, Action::Power(p))).into())
}

/// A volume after some wheel notches, in whole percents.
fn turned(v: f32, notches: f32) -> f32 {
    ((v + notches * NOTCH) * 100.0).round() / 100.0
}

/// On its own thread, so the bar keeps working while the message is open.
fn warn_shortcut_taken() {
    std::thread::spawn(|| unsafe {
        let text = w!("Otro programa usa Ctrl + Alt + Mayús + R, el atajo que recupera la barra de Windows. \
Por seguridad, Cornisa no la ocultará mientras ese atajo no esté libre.");
        MessageBoxW(None, text, w!("Cornisa"), MB_OK | MB_ICONINFORMATION);
    });
}

impl Drop for App {
    /// The reserved strip is given back while the window still exists.
    fn drop(&mut self) {
        unsafe {
            if let Some((_, h)) = self.follow.take() {
                let _ = UnhookWinEvent(h);
            }
            let _ = DeregisterShellHookWindow(self.hwnd);
            drops::stop(self.hwnd);
            self.appbar = None;
            self.renderer = None;
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
