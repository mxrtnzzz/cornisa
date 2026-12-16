//! The glass panel above the bar: a name, window previews or a menu. This file holds its contents
//! and geometry; `render` paints it and `app` decides when it shows.

use crate::calendar::{Month, ROWS};
use crate::motion::Spring;
use crate::render::Rect;
use cornisa_shell::audio::Device;
use cornisa_shell::media::Media;
use cornisa_shell::battery::Battery;
use cornisa_shell::net::{Found, Net, Switch};
use cornisa_shell::start::Power;
use cornisa_shell::thumbs::Thumb;

// Logical pixels.
const PAD: f32 = 8.0;
const CARD_W: f32 = 216.0;
const CARD_MIN_W: f32 = 96.0;
const CARD_HEAD: f32 = 30.0;
const CARD_H: f32 = CARD_HEAD + 124.0;
const CLOSE: f32 = 22.0;
const ROW_H: f32 = 34.0;
const LINE_H: f32 = 9.0;
/// Distance between the panel and the bar.
pub const LIFT: f32 = 8.0;
/// Tallest panel the window has room for.
pub const MAX_H: f32 = 560.0;
/// Rows that fit above the usual ones of an application's menu.
pub const EXTRA_ROWS: usize = 7;
/// In the file explorer's: its folders, and then the title and this many recent files.
pub const PLACES: usize = 8;
pub const EXPLORER_RECENT: usize = 3;
/// Tray icons: cell size and columns.
const TRAY_CELL: f32 = 40.0;
const TRAY_COLS: usize = 6;
const TRAY_TIP: f32 = 24.0;
const QUICK_W: f32 = 330.0;
const NET_H: f32 = 52.0;
const TILE_H: f32 = 40.0;
const SLIDER_H: f32 = 44.0;
const DEVICE_H: f32 = 32.0;
const BATTERY_H: f32 = 46.0;
/// A network or a Bluetooth device, and how many show.
const ENTRY_H: f32 = 38.0;
const MAX_ENTRIES: usize = 9;
/// The end of a switch that opens its list.
const MORE_W: f32 = 36.0;
const MAX_DEVICES: usize = 6;
const DAY_W: f32 = 40.0;
const DAY_H: f32 = 34.0;
const MONTH_H: f32 = 38.0;
const NAMES_H: f32 = 24.0;
/// Side of the album cover.
pub const COVER: f32 = 84.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    /// A recent file or a task of the application, by position. The title above them does nothing.
    Jump(usize),
    TogglePin,
    CloseAll,
    HideTaskbar,
    AutoHide,
    Softness,
    /// Open the settings.
    Prefs,
    /// An entry of the tools menu, by position.
    Tool(usize),
    PowerMenu,
    Power(Power),
    Quit,
}

pub struct Card {
    pub hwnd: isize,
    pub title: String,
    pub thumb: Option<Thumb>,
}

pub struct Row {
    pub label: String,
    pub action: Action,
    pub checked: bool,
    pub enabled: bool,
    /// A line above this row.
    pub divided: bool,
    /// A slider (0..=1) instead of a command.
    pub value: Option<f32>,
}

impl Row {
    pub fn new(label: impl Into<String>, action: Action) -> Self {
        Self { label: label.into(), action, checked: false, enabled: true, divided: false, value: None }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Main,
    /// The networks in reach.
    Wifi,
    /// The devices this computer knows.
    Bluetooth,
}

impl Page {
    pub fn of(s: Switch) -> Self {
        if s == Switch::Wifi { Page::Wifi } else { Page::Bluetooth }
    }

    pub fn switch(self) -> Option<Switch> {
        match self {
            Page::Main => None,
            Page::Wifi => Some(Switch::Wifi),
            Page::Bluetooth => Some(Switch::Bluetooth),
        }
    }
}

/// Network and sound at a glance.
pub struct Quick {
    pub page: Page,
    /// Laptops have one.
    pub battery: Option<Battery>,
    pub net: Net,
    /// Level and mute; `None` without an output device.
    pub sound: Option<(f32, bool)>,
    /// Brightness of a laptop's own screen, 0..=1.
    pub light: Option<f32>,
    pub devices: Vec<Device>,
}

impl Quick {
    /// The switch of the open list, by position.
    pub fn switch(&self) -> Option<usize> {
        let s = self.page.switch()?;
        self.net.switches.iter().position(|(o, _)| *o == s)
    }

    /// How many networks or devices show.
    fn entries(&self) -> usize {
        let on = self.switch().is_some_and(|i| self.net.switches[i].1);
        let n = match self.page {
            _ if !on => 0,
            Page::Wifi => self.net.networks.all().len(),
            _ => self.net.devices.all().len(),
        };
        n.min(MAX_ENTRIES)
    }

    /// Windows hides the networks until it is allowed to tell where the computer is.
    pub fn denied(&self) -> bool {
        self.page == Page::Wifi && self.net.networks == Found::Denied
    }

    /// What to say when there is nothing to choose from.
    pub fn note(&self) -> &'static str {
        let on = self.switch().is_some_and(|i| self.net.switches[i].1);
        match self.page {
            Page::Wifi if !on => "El Wi-Fi está apagado",
            Page::Wifi if self.denied() => "Windows pide activar la ubicación para ver las redes",
            Page::Wifi if self.net.networks == Found::Looking => "Buscando redes…",
            Page::Wifi => "No hay redes cerca",
            _ if !on => "El Bluetooth está apagado",
            _ if self.net.devices == Found::Looking => "Buscando dispositivos…",
            _ => "No hay dispositivos vinculados",
        }
    }
}

pub struct Player {
    pub media: Media,
    /// Where the user is dragging the position to, 0..=1.
    pub seek: Option<f32>,
}

impl Player {
    /// Progress to show, 0..=1.
    pub fn progress(&self) -> f32 {
        let length = self.media.length.as_secs_f32();
        self.seek.unwrap_or(if length > 0.0 { self.media.position().as_secs_f32() / length } else { 0.0 })
    }
}

pub enum Body {
    Name(String),
    /// Volume of an application or of everything; `None` = it is not playing anything.
    Volume { name: String, level: Option<(f32, bool)> },
    /// Tray icons: key and description.
    Tray(Vec<(u64, String)>),
    Quick(Quick),
    Calendar(Month),
    Music(Player),
    Cards(Vec<Card>),
    Menu(Vec<Row>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Card(usize),
    Close(usize),
    Row(usize),
    Tray(usize),
    /// The line with the connection's name.
    Network,
    Switch(usize),
    /// Opens the list of networks or devices of a switch.
    More(usize),
    /// Back from that list.
    Back,
    /// A network or device of the list.
    Entry(usize),
    /// Instead of them: why there are none.
    Note,
    /// Windows' settings for what the list is about.
    ListSettings,
    Battery,
    Mute,
    Slider,
    /// The brightness slider.
    Light,
    /// The slider of a menu row.
    RowSlider(usize),
    Device(usize),
    SoundSettings,
    NetworkSettings,
    PreviousMonth,
    NextMonth,
    ThisMonth,
    Previous,
    Toggle,
    Next,
    Seek,
}

/// Where panels open: above a bar whose top edge is here, or below one whose bottom edge is here.
#[derive(Clone, Copy, Debug)]
pub enum Side {
    Above(f32),
    Below(f32),
}

pub struct Popup {
    /// Id of the application it belongs to; empty for the bar's own menu.
    pub owner: String,
    pub body: Body,
    pub hot: Option<Hit>,
    centre: Spring,
    w: Spring,
    h: Spring,
    pub open: Spring,
}

impl Popup {
    /// `text_w`: widest text of a name or menu. `room`: width of the screen.
    pub fn new(owner: String, body: Body, centre: f32, text_w: f32, room: f32) -> Self {
        let (w, h) = size(&body, text_w, room);
        let mut open = Spring::new(0.0, 520.0, 0.1);
        open.target = 1.0;
        let s = |v| Spring::new(v, 620.0, 0.12);
        let mut p = Self { owner, body, hot: None, centre: s(0.0), w: s(w), h: s(h), open };
        p.centre.snap(clamp_centre(centre, w, room));
        p
    }

    /// Show something else, flowing from the current shape to the new one.
    pub fn change(&mut self, owner: String, body: Body, centre: f32, text_w: f32, room: f32) {
        let (w, h) = size(&body, text_w, room);
        (self.owner, self.body, self.hot) = (owner, body, None);
        (self.w.target, self.h.target) = (w, h);
        self.centre.target = clamp_centre(centre, w, room);
        self.open.target = 1.0;
    }

    pub fn is_menu(&self) -> bool {
        matches!(self.body, Body::Menu(_))
    }

    /// Opened by a click, so it stays until the user is done with it.
    pub fn stays(&self) -> bool {
        matches!(self.body, Body::Menu(_) | Body::Tray(_) | Body::Quick(_) | Body::Calendar(_) | Body::Music(_))
    }

    pub fn centre(&self) -> f32 {
        self.centre.target
    }

    pub fn closing(&self) -> bool {
        self.open.target == 0.0
    }

    pub fn gone(&self) -> bool {
        self.closing() && self.open.value == 0.0
    }

    pub fn step(&mut self, dt: f32) -> bool {
        let moving = self.centre.step(dt, 0.05) | self.w.step(dt, 0.05) | self.h.step(dt, 0.05);
        moving | self.open.step(dt, 0.004)
    }

    /// The panel now. It comes out of the bar a little while it appears.
    pub fn rect(&self, side: Side) -> Rect {
        let (w, h) = (self.w.value, self.h.value);
        let rise = (1.0 - self.open.value) * 10.0;
        let y = match side {
            Side::Above(bar) => bar - LIFT - h + rise,
            Side::Below(bar) => bar + LIFT - rise,
        };
        Rect { x: self.centre.value - w / 2.0, y, w, h }
    }

    /// Where the pointer may go without closing the panel, down to the bar.
    pub fn zone(&self, side: Side) -> Rect {
        let (w, h) = (self.w.target, self.h.target);
        let y = match side {
            Side::Above(bar) => bar - LIFT - h,
            Side::Below(bar) => bar,
        };
        Rect { x: self.centre.target - w / 2.0, y, w, h: h + LIFT }
    }

    pub fn card(&self, panel: Rect, i: usize, n: usize) -> Rect {
        let w = (panel.w - PAD * 2.0) / n as f32;
        Rect { x: panel.x + PAD + w * i as f32, y: panel.y + PAD, w, h: CARD_H }
    }

    pub fn card_title(card: Rect) -> Rect {
        Rect { x: card.x + 10.0, y: card.y, w: card.w - 20.0 - CLOSE, h: CARD_HEAD }
    }

    pub fn card_close(card: Rect) -> Rect {
        let m = (CARD_HEAD - CLOSE) / 2.0;
        Rect { x: card.x + card.w - CLOSE - m, y: card.y + m, w: CLOSE, h: CLOSE }
    }

    pub fn card_picture(card: Rect) -> Rect {
        Rect { x: card.x + 8.0, y: card.y + CARD_HEAD, w: card.w - 16.0, h: card.h - CARD_HEAD - 8.0 }
    }

    pub fn row(&self, panel: Rect, i: usize) -> Rect {
        let Body::Menu(rows) = &self.body else { return Rect::default() };
        let lines = rows[..=i].iter().filter(|r| r.divided).count() as f32;
        let y = panel.y + PAD + ROW_H * i as f32 + LINE_H * lines;
        Rect { x: panel.x + PAD, y, w: panel.w - PAD * 2.0, h: ROW_H }
    }

    /// Everything that can be clicked, and where. What comes first is on top.
    pub fn parts(&self, panel: Rect) -> Vec<(Hit, Rect)> {
        let mut out = Vec::new();
        match &self.body {
            Body::Name(_) | Body::Volume { .. } => {}
            Body::Cards(c) => {
                for i in 0..c.len() {
                    let card = self.card(panel, i, c.len());
                    out.push((Hit::Close(i), Self::card_close(card)));
                    out.push((Hit::Card(i), card));
                }
            }
            Body::Menu(r) => {
                out.extend((0..r.len()).filter(|&i| r[i].enabled).map(|i| {
                    let at = self.row(panel, i);
                    match r[i].value {
                        Some(_) => (Hit::RowSlider(i), Rect { x: at.x + 120.0, w: at.w - 120.0 - 48.0, ..at }),
                        None => (Hit::Row(i), at),
                    }
                }));
            }
            Body::Tray(icons) => {
                let cols = tray_cols(icons.len());
                let left = panel.x + (panel.w - cols as f32 * TRAY_CELL) / 2.0;
                out.extend((0..icons.len()).map(|i| {
                    let (x, y) = ((i % cols) as f32, (i / cols) as f32);
                    let y = panel.y + PAD + y * TRAY_CELL;
                    (Hit::Tray(i), Rect { x: left + x * TRAY_CELL, y, w: TRAY_CELL, h: TRAY_CELL })
                }));
            }
            Body::Quick(q) => {
                let (x, w) = (panel.x + PAD, panel.w - PAD * 2.0);
                let mut y = panel.y + PAD;
                let mut take = |h: f32| {
                    let r = Rect { x, y, w, h };
                    y += h;
                    r
                };
                if q.page != Page::Main {
                    let top = take(NET_H);
                    out.push((Hit::Back, Rect { x: x + 2.0, y: top.y + 8.0, w: 36.0, h: 36.0 }));
                    if let Some(i) = q.switch() {
                        out.push((Hit::Switch(i), Rect { x: x + w - 54.0, y: top.y + 14.0, w: 46.0, h: 24.0 }));
                    }
                    match q.entries() {
                        0 => out.push((Hit::Note, take(ENTRY_H))),
                        n => out.extend((0..n).map(|i| (Hit::Entry(i), take(ENTRY_H)))),
                    }
                    take(LINE_H);
                    out.push((Hit::ListSettings, take(ROW_H)));
                    return out;
                }
                out.push((Hit::Network, take(NET_H)));
                let n = q.net.switches.len();
                if n > 0 {
                    let r = take(TILE_H + 6.0);
                    let each = (w - 6.0 * (n - 1) as f32) / n as f32;
                    let tile = |i: usize| Rect { x: x + i as f32 * (each + 6.0), w: each, h: TILE_H, ..r };
                    let more = |i: usize| Rect { x: tile(i).x + each - MORE_W, w: MORE_W, ..tile(i) };
                    out.extend((0..n).map(|i| (Hit::More(i), more(i))));
                    out.extend((0..n).map(|i| (Hit::Switch(i), Rect { w: each - MORE_W, ..tile(i) })));
                }
                if q.battery.is_some() {
                    out.push((Hit::Battery, take(BATTERY_H)));
                }
                take(LINE_H);
                if q.light.is_some() {
                    let r = take(SLIDER_H);
                    out.push((Hit::Light, Rect { x: x + 48.0, w: w - 48.0 - 52.0, ..r }));
                }
                if q.sound.is_some() {
                    let r = take(SLIDER_H);
                    out.push((Hit::Mute, Rect { x: x + 2.0, y: r.y + 4.0, w: 36.0, h: 36.0 }));
                    out.push((Hit::Slider, Rect { x: x + 48.0, w: w - 48.0 - 52.0, ..r }));
                }
                out.extend((0..q.devices.len().min(MAX_DEVICES)).map(|i| (Hit::Device(i), take(DEVICE_H))));
                take(LINE_H);
                let r = take(ROW_H);
                let half = (w - 6.0) / 2.0;
                out.push((Hit::SoundSettings, Rect { w: half, ..r }));
                out.push((Hit::NetworkSettings, Rect { x: x + half + 6.0, w: half, ..r }));
            }
            Body::Music(m) => {
                let (x, w) = (panel.x + PAD, panel.w - PAD * 2.0);
                let y = panel.y + PAD + COVER + 16.0;
                if m.media.can_seek && !m.media.length.is_zero() {
                    out.push((Hit::Seek, Rect { x: x + 50.0, y, w: w - 100.0, h: 30.0 }));
                }
                let b = Rect { y: y + 32.0, w: 40.0, h: 40.0, x: panel.x + panel.w / 2.0 - 20.0 };
                if m.media.can_previous {
                    out.push((Hit::Previous, Rect { x: b.x - 52.0, ..b }));
                }
                out.push((Hit::Toggle, b));
                if m.media.can_next {
                    out.push((Hit::Next, Rect { x: b.x + 52.0, ..b }));
                }
            }
            Body::Calendar(_) => {
                let top = Rect { x: panel.x + PAD, y: panel.y + PAD, w: panel.w - PAD * 2.0, h: MONTH_H };
                let arrow = |x: f32| Rect { x, y: top.y + 3.0, w: 32.0, h: 32.0 };
                out.push((Hit::PreviousMonth, arrow(top.x + top.w - 68.0)));
                out.push((Hit::NextMonth, arrow(top.x + top.w - 34.0)));
                out.push((Hit::ThisMonth, Rect { w: top.w - 74.0, ..top }));
            }
        }
        out
    }

    /// Where a part is, if the panel has it.
    pub fn part(&self, panel: Rect, which: Hit) -> Option<Rect> {
        self.parts(panel).into_iter().find(|(h, _)| *h == which).map(|(_, r)| r)
    }

    pub fn hit(&self, side: Side, x: f32, y: f32) -> Option<Hit> {
        if self.closing() {
            return None;
        }
        self.parts(self.rect(side)).into_iter().find(|(_, r)| r.contains(x, y)).map(|(h, _)| h)
    }

    /// Value of slider `which` at a pointer position over (or dragged beyond) it.
    pub fn slider_value(&self, side: Side, which: Hit, x: f32) -> Option<f32> {
        let r = self.part(self.rect(side), which)?;
        Some(((x - r.x) / r.w).clamp(0.0, 1.0))
    }

    /// Column header (row 0) or day cell of a calendar.
    pub fn day(panel: Rect, col: usize, row: usize) -> Rect {
        let top = panel.y + PAD + MONTH_H;
        let x = panel.x + PAD + col as f32 * DAY_W;
        match row {
            0 => Rect { x, y: top, w: DAY_W, h: NAMES_H },
            _ => Rect { x, y: top + NAMES_H + (row - 1) as f32 * DAY_H, w: DAY_W, h: DAY_H },
        }
    }

    /// Album cover of the music panel.
    pub fn cover(panel: Rect) -> Rect {
        Rect { x: panel.x + PAD + 4.0, y: panel.y + PAD + 4.0, w: COVER, h: COVER }
    }

    /// Line under the tray icons that names the one under the pointer.
    pub fn tray_tip(panel: Rect) -> Rect {
        Rect { x: panel.x + 14.0, y: panel.y + panel.h - PAD - TRAY_TIP + 3.0, w: panel.w - 28.0, h: TRAY_TIP }
    }

    /// Next enabled menu row in a direction, wrapping around.
    pub fn next_row(&self, down: bool) -> Option<Hit> {
        let Body::Menu(rows) = &self.body else { return None };
        let n = rows.len();
        let from = match self.hot {
            Some(Hit::Row(i)) => i,
            _ if down => n - 1,
            _ => 0,
        };
        let step = if down { 1 } else { n - 1 };
        (1..=n).map(|k| (from + step * k) % n).find(|&i| rows[i].enabled && rows[i].value.is_none()).map(Hit::Row)
    }
}

fn tray_cols(n: usize) -> usize {
    // Close to a square, but never a lonely narrow column.
    ((n as f32).sqrt().ceil() as usize).clamp(3, TRAY_COLS).max(n.div_ceil(7))
}

fn size(body: &Body, text_w: f32, room: f32) -> (f32, f32) {
    match body {
        Body::Volume { .. } => ((text_w + 33.0).clamp(236.0, 380.0), 56.0),
        Body::Tray(icons) => {
            let cols = tray_cols(icons.len());
            let rows = icons.len().div_ceil(cols).max(1) as f32;
            ((cols as f32 * TRAY_CELL).max(196.0) + PAD * 2.0, rows * TRAY_CELL + TRAY_TIP + PAD * 2.0)
        }
        Body::Quick(q) if q.page != Page::Main => {
            (QUICK_W, NET_H + q.entries().max(1) as f32 * ENTRY_H + LINE_H + ROW_H + PAD * 2.0)
        }
        Body::Quick(q) => {
            let battery = if q.battery.is_some() { BATTERY_H } else { 0.0 };
            let tiles = if q.net.switches.is_empty() { 0.0 } else { TILE_H + 6.0 };
            let slider = [q.sound.is_some(), q.light.is_some()].iter().filter(|s| **s).count() as f32 * SLIDER_H;
            let devices = q.devices.len().min(MAX_DEVICES) as f32 * DEVICE_H;
            (QUICK_W, NET_H + tiles + battery + slider + devices + LINE_H * 2.0 + ROW_H + PAD * 2.0)
        }
        Body::Music(_) => (330.0, COVER + 16.0 + 32.0 + 42.0 + PAD * 2.0),
        Body::Calendar(_) => (DAY_W * 7.0 + PAD * 2.0, MONTH_H + NAMES_H + DAY_H * ROWS as f32 + PAD * 2.0),
        Body::Name(_) => (text_w + 28.0, 32.0),
        Body::Cards(c) => {
            let n = c.len().max(1) as f32;
            let w = CARD_W.min((room - 40.0 - PAD * 2.0) / n).max(CARD_MIN_W);
            (w * n + PAD * 2.0, CARD_H + PAD * 2.0)
        }
        Body::Menu(r) => {
            let lines = r.iter().filter(|r| r.divided).count() as f32;
            ((text_w + 62.0).clamp(190.0, 360.0) + PAD * 2.0, ROW_H * r.len() as f32 + LINE_H * lines + PAD * 2.0)
        }
    }
}

/// Keep the panel inside the screen.
fn clamp_centre(centre: f32, w: f32, room: f32) -> f32 {
    let half = w / 2.0 + 12.0;
    if half * 2.0 > room { room / 2.0 } else { centre.clamp(half, room - half) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fullest_application_menu_fits() {
        let most = EXTRA_ROWS.max(PLACES + 1 + EXPLORER_RECENT);
        let mut rows: Vec<Row> = (0..most + 3).map(|i| Row::new("a", Action::Jump(i))).collect();
        for i in [4, 7, 9] {
            rows[i].divided = true;
        }
        let p = Popup::new(String::new(), Body::Menu(rows), 500.0, 100.0, 1000.0);
        assert!(p.zone(Side::Above(500.0)).h <= MAX_H + LIFT);
    }

    fn menu() -> Popup {
        let mut rows =
            vec![Row::new("a", Action::Open), Row::new("b", Action::TogglePin), Row::new("c", Action::Quit)];
        rows[1].enabled = false;
        rows[2].divided = true;
        Popup::new(String::new(), Body::Menu(rows), 500.0, 100.0, 1000.0)
    }

    #[test]
    fn keyboard_skips_disabled_rows_and_wraps() {
        let mut p = menu();
        p.hot = p.next_row(true);
        assert_eq!(p.hot, Some(Hit::Row(0)));
        p.hot = p.next_row(true);
        assert_eq!(p.hot, Some(Hit::Row(2)));
        p.hot = p.next_row(true);
        assert_eq!(p.hot, Some(Hit::Row(0)));
        p.hot = p.next_row(false);
        assert_eq!(p.hot, Some(Hit::Row(2)));
    }

    #[test]
    fn every_enabled_row_is_hit_at_its_centre() {
        let p = menu();
        for i in [0, 2] {
            let r = p.row(p.rect(Side::Above(400.0)), i);
            assert_eq!(p.hit(Side::Above(400.0), r.x + r.w / 2.0, r.y + r.h / 2.0), Some(Hit::Row(i)));
        }
        let r = p.row(p.rect(Side::Above(400.0)), 1);
        assert_eq!(p.hit(Side::Above(400.0), r.x + 5.0, r.y + 5.0), None);
    }

    #[test]
    fn quick_controls_fit_and_do_not_overlap() {
        for page in [Page::Wifi, Page::Bluetooth, Page::Main] {
            quick_fits(page);
        }
    }

    #[test]
    fn a_list_says_why_it_is_empty() {
        let net = |on, networks| Net { switches: vec![(Switch::Wifi, on)], networks, ..Net::default() };
        let note = |net| Quick { page: Page::Wifi, battery: None, net, sound: None, light: None, devices: Vec::new() }.note();
        assert_eq!(note(net(false, Found::Denied)), "El Wi-Fi está apagado");
        assert_eq!(note(net(true, Found::Looking)), "Buscando redes…");
        assert_eq!(note(net(true, Found::All(Vec::new()))), "No hay redes cerca");
    }

    fn quick_fits(page: Page) {
        let device = |i: usize| Device { id: i.to_string(), name: String::new(), current: i == 0 };
        let net = Net {
            switches: vec![(Switch::Wifi, true), (Switch::Bluetooth, false)],
            networks: Found::All(vec![Default::default(); 30]),
            ..Net::default()
        };
        let battery = Some(Battery { percent: 50, plugged: false, charging: false, left: None });
        let q = Quick { page, battery, net, sound: Some((0.5, false)), light: Some(0.7), devices: (0..9).map(device).collect() };
        let p = Popup::new(String::new(), Body::Quick(q), 500.0, 0.0, 1000.0);
        let panel = p.rect(Side::Above(500.0));
        assert!(panel.h <= MAX_H);
        let parts = p.parts(panel);
        for (i, (a, ra)) in parts.iter().enumerate() {
            assert!(ra.y + ra.h <= panel.y + panel.h - PAD + 0.01, "{a:?} sticks out");
            for (b, rb) in &parts[i + 1..] {
                let apart = ra.x + ra.w <= rb.x || rb.x + rb.w <= ra.x || ra.y + ra.h <= rb.y || rb.y + rb.h <= ra.y;
                assert!(apart, "{a:?} overlaps {b:?}");
            }
        }
        if page != Page::Main {
            return;
        }
        for which in [Hit::Slider, Hit::Light] {
            let r = p.part(panel, which).unwrap();
            assert_eq!(p.slider_value(Side::Above(500.0), which, r.x + r.w / 2.0), Some(0.5));
            assert_eq!(p.slider_value(Side::Above(500.0), which, 0.0), Some(0.0));
        }
    }

    #[test]
    fn panels_stay_on_screen_and_fit_the_window() {
        let cards = |n: usize| {
            Body::Cards((0..n).map(|i| Card { hwnd: i as isize, title: String::new(), thumb: None }).collect())
        };
        for n in [1, 3, 12] {
            let z = Popup::new(String::new(), cards(n), 5.0, 0.0, 2048.0).zone(Side::Above(400.0));
            assert!(z.x >= 0.0 && z.x + z.w <= 2048.0, "{n} windows: {z:?}");
            assert!(z.h <= MAX_H);
        }
    }
}
