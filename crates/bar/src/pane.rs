//! What the windows that replace Windows' own menus have in common: they open next to the bar (or in
//! the middle of the screen), take the keyboard, and exist only while they are open.

use crate::app::{outside, Event};
use crate::motion::Spring;
use crate::render::{Piece, Rect, Renderer};
use cornisa_config::Config;
use cornisa_shell::win_key::Chord;
use cornisa_shell::monitors;
use cornisa_shell::windows_list::{hwnd, take_front};
use windows::core::Result;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::UI::Composition::Compositor;

pub trait Pane {
    /// The shortcut that opens and closes it. The settings have none.
    fn chord(&self) -> Option<Chord>;
    fn stage(&self) -> &Stage;
    fn stage_mut(&mut self) -> &mut Stage;
    fn handle(&mut self, e: Event);
    fn step(&mut self, dt: f32) -> bool;
    fn render(&mut self);
}

pub struct Stage {
    pub window: HWND,
    pub renderer: Renderer,
    pub scale: f32,
    pub open: Spring,
    pub dirty: bool,
    pub moving: bool,
    /// Window in front before opening.
    pub before: isize,
    /// The screen it was made for.
    pub screen: RECT,
    /// Where it comes from while it appears, logical pixels.
    slide: f32,
}

impl Stage {
    /// `at`: the whole window, shadow included, px.
    pub fn new(window: HWND, compositor: &Compositor, cfg: &Config, at: RECT, scale: f32, slide: f32) -> Result<Self> {
        let (w, h) = (at.right - at.left, at.bottom - at.top);
        let before = outside();
        unsafe { SetWindowPos(window, Some(HWND_TOPMOST), at.left, at.top, w, h, SWP_NOACTIVATE)? };
        let renderer = Renderer::new(window, compositor, (w as u32, h as u32), scale, cfg)?;
        let mut open = Spring::new(0.0, 460.0, 0.08);
        open.target = 1.0;
        Ok(Self { window, renderer, scale, open, dirty: true, moving: false, before, screen: monitors::under(window), slide })
    }

    pub fn show(&self) {
        unsafe {
            let _ = ShowWindow(self.window, SW_SHOW);
            take_front(self.window);
            let _ = SetFocus(Some(self.window));
        }
    }

    pub fn close(&mut self, give_focus_back: bool) {
        if self.closing() {
            return;
        }
        self.open.target = 0.0;
        self.dirty = true;
        unsafe {
            if give_focus_back && GetForegroundWindow() == self.window {
                let _ = SetForegroundWindow(hwnd(self.before));
            }
        }
    }

    pub fn closing(&self) -> bool {
        self.open.target == 0.0
    }

    pub fn gone(&self) -> bool {
        self.closing() && self.open.value <= 0.02
    }

    pub fn draw(&mut self, panel: Rect, pieces: &[Piece]) {
        self.dirty = false;
        let open = self.open.value;
        let drawn = self
            .renderer
            .set_slide((1.0 - open) * self.slide, open.clamp(0.0, 1.0))
            .and_then(|_| self.renderer.draw_panel(panel, pieces));
        if let Err(e) = drawn {
            // The graphics device was lost: opening it again gets a new one.
            cornisa_config::note!("cornisa: panel closed: {e}");
            (self.open.target, self.open.value) = (0.0, 0.0);
        }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        unsafe { _ = DestroyWindow(self.window) };
    }
}
