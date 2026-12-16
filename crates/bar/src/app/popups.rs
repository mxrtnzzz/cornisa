//! Popups, panels, menus and their actions.

use super::*;

impl App {
    pub(super) fn popup_open(&self) -> bool {
        self.popup.as_ref().is_some_and(|p| !p.closing())
    }

    /// A panel opened by a click, which stays until dismissed.
    pub(super) fn stays_open(&self) -> bool {
        self.popup.as_ref().is_some_and(|p| p.stays() && !p.closing())
    }

    pub(super) fn show_popup(&mut self, owner: String, body: Body, centre: f32) {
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

    pub(super) fn close_popup(&mut self) {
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

    pub(super) fn cards(&self, item: &Item) -> Body {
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

    pub(super) fn centre_of(&self, i: usize) -> f32 {
        self.bar_x.target + self.items[i].x.target + CELL / 2.0
    }

    /// What shows when the pointer rests on something.
    pub(super) fn hint(&mut self, s: Spot) {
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
    pub(super) fn beside(&self, s: Option<Sys>) -> Place {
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
    pub(super) fn chord(&mut self, c: Chord) {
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

    pub(super) fn sys_centre(&self, s: Sys) -> f32 {
        // Where it will be once the bar has settled.
        let r = self.sys_rect(s);
        let end = self.bar_x.target + self.bar_w.target - (self.bar_x.value + self.bar_w.value);
        r.x + r.w / 2.0 + end
    }

    /// Open the panel of a button, or close it when it is the one showing.
    pub(super) fn click_sys(&mut self, s: Sys) {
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

    pub(super) fn quick_body(&self) -> Body {
        let devices = self.audio.as_ref().map(|a| a.outputs()).unwrap_or_default();
        Body::Quick(Quick { page: self.page, battery: self.battery, net: self.net.clone(), sound: self.level, light: self.bright, devices })
    }

    pub(super) fn tray_body(&mut self) -> Body {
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
    pub(super) fn turn_page(&mut self, page: Page) {
        self.page = page;
        net::watch(page.switch());
        self.refresh_panel(Sys::Net.owner());
    }

    /// The panel closes, or shows something else.
    pub(super) fn leave_list(&mut self) {
        if self.page != Page::Main {
            self.page = Page::Main;
            net::watch(None);
        }
    }

    pub(super) fn read_battery(&mut self) {
        let now = battery::state();
        if now != self.battery {
            self.battery = now;
            self.layout();
            self.refresh_panel(Sys::Battery.owner());
            self.dirty = true;
        }
    }

    /// Replace the contents of an open panel after the system changed under it.
    pub(super) fn refresh_panel(&mut self, owner: &str) {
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

    pub(super) fn set_light(&mut self, v: f32) {
        if self.bright != Some(v) {
            self.bright = Some(v);
            brightness::set((v * 100.0) as u8);
            self.refresh_panel(Sys::Net.owner());
        }
    }

    pub(super) fn set_volume(&mut self, level: f32) {
        if let Some(a) = &self.audio {
            a.set_level(level);
        }
        self.read_volume();
    }

    /// The slider of the open panel moved.
    pub(super) fn slide_to(&mut self, which: Hit, v: f32) {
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

    pub(super) fn read_volume(&mut self) {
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
    pub(super) fn wheel(&mut self, notches: f32, x: f32, y: f32) {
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
    pub(super) fn turn_mixer(&self, notches: f32) -> Option<(f32, bool)> {
        let (_, sound) = self.mixer.as_ref()?;
        let sound = sound.as_ref()?;
        let (v, muted) = sound.level();
        // Coming back from silence starts at the bottom, not at the old level.
        sound.set_level(turned(if muted { 0.0 } else { v }, notches));
        Some(sound.level())
    }

    pub(super) fn show_volume(&mut self, owner: String, body: Body, centre: f32) {
        self.show_popup(owner, body, centre);
        self.quiet = true;
        unsafe { SetTimer(Some(self.hwnd), TIMER_VOLUME, 1400, None) };
    }

    pub(super) fn click_tray(&mut self, key: u64, right: bool) {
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

    pub(super) fn preview(&mut self, i: usize) {
        let body = self.cards(&self.items[i]);
        self.show_popup(self.items[i].app.id.clone(), body, self.centre_of(i));
    }

    /// Windows opened, closed or renamed while their previews are showing.
    pub(super) fn refresh_popup(&mut self) {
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

    pub(super) fn open_menu(&mut self, item: Option<usize>, x: f32) {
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
    pub(super) fn jump_of(&mut self, i: usize) -> jump::List {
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
    pub(super) fn jump_rows(&mut self, mut l: jump::List) -> Vec<Row> {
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
    pub(super) fn show_panel(&mut self, owner: String, body: Body, centre: f32) {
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
    pub(super) fn dismiss_menu(&mut self) {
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

    pub(super) fn run_action(&mut self, action: Action) {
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

}

pub(super) const TOOLS_OWNER: &str = "#tools";

/// Name, what it does, and whether a line goes above it.
pub(super) type Tool = (&'static str, fn(), bool);

/// The menu of Win+X.
pub(super) const TOOLS: [Tool; 9] = [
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

pub(super) fn tools_menu() -> Body {
    let mut rows: Vec<Row> =
        TOOLS.iter().enumerate().map(|(i, (t, _, line))| Row { divided: *line, ..Row::new(*t, Action::Tool(i)) }).collect();
    rows.push(Row::new("Apagar o cerrar…", Action::PowerMenu));
    Body::Menu(rows)
}

pub(super) fn power_menu() -> Body {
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
pub(super) fn turned(v: f32, notches: f32) -> f32 {
    ((v + notches * NOTCH) * 100.0).round() / 100.0
}

/// On its own thread, so the bar keeps working while the message is open.
pub(super) fn warn_shortcut_taken() {
    std::thread::spawn(|| unsafe {
        let text = w!("Otro programa usa Ctrl + Alt + Mayús + R, el atajo que recupera la barra de Windows. \
Por seguridad, Cornisa no la ocultará mientras ese atajo no esté libre.");
        MessageBoxW(None, text, w!("Cornisa"), MB_OK | MB_ICONINFORMATION);
    });
}

