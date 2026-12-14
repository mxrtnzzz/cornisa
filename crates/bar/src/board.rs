//! Two lists that open next to the bar: notifications (with the calendar below) and what was copied.

use crate::app::{Event, WM_START_DATA};
use crate::calendar::{Month, ROWS};
use crate::motion::Spring;
use crate::pane::{Pane, Stage};
use crate::render::{Font, Ink, Piece, Rect, SHADOW};
use crate::start_menu::Place;
use cornisa_config::Config;
use cornisa_shell::clipboard::{Clip, History, Reader};
use cornisa_shell::notices::{self, Notice};
use cornisa_shell::win_key::{self, Chord};
use cornisa_shell::windows_list::hwnd;
use cornisa_shell::{apps, icons, Pixels};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use windows::core::Result;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, PostMessageW};
use windows::UI::Composition::Compositor;

const W: f32 = 392.0;
const MAX_H: f32 = 760.0;
const PAD: f32 = 16.0;
const HEADER: f32 = 56.0;
const INNER: f32 = W - PAD * 2.0;
const DAY_H: f32 = 32.0;
const CALENDAR: f32 = 44.0 + 24.0 + DAY_H * ROWS as f32 + 12.0;
/// Notifications of an application before "show the rest".
const FEW: usize = 2;

enum Ask {
    Load,
    Forget(Vec<u32>),
    Remove(String),
    Choose(String),
    Clear,
}

enum Reply {
    Notices(Option<Vec<Notice>>),
    Icon(String, Option<Pixels>),
    History(History),
    /// The clip is on the clipboard.
    Ready,
}

#[derive(Clone, Debug, PartialEq)]
enum Act {
    /// By position in the list.
    Open(usize),
    Remove(usize),
    /// Every notification of an application.
    RemoveAll(String),
    Expand(String),
    Clear,
    Month(i32),
    Use(usize),
    Settings(&'static str),
}

enum Contents {
    /// Not answered yet.
    Waiting,
    /// Cannot be shown: why, and the Windows settings page that changes it.
    Refused(&'static str, &'static str),
    Notices(Vec<Notice>),
    Clips(Vec<Clip>),
}

pub struct Board {
    stage: Stage,
    chord: Chord,
    /// Tallest the panel can be, and the edge it grows from, logical pixels.
    room: f32,
    from_top: bool,
    height: Spring,
    contents: Contents,
    month: Option<Month>,
    expanded: Vec<String>,
    scroll: Spring,
    contents_h: f32,
    hits: Vec<(Rect, Act)>,
    hot: Option<Act>,
    chosen: usize,
    icons: HashMap<String, Option<ID2D1Bitmap1>>,
    /// Pictures that were copied, by clip.
    pictures: HashMap<String, ID2D1Bitmap1>,
    ask: Sender<Ask>,
    replies: Receiver<Reply>,
}

fn worker(window: isize, clips: bool, icon_px: u32) -> (Sender<Ask>, Receiver<Reply>) {
    let (ask, asked) = channel::<Ask>();
    let (answer, replies) = channel();
    std::thread::spawn(move || {
        unsafe { _ = CoInitializeEx(None, if clips { COINIT_APARTMENTTHREADED } else { COINIT_MULTITHREADED }) };
        let say = |r: Reply| {
            let _ = answer.send(r);
            unsafe { _ = PostMessageW(Some(hwnd(window)), WM_START_DATA, WPARAM(0), LPARAM(0)) };
        };
        let mut reader = Reader::default();
        while let Ok(a) = asked.recv() {
            match a {
                Ask::Load if clips => say(Reply::History(reader.read())),
                Ask::Load => {
                    let list = notices::list();
                    let mut targets: Vec<String> = list.iter().flatten().map(|n| n.target.clone()).collect();
                    say(Reply::Notices(list));
                    targets.sort();
                    targets.dedup();
                    for t in targets {
                        let icon = icons::load(Some(&t), None, icon_px);
                        say(Reply::Icon(t, icon));
                    }
                }
                Ask::Forget(ids) => notices::remove(&ids),
                Ask::Remove(id) => reader.remove(&id),
                Ask::Clear => reader.clear(),
                Ask::Choose(id) => {
                    if reader.choose(&id) {
                        say(Reply::Ready);
                    }
                }
            }
        }
    });
    (ask, replies)
}

impl Board {
    /// `chord`: `Notices` or `Clipboard`.
    pub fn new(window: HWND, compositor: &Compositor, cfg: &Config, p: Place, chord: Chord) -> Result<Self> {
        let px = |v: f32| (v * p.scale).round() as i32;
        let room = if p.top { p.monitor.bottom - p.edge } else { p.edge - p.monitor.top } as f32 / p.scale;
        let room = (room - 24.0).clamp(300.0, MAX_H);
        let (ww, wh) = (px(W + SHADOW * 2.0), px(room + SHADOW * 2.0));
        let left = (p.centre - ww / 2).clamp(p.monitor.left, (p.monitor.right - ww).max(p.monitor.left));
        let gap = px(10.0 - SHADOW);
        let top = if p.top { p.edge + gap } else { p.edge - gap - wh };
        let at = RECT { left, top, right: left + ww, bottom: top + wh };
        let stage = Stage::new(window, compositor, cfg, at, p.scale, if p.top { -16.0 } else { 16.0 })?;
        let notices = chord == Chord::Notices;
        let (ask, replies) = worker(window.0 as isize, !notices, (18.0 * p.scale).round() as u32 * 2);
        let mut b = Self {
            stage,
            chord,
            room,
            from_top: p.top,
            height: Spring::new(0.0, 520.0, 0.08),
            contents: Contents::Waiting,
            month: notices.then(Month::current),
            expanded: Vec::new(),
            scroll: Spring::new(0.0, 380.0, 0.0),
            contents_h: 0.0,
            hits: Vec::new(),
            hot: None,
            chosen: 0,
            icons: HashMap::new(),
            pictures: HashMap::new(),
            ask,
            replies,
        };
        b.render();
        b.height.snap(b.height.target);
        b.render();
        b.stage.show();
        // Windows only tells about the clipboard to the window in front.
        let _ = b.ask.send(Ask::Load);
        Ok(b)
    }

    fn footer(&self) -> f32 {
        if self.month.is_some() { CALENDAR } else { 8.0 }
    }

    fn panel(&self) -> Rect {
        let h = self.height.value;
        Rect { x: SHADOW, y: if self.from_top { SHADOW } else { SHADOW + self.room - h }, w: W, h }
    }

    fn view(&self) -> Rect {
        let p = self.panel();
        Rect { y: p.y + HEADER, h: (p.h - HEADER - self.footer()).max(0.0), ..p }
    }

    fn count(&self) -> usize {
        match &self.contents {
            Contents::Notices(n) => n.len(),
            Contents::Clips(c) => c.len(),
            _ => 0,
        }
    }

    fn max_scroll(&self) -> f32 {
        (self.contents_h - (self.height.target - HEADER - self.footer())).max(0.0)
    }

    fn hit(&self, x: f32, y: f32) -> Option<Act> {
        self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, a)| a.clone())
    }

    /// Put everything in its place: what to draw, what can be clicked, and how tall the list is.
    fn build(&self) -> (Vec<Piece>, Vec<(Rect, Act)>, f32) {
        let (mut out, mut hits) = (Vec::new(), Vec::new());
        let (panel, view) = (self.panel(), self.view());
        let lit = |a: &Act| self.hot.as_ref() == Some(a);
        let x = panel.x + PAD;

        let mut y = view.y - self.scroll.value;
        let top = y;
        out.push(Piece::Clip(view));
        match &self.contents {
            Contents::Waiting => {}
            Contents::Refused(why, page) => {
                let at = Rect { x, y: y + 4.0, w: INNER, h: 56.0 };
                out.push(Piece::Text((*why).into(), Font::Body, Rect { x: x + 6.0, w: INNER - 12.0, ..at }, Ink::White(0.75)));
                let b = Rect { x, y: y + 66.0, w: INNER, h: 36.0 };
                let a = Act::Settings(page);
                out.push(Piece::Fill(b, 12.0, Ink::White(if lit(&a) { 0.2 } else { 0.12 })));
                out.push(Piece::Text("Abrir los ajustes de Windows".into(), Font::Day, b, Ink::White(1.0)));
                hits.push((b, a));
                y += 112.0;
            }
            Contents::Notices(list) if !list.is_empty() => y = self.build_notices(list, x, y, &mut out, &mut hits),
            Contents::Clips(list) if !list.is_empty() => y = self.build_clips(list, x, y, &mut out, &mut hits),
            _ => {
                let text = if self.month.is_some() { "No tienes notificaciones" } else { "Todavía no has copiado nada" };
                out.push(Piece::Text(text.into(), Font::Day, Rect { x, y, w: INNER, h: 52.0 }, Ink::White(0.55)));
                y += 56.0;
            }
        }
        out.push(Piece::Unclip);
        // What is scrolled out of sight cannot be clicked.
        hits.retain_mut(|(r, _)| {
            let (a, b) = (r.y.max(view.y), (r.y + r.h).min(view.y + view.h));
            (r.y, r.h) = (a, b - a);
            r.h > 0.0
        });
        let contents = y - top;

        let max = (contents - view.h).max(0.0);
        if max > 1.0 && view.h > 60.0 {
            let h = (view.h * view.h / contents).max(36.0);
            let at = (self.scroll.value / max).clamp(0.0, 1.0);
            out.push(Piece::Fill(Rect { x: panel.x + W - 9.0, y: view.y + (view.h - h) * at, w: 4.0, h }, 2.0, Ink::White(0.3)));
        }

        let title = if self.month.is_some() { "Notificaciones" } else { "Portapapeles" };
        out.push(Piece::Text(title.into(), Font::Title, Rect { x: x + 4.0, y: panel.y, w: 200.0, h: HEADER }, Ink::White(1.0)));
        if self.count() > 0 {
            let b = Rect { x: panel.x + W - PAD - 92.0, y: panel.y + 13.0, w: 92.0, h: 30.0 };
            out.push(Piece::Fill(b, 15.0, Ink::White(if lit(&Act::Clear) { 0.2 } else { 0.1 })));
            out.push(Piece::Text("Borrar todo".into(), Font::Day, b, Ink::White(0.95)));
            hits.push((b, Act::Clear));
        }
        if let Some(m) = &self.month {
            self.build_calendar(m, &mut out, &mut hits);
        }
        (out, hits, contents)
    }

    fn cross(&self, at: Rect, act: Act, out: &mut Vec<Piece>, hits: &mut Vec<(Rect, Act)>) {
        let r = Rect { x: at.x + at.w - 30.0, y: at.y + 6.0, w: 24.0, h: 24.0 };
        if self.hot.as_ref() == Some(&act) {
            out.push(Piece::Fill(r, 12.0, Ink::White(0.2)));
        }
        out.push(Piece::Text("\u{e711}".into(), Font::Glyph, r, Ink::White(0.9)));
        hits.push((r, act));
    }

    fn build_notices(&self, list: &[Notice], x: f32, mut y: f32, out: &mut Vec<Piece>, hits: &mut Vec<(Rect, Act)>) -> f32 {
        let now = notices::now();
        // By application; the one with the newest first.
        let mut groups: Vec<(&Notice, Vec<usize>)> = Vec::new();
        for (i, n) in list.iter().enumerate() {
            match groups.iter_mut().find(|(g, _)| g.target == n.target) {
                Some((_, all)) => all.push(i),
                None => groups.push((n, vec![i])),
            }
        }
        for (g, all) in groups {
            let head = Rect { x, y, w: INNER, h: 34.0 };
            let icon = Rect { x: x + 6.0, y: y + 8.0, w: 18.0, h: 18.0 };
            if let Some(Some(b)) = self.icons.get(&g.target) {
                out.push(Piece::Icon(b.clone(), icon));
            }
            out.push(Piece::Text(g.app.clone(), Font::Small, Rect { x: x + 32.0, w: INNER - 70.0, ..head }, Ink::White(0.75)));
            self.cross(Rect { y: y - 1.0, ..head }, Act::RemoveAll(g.target.clone()), out, hits);
            y += head.h;

            let open = self.expanded.contains(&g.target);
            // Hiding a single one would take as much room as showing it.
            let shown = if open || all.len() <= FEW + 1 { all.len() } else { FEW };
            for &i in &all[..shown] {
                let n = &list[i];
                let body = if n.text.is_empty() {
                    0.0
                } else {
                    self.stage.renderer.body_height(&n.text, INNER - 28.0, 51.0)
                };
                let at = Rect { x, y, w: INNER, h: 36.0 + body + if body > 0.0 { 6.0 } else { 0.0 } };
                let hot = matches!(&self.hot, Some(Act::Open(h) | Act::Remove(h)) if *h == i);
                out.push(Piece::Fill(at, 12.0, Ink::White(if hot { 0.14 } else { 0.07 })));
                hits.push((at, Act::Open(i)));
                let line = Rect { x: x + 14.0, y: y + 8.0, w: INNER - 28.0 - 78.0, h: 20.0 };
                out.push(Piece::Text(n.title.clone(), Font::Strong, line, Ink::White(0.97)));
                if hot {
                    self.cross(at, Act::Remove(i), out, hits);
                } else {
                    let when = Rect { x: x + INNER - 84.0, w: 76.0, ..line };
                    out.push(Piece::Text(notices::ago(n.when, now), Font::Day, when, Ink::White(0.5)));
                }
                if body > 0.0 {
                    let text = Rect { x: x + 14.0, y: y + 30.0, w: INNER - 28.0, h: body + 1.0 };
                    out.push(Piece::Text(n.text.clone(), Font::Body, text, Ink::White(0.72)));
                }
                y += at.h + 6.0;
            }
            if all.len() > FEW + 1 {
                let a = Act::Expand(g.target.clone());
                let at = Rect { x, y, w: INNER, h: 28.0 };
                let text = if open { "Ver menos".to_owned() } else { format!("Ver {} más", all.len() - shown) };
                let ink = if self.hot.as_ref() == Some(&a) { 1.0 } else { 0.65 };
                out.push(Piece::Text(text, Font::Day, at, Ink::White(ink)));
                hits.push((at, a));
                y += 30.0;
            }
            y += 4.0;
        }
        y
    }

    fn build_clips(&self, list: &[Clip], x: f32, mut y: f32, out: &mut Vec<Piece>, hits: &mut Vec<(Rect, Act)>) -> f32 {
        let now = notices::now();
        for (i, c) in list.iter().enumerate() {
            let picture = self.pictures.get(&c.id());
            let (text, body) = match picture {
                Some(_) => (String::new(), 120.0),
                None => {
                    let text = preview(&c.text);
                    let h = self.stage.renderer.body_height(&text, INNER - 54.0, 68.0);
                    (text, h)
                }
            };
            let at = Rect { x, y, w: INNER, h: body + 40.0 };
            let hot = matches!(&self.hot, Some(Act::Use(h) | Act::Remove(h)) if *h == i);
            out.push(Piece::Fill(at, 12.0, Ink::White(if hot { 0.14 } else { 0.07 })));
            if i == self.chosen {
                out.push(Piece::Edge(at, 12.0, Ink::White(0.45)));
            }
            hits.push((at, Act::Use(i)));
            if let Some(b) = picture {
                let s = unsafe { b.GetPixelSize() };
                let k = ((INNER - 54.0) / s.width as f32).min(body / s.height as f32).min(1.0);
                let (w, h) = (s.width as f32 * k, s.height as f32 * k);
                out.push(Piece::Picture(b.clone(), Rect { x: x + 14.0, y: y + 12.0 + (body - h) / 2.0, w, h }, 6.0));
            } else {
                let r = Rect { x: x + 14.0, y: y + 11.0, w: INNER - 54.0, h: body + 1.0 };
                out.push(Piece::Text(text, Font::Body, r, Ink::White(0.97)));
            }
            let when = Rect { x: x + 14.0, y: at.y + at.h - 25.0, w: 160.0, h: 18.0 };
            out.push(Piece::Text(notices::ago(c.when, now), Font::Small, when, Ink::White(0.5)));
            if hot || i == self.chosen {
                self.cross(at, Act::Remove(i), out, hits);
            }
            y += at.h + 6.0;
        }
        y + 4.0
    }

    fn build_calendar(&self, m: &Month, out: &mut Vec<Piece>, hits: &mut Vec<(Rect, Act)>) {
        let p = self.panel();
        let (x, top) = (p.x + PAD, p.y + p.h - CALENDAR);
        out.push(Piece::Fill(Rect { x: p.x + 1.0, y: top, w: p.w - 2.0, h: 1.0 }, 0.0, Ink::White(0.12)));
        let head = Rect { x: x + 4.0, y: top + 6.0, w: 220.0, h: 36.0 };
        out.push(Piece::Text(m.title.clone(), Font::Title, head, Ink::White(0.97)));
        hits.push((head, Act::Month(0)));
        for (i, (by, glyph)) in [(-1, "\u{e70e}"), (1, "\u{e70d}")].into_iter().enumerate() {
            let r = Rect { x: p.x + W - PAD - 66.0 + 34.0 * i as f32, y: top + 8.0, w: 32.0, h: 32.0 };
            if self.hot == Some(Act::Month(by)) {
                out.push(Piece::Fill(r, 16.0, Ink::White(0.15)));
            }
            out.push(Piece::Text(glyph.into(), Font::Glyph, r, Ink::White(0.9)));
            hits.push((r, Act::Month(by)));
        }
        let w = INNER / 7.0;
        for (i, n) in m.names.iter().enumerate() {
            let at = Rect { x: x + w * i as f32, y: top + 44.0, w, h: 24.0 };
            out.push(Piece::Text(n.clone(), Font::Day, at, Ink::White(0.5)));
        }
        for i in 0..7 * ROWS {
            let day = m.day(i);
            let at = Rect { x: x + w * (i % 7) as f32, y: top + 68.0 + DAY_H * (i / 7) as f32, w, h: DAY_H };
            let mut ink = Ink::White(if day.inside { 0.95 } else { 0.32 });
            if day.today {
                let d = Rect { x: at.x + (w - 29.0) / 2.0, y: at.y + (DAY_H - 29.0) / 2.0, w: 29.0, h: 29.0 };
                out.push(Piece::Fill(d, 14.5, Ink::White(0.95)));
                ink = Ink::Dark;
            }
            out.push(Piece::Text(day.number.to_string(), Font::Day, at, ink));
        }
    }

    fn act(&mut self, a: Act) {
        match (a, &mut self.contents) {
            (Act::Open(i), Contents::Notices(n)) => {
                let n = n.remove(i);
                apps::launch(&n.target);
                let _ = self.ask.send(Ask::Forget(vec![n.id]));
                return self.stage.close(false);
            }
            (Act::Remove(i), Contents::Notices(n)) => {
                let _ = self.ask.send(Ask::Forget(vec![n.remove(i).id]));
            }
            (Act::RemoveAll(t), Contents::Notices(n)) => {
                let ids = n.iter().filter(|n| n.target == t).map(|n| n.id).collect();
                n.retain(|n| n.target != t);
                let _ = self.ask.send(Ask::Forget(ids));
            }
            (Act::Clear, Contents::Notices(n)) => {
                let _ = self.ask.send(Ask::Forget(n.drain(..).map(|n| n.id).collect()));
            }
            (Act::Expand(t), _) => match self.expanded.iter().position(|e| *e == t) {
                Some(i) => _ = self.expanded.remove(i),
                None => self.expanded.push(t),
            },
            (Act::Month(by), _) => {
                self.month = self.month.as_ref().map(|m| if by == 0 { Month::current() } else { m.moved(by) });
            }
            (Act::Use(i), Contents::Clips(c)) => _ = self.ask.send(Ask::Choose(c[i].id())),
            (Act::Remove(i), Contents::Clips(c)) => {
                let _ = self.ask.send(Ask::Remove(c.remove(i).id()));
                self.chosen = self.chosen.min(c.len().saturating_sub(1));
            }
            (Act::Clear, Contents::Clips(_)) => {
                let _ = self.ask.send(Ask::Clear);
                // Those pinned in Windows stay.
                let _ = self.ask.send(Ask::Load);
            }
            (Act::Settings(page), _) => {
                apps::launch(page);
                return self.stage.close(false);
            }
            _ => {}
        }
        self.hot = None;
        self.stage.dirty = true;
    }

    fn key(&mut self, key: VIRTUAL_KEY) {
        let clips = matches!(self.contents, Contents::Clips(_)) && self.count() > 0;
        match key {
            VK_ESCAPE => return self.stage.close(true),
            VK_DOWN | VK_UP if clips => {
                let n = self.count();
                self.chosen = if key == VK_DOWN { (self.chosen + 1).min(n - 1) } else { self.chosen.saturating_sub(1) };
                // Bring it into view.
                let v = self.view();
                let whole = self.build_places();
                if let Some(r) = whole.get(self.chosen) {
                    let t = self.scroll.target.clamp((r.y + r.h + 8.0 - v.h).min(r.y), r.y);
                    self.scroll.target = t.clamp(0.0, self.max_scroll());
                }
            }
            VK_RETURN if clips => return self.act(Act::Use(self.chosen)),
            VK_DELETE if clips => return self.act(Act::Remove(self.chosen)),
            VK_DOWN | VK_NEXT => self.scroll_by(80.0),
            VK_UP | VK_PRIOR => self.scroll_by(-80.0),
            _ => return,
        }
        self.stage.dirty = true;
    }

    /// Where each clip is in the list, from its top.
    fn build_places(&self) -> Vec<Rect> {
        let Contents::Clips(list) = &self.contents else { return Vec::new() };
        let mut hits = Vec::new();
        self.build_clips(list, 0.0, 0.0, &mut Vec::new(), &mut hits);
        hits.into_iter().filter(|(_, a)| matches!(a, Act::Use(_))).map(|(r, _)| r).collect()
    }

    fn scroll_by(&mut self, d: f32) {
        self.scroll.target = (self.scroll.target + d).clamp(0.0, self.max_scroll());
        self.stage.dirty = true;
    }

    fn take_replies(&mut self) {
        while let Ok(r) = self.replies.try_recv() {
            match r {
                Reply::Notices(list) => {
                    self.contents = list.map(Contents::Notices).unwrap_or(Contents::Refused(
                        "Windows no deja que Cornisa lea las notificaciones. Se permite en Privacidad y seguridad › Notificaciones.",
                        "ms-settings:privacy-notifications",
                    ));
                }
                Reply::Icon(t, p) => {
                    let b = p.and_then(|p| self.stage.renderer.bitmap(&p).ok());
                    self.icons.insert(t, b);
                }
                Reply::History(History::Off) => {
                    self.contents = Contents::Refused(
                        "El historial del portapapeles está desactivado. Al activarlo, Windows recuerda lo último que copias.",
                        "ms-settings:clipboard",
                    );
                }
                Reply::History(History::Unavailable) => {
                    self.contents = Contents::Refused(
                        "Windows no ha respondido. Cierra este panel y ábrelo otra vez.",
                        "ms-settings:clipboard",
                    );
                }
                Reply::History(History::Clips(mut list)) => {
                    self.pictures.clear();
                    for c in &mut list {
                        if let Some(b) = c.image.take().and_then(|p| self.stage.renderer.bitmap(&p).ok()) {
                            self.pictures.insert(c.id(), b);
                        }
                    }
                    self.chosen = 0;
                    self.contents = Contents::Clips(list);
                }
                Reply::Ready => {
                    let target = self.stage.before;
                    self.stage.close(true);
                    std::thread::spawn(move || {
                        // The other window needs a moment to have the keyboard back.
                        std::thread::sleep(std::time::Duration::from_millis(90));
                        if unsafe { GetForegroundWindow() }.0 as isize == target {
                            win_key::paste();
                        }
                    });
                }
            }
        }
        self.stage.dirty = true;
    }
}

/// The start of a copied text, without its empty lines and indentation.
fn preview(t: &str) -> String {
    let lines: Vec<&str> = t.lines().map(str::trim).filter(|l| !l.is_empty()).take(4).collect();
    let text: String = lines.join("\n").chars().take(400).collect();
    if text.is_empty() { "(otro contenido)".into() } else { text }
}

impl Pane for Board {
    fn chord(&self) -> Option<Chord> {
        Some(self.chord)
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
        let k = self.stage.scale;
        match e {
            Event::Move(x, y) => {
                let hot = self.hit(x / k, y / k);
                if hot != self.hot {
                    self.hot = hot;
                    self.stage.dirty = true;
                }
            }
            Event::Up(x, y) => match self.hit(x / k, y / k) {
                Some(a) => self.act(a),
                // The window is taller than the panel: that part looks like the desktop.
                None if !self.panel().contains(x / k, y / k) => self.stage.close(true),
                None => {}
            },
            Event::Wheel(n, _, y) => {
                let mut r = RECT::default();
                unsafe { _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(self.stage.window, &mut r) };
                let y = (y - r.top) as f32 / k;
                if self.month.is_some() && y > self.view().y + self.view().h {
                    return self.act(Act::Month(if n > 0.0 { -1 } else { 1 }));
                }
                self.hot = None;
                self.scroll_by(-n * 100.0);
            }
            Event::Key(key) => self.key(VIRTUAL_KEY(key)),
            Event::Deactivated => self.stage.close(false),
            Event::Display => self.stage.close(true),
            Event::StartData => self.take_replies(),
            _ => {}
        }
    }

    fn step(&mut self, dt: f32) -> bool {
        self.stage.open.step(dt, 0.004) | self.scroll.step(dt, 0.1) | self.height.step(dt, 0.1)
    }

    fn render(&mut self) {
        let (pieces, hits, contents) = self.build();
        (self.hits, self.contents_h) = (hits, contents);
        let wanted = (HEADER + contents + self.footer()).clamp(120.0, self.room);
        if wanted != self.height.target {
            self.height.target = wanted;
            self.stage.moving = true;
        }
        self.scroll.target = self.scroll.target.min(self.max_scroll());
        self.stage.draw(self.panel(), &pieces);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_skip_blank_lines_and_stay_short() {
        assert_eq!(preview("\n\n  hola\n\n\tadiós \n"), "hola\nadiós");
        assert_eq!(preview("a\nb\nc\nd\ne"), "a\nb\nc\nd");
        assert_eq!(preview(&"x".repeat(9000)).len(), 400);
        assert_eq!(preview("  "), "(otro contenido)");
    }
}
