//! One thread owns every bar; this routes messages to the right one.

use super::*;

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
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(desk::proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: desk::CLASS,
            ..Default::default()
        });
        SHELL_MESSAGE.set(RegisterWindowMessageW(w!("SHELLHOOK")));
        TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        RELOAD.set(RegisterWindowMessageW(guard::RELOAD));

        let mut hub = Hub { compositor: Compositor::new()?, bars: Vec::new(), start: None, panes: Vec::new(), desk: None, wall: cornisa_shell::wallpaper::fingerprint() };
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
        match Desk::new(hub.compositor.clone(), &hub.bars[0].cfg) {
            Ok(d) => hub.desk = Some(d),
            Err(e) => cornisa_config::note!("cornisa: no desktop widgets: {e}"),
        }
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

pub(super) fn create_start_window(title: PCWSTR) -> Result<HWND> {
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

pub(super) fn create_window() -> Result<HWND> {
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
pub(super) struct Hub {
    compositor: Compositor,
    /// The first one is always the primary screen's.
    bars: Vec<App>,
    start: Option<StartMenu>,
    /// The other menus of ours that are open or fading out.
    panes: Vec<Box<dyn Pane>>,
    /// The widgets on the desktop.
    desk: Option<Desk>,
    /// The wallpaper as last seen, to notice a change that Windows did not announce.
    wall: u64,
}

impl Hub {
    /// `screen`: `None` for the bar that follows the primary screen.
    pub(super) fn add(&mut self, screen: Option<String>, cfg: Config) -> Result<()> {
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
    pub(super) fn toggle_start(&mut self, to: isize, search: bool) {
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
    pub(super) fn bar_for(&self, to: isize) -> usize {
        let mut p = POINT::default();
        unsafe { _ = GetCursorPos(&mut p) };
        let under = |b: &App| p.x >= b.monitor.left && p.x < b.monitor.right && p.y >= b.monitor.top && p.y < b.monitor.bottom;
        let clicked = self.bars.iter().position(|b| b.hwnd.0 as isize == to);
        clicked.or_else(|| self.bars.iter().position(under)).unwrap_or(0)
    }

    /// The shortcuts to take from Windows now. Over a game in full screen the volume stays Windows':
    /// showing the bar for it would take the screen from the game.
    pub(super) fn shortcuts(&self) -> u32 {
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

    pub(super) fn chord(&mut self, to: isize, c: Chord) {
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
    pub(super) fn switch(&mut self, at: usize, c: Chord) {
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
    pub(super) fn prefs(&mut self, to: isize) {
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
    pub(super) fn moved(&mut self, to: isize) -> bool {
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

    pub(super) fn opened(&mut self, made: Result<Box<dyn Pane>>) {
        match made {
            Ok(p) => self.panes.push(p),
            Err(e) => cornisa_config::note!("cornisa: menu not opened: {e}"),
        }
        for b in &mut self.bars {
            b.close_popup();
        }
    }

    /// Have a bar on each screen that should have one, and no others.
    pub(super) fn match_screens(&mut self) {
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

    pub(super) fn main_loop(&mut self) {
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
                // Not every program that changes the wallpaper says so: the clock and the meters look too.
                if matches!(e, Event::Clock | Event::Stats) {
                    let now = cornisa_shell::wallpaper::fingerprint();
                    if now != self.wall {
                        self.wall = now;
                        push(0, Event::WallpaperSoon);
                    }
                }
                // A new wallpaper is for everyone: the bars and the widgets alike.
                if matches!(e, Event::WallpaperSoon) {
                    if let Some(d) = self.desk.as_mut().filter(|d| !d.owns(to)) {
                        d.handle(to, Event::WallpaperSoon);
                    }
                    if to != 0 {
                        self.wall = cornisa_shell::wallpaper::fingerprint();
                    }
                }
                if let Some(d) = &mut self.desk {
                    match &e {
                        Event::Config(_, c) => d.configure(c),
                        Event::Monitors => d.handle(to, Event::Monitors),
                        _ => {}
                    }
                    if d.owns(to) {
                        d.handle(to, e);
                        continue;
                    }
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
            if let Some(d) = &mut self.desk {
                d.render();
            }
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

pub(super) unsafe extern "system" fn on_event(_: HWINEVENTHOOK, event: u32, h: HWND, object: i32, child: i32, _: u32, _: u32) {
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

pub(super) unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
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

