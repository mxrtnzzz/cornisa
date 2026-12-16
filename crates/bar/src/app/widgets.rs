//! The bar's widgets: sizes, hits, clicks and dragging.

use super::*;

impl App {
    pub(super) fn widget_w(&self, k: Kind) -> f32 {
        match k {
            Kind::Music if self.media.is_none() => 0.0,
            Kind::Music => MUSIC,
            _ => METER,
        }
    }

    pub(super) fn widget_rect(&self, i: usize) -> Rect {
        let (b, w) = (self.bar(), &self.widgets[i]);
        Rect { x: b.x + w.x.value, y: b.y + (b.h - CELL) / 2.0, w: w.w.value, h: CELL }
    }

    pub(super) fn widget_hit(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.widgets.len()).find(|&i| self.widget_rect(i).contains(x, y))
    }

    pub(super) fn set_hot_widget(&mut self, hot: Option<usize>, x: f32, y: f32) {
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

    pub(super) fn widget_centre(&self, i: usize) -> f32 {
        self.bar_x.target + self.widgets[i].x.target + self.widgets[i].w.target / 2.0
    }

    pub(super) fn click_widget(&mut self, i: usize) {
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
    pub(super) fn drag_widget_to(&mut self, x: f32, y: f32) -> bool {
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

    pub(super) fn end_widget_drag(&mut self) -> bool {
        let moved = self.held.take().is_some_and(|h| h.moving);
        if moved {
            self.cfg.widgets = self.widgets.iter().map(|w| w.kind).collect();
            self.layout();
            self.save_config();
        }
        moved
    }

}
