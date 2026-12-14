//! What the Start menu shows: installed applications, recent files, settings pages, and search.
//! Reading them touches the disk, so callers use a background thread (with COM initialized).

use std::ffi::OsStr;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use windows::core::{w, Interface, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameDisplay, NameSamCompatible, EXTENDED_NAME_FORMAT};
use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile, CLSCTX_ALL, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_FileName;
use windows::Win32::System::Search::Common::COP_WORD_STARTSWITH;
use windows::Win32::System::Search::{
    ConditionFactory, ICondition, IConditionFactory2, CONDITION_CREATION_DEFAULT,
};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    App,
    Setting,
    File,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub kind: Kind,
    pub name: String,
    /// What opens it: an entry of the Apps folder, a settings address or a path.
    pub target: String,
    /// Lower case without accents, plus other words it should be found by.
    key: String,
}

impl Entry {
    fn new(kind: Kind, name: &str, target: String, also: &str) -> Self {
        Self { kind, name: name.to_owned(), target, key: format!("{} {also}", plain(name)).trim_end().to_owned() }
    }

    pub fn file(path: &str) -> Self {
        let name = std::path::Path::new(path).file_name().unwrap_or(OsStr::new(path)).to_string_lossy();
        Self::new(Kind::File, &name, path.to_owned(), "")
    }
}

/// Lower case without accents.
pub fn plain(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

fn text(p: windows::core::Result<PWSTR>) -> Option<String> {
    let p = p.ok()?;
    unsafe {
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// Items of a shell folder, at most `max`.
fn items(folder: &IShellItem, max: usize) -> Vec<IShellItem> {
    let mut out = Vec::new();
    unsafe {
        let Ok(list) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else { return out };
        loop {
            let mut one = [None];
            let mut n = 0;
            if list.Next(&mut one, Some(&mut n)).is_err() || n == 0 || out.len() >= max {
                return out;
            }
            out.extend(one[0].take());
        }
    }
}

/// Every application of the Start menu, by name.
pub fn all_apps() -> Vec<Entry> {
    let folder = unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(w!("shell:AppsFolder"), None) };
    let mut all: Vec<Entry> = folder
        .map(|f| items(&f, 4000))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| unsafe {
            let name = text(i.GetDisplayName(SIGDN_NORMALDISPLAY))?;
            let id = text(i.GetDisplayName(SIGDN_PARENTRELATIVEPARSING))?;
            let key = plain(&name);
            // Programs leave links to their web, manual and uninstaller in the menu.
            let clutter = ["uninstall", "desinstalar"].iter().any(|w| key.contains(w))
                || id.starts_with("http")
                || [".url", ".txt", ".html", ".htm", ".chm", ".pdf"].iter().any(|e| id.to_lowercase().ends_with(e));
            (!clutter).then(|| Entry::new(Kind::App, &name, format!("shell:AppsFolder\\{id}"), ""))
        })
        .collect();
    all.sort_by(|a, b| a.key.cmp(&b.key));
    all.dedup_by(|a, b| a.key == b.key && a.target == b.target);
    all
}

fn newest_links(folder: PathBuf, created: bool, depth: u32) -> Vec<(SystemTime, PathBuf)> {
    let mut out = Vec::new();
    for f in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(m) = f.metadata() else { continue };
        if m.is_dir() {
            if depth > 0 {
                out.extend(newest_links(f.path(), created, depth - 1));
            }
        } else if f.path().extension() == Some(OsStr::new("lnk")) {
            out.extend((if created { m.created() } else { m.modified() }).ok().map(|t| (t, f.path())));
        }
    }
    out.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
    out
}

fn env(name: &str) -> PathBuf {
    std::env::var_os(name).map(PathBuf::from).unwrap_or_default()
}

/// Files opened lately, newest first, that are still there.
pub fn recent_files(max: usize) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for (_, link) in newest_links(env("APPDATA").join(r"Microsoft\Windows\Recent"), false, 0).into_iter().take(60) {
        // Network paths are skipped: asking for one that is gone can take half a minute.
        let target = link_target(&link).filter(|t| !t.starts_with(r"\\") && std::path::Path::new(t).is_file());
        if let Some(t) = target.filter(|t| !out.iter().any(|e| e.target.eq_ignore_ascii_case(t))) {
            out.push(Entry::file(&t));
            if out.len() == max {
                break;
            }
        }
    }
    out
}

fn link_target(link: &std::path::Path) -> Option<String> {
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        l.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(link.as_os_str()), STGM_READ).ok()?;
        let mut b = [0u16; 1024];
        l.GetPath(&mut b, &mut WIN32_FIND_DATAW::default(), SLGP_RAWPATH.0 as u32).ok()?;
        let n = b.iter().position(|&c| c == 0)?;
        (n > 0).then(|| String::from_utf16_lossy(&b[..n]))
    }
}

/// Applications installed in the last two weeks, newest first.
pub fn recent_apps(all: &[Entry], max: usize) -> Vec<Entry> {
    let menu = r"Microsoft\Windows\Start Menu\Programs";
    let mut links = newest_links(env("APPDATA").join(menu), true, 3);
    links.extend(newest_links(env("ProgramData").join(menu), true, 3));
    links.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
    let fresh = |t: &SystemTime| t.elapsed().is_ok_and(|e| e < Duration::from_secs(14 * 86400));
    let mut out: Vec<Entry> = Vec::new();
    for (_, l) in links.iter().take_while(|(t, _)| fresh(t)) {
        let name = plain(&l.file_stem().unwrap_or_default().to_string_lossy());
        if let Some(e) = all.iter().find(|e| e.key == name).filter(|e| !out.contains(e)) {
            out.push(e.clone());
        }
        if out.len() == max {
            break;
        }
    }
    out
}

/// Settings pages people look for, with other words for them.
pub fn settings() -> Vec<Entry> {
    const PAGES: &[(&str, &str, &str)] = &[
        ("Pantalla", "display", "monitor resolucion brillo escala hz display"),
        ("Sonido", "sound", "audio altavoces microfono volumen sound"),
        ("Notificaciones", "notifications", "no molestar notifications"),
        ("Energía y batería", "powersleep", "suspender power sleep"),
        ("Almacenamiento", "storagesense", "disco espacio storage"),
        ("Multitarea", "multitasking", "acoplar escritorios snap"),
        ("Información del sistema", "about", "version windows nombre pc about"),
        ("Bluetooth y dispositivos", "bluetooth", "mando auriculares devices"),
        ("Impresoras y escáneres", "printers", "printer"),
        ("Ratón", "mousetouchpad", "mouse velocidad puntero"),
        ("Teclado", "typing", "keyboard escritura"),
        ("Red e Internet", "network", "network ethernet"),
        ("Wi-Fi", "network-wifi", "wifi inalambrica"),
        ("VPN", "network-vpn", ""),
        ("Fondo de pantalla", "personalization-background", "wallpaper background"),
        ("Colores", "personalization-colors", "tema oscuro claro colors dark"),
        ("Temas", "themes", "themes"),
        ("Pantalla de bloqueo", "lockscreen", "lock"),
        ("Inicio de Windows", "personalization-start", "start menu"),
        ("Barra de tareas de Windows", "taskbar", "taskbar"),
        ("Aplicaciones instaladas", "appsfeatures", "desinstalar programas uninstall apps"),
        ("Aplicaciones predeterminadas", "defaultapps", "navegador default"),
        ("Aplicaciones de inicio", "startupapps", "arranque startup"),
        ("Cuenta", "yourinfo", "usuario account"),
        ("Opciones de inicio de sesión", "signinoptions", "contraseña contrasena pin huella password"),
        ("Fecha y hora", "dateandtime", "reloj time date"),
        ("Idioma y región", "regionlanguage", "language formato region"),
        ("Juegos", "gaming-gamebar", "game bar gaming"),
        ("Modo de juego", "gaming-gamemode", "game mode"),
        ("Accesibilidad", "easeofaccess", "accessibility"),
        ("Privacidad y seguridad", "privacy", "permisos privacy security"),
        ("Windows Update", "windowsupdate", "actualizar actualizaciones update"),
        ("Recuperación", "recovery", "restablecer reset"),
        ("Gráficos", "display-advancedgraphics", "gpu graphics hdr"),
    ];
    PAGES.iter().map(|(n, page, also)| Entry::new(Kind::Setting, n, format!("ms-settings:{page}"), also)).collect()
}

/// How well an entry answers a search, or `None`. `query` comes from `plain`.
fn score(query: &str, e: &Entry) -> Option<i32> {
    let name = plain(&e.name);
    let words = |s: &str| s.split([' ', '-', '_', '.', '(']).map(str::to_owned).collect::<Vec<_>>();
    let initials: String = words(&name).iter().filter_map(|w| w.chars().next()).collect();
    let base = if name == query {
        1000
    } else if name.starts_with(query) {
        800
    } else if words(&name).iter().any(|w| w.starts_with(query)) {
        600
    } else if query.len() > 1 && initials.starts_with(query) {
        500
    } else if query.split(' ').all(|q| words(&e.key).iter().any(|w| w.starts_with(q))) {
        400
    } else if query.len() > 2 && name.contains(query) {
        300
    } else {
        return None;
    };
    // Programs before settings before files; among equals, the shorter name.
    let kind = match e.kind {
        Kind::App => 60,
        Kind::Setting => 30,
        Kind::File => 0,
    };
    Some(base + kind - (name.len() as i32).min(50))
}

pub fn search<'a>(query: &str, all: impl Iterator<Item = &'a Entry>, max: usize) -> Vec<Entry> {
    let query = plain(query.trim());
    if query.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(i32, &Entry)> = all.filter_map(|e| Some((score(&query, e)?, e))).collect();
    found.sort_by_key(|(s, _)| -s);
    found.into_iter().take(max).map(|(_, e)| e.clone()).collect()
}

/// Files and folders of the user whose name has a word that starts like this, from Windows' own
/// search index.
pub fn search_files(query: &str, max: usize) -> Vec<Entry> {
    if query.trim().chars().count() < 2 {
        return Vec::new();
    }
    let find = || -> windows::core::Result<IShellItem> {
        unsafe {
            let home: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(env("USERPROFILE").as_os_str()), None)?;
            let words: IConditionFactory2 = CoCreateInstance(&ConditionFactory, None, CLSCTX_INPROC_SERVER)?;
            let text = HSTRING::from(query.trim());
            let how = CONDITION_CREATION_DEFAULT;
            let named: ICondition = words.CreateStringLeaf(&PKEY_FileName, COP_WORD_STARTSWITH, &text, None, how)?;
            let folder: ISearchFolderItemFactory = CoCreateInstance(&SearchFolderItemFactory, None, CLSCTX_INPROC_SERVER)?;
            folder.SetScope(&SHCreateShellItemArrayFromShellItem::<_, IShellItemArray>(&home)?)?;
            folder.SetCondition(&named)?;
            folder.GetShellItem()
        }
    };
    let found = find().map(|f| items(&f, max * 6)).unwrap_or_default();
    let path = |i: IShellItem| text(unsafe { i.GetDisplayName(SIGDN_FILESYSPATH) });
    let mine = |p: &String| !p.to_lowercase().contains(r"\appdata\");
    found.into_iter().filter_map(path).filter(mine).take(max).map(|p| Entry::file(&p)).collect()
}

/// The account's full name, else its short one.
pub fn user_name() -> String {
    user(NameDisplay)
}

/// `COMPUTER\user`.
pub(crate) fn account() -> String {
    user(NameSamCompatible)
}

fn user(format: EXTENDED_NAME_FORMAT) -> String {
    let mut b = [0u16; 256];
    let mut n = b.len() as u32;
    if unsafe { GetUserNameExW(format, Some(PWSTR(b.as_mut_ptr())), &mut n) } && n > 0 {
        return String::from_utf16_lossy(&b[..n as usize]);
    }
    std::env::var("USERNAME").unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    Lock,
    Sleep,
    SignOut,
    Restart,
    Shutdown,
}

/// Without forcing programs to close: they can still ask to save.
pub fn power(p: Power) {
    unsafe {
        match p {
            Power::Lock => _ = LockWorkStation(),
            Power::Sleep => {
                std::thread::spawn(|| SetSuspendState(false, false, false));
            }
            Power::SignOut | Power::Restart | Power::Shutdown => {
                let args = match p {
                    Power::SignOut => w!("/l"),
                    Power::Restart => w!("/r /t 0"),
                    _ => w!("/s /t 0"),
                };
                ShellExecuteW(None, w!("open"), w!("shutdown.exe"), args, PCWSTR::null(), SW_SHOWNORMAL);
            }
        }
    }
}

/// Windows' "Run" box.
pub fn run_box() {
    shell(|s| unsafe { s.FileRun() });
}

/// Hide every window, or bring them back.
pub fn show_desktop() {
    shell(|s| unsafe { s.cast::<IShellDispatch4>()?.ToggleDesktop() });
}

fn shell(f: impl FnOnce(IShellDispatch) -> windows::core::Result<()> + Send + 'static) {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = CoCreateInstance(&Shell, None, CLSCTX_ALL).and_then(f);
    });
}

/// Open with administrator rights; Windows asks the user first.
pub fn run_as_admin(target: &str) {
    let target = HSTRING::from(target);
    std::thread::spawn(move || unsafe {
        ShellExecuteW(None, w!("runas"), &target, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(n: &str) -> Entry {
        Entry::new(Kind::App, n, n.into(), "")
    }

    fn names(q: &str, all: &[Entry]) -> Vec<String> {
        search(q, all.iter(), 10).into_iter().map(|e| e.name).collect()
    }

    #[test]
    fn best_matches_come_first() {
        let all = [app("Panel de control"), app("Visual Studio Code"), app("Spotify"), app("Código postal")];
        assert_eq!(names("spo", &all), ["Spotify"]);
        assert_eq!(names("cod", &all), ["Código postal", "Visual Studio Code"]);
        assert_eq!(names("vsc", &all), ["Visual Studio Code"]);
        assert_eq!(names("studio code", &all), ["Visual Studio Code"]);
        assert!(names("zzz", &all).is_empty() && names("  ", &all).is_empty());
    }

    #[test]
    fn settings_are_found_by_other_words_and_without_accents() {
        assert_eq!(names("resolucion", &settings())[0], "Pantalla");
        assert_eq!(names("raton", &settings())[0], "Ratón");
        assert_eq!(names("actualizar", &settings())[0], "Windows Update");
    }
}
