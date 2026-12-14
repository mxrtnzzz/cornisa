//! Files, or anything else, carried over a window of ours. Nothing is taken: the bar only wants to
//! know where the pointer is, which Windows does not tell by other means during a drag.

use std::cell::Cell;
use windows::core::{implement, Ref, Result};
use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::System::Com::{CoCreateInstance, IDataObject, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, OleInitialize, RegisterDragDrop, RevokeDragDrop, DROPEFFECT, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{CLSID_DragDropHelper, IDropTargetHelper};

/// Gets the pointer in screen px, or `None` once it has left or let go.
type Report = Box<dyn Fn(Option<(i32, i32)>)>;

#[implement(IDropTarget)]
struct Target {
    window: HWND,
    /// Keeps the picture of what is carried visible over the window.
    helper: Option<IDropTargetHelper>,
    last: Cell<Option<(i32, i32)>>,
    report: Report,
}

impl Target {
    /// Windows repeats itself while the pointer rests.
    fn tell(&self, at: Option<(i32, i32)>) {
        if self.last.replace(at) != at {
            (self.report)(at);
        }
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        unsafe {
            *effect = DROPEFFECT_NONE;
            if let Some(h) = &self.helper {
                let _ = h.DragEnter(self.window, data.as_ref(), &POINT { x: pt.x, y: pt.y }, DROPEFFECT_NONE);
            }
        }
        self.tell(Some((pt.x, pt.y)));
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        unsafe {
            *effect = DROPEFFECT_NONE;
            if let Some(h) = &self.helper {
                let _ = h.DragOver(&POINT { x: pt.x, y: pt.y }, DROPEFFECT_NONE);
            }
        }
        self.tell(Some((pt.x, pt.y)));
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        if let Some(h) = &self.helper {
            let _ = unsafe { h.DragLeave() };
        }
        self.tell(None);
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        unsafe {
            *effect = DROPEFFECT_NONE;
            if let Some(h) = &self.helper {
                let _ = h.Drop(data.as_ref(), &POINT { x: pt.x, y: pt.y }, DROPEFFECT_NONE);
            }
        }
        self.tell(None);
        Ok(())
    }
}

pub fn listen(window: HWND, report: impl Fn(Option<(i32, i32)>) + 'static) -> Result<()> {
    unsafe {
        OleInitialize(None)?;
        let helper = CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok();
        let target: IDropTarget = Target { window, helper, last: Cell::new(None), report: Box::new(report) }.into();
        RegisterDragDrop(window, &target)
    }
}

pub fn stop(window: HWND) {
    let _ = unsafe { RevokeDragDrop(window) };
}
