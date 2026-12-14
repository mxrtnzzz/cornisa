//! Opening Cornisa with Windows: a task that runs when the user signs in. The Startup folder would
//! be simpler, but Windows leaves its shortcuts for the very end: more than half a minute with
//! the wrong taskbar.

use crate::start::account;
use std::path::{Path, PathBuf};
use windows::core::{Interface, Result, BSTR, GUID, HRESULT, HSTRING, PCWSTR};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER};
use windows::Win32::System::TaskScheduler::{
    ITaskFolder, ITaskService, TaskScheduler, TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{FOLDERID_Startup, IShellLinkW, SHGetKnownFolderPath, ShellLink, KF_FLAG_DONT_VERIFY};

/// Tells Cornisa that Windows' taskbar may not be there yet.
pub const AT_SIGN_IN: &str = "--sign-in";
const NOT_FOUND: HRESULT = HRESULT(0x8007_0002_u32 as i32);

/// Where it is, or would be: in a new Windows some, such as the user's Programs, do not exist until
/// something is installed there, and without the flag asking for them fails.
pub fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
        let folder = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        folder.map(PathBuf::from)
    }
}

/// A copy with its own data folder, as in the tests, stays away from the real task and shortcut.
fn apart() -> Option<String> {
    let folder = PathBuf::from(std::env::var_os("CORNISA_DATA_DIR")?);
    Some(folder.iter().skip(1).map(|c| c.to_string_lossy()).collect::<Vec<_>>().join(" ").replace('\\', ""))
}

/// Tasks are shared by everyone on the computer, so each user's has its own name.
fn name() -> BSTR {
    let user = account();
    let user = user.rsplit('\\').next().unwrap_or_default();
    BSTR::from(match apart() {
        Some(folder) => format!("Cornisa {user} (prueba {})", folder.trim()),
        None => format!("Cornisa {user}"),
    })
}

/// What the first versions used.
fn old_link() -> Option<PathBuf> {
    if apart().is_some() { None } else { Some(known_folder(&FOLDERID_Startup)?.join("Cornisa.lnk")) }
}

fn folder() -> Result<ITaskFolder> {
    unsafe {
        let s: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let none = VARIANT::default();
        s.Connect(&none, &none, &none, &none)?;
        s.GetFolder(&BSTR::from("\\"))
    }
}

fn escaped(t: &str) -> String {
    t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn command(exe: &Path) -> String {
    format!("<Command>{}</Command>", escaped(&exe.to_string_lossy()))
}

/// Without the usual limits: tasks run by default with low priority, only on mains power, and for
/// three days at most.
fn definition(exe: &Path, user: &str) -> String {
    let (user, home) = (escaped(user), escaped(&exe.parent().unwrap_or(Path::new("")).to_string_lossy()));
    format!(
        r#"<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
<RegistrationInfo><Description>Abre la barra de Cornisa al iniciar sesión. Se quita en Ajustes de Cornisa › General.</Description></RegistrationInfo>
<Triggers><LogonTrigger><UserId>{user}</UserId></LogonTrigger></Triggers>
<Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><Priority>4</Priority></Settings>
<Actions Context="Author"><Exec>{}<Arguments>{AT_SIGN_IN}</Arguments><WorkingDirectory>{home}</WorkingDirectory></Exec></Actions>
</Task>"#,
        command(exe)
    )
}

/// The definition of the task, when there is one and it is switched on.
fn active() -> Option<String> {
    unsafe {
        let task = folder().ok()?.GetTask(&name()).ok()?;
        task.Enabled().ok()?.as_bool().then(|| task.Xml().ok())?.map(|x| x.to_string())
    }
}

/// Does some copy of Cornisa open with Windows?
pub fn exists() -> bool {
    active().is_some() || old_link().is_some_and(|l| l.exists())
}

/// Does this one?
pub fn is_on() -> bool {
    let me = std::env::current_exe().map(|e| command(&e).to_lowercase());
    me.is_ok_and(|me| active().is_some_and(|x| x.to_lowercase().contains(&me)))
}

/// The program to open with Windows, or `None` for no one.
pub fn set(exe: Option<&Path>) -> Result<()> {
    let (folder, none) = (folder()?, VARIANT::default());
    unsafe {
        match exe {
            Some(exe) => {
                let text = BSTR::from(definition(exe, &account()));
                let how = (TASK_CREATE_OR_UPDATE.0, TASK_LOGON_INTERACTIVE_TOKEN);
                folder.RegisterTask(&name(), &text, how.0, &none, &none, how.1, &none)?;
            }
            None => match folder.DeleteTask(&name(), 0) {
                Err(e) if e.code() != NOT_FOUND => return Err(e),
                _ => {}
            },
        }
    }
    match old_link().map(std::fs::remove_file) {
        Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

pub fn shortcut(link: &Path, exe: &Path, description: &str) -> Result<()> {
    let folder = exe.parent().unwrap_or(Path::new(""));
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        l.SetPath(&HSTRING::from(exe))?;
        l.SetWorkingDirectory(&HSTRING::from(folder))?;
        l.SetDescription(&HSTRING::from(description))?;
        l.cast::<IPersistFile>()?.Save(PCWSTR(HSTRING::from(link).as_ptr()), true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{FOLDERID_UserProgramFiles, FOLDERID_UserProgramFilesCommon};

    #[test]
    fn folders_that_do_not_exist_yet_have_a_path() {
        let programs = known_folder(&FOLDERID_UserProgramFiles).unwrap();
        // Hardly any program makes this one, so it stands for the other in a new Windows.
        assert_eq!(known_folder(&FOLDERID_UserProgramFilesCommon), Some(programs.join("Common")));
    }

    #[test]
    fn the_task_comes_and_goes() {
        // Gives the task a name of its own. No other test of this crate looks at it.
        unsafe { std::env::set_var("CORNISA_DATA_DIR", std::env::temp_dir().join(format!("cornisa-{}", std::process::id()))) };
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let me = std::env::current_exe().unwrap();
        assert!(!exists() && !is_on());
        set(None).unwrap();
        set(Some(Path::new(r"C:\Uno & <otro>\cornisa.exe"))).unwrap();
        let other = (exists(), is_on());
        set(Some(&me)).unwrap();
        let mine = (exists(), is_on());
        set(None).unwrap();
        assert_eq!((other, mine), ((true, false), (true, true)));
        assert!(!exists() && !is_on());
    }
}
