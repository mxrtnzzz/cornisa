//! The games installed with Steam, Epic Games and Riot, read from the launchers' own files: nothing is asked of their
//! servers and no account is needed. Steam and the new Epic launcher say when each was last played, and keep portrait
//! covers; Riot's games are dated by their own logs. A game installed through two launchers shows once.

use crate::Pixels;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Launcher {
    Steam,
    Epic,
    Riot,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Game {
    pub name: String,
    pub launcher: Launcher,
    /// What is opened to play it, and with what.
    pub open: String,
    pub args: String,
    /// When it was last played, in seconds since 1970; 0 when nobody knows.
    pub played: u64,
    /// Its portrait cover, when the launcher keeps one.
    pub cover: Option<PathBuf>,
    /// A file whose icon stands for it.
    pub icon: Option<String>,
}

/// Every game found, the last played first.
pub fn installed() -> Vec<Game> {
    let mut found = steam();
    found.extend(epic_beta());
    found.extend(epic());
    found.extend(riot());
    // A game installed through two launchers (VALORANT, with Epic and Riot) is shown once: opened with its own
    // studio's launcher when that is one of them, with a cover if either has one, and played when either last played it.
    let mut all: Vec<Game> = Vec::new();
    for g in found {
        match all.iter_mut().find(|a| a.name.eq_ignore_ascii_case(&g.name)) {
            Some(a) => {
                let played = a.played.max(g.played);
                let cover = a.cover.take().or(g.cover.clone());
                if g.launcher == Launcher::Riot {
                    *a = g;
                }
                a.played = played;
                a.cover = cover;
            }
            None => all.push(g),
        }
    }
    // Stable: those never played keep the launchers' order.
    all.sort_by(|a, b| b.played.cmp(&a.played));
    all
}

/// Seconds since 1970 of a time written as `2026-12-16T21:13:44.0057+00:00`; Epic writes them in UTC.
fn iso_seconds(t: &str) -> Option<u64> {
    let n = |r: std::ops::Range<usize>| t.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (hh, mm, ss) = (n(11..13)?, n(14..16)?, n(17..19)?);
    // Days from 1970-01-01 to that date, by the civil calendar.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + hh * 3600 + mm * 60 + ss).ok()
}

/// The new Epic Games launcher (the beta) keeps a journal of its installs, a copy of the store's catalogue with the
/// games' names and pictures, the pictures themselves by their md5, and when each game was last played.
fn epic_beta() -> Vec<Game> {
    let data = registry_text(w!("Software\\Epic Games\\EpicGamesLauncher"), w!("AppDataPath"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_default()).join("com.epicgames.eglv2"));
    let Ok(journal) = std::fs::read_to_string(data.join("installations.jsonl")) else { return Vec::new() };
    let read = |p: &str| -> serde_json::Value {
        std::fs::read_to_string(data.join(p)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    };
    let catalogue = read("cache\\prod\\catalog-cache.json");
    let played = read("last-played.json");

    // The last line about each install is how it stands; one that was never complete is still downloading.
    let mut installs: Vec<(String, serde_json::Value, bool)> = Vec::new();
    for line in journal.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        let Some(id) = v["installationId"].as_str().map(str::to_string) else { continue };
        let done = v["complete"].as_bool() == Some(true);
        match installs.iter_mut().find(|(i, _, _)| *i == id) {
            Some(slot) => *slot = (id, v, slot.2 || done),
            None => installs.push((id, v, done)),
        }
    }
    let mut out = Vec::new();
    for (_, v, ever_done) in installs {
        if !ever_done || v["deleted"].as_bool() == Some(true) {
            continue;
        }
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let (ns, item, artifact, dir) = (s("namespace"), s("itemId"), s("artifactId"), s("dir"));
        if !Path::new(&dir).is_dir() {
            continue;
        }
        let entry = &catalogue["items"][&item]["item"];
        let Some(name) = entry["title"].as_str().filter(|t| !t.is_empty()) else { continue };
        let tall = entry["keyImages"].as_array().and_then(|k| k.iter().find(|i| i["type"] == "DieselGameBoxTall"));
        let cover = tall.and_then(|i| i["md5"].as_str()).and_then(|md5| {
            ["jpg", "png", "jpeg", "webp"].iter().map(|x| data.join("images").join(format!("{md5}.{x}"))).find(|p| p.is_file())
        });
        let key = format!("{ns}:{item}:{artifact}");
        let when = played.as_object().into_iter().flat_map(|accounts| accounts.values()).filter_map(|a| a[&key].as_str()).filter_map(iso_seconds).max();
        let exe = Path::new(&dir).join(s("launchExecutable").replace('/', "\\"));
        out.push(Game {
            name: name.to_string(),
            launcher: Launcher::Epic,
            open: format!("com.epicgames.launcher://apps/{ns}%3A{item}%3A{artifact}?action=launch&silent=true"),
            args: String::new(),
            played: when.unwrap_or(0),
            cover,
            icon: exe.is_file().then(|| exe.to_string_lossy().into_owned()),
        });
    }
    out
}

/// Starts it, through its launcher.
pub fn play(g: &Game) {
    let (open, args) = (HSTRING::from(&g.open), HSTRING::from(&g.args));
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let args = if args.is_empty() { PCWSTR::null() } else { PCWSTR(args.as_ptr()) };
        ShellExecuteW(None, w!("open"), &open, args, PCWSTR::null(), SW_SHOWNORMAL);
    });
}

/// A cover filling `w` × `h` px: scaled to cover it and cut to it, from the middle.
pub fn cover(path: &Path, w: u32, h: u32) -> Option<Pixels> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let name = HSTRING::from(path.as_os_str());
        let decoder = wic.CreateDecoderFromFilename(&name, None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut fw, mut fh) = (0, 0);
        frame.GetSize(&mut fw, &mut fh).ok()?;
        let k = (w as f32 / fw.max(1) as f32).max(h as f32 / fh.max(1) as f32);
        let (sw, sh) = (((fw as f32 * k).ceil() as u32).max(w), ((fh as f32 * k).ceil() as u32).max(h));
        let scaler = wic.CreateBitmapScaler().ok()?;
        scaler.Initialize(&frame, sw, sh, WICBitmapInterpolationModeFant).ok()?;
        let conv = wic.CreateFormatConverter().ok()?;
        conv.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
        let part = WICRect { X: ((sw - w) / 2) as i32, Y: ((sh - h) / 2) as i32, Width: w as i32, Height: h as i32 };
        let mut data = vec![0u8; (w * h * 4) as usize];
        conv.CopyPixels(&part, w * 4, &mut data).ok()?;
        Some(Pixels { width: w, height: h, data })
    }
}

const GENERIC_READ: windows::Win32::Foundation::GENERIC_ACCESS_RIGHTS = windows::Win32::Foundation::GENERIC_READ;

fn modified(p: &Path) -> u64 {
    std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

fn registry_text(path: PCWSTR, name: PCWSTR) -> Option<String> {
    let mut buf = [0u16; 520];
    let mut len = (buf.len() * 2) as u32;
    unsafe { RegGetValueW(HKEY_CURRENT_USER, path, name, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len)).ok().ok()? };
    Some(String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]))
}

/// The values of a key in Valve's text format: `"key"   "value"` on one line. Nested blocks are not told apart, which
/// is enough for the few keys read here.
fn vdf_values<'a>(text: &'a str, key: &str) -> Vec<&'a str> {
    text.lines()
        .filter_map(|l| {
            let mut parts = l.split('"').skip(1).step_by(2);
            (parts.next()? .eq_ignore_ascii_case(key)).then(|| parts.next()).flatten()
        })
        .collect()
}

/// Steam's own pieces, which are not games.
fn steam_tool(id: &str, name: &str) -> bool {
    const IDS: [&str; 6] = ["228980", "431960", "1070560", "1391110", "1628350", "250820"];
    const WORDS: [&str; 5] = ["Redistributable", "Steamworks", "Proton", "Steam Linux Runtime", "SteamVR"];
    IDS.contains(&id) || WORDS.iter().any(|w| name.contains(w))
}

fn steam() -> Vec<Game> {
    let Some(root) = registry_text(w!("Software\\Valve\\Steam"), w!("SteamPath")) else { return Vec::new() };
    let root = PathBuf::from(root.replace('/', "\\"));
    let folders = std::fs::read_to_string(root.join("steamapps\\libraryfolders.vdf")).unwrap_or_default();
    let mut libraries: Vec<PathBuf> = vdf_values(&folders, "path").into_iter().map(|p| PathBuf::from(p.replace("\\\\", "\\"))).collect();
    if libraries.is_empty() {
        libraries.push(root.clone());
    }
    let mut out = Vec::new();
    for lib in libraries {
        let Ok(entries) = std::fs::read_dir(lib.join("steamapps")) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !(name.starts_with("appmanifest_") && name.ends_with(".acf")) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
            let first = |k: &str| vdf_values(&text, k).first().map(|s| s.to_string());
            let (Some(id), Some(title)) = (first("appid"), first("name")) else { continue };
            if steam_tool(&id, &title) {
                continue;
            }
            let played = first("LastPlayed").and_then(|v| v.parse().ok()).unwrap_or(0);
            out.push(Game {
                name: title,
                launcher: Launcher::Steam,
                open: format!("steam://rungameid/{id}"),
                args: String::new(),
                played,
                cover: steam_cover(&root, &id),
                icon: None,
            });
        }
    }
    out
}

/// Steam's portrait picture of a game: in the newer cache a folder per game, in the older one a file per picture.
fn steam_cover(root: &Path, id: &str) -> Option<PathBuf> {
    let cache = root.join("appcache\\librarycache");
    let old = cache.join(format!("{id}_library_600x900.jpg"));
    if old.is_file() {
        return Some(old);
    }
    let folder = cache.join(id);
    let direct = folder.join("library_600x900.jpg");
    if direct.is_file() {
        return Some(direct);
    }
    // Sometimes one folder further down.
    std::fs::read_dir(&folder).ok()?.flatten().map(|e| e.path().join("library_600x900.jpg")).find(|p| p.is_file())
}

fn epic() -> Vec<Game> {
    let Ok(entries) = std::fs::read_dir("C:\\ProgramData\\Epic\\EpicGamesLauncher\\Data\\Manifests") else { return Vec::new() };
    let mut out = Vec::new();
    for e in entries.flatten() {
        if e.path().extension().is_none_or(|x| x != "item") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let games = v["AppCategories"].as_array().is_none_or(|c| c.iter().any(|c| c == "games"));
        if !games || v["bIsIncompleteInstall"].as_bool() == Some(true) || s("DisplayName").is_empty() {
            continue;
        }
        let exe = Path::new(&s("InstallLocation")).join(s("LaunchExecutable"));
        out.push(Game {
            name: s("DisplayName"),
            launcher: Launcher::Epic,
            open: format!(
                "com.epicgames.launcher://apps/{}%3A{}%3A{}?action=launch&silent=true",
                s("CatalogNamespace"),
                s("CatalogItemId"),
                s("AppName")
            ),
            args: String::new(),
            played: 0,
            cover: None,
            icon: exe.is_file().then(|| exe.to_string_lossy().into_owned()),
        });
    }
    out
}

fn riot() -> Vec<Game> {
    let base = Path::new("C:\\ProgramData\\Riot Games");
    let installs = std::fs::read_to_string(base.join("RiotClientInstalls.json")).unwrap_or_default();
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&installs) else { return Vec::new() };
    let Some(client) = v["rc_default"].as_str().or(v["rc_live"].as_str()) else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(base.join("Metadata")) else { return Vec::new() };
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let mut out = Vec::new();
    for e in entries.flatten() {
        let folder = e.file_name().to_string_lossy().into_owned();
        let Some(product) = folder.strip_suffix(".live") else { continue };
        let (name, log) = match product {
            "valorant" => ("VALORANT", Some(PathBuf::from(&local).join("VALORANT\\Saved\\Logs\\ShooterGame.log"))),
            "league_of_legends" => ("League of Legends", None),
            "bacon" => ("Legends of Runeterra", None),
            "lion" => ("2XKO", None),
            _ => continue,
        };
        let settings = std::fs::read_to_string(e.path().join(format!("{folder}.product_settings.yaml"))).unwrap_or_default();
        let install = settings
            .lines()
            .find_map(|l| l.trim().strip_prefix("product_install_full_path:"))
            .map(|p| PathBuf::from(p.trim().trim_matches('"').replace('/', "\\")));
        // League writes a log for every game it plays.
        let log = log.or_else(|| install.as_ref().filter(|_| product == "league_of_legends").map(|p| p.join("Logs\\GameLogs")));
        let icon = e.path().join(format!("{folder}.ico"));
        out.push(Game {
            name: name.to_string(),
            launcher: Launcher::Riot,
            open: client.replace('/', "\\"),
            args: format!("--launch-product={product} --launch-patchline=live"),
            played: log.as_deref().map_or(0, modified),
            cover: None,
            icon: icon.is_file().then(|| icon.to_string_lossy().into_owned()),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valve_text_is_read() {
        let t = "\"AppState\"\n{\n\t\"appid\"\t\t\"960090\"\n\t\"name\"\t\t\"Bloons TD 6\"\n\t\"LastPlayed\"\t\t\"1797417740\"\n}";
        assert_eq!(vdf_values(t, "name"), ["Bloons TD 6"]);
        assert_eq!(vdf_values(t, "lastplayed"), ["1797417740"]);
        assert!(steam_tool("228980", "Steamworks Common Redistributables"));
        assert!(!steam_tool("960090", "Bloons TD 6"));
    }

    #[test]
    fn epic_times_are_read() {
        assert_eq!(iso_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(iso_seconds("2026-12-16T21:13:44.005775100+00:00"), Some(1_797_455_624));
    }

    #[test]
    #[ignore = "reads this computer's launchers"]
    fn games_here() {
        unsafe { _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        for g in installed() {
            println!("{:?} {} played {} cover {:?} icon {:?}", g.launcher, g.name, g.played, g.cover, g.icon);
            if let Some(c) = &g.cover {
                assert!(cover(c, 160, 228).is_some());
            }
        }
    }
}
