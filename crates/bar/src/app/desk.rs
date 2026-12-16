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
/// The song is sought in so many steps along its bar.
const SLICES: u8 = 60;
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
        Face::Music => (W, units(2)),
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
    /// Goes to this slice of the song, of `SLICES`.
    Seek(u8),
    Shuffle,
    Repeat,
    /// Brings the player forward.
    Player,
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
    /// The cover blurred, for the Liquid Glass of the music's buttons.
    blur: Option<ID2D1Bitmap1>,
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
    games: Vec<cornisa_shell::games::Game>,
    /// The player's own volume and whether it is silenced; `None` while it plays nothing Windows can see.
    volume: Option<(f32, bool)>,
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
    /// For the player's own volume; made with the first music widget.
    audio: Option<cornisa_shell::audio::Audio>,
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
        let info = Info { time: String::new(), date: String::new(), month: Month::current(), media: None, meters: [None; 3], sky: Sky::Waiting, bin: None, games: Vec::new(), volume: None };
        let mut d = Self { grids: Vec::new(), compositor, cfg: cfg.clone(), post, cards: Vec::new(), info, meters: Meters::default(), beats: 0, music: false, audio: None, sky: false };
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
        let mut card = Card { face, window, renderer, scale, shown: false, dirty: true, hits: Vec::new(), press: None, art: None, blur: None, size: (w, h), icons: Vec::new() };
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
                self.read_volume();
                SetCoalescableTimer(Some(self.post), TIMER_STATS, 2000, None, 200);
            } else {
                let _ = KillTimer(Some(self.post), TIMER_STATS);
            }
        }
        if has(Face::Music) && !self.music {
            self.music = true;
            media::listen(self.post, WM_MEDIA);
            self.audio = cornisa_shell::audio::Audio::new(self.post, WM_AUDIO).inspect_err(|e| cornisa_config::note!("cornisa: the music widget has no volume: {e}")).ok();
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

    /// The player's own sound, as the volume mixer of Windows sees it.
    fn player_sound(&self) -> Option<cornisa_shell::audio::AppVolume> {
        let m = self.info.media.as_ref()?;
        self.audio.as_ref()?.player(&m.source)
    }

    fn read_volume(&mut self) {
        if !self.cards.iter().any(|c| c.face == Face::Music) {
            return;
        }
        let now = self.player_sound().map(|v| v.level());
        if now != self.info.volume {
            self.info.volume = now;
            self.touch(&[Face::Music]);
        }
    }

    fn music_act(&mut self, act: Act) {
        let Some(m) = self.info.media.as_mut() else { return };
        match act {
            Act::Seek(i) => {
                let to = m.length.mul_f32(i as f32 / SLICES as f32);
                m.jump(to);
                media::command(Command::Seek(to));
            }
            Act::Shuffle => {
                if let Some(on) = m.shuffle {
                    m.shuffle = Some(!on);
                    media::command(Command::Shuffle(!on));
                }
            }
            Act::Repeat => {
                if let Some(r) = m.repeat {
                    m.repeat = Some(r.next());
                    media::command(Command::Repeat(r.next()));
                }
            }
            Act::Player => {
                // Spotify answers its own address by coming forward; the others are opened by their name in Windows.
                let to = if m.source.to_lowercase().contains("spotify") { "spotify:".to_string() } else { format!("shell:AppsFolder\\{}", m.source) };
                apps::launch(&to);
            }
            _ => {}
        }
        self.read_volume();
        self.touch(&[Face::Music]);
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
                self.read_volume();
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
            // The wheel over the music changes the player's own volume, a twentieth a notch.
            Event::Wheel(notches, ..) if self.card(to).is_some_and(|c| c.face == Face::Music) => {
                if let Some(v) = self.player_sound() {
                    let (level, _) = v.level();
                    v.set_level((level + notches * 0.05).clamp(0.0, 1.0));
                }
                self.read_volume();
            }
            Event::Audio(what) => {
                if what == DEVICES_CHANGED {
                    if let Some(a) = &mut self.audio {
                        a.reconnect();
                    }
                }
                self.read_volume();
            }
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
        // A slider follows the pointer along it, wherever it goes up or down.
        if let Some(held @ Act::Seek(_)) = p.act.filter(|_| !placing()) {
            let mut r = RECT::default();
            unsafe { _ = GetWindowRect(c.window, &mut r) };
            let x = (now.x - r.left) as f32 / c.scale;
            let same = |a: &Act| matches!((a, held), (Act::Seek(_), Act::Seek(_)));
            let nearest = c
                .hits
                .iter()
                .filter(|(_, a)| same(a))
                .min_by(|(a, _), (b, _)| (a.x + a.w / 2.0 - x).abs().total_cmp(&(b.x + b.w / 2.0 - x).abs()))
                .map(|(_, a)| *a);
            let Some(now) = nearest.filter(|n| *n != held) else { return };
            p.act = Some(now);
            match now {
                // The song is shown there at once and asked for when the button is let go.
                Act::Seek(i) => {
                    if let Some(m) = self.info.media.as_mut() {
                        m.jump(m.length.mul_f32(i as f32 / SLICES as f32));
                    }
                    self.touch(&[Face::Music]);
                }
                _ => self.music_act(now),
            }
            return;
        }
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
                Some(act @ (Act::Seek(_) | Act::Shuffle | Act::Repeat | Act::Player)) => self.music_act(act),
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
                self.blur = m.art.as_ref().map(blurred).and_then(|p| self.renderer.bitmap(&p).ok());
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
        let (pieces, hits) = build(self.face, panel, info, (art, self.blur.clone()), shelf, &self.icons);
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

/// A widget's heading, as Apple's: its name in ordinary letters, semibold and plain white, at the top left. The symbol
/// goes small and quiet after it, where there is one to say something (the place of the weather).
fn header(out: &mut Vec<Piece>, glyph: &str, name: &str, x: f32, y: f32, w: f32) {
    out.push(Piece::Text(name.into(), Font::Header, Rect { x, y, w, h: 20.0 }, Ink::White(1.0)));
    if !glyph.is_empty() {
        // After the name: about 7.5 px a letter at this size is close enough for a symbol that follows it.
        let after = x + (name.chars().count() as f32 * 7.6).min(w - 16.0) + 4.0;
        out.push(Piece::Text(glyph.into(), Font::Glyph, Rect { x: after, y: y + 1.0, w: 16.0, h: 18.0 }, Ink::White(0.9)));
    }
}

/// What must be seen first. Apple's widgets on the desktop of a Mac have no colour of their own ("vibrant"): the most
/// prominent content is the strongest ink, the rest is greyer. Colour is left to the pictures, such as album art.
fn accent(_: &Info) -> Ink {
    Ink::White(1.0)
}

/// Headings over a figure, such as the day over the time: quieter than it.
fn accent_text(_: &Info) -> Ink {
    Ink::White(0.55)
}

type Icons = [(String, Option<ID2D1Bitmap1>)];

fn build(face: Face, p: Rect, info: &Info, art: (Option<ID2D1Bitmap1>, Option<ID2D1Bitmap1>), shelf: Option<&Shelf>, icons: &Icons) -> (Vec<Piece>, Vec<(Rect, Act)>) {
    let (mut out, mut hits) = (Vec::new(), Vec::new());
    // Apple's standard margin for widgets: 16 points all round.
    let (x, inner) = (p.x + 16.0, p.w - 32.0);
    let top = p.y + 14.0;
    match face {
        Face::Clock => {
            // The day in the accent colour over the time, and the date under it, as Apple's calendar and clock do.
            let (day, date) = info.date.split_once(", ").unwrap_or((info.date.as_str(), ""));
            let mut day = day.to_string();
            if let Some(first) = day.get(..1) {
                day = first.to_uppercase() + &day[1..];
            }
            out.push(Piece::Text(day, Font::Header, Rect { x, y: top, w: inner, h: 20.0 }, accent_text(info)));
            put(&mut out, info.time.clone(), Font::Clock, Rect { x: x - 3.0, y: p.y + 28.0, w: inner, h: 76.0 }, 1.0);
            put(&mut out, date.to_string(), Font::Title, Rect { x, y: p.y + 106.0, w: inner, h: 20.0 }, 0.6);
        }
        Face::Weather => match &info.sky {
            Sky::Ready(w) => {
                // As a whole number, -0.4 is 0 and not "-0".
                let deg = |v: f32| format!("{}°", v.round() as i32);
                // As Apple's: the place with its arrow, the temperature large, and at the bottom the sky and the day's range.
                header(&mut out, "\u{e707}", w.place.as_deref().unwrap_or("Tiempo"), x, top, inner - 64.0);
                put(&mut out, deg(w.now), Font::Large, Rect { x: x - 2.0, y: p.y + 34.0, w: inner - 70.0, h: 56.0 }, 1.0);
                // A plain symbol of the sky, small and in the ink of the text, at the top right as on Apple's.
                let picture = Rect { x: x + inner - 34.0, y: top - 6.0, w: 36.0, h: 34.0 };
                out.push(Piece::Text(weather::symbol(w.code, w.day).into(), Font::Sky, picture, Ink::White(1.0)));
                put(&mut out, weather::describe(w.code).into(), Font::Header, Rect { x, y: p.y + 90.0, w: inner, h: 18.0 }, 1.0);
                let range = format!("Máx.: {}  Mín.: {}", deg(w.high), deg(w.low));
                put(&mut out, range, Font::Title, Rect { x, y: p.y + 108.0, w: inner, h: 18.0 }, 0.6);
            }
            sky => {
                header(&mut out, "", "Tiempo", x, top, inner);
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
            // As Apple's month: its name in the accent colour, the letters of the days quiet, today in a filled circle.
            let month = m.title.split_whitespace().next().unwrap_or(&m.title).to_uppercase();
            out.push(Piece::Text(month, Font::Header, Rect { x: x + 4.0, y: top, w: inner, h: 20.0 }, accent_text(info)));
            let w = inner / 7.0;
            for (i, n) in m.names.iter().enumerate() {
                put(&mut out, n.clone(), Font::Day, Rect { x: x + w * i as f32, y: p.y + 42.0, w, h: 24.0 }, 0.5);
            }
            for i in 0..7 * ROWS {
                let day = m.day(i);
                let at = Rect { x: x + w * (i % 7) as f32, y: p.y + 70.0 + DAY_H * (i / 7) as f32, w, h: DAY_H };
                let a = if day.inside { 1.0 } else { 0.3 };
                let mut ink = Ink::White(a);
                if day.today {
                    let d = Rect { x: at.x + (w - 30.0) / 2.0, y: at.y + (DAY_H - 30.0) / 2.0, w: 30.0, h: 30.0 };
                    out.push(Piece::Fill(d, 15.0, accent(info)));
                    ink = Ink::Dark;
                }
                out.push(Piece::Text(day.number.to_string(), Font::Day, at, ink));
            }
        }
        Face::Meters => {
            // Three rings, as Apple's batteries widget: how full each is, its figure inside and its name under it.
            let ring = 62.0;
            let gap = (inner - ring * 3.0) / 2.0;
            for (i, (name, v)) in ["CPU", "GPU", "RAM"].into_iter().zip(info.meters).enumerate() {
                let at = Rect { x: x + (ring + gap) * i as f32, y: p.y + 22.0, w: ring, h: ring };
                out.push(Piece::Ring(at, 1.0, 6.0, Ink::White(0.14)));
                if let Some(v) = v {
                    // The strongest ink while there is room; red, with its figure, only when it is full.
                    let ink = match v {
                        v if v >= 90.0 => Ink::Colour(1.0, 0.27, 0.23),
                        _ => accent(info),
                    };
                    out.push(Piece::Ring(at, (v / 100.0).clamp(0.02, 1.0), 6.0, ink));
                }
                let figure = v.map_or("—".to_string(), |v| format!("{}", v.round() as i32));
                out.push(Piece::Text(figure, Font::Gauge, Rect { x: at.x, y: at.y + ring / 2.0 - 13.0, w: ring, h: 26.0 }, Ink::White(1.0)));
                out.push(Piece::Text(name.into(), Font::Caption, Rect { x: at.x - 10.0, y: at.y + ring + 8.0, w: ring + 20.0, h: 18.0 }, Ink::White(0.6)));
            }
            hits.push((p, Act::TaskManager));
        }
        Face::Music => {
            let Some(m) = &info.media else {
                header(&mut out, "", "Música", x, top, inner);
                let none = "No suena nada. Pon algo en Spotify o en otro reproductor y aparecerá aquí.";
                put(&mut out, none.into(), Font::Body, Rect { x, y: p.y + 46.0, w: inner, h: 80.0 }, 0.65);
                return (out, hits);
            };
            let (art, blur) = art;
            // The cover over the whole widget, as on the lock screen of an iPhone, darker towards the bottom where the
            // words and the buttons go. A click on it brings the player forward.
            match &art {
                Some(b) => out.push(Piece::Picture(b.clone(), p, RADIUS)),
                None => {
                    out.push(Piece::Fill(p, RADIUS, Ink::Shade(0.55)));
                    let note = Rect { x: p.x, y: p.y + 30.0, w: p.w, h: 110.0 };
                    out.push(Piece::Text("\u{ec4f}".into(), Font::Symbol, note, Ink::Bright(0.5)));
                }
            }
            out.push(Piece::Fade(Rect { y: p.y + p.h * 0.3, h: p.h * 0.7, ..p }, RADIUS, 0.0, 0.72));
            hits.push((Rect { h: 150.0, ..p }, Act::Player));

            // What it is, in the middle.
            let line = |y: f32, h: f32| Rect { x: p.x + 16.0, y, w: p.w - 32.0, h };
            out.push(Piece::Text(m.title.clone(), Font::Headline, line(p.y + 160.0, 24.0), Ink::Bright(1.0)));
            out.push(Piece::Text(m.artist.clone(), Font::Day, line(p.y + 184.0, 20.0), Ink::Bright(0.7)));

            // How far the song is, and how much is left; dragged or clicked to go elsewhere in it.
            let (left, width) = (p.x + 20.0, p.w - 40.0);
            let track = Rect { x: left, y: p.y + 214.0, w: width, h: 4.0 };
            out.push(Piece::Fill(track, 2.0, Ink::Bright(0.28)));
            if !m.length.is_zero() {
                let done = (m.position().as_secs_f32() / m.length.as_secs_f32()).clamp(0.0, 1.0);
                out.push(Piece::Fill(Rect { w: (track.w * done).max(4.0), ..track }, 2.0, Ink::Bright(0.9)));
                let times = Rect { x: left, y: p.y + 220.0, w: width, h: 16.0 };
                out.push(Piece::Text(clock(m.position()), Font::Small, times, Ink::Bright(0.6)));
                let left_over = format!("-{}", clock(m.length.saturating_sub(m.position())));
                out.push(Piece::Text(left_over, Font::Figure, times, Ink::Bright(0.6)));
                if m.can_seek {
                    let step = width / SLICES as f32;
                    for i in 0..SLICES {
                        let r = Rect { x: left + step * i as f32, y: track.y - 10.0, w: step, h: 24.0 };
                        hits.push((r, Act::Seek(i)));
                    }
                }
            }

            // The buttons, on a bar of Liquid Glass.
            let bar = Rect { x: p.x + 14.0, y: p.y + p.h - 58.0, w: p.w - 28.0, h: 44.0 };
            match &blur {
                Some(b) => out.push(Piece::Lens(b.clone(), p, bar, 22.0)),
                None => out.push(Piece::Fill(bar, 22.0, Ink::Bright(0.16))),
            }
            let mid = bar.x + bar.w / 2.0;
            let (repeat_glyph, repeat_on) = match m.repeat {
                Some(media::Repeat::Track) => ("\u{e8ed}", true),
                Some(media::Repeat::List) => ("\u{e8ee}", true),
                _ => ("\u{e8ee}", false),
            };
            // Solid symbols, as Apple's: ⏪ ▶ ⏸ ⏩.
            let play = if m.playing { "\u{23f8}" } else { "\u{25b6}" };
            let buttons = [
                (Act::Shuffle, "\u{e8b1}", Font::Symbol, -104.0, m.shuffle.is_some(), m.shuffle == Some(true)),
                (Act::Previous, "\u{23ea}", Font::Control, -52.0, m.can_previous, false),
                (Act::Toggle, play, Font::BigControl, 0.0, true, false),
                (Act::Next, "\u{23e9}", Font::Control, 52.0, m.can_next, false),
                (Act::Repeat, repeat_glyph, Font::Symbol, 104.0, m.repeat.is_some(), repeat_on),
            ];
            for (act, glyph, font, dx, can, on) in buttons {
                let r = Rect { x: mid + dx - 22.0, y: bar.y, w: 44.0, h: bar.h };
                let a = match (can, matches!(act, Act::Shuffle | Act::Repeat)) {
                    (false, _) => 0.3,
                    (true, true) if !on => 0.55,
                    _ => 1.0,
                };
                out.push(Piece::Text(glyph.into(), font, r, Ink::Bright(a)));
                // On: a dot under it.
                if on {
                    let d = Rect { x: r.x + 20.0, y: r.y + bar.h - 8.0, w: 4.0, h: 4.0 };
                    out.push(Piece::Fill(d, 2.0, Ink::Bright(1.0)));
                }
                if can {
                    hits.push((r, act));
                }
            }
        }
        Face::Games => {
            header(&mut out, "", "Juegos", x, top, inner);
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
            header(&mut out, "", "Papelera", x, top, inner);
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
            header(&mut out, "", &s.name, x, top, inner);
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
                    out.push(Piece::Text("\u{e711}".into(), Font::Glyph, cross, Ink::Colour(1.0, 1.0, 1.0)));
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

/// The cover small and blurred, for the Liquid Glass of the music's buttons: what that glass shows of what is behind it.
fn blurred(cover: &cornisa_shell::Pixels) -> cornisa_shell::Pixels {
    const SIDE: usize = 40;
    let (cw, ch) = (cover.width as usize, cover.height as usize);
    let mut px: Vec<[f32; 4]> = (0..SIDE * SIDE)
        .map(|i| {
            let (sx, sy) = ((i % SIDE) * cw / SIDE, (i / SIDE) * ch / SIDE);
            let at = (sy.min(ch - 1) * cw + sx.min(cw - 1)) * 4;
            [0, 1, 2, 3].map(|c| cover.data[at + c] as f32)
        })
        .collect();
    // Three box blurs each way make a soft one.
    for _ in 0..3 {
        for vertical in [false, true] {
            let before = px.clone();
            for (i, p) in px.iter_mut().enumerate() {
                let (x, y) = ((i % SIDE) as i32, (i / SIDE) as i32);
                let (mut sum, mut n) = ([0f32; 4], 0.0);
                for d in -3i32..=3 {
                    let (nx, ny) = if vertical { (x, y + d) } else { (x + d, y) };
                    if (0..SIDE as i32).contains(&nx) && (0..SIDE as i32).contains(&ny) {
                        let q = before[ny as usize * SIDE + nx as usize];
                        (0..4).for_each(|c| sum[c] += q[c]);
                        n += 1.0;
                    }
                }
                *p = sum.map(|v| v / n);
            }
        }
    }
    let data = px.iter().flat_map(|p| p.map(|v| v as u8)).collect();
    cornisa_shell::Pixels { width: SIDE as u32, height: SIDE as u32, data }
}
