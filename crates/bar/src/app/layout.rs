//! Reading windows, laying out the bar, hits and drawing.

use super::*;

impl App {
    /// Re-read the open windows.
    pub(super) fn refresh(&mut self) {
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
    pub(super) fn follow_foreground(&mut self, fg: HWND) {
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

    pub(super) fn sys_rect(&self, s: Sys) -> Rect {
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
    pub(super) fn system_w(&self) -> f32 {
        (3 + self.battery.is_some() as u32) as f32 * BUTTON
    }

    /// Space taken by the Start and search buttons.
    pub(super) fn lead(&self) -> f32 {
        let n = self.cfg.start_button as u32 + self.cfg.search_button as u32;
        if n > 0 { n as f32 * BUTTON + 6.0 } else { 0.0 }
    }

    pub(super) fn sys_hit(&self, x: f32, y: f32) -> Option<Sys> {
        SYSTEM.into_iter().find(|&s| self.sys_rect(s).contains(x, y))
    }

    pub(super) fn spot(&self) -> Option<Spot> {
        self.hot.map(Spot::Item).or(self.hot_widget.map(Spot::Widget)).or(self.hot_sys.map(Spot::Sys))
    }

    pub(super) fn owner_of(&self, s: Spot) -> String {
        match s {
            Spot::Item(i) => self.items[i].app.id.clone(),
            Spot::Widget(i) => format!("#tip-{:?}", self.widgets[i].kind),
            Spot::Sys(s) => s.tip_owner().to_owned(),
        }
    }

    /// Left edge of the first widget, relative to the bar.
    pub(super) fn widgets_start(&self) -> f32 {
        self.widgets.iter().map(|w| w.x.value).fold(f32::MAX, f32::min)
    }

    pub(super) fn active_item(&self) -> Option<usize> {
        self.items.iter().position(|i| i.windows.contains(&self.active))
    }

    pub(super) fn bar(&self) -> Rect {
        Rect { x: self.bar_x.value, y: self.bar_y, w: self.bar_w.value, h: BAR }
    }

    /// The bar at its final size, in screen px.
    pub(super) fn bar_px(&self) -> RECT {
        let k = self.scale;
        let (x, y) = (self.frame.left as f32 + self.bar_x.target * k, self.frame.top as f32 + self.bar_y * k);
        let (right, bottom) = (x + self.bar_w.target * k, y + BAR * k);
        RECT { left: x as i32, top: y as i32, right: right as i32, bottom: bottom as i32 }
    }

    pub(super) fn layout(&mut self) {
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
    pub(super) fn settle(&mut self) {
        for s in [&mut self.bar_x, &mut self.bar_w, &mut self.blob_left, &mut self.blob_right, &mut self.lens] {
            s.snap(s.target);
        }
        for w in &mut self.widgets {
            w.x.snap(w.x.target);
            w.w.snap(w.w.target);
        }
    }

    pub(super) fn step(&mut self, dt: f32) -> bool {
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

    pub(super) fn cell(&self, i: usize) -> Rect {
        let b = self.bar();
        Rect { x: b.x + self.items[i].x.value, y: b.y + (b.h - CELL) / 2.0, w: CELL, h: CELL }
    }

    pub(super) fn hit(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.items.len()).find(|&i| self.cell(i).contains(x, y))
    }

    /// Clicks beside the bar must reach the desktop, so the window is cut to the bar's area.
    pub(super) fn update_region(&mut self) {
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

    pub(super) fn render(&mut self) {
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

    pub(super) fn set_hot(&mut self, hot: Option<usize>) {
        if hot != self.hot {
            self.hot = hot;
            self.pressed = None;
            self.quiet = false;
            self.mixer = None;
            self.update_targets();
        }
    }

    pub(super) fn set_hot_sys(&mut self, hot: Option<Sys>) {
        if hot != self.hot_sys {
            self.hot_sys = hot;
            self.quiet = false;
            for s in SYSTEM {
                self.sys_hover[s as usize].target = if hot == Some(s) { 1.0 } else { 0.0 };
            }
        }
    }

}
