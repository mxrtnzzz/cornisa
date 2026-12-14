//! What Windows' own taskbar shows on a right click over an application: the files it opened lately
//! and its tasks ("New private window"). Windows keeps the files behind an interface; the tasks, in a
//! file per application that is read here.

use crate::apps::{self, App};
use std::path::Path;
use windows::core::{w, Interface, GUID, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_AppUserModel_ID, PKEY_AppUserModel_IsDestListSeparator, PKEY_Title,
};
use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::Common::IObjectArray;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// What an application from the Store asked to be told when its task is chosen.
const ACTIVATION_CONTEXT: PROPERTYKEY = PROPERTYKEY { pid: 20, ..PKEY_AppUserModel_ID };

/// In the explorer's home, 1 for what the user pinned.
const HOME_PIN: PROPERTYKEY =
    PROPERTYKEY { fmtid: GUID::from_u128(0x30c8eef4_a832_41e2_ab32_e3c3ca28fd29), pid: 2 };

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    what: What,
}

#[derive(Clone, Debug, PartialEq)]
enum What {
    File(String),
    Run { exe: String, args: String, folder: String, admin: bool },
    /// An application from the Store, which has no exe to start.
    Activate { id: String, args: String },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct List {
    /// Only in the file explorer: Downloads, the desktop and the folders pinned there.
    pub places: Vec<Item>,
    pub recent: Vec<Item>,
    pub tasks: Vec<Item>,
}

/// Reads the disk: for a background thread.
pub fn list(app: &App, max: usize) -> List {
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let mut out = List::default();
    let ids = ids(app);
    if ids.iter().any(|id| id == EXPLORER) {
        out.places = places();
    }
    for id in ids {
        if out.recent.is_empty() {
            out.recent = recent(&id, max).unwrap_or_default();
        }
        if out.tasks.is_empty() {
            out.tasks = tasks(&id).unwrap_or_default();
            out.tasks.truncate(max);
        }
    }
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    out
}

const EXPLORER: &str = "microsoft.windows.explorer";

/// Downloads and the desktop, always, and then what is pinned in the explorer in its order.
fn places() -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let mut add = |item: &IShellItem| unsafe {
        let path = item.GetDisplayName(SIGDN_FILESYSPATH).ok().and_then(|p| owned(p));
        let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok().and_then(|p| owned(p));
        if let (Some(path), Some(name)) = (path, name) {
            if !out.iter().any(|i| matches!(&i.what, What::File(p) if p.eq_ignore_ascii_case(&path))) {
                out.push(Item { name, what: What::File(path) });
            }
        }
    };
    unsafe {
        for folder in [FOLDERID_Downloads, FOLDERID_Desktop] {
            if let Ok(item) = SHGetKnownFolderItem::<IShellItem>(&folder, KF_FLAG_DEFAULT, None) {
                add(&item);
            }
        }
        // The explorer's home: pinned folders and recent files together.
        let home = SHCreateItemFromParsingName::<_, _, IShellItem>(w!("shell:::{679f85cb-0220-4080-b29b-5540cc05aab6}"), None);
        let all = home.and_then(|h| h.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems));
        if let Ok(all) = all {
            let mut one = [None];
            while all.Next(&mut one, None).is_ok() {
                let Some(item) = one[0].take() else { break };
                if item.cast::<IShellItem2>().and_then(|i| i.GetInt32(&HOME_PIN)).is_ok_and(|p| p == 1) {
                    add(&item);
                }
            }
        }
    }
    out
}

/// The names Windows may know the application by.
fn ids(app: &App) -> Vec<String> {
    let target = app.target.as_deref().map(apps::id_of);
    let mut out: Vec<String> = Vec::new();
    for id in [Some(app.id.clone()), target].into_iter().flatten() {
        // Its windows say nothing, but its files are kept under a name of its own.
        if id.ends_with(r"\windows\explorer.exe") {
            out.push(EXPLORER.into());
        }
        out.extend(apps::known_folder_id(&id).map(|i| i.to_lowercase()));
        out.push(id.to_lowercase());
    }
    let mut seen = Vec::new();
    out.retain(|id| !seen.contains(id) && { seen.push(id.clone()); true });
    out
}

fn recent(id: &str, max: usize) -> windows::core::Result<Vec<Item>> {
    let mut out: Vec<Item> = Vec::new();
    unsafe {
        let lists: IApplicationDocumentLists = CoCreateInstance(&ApplicationDocumentLists, None, CLSCTX_INPROC_SERVER)?;
        lists.SetAppID(&HSTRING::from(id))?;
        // Some are gone by now.
        let all: IObjectArray = lists.GetList(ADLT_RECENT, max as u32 * 3)?;
        for i in 0..all.GetCount()? {
            let Ok(item) = all.GetAt::<IShellItem>(i) else { continue };
            let Some(path) = item.GetDisplayName(SIGDN_FILESYSPATH).ok().and_then(|p| owned(p)) else { continue };
            // Asking for a network path that is gone can take half a minute.
            if path.starts_with(r"\\") || !Path::new(&path).exists() {
                continue;
            }
            let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok().and_then(|p| owned(p)).unwrap_or_else(|| path.clone());
            out.push(Item { name, what: What::File(path) });
            if out.len() == max {
                break;
            }
        }
    }
    Ok(out)
}

unsafe fn owned(p: PWSTR) -> Option<String> {
    unsafe {
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.filter(|s| !s.is_empty())
    }
}

/// Windows names the file with a checksum of the application's id.
fn file_name(id: &str) -> String {
    const POLYNOMIAL: u64 = 0x92C6_4265_D321_39A4;
    let crc = id.to_uppercase().encode_utf16().flat_map(u16::to_le_bytes).fold(u64::MAX, |crc, b| {
        (0..8).fold(crc ^ b as u64, |c, _| if c & 1 == 1 { c >> 1 ^ POLYNOMIAL } else { c >> 1 })
    });
    format!("{crc:x}.customDestinations-ms")
}

fn tasks(id: &str) -> Option<Vec<Item>> {
    let folder = Path::new(&std::env::var_os("APPDATA")?).join(r"Microsoft\Windows\Recent\CustomDestinations");
    let data = std::fs::read(folder.join(file_name(id))).ok()?;
    let stream = unsafe { SHCreateMemStream(Some(&data)) }?;
    read_tasks(&stream)
}

fn read_tasks(s: &IStream) -> Option<Vec<Item>> {
    // Version, groups, and something unknown.
    let [_, groups, _] = [number(s)?, number(s)?, number(s)?];
    let mut out = Vec::new();
    for _ in 0..groups {
        let kind = number(s)?;
        match kind {
            // A group of the program's own, with its name.
            0 => {
                let mut len = [0u8; 2];
                fill(s, &mut len)?;
                fill(s, &mut vec![0; u16::from_le_bytes(len) as usize * 2])?;
            }
            // Windows' own recent or frequent files: which of the two, and nothing more.
            1 => _ = number(s)?,
            2 => {}
            _ => return Some(out),
        }
        if kind != 1 {
            for _ in 0..number(s)? {
                let mut id = [0u8; 16];
                fill(s, &mut id)?;
                // Anything but a shortcut has a length nobody knows: what came before still serves.
                if id != LINK {
                    return Some(out);
                }
                let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.ok()?;
                unsafe { link.cast::<IPersistStream>().ok()?.Load(s) }.ok()?;
                if kind == 2 {
                    out.extend(task(&link));
                }
            }
        }
        // Each group ends with a mark.
        number(s)?;
    }
    Some(out)
}

/// The class of shortcuts, as it is written in the file.
const LINK: [u8; 16] = [0x01, 0x14, 0x02, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];

fn number(s: &IStream) -> Option<u32> {
    let mut b = [0u8; 4];
    fill(s, &mut b)?;
    Some(u32::from_le_bytes(b))
}

fn fill(s: &IStream, to: &mut [u8]) -> Option<()> {
    let mut read = 0;
    unsafe { s.Read(to.as_mut_ptr() as *mut _, to.len() as u32, Some(&mut read)) }.ok().ok()?;
    (read as usize == to.len()).then_some(())
}

fn text(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())])
}

fn task(link: &IShellLinkW) -> Option<Item> {
    unsafe {
        let about: IPropertyStore = link.cast().ok()?;
        let get = |k: &PROPERTYKEY| about.GetValue(k).map(|v| v.to_string()).unwrap_or_default();
        if about.GetValue(&PKEY_AppUserModel_IsDestListSeparator).is_ok_and(|v| bool::try_from(&v).unwrap_or(false)) {
            return None;
        }
        let mut b = [0u16; 2048];
        let mut name = get(&PKEY_Title);
        // "@program.exe,-123" is a text inside that program, in the user's language.
        if name.starts_with('@') {
            SHLoadIndirectString(&HSTRING::from(&name), &mut b, None).ok()?;
            name = text(&b);
        }
        if name.trim().is_empty() {
            return None;
        }
        b.fill(0);
        let _ = link.GetPath(&mut b, &mut WIN32_FIND_DATAW::default(), 0);
        let exe = text(&b);
        b.fill(0);
        let _ = link.GetArguments(&mut b);
        let args = text(&b);
        b.fill(0);
        let _ = link.GetWorkingDirectory(&mut b);
        let folder = text(&b);
        // Those from the Store have their id where the program would be, as if it was a file.
        let last = exe.rsplit('\\').next().unwrap_or_default();
        let id = if last.contains('!') { last.to_owned() } else { get(&PKEY_AppUserModel_ID) };
        let what = if id.contains('!') && (exe.is_empty() || last == id) {
            let context = get(&ACTIVATION_CONTEXT);
            What::Activate { id, args: if context.is_empty() { args } else { context } }
        } else if !exe.is_empty() {
            let flags = link.cast::<IShellLinkDataList>().and_then(|d| d.GetFlags()).unwrap_or_default();
            What::Run { exe, args, folder, admin: flags & SLDF_RUNAS_USER.0 as u32 != 0 }
        } else {
            return None;
        };
        Some(Item { name: name.trim().to_owned(), what })
    }
}

/// Open one, files with the application they were listed under. Runs aside: it can take a while.
pub fn open(item: &Item, app: &App) {
    let (mut what, app) = (item.what.clone(), app.clone());
    // Windows refuses to start the exe of a package by its path.
    if let (What::Run { exe, args, .. }, Some(id)) = (&what, app.target.as_deref().and_then(apps::packaged)) {
        if exe.to_lowercase().contains(r"\program files\windowsapps\") {
            what = What::Activate { id, args: args.clone() };
        }
    }
    std::thread::spawn(move || unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        match what {
            What::File(path) => {
                if open_with(&path, &app).is_none() {
                    execute(&path, "", "", false);
                }
            }
            What::Run { exe, args, folder, admin } => execute(&exe, &args, &folder, admin),
            What::Activate { id, args } => {
                let started = CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER).and_then(
                    |m: IApplicationActivationManager| {
                        let _ = CoAllowSetForegroundWindow(&m, None);
                        m.ActivateApplication(&HSTRING::from(&id), &HSTRING::from(&args), AO_NONE)
                    },
                );
                if let Err(e) = started {
                    cornisa_config::note!("cornisa: task of {id} not started: {e}");
                }
            }
        }
        if com.is_ok() {
            CoUninitialize();
        }
    });
}

unsafe fn execute(what: &str, args: &str, folder: &str, admin: bool) {
    let (what, args, folder) = (HSTRING::from(what), HSTRING::from(args), HSTRING::from(folder));
    let or_null = |s: &HSTRING| if s.is_empty() { PCWSTR::null() } else { PCWSTR(s.as_ptr()) };
    let verb = if admin { w!("runas") } else { w!("open") };
    unsafe { ShellExecuteW(None, verb, &what, or_null(&args), or_null(&folder), SW_SHOWNORMAL) };
}

/// Among the programs that can open this kind of file, the one asked for.
unsafe fn open_with(path: &str, app: &App) -> Option<()> {
    let file = Path::new(path);
    if file.is_dir() {
        return None;
    }
    let ids = ids(app);
    let exe = app.target.as_deref().map(|t| apps::known_folder_path(&apps::id_of(t)).unwrap_or_else(|| t.into()));
    let kind = format!(".{}", file.extension()?.to_string_lossy());
    unsafe {
        let all = SHAssocEnumHandlers(&HSTRING::from(kind), ASSOC_FILTER_NONE).ok()?;
        loop {
            let mut one = [None];
            all.Next(&mut one, None).ok()?;
            let handler: IAssocHandler = one[0].take()?;
            let program = handler.GetName().ok().and_then(|p| owned(p)).unwrap_or_default();
            let id = handler.cast::<IObjectWithAppUserModelID>().and_then(|o| o.GetAppID()).ok().and_then(|p| owned(p));
            let same_id = id.is_some_and(|id| ids.contains(&id.to_lowercase()));
            if same_id || exe.as_ref().is_some_and(|e| e.eq_ignore_ascii_case(&program)) {
                let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
                let data: IDataObject = item.BindToHandler(None, &BHID_DataObject).ok()?;
                return handler.Invoke(&data).ok();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_named_as_windows_does() {
        assert_eq!(file_name("Microsoft.Windows.Explorer"), "f01b4d95cf55d32a.customDestinations-ms");
    }

    #[test]
    fn an_application_is_looked_up_by_every_name_once() {
        let app = |id: &str, t: &str| App { id: id.into(), name: String::new(), target: Some(t.into()) };
        let explorer = ids(&app(r"c:\windows\explorer.exe", r"C:\Windows\explorer.exe"));
        assert_eq!(explorer[0], "microsoft.windows.explorer");
        assert_eq!(explorer.len(), 3, "{explorer:?}");
        assert_eq!(ids(&app("msedge", r"shell:AppsFolder\MSEdge")), ["msedge"]);
    }

    #[test]
    fn damaged_files_are_not_a_problem() {
        unsafe { _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let read = |b: &[u8]| read_tasks(&unsafe { SHCreateMemStream(Some(b)) }.unwrap());
        assert_eq!(read(&[1, 2, 3]), None);
        assert_eq!(read(&[2, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0]), None);
        // What a program without tasks leaves: one group of Windows' own.
        let mut empty = vec![2, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0];
        empty.extend([0xab, 0xfb, 0xbf, 0xba]);
        assert_eq!(read(&empty), Some(vec![]));
        // A task that is not a shortcut.
        let mut odd = vec![2, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0];
        odd.extend([7; 40]);
        assert_eq!(read(&odd), Some(vec![]));
    }

    /// What this computer has, to look at: `cargo test -p cornisa-shell -- --ignored --nocapture jump`.
    #[test]
    #[ignore]
    fn show_all() {
        unsafe { _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        for e in crate::start::all_apps() {
            let app = App { id: apps::id_of(&e.target), name: e.name, target: Some(e.target) };
            let l = list(&app, 6);
            if l != List::default() {
                println!("{} [{}]: {} recent", app.name, app.id, l.recent.len());
                l.places.iter().for_each(|t| println!("   {}", t.name));
                l.tasks.iter().for_each(|t| println!("   {} -> {:?}", t.name, t.what));
            }
        }
    }
}
