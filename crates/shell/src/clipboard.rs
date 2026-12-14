//! Windows' clipboard history. Its classes live on a single-threaded apartment, and Windows only
//! answers while one of our windows is in front.

use crate::media::picture;
use crate::Pixels;
use windows::core::{Interface, Result, HSTRING};
use windows::ApplicationModel::DataTransfer::{
    Clipboard, ClipboardHistoryItem, ClipboardHistoryItemsResultStatus, StandardDataFormats,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MsgWaitForMultipleObjects, PeekMessageW, TranslateMessage, MSG, PM_REMOVE, QS_ALLINPUT,
};

/// The caller's loop: what Windows answers arrives as messages of this thread.
macro_rules! wait {
    ($operation:expr) => {{
        let o = $operation?;
        let start = std::time::Instant::now();
        while o.Status()?.0 == 0 && start.elapsed().as_secs() < 3 {
            pump();
        }
        o.GetResults()
    }};
}

fn pump() {
    unsafe {
        MsgWaitForMultipleObjects(None, false, 15, QS_ALLINPUT);
        let mut m = MSG::default();
        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

pub struct Clip {
    pub text: String,
    pub image: Option<Pixels>,
    /// In the units of `notices::now`.
    pub when: i64,
    id: HSTRING,
}

pub enum History {
    /// The user has it off in Windows.
    Off,
    /// Windows did not answer.
    Unavailable,
    Clips(Vec<Clip>),
}

/// Kept on the thread that created it.
#[derive(Default)]
pub struct Reader {
    items: Vec<ClipboardHistoryItem>,
}

impl Reader {
    pub fn read(&mut self) -> History {
        if !Clipboard::IsHistoryEnabled().unwrap_or(true) {
            return History::Off;
        }
        // Coming to the front takes a moment, and before that the answer is "access denied".
        for _ in 0..12 {
            match self.try_read() {
                Ok(Some(clips)) => return History::Clips(clips),
                Ok(None) => {}
                Err(e) => cornisa_config::note!("cornisa: clipboard history: {e}"),
            }
            (0..4).for_each(|_| pump());
        }
        History::Unavailable
    }

    fn try_read(&mut self) -> Result<Option<Vec<Clip>>> {
        let r = wait!(Clipboard::GetHistoryItemsAsync())?;
        if r.Status()? != ClipboardHistoryItemsResultStatus::Success {
            return Ok(None);
        }
        self.items = r.Items()?.into_iter().collect();
        Ok(Some(self.items.iter().filter_map(|i| clip(i).ok()).collect()))
    }

    fn find(&self, c: &str) -> Option<&ClipboardHistoryItem> {
        self.items.iter().find(|i| i.Id().is_ok_and(|id| id == c))
    }

    /// Make it the current contents of the clipboard.
    pub fn choose(&self, id: &str) -> bool {
        self.find(id).is_some_and(|i| Clipboard::SetHistoryItemAsContent(i).is_ok())
    }

    pub fn remove(&self, id: &str) {
        if let Some(i) = self.find(id) {
            let _ = Clipboard::DeleteItemFromHistory(i);
        }
    }

    /// Everything but what the user pinned in Windows' own panel.
    pub fn clear(&self) {
        let _ = Clipboard::ClearHistory();
    }
}

impl Clip {
    pub fn id(&self) -> String {
        self.id.to_string_lossy()
    }
}

fn clip(i: &ClipboardHistoryItem) -> Result<Clip> {
    let content = i.Content()?;
    let has = |f: Result<HSTRING>| f.and_then(|f| content.Contains(&f)).unwrap_or(false);
    let text = if has(StandardDataFormats::Text()) { wait!(content.GetTextAsync())?.to_string() } else { String::new() };
    let image = if text.is_empty() && has(StandardDataFormats::Bitmap()) {
        let reference = wait!(content.GetBitmapAsync())?;
        picture(&wait!(reference.OpenReadAsync())?.cast()?, 640).ok()
    } else {
        None
    };
    Ok(Clip { text, image, when: i.Timestamp()?.UniversalTime, id: i.Id()? })
}
