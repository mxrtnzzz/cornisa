//! Cornisa's Start menu and search. Its window exists only while it is open, so it costs no memory
//! the rest of the time; the list of applications and their icons are kept to open it at once.

use crate::app::{outside, push, Event};
use crate::motion::Spring;
use crate::render::{CellLook, Rect, Renderer, StartCell, StartScene, SHADOW};
use cornisa_config::{Config, Pin};
use cornisa_shell::start::{self, Entry, Kind, Power};
use cornisa_shell::windows_list::{hwnd, take_front};
use cornisa_shell::{apps, icons, monitors, Pixels};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use windows::core::Result;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::UI::Composition::Compositor;

// Logical pixels.
const W: f32 = 660.0;
const MAX_H: f32 = 720.0;
const HEADER: f32 = 76.0;
const FOOTER: f32 = 62.0;
const PAD: f32 = 28.0;
const TILE_H: f32 = 92.0;
const COLUMNS: usize = 6;
const ROW_H: f32 = 52.0;
const TITLE_H: f32 = 42.0;
const MENU_W: f32 = 250.0;
const MENU_ROW: f32 = 36.0;
/// Icons are kept at the size of the tiles; lists show them smaller.
pub const ICON: f32 = 36.0;

const APPS: &str = "shell:AppsFolder\\";

/// Read once and refreshed on every opening.
static KNOWN: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
static PICTURES: Mutex<Option<HashMap<String, Option<Pixels>>>> = Mutex::new(None);
static REPLIES: Mutex<Vec<Reply>> = Mutex::new(Vec::new());

enum Reply {
    Apps,
    Recent(Vec<(Entry, String)>),
    /// The icon of this one is ready, or is no longer the one it had.
    Icon(String),
    /// Files found, for the search with this number.
    Files(u64, Vec<Entry>),
}

enum Ask {
    Lists,
    Icons(Vec<String>),
    Files(u64, String),
}

fn worker(window: isize, icon_px: u32) -> Sender<Ask> {
    let (send, receive) = channel::<Ask>();
    std::thread::spawn(move || {
        unsafe { _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let reply = |r: Reply| {
            REPLIES.lock().unwrap().push(r);
            push_from_thread(window);
        };
        let mut waiting: Vec<String> = Vec::new();
        loop {
            // Icons wait while there is something quicker to answer.
            let ask = if waiting.is_empty() { receive.recv().ok() } else { receive.try_recv().ok() };
            match ask {
                Some(Ask::Lists) => {
                    let all = start::all_apps();
                    if !all.is_empty() {
                        *KNOWN.lock().unwrap() = all.clone();
                    }
                    reply(Reply::Apps);
                    let mut recent: Vec<_> =
                        start::recent_apps(&all, 3).into_iter().map(|e| (e, "Añadida hace poco".to_owned())).collect();
                    let files = start::recent_files(8 - recent.len().min(8));
                    recent.extend(files.into_iter().map(|e| {
                        let folder = std::path::Path::new(&e.target).parent().and_then(|p| p.file_name());
                        let folder = folder.map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                        (e, folder)
                    }));
                    reply(Reply::Recent(recent));
                }
                Some(Ask::Files(number, query)) => reply(Reply::Files(number, start::search_files(&query, 6))),
                // The newest requests are what is on screen now.
                Some(Ask::Icons(list)) => waiting.extend(list.into_iter().rev()),
                None => match waiting.pop() {
                    Some(target) => {
                        let picture = icons::load(Some(&target), None, icon_px);
                        let mut all = PICTURES.lock().unwrap();
                        let all = all.get_or_insert_with(HashMap::new);
                        // Without one now (an update is replacing it), the one it had will do.
                        let same = all.get(&target).is_some_and(|old| *old == picture || (old.is_some() && picture.is_none()));
                        if !same {
                            all.insert(target.clone(), picture);
                            reply(Reply::Icon(target));
                        }
                    }
                    // The menu is gone.
                    None => return,
                },
            }
        }
    });
    send
}

fn push_from_thread(window: isize) {
    unsafe { _ = PostMessageW(Some(hwnd(window)), crate::app::WM_START_DATA, WPARAM(0), LPARAM(0)) };
}

struct Cell {
    /// In the scrolled contents.
    at: Rect,
    look: CellLook,
    title: String,
    sub: String,
    entry: Option<Entry>,
    /// Instead of an icon.
    glyph: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Cell(usize),
    User,
    Power,
    Menu(usize),
}

#[derive(Clone)]
enum Command {
    Open(Entry),
    Admin(Entry),
    PinStart(Entry),
    PinBar(Entry),
    /// Into or out of a library of the desktop.
    Shelf(u32, Entry),
    Folder(Entry),
    Power(Power),
    Web(String),
}

struct Menu {
    at: Rect,
    rows: Vec<(String, Command)>,
}

pub struct StartMenu {
    pub window: HWND,
    renderer: Renderer,
    scale: f32,
    panel: Rect,
    cfg: Config,
    /// Opened from the search button: without the long list.
    pub searching: bool,
    query: String,
    /// The whole text is selected: typing replaces it.
    selected_all: bool,
    files: Vec<Entry>,
    search_number: u64,
    recent: Vec<(Entry, String)>,
    cells: Vec<Cell>,
    contents_h: f32,
    scroll: Spring,
    open: Spring,
    hot: Option<Hit>,
    /// What Enter opens.
    chosen: Option<usize>,
    menu: Option<Menu>,
    bitmaps: HashMap<String, Option<ID2D1Bitmap1>>,
    asked: Vec<String>,
    ask: Sender<Ask>,
    user: String,
    /// Window in front before opening.
    before: isize,
    /// The screen it was made for.
    pub screen: RECT,
    from_top: bool,
    pub dirty: bool,
    pub moving: bool,
}

/// Where to open: the screen, the middle of the bar and the edge of the bar the menu comes out of.
pub struct Place {
    pub monitor: RECT,
    pub centre: i32,
    pub edge: i32,
    pub top: bool,
    pub scale: f32,
}

impl StartMenu {
    pub fn new(window: HWND, compositor: &Compositor, cfg: Config, p: Place, searching: bool) -> Result<Self> {
        let px = |v: f32| (v * p.scale).round() as i32;
        let room = if p.top { p.monitor.bottom - p.edge } else { p.edge - p.monitor.top } as f32 / p.scale;
        let h = (room - 24.0).min(if searching { 560.0 } else { MAX_H }).max(300.0);
        let (ww, wh) = (px(W + 2.0 * SHADOW), px(h + 2.0 * SHADOW));
        let x = (p.centre - ww / 2).clamp(p.monitor.left, (p.monitor.right - ww).max(p.monitor.left));
        let gap = px(10.0 - SHADOW);
        let y = if p.top { p.edge + gap } else { p.edge - gap - wh };
        let before = outside();
        unsafe { SetWindowPos(window, Some(HWND_TOPMOST), x, y, ww, wh, SWP_NOACTIVATE)? };
        let renderer = Renderer::new(window, compositor, (ww as u32, wh as u32), p.scale, &cfg)?;
        let ask = worker(window.0 as isize, (ICON * p.scale).round() as u32);
        let _ = ask.send(Ask::Lists);
        let mut open = Spring::new(0.0, 460.0, 0.08);
        open.target = 1.0;
        let mut m = Self {
            window,
            renderer,
            scale: p.scale,
            panel: Rect { x: SHADOW, y: SHADOW, w: W, h },
            cfg,
            searching,
            query: String::new(),
            selected_all: false,
            files: Vec::new(),
            search_number: 0,
            recent: Vec::new(),
            cells: Vec::new(),
            contents_h: 0.0,
            scroll: Spring::new(0.0, 380.0, 0.0),
            open,
            hot: None,
            chosen: None,
            menu: None,
            bitmaps: HashMap::new(),
            asked: Vec::new(),
            ask,
            user: start::user_name(),
            before,
            screen: monitors::under(window),
            from_top: p.top,
            dirty: true,
            moving: false,
        };
        m.arrange();
        m.render();
        unsafe {
            let _ = ShowWindow(window, SW_SHOW);
            take_front(window);
            let _ = SetFocus(Some(window));
        }
        Ok(m)
    }

    pub fn close(&mut self, give_focus_back: bool) {
        if self.closing() {
            return;
        }
        self.open.target = 0.0;
        self.menu = None;
        self.dirty = true;
        if give_focus_back {
            unsafe {
                if GetForegroundWindow() == self.window {
                    let _ = SetForegroundWindow(hwnd(self.before));
                }
            }
        }
    }

    pub fn closing(&self) -> bool {
        self.open.target == 0.0
    }

    pub fn gone(&self) -> bool {
        self.closing() && self.open.value <= 0.02
    }

    /// What the user pinned here, or a sensible start: the bar's and Windows' basics.
    fn pinned(&self) -> Vec<Entry> {
        let known = KNOWN.lock().unwrap();
        let find = |target: &str| known.iter().find(|e| e.target.eq_ignore_ascii_case(target)).cloned();
        if let Some(pins) = &self.cfg.start_pinned {
            return pins.iter().filter_map(|p| find(&p.target)).collect();
        }
        let basics = [
            "MSEdge",
            "Microsoft.Windows.Explorer",
            "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
            "Microsoft.WindowsStore_8wekyb3d8bbwe!App",
        ];
        let mut out: Vec<Entry> = self.cfg.pinned.iter().filter_map(|p| find(&p.target)).collect();
        for e in basics.iter().filter_map(|b| find(&format!("{APPS}{b}"))) {
            if !out.contains(&e) {
                out.push(e);
            }
        }
        out
    }

    /// Decide what shows and where.
    fn arrange(&mut self) {
        let mut cells: Vec<Cell> = Vec::new();
        let mut y = 4.0;
        let inner = W - PAD * 2.0;
        let title = |cells: &mut Vec<Cell>, y: &mut f32, t: &str| {
            let at = Rect { x: PAD + 4.0, y: *y, w: inner, h: TITLE_H };
            cells.push(Cell { at, look: CellLook::Title, title: t.into(), sub: String::new(), entry: None, glyph: None });
            *y += TITLE_H;
        };
        // Rows in `columns`, from left to right.
        let rows = |cells: &mut Vec<Cell>, y: &mut f32, columns: usize, list: Vec<(Entry, String)>| {
            let w = inner / columns as f32;
            let n = list.len();
            for (i, (e, sub)) in list.into_iter().enumerate() {
                let at = Rect { x: PAD + w * (i % columns) as f32, y: *y + ROW_H * (i / columns) as f32, w, h: ROW_H };
                let glyph = (e.kind == Kind::Setting).then_some("\u{e713}");
                cells.push(Cell { at, look: CellLook::Row, title: e.name.clone(), sub, entry: Some(e), glyph });
            }
            *y += ROW_H * n.div_ceil(columns) as f32 + 6.0;
        };
        let query = self.query.trim().to_owned();
        if query.is_empty() {
            if !self.searching {
                let pinned = self.pinned();
                title(&mut cells, &mut y, "Fijadas");
                let w = inner / COLUMNS as f32;
                let n = pinned.len();
                for (i, e) in pinned.into_iter().enumerate() {
                    let at = Rect {
                        x: PAD + w * (i % COLUMNS) as f32,
                        y: y + TILE_H * (i / COLUMNS) as f32,
                        w,
                        h: TILE_H,
                    };
                    let (title, sub) = (e.name.clone(), String::new());
                    cells.push(Cell { at, look: CellLook::Tile, title, sub, entry: Some(e), glyph: None });
                }
                y += TILE_H * n.div_ceil(COLUMNS) as f32 + 8.0;
            }
            if !self.recent.is_empty() {
                title(&mut cells, &mut y, "Recientes");
                let n = if self.searching { 8 } else { 6 };
                rows(&mut cells, &mut y, 2, self.recent.iter().take(n).cloned().collect());
            }
            if !self.searching {
                let all = KNOWN.lock().unwrap().clone();
                title(&mut cells, &mut y, "Todas");
                rows(&mut cells, &mut y, 2, all.into_iter().map(|e| (e, String::new())).collect());
            }
            self.chosen = None;
        } else {
            let known = KNOWN.lock().unwrap().clone();
            let pages = start::settings();
            let recent: Vec<Entry> = self.recent.iter().map(|(e, _)| e.clone()).filter(|e| e.kind == Kind::File).collect();
            let found = start::search(&query, known.iter().chain(&pages).chain(&recent), 7);
            let files: Vec<Entry> = self.files.iter().filter(|f| !found.contains(f)).cloned().collect();
            let name = |e: &Entry| match e.kind {
                Kind::App => "Aplicación".to_owned(),
                Kind::Setting => "Ajustes de Windows".to_owned(),
                Kind::File => std::path::Path::new(&e.target).parent().unwrap_or(std::path::Path::new("")).display().to_string(),
            };
            let label = |l: Vec<Entry>| l.into_iter().map(|e| (e.clone(), name(&e))).collect::<Vec<_>>();
            if !found.is_empty() {
                title(&mut cells, &mut y, "Mejores resultados");
                rows(&mut cells, &mut y, 1, label(found));
            }
            if !files.is_empty() {
                title(&mut cells, &mut y, "Archivos");
                rows(&mut cells, &mut y, 1, label(files));
            }
            title(&mut cells, &mut y, "Internet");
            let at = Rect { x: PAD, y, w: inner, h: ROW_H };
            let (text, sub) = (format!("Buscar «{query}»"), "En tu navegador".to_owned());
            cells.push(Cell { at, look: CellLook::Row, title: text, sub, entry: None, glyph: Some("\u{e774}") });
            y += ROW_H + 6.0;
            self.chosen = cells.iter().position(|c| c.look != CellLook::Title);
        }
        self.cells = cells;
        self.contents_h = y + 8.0;
        self.scroll.target = self.scroll.target.min(self.max_scroll());
        self.hot = None;
        self.dirty = true;
    }

    fn view(&self) -> Rect {
        Rect { x: self.panel.x, y: self.panel.y + HEADER, w: W, h: self.panel.h - HEADER - FOOTER }
    }

    fn max_scroll(&self) -> f32 {
        (self.contents_h - self.view().h).max(0.0)
    }

    /// A cell where it is now on the window.
    fn place(&self, at: Rect) -> Rect {
        let v = self.view();
        Rect { x: v.x + at.x, y: v.y + at.y - self.scroll.value, ..at }
    }

    fn power_at(&self) -> Rect {
        let p = self.panel;
        Rect { x: p.x + p.w - PAD - 40.0, y: p.y + p.h - FOOTER + 11.0, w: 40.0, h: 40.0 }
    }

    fn user_at(&self) -> Rect {
        let p = self.panel;
        Rect { x: p.x + PAD - 8.0, y: p.y + p.h - FOOTER + 9.0, w: 260.0, h: 44.0 }
    }

    fn menu_rows(m: &Menu) -> Vec<Rect> {
        (0..m.rows.len())
            .map(|i| Rect { x: m.at.x + 6.0, y: m.at.y + 6.0 + MENU_ROW * i as f32, w: m.at.w - 12.0, h: MENU_ROW })
            .collect()
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some(m) = &self.menu {
            return Self::menu_rows(m).iter().position(|r| r.contains(x, y)).map(Hit::Menu);
        }
        if self.power_at().contains(x, y) {
            return Some(Hit::Power);
        }
        if self.user_at().contains(x, y) {
            return Some(Hit::User);
        }
        if !self.view().contains(x, y) {
            return None;
        }
        let i = self.cells.iter().position(|c| c.look != CellLook::Title && self.place(c.at).contains(x, y))?;
        Some(Hit::Cell(i))
    }

    fn show_menu(&mut self, x: f32, y: f32, rows: Vec<(&str, Command)>) {
        let rows: Vec<(String, Command)> = rows.into_iter().map(|(t, c)| (t.to_string(), c)).collect();
        let h = MENU_ROW * rows.len() as f32 + 12.0;
        let p = self.panel;
        let at = Rect {
            x: x.clamp(p.x + 8.0, p.x + p.w - MENU_W - 8.0),
            y: y.clamp(p.y + 8.0, p.y + p.h - h - 8.0),
            w: MENU_W,
            h,
        };
        (self.menu, self.hot) = (Some(Menu { at, rows }), None);
        self.dirty = true;
    }

    fn cell_menu(&mut self, i: usize, x: f32, y: f32) {
        let Some(e) = self.cells[i].entry.clone() else { return };
        // Each library: put the app in it or take it out.
        let shelves: Vec<(String, Command)> = match e.kind {
            Kind::App => self
                .cfg
                .desk
                .shelves
                .iter()
                .map(|s| {
                    let inside = s.apps.iter().any(|a| a.target.eq_ignore_ascii_case(&e.target));
                    let label = if inside { format!("Quitar de «{}»", s.name) } else { format!("Añadir a «{}»", s.name) };
                    (label, Command::Shelf(s.id, e.clone()))
                })
                .collect(),
            _ => Vec::new(),
        };
        let mut rows = vec![("Abrir", Command::Open(e.clone()))];
        rows.extend(shelves.iter().map(|(t, c)| (t.as_str(), c.clone())));
        match e.kind {
            Kind::App => {
                let here = self.pinned().contains(&e);
                let pin = bar_pin(&e);
                let there = self.cfg.pinned.iter().any(|p| p.id == pin.id);
                rows.push((if here { "Quitar de Fijadas" } else { "Fijar en este menú" }, Command::PinStart(e.clone())));
                rows.push((if there { "Desfijar de la barra" } else { "Fijar en la barra" }, Command::PinBar(e.clone())));
                rows.push(("Ejecutar como administrador", Command::Admin(e)));
            }
            Kind::File => rows.push(("Abrir su carpeta", Command::Folder(e))),
            Kind::Setting => {}
        }
        self.show_menu(x, y, rows);
    }

    fn run(&mut self, c: Command) {
        self.menu = None;
        self.dirty = true;
        match c {
            Command::PinStart(e) => {
                let mut pins = self.pinned();
                if pins.contains(&e) {
                    pins.retain(|p| *p != e);
                } else {
                    pins.push(e);
                }
                let pin = |e: Entry| Pin { id: e.target.to_lowercase(), name: e.name, target: e.target };
                let pins: Vec<Pin> = pins.into_iter().map(pin).collect();
                self.change(|cfg| cfg.start_pinned = Some(pins));
                self.arrange();
                return;
            }
            Command::Shelf(id, e) => {
                let app = Pin { id: e.target.to_lowercase(), name: e.name, target: e.target };
                self.change(|cfg| cfg.desk.toggle_app(id, app));
                return;
            }
            Command::PinBar(e) => {
                let pin = bar_pin(&e);
                self.change(|cfg| {
                    if cfg.pinned.iter().any(|p| p.id == pin.id) {
                        cfg.pinned.retain(|p| p.id != pin.id);
                    } else {
                        cfg.pinned.push(pin);
                    }
                });
                return;
            }
            Command::Open(e) => apps::launch(&e.target),
            Command::Admin(e) => start::run_as_admin(&e.target),
            Command::Folder(e) => {
                if let Some(d) = std::path::Path::new(&e.target).parent() {
                    apps::launch(&d.display().to_string());
                }
            }
            Command::Power(p) => start::power(p),
            Command::Web(q) => {
                let code: String = q
                    .bytes()
                    .map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") })
                    .collect();
                apps::launch(&format!("https://www.google.com/search?q={code}"));
            }
        }
        // The new window takes the focus by itself.
        self.close(false);
    }

    /// Change the settings here, on disk and on the bars.
    fn change(&mut self, f: impl FnOnce(&mut Config)) {
        f(&mut self.cfg);
        if let Err(e) = self.cfg.save() {
            cornisa_config::note!("cornisa: settings not saved: {e}");
        }
        push(0, Event::Config(0, Box::new(self.cfg.clone())));
    }

    fn open_cell(&mut self, i: usize) {
        match self.cells[i].entry.clone() {
            Some(e) => self.run(Command::Open(e)),
            None => self.run(Command::Web(self.query.trim().to_owned())),
        }
    }

    fn set_query(&mut self, q: String) {
        self.selected_all = false;
        if q == self.query {
            self.dirty = true;
            return;
        }
        self.query = q;
        self.files.clear();
        self.search_number += 1;
        self.scroll.snap(0.0);
        if !self.query.trim().is_empty() {
            let _ = self.ask.send(Ask::Files(self.search_number, self.query.clone()));
        }
        self.arrange();
    }

    /// The nearest cell in a direction.
    fn step_choice(&mut self, dx: f32, dy: f32) {
        let can = |c: &Cell| c.look != CellLook::Title;
        let Some(now) = self.chosen else {
            self.chosen = self.cells.iter().position(can);
            return self.show_choice();
        };
        let mid = |r: Rect| (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let (x, y) = mid(self.cells[now].at);
        let next = self
            .cells
            .iter()
            .enumerate()
            .filter(|(_, c)| can(c))
            .filter_map(|(i, c)| {
                let (cx, cy) = mid(c.at);
                let (along, across) = if dx != 0.0 { ((cx - x) * dx, (cy - y).abs()) } else { ((cy - y) * dy, (cx - x).abs()) };
                // Sideways stays on its row.
                (along > 1.0 && (dy != 0.0 || across < 1.0)).then_some((along + across * 0.4, i))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, i)) = next {
            self.chosen = Some(i);
            self.show_choice();
        }
    }

    fn show_choice(&mut self) {
        if let Some(c) = self.chosen.map(|i| self.cells[i].at) {
            let h = self.view().h;
            let t = self.scroll.target.clamp(c.y + c.h + 10.0 - h, (c.y - TITLE_H).max(0.0));
            self.scroll.target = t.clamp(0.0, self.max_scroll());
        }
        self.dirty = true;
    }

    pub fn handle(&mut self, e: Event) {
        if self.closing() {
            return;
        }
        let k = self.scale;
        match e {
            Event::Move(x, y) => {
                let hot = self.hit(x / k, y / k);
                if hot != self.hot {
                    self.hot = hot;
                    self.dirty = true;
                }
            }
            Event::Up(x, y) => match self.hit(x / k, y / k) {
                Some(Hit::Cell(i)) => self.open_cell(i),
                Some(Hit::Menu(i)) => {
                    let c = self.menu.as_ref().map(|m| m.rows[i].1.clone());
                    if let Some(c) = c {
                        self.run(c);
                    }
                }
                Some(Hit::User) => {
                    apps::launch("ms-settings:yourinfo");
                    self.close(false);
                }
                Some(Hit::Power) => {
                    let p = self.power_at();
                    let rows = vec![
                        ("Bloquear", Command::Power(Power::Lock)),
                        ("Suspender", Command::Power(Power::Sleep)),
                        ("Cerrar sesión", Command::Power(Power::SignOut)),
                        ("Reiniciar", Command::Power(Power::Restart)),
                        ("Apagar", Command::Power(Power::Shutdown)),
                    ];
                    self.show_menu(p.x + p.w - MENU_W, p.y - MENU_ROW * rows.len() as f32 - 18.0, rows);
                }
                None => {
                    self.menu = None;
                    self.dirty = true;
                }
            },
            Event::Context(x, y) => {
                self.menu = None;
                if let Some(Hit::Cell(i)) = self.hit(x / k, y / k) {
                    self.cell_menu(i, x / k, y / k);
                }
                self.dirty = true;
            }
            Event::Wheel(n, ..) if self.menu.is_none() => {
                self.scroll.target = (self.scroll.target - n * 110.0).clamp(0.0, self.max_scroll());
                self.hot = None;
                self.dirty = true;
            }
            Event::Char(c) => {
                if let Some(c) = char::from_u32(c as u32).filter(|c| !c.is_control()) {
                    self.menu = None;
                    let mut q = if self.selected_all { String::new() } else { self.query.clone() };
                    if q.chars().count() < 80 {
                        q.push(c);
                    }
                    self.set_query(q);
                }
            }
            Event::Key(key) => self.key(VIRTUAL_KEY(key)),
            Event::Deactivated => self.close(false),
            Event::Display => self.close(true),
            Event::StartData => self.take_replies(),
            Event::Config(_, cfg) => self.cfg = *cfg,
            _ => {}
        }
    }

    fn key(&mut self, key: VIRTUAL_KEY) {
        let control = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        match key {
            VK_ESCAPE if self.menu.is_some() => (self.menu, self.dirty) = (None, true),
            VK_ESCAPE if !self.query.is_empty() => self.set_query(String::new()),
            VK_ESCAPE => self.close(true),
            VK_DOWN => self.step_choice(0.0, 1.0),
            VK_UP => self.step_choice(0.0, -1.0),
            // With text, these would be for moving inside it.
            VK_RIGHT if self.query.is_empty() => self.step_choice(1.0, 0.0),
            VK_LEFT if self.query.is_empty() => self.step_choice(-1.0, 0.0),
            VK_RETURN => {
                if let Some(i) = self.chosen {
                    self.open_cell(i);
                }
            }
            VK_BACK => {
                let mut q = self.query.clone();
                if self.selected_all {
                    q.clear();
                } else if control {
                    q.truncate(q.trim_end().rfind(' ').map_or(0, |i| i + 1));
                } else {
                    q.pop();
                }
                self.set_query(q);
            }
            VK_A if control => (self.selected_all, self.dirty) = (!self.query.is_empty(), true),
            VK_V if control => {
                let text = clipboard_text(self.window).unwrap_or_default();
                let line: String = text.lines().next().unwrap_or("").chars().take(80).collect();
                let q = if self.selected_all { line } else { format!("{}{line}", self.query) };
                self.set_query(q);
            }
            _ => {}
        }
    }

    fn take_replies(&mut self) {
        let replies = std::mem::take(&mut *REPLIES.lock().unwrap());
        for r in replies {
            match r {
                Reply::Apps => self.arrange(),
                Reply::Recent(list) => {
                    self.recent = list;
                    self.arrange();
                }
                Reply::Files(n, list) if n == self.search_number => {
                    self.files = list;
                    let chosen = self.chosen;
                    self.arrange();
                    // More results below must not move the choice.
                    self.chosen = chosen.filter(|i| *i < self.cells.len()).or(self.chosen);
                }
                Reply::Files(..) => {}
                Reply::Icon(target) => {
                    self.bitmaps.remove(&target);
                    self.dirty = true;
                }
            }
        }
    }

    pub fn step(&mut self, dt: f32) {
        self.moving = self.open.step(dt, 0.004) | self.scroll.step(dt, 0.1);
    }

    /// Upload the icons that arrived and ask for those coming into view.
    fn prepare_icons(&mut self) {
        let v = self.view();
        let mut missing = Vec::new();
        for i in 0..self.cells.len() {
            let at = self.place(self.cells[i].at);
            let Some(e) = self.cells[i].entry.as_ref().filter(|_| at.y < v.y + v.h + 200.0 && at.y + at.h > v.y) else {
                continue;
            };
            if self.cells[i].glyph.is_some() {
                continue;
            }
            // The one from last time shows at once, and is looked at again once each time the menu
            // opens: programs are installed and updated meanwhile.
            if !self.asked.contains(&e.target) {
                self.asked.push(e.target.clone());
                missing.push(e.target.clone());
            }
            if self.bitmaps.contains_key(&e.target) {
                continue;
            }
            let picture = PICTURES.lock().unwrap().as_ref().and_then(|p| p.get(&e.target).cloned());
            if let Some(p) = picture {
                let b = p.and_then(|p| self.renderer.bitmap(&p).ok());
                self.bitmaps.insert(e.target.clone(), b);
            }
        }
        if !missing.is_empty() {
            let _ = self.ask.send(Ask::Icons(missing));
        }
    }

    pub fn render(&mut self) {
        self.dirty = false;
        self.prepare_icons();
        let v = self.view();
        let cells = self.cells.iter().enumerate().filter_map(|(i, c)| {
            let at = self.place(c.at);
            (at.y < v.y + v.h && at.y + at.h > v.y).then(|| StartCell {
                at,
                look: c.look,
                title: &c.title,
                sub: &c.sub,
                icon: c.entry.as_ref().and_then(|e| self.bitmaps.get(&e.target)).and_then(|b| b.as_ref()),
                glyph: c.glyph,
                lit: self.hot == Some(Hit::Cell(i)),
                chosen: self.chosen == Some(i),
            })
        });
        let max = self.max_scroll();
        let bar = (max > 0.0).then(|| {
            let h = (v.h * v.h / self.contents_h).max(40.0);
            Rect { x: v.x + v.w - 10.0, y: v.y + (v.h - h) * (self.scroll.value / max).clamp(0.0, 1.0), w: 4.0, h }
        });
        let menu = self.menu.as_ref().map(|m| {
            let rows = Self::menu_rows(m).into_iter().zip(&m.rows).enumerate();
            (m.at, rows.map(|(i, (r, (t, _)))| (r, t.as_str(), self.hot == Some(Hit::Menu(i)))).collect())
        });
        let scene = StartScene {
            panel: self.panel,
            field: Rect { x: self.panel.x + 20.0, y: self.panel.y + 18.0, w: W - 40.0, h: 44.0 },
            query: &self.query,
            selected: self.selected_all,
            cells: cells.collect(),
            view: v,
            bar,
            user: &self.user,
            user_at: self.user_at(),
            user_lit: self.hot == Some(Hit::User),
            power_at: self.power_at(),
            power_lit: self.hot == Some(Hit::Power),
            menu,
        };
        let open = self.open.value;
        let slide = (1.0 - open) * if self.from_top { -16.0 } else { 16.0 };
        let drawn = self.renderer.set_slide(slide, open.clamp(0.0, 1.0)).and_then(|_| self.renderer.draw_start(&scene));
        if let Err(e) = drawn {
            // The graphics device was lost: opening it again gets a new one.
            cornisa_config::note!("cornisa: Start menu closed: {e}");
            self.open.snap(0.0);
        }
    }
}

impl Drop for StartMenu {
    fn drop(&mut self) {
        unsafe { _ = DestroyWindow(self.window) };
    }
}

/// How the bar knows an application: by its AppUserModelID or, for the many without one, its exe.
fn bar_pin(e: &Entry) -> Pin {
    let id = e.target.strip_prefix(APPS).unwrap_or(&e.target);
    match apps::known_folder_path(id) {
        Some(path) => Pin { id: path.to_lowercase(), name: e.name.clone(), target: path },
        None => Pin { id: id.to_lowercase(), name: e.name.clone(), target: e.target.clone() },
    }
}

fn clipboard_text(window: HWND) -> Option<String> {
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        OpenClipboard(Some(window)).ok()?;
        let text = GetClipboardData(CF_UNICODETEXT).ok().and_then(|h| {
            let memory = HGLOBAL(h.0);
            let p = GlobalLock(memory) as *const u16;
            if p.is_null() {
                return None;
            }
            let text = windows::core::PCWSTR(p).to_string().ok();
            let _ = GlobalUnlock(memory);
            text
        });
        let _ = CloseClipboard();
        text
    }
}
