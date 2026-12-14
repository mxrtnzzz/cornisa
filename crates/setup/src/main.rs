//! Installs Cornisa for the current user, and removes it again. No administrator rights: a folder of
//! its own, shortcuts and, to open with Windows, a task.
//!
//! The installed copy of this program is the uninstaller. `--quiet` asks nothing.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod dialog;

use cornisa_config::Config;
use cornisa_shell::windows_list::process_id;
use cornisa_shell::{autostart, guard};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use windows::core::GUID;
use windows::Win32::Foundation::{CloseHandle, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, CREATE_NO_WINDOW, PROCESS_SYNCHRONIZE};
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
    if !quiet {
        let version = env!("CARGO_PKG_VERSION");
        let (title, button) = if update {
            (format!("Actualizar Cornisa a la versión {version}"), "Actualizar")
        } else {
            (format!("Instalar Cornisa {version}"), "Instalar")
        };
        let text = format!(
            "Se instala solo para ti, en {}. No pide permisos de administrador.\n\n\
             Si Cornisa está abierta, se cerrará y volverá a abrirse. Tus ajustes se conservan.",
            p.app.display()
        );
        match dialog::ask(&title, &text, button, "Iniciar Cornisa con Windows", start) {
            Some(checked) => start = checked,
            None => return Ok(()),
        }
    }
    close_cornisa()?;
    put(p, me)?;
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
        match dialog::ask("Quitar Cornisa de este PC", text, "Desinstalar", "Borrar también mis ajustes y apps fijadas", data) {
            Some(checked) => data = checked,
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
