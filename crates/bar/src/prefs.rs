//! Cornisa's own settings. Every change is applied at once on all the bars and then saved.

use crate::app::{push, Event};
use crate::motion::Spring;
use crate::pane::{Pane, Stage};
use crate::render::{Font, Ink, Piece, Rect, SHADOW};
use cornisa_config::{Align, Bars, Config, Edge, Glass, GlassStyle, Widget, Windows, MAX_HEIGHT, MAX_MARGIN, MIN_HEIGHT};
use cornisa_shell::{apps, autostart};
use cornisa_shell::win_key::Chord;
use windows::core::Result;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::UI::Composition::Compositor;

const W: f32 = 668.0;
const HEADER: f32 = 56.0;
const SIDE: f32 = 184.0;
const PAD: f32 = 16.0;
const INNER: f32 = W - SIDE - PAD;
const ROW: f32 = 44.0;
const STEP: f32 = ROW + 5.0;
/// The longest section has eight rows.
const H: f32 = HEADER + STEP * 9.0 + PAD - 5.0;
const OPTION: f32 = 84.0;
const TRACK: f32 = 170.0;
const PANEL: Rect = Rect { x: SHADOW, y: SHADOW, w: W, h: H };

/// The first one is the default.
const TINTS: [&str; 7] = ["#7c7c80", "#1c1c1e", "#f2f2f7", "#3b6fb5", "#3d8a5f", "#7a5bb0", "#a84a5a"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Section {
    Bar,
    Glass,
    Widgets,
    Menus,
    Screens,
    General,
}

impl Section {
    const ALL: [Section; 6] =
        [Section::Bar, Section::Glass, Section::Widgets, Section::Menus, Section::Screens, Section::General];

    fn name(self) -> (&'static str, &'static str) {
        match self {
            Section::Bar => ("Barra", "\u{e90e}"),
            Section::Glass => ("Cristal", "\u{e790}"),
            Section::Widgets => ("Widgets", "\u{e9d9}"),
            Section::Menus => ("Menús de Windows", "\u{e700}"),
            Section::Screens => ("Pantallas", "\u{e7f4}"),
            Section::General => ("General", "\u{e713}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Switch {
    HideTaskbar,
    AutoHide,
    StartButton,
    SearchButton,
    Widget(Widget),
    WinKey,
    Quick,
    Notices,
    Tools,
    Clipboard,
    Switcher,
    Volume,
    Numbers,
    EveryScreen,
    OwnWindows,
}

impl Switch {
    fn get(self, c: &Config) -> bool {
        match self {
            Switch::HideTaskbar => c.hide_taskbar,
            Switch::AutoHide => c.autohide,
            Switch::StartButton => c.start_button,
            Switch::SearchButton => c.search_button,
            Switch::Widget(w) => c.widgets.contains(&w),
            Switch::WinKey => c.win_key,
            Switch::Quick => c.menus.quick,
            Switch::Notices => c.menus.notices,
            Switch::Tools => c.menus.tools,
            Switch::Clipboard => c.menus.clipboard,
            Switch::Switcher => c.menus.switcher,
            Switch::Volume => c.menus.volume,
            Switch::Numbers => c.menus.numbers,
            Switch::EveryScreen => c.bars == Bars::All,
            Switch::OwnWindows => c.windows == Windows::Own,
        }
    }

    fn flip(self, c: &mut Config) {
        let on = !self.get(c);
        match self {
            Switch::HideTaskbar => c.hide_taskbar = on,
            Switch::AutoHide => c.autohide = on,
            Switch::StartButton => c.start_button = on,
            Switch::SearchButton => c.search_button = on,
            Switch::Widget(w) if on => c.widgets.push(w),
            Switch::Widget(w) => c.widgets.retain(|o| *o != w),
            Switch::WinKey => c.win_key = on,
            Switch::Quick => c.menus.quick = on,
            Switch::Notices => c.menus.notices = on,
            Switch::Tools => c.menus.tools = on,
            Switch::Clipboard => c.menus.clipboard = on,
            Switch::Switcher => c.menus.switcher = on,
            Switch::Volume => c.menus.volume = on,
            Switch::Numbers => c.menus.numbers = on,
            Switch::EveryScreen => c.bars = if on { Bars::All } else { Bars::Primary },
            Switch::OwnWindows => c.windows = if on { Windows::Own } else { Windows::All },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Choice {
    Edge(Edge),
    Align(Align),
    Style(GlassStyle),
    Tint(&'static str),
}

impl Choice {
    fn chosen(self, c: &Config) -> bool {
        match self {
            Choice::Edge(e) => c.edge == e,
            Choice::Align(a) => c.align == a,
            Choice::Style(s) => c.glass.style == s,
            Choice::Tint(t) => c.glass.tint.trim().eq_ignore_ascii_case(t),
        }
    }

    fn choose(self, c: &mut Config) {
        match self {
            Choice::Edge(e) => c.edge = e,
            Choice::Align(a) => c.align = a,
            Choice::Style(s) => c.glass.style = s,
            Choice::Tint(t) => c.glass.tint = t.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Slider {
    Height,
    Margin,
    Fill,
    Softness,
    Shine,
    Refraction,
}

impl Slider {
    /// 0..=1.
    fn get(self, c: &Config) -> f32 {
        match self {
            Slider::Height => (c.height - MIN_HEIGHT) / (MAX_HEIGHT - MIN_HEIGHT),
            Slider::Margin => c.margin / MAX_MARGIN,
            Slider::Fill => c.glass.fill,
            Slider::Softness => c.glass.softness(),
            Slider::Shine => c.glass.shine,
            Slider::Refraction => c.glass.refraction / 100.0,
        }
    }

    fn set(self, c: &mut Config, v: f32) {
        let v = v.clamp(0.0, 1.0);
        let whole = (v * 100.0).round() / 100.0;
        match self {
            Slider::Height => c.height = (MIN_HEIGHT + v * (MAX_HEIGHT - MIN_HEIGHT)).round(),
            Slider::Margin => c.margin = (v * MAX_MARGIN).round(),
            Slider::Fill => c.glass.fill = whole,
            Slider::Softness => c.glass.set_softness(whole),
            Slider::Shine => c.glass.shine = whole,
            Slider::Refraction => c.glass.refraction = whole * 100.0,
        }
    }

    fn text(self, c: &Config) -> String {
        match self {
            Slider::Height => format!("{:.0} px", c.height),
            Slider::Margin => format!("{:.0} px", c.margin),
            _ => format!("{:.0} %", self.get(c) * 100.0),
        }
    }

    /// Those that move every window on the screen wait until the pointer is released.
    fn waits(self) -> bool {
        matches!(self, Slider::Height | Slider::Margin)
    }

    /// One press of an arrow key.
    fn nudge(self) -> f32 {
        match self {
            Slider::Height => 1.0 / (MAX_HEIGHT - MIN_HEIGHT),
            Slider::Margin => 1.0 / MAX_MARGIN,
            _ => 0.05,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Open(Section),
    Flip(Switch),
    Choose(Choice),
    Slide(Slider),
    ResetGlass,
    Autostart,
    /// Where the settings are.
    Folder,
    Log,
    Quit,
    Close,
}

enum Row {
    Switch(&'static str, Switch),
    /// Its name, and whether it does anything now.
    Maybe(&'static str, Switch, bool),
    Options(&'static str, Vec<(&'static str, Choice)>),
    Tints(&'static str),
    Slider(&'static str, Slider),
    Button(&'static str, Act),
    Autostart,
    /// Two lines of text.
    Note(&'static str),
}

fn rows(s: Section, c: &Config) -> Vec<Row> {
    match s {
        Section::Bar => vec![
            Row::Options("Posición", vec![("Abajo", Choice::Edge(Edge::Bottom)), ("Arriba", Choice::Edge(Edge::Top))]),
            Row::Options(
                "Alineación",
                vec![
                    ("Izquierda", Choice::Align(Align::Left)),
                    ("Centro", Choice::Align(Align::Center)),
                    ("Derecha", Choice::Align(Align::Right)),
                ],
            ),
            Row::Slider("Tamaño", Slider::Height),
            Row::Slider("Distancia al borde", Slider::Margin),
            Row::Switch("Botón Inicio", Switch::StartButton),
            Row::Switch("Botón Buscar", Switch::SearchButton),
            Row::Switch("Ocultar la barra de Windows", Switch::HideTaskbar),
            Row::Maybe("Ocultar Cornisa automáticamente", Switch::AutoHide, c.hide_taskbar),
        ],
        Section::Glass => {
            let styles = vec![
                ("Líquido", Choice::Style(GlassStyle::Liquid)),
                ("Esmerilado", Choice::Style(GlassStyle::Frosted)),
                ("Casi opaco", Choice::Style(GlassStyle::Flat)),
            ];
            let mut all = vec![Row::Options("Estilo", styles), Row::Tints("Color")];
            // Only what changes something in that style.
            if c.glass.style != GlassStyle::Flat {
                all.push(Row::Slider("Cantidad de color", Slider::Fill));
                all.push(Row::Slider("Difuminado", Slider::Softness));
            }
            all.push(Row::Slider("Brillo de los bordes", Slider::Shine));
            if c.glass.style == GlassStyle::Liquid {
                all.push(Row::Slider("Refracción", Slider::Refraction));
            }
            all.push(Row::Button("Volver al cristal original", Act::ResetGlass));
            all
        }
        Section::Widgets => vec![
            Row::Switch("Música", Switch::Widget(Widget::Music)),
            Row::Switch("Procesador (CPU)", Switch::Widget(Widget::Cpu)),
            Row::Switch("Gráfica (GPU)", Switch::Widget(Widget::Gpu)),
            Row::Switch("Memoria (RAM)", Switch::Widget(Widget::Ram)),
            Row::Note("Para cambiar el orden, arrástralos en la barra."),
        ],
        Section::Menus => vec![
            Row::Switch("Inicio (tecla Windows)", Switch::WinKey),
            Row::Switch("Ajustes rápidos (Win + A)", Switch::Quick),
            Row::Switch("Notificaciones (Win + N)", Switch::Notices),
            Row::Switch("Herramientas (Win + X)", Switch::Tools),
            Row::Switch("Portapapeles (Win + V)", Switch::Clipboard),
            Row::Switch("Cambiar de ventana (Alt + Tab)", Switch::Switcher),
            Row::Switch("Teclas de volumen", Switch::Volume),
            Row::Switch("Apps de la barra (Win + 1, 2, 3…)", Switch::Numbers),
            Row::Note("Los que apagues vuelven a ser los de Windows."),
        ],
        Section::Screens => vec![
            Row::Switch("Una barra en cada pantalla", Switch::EveryScreen),
            Row::Switch("Solo las ventanas de su pantalla", Switch::OwnWindows),
        ],
        Section::General => vec![
            Row::Autostart,
            Row::Note("Ctrl + Alt + Mayús + R devuelve siempre la barra de Windows, aunque Cornisa esté colgada."),
            Row::Button("Abrir la carpeta de ajustes", Act::Folder),
            Row::Button("Ver el registro de errores", Act::Log),
            Row::Button("Salir de Cornisa", Act::Quit),
            Row::Note(concat!("Cornisa ", env!("CARGO_PKG_VERSION"))),
        ],
    }
}

pub struct Prefs {
    stage: Stage,
    cfg: Config,
    section: Section,
    /// With a single one, there is nothing to choose about them.
    screens: bool,
    /// The switches on show, which slide when they change.
    knobs: Vec<(Act, Spring)>,
    /// Does it open with Windows?
    start: bool,
    hits: Vec<(Rect, Act)>,
    hot: Option<Act>,
    pressed: Option<Act>,
    /// What the keyboard is on.
    focus: Option<Act>,
    /// Where the window was taken to be moved, px.
    grab: Option<(i32, i32)>,
}

impl Prefs {
    pub fn new(window: HWND, compositor: &Compositor, cfg: &Config, monitor: RECT, scale: f32, screens: bool) -> Result<Self> {
        let px = |v: f32| (v * scale).round() as i32;
        let (w, h) = (px(W + SHADOW * 2.0), px(H + SHADOW * 2.0));
        let left = (monitor.left + monitor.right - w) / 2;
        let top = ((monitor.top + monitor.bottom - h) / 2).max(monitor.top);
        let at = RECT { left, top, right: left + w, bottom: top + h };
        let stage = Stage::new(window, compositor, cfg, at, scale, 14.0)?;
        let mut p = Self {
            stage,
            cfg: cfg.clone(),
            section: Section::Bar,
            screens,
            knobs: Vec::new(),
            start: autostart::is_on(),
            hits: Vec::new(),
            hot: None,
            pressed: None,
            focus: None,
            grab: None,
        };
        p.render();
        p.stage.show();
        // Unlike the menus it stays open, so other windows may cover it.
        unsafe { SetWindowPos(window, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)? };
        Ok(p)
    }

    /// Match the switches to the settings: the new ones appear in place, the others slide.
    fn sync_knobs(&mut self) {
        let shown: Vec<(Act, bool)> = rows(self.section, &self.cfg)
            .iter()
            .filter_map(|r| match r {
                Row::Switch(_, s) | Row::Maybe(_, s, _) => Some((Act::Flip(*s), s.get(&self.cfg))),
                Row::Autostart => Some((Act::Autostart, self.start)),
                _ => None,
            })
            .collect();
        self.knobs.retain(|(k, _)| shown.iter().any(|(a, _)| a == k));
        for (a, on) in shown {
            let to = on as u8 as f32;
            match self.knobs.iter_mut().find(|(k, _)| *k == a) {
                Some((_, k)) => k.target = to,
                None => self.knobs.push((a, Spring::new(to, 620.0, 0.12))),
            }
        }
    }

    fn build(&self) -> (Vec<Piece>, Vec<(Rect, Act)>) {
        let (mut out, mut hits) = (Vec::new(), Vec::new());
        let lit = |a: Act| self.hot == Some(a);
        let text = |t: &str, f, at, a| Piece::Text(t.into(), f, at, Ink::White(a));
        let p = PANEL;

        out.push(text("Ajustes de Cornisa", Font::Title, Rect { x: p.x + 22.0, w: 300.0, h: HEADER, ..p }, 1.0));
        for (i, s) in Section::ALL.into_iter().filter(|s| *s != Section::Screens || self.screens).enumerate() {
            let at = Rect { x: p.x + 10.0, y: p.y + HEADER + 40.0 * i as f32, w: SIDE - 22.0, h: 36.0 };
            let open = s == self.section;
            if open || lit(Act::Open(s)) {
                out.push(Piece::Fill(at, 12.0, Ink::White(if open { 0.16 } else { 0.08 })));
            }
            let (name, glyph) = s.name();
            let a = if open { 1.0 } else { 0.75 };
            out.push(text(glyph, Font::Symbol, Rect { x: at.x + 8.0, w: 24.0, ..at }, a));
            out.push(text(name, Font::Row, Rect { x: at.x + 38.0, w: at.w - 40.0, ..at }, a));
            hits.push((at, Act::Open(s)));
        }

        let x = p.x + SIDE;
        for (i, row) in rows(self.section, &self.cfg).into_iter().enumerate() {
            let at = Rect { x, y: p.y + HEADER + STEP * i as f32, w: INNER, h: ROW };
            let label = Rect { x: x + 14.0, w: INNER - 28.0, ..at };
            let right = at.x + at.w;
            if !matches!(row, Row::Note(_) | Row::Button(..)) {
                out.push(Piece::Fill(at, 12.0, Ink::White(0.07)));
            }
            match row {
                Row::Switch(name, s) => self.switch(name, Act::Flip(s), true, at, &mut out, &mut hits),
                Row::Maybe(name, s, can) => self.switch(name, Act::Flip(s), can, at, &mut out, &mut hits),
                Row::Autostart => self.switch("Iniciar con Windows", Act::Autostart, true, at, &mut out, &mut hits),
                Row::Options(name, all) => {
                    out.push(text(name, Font::Row, label, 0.95));
                    let w = OPTION * all.len() as f32;
                    let well = Rect { x: right - 8.0 - w, y: at.y + 7.0, w, h: 30.0 };
                    out.push(Piece::Fill(well, 15.0, Ink::White(0.08)));
                    for (i, (name, c)) in all.into_iter().enumerate() {
                        let o = Rect { x: well.x + OPTION * i as f32, w: OPTION, ..well };
                        let on = c.chosen(&self.cfg);
                        if on || lit(Act::Choose(c)) {
                            out.push(Piece::Fill(o, 15.0, Ink::White(if on { 0.24 } else { 0.08 })));
                        }
                        out.push(text(name, Font::Day, o, if on { 1.0 } else { 0.7 }));
                        hits.push((o, Act::Choose(c)));
                    }
                }
                Row::Tints(name) => {
                    out.push(text(name, Font::Row, label, 0.95));
                    for (i, t) in TINTS.into_iter().enumerate() {
                        let c = Choice::Tint(t);
                        let o = Rect { x: right - 10.0 - 32.0 * (TINTS.len() - i) as f32, y: at.y + 6.0, w: 32.0, h: 32.0 };
                        let (r, g, b) = Glass { tint: t.into(), ..Glass::default() }.rgb();
                        out.push(Piece::Fill(o.inset(6.0), 10.0, Ink::Colour(r, g, b)));
                        let ring = if c.chosen(&self.cfg) { 0.95 } else if lit(Act::Choose(c)) { 0.5 } else { 0.0 };
                        if ring > 0.0 {
                            out.push(Piece::Edge(o.inset(2.5), 13.5, Ink::White(ring)));
                        } else {
                            out.push(Piece::Edge(o.inset(6.0), 10.0, Ink::White(0.2)));
                        }
                        hits.push((o, Act::Choose(c)));
                    }
                }
                Row::Slider(name, s) => {
                    out.push(text(name, Font::Row, label, 0.95));
                    out.push(text(&s.text(&self.cfg), Font::Day, Rect { x: right - 62.0, w: 56.0, ..at }, 0.7));
                    let track = Rect { x: right - 66.0 - TRACK, y: at.y + 20.0, w: TRACK, h: 4.0 };
                    let v = s.get(&self.cfg).clamp(0.0, 1.0);
                    out.push(Piece::Fill(track, 2.0, Ink::White(0.2)));
                    out.push(Piece::Fill(Rect { w: TRACK * v, ..track }, 2.0, Ink::White(0.95)));
                    let big = if lit(Act::Slide(s)) || self.pressed == Some(Act::Slide(s)) { 8.0 } else { 7.0 };
                    let (cx, cy) = (track.x + TRACK * v, track.y + 2.0);
                    out.push(Piece::Fill(Rect { x: cx - big, y: cy - big, w: big * 2.0, h: big * 2.0 }, big, Ink::White(1.0)));
                    hits.push((Rect { x: track.x - 10.0, y: at.y, w: TRACK + 20.0, h: ROW }, Act::Slide(s)));
                }
                Row::Button(name, a) => {
                    let b = Rect { y: at.y + 4.0, h: 36.0, ..at };
                    out.push(Piece::Fill(b, 12.0, Ink::White(if lit(a) { 0.2 } else { 0.12 })));
                    out.push(text(name, Font::Day, b, 1.0));
                    hits.push((b, a));
                }
                Row::Note(t) => {
                    out.push(text(t, Font::Body, Rect { y: at.y + 6.0, h: 38.0, ..label }, 0.6));
                }
            }
        }

        let close = Rect { x: p.x + W - 44.0, y: p.y + 12.0, w: 32.0, h: 32.0 };
        if lit(Act::Close) {
            out.push(Piece::Fill(close, 16.0, Ink::Red));
        }
        out.push(text("\u{e711}", Font::Glyph, close, 0.95));
        hits.push((close, Act::Close));
        if let Some((at, _)) = hits.iter().find(|(_, a)| Some(*a) == self.focus) {
            out.push(Piece::Edge(*at, (at.h / 2.0).min(12.0), Ink::White(0.8)));
        }
        (out, hits)
    }

    fn switch(&self, name: &str, a: Act, can: bool, at: Rect, out: &mut Vec<Piece>, hits: &mut Vec<(Rect, Act)>) {
        let dim = if can { 1.0 } else { 0.35 };
        if can {
            if self.hot == Some(a) {
                out.push(Piece::Fill(at, 12.0, Ink::White(0.06)));
            }
            hits.push((at, a));
        }
        let label = Rect { x: at.x + 14.0, w: at.w - 80.0, ..at };
        out.push(Piece::Text(name.into(), Font::Row, label, Ink::White(0.95 * dim)));
        let t = self.knobs.iter().find(|(k, _)| *k == a).map_or(0.0, |(_, k)| k.value);
        let track = Rect { x: at.x + at.w - 54.0, y: at.y + 11.0, w: 40.0, h: 22.0 };
        out.push(Piece::Fill(track, 11.0, Ink::White((0.18 + 0.77 * t.clamp(0.0, 1.0)) * dim)));
        let knob = Rect { x: track.x + 3.0 + 18.0 * t, y: track.y + 3.0, w: 16.0, h: 16.0 };
        out.push(Piece::Fill(knob, 8.0, if t > 0.5 { Ink::Dark } else { Ink::White(0.9 * dim) }));
    }

    fn hit(&self, x: f32, y: f32) -> Option<Act> {
        self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, a)| *a)
    }

    /// Change the settings everywhere. `last`: the user has finished with it, so it is also saved.
    fn change(&mut self, last: bool, f: impl FnOnce(&mut Config)) {
        f(&mut self.cfg);
        self.stage.renderer.set_glass(&self.cfg.glass);
        self.sync_knobs();
        push(0, Event::Config(self.stage.window.0 as isize, Box::new(self.cfg.clone())));
        if last {
            if let Err(e) = self.cfg.save() {
                cornisa_config::note!("cornisa: settings not saved: {e}");
            }
        }
    }

    fn slide(&mut self, s: Slider, x: f32) {
        let Some((r, _)) = self.hits.iter().find(|(_, a)| *a == Act::Slide(s)) else { return };
        let v = (x - r.x - 10.0) / TRACK;
        if s.waits() {
            s.set(&mut self.cfg, v);
        } else {
            self.change(false, |c| s.set(c, v));
        }
    }

    fn act(&mut self, a: Act) {
        match a {
            Act::Open(s) => {
                self.section = s;
                self.knobs.clear();
            }
            Act::Flip(s) => self.change(true, |c| s.flip(c)),
            Act::Choose(o) => self.change(true, |c| o.choose(c)),
            Act::ResetGlass => self.change(true, |c| c.glass = Glass::default()),
            Act::Autostart => {
                let me = std::env::current_exe().ok().filter(|_| !self.start);
                if let Err(e) = autostart::set(me.as_deref()) {
                    cornisa_config::note!("cornisa: startup not changed: {e}");
                }
                self.start = autostart::is_on();
            }
            Act::Close => self.stage.close(true),
            Act::Folder | Act::Log => {
                let at = Config::folder().map(|f| if a == Act::Log { f.join(cornisa_config::LOG) } else { f });
                if let Some(at) = at {
                    apps::launch(&at.to_string_lossy());
                }
            }
            Act::Quit => unsafe { PostQuitMessage(0) },
            Act::Slide(_) => {}
        }
    }

    fn key(&mut self, key: VIRTUAL_KEY) {
        let back = key == VK_UP || key == VK_LEFT || (key == VK_TAB && unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0);
        match (key, self.focus) {
            (VK_ESCAPE, _) => self.stage.close(true),
            (VK_LEFT | VK_RIGHT, Some(Act::Slide(s))) => {
                let by = if back { -s.nudge() } else { s.nudge() };
                self.change(true, |c| s.set(c, s.get(c) + by));
            }
            (VK_TAB | VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT, _) => {
                let n = self.hits.len();
                let now = self.hits.iter().position(|(_, a)| Some(*a) == self.focus);
                let next = match now {
                    Some(i) => (i + if back { n - 1 } else { 1 }) % n,
                    None if back => n - 1,
                    None => 0,
                };
                self.focus = Some(self.hits[next].1);
            }
            (VK_RETURN | VK_SPACE, Some(a)) => self.act(a),
            _ => {}
        }
    }

    /// The pointer was released, or something took it away.
    fn release(&mut self) {
        self.grab = None;
        if let Some(Act::Slide(_)) = self.pressed.take() {
            self.change(true, |_| {});
        }
        self.stage.dirty = true;
    }
}

impl Pane for Prefs {
    fn chord(&self) -> Option<Chord> {
        None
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
        let (k, window) = (self.stage.scale, self.stage.window);
        let cursor = || {
            let mut p = POINT::default();
            unsafe { _ = GetCursorPos(&mut p) };
            p
        };
        match e {
            Event::Move(x, y) => {
                if let Some((dx, dy)) = self.grab {
                    let p = cursor();
                    let f = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
                    unsafe { _ = SetWindowPos(window, None, p.x - dx, p.y - dy, 0, 0, f) };
                    return;
                }
                if let Some(Act::Slide(s)) = self.pressed {
                    self.slide(s, x / k);
                }
                self.hot = self.hit(x / k, y / k);
                // To know when it leaves.
                let mut t = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: window,
                    ..Default::default()
                };
                unsafe { _ = TrackMouseEvent(&mut t) };
            }
            Event::Leave => self.hot = None,
            Event::Down(x, y) => {
                unsafe {
                    // Our windows are not activated by a click on their own.
                    let _ = SetForegroundWindow(window);
                    let _ = SetFocus(Some(window));
                    SetCapture(window);
                }
                self.focus = None;
                self.pressed = self.hit(x / k, y / k);
                match self.pressed {
                    Some(Act::Slide(s)) => self.slide(s, x / k),
                    None if y / k < PANEL.y + HEADER => {
                        let (p, mut r) = (cursor(), RECT::default());
                        unsafe { _ = GetWindowRect(window, &mut r) };
                        self.grab = Some((p.x - r.left, p.y - r.top));
                    }
                    _ => {}
                }
            }
            Event::Up(x, y) => {
                let (from, to) = (self.pressed, self.hit(x / k, y / k));
                self.release();
                unsafe { _ = ReleaseCapture() };
                if let Some(a) = from.filter(|_| from == to) {
                    self.act(a);
                }
            }
            Event::CaptureLost => self.release(),
            Event::Key(key) => self.key(VIRTUAL_KEY(key)),
            // Changed from the bar's own menu, or by dragging something on it.
            Event::Config(from, cfg) if from != window.0 as isize => {
                self.cfg = *cfg;
                self.stage.renderer.set_glass(&self.cfg.glass);
            }
            _ => return,
        }
        self.stage.dirty = true;
    }

    fn step(&mut self, dt: f32) -> bool {
        let sliding = self.knobs.iter_mut().fold(false, |m, (_, k)| k.step(dt, 0.004) | m);
        self.stage.open.step(dt, 0.004) | sliding
    }

    fn render(&mut self) {
        self.sync_knobs();
        // One that has just been told to slide needs the next frames.
        self.stage.moving |= self.knobs.iter().any(|(_, k)| k.value != k.target);
        let (pieces, hits) = self.build();
        self.hits = hits;
        self.stage.draw(PANEL, &pieces);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_section_fits_in_the_panel() {
        for style in [GlassStyle::Liquid, GlassStyle::Frosted, GlassStyle::Flat] {
            let c = Config { glass: Glass { style, ..Glass::default() }, ..Config::default() };
            for s in Section::ALL {
                assert!(HEADER + STEP * rows(s, &c).len() as f32 - 5.0 + PAD <= H, "{s:?}");
            }
        }
    }

    #[test]
    fn switches_go_and_come_back() {
        for s in Section::ALL {
            for row in rows(s, &Config::default()) {
                if let Row::Switch(_, s) | Row::Maybe(_, s, _) = row {
                    let mut c = Config::default();
                    s.flip(&mut c);
                    assert_ne!(s.get(&c), s.get(&Config::default()), "{s:?}");
                    assert_ne!(c, Config::default(), "{s:?}");
                    s.flip(&mut c);
                    assert_eq!(s.get(&c), s.get(&Config::default()), "{s:?}");
                }
            }
        }
    }

    #[test]
    fn sliders_reach_both_ends_and_stay_inside() {
        use Slider::*;
        for s in [Height, Margin, Fill, Softness, Shine, Refraction] {
            for (to, want) in [(-3.0, 0.0), (0.5, 0.5), (9.0, 1.0)] {
                let mut c = Config::default();
                s.set(&mut c, to);
                assert!((s.get(&c) - want).abs() < 0.001, "{s:?} {to}");
                assert_eq!(Config::parse(&c.to_text()).unwrap(), c, "{s:?}: the file would be read differently");
            }
            let mut c = Config::default();
            s.set(&mut c, 0.5);
            let before = s.get(&c);
            s.set(&mut c, before + s.nudge());
            assert!(s.get(&c) > before, "{s:?}");
        }
    }

    #[test]
    fn the_default_colour_is_one_of_those_offered() {
        assert!(Choice::Tint(TINTS[0]).chosen(&Config::default()));
    }
}
