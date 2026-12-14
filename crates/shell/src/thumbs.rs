//! Live window previews. The Windows compositor draws them: no pixels pass through this process.

use crate::windows_list::hwnd;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::*;

pub struct Thumb {
    id: isize,
    /// Size of the source window, px.
    pub size: (i32, i32),
}

impl Thumb {
    /// `None` when the window has no picture to show, as when it was minimized all along.
    pub fn new(on: HWND, source: isize) -> Option<Self> {
        unsafe {
            let id = DwmRegisterThumbnail(on, hwnd(source)).ok()?;
            let size = DwmQueryThumbnailSourceSize(id).map(|s| (s.cx, s.cy)).unwrap_or_default();
            let t = Self { id, size };
            // Windows answers with just a title bar for a minimized window without a picture.
            (size.0 > 60 && size.1 > 60).then_some(t)
        }
    }

    /// Largest rect with the window's proportions inside `area`, centred.
    pub fn fit(&self, area: RECT) -> RECT {
        let (w, h) = ((area.right - area.left) as f32, (area.bottom - area.top) as f32);
        let k = (w / self.size.0 as f32).min(h / self.size.1 as f32).min(1.0);
        let (tw, th) = ((self.size.0 as f32 * k).round() as i32, (self.size.1 as f32 * k).round() as i32);
        let left = area.left + (area.right - area.left - tw) / 2;
        let top = area.top + (area.bottom - area.top - th) / 2;
        RECT { left, top, right: left + tw, bottom: top + th }
    }

    pub fn show(&self, at: RECT, opacity: f32) {
        let p = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_OPACITY | DWM_TNP_VISIBLE,
            rcDestination: at,
            opacity: (opacity.clamp(0.0, 1.0) * 255.0) as u8,
            fVisible: (opacity > 0.0).into(),
            ..Default::default()
        };
        unsafe { _ = DwmUpdateThumbnailProperties(self.id, &p) };
    }
}

impl Drop for Thumb {
    fn drop(&mut self) {
        unsafe { _ = DwmUnregisterThumbnail(self.id) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_keep_their_proportions() {
        // Not registered with Windows: never dropped, so nothing is unregistered.
        let t = std::mem::ManuallyDrop::new(Thumb { id: 0, size: (2000, 1000) });
        let r = t.fit(RECT { left: 10, top: 10, right: 210, bottom: 210 });
        assert_eq!((r.left, r.top, r.right, r.bottom), (10, 60, 210, 160));
    }
}
