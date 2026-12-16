//! Turns each event into a change of the bar.

use super::*;

impl App {
    pub(super) fn handle(&mut self, e: Event) {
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
            Event::Weather | Event::Dropped(_) => {}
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

