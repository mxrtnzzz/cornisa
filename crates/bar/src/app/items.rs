//! Launching, clicking and dragging the bar's apps.

use super::*;

impl App {
    pub(super) fn launch(&mut self, i: usize) {
        if let Some(t) = &self.items[i].app.target {
            apps::launch(t);
            // A small hop tells that the click was understood while the program loads.
            self.items[i].scale.value = 0.8;
            self.dirty = true;
        }
    }

    /// Win and a digit, as Windows does: open the application, bring its window or minimize it; with
    /// several windows, go through them in turn. `new` (with Shift) always opens another one.
    pub(super) fn number(&mut self, place: usize, new: bool) {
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

    pub(super) fn click_item(&mut self, i: usize) {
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

    pub(super) fn click_popup(&mut self, hit: Hit) {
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

    pub(super) fn stop_timer(&self, id: usize) {
        unsafe { _ = KillTimer(Some(self.hwnd), id) };
    }

    /// Give the pointer a moment to cross the gap between the bar and the panel.
    pub(super) fn leave_popup(&mut self) {
        if self.popup_open() && !self.stays_open() && !self.leaving {
            self.leaving = true;
            unsafe { SetTimer(Some(self.hwnd), TIMER_AWAY, 250, None) };
        }
    }

    pub(super) fn stay_in_popup(&mut self) {
        self.leaving = false;
        self.stop_timer(TIMER_AWAY);
    }

    /// The pointer moved: light up what is under it and decide whether a preview should come or go.
    pub(super) fn point_at(&mut self, x: f32, y: f32) {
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
    pub(super) fn reveal_soon(&mut self) -> bool {
        let away = self.shown.target == 0.0;
        // Wait a moment: the pointer may just be passing by the edge.
        if away && !self.reveal_pending {
            self.reveal_pending = true;
            unsafe { SetTimer(Some(self.hwnd), TIMER_REVEAL, 120, None) };
        }
        away
    }

    /// Something is carried over the bar. Resting on an icon brings its window forward, to drop it there.
    pub(super) fn carry(&mut self, x: f32, y: f32) {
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
    pub(super) fn carried_to(&mut self) -> bool {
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
    pub(super) fn drag_to(&mut self, x: f32, y: f32) -> bool {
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

    pub(super) fn end_drag(&mut self) -> bool {
        let moved = self.drag.take().is_some_and(|d| d.moving);
        if moved {
            self.layout();
            self.update_targets();
            self.save_config();
        }
        moved
    }

    pub(super) fn update_targets(&mut self) {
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

}
