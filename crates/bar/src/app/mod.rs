//! The bar's window and message loop. Nothing is polled: the thread sleeps in `GetMessage` and only
//! runs a frame loop while something is actually moving.

mod desk;
mod events;
mod hub;
mod items;
mod layout;
mod popups;
mod widgets;

pub use hub::run;
use hub::on_event;
use desk::Desk;
use popups::warn_shortcut_taken;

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
    /// The weather changed.
    Weather,
    /// Files let go on a window, from Explorer.
    Dropped(Vec<String>),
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
