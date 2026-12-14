//! Which application a window belongs to, and how to start that application again.

use crate::windows_list::{exe_path, hwnd, package_app, process_id};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Storage::EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_FileDescription};
use windows::Win32::System::Com::{CLSIDFromString, CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{
    IShellItem, IShellItem2, SHCreateItemFromParsingName, SHGetKnownFolderPath, ShellExecuteW, KNOWN_FOLDER_FLAG,
    SIGDN_NORMALDISPLAY,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const FOLDER: &str = "shell:AppsFolder\\";

#[derive(Clone, Debug, PartialEq)]
pub struct App {
    /// Windows of the same application share it: its AppUserModelID, else its exe path.
    pub id: String,
    pub name: String,
    /// What starts it: an entry of the Apps folder or an exe. `None` when Windows will not say.
    pub target: Option<String>,
}

fn window_aumid(h: isize) -> Option<String> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd(h)).ok()?;
        let id = store.GetValue(&PKEY_AppUserModel_ID).ok()?.to_string();
        (!id.is_empty()).then_some(id)
    }
}

pub fn identify(h: isize) -> App {
    let pid = process_id(hwnd(h));
    let package = package_app(pid);
    let aumid = window_aumid(h).or_else(|| package.clone());
    let exe = exe_path(pid);
    let id = match (&aumid, &exe) {
        (Some(a), _) => a.to_lowercase(),
        (None, Some(e)) => e.to_lowercase(),
        (None, None) => format!("window:{h}"),
    };
    // Not every id is registered: an app may invent one just to group its windows.
    // A package's own name always is, and its exe cannot be started directly.
    let mut entries = [aumid, package].into_iter().flatten().map(|a| format!("{FOLDER}{a}"));
    if let Some((name, target)) = entries.find_map(|t| Some((display_name(&t)?, t))) {
        return App { id, name, target: Some(target) };
    }
    let name = exe.as_deref().and_then(exe_name).unwrap_or_default();
    App { id, name, target: exe }
}

fn display_name(target: &str) -> Option<String> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(target), None).ok()?;
        let p = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

fn exe_name(path: &str) -> Option<String> {
    let described = unsafe {
        SHCreateItemFromParsingName::<_, _, IShellItem2>(&HSTRING::from(path), None)
            .and_then(|i| i.GetString(&PKEY_FileDescription))
            .ok()
            .and_then(|p| {
                let s = p.to_string().ok();
                CoTaskMemFree(Some(p.0 as *const _));
                s
            })
    };
    let stem = || Some(std::path::Path::new(path).file_stem()?.to_string_lossy().into_owned());
    described.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).or_else(stem)
}

/// Windows names programs without an id of their own by their path, starting with the number of a
/// known folder: `{6D809377-6AF0-444B-8957-A3773F02200E}\\Steam\\steam.exe`.
pub fn known_folder_path(id: &str) -> Option<String> {
    let (folder, rest) = id.split_once('\\')?;
    if !folder.starts_with('{') {
        return id.contains(":\\").then(|| id.to_owned());
    }
    unsafe {
        let guid = CLSIDFromString(&HSTRING::from(folder)).ok()?;
        let p = SHGetKnownFolderPath(&guid, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let base = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        Some(format!("{}\\{rest}", base?))
    }
}

/// The other way round: how Windows names the program with this path.
pub fn known_folder_id(path: &str) -> Option<String> {
    // The x86 ones first: on a 64-bit Windows no other contains them.
    const FOLDERS: [&str; 5] = [
        "{7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E}",
        "{6D809377-6AF0-444B-8957-A3773F02200E}",
        "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}",
        "{D65231B0-B2F1-4857-A4CE-A8E7C6EA7D27}",
        "{F38BF404-1D43-42F2-9305-67DE0B28FC23}",
    ];
    let path = path.to_lowercase();
    FOLDERS.iter().find_map(|f| {
        let base = known_folder_path(&format!("{f}\\"))?.to_lowercase();
        path.strip_prefix(&base).map(|rest| format!("{f}\\{rest}"))
    })
}

/// `AnthropicPBC.Claude_fnn82j28hfe8t` from the path of a file inside that package, which has its
/// version and more in the middle.
fn package_family(exe: &str) -> Option<String> {
    let lower = exe.to_ascii_lowercase();
    let at = lower.find("\\windowsapps\\")? + "\\windowsapps\\".len();
    let package = exe[at..].split('\\').next()?;
    let (name, publisher) = (package.split('_').next()?, package.rsplit_once('_')?.1);
    Some(format!("{name}_{publisher}"))
}

/// Windows refuses to start a package's exe, and its path changes with every update. For one that
/// was pinned that way: the entry of the Apps folder to use instead.
pub fn instead_of(exe: &str) -> Option<String> {
    let start = format!("{FOLDER}{}!", package_family(exe)?).to_lowercase();
    crate::start::all_apps().into_iter().map(|e| e.target).find(|t| t.to_lowercase().starts_with(&start))
}

/// What windows of the application in the Apps folder with this target have as `App::id`.
pub fn id_of(target: &str) -> String {
    target.strip_prefix(FOLDER).unwrap_or(target).to_lowercase()
}

/// The id of an application installed as a package, from what starts it.
pub fn packaged(target: &str) -> Option<String> {
    target.strip_prefix(FOLDER).filter(|id| id.contains('!')).map(str::to_owned)
}

/// Start an application (or another window of it). Runs aside: it can take a while.
pub fn launch(target: &str) {
    let target = HSTRING::from(target);
    std::thread::spawn(move || unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        // Many programs expect to start in their own folder.
        let folder = std::path::PathBuf::from(target.to_os_string()).parent().map(|p| HSTRING::from(p.as_os_str()));
        let folder = folder.filter(|f| !f.is_empty() && !f.to_string_lossy().starts_with("shell:"));
        let dir = folder.as_ref().map_or(PCWSTR::null(), |f| PCWSTR(f.as_ptr()));
        ShellExecuteW(None, w!("open"), &target, PCWSTR::null(), dir, SW_SHOWNORMAL);
        if com.is_ok() {
            CoUninitialize();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_are_recognised_by_their_path() {
        let exe = r"C:\Program Files\WindowsApps\AnthropicPBC.Claude_19.9903.1.0_x64__fnn82j28hfe8t\app\claude.exe";
        assert_eq!(package_family(exe).as_deref(), Some("AnthropicPBC.Claude_fnn82j28hfe8t"));
        assert_eq!(package_family(r"C:\Windows\explorer.exe"), None);
        assert_eq!(package_family(r"C:\Program Files\WindowsApps\raro\a.exe"), None);
        assert_eq!(id_of("shell:AppsFolder\\Uno_x!App"), "uno_x!app");
    }

    #[test]
    fn known_folders_become_paths() {
        let p = known_folder_path(r"{6D809377-6AF0-444B-8957-A3773F02200E}\App\app.exe").unwrap();
        assert!(p.ends_with(r"Program Files\App\app.exe"), "{p}");
        assert_eq!(known_folder_path(r"C:\App\app.exe").as_deref(), Some(r"C:\App\app.exe"));
        let id = known_folder_id(&p).unwrap();
        assert!(id.eq_ignore_ascii_case(r"{6D809377-6AF0-444B-8957-A3773F02200E}\App\app.exe"), "{id}");
        assert_eq!(known_folder_id(r"C:\App\app.exe"), None);
        assert_eq!(known_folder_path("MSEdge"), None);
        assert_eq!(known_folder_path("Some.Store_app!App"), None);
    }
}
