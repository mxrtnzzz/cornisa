//! Widgets on the desktop: the clock, the weather, the month, the computer's meters and the music. Each one is a window of its own
//! with the bar's own glass, kept under every other window. They stay put: a right click on one shows a grid of squares over the
//! screen, and while it is there they are dragged from square to square. A click outside them, or another right click, ends it.

use super::*;
use crate::calendar::ROWS;
use crate::render::{Font, Ink, Piece};
use cornisa_config::{Card as Face, Placed, Shelf};
use cornisa_shell::weather::{self, State as Sky};

/// The weather changed.
pub(super) const WM_WEATHER: u32 = WM_APP + 10;
pub(super) const CLASS: PCWSTR = w!("Cornisa.Desk");

// Logical pixels.
const W: f32 = 300.0;
const DAY_H: f32 = 35.0;
/// The side of a square of the grid. Every widget measures whole squares.
const GRID: f32 = 20.0;
const RADIUS: f32 = 22.0;
/// From the screen's edges, and between two widgets: one square.
const MARGIN: f32 = GRID;
const BETWEEN: f32 = GRID;
/// Kept free above the bottom of the screen, where the bar is.
const BAR_ROOM: f32 = 96.0;

/// A library's icons: so many across, each in a cell this tall.
const ACROSS: usize = 4;
const APP_H: f32 = 78.0;
const ICON: f32 = 40.0;
const BIN_ICON: f32 = 56.0;
/// The games widget: so many games, as portrait covers this big, or icons this big for the launchers without covers.
const GAMES: usize = 6;
const COVER_W: f32 = 76.0;
const COVER_H: f32 = 112.0;
const GAME_ICON: f32 = 44.0;

/// The height of a small widget. The others are two, three… of them with the gaps between, so that the widgets of two
/// columns always line up.
const UNIT: f32 = 140.0;

fn units(n: usize) -> f32 {
    UNIT * n as f32 + BETWEEN * (n.max(1) - 1) as f32
}

fn size(f: Face, desk: &cornisa_config::Desk) -> (f32, f32) {
    match f {
        Face::Clock => (W, units(1)),
        Face::Weather => (W, units(1)),
        Face::Calendar => (W, units(2)),
        Face::Meters => (W, units(1)),
        Face::Music => (W, units(1)),
        Face::Bin => (W, units(1)),
        Face::Games => (W, units(2)),
        Face::Shelf(id) => {
            let n = desk.shelf(id).map_or(0, |s| s.apps.len());
            let rows = n.div_ceil(ACROSS).max(1) as f32;
            let needed = 50.0 + APP_H * rows;
            (W, units((1..).find(|&n| units(n) >= needed).unwrap_or(1)))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Previous,
    Toggle,
    Next,
    TaskManager,
    OpenBin,
    EmptyBin,
    /// The game at this place.
    Play(usize),
    /// The library's app at this place.
    Launch(usize),
    /// Takes the library's app at this place out of it.
    Remove(usize),
}

struct Press {
    /// Where the pointer and the window were, screen px.
    cursor: POINT,
    origin: (i32, i32),
    moving: bool,
    act: Option<Act>,
}

struct Card {
    face: Face,
    window: HWND,
    renderer: Renderer,
    scale: f32,
    shown: bool,
    dirty: bool,
    hits: Vec<(Rect, Act)>,
    press: Option<Press>,
    /// The song's picture, by its revision.
    art: Option<(u32, Option<ID2D1Bitmap1>)>,
    /// The song's picture blurred, by its revision: the music's background.
    haze: Option<(u32, Option<ID2D1Bitmap1>)>,
    /// Its size, logical px.
    size: (f32, f32),
    /// A library's icons, by what they open.
    icons: Vec<(String, Option<ID2D1Bitmap1>)>,
}

impl Drop for Card {
    fn drop(&mut self) {
        unsafe { _ = DestroyWindow(self.window) };
    }
}

struct Info {
    time: String,
    date: String,
    month: Month,
    media: Option<Media>,
    meters: [Option<f32>; 3],
    sky: Sky,
    /// What the Recycle Bin holds: how many things and their bytes.
    bin: Option<(u64, u64)>,
    /// Windows' accent colour, for what stands out.
    accent: (f32, f32, f32),
    games: Vec<cornisa_shell::games::Game>,
}

/// The grid over one screen while the widgets are being placed.
struct Grid {
    window: HWND,
    _renderer: Renderer,
}

impl Drop for Grid {
    fn drop(&mut self) {
        unsafe { _ = DestroyWindow(self.window) };
    }
}

/// While the grid is shown the widgets go above everything, the grid just under them.
static PLACING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn placing() -> bool {
    PLACING.load(std::sync::atomic::Ordering::Relaxed)
}

pub(super) struct Desk {
    grids: Vec<Grid>,
    compositor: Compositor,
    cfg: Config,
    /// Never shown: the timers and the news of the music and the weather come to it.
    post: HWND,
    cards: Vec<Card>,
    info: Info,
    meters: Meters,
    /// Two-second beats, to look for games now and then.
    beats: u32,
    music: bool,
    sky: bool,
}

fn make_window() -> Result<HWND> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let ex = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let hwnd = CreateWindowExW(ex, CLASS, w!("Cornisa"), WS_POPUP, 0, 0, 10, 10, None, None, Some(instance), None)?;
        let on = 1i32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &on as *const _ as *const _, 4);
        Ok(hwnd)
    }
}

fn dpi_scale(window: HWND) -> f32 {
    unsafe { GetDpiForWindow(window).max(96) as f32 / 96.0 }
}

/// The desk windows' own procedure: they stay under every other window, whatever asks them up.
pub(super) unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_WINDOWPOSCHANGING if !placing() => {
            let p = unsafe { &mut *(lp.0 as *mut WINDOWPOS) };
            p.hwndInsertAfter = HWND_BOTTOM;
            p.flags &= !SWP_NOZORDER;
            LRESULT(0)
        }
        WM_WEATHER => {
            push(h.0 as isize, Event::Weather);
            LRESULT(0)
        }
        WM_DROPFILES => {
            use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};
            let drop = HDROP(wp.0 as *mut _);
            let mut files = Vec::new();
            unsafe {
                for i in 0..DragQueryFileW(drop, u32::MAX, None) {
                    let mut buf = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
                    let n = DragQueryFileW(drop, i, Some(&mut buf)) as usize;
                    files.push(String::from_utf16_lossy(&buf[..n]));
                }
                DragFinish(drop);
            }
            push(h.0 as isize, Event::Dropped(files));
            LRESULT(0)
        }
        _ => unsafe { hub::wndproc(h, msg, wp, lp) },
    }
}

fn capitalised(mut s: String) -> String {
    if let Some(c) = s.chars().next() {
        s.replace_range(..c.len_utf8(), &c.to_uppercase().to_string());
    }
    s
}

impl Desk {
    pub(super) fn new(compositor: Compositor, cfg: &Config) -> Result<Self> {
        let post = make_window()?;
        let info = Info { time: String::new(), date: String::new(), month: Month::current(), media: None, meters: [None; 3], sky: Sky::Waiting, bin: None, accent: cornisa_shell::accent::colour(), games: Vec::new() };
        let mut d = Self { grids: Vec::new(), compositor, cfg: cfg.clone(), post, cards: Vec::new(), info, meters: Meters::default(), beats: 0, music: false, sky: false };
        d.build();
        Ok(d)
    }

    pub(super) fn owns(&self, to: isize) -> bool {
        let mine = |h: HWND| h.0 as isize == to;
        to != 0 && (mine(self.post) || self.cards.iter().any(|c| mine(c.window)) || self.grids.iter().any(|g| mine(g.window)))
    }

    fn wanted(&self) -> Vec<Placed> {
        if self.cfg.desk.on { self.cfg.desk.cards.clone() } else { Vec::new() }
    }

    /// Makes the widgets the settings ask for, where they belong, and drops the others.
    fn build(&mut self) {
        let wanted = self.wanted();
        if wanted.is_empty() {
            self.place_mode(false);
        }
        // A library that gained or lost a row of apps is made again, at its new size.
        let desk = &self.cfg.desk;
        self.cards.retain(|c| wanted.iter().any(|p| p.card == c.face) && c.size == size(c.face, desk));
        let places = self.places(&wanted);
        for (p, at) in wanted.iter().zip(places) {
            if let Some(c) = self.cards.iter().find(|c| c.face == p.card) {
                // While they are being placed they stay above the grid.
                let z = if placing() { SWP_NOZORDER } else { SWP_NOACTIVATE };
                unsafe { _ = SetWindowPos(c.window, Some(HWND_BOTTOM), at.0, at.1, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | z) };
                continue;
            }
            match self.make(p.card, at) {
                Ok(c) => self.cards.push(c),
                Err(e) => cornisa_config::note!("cornisa: no desktop widget: {e}"),
            }
        }
        self.cards.sort_by_key(|c| wanted.iter().position(|p| p.card == c.face));
        self.listen();
        self.refresh_all();
        // One made again while they are being placed goes above the grid too.
        if placing() {
            for c in &self.cards {
                unsafe { _ = SetWindowPos(c.window, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
            }
        }
    }

    /// Where each widget goes: where the user left it, or in columns from the top right of the main screen.
    fn places(&self, wanted: &[Placed]) -> Vec<(i32, i32)> {
        let screens = monitors::all();
        let Some(main) = screens.first().map(|m| m.rect) else { return vec![(0, 0); wanted.len()] };
        let scale = dpi_scale(self.post);
        let px = |v: f32| (v * scale).round() as i32;
        let (g, shadow) = (px(GRID), px(SHADOW));
        // The last whole square before the right edge, less the margin.
        let right = main.left + (main.right - main.left) / g * g - px(MARGIN);
        let top = main.top + px(MARGIN);
        let (mut x, mut y) = (right - px(W), top);
        let on_a_screen = |(ax, ay): (i32, i32)| screens.iter().any(|m| intersects(&m.rect, &RECT { left: ax, top: ay, right: ax + 40, bottom: ay + 40 }));
        let mut out = Vec::new();
        for p in wanted {
            let h = px(size(p.card, &self.cfg.desk).1);
            if y + h > main.bottom - px(BAR_ROOM) && y > top {
                (x, y) = (x - px(W + BETWEEN), top);
            }
            // The window has the shadow around the card.
            let default = (x - shadow, y - shadow);
            y += h + px(BETWEEN);
            out.push(p.at.filter(|&a| on_a_screen(a)).unwrap_or(default));
        }
        out
    }

    fn make(&mut self, face: Face, at: (i32, i32)) -> Result<Card> {
        let window = make_window()?;
        let (w, h) = size(face, &self.cfg.desk);
        let mut scale = dpi_scale(self.post);
        let px = |v: f32, s: f32| (v * s).round() as i32;
        unsafe {
            SetWindowPos(window, Some(HWND_BOTTOM), at.0, at.1, px(w + SHADOW * 2.0, scale), px(h + SHADOW * 2.0, scale), SWP_NOACTIVATE)?;
            // On another screen, another scale.
            let own = dpi_scale(window);
            if own != scale {
                scale = own;
                SetWindowPos(window, Some(HWND_BOTTOM), at.0, at.1, px(w + SHADOW * 2.0, scale), px(h + SHADOW * 2.0, scale), SWP_NOACTIVATE)?;
            }
        }
        let size = (px(w + SHADOW * 2.0, scale) as u32, px(h + SHADOW * 2.0, scale) as u32);
        let renderer = Renderer::new(window, &self.compositor, size, scale, &self.cfg)?;
        let mut card = Card { face, window, renderer, scale, shown: false, dirty: true, hits: Vec::new(), press: None, art: None, haze: None, size: (w, h), icons: Vec::new() };
        card.backdrop();
        if matches!(face, Face::Shelf(_) | Face::Bin) {
            // Shortcuts, programs and games let go on it from Explorer or the desktop.
            unsafe {
                windows::Win32::UI::Shell::DragAcceptFiles(window, true);
                // Explorer may run with fewer rights than Cornisa: its drops must still get through.
                const WM_COPYGLOBALDATA: u32 = 0x0049;
                for m in [WM_DROPFILES, WM_COPYDATA, WM_COPYGLOBALDATA] {
                    let _ = ChangeWindowMessageFilterEx(window, m, MSGFLT_ALLOW, None);
                }
            }
        }
        Ok(card)
    }

    /// Shows the grid over every screen, with the widgets above everything, or puts it all back.
    fn place_mode(&mut self, on: bool) {
        if on == placing() {
            return;
        }
        PLACING.store(on, std::sync::atomic::Ordering::Relaxed);
        // The libraries show how to take their apps out.
        self.refresh_all();
        if !on {
            self.grids.clear();
            for c in &self.cards {
                // A window above everything loses that when sent to the bottom.
                unsafe { _ = SetWindowPos(c.window, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
            }
            return;
        }
        for m in monitors::all() {
            match self.grid(m.rect) {
                Ok(g) => self.grids.push(g),
                Err(e) => cornisa_config::note!("cornisa: no grid for the widgets: {e}"),
            }
        }
        for c in &self.cards {
            unsafe { _ = SetWindowPos(c.window, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
        }
    }

    fn grid(&self, screen: RECT) -> Result<Grid> {
        let window = make_window()?;
        let (w, h) = (screen.right - screen.left, screen.bottom - screen.top);
        unsafe {
            SetWindowPos(window, Some(HWND_TOPMOST), screen.left, screen.top, w, h, SWP_NOACTIVATE)?;
        }
        let scale = dpi_scale(window);
        let renderer = Renderer::new(window, &self.compositor, (w as u32, h as u32), scale, &self.cfg)?;
        let (lw, lh) = (w as f32 / scale, h as f32 / scale);
        let mut pieces = vec![Piece::Fill(Rect { x: 0.0, y: 0.0, w: lw, h: lh }, 0.0, Ink::Shade(0.35))];
        let line = Ink::White(0.09);
        let mut x = 0.0;
        while x < lw {
            pieces.push(Piece::Fill(Rect { x, y: 0.0, w: 1.0 / scale, h: lh }, 0.0, line));
            x += GRID;
        }
        let mut y = 0.0;
        while y < lh {
            pieces.push(Piece::Fill(Rect { x: 0.0, y, w: lw, h: 1.0 / scale }, 0.0, line));
            y += GRID;
        }
        let hint = "Arrastra los widgets a su sitio · Haz clic fuera para terminar";
        let pill = Rect { x: (lw - 560.0) / 2.0, y: 40.0, w: 560.0, h: 44.0 };
        pieces.push(Piece::Fill(pill, 22.0, Ink::Shade(0.6)));
        pieces.push(Piece::Edge(pill, 22.0, Ink::White(0.18)));
        pieces.push(Piece::Text(hint.into(), Font::Strong, pill, Ink::White(0.95)));
        renderer.draw_plain(&pieces)?;
        unsafe { _ = ShowWindow(window, SW_SHOWNOACTIVATE) };
        Ok(Grid { window, _renderer: renderer })
    }

    /// Starts what the widgets need, once: the clock, the meters, the music and the weather.
    fn listen(&mut self) {
        let faces: Vec<Face> = self.cards.iter().map(|c| c.face).collect();
        let has = |f: Face| faces.contains(&f);
        unsafe {
            if has(Face::Meters) || has(Face::Bin) || has(Face::Games) || has(Face::Music) {
                self.read_meters();
                self.read_bin();
                self.read_games();
                SetCoalescableTimer(Some(self.post), TIMER_STATS, 2000, None, 200);
            } else {
                let _ = KillTimer(Some(self.post), TIMER_STATS);
            }
        }
        if has(Face::Music) && !self.music {
            self.music = true;
            media::listen(self.post, WM_MEDIA);
        }
        weather::set_city(Some(&self.cfg.desk.city));
        if has(Face::Weather) && !self.sky {
            self.sky = true;
            weather::listen(self.post, WM_WEATHER);
        }
        self.tick_clock();
        self.info.media = media::state();
        self.info.sky = weather::state();
    }

    fn tick_clock(&mut self) {
        let mut buf = [0u16; 120];
        let text = |b: &[u16], n: i32| String::from_utf16_lossy(&b[..(n - 1).max(0) as usize]);
        unsafe {
            let n = GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, None, PCWSTR::null(), Some(&mut buf));
            self.info.time = text(&buf, n);
            let f = ENUM_DATE_FORMATS_FLAGS(0);
            let n = GetDateFormatEx(PCWSTR::null(), f, None, w!("dddd, d 'de' MMMM"), Some(&mut buf), PCWSTR::null());
            self.info.date = capitalised(text(&buf, n));
            let t = GetLocalTime();
            let into = t.wSecond as u32 * 1000 + t.wMilliseconds as u32;
            SetTimer(Some(self.post), TIMER_CLOCK, 60_020 - into.min(59_999), None);
        }
        self.info.month = Month::current();
        self.touch(&[Face::Clock, Face::Calendar]);
    }

    fn read_meters(&mut self) {
        let now = self.meters.read(true);
        let seen = |v: [Option<f32>; 3]| v.map(|v| v.map(|v| v.round() as i32));
        if seen(now) != seen(self.info.meters) {
            self.touch(&[Face::Meters]);
        }
        self.info.meters = now;
    }

    fn read_games(&mut self) {
        if !self.cards.iter().any(|c| c.face == Face::Games) {
            return;
        }
        let now = cornisa_shell::games::installed();
        if now != self.info.games {
            self.info.games = now;
            self.touch(&[Face::Games]);
        }
    }

    fn read_bin(&mut self) {
        if !self.cards.iter().any(|c| c.face == Face::Bin) {
            return;
        }
        let now = cornisa_shell::bin::state();
        if now != self.info.bin {
            self.info.bin = now;
            self.touch(&[Face::Bin]);
        }
    }

    fn touch(&mut self, faces: &[Face]) {
        for c in self.cards.iter_mut().filter(|c| faces.contains(&c.face)) {
            c.dirty = true;
        }
    }

    fn refresh_all(&mut self) {
        for c in &mut self.cards {
            c.dirty = true;
        }
    }

    /// Settings changed somewhere.
    pub(super) fn configure(&mut self, cfg: &Config) {
        if *cfg == self.cfg {
            return;
        }
        let glass = cfg.glass != self.cfg.glass;
        let desk = cfg.desk != self.cfg.desk;
        self.cfg = cfg.clone();
        if glass {
            for c in &mut self.cards {
                c.renderer.set_glass(&self.cfg.glass);
                c.dirty = true;
            }
        }
        if desk {
            self.build();
        }
    }

    pub(super) fn handle(&mut self, to: isize, e: Event) {
        match e {
            Event::Clock => self.tick_clock(),
            Event::Stats => {
                self.read_meters();
                self.read_bin();
                self.beats += 1;
                // Once a minute.
                if self.beats % 30 == 0 {
                    self.read_games();
                }
                // The song's progress.
                if self.info.media.as_ref().is_some_and(|m| m.playing) {
                    self.touch(&[Face::Music]);
                }
            }
            Event::Media => {
                self.info.media = media::state();
                self.touch(&[Face::Music]);
            }
            Event::Weather => {
                self.info.sky = weather::state();
                self.touch(&[Face::Weather]);
            }
            Event::Monitors => {
                // Other screens, maybe other scales: everything is made again.
                self.cards.clear();
                self.build();
            }
            // On the grid: done.
            Event::Down(..) | Event::Context(..) if self.grids.iter().any(|g| g.window.0 as isize == to) => self.place_mode(false),
            Event::Context(..) => self.place_mode(!placing()),
            Event::Dropped(files) => self.dropped(to, files),
            Event::WallpaperSoon => unsafe {
                SetTimer(Some(self.post), TIMER_WALLPAPER, 400, None);
            },
            Event::Wallpaper => {
                unsafe { _ = KillTimer(Some(self.post), TIMER_WALLPAPER) };
                for c in &mut self.cards {
                    c.backdrop();
                }
            }
            Event::Down(x, y) => self.down(to, x, y),
            Event::Move(..) => self.drag(to),
            Event::Up(..) => self.up(to),
            Event::CaptureLost => {
                if let Some(c) = self.card(to) {
                    c.press = None;
                }
            }
            _ => {}
        }
    }

    fn card(&mut self, to: isize) -> Option<&mut Card> {
        self.cards.iter_mut().find(|c| c.window.0 as isize == to)
    }

    fn down(&mut self, to: isize, x: f32, y: f32) {
        let Some(c) = self.card(to) else { return };
        let (x, y) = (x / c.scale, y / c.scale);
        let act = c.hits.iter().find(|(r, _)| r.contains(x, y)).map(|(_, a)| *a);
        let mut cursor = POINT::default();
        let mut r = RECT::default();
        unsafe {
            let _ = GetCursorPos(&mut cursor);
            let _ = GetWindowRect(c.window, &mut r);
            SetCapture(c.window);
        }
        c.press = Some(Press { cursor, origin: (r.left, r.top), moving: false, act });
    }

    fn drag(&mut self, to: isize) {
        let Some(c) = self.card(to) else { return };
        let Some(p) = &mut c.press else { return };
        let mut now = POINT::default();
        unsafe { _ = GetCursorPos(&mut now) };
        let (dx, dy) = (now.x - p.cursor.x, now.y - p.cursor.y);
        // Only on the grid.
        if !placing() || !p.moving && ((dx * dx + dy * dy) as f32).sqrt() < DRAG * c.scale {
            return;
        }
        p.moving = true;
        let (w, h) = c.size;
        let px = |v: f32| (v * c.scale).round() as i32;
        let (g, shadow, w, h) = (px(GRID).max(1), px(SHADOW), px(w), px(h));
        // Where the card itself would go, then on the nearest square of the screen under the pointer, kept inside it.
        let (x, y) = (p.origin.0 + dx + shadow, p.origin.1 + dy + shadow);
        let screens = monitors::all();
        let inside = |m: &&Monitor| now.x >= m.rect.left && now.x < m.rect.right && now.y >= m.rect.top && now.y < m.rect.bottom;
        let Some(m) = screens.iter().find(inside).or(screens.first()).map(|m| m.rect) else { return };
        let snap = |v: i32, from: i32, room: i32| from + ((v - from) as f32 / g as f32).round().clamp(0.0, ((room / g) as f32).max(0.0)) as i32 * g;
        let x = snap(x, m.left, m.right - m.left - w);
        let y = snap(y, m.top, m.bottom - m.top - h);
        let flags = SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER;
        unsafe { _ = SetWindowPos(c.window, None, x - shadow, y - shadow, 0, 0, flags) };
    }

    fn up(&mut self, to: isize) {
        let Some(c) = self.card(to) else { return };
        let Some(p) = c.press.take() else { return };
        unsafe { _ = ReleaseCapture() };
        if !p.moving {
            let face = c.face;
            match p.act {
                Some(Act::Remove(i)) => {
                    let Face::Shelf(id) = face else { return };
                    let Some(app) = self.cfg.desk.shelf(id).and_then(|s| s.apps.get(i)).cloned() else { return };
                    self.cfg.desk.toggle_app(id, app);
                    self.save();
                    self.build();
                }
                // While placing, a click opens nothing.
                Some(Act::Launch(_) | Act::OpenBin | Act::EmptyBin | Act::Play(_)) if placing() => {}
                Some(Act::Play(i)) => {
                    if let Some(g) = self.info.games.get(i) {
                        cornisa_shell::games::play(g);
                    }
                }
                Some(Act::Launch(i)) => {
                    let Face::Shelf(id) = face else { return };
                    if let Some(app) = self.cfg.desk.shelf(id).and_then(|s| s.apps.get(i)) {
                        apps::launch(&app.target);
                    }
                }
                Some(Act::Previous) => media::command(Command::Previous),
                Some(Act::Toggle) => media::command(Command::Toggle),
                Some(Act::Next) => media::command(Command::Next),
                Some(Act::TaskManager) => apps::launch("taskmgr.exe"),
                Some(Act::OpenBin) => apps::launch(cornisa_shell::bin::FOLDER),
                Some(Act::EmptyBin) => cornisa_shell::bin::empty(),
                None => {}
            }
            return;
        }
        let mut r = RECT::default();
        unsafe { _ = GetWindowRect(c.window, &mut r) };
        // What lies behind it now.
        c.backdrop();
        let face = c.face;
        if let Some(p) = self.cfg.desk.cards.iter_mut().find(|p| p.card == face) {
            p.at = Some((r.left, r.top));
        }
        self.save();
    }

    /// Saves the settings and tells the bars and the settings window.
    fn save(&mut self) {
        if let Err(e) = self.cfg.save() {
            cornisa_config::note!("cornisa: settings not saved: {e}");
        }
        push(0, Event::Config(self.post.0 as isize, Box::new(self.cfg.clone())));
    }

    /// Shortcuts, programs or games let go on a library: each goes in it, by its file, under its name without the extension.
    fn dropped(&mut self, to: isize, files: Vec<String>) {
        let face = self.card(to).map(|c| c.face);
        if face == Some(Face::Bin) {
            cornisa_shell::bin::recycle(files);
            return;
        }
        let Some(Face::Shelf(id)) = face else { return };
        let Some(shelf) = self.cfg.desk.shelves.iter_mut().find(|s| s.id == id) else { return };
        for f in files {
            let path = std::path::Path::new(&f);
            let name = path.file_stem().map_or(f.clone(), |s| s.to_string_lossy().into_owned());
            let id = f.to_lowercase();
            if !shelf.apps.iter().any(|a| a.id == id) {
                shelf.apps.push(cornisa_config::Pin { id, name, target: f });
            }
        }
        self.save();
        self.build();
    }

    /// Draws what changed, and shows or hides the music with the music.
    pub(super) fn render(&mut self) {
        let info = &self.info;
        for c in &mut self.cards {
            let wanted = c.face != Face::Music || info.media.is_some();
            if !wanted {
                if c.shown {
                    c.shown = false;
                    unsafe { _ = ShowWindow(c.window, SW_HIDE) };
                }
                continue;
            }
            if c.dirty {
                c.draw(info, &self.cfg.desk);
            }
            if !c.shown {
                c.shown = true;
                unsafe { _ = ShowWindow(c.window, SW_SHOWNOACTIVATE) };
            }
        }
    }
}

impl Card {
    fn draw(&mut self, info: &Info, desk: &cornisa_config::Desk) {
        self.dirty = false;
        if let Some(m) = info.media.as_ref().filter(|_| self.face == Face::Music) {
            if self.art.as_ref().is_none_or(|(r, _)| *r != m.art_revision) {
                let b = m.art.as_ref().and_then(|p| self.renderer.bitmap(p).ok());
                self.art = Some((m.art_revision, b));
                let haze = m.art.as_ref().map(|p| haze(p, self.size)).and_then(|p| self.renderer.bitmap(&p).ok());
                self.haze = Some((m.art_revision, haze));
            }
        }
        if self.face == Face::Games {
            self.load_games(&info.games);
        }
        let (w, h) = self.size;
        let shelf = match self.face {
            Face::Shelf(id) => desk.shelf(id),
            _ => None,
        };
        if self.face == Face::Bin {
            self.load_bin_icon(info.bin.is_some_and(|(n, _)| n > 0));
        }
        if let Some(s) = shelf {
            self.load_icons(s);
        }
        let panel = Rect { x: SHADOW, y: SHADOW, w, h };
        let art = self.art.as_ref().and_then(|(_, b)| b.clone());
        let haze = self.haze.as_ref().and_then(|(_, b)| b.clone());
        let (pieces, hits) = build(self.face, panel, info, (art, haze), shelf, &self.icons);
        self.hits = hits;
        if let Err(e) = self.renderer.draw_card(panel, RADIUS, &pieces) {
            cornisa_config::note!("cornisa: a desktop widget was not drawn: {e}");
        }
    }

    /// The pictures of the games shown: Steam's covers, or the others' icons. Kept by the file they come from.
    fn load_games(&mut self, games: &[cornisa_shell::games::Game]) {
        let shown = &games[..games.len().min(GAMES)];
        let key = |g: &cornisa_shell::games::Game| g.cover.as_ref().map(|c| c.to_string_lossy().into_owned()).or(g.icon.clone());
        self.icons.retain(|(k, _)| shown.iter().any(|g| key(g).as_ref() == Some(k)));
        let px = |v: f32| (v * self.scale).round() as u32;
        for g in shown {
            let Some(k) = key(g) else { continue };
            if self.icons.iter().any(|(t, _)| *t == k) {
                continue;
            }
            let picture = match &g.cover {
                Some(c) => cornisa_shell::games::cover(c, px(COVER_W), px(COVER_H)),
                None => cornisa_shell::icons::load(g.icon.as_deref(), None, px(GAME_ICON)),
            };
            let b = picture.and_then(|p| self.renderer.bitmap(&p).ok());
            self.icons.push((k, b));
        }
    }

    /// The bin's own icon, full or empty: taken again when that changes.
    fn load_bin_icon(&mut self, full: bool) {
        let key = if full { "full" } else { "empty" };
        if self.icons.first().is_some_and(|(k, _)| k == key) {
            return;
        }
        let side = (BIN_ICON * self.scale).round() as u32;
        let picture = cornisa_shell::icons::load(Some(cornisa_shell::bin::ITEM), None, side);
        let b = picture.and_then(|p| self.renderer.bitmap(&p).ok());
        self.icons = vec![(key.to_string(), b)];
    }

    /// The icons of the library's apps, kept while they stay in it.
    fn load_icons(&mut self, s: &Shelf) {
        self.icons.retain(|(t, _)| s.apps.iter().any(|a| a.target == *t));
        let side = (ICON * self.scale).round() as u32;
        for app in &s.apps {
            if !self.icons.iter().any(|(t, _)| *t == app.target) {
                let picture = cornisa_shell::icons::load(Some(&app.target), None, side);
                let b = picture.and_then(|p| self.renderer.bitmap(&p).ok());
                self.icons.push((app.target.clone(), b));
            }
        }
    }

    /// The wallpaper behind it, which its glass bends like the bar's.
    fn backdrop(&mut self) {
        let mut r = RECT::default();
        unsafe { _ = GetWindowRect(self.window, &mut r) };
        let screens = monitors::all();
        let screen = screens.iter().find(|m| intersects(&m.rect, &r)).or(screens.first()).map(|m| m.rect);
        // An animated wallpaper is not followed here: the system's blur shows it.
        let strip = screen.filter(|_| !wallpaper::is_animated()).and_then(|s| wallpaper::behind(r, s));
        self.renderer.set_wallpaper(strip.as_ref(), 0, false);
        self.dirty = true;
    }
}

fn put(out: &mut Vec<Piece>, t: String, f: Font, at: Rect, a: f32) {
    out.push(Piece::Text(t, f, at, Ink::White(a)));
}

/// A widget's heading: its symbol and its name in capitals, quiet, at the top left.
fn header(out: &mut Vec<Piece>, glyph: &str, name: &str, x: f32, y: f32, w: f32) {
    out.push(Piece::Text(glyph.into(), Font::Symbol, Rect { x: x - 2.0, y, w: 20.0, h: 20.0 }, Ink::White(0.6)));
    out.push(Piece::Text(name.to_uppercase(), Font::Header, Rect { x: x + 24.0, y, w: w - 24.0, h: 20.0 }, Ink::White(0.6)));
}

fn accent(info: &Info) -> Ink {
    let (r, g, b) = info.accent;
    Ink::Colour(r, g, b)
}

type Icons = [(String, Option<ID2D1Bitmap1>)];

fn build(face: Face, p: Rect, info: &Info, art: (Option<ID2D1Bitmap1>, Option<ID2D1Bitmap1>), shelf: Option<&Shelf>, icons: &Icons) -> (Vec<Piece>, Vec<(Rect, Act)>) {
    let (mut out, mut hits) = (Vec::new(), Vec::new());
    let (x, inner) = (p.x + 20.0, p.w - 40.0);
    let top = p.y + 16.0;
    match face {
        Face::Clock => {
            put(&mut out, info.time.clone(), Font::Clock, Rect { x, y: p.y + 6.0, w: inner, h: 88.0 }, 1.0);
            // A short line in the accent colour between the time and the date.
            out.push(Piece::Fill(Rect { x: x + 3.0, y: p.y + 96.0, w: 24.0, h: 3.0 }, 1.5, accent(info)));
            put(&mut out, info.date.clone(), Font::Title, Rect { x: x + 3.0, y: p.y + 102.0, w: inner, h: 26.0 }, 0.8);
        }
        Face::Weather => match &info.sky {
            Sky::Ready(w) => {
                // As a whole number, -0.4 is 0 and not "-0".
                let deg = |v: f32| format!("{}°", v.round() as i32);
                header(&mut out, "\u{e707}", w.place.as_deref().unwrap_or("Tiempo"), x, top, inner - 70.0);
                put(&mut out, deg(w.now), Font::Large, Rect { x, y: p.y + 38.0, w: inner - 80.0, h: 44.0 }, 1.0);
                let picture = Rect { x: x + inner - 68.0, y: p.y + 30.0, w: 68.0, h: 64.0 };
                out.push(Piece::Text(weather::emoji(w.code, w.day).into(), Font::Emoji, picture, Ink::White(1.0)));
                put(&mut out, weather::describe(w.code).into(), Font::Strong, Rect { x: x + 1.0, y: p.y + 86.0, w: inner, h: 22.0 }, 0.95);
                let range = format!("Máx {}   Mín {}", deg(w.high), deg(w.low));
                put(&mut out, range, Font::Small, Rect { x: x + 1.0, y: p.y + 108.0, w: inner, h: 18.0 }, 0.6);
            }
            sky => {
                header(&mut out, "\u{e707}", "Tiempo", x, top, inner);
                let why = match sky {
                    Sky::NoPlace => "Escribe tu ciudad en Ajustes de Cornisa › Escritorio.".to_string(),
                    Sky::UnknownCity(c) => format!("No encuentro «{c}». Prueba con otro nombre en Ajustes de Cornisa › Escritorio."),
                    _ => "Buscando el tiempo…".to_string(),
                };
                put(&mut out, why, Font::Body, Rect { x, y: p.y + 46.0, w: inner, h: 80.0 }, 0.75);
            }
        },
        Face::Calendar => {
            let m = &info.month;
            let (x, inner) = (p.x + 16.0, p.w - 32.0);
            header(&mut out, "\u{e787}", &m.title, x + 4.0, top, inner);
            let w = inner / 7.0;
            for (i, n) in m.names.iter().enumerate() {
                put(&mut out, n.clone(), Font::Day, Rect { x: x + w * i as f32, y: p.y + 44.0, w, h: 24.0 }, 0.45);
            }
            for i in 0..7 * ROWS {
                let day = m.day(i);
                let at = Rect { x: x + w * (i % 7) as f32, y: p.y + 70.0 + DAY_H * (i / 7) as f32, w, h: DAY_H };
                // Saturdays and Sundays a little quieter.
                let weekend = i % 7 >= 5;
                let a = match (day.inside, weekend) {
                    (false, _) => 0.25,
                    (true, true) => 0.6,
                    (true, false) => 0.95,
                };
                let mut ink = Ink::White(a);
                if day.today {
                    let d = Rect { x: at.x + (w - 30.0) / 2.0, y: at.y + (DAY_H - 30.0) / 2.0, w: 30.0, h: 30.0 };
                    out.push(Piece::Fill(d, 15.0, accent(info)));
                    ink = Ink::White(1.0);
                }
                out.push(Piece::Text(day.number.to_string(), Font::Day, at, ink));
            }
        }
        Face::Meters => {
            header(&mut out, "\u{e7f4}", "Equipo", x, top, inner);
            for (i, (name, v)) in ["Procesador", "Gráfica", "Memoria"].into_iter().zip(info.meters).enumerate() {
                let y = p.y + 42.0 + 32.0 * i as f32;
                out.push(Piece::Text(name.into(), Font::Small, Rect { x, y, w: 120.0, h: 18.0 }, Ink::White(0.75)));
                let figure = v.map_or("—".to_string(), |v| format!("{} %", v.round() as i32));
                out.push(Piece::Text(figure, Font::Figure, Rect { x, y, w: inner, h: 18.0 }, Ink::White(0.95)));
                let track = Rect { x, y: y + 20.0, w: inner, h: 6.0 };
                out.push(Piece::Fill(track, 3.0, Ink::White(0.12)));
                if let Some(v) = v {
                    // The accent colour while there is room, amber when it is busy, red when it is full.
                    let ink = match v {
                        v if v >= 90.0 => Ink::Colour(0.93, 0.33, 0.33),
                        v if v >= 70.0 => Ink::Colour(0.98, 0.72, 0.25),
                        _ => accent(info),
                    };
                    let fill = Rect { w: (track.w * v / 100.0).clamp(6.0, track.w), ..track };
                    out.push(Piece::Fill(fill, 3.0, ink));
                }
            }
            hits.push((p, Act::TaskManager));
        }
        Face::Music => {
            let Some(m) = &info.media else { return (out, hits) };
            let (art, haze) = art;
            // The cover, blurred, under everything, and a shade so the words stay readable.
            if let Some(h) = haze {
                out.push(Piece::Picture(h, p, RADIUS));
                out.push(Piece::Fill(p, RADIUS, Ink::Shade(0.15)));
            }
            let cover = Rect { x: p.x + 16.0, y: p.y + 16.0, w: 84.0, h: 84.0 };
            match art {
                Some(b) => out.push(Piece::Picture(b, cover, 12.0)),
                None => {
                    out.push(Piece::Fill(cover, 12.0, Ink::White(0.1)));
                    out.push(Piece::Text("\u{ec4f}".into(), Font::Symbol, cover, Ink::White(0.6)));
                }
            }
            out.push(Piece::Edge(cover, 12.0, Ink::White(0.14)));
            let x = cover.x + cover.w + 14.0;
            let w = p.x + p.w - 16.0 - x;
            let from = if m.source.to_lowercase().contains("spotify") { "Spotify" } else { "Sonando" };
            out.push(Piece::Text(from.to_uppercase(), Font::Header, Rect { x, y: p.y + 14.0, w, h: 18.0 }, Ink::White(0.6)));
            out.push(Piece::Text(m.title.clone(), Font::Strong, Rect { x, y: p.y + 32.0, w, h: 22.0 }, Ink::White(1.0)));
            out.push(Piece::Text(m.artist.clone(), Font::Small, Rect { x, y: p.y + 53.0, w, h: 18.0 }, Ink::White(0.7)));
            let play = if m.playing { "\u{e769}" } else { "\u{e768}" };
            let buttons = [(Act::Previous, "\u{e892}", m.can_previous), (Act::Toggle, play, true), (Act::Next, "\u{e893}", m.can_next)];
            for (i, (act, glyph, can)) in buttons.into_iter().enumerate() {
                let r = Rect { x: x - 6.0 + 42.0 * i as f32, y: p.y + 70.0, w: 34.0, h: 34.0 };
                if act == Act::Toggle {
                    out.push(Piece::Fill(r, 17.0, accent(info)));
                }
                out.push(Piece::Text(glyph.into(), Font::Symbol, r, Ink::White(if can { 0.95 } else { 0.3 })));
                if can {
                    hits.push((r, act));
                }
            }
            // How far the song is, under it all.
            if !m.length.is_zero() {
                let (left, width) = (p.x + 16.0, p.w - 32.0);
                let done = (m.position().as_secs_f32() / m.length.as_secs_f32()).clamp(0.0, 1.0);
                let times = Rect { x: left, y: p.y + 106.0, w: width, h: 16.0 };
                out.push(Piece::Text(clock(m.position()), Font::Small, times, Ink::White(0.6)));
                out.push(Piece::Text(clock(m.length), Font::Figure, times, Ink::White(0.6)));
                let track = Rect { x: left, y: p.y + 124.0, w: width, h: 4.0 };
                out.push(Piece::Fill(track, 2.0, Ink::White(0.18)));
                out.push(Piece::Fill(Rect { w: (track.w * done).max(4.0), ..track }, 2.0, accent(info)));
            }
        }
        Face::Games => {
            header(&mut out, "\u{e7fc}", "Juegos", x, top, inner);
            if info.games.is_empty() {
                let none = "No encuentro juegos de Steam, Epic Games ni Riot en este PC.";
                put(&mut out, none.into(), Font::Body, Rect { x, y: p.y + 46.0, w: inner, h: 60.0 }, 0.65);
            }
            let gap = (inner - COVER_W * 3.0) / 2.0;
            for (i, g) in info.games.iter().take(GAMES).enumerate() {
                let at = Rect {
                    x: x + (COVER_W + gap) * (i % 3) as f32,
                    y: p.y + 46.0 + (COVER_H + 12.0) * (i / 3) as f32,
                    w: COVER_W,
                    h: COVER_H,
                };
                let key = g.cover.as_ref().map(|c| c.to_string_lossy().into_owned()).or(g.icon.clone());
                let picture = icons.iter().find(|(k, _)| Some(k) == key.as_ref()).and_then(|(_, b)| b.clone());
                match (picture, &g.cover) {
                    // Steam's covers carry the game's name.
                    (Some(b), Some(_)) => out.push(Piece::Picture(b, at, 12.0)),
                    (picture, _) => {
                        out.push(Piece::Fill(at, 12.0, Ink::White(0.08)));
                        let icon = Rect { x: at.x + (at.w - GAME_ICON) / 2.0, y: at.y + 22.0, w: GAME_ICON, h: GAME_ICON };
                        match picture {
                            Some(b) => out.push(Piece::Icon(b, icon)),
                            None => out.push(Piece::Text("\u{e7fc}".into(), Font::Symbol, icon, Ink::White(0.7))),
                        }
                        let name = Rect { x: at.x + 4.0, y: at.y + 74.0, w: at.w - 8.0, h: 18.0 };
                        out.push(Piece::Text(g.name.clone(), Font::Caption, name, Ink::White(0.9)));
                        let from = match g.launcher {
                            cornisa_shell::games::Launcher::Steam => "Steam",
                            cornisa_shell::games::Launcher::Epic => "Epic Games",
                            cornisa_shell::games::Launcher::Riot => "Riot",
                        };
                        out.push(Piece::Text(from.into(), Font::Caption, Rect { y: name.y + 16.0, ..name }, Ink::White(0.5)));
                    }
                }
                out.push(Piece::Edge(at, 12.0, Ink::White(0.12)));
                hits.push((at, Act::Play(i)));
            }
        }
        Face::Bin => {
            header(&mut out, "\u{e74d}", "Papelera", x, top, inner);
            let at = Rect { x, y: p.y + 50.0, w: BIN_ICON, h: BIN_ICON };
            match icons.first().and_then(|(_, b)| b.clone()) {
                Some(b) => out.push(Piece::Icon(b, at)),
                None => out.push(Piece::Text("\u{e74d}".into(), Font::Symbol, at, Ink::White(0.9))),
            }
            let tx = at.x + BIN_ICON + 14.0;
            let (count, size) = match info.bin {
                None => ("—".to_string(), String::new()),
                Some((0, _)) => ("Vacía".to_string(), String::new()),
                Some((1, b)) => ("1 elemento".to_string(), cornisa_shell::bin::size_text(b)),
                Some((n, b)) => (format!("{n} elementos"), cornisa_shell::bin::size_text(b)),
            };
            let full = info.bin.is_some_and(|(n, _)| n > 0);
            let words_y = if full { p.y + 56.0 } else { p.y + 67.0 };
            out.push(Piece::Text(count, Font::Strong, Rect { x: tx, y: words_y, w: 110.0, h: 22.0 }, Ink::White(0.95)));
            if full {
                out.push(Piece::Text(size, Font::Small, Rect { x: tx, y: words_y + 22.0, w: 110.0, h: 18.0 }, Ink::White(0.6)));
                // Found before the whole card, which opens it.
                let empty = Rect { x: x + inner - 84.0, y: p.y + 61.0, w: 84.0, h: 34.0 };
                out.push(Piece::Fill(empty, 17.0, Ink::White(0.12)));
                out.push(Piece::Edge(empty, 17.0, Ink::White(0.16)));
                out.push(Piece::Text("Vaciar".into(), Font::Day, empty, Ink::White(0.95)));
                hits.push((empty, Act::EmptyBin));
            }
            hits.push((p, Act::OpenBin));
        }
        Face::Shelf(_) => {
            let Some(s) = shelf else { return (out, hits) };
            header(&mut out, "\u{e8f1}", &s.name, x, top, inner);
            if s.apps.is_empty() {
                let how = format!("Suelta aquí accesos directos, o en el menú Inicio: clic derecho › Añadir a «{}».", s.name);
                put(&mut out, how, Font::Body, Rect { x, y: p.y + 46.0, w: inner, h: APP_H }, 0.65);
            }
            // The first icon starts under the heading's symbol and the last ends at the same margin on the right.
            let stride = (inner - ICON) / (ACROSS - 1) as f32;
            for (i, app) in s.apps.iter().enumerate() {
                let at = Rect { x: x + stride * (i % ACROSS) as f32, y: p.y + 48.0 + APP_H * (i / ACROSS) as f32, w: ICON, h: ICON };
                // Centred under its icon.
                let cell = Rect { x: at.x + (ICON - stride) / 2.0, y: at.y - 6.0, w: stride, h: APP_H };
                match icons.iter().find(|(t, _)| *t == app.target).and_then(|(_, b)| b.clone()) {
                    Some(b) => out.push(Piece::Icon(b, at)),
                    None => {
                        out.push(Piece::Fill(at, 10.0, Ink::White(0.12)));
                        out.push(Piece::Text("\u{ecaa}".into(), Font::Symbol, at, Ink::White(0.7)));
                    }
                }
                let name = Rect { x: cell.x + 2.0, y: at.y + ICON + 6.0, w: stride - 4.0, h: 20.0 };
                out.push(Piece::Text(app.name.clone(), Font::Caption, name, Ink::White(0.85)));
                // While the widgets are being placed, a cross on each app takes it out; it is found before the app.
                if placing() {
                    let cross = Rect { x: at.x + ICON - 12.0, y: at.y - 8.0, w: 20.0, h: 20.0 };
                    out.push(Piece::Fill(cross, 10.0, Ink::Red));
                    out.push(Piece::Text("\u{e711}".into(), Font::Glyph, cross, Ink::White(1.0)));
                    hits.push((cross.inset(-4.0), Act::Remove(i)));
                }
                hits.push((cell, Act::Launch(i)));
            }
        }
    }
    (out, hits)
}

/// 1:05, or 1:02:05 for the long ones.
fn clock(d: std::time::Duration) -> String {
    let s = d.as_secs();
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

/// The cover spread over the whole widget and blurred, a little darker: the background of the music, as Spotify does.
fn haze(cover: &cornisa_shell::Pixels, (w, h): (f32, f32)) -> cornisa_shell::Pixels {
    // Small, since it is blurred anyway; the picture is stretched when drawn.
    const SIDE: usize = 48;
    let (cw, ch) = (cover.width as usize, cover.height as usize);
    let (ow, oh) = (SIDE, ((SIDE as f32 * h / w).round() as usize).max(1));
    // The middle band of the cover, with the widget's shape.
    let band = (ch as f32 * (w / h).recip() * (cw as f32 / ch as f32)).min(ch as f32);
    let top = (ch as f32 - band) / 2.0;
    let mut px = vec![[0f32; 4]; ow * oh];
    for (i, p) in px.iter_mut().enumerate() {
        let (x, y) = (i % ow, i / ow);
        let sx = ((x as f32 + 0.5) / ow as f32 * cw as f32) as usize;
        let sy = (top + (y as f32 + 0.5) / oh as f32 * band) as usize;
        let at = (sy.min(ch - 1) * cw + sx.min(cw - 1)) * 4;
        for c in 0..4 {
            p[c] = cover.data[at + c] as f32;
        }
    }
    // A few box blurs make a soft one.
    for _ in 0..3 {
        for vertical in [false, true] {
            let before = px.clone();
            for (i, p) in px.iter_mut().enumerate() {
                let (x, y) = (i % ow, i / ow);
                let mut sum = [0f32; 4];
                let mut n = 0.0;
                for d in -4i32..=4 {
                    let (nx, ny) = if vertical { (x as i32, y as i32 + d) } else { (x as i32 + d, y as i32) };
                    if nx < 0 || ny < 0 || nx >= ow as i32 || ny >= oh as i32 {
                        continue;
                    }
                    let q = before[ny as usize * ow + nx as usize];
                    for c in 0..4 {
                        sum[c] += q[c];
                    }
                    n += 1.0;
                }
                *p = sum.map(|v| v / n);
            }
        }
    }
    // Three quarters opaque, so the glass still shows through.
    let data = px.iter().flat_map(|p| [p[0] * 0.52, p[1] * 0.52, p[2] * 0.52, p[3] * 0.75].map(|v| v as u8)).collect();
    cornisa_shell::Pixels { width: ow as u32, height: oh as u32, data }
}
