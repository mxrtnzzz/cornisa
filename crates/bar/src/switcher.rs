//! Alt+Tab: every open window with its live picture.

use crate::app::Event;
use crate::pane::{Pane, Stage};
use crate::render::{Font, Ink, Piece, Rect, SHADOW};
use cornisa_config::Config;
use cornisa_shell::thumbs::Thumb;
use cornisa_shell::win_key::{self, Chord};
use cornisa_shell::windows_list::{self as wl, AppWindow};
use std::collections::HashMap;
use windows::core::Result;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::UI::Composition::Compositor;

const PAD: f32 = 18.0;
const GAP: f32 = 10.0;
/// Around the picture of a card, and the line with its name.
const EDGE: f32 = 10.0;
const HEAD: f32 = 34.0;
/// A quick Alt+Tab changes window without showing anything, seconds.
const DELAY: f32 = 0.09;

struct Card {
    window: isize,
    title: String,
    thumb: Option<Thumb>,
    at: Rect,
}

pub struct Switcher {
    stage: Stage,
    /// The whole window, logical pixels.
    room: (f32, f32),
    panel: Rect,
    cards: Vec<Card>,
    icons: HashMap<isize, ID2D1Bitmap1>,
    chosen: usize,
    hot: Option<(usize, bool)>,
    age: f32,
}

/// Width over height of each card's picture → where the cards go in rows of at most `max_w`, and the
/// size of it all. Shrinks the pictures until everything fits.
fn arrange(shapes: &[f32], max_w: f32, max_h: f32) -> (Vec<Rect>, (f32, f32)) {
    let mut h = 170.0;
    loop {
        let w = |r: f32| (r * h).clamp(h * 0.75, h * 2.0) + EDGE * 2.0;
        let (mut rows, mut row, mut x): (Vec<Vec<f32>>, Vec<f32>, f32) = (Vec::new(), Vec::new(), 0.0);
        for s in shapes {
            let w = w(*s);
            if !row.is_empty() && x + w > max_w {
                rows.push(std::mem::take(&mut row));
                x = 0.0;
            }
            row.push(w);
            x += w + GAP;
        }
        rows.push(row);
        let card_h = h + HEAD + EDGE;
        let width = |r: &Vec<f32>| r.iter().sum::<f32>() + GAP * (r.len().max(1) - 1) as f32;
        let total = (rows.iter().map(width).fold(0.0, f32::max), rows.len() as f32 * (card_h + GAP) - GAP);
        if total.1 > max_h && h > 34.0 {
            h *= 0.9;
            continue;
        }
        let mut out = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            let mut x = (total.0 - width(r)) / 2.0;
            for w in r {
                out.push(Rect { x, y: i as f32 * (card_h + GAP), w: *w, h: card_h });
                x += w + GAP;
            }
        }
        return (out, total);
    }
}

/// The card above or below the chosen one, wrapping around.
fn beside(at: &[Rect], from: usize, down: bool) -> usize {
    let mid = at[from].x + at[from].w / 2.0;
    let mut rows: Vec<f32> = at.iter().map(|r| r.y).collect();
    rows.dedup();
    let Some(i) = rows.iter().position(|y| *y == at[from].y) else { return from };
    let y = rows[if down { i + 1 } else { i + rows.len() - 1 } % rows.len()];
    let far = |r: &Rect| (r.x + r.w / 2.0 - mid).abs();
    (0..at.len()).filter(|i| at[*i].y == y).min_by(|a, b| far(&at[*a]).total_cmp(&far(&at[*b]))).unwrap_or(from)
}

impl Switcher {
    #[allow(clippy::too_many_arguments)]
    /// `windows`: topmost first. `monitor` in px.
    pub fn new(
        window: HWND, compositor: &Compositor, cfg: &Config, monitor: RECT, scale: f32, windows: Vec<AppWindow>,
        icons: HashMap<isize, ID2D1Bitmap1>, chosen: usize,
    ) -> Result<Self> {
        let cards: Vec<Card> = windows
            .into_iter()
            .map(|w| Card { window: w.hwnd, title: w.title, thumb: Thumb::new(window, w.hwnd), at: Rect::default() })
            .collect();
        let (mw, mh) = ((monitor.right - monitor.left) as f32 / scale, (monitor.bottom - monitor.top) as f32 / scale);
        let around = (SHADOW + PAD) * 2.0;
        let (_, (w, h)) = arrange(&shapes(&cards), mw * 0.9 - around, mh * 0.84 - around);
        let room = (w + around, h + around);
        let (pw, ph) = ((room.0 * scale).ceil() as i32, (room.1 * scale).ceil() as i32);
        let left = (monitor.left + monitor.right - pw) / 2;
        let top = (monitor.top + monitor.bottom - ph) / 2;
        let stage = Stage::new(window, compositor, cfg, RECT { left, top, right: left + pw, bottom: top + ph }, scale, 0.0)?;
        let mut s = Self { stage, room, panel: Rect::default(), cards, icons, chosen, hot: None, age: 0.0 };
        s.arrange();
        s.render();
        s.stage.show();
        Ok(s)
    }

    fn arrange(&mut self) {
        let inner = |v: f32| v - (SHADOW + PAD) * 2.0;
        let (places, (w, h)) = arrange(&shapes(&self.cards), inner(self.room.0) + 0.5, inner(self.room.1) + 0.5);
        let (pw, ph) = (w + PAD * 2.0, h + PAD * 2.0);
        self.panel = Rect { x: (self.room.0 - pw) / 2.0, y: (self.room.1 - ph) / 2.0, w: pw, h: ph };
        for (c, r) in self.cards.iter_mut().zip(places) {
            c.at = Rect { x: self.panel.x + PAD + r.x, y: self.panel.y + PAD + r.y, ..r };
        }
        self.stage.dirty = true;
    }

    fn cross(at: Rect) -> Rect {
        Rect { x: at.x + at.w - 30.0, y: at.y + 5.0, w: 24.0, h: 24.0 }
    }

    /// The card at a point, and whether it is on its close button.
    fn hit(&self, x: f32, y: f32) -> Option<(usize, bool)> {
        let i = self.cards.iter().position(|c| c.at.contains(x, y))?;
        Some((i, Self::cross(self.cards[i].at).contains(x, y)))
    }

    fn go(&mut self, i: usize) {
        win_key::switch_ended();
        if let Some(c) = self.cards.get(i) {
            // While this window is in front Windows lets us bring another one forward.
            wl::activate_or_minimize(c.window, false);
        }
        self.stage.close(false);
    }

    fn cancel(&mut self) {
        win_key::switch_ended();
        self.stage.close(true);
    }

    fn close_window(&mut self, i: usize) {
        if i >= self.cards.len() {
            return;
        }
        wl::close(self.cards.remove(i).window);
        if self.cards.is_empty() {
            return self.cancel();
        }
        self.chosen = if self.chosen > i { self.chosen - 1 } else { self.chosen.min(self.cards.len() - 1) };
        self.hot = None;
        self.arrange();
    }
}

fn shapes(cards: &[Card]) -> Vec<f32> {
    cards.iter().map(|c| c.thumb.as_ref().map_or(1.4, |t| t.size.0 as f32 / t.size.1.max(1) as f32)).collect()
}

impl Pane for Switcher {
    fn chord(&self) -> Option<Chord> {
        Some(Chord::Next)
    }

    fn stage(&self) -> &Stage {
        &self.stage
    }

    fn stage_mut(&mut self) -> &mut Stage {
        &mut self.stage
    }

    fn handle(&mut self, e: Event) {
        if self.stage.closing() {
            return;
        }
        let (n, k) = (self.cards.len(), self.stage.scale);
        let places = || self.cards.iter().map(|c| c.at).collect::<Vec<_>>();
        match e {
            Event::Chord(c) => match c {
                Chord::Next => self.chosen = (self.chosen + 1) % n,
                Chord::Back => self.chosen = (self.chosen + n - 1) % n,
                Chord::Up => self.chosen = beside(&places(), self.chosen, false),
                Chord::Down => self.chosen = beside(&places(), self.chosen, true),
                Chord::Commit => return self.go(self.chosen),
                Chord::Cancel => return self.cancel(),
                Chord::Close => return self.close_window(self.chosen),
                _ => {}
            },
            Event::Wheel(notches, ..) => {
                self.chosen = if notches < 0.0 { self.chosen + 1 } else { self.chosen + n - 1 } % n;
            }
            Event::Move(x, y) => {
                let hot = self.hit(x / k, y / k);
                if hot == self.hot {
                    return;
                }
                self.hot = hot;
            }
            Event::Up(x, y) => match self.hit(x / k, y / k) {
                Some((i, true)) => return self.close_window(i),
                Some((i, false)) => return self.go(i),
                None => {}
            },
            Event::Middle(x, y) => {
                if let Some((i, _)) = self.hit(x / k, y / k) {
                    return self.close_window(i);
                }
            }
            Event::Deactivated | Event::Display => return self.cancel(),
            _ => return,
        }
        self.stage.dirty = true;
    }

    fn step(&mut self, dt: f32) -> bool {
        self.age += dt;
        // Until it shows, only time passes.
        let waiting = self.age < DELAY && !self.stage.closing();
        if waiting {
            return true;
        }
        self.stage.open.step(dt, 0.004)
    }

    fn render(&mut self) {
        let mut out = Vec::new();
        for (i, c) in self.cards.iter().enumerate() {
            let at = c.at;
            let hot = self.hot.filter(|(h, _)| *h == i);
            if i == self.chosen {
                out.push(Piece::Fill(at, 14.0, Ink::White(0.16)));
                out.push(Piece::Edge(at, 14.0, Ink::White(0.8)));
            } else if hot.is_some() {
                out.push(Piece::Fill(at, 14.0, Ink::White(0.09)));
            }
            let icon = self.icons.get(&c.window);
            if let Some(b) = icon {
                out.push(Piece::Icon(b.clone(), Rect { x: at.x + 11.0, y: at.y + 8.0, w: 18.0, h: 18.0 }));
            }
            let end = if hot.is_some() { 36.0 } else { 10.0 };
            let name = Rect { x: at.x + 37.0, y: at.y, w: (at.w - 37.0 - end).max(0.0), h: HEAD };
            out.push(Piece::Text(c.title.clone(), Font::Row, name, Ink::White(0.97)));
            if let Some((_, on)) = hot {
                let x = Self::cross(at);
                if on {
                    out.push(Piece::Fill(x, 12.0, Ink::Red));
                }
                out.push(Piece::Text("\u{e711}".into(), Font::Glyph, x, Ink::White(1.0)));
            }
            let pic = Rect { x: at.x + EDGE, y: at.y + HEAD, w: at.w - EDGE * 2.0, h: at.h - HEAD - EDGE };
            match &c.thumb {
                Some(t) => {
                    let px = |v: f32| (v * self.stage.scale).round() as i32;
                    let area = RECT { left: px(pic.x), top: px(pic.y), right: px(pic.x + pic.w), bottom: px(pic.y + pic.h) };
                    t.show(t.fit(area), self.stage.open.value);
                }
                None => {
                    out.push(Piece::Fill(pic, 8.0, Ink::White(0.06)));
                    if let Some(b) = icon {
                        let s = 40.0f32.min(pic.h * 0.7);
                        let at = Rect { x: pic.x + (pic.w - s) / 2.0, y: pic.y + (pic.h - s) / 2.0, w: s, h: s };
                        out.push(Piece::Icon(b.clone(), at));
                    }
                }
            }
        }
        self.stage.draw(self.panel, &out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_number_of_windows_fits_without_overlaps() {
        for n in [1, 2, 7, 25, 60] {
            let shapes: Vec<f32> = (0..n).map(|i| [1.78, 0.5, 2.4, 1.0][i % 4]).collect();
            let (at, size) = arrange(&shapes, 1800.0, 1000.0);
            assert_eq!(at.len(), n);
            assert!(size.0 <= 1800.0 && size.1 <= 1000.0, "{n}: {size:?}");
            for (i, a) in at.iter().enumerate() {
                assert!(a.x >= -0.01 && a.x + a.w <= size.0 + 0.01);
                for b in &at[i + 1..] {
                    let apart = a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
                    assert!(apart, "{n}: {a:?} {b:?}");
                }
            }
        }
    }

    #[test]
    fn up_and_down_wrap_around() {
        let (at, _) = arrange(&[1.6; 9], 900.0, 1000.0);
        let below = beside(&at, 0, true);
        assert!(at[below].y > at[0].y && at[below].x < 200.0);
        assert_eq!(beside(&at, below, false), 0);
        assert!(at[beside(&at, 0, false)].y > at[below].y);
    }
}
