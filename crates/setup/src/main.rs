//! Installs Cornisa for the current user, and removes it again. No administrator rights: a folder of
//! its own, shortcuts and, to open with Windows, a task.
//!
//! The installed copy of this program is the uninstaller. `--quiet` asks nothing.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod dialog;

use cornisa_config::Config;
use cornisa_shell::windows_list::{exe_path, process_id};
use cornisa_shell::{autostart, guard};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use windows::core::GUID;
use windows::Win32::Foundation::{CloseHandle, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::{
    OpenProcess, TerminateProcess, WaitForSingleObject, CREATE_NO_WINDOW, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::Shell::{FOLDERID_Programs, FOLDERID_UserProgramFiles};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};

type Outcome<T = ()> = Result<T, String>;

const BAR: &str = "cornisa.exe";
const GUARDIAN: &str = "cornisa-guardian.exe";
const REMOVER: &str = "desinstalar.exe";
const PAYLOAD: [(&str, &[u8]); 2] = [
    (BAR, include_bytes!(concat!(env!("OUT_DIR"), "/cornisa.exe"))),
    (GUARDIAN, include_bytes!(concat!(env!("OUT_DIR"), "/cornisa-guardian.exe"))),
];
/// Files, the file manager made from RustyFiles, in a folder of its own beside the bar.
const FILES_DIR: &str = "Files";
const FILES_EXE: &str = "rustyfiles.exe";
const FILES: [(&str, &[u8]); 2] = [
    (FILES_EXE, include_bytes!(concat!(env!("OUT_DIR"), "/rustyfiles.exe"))),
    ("directlook.exe", include_bytes!(concat!(env!("OUT_DIR"), "/directlook.exe"))),
];
/// Everything Cornisa may write in its data folder. Nothing else there is touched.
const DATA: [&str; 6] =
    ["config.json", "config.json.new", "config.con-errores.json", "taskbar-original.txt", cornisa_config::LOG, cornisa_config::OLD_LOG];

struct Places {
    app: PathBuf,
    /// The Start menu's folder.
    menu: PathBuf,
    data: PathBuf,
}

impl Places {
    fn find() -> Option<Self> {
        let data = Config::folder()?;
        // For trying it out without touching the real ones.
        if let Some(own) = std::env::var_os("CORNISA_SETUP_DIR").map(PathBuf::from) {
            return Some(Self { app: own.join("app"), menu: own.join("menu"), data });
        }
        let known = |id: &GUID| autostart::known_folder(id);
        Some(Self { app: known(&FOLDERID_UserProgramFiles)?.join("Cornisa"), menu: known(&FOLDERID_Programs)?, data })
    }

    fn links(&self) -> [PathBuf; 2] {
        ["Cornisa.lnk", "Desinstalar Cornisa.lnk"].map(|n| self.menu.join(n))
    }

    fn files(&self) -> PathBuf {
        self.app.join(FILES_DIR)
    }

    fn files_link(&self) -> PathBuf {
        self.menu.join("Files.lnk")
    }

    /// Its shortcut's name before it was called Files.
    fn old_files_link(&self) -> PathBuf {
        self.menu.join("Cornisa Files.lnk")
    }
}

fn main() {
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |a: &str| args.iter().any(|v| v == a);
    let me = std::env::current_exe().unwrap_or_default();
    let removing = has("--uninstall") || me.file_name().is_some_and(|n| n.eq_ignore_ascii_case(REMOVER));
    let done = match Places::find() {
        None => Err("Windows no dice dónde están tus carpetas.".into()),
        Some(p) if removing => uninstall(&p, &me, has("--quiet")),
        Some(p) => install(&p, &me, has("--quiet")),
    };
    if let Err(e) = done {
        eprintln!("cornisa-setup: {e}");
        if !has("--quiet") {
            dialog::failed(&e);
        }
        std::process::exit(1);
    }
}

fn install(p: &Places, me: &Path, quiet: bool) -> Outcome {
    if PAYLOAD.iter().any(|(_, bytes)| bytes.is_empty()) {
        return Err("Este instalador está vacío. Créalo con tools\\instalador.ps1.".into());
    }
    let update = p.app.join(BAR).exists();
    let mut start = autostart::exists() || !update;
    let carries_files = FILES.iter().all(|(_, bytes)| !bytes.is_empty());
    let had_files = p.files().join(FILES_EXE).exists();
    // A first install takes the folders; an update leaves them where the user put them.
    let mut files_open_folders = !had_files || files_say(p, "--cornisa-is-default");
    if !quiet {
        let version = env!("CARGO_PKG_VERSION");
        let (title, button) = if update {
            (format!("Actualizar Cornisa a la versión {version}"), "Actualizar")
        } else {
            (format!("Instalar Cornisa {version}"), "Instalar")
        };
        let mut text = format!(
            "Se instala solo para ti, en {}. No pide permisos de administrador.\n\n\
             Si Cornisa está abierta, se cerrará y volverá a abrirse. Tus ajustes se conservan.",
            p.app.display()
        );
        if carries_files {
            text += "\n\nTrae Files, un explorador de archivos con el aspecto de Cornisa hecho a partir de RustyFiles.";
        }
        let choice = carries_files.then_some(dialog::Choice {
            yes: "Abrir las carpetas con Files",
            no: "Seguir con el Explorador de Windows",
            picked: files_open_folders,
        });
        match dialog::ask(&title, &text, button, "Iniciar Cornisa con Windows", start, choice) {
            Some(a) => (start, files_open_folders) = (a.ticked, a.yes),
            None => return Ok(()),
        }
    }
    close_cornisa()?;
    put(p, me)?;
    if carries_files {
        close_files(p);
        put_files(p)?;
        if files_open_folders {
            if !files_say(p, "--cornisa-default") {
                return Err("Files está instalado, pero no se ha podido hacer explorador predeterminado.".into());
            }
        } else if had_files {
            files_say(p, "--cornisa-explorer");
        }
    }
    let task = autostart::set(start.then_some(p.app.join(BAR).as_path()));
    // It opens even when the task fails: the old one has been closed.
    let run = Command::new(p.app.join(BAR)).current_dir(&p.app).spawn();
    run.map_err(|e| format!("Cornisa está instalada, pero no se abre: {e}"))?;
    task.map_err(|e| format!("Cornisa está instalada, pero no se ha podido cambiar su inicio con Windows: {e}"))
}

/// The files and the shortcuts of the Start menu.
fn put(p: &Places, me: &Path) -> Outcome {
    let failed = |e: std::io::Error| format!("No se puede escribir en {}: {e}", p.app.display());
    std::fs::create_dir_all(&p.app).map_err(failed)?;
    std::fs::create_dir_all(&p.menu).map_err(failed)?;
    for (name, bytes) in PAYLOAD {
        replace(&p.app.join(name), bytes).map_err(failed)?;
    }
    let remover = p.app.join(REMOVER);
    if me != remover {
        replace(&remover, &std::fs::read(me).map_err(failed)?).map_err(failed)?;
    }
    let [open, remove] = p.links();
    autostart::shortcut(&open, &p.app.join(BAR), "Barra de Cornisa")
        .and_then(|_| autostart::shortcut(&remove, &remover, "Quitar Cornisa de este PC"))
        .map_err(|e| format!("No se pueden crear los accesos directos: {e}"))
}

/// Files' programs and its shortcut in the Start menu.
fn put_files(p: &Places) -> Outcome {
    let failed = |e: std::io::Error| format!("No se puede escribir en {}: {e}", p.files().display());
    std::fs::create_dir_all(p.files()).map_err(failed)?;
    for (name, bytes) in FILES {
        replace(&p.files().join(name), bytes).map_err(failed)?;
    }
    let _ = std::fs::remove_file(p.old_files_link());
    autostart::shortcut(&p.files_link(), &p.files().join(FILES_EXE), "Explorador de archivos de Cornisa")
        .map_err(|e| format!("No se puede crear el acceso directo de Files: {e}"))
}

/// Runs Files with one of its installer switches; true when it ends well.
fn files_say(p: &Places, what: &str) -> bool {
    let exe = p.files().join(FILES_EXE);
    exe.exists()
        && Command::new(&exe)
            .arg(what)
            .current_dir(std::env::temp_dir())
            .creation_flags(CREATE_NO_WINDOW.0)
            .status()
            .is_ok_and(|s| s.success())
}

/// Ends Files' programs that run from its folder: their files cannot be replaced or deleted while they run.
fn close_files(p: &Places) {
    let folder = p.files().to_string_lossy().to_lowercase();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        while more {
            let ours = exe_path(e.th32ProcessID).is_some_and(|x| x.to_lowercase().starts_with(&folder));
            if ours {
                if let Ok(h) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, e.th32ProcessID) {
                    let _ = TerminateProcess(h, 0);
                    let _ = WaitForSingleObject(h, 4000);
                    let _ = CloseHandle(h);
                }
            }
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
}

/// Beside the old one and then swapped, so it is never half written. A program that has just ended,
/// or an antivirus, can hold the old one for a moment.
fn replace(to: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let next = to.with_extension("new");
    std::fs::write(&next, bytes)?;
    patiently(|| std::fs::rename(&next, to)).inspect_err(|_| _ = std::fs::remove_file(&next))
}

fn patiently(mut f: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    let since = Instant::now();
    loop {
        match f() {
            Err(_) if since.elapsed() < Duration::from_secs(4) => std::thread::sleep(Duration::from_millis(100)),
            r => return r,
        }
    }
}

fn uninstall(p: &Places, me: &Path, quiet: bool) -> Outcome {
    let mut data = true;
    if !quiet {
        let text = "Se cerrará y volverá la barra de Windows.";
        match dialog::ask("Quitar Cornisa de este PC", text, "Desinstalar", "Borrar también mis ajustes y apps fijadas", data, None) {
            Some(a) => data = a.ticked,
            None => return Ok(()),
        }
    }
    close_cornisa()?;
    // If some earlier run ended badly, this puts Windows' taskbar back as it was.
    if let Ok(mut g) = Command::new(p.app.join(GUARDIAN)).spawn() {
        let _ = g.wait();
    }
    take_away(p, data)?;
    if !quiet {
        dialog::done("Cornisa ya no está en este PC");
    }
    // A program cannot delete itself while it runs.
    if me.starts_with(&p.app) {
        let line = format!("/d /c \"ping -n 3 127.0.0.1 >nul & del /q \"{}\" & rd \"{}\"\"", me.display(), p.app.display());
        let gone = Command::new("cmd.exe").raw_arg(line).current_dir(std::env::temp_dir()).creation_flags(CREATE_NO_WINDOW.0).spawn();
        gone.map_err(|e| format!("Queda por borrar {}: {e}", p.app.display()))?;
    } else {
        let _ = std::fs::remove_file(p.app.join(REMOVER));
        let _ = std::fs::remove_dir(&p.app);
    }
    Ok(())
}

/// Everything except the uninstaller itself. Only what Cornisa made: the folders go if they end empty.
fn take_away(p: &Places, data: bool) -> Outcome {
    autostart::set(None).map_err(|e| format!("No se puede quitar del inicio de Windows: {e}"))?;
    // Files first gives folders back to Explorer, while it is still there to do it.
    if p.files().join(FILES_EXE).exists() {
        close_files(p);
        files_say(p, "--cornisa-uninstall");
        close_files(p);
        for f in FILES.map(|(n, _)| p.files().join(n)).iter().chain([&p.files_link(), &p.old_files_link()]).filter(|f| f.exists()) {
            patiently(|| std::fs::remove_file(f)).map_err(|e| format!("No se puede borrar {}: {e}", f.display()))?;
        }
        let _ = std::fs::remove_dir(p.files());
    }
    let mut files: Vec<PathBuf> = p.links().into();
    files.extend([BAR, GUARDIAN].map(|n| p.app.join(n)));
    if data {
        files.extend(DATA.map(|n| p.data.join(n)));
    }
    for f in files.iter().filter(|f| f.exists()) {
        patiently(|| std::fs::remove_file(f)).map_err(|e| format!("No se puede borrar {}: {e}", f.display()))?;
    }
    if data {
        let _ = std::fs::remove_dir(&p.data);
    }
    Ok(())
}

/// Ask Cornisa to close, and wait until its guardian has given Windows' taskbar back.
fn close_cornisa() -> Outcome {
    let busy = || "Cornisa está abierta y no se cierra. Ciérrala con clic derecho › Salir de Cornisa e inténtalo otra vez.".to_owned();
    unsafe {
        if let Ok(bar) = FindWindowW(guard::BAR_CLASS, None) {
            let process = OpenProcess(PROCESS_SYNCHRONIZE, false, process_id(bar)).map_err(|_| busy())?;
            let _ = PostMessageW(Some(bar), WM_CLOSE, WPARAM(0), LPARAM(0));
            let ended = WaitForSingleObject(process, 8000) == WAIT_OBJECT_0;
            let _ = CloseHandle(process);
            if !ended {
                return Err(busy());
            }
        }
        let since = Instant::now();
        while FindWindowW(guard::GUARDIAN_CLASS, None).is_ok() {
            if since.elapsed() > Duration::from_secs(8) {
                return Err(busy());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_put_is_taken_away_and_nothing_else() {
        let root = std::env::temp_dir().join(format!("cornisa-setup-{}", std::process::id()));
        let p = Places { app: root.join("app"), menu: root.join("menu"), data: root.join("data") };
        std::fs::create_dir_all(&p.data).unwrap();
        // The only test here that looks at it. Keeps the real task out of this.
        unsafe { std::env::set_var("CORNISA_DATA_DIR", &p.data) };
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let me = root.join("setup.exe");
        std::fs::write(&me, "setup").unwrap();

        put(&p, &me).unwrap();
        put(&p, &me).unwrap();
        autostart::set(Some(&p.app.join(BAR))).unwrap();
        std::fs::write(p.data.join("config.json"), "{}").unwrap();
        std::fs::write(p.menu.join("Otra.lnk"), "x").unwrap();
        assert!(p.links().iter().all(|l| l.exists()) && p.app.join(GUARDIAN).exists() && autostart::exists());
        assert_eq!(std::fs::read_dir(&p.app).unwrap().count(), 3);

        take_away(&p, false).unwrap();
        assert!(p.data.join("config.json").exists() && !autostart::exists());
        std::fs::write(p.data.join("mio.txt"), "x").unwrap();
        take_away(&p, true).unwrap();
        let left = |d: &Path| std::fs::read_dir(d).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        assert_eq!((left(&p.app), left(&p.menu), left(&p.data)), (vec![REMOVER.into()], vec!["Otra.lnk".into()], vec!["mio.txt".into()]));
        std::fs::remove_dir_all(root).unwrap();
    }
}
