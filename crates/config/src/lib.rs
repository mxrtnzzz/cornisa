//! User configuration: a readable JSON file in `%APPDATA%\Cornisa\config.json`.
//! Missing fields take their defaults and out-of-range values are clamped, so a hand-edited
//! file can never leave the bar unusable.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GlassStyle {
    /// Plain translucent fill.
    Flat,
    /// The system's live blur only.
    Frosted,
    /// Blur, light rims and refraction at the edges.
    #[default]
    Liquid,
}

const MAX_BLUR: f32 = 40.0;
pub const MIN_HEIGHT: f32 = 44.0;
pub const MAX_HEIGHT: f32 = 76.0;
pub const MAX_MARGIN: f32 = 40.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Glass {
    pub style: GlassStyle,
    /// Colour of the glass, `#rrggbb`.
    pub tint: String,
    /// How much of that colour is painted over the backdrop, 0..=1.
    pub fill: f32,
    /// Strength of the highlights, 0..=1.
    pub shine: f32,
    /// Edge refraction, 0..=100.
    pub refraction: f32,
    /// Blur of the wallpaper in logical pixels, 0..=40. Windows sets its own over other windows.
    pub blur: f32,
}

impl Default for Glass {
    fn default() -> Self {
        let tint = "#7c7c80".to_owned();
        Self { style: GlassStyle::Liquid, tint, fill: 0.36, shine: 0.85, refraction: 70.0, blur: 4.0 }
    }
}

impl Glass {
    /// Red, green and blue, 0..=1.
    pub fn rgb(&self) -> (f32, f32, f32) {
        let hex = self.tint.trim().trim_start_matches('#');
        let v = if hex.len() == 6 { u32::from_str_radix(hex, 16).ok() } else { None };
        let v = v.unwrap_or(0x7c7c80);
        let part = |shift: u32| (v >> shift & 0xff) as f32 / 255.0;
        (part(16), part(8), part(0))
    }

    /// Blur as the user's 0..=1 control. Squared, because small blurs are the ones that differ.
    pub fn softness(&self) -> f32 {
        (self.blur / MAX_BLUR).clamp(0.0, 1.0).sqrt()
    }

    pub fn set_softness(&mut self, v: f32) {
        self.blur = MAX_BLUR * v.clamp(0.0, 1.0).powi(2);
    }

    /// Defaults of earlier versions, which were saved along with the pins: not a user's choice.
    fn is_old_default(&self) -> bool {
        let old = [(0.3, 0.85, 55.0, 18.0), (0.36, 0.85, 70.0, 3.0), (0.5, 0.85, 70.0, 3.0)];
        self.style == GlassStyle::Liquid && old.contains(&(self.fill, self.shine, self.refraction, self.blur))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Widget {
    Music,
    Cpu,
    Gpu,
    Ram,
    /// Written by a newer version.
    #[serde(other)]
    Unknown,
}

impl Widget {
    pub const ALL: [Widget; 4] = [Widget::Music, Widget::Cpu, Widget::Gpu, Widget::Ram];
}

/// Screen edge the bar sits on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    #[default]
    Bottom,
    Top,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    Left,
    #[default]
    Center,
    Right,
}

/// Which screens get a bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Bars {
    Primary,
    #[default]
    All,
}

/// Which windows a bar shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Windows {
    #[default]
    All,
    /// Only those on its own screen.
    Own,
}

/// Which of Windows' own menus Cornisa replaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Menus {
    /// Win+A.
    pub quick: bool,
    /// Win+N, and the calendar of the clock.
    pub notices: bool,
    /// Win+X.
    pub tools: bool,
    /// Win+V.
    pub clipboard: bool,
    /// Alt+Tab.
    pub switcher: bool,
    /// The panel of the volume keys.
    pub volume: bool,
    /// Win+1 to Win+0: the applications in the bar's order.
    pub numbers: bool,
}

impl Default for Menus {
    fn default() -> Self {
        Self { quick: true, notices: true, tools: true, clipboard: true, switcher: true, volume: true, numbers: true }
    }
}

/// An application kept on the bar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pin {
    pub id: String,
    pub name: String,
    /// An exe or an entry of the Windows Apps folder.
    pub target: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub edge: Edge,
    pub align: Align,
    /// Bar thickness in logical pixels. Everything on it grows in proportion.
    pub height: f32,
    /// Gap between the bar and the screen edge, in logical pixels.
    pub margin: f32,
    /// Take the place of the Windows taskbar.
    pub hide_taskbar: bool,
    /// Slide out of view until the pointer reaches the screen edge. Needs `hide_taskbar`.
    pub autohide: bool,
    pub glass: Glass,
    /// With several screens: where there is a bar, and what it shows.
    pub bars: Bars,
    pub windows: Windows,
    /// The active ones, in the order they show.
    pub widgets: Vec<Widget>,
    /// In the order they show.
    pub pinned: Vec<Pin>,
    pub start_button: bool,
    pub search_button: bool,
    /// The Windows key alone opens Cornisa's menu instead of Windows' own.
    pub win_key: bool,
    pub menus: Menus,
    /// `None` until the user changes the initial ones.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_pinned: Option<Vec<Pin>>,
    /// The widgets on the desktop.
    pub desk: Desk,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            edge: Edge::Bottom,
            align: Align::Center,
            height: 56.0,
            margin: 8.0,
            hide_taskbar: true,
            autohide: false,
            glass: Glass::default(),
            bars: Bars::All,
            windows: Windows::All,
            widgets: Widget::ALL.into(),
            pinned: Vec::new(),
            start_button: true,
            search_button: true,
            win_key: true,
            menus: Menus::default(),
            start_pinned: None,
            desk: Desk::default(),
        }
    }
}

pub mod log;

/// In the same folder: what went wrong, and what went wrong before that.
pub const LOG: &str = "cornisa.log";
pub const OLD_LOG: &str = "cornisa.old.log";

impl Config {
    /// `%APPDATA%\Cornisa`, or another folder for a portable copy.
    pub fn folder() -> Option<PathBuf> {
        let own = std::env::var_os("CORNISA_DATA_DIR").map(PathBuf::from);
        own.or_else(|| Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Cornisa")))
    }

    pub fn path() -> Option<PathBuf> {
        Some(Self::folder()?.join("config.json"))
    }

    /// `None` when there is no file or it cannot be understood.
    pub fn read() -> Option<Self> {
        let text = std::fs::read_to_string(Self::path()?).ok()?;
        Self::parse(&text).inspect_err(|e| note!("cornisa: config.json ignored: {e}")).ok()
    }

    /// Defaults when there is no usable file. One with a mistake (edited by hand) is kept aside,
    /// because the next change would overwrite it.
    pub fn load() -> Self {
        Self::read().unwrap_or_else(|| {
            if let Some(p) = Self::path().filter(|p| p.exists()) {
                let _ = std::fs::copy(&p, p.with_file_name("config.con-errores.json"));
            }
            Self::default()
        })
    }

    /// Written beside the old file and then swapped, so a crash cannot leave half a file.
    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path().ok_or(std::io::ErrorKind::NotFound)?;
        std::fs::create_dir_all(path.parent().expect("path() has a folder"))?;
        let next = path.with_extension("json.new");
        std::fs::write(&next, self.to_text())?;
        std::fs::rename(next, path)
    }

    /// The contents of the file.
    pub fn to_text(&self) -> String {
        serde_json::to_string_pretty(self).expect("plain data")
    }

    pub fn parse(text: &str) -> Result<Self, serde_json::Error> {
        // Notepad may save a byte-order mark, which JSON does not allow.
        let mut c: Self = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
        if c.glass.is_old_default() {
            c.glass = Glass::default();
        }
        let mut seen = Vec::new();
        c.widgets.retain(|w| {
            let new = *w != Widget::Unknown && !seen.contains(w);
            seen.push(*w);
            new
        });
        c.height = c.height.clamp(MIN_HEIGHT, MAX_HEIGHT);
        c.margin = c.margin.clamp(0.0, MAX_MARGIN);
        c.glass.fill = c.glass.fill.clamp(0.0, 1.0);
        c.glass.shine = c.glass.shine.clamp(0.0, 1.0);
        c.glass.refraction = c.glass.refraction.clamp(0.0, 100.0);
        c.glass.blur = c.glass.blur.clamp(0.0, MAX_BLUR);
        Ok(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_use_defaults() {
        let c = Config::parse(r#"{"glass":{"style":"frosted"}}"#).unwrap();
        assert_eq!(c.glass.style, GlassStyle::Frosted);
        assert_eq!(c.height, Config::default().height);
    }

    #[test]
    fn values_are_clamped_and_bom_is_accepted() {
        let c = Config::parse("\u{feff}{\"height\":9000,\"glass\":{\"fill\":-3}}").unwrap();
        assert_eq!(c.height, MAX_HEIGHT);
        assert_eq!(c.glass.fill, 0.0);
    }

    #[test]
    fn old_defaults_are_renewed_but_choices_are_kept() {
        let old = r#"{"glass":{"style":"liquid","fill":0.3,"shine":0.85,"refraction":55.0,"blur":18.0}}"#;
        assert_eq!(Config::parse(old).unwrap().glass, Glass::default());
        let chosen = old.replace("18.0", "20.0");
        assert_eq!(Config::parse(&chosen).unwrap().glass.blur, 20.0);
    }

    #[test]
    fn colours_are_read_and_bad_ones_ignored() {
        let rgb = |t: &str| Glass { tint: t.into(), ..Glass::default() }.rgb();
        assert_eq!(rgb("#ff0000"), (1.0, 0.0, 0.0));
        assert_eq!(rgb("azul"), Glass::default().rgb());
        assert_eq!(rgb("ñññ"), Glass::default().rgb());
    }

    #[test]
    fn widgets_keep_their_order_without_repeats_or_strangers() {
        let c = Config::parse(r#"{"widgets":["ram","weather","music","ram"]}"#).unwrap();
        assert_eq!(c.widgets, [Widget::Ram, Widget::Music]);
        assert!(Config::parse(r#"{"widgets":[]}"#).unwrap().widgets.is_empty());
        assert_eq!(Config::parse("{}").unwrap().widgets, Widget::ALL);
    }

    #[test]
    fn pins_keep_their_order() {
        let pin = |n: &str| Pin { id: n.into(), name: n.into(), target: format!("C:\\{n}.exe") };
        let c = Config { pinned: vec![pin("b"), pin("a")], ..Config::default() };
        assert_eq!(Config::parse(&serde_json::to_string(&c).unwrap()).unwrap().pinned, c.pinned);
    }

    #[test]
    fn defaults_round_trip() {
        let text = serde_json::to_string(&Config::default()).unwrap();
        assert_eq!(Config::parse(&text).unwrap(), Config::default());
    }

    #[test]
    fn libraries_come_and_go_with_their_widget() {
        let mut c = Config::default();
        let games = c.desk.add_shelf(" Juegos ").unwrap();
        let app = Pin { id: "steam".into(), name: "Steam".into(), target: "steam".into() };
        c.desk.toggle_app(games, app.clone());
        assert_eq!(c.desk.shelf(games).unwrap().name, "Juegos");
        assert!(c.desk.cards.iter().any(|p| p.card == Card::Shelf(games)));
        let text = serde_json::to_string(&c).unwrap();
        assert_eq!(Config::parse(&text).unwrap(), c);
        c.desk.toggle_app(games, app);
        assert!(c.desk.shelf(games).unwrap().apps.is_empty());
        c.desk.drop_shelf(games);
        assert!(c.desk.shelves.is_empty() && !c.desk.cards.iter().any(|p| p.card == Card::Shelf(games)));
    }
}

/// A widget on the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Card {
    Clock,
    Music,
    Meters,
    Calendar,
    Weather,
    /// The Recycle Bin.
    Bin,
    /// The games of Steam, Epic Games and Riot, the last played first.
    Games,
    /// A library of apps, by its `Shelf::id`.
    Shelf(u32),
}

impl Card {
    pub const ALL: [Card; 7] = [Card::Clock, Card::Weather, Card::Calendar, Card::Meters, Card::Music, Card::Bin, Card::Games];
}

/// A widget and where the user left it: its top left corner on the primary screen, in pixels; `None` where it goes by default.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placed {
    pub card: Card,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<(i32, i32)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Desk {
    pub on: bool,
    pub cards: Vec<Placed>,
    /// For the weather; empty for where Windows says the computer is.
    pub city: String,
    pub shelves: Vec<Shelf>,
}

impl Default for Desk {
    fn default() -> Self {
        let cards = Card::ALL.iter().map(|&card| Placed { card, at: None }).collect();
        Self { on: true, cards, city: String::new(), shelves: Vec::new() }
    }
}

impl Desk {
    /// The most libraries there may be: as many as fit in the settings.
    pub const SHELVES: usize = 7;

    pub fn shelf(&self, id: u32) -> Option<&Shelf> {
        self.shelves.iter().find(|s| s.id == id)
    }

    /// A new library, shown on the desktop. `None` when there are as many as there may be.
    pub fn add_shelf(&mut self, name: &str) -> Option<u32> {
        if self.shelves.len() >= Self::SHELVES {
            return None;
        }
        let id = self.shelves.iter().map(|s| s.id + 1).max().unwrap_or(0);
        self.shelves.push(Shelf { id, name: name.trim().to_string(), apps: Vec::new() });
        self.cards.push(Placed { card: Card::Shelf(id), at: None });
        Some(id)
    }

    pub fn drop_shelf(&mut self, id: u32) {
        self.shelves.retain(|s| s.id != id);
        self.cards.retain(|p| p.card != Card::Shelf(id));
    }

    /// Puts the app in the library, or takes it out if it was there.
    pub fn toggle_app(&mut self, id: u32, app: Pin) {
        let Some(s) = self.shelves.iter_mut().find(|s| s.id == id) else { return };
        match s.apps.iter().position(|p| p.id == app.id) {
            Some(i) => _ = s.apps.remove(i),
            None => s.apps.push(app),
        }
    }
}

/// A library of apps the user put together, shown as a widget on the desktop.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shelf {
    pub id: u32,
    pub name: String,
    /// Entries of the Start menu: what it opens is `target`.
    pub apps: Vec<Pin>,
}
