//! Windows' own dialogs: there is no reason for an installer to bring its own.

use windows::core::{w, BOOL, HSTRING, PCWSTR};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDCANCEL, IDOK, MB_ICONERROR, MB_ICONINFORMATION};

/// A choice between two answers, and which one is picked at first.
pub struct Choice<'a> {
    pub yes: &'a str,
    pub no: &'a str,
    pub picked: bool,
}

/// What was answered: whether the box was ticked and, with a choice, whether its first answer was picked.
pub struct Answer {
    pub ticked: bool,
    pub yes: bool,
}

const YES: i32 = 100;
const NO: i32 = 101;

/// A question with a box to tick and, maybe, a choice. `None` when it is cancelled.
pub fn ask(title: &str, text: &str, button: &str, tick: &str, ticked: bool, choice: Option<Choice>) -> Option<Answer> {
    let [title, text, button, tick] = [title, text, button, tick].map(HSTRING::from);
    // Windows would write its own "Cancel" in its language, which may not be this one.
    let buttons = [(IDOK, PCWSTR(button.as_ptr())), (IDCANCEL, w!("Cancelar"))]
        .map(|(id, text)| TASKDIALOG_BUTTON { nButtonID: id.0, pszButtonText: text });
    let answers = choice.as_ref().map(|c| [HSTRING::from(c.yes), HSTRING::from(c.no)]);
    let radios: Vec<TASKDIALOG_BUTTON> = answers
        .iter()
        .flat_map(|[y, n]| [(YES, y), (NO, n)])
        .map(|(id, text)| TASKDIALOG_BUTTON { nButtonID: id, pszButtonText: PCWSTR(text.as_ptr()) })
        .collect();
    let mut flags = TDF_ALLOW_DIALOG_CANCELLATION;
    if ticked {
        flags |= TDF_VERIFICATION_FLAG_CHECKED;
    }
    let config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        hInstance: unsafe { GetModuleHandleW(None) }.ok()?.into(),
        dwFlags: flags,
        pszWindowTitle: w!("Cornisa"),
        // The program's icon, which is its resource number 1.
        Anonymous1: TASKDIALOGCONFIG_0 { pszMainIcon: PCWSTR(std::ptr::without_provenance(1)) },
        pszMainInstruction: PCWSTR(title.as_ptr()),
        pszContent: PCWSTR(text.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: IDOK.0,
        cRadioButtons: radios.len() as u32,
        pRadioButtons: if radios.is_empty() { std::ptr::null() } else { radios.as_ptr() },
        nDefaultRadioButton: if choice.as_ref().is_some_and(|c| !c.picked) { NO } else { YES },
        pszVerificationText: PCWSTR(tick.as_ptr()),
        ..Default::default()
    };
    let (mut pressed, mut radio, mut checked) = (0, 0, BOOL(0));
    unsafe { TaskDialogIndirect(&config, Some(&mut pressed), Some(&mut radio), Some(&mut checked)) }.ok()?;
    (pressed == IDOK.0).then_some(Answer { ticked: checked.as_bool(), yes: radio != NO })
}

pub fn done(text: &str) {
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Cornisa"), MB_ICONINFORMATION) };
}

pub fn failed(text: &str) {
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Cornisa"), MB_ICONERROR) };
}
