//! The weather from Open-Meteo (free, no account), for the city the user wrote in the settings or, without one, for where Windows
//! says the computer is. That place is rounded to about ten kilometres before it leaves the computer, and it is only asked for
//! when Windows lets desktop apps know it: asking otherwise makes Windows show a notice every time. Asked again every half hour,
//! on a thread of its own.

use crate::notify::Listeners;
use serde_json::Value;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::Duration;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Devices::Geolocation::{GeolocationAccessStatus, Geolocator, PositionAccuracy};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Registry::{RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

const EVERY: Duration = Duration::from_secs(30 * 60);
/// After a failure (no network yet, for one).
const SOON: Duration = Duration::from_secs(2 * 60);

#[derive(Clone, Debug, PartialEq)]
pub struct Weather {
    /// °C
    pub now: f32,
    pub high: f32,
    pub low: f32,
    /// WMO weather code.
    pub code: u32,
    pub day: bool,
    /// The city's name as Open-Meteo knows it; `None` for Windows' place.
    pub place: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Waiting,
    /// No city in the settings, and Windows does not let desktop apps know where the computer is.
    NoPlace,
    /// Open-Meteo knows no city of that name.
    UnknownCity(String),
    Ready(Weather),
}

static STATE: Mutex<State> = Mutex::new(State::Waiting);
static LISTENERS: Listeners = Listeners::new();
static CITY: Mutex<Option<String>> = Mutex::new(None);
/// Wakes the thread before its half hour is up, when the city changed.
static WAKE: Mutex<Option<Sender<()>>> = Mutex::new(None);

pub fn state() -> State {
    STATE.lock().unwrap().clone()
}

/// The city of the settings; `None` or empty for Windows' place.
pub fn set_city(city: Option<&str>) {
    let city = city.map(str::trim).filter(|c| !c.is_empty()).map(String::from);
    let mut now = CITY.lock().unwrap();
    if *now != city {
        *now = city;
        if let Some(w) = WAKE.lock().unwrap().as_ref() {
            let _ = w.send(());
        }
    }
}

/// `listener` gets `message` on every change. Starts asking with the first listener.
pub fn listen(listener: HWND, message: u32) {
    LISTENERS.add(listener, message);
    let mut wake = WAKE.lock().unwrap();
    if wake.is_some() {
        return;
    }
    let (send, woken) = channel();
    *wake = Some(send);
    let _ = std::thread::Builder::new().name("weather".into()).spawn(move || {
        unsafe { _ = CoInitializeEx(None, COINIT_MULTITHREADED) };
        loop {
            let city = CITY.lock().unwrap().clone();
            let next = match ask(city.as_deref()) {
                Ok(s) => {
                    set(s);
                    EVERY
                }
                Err(e) => {
                    cornisa_config::note!("cornisa: no weather: {e}");
                    SOON
                }
            };
            if let Err(RecvTimeoutError::Disconnected) = woken.recv_timeout(next) {
                return;
            }
        }
    });
}

fn ask(city: Option<&str>) -> Result<State, String> {
    let (lat, lon, place) = match city {
        Some(c) => match geocode(c)? {
            Some((lat, lon, name)) => (lat, lon, Some(name)),
            None => return Ok(State::UnknownCity(c.into())),
        },
        None => match place() {
            Some((lat, lon)) => (lat, lon, None),
            None => return Ok(State::NoPlace),
        },
    };
    let mut w = fetch(lat, lon)?;
    w.place = place;
    Ok(State::Ready(w))
}

fn set(s: State) {
    let mut now = STATE.lock().unwrap();
    if *now != s {
        *now = s;
        drop(now);
        LISTENERS.tell(0);
    }
}

/// The body of an HTTPS address, through WinHTTP. (WinRT's HttpClient fails on some computers with a security error where
/// WinHTTP, curl and PowerShell do not.)
fn get(url: &str) -> Result<String, String> {
    let rest = url.strip_prefix("https://").ok_or("not https")?;
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let wide = |s: &str| HSTRING::from(s);
    let (host, path) = (wide(host), wide(if path.is_empty() { "/" } else { path }));
    unsafe {
        let session = WinHttpOpen(w!("Cornisa"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
        if session.is_null() {
            return Err(windows::core::Error::from_thread().to_string());
        }
        let connect = WinHttpConnect(session, &host, INTERNET_DEFAULT_HTTPS_PORT, 0);
        let request = if connect.is_null() {
            std::ptr::null_mut()
        } else {
            WinHttpOpenRequest(connect, w!("GET"), &path, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE)
        };
        let body = (|| -> windows::core::Result<Vec<u8>> {
            if request.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            WinHttpSendRequest(request, None, None, 0, 0, 0)?;
            WinHttpReceiveResponse(request, std::ptr::null_mut())?;
            let mut body = Vec::new();
            loop {
                let mut ready = 0u32;
                WinHttpQueryDataAvailable(request, &mut ready)?;
                if ready == 0 {
                    return Ok(body);
                }
                let at = body.len();
                body.resize(at + ready as usize, 0);
                let mut read = 0u32;
                WinHttpReadData(request, body[at..].as_mut_ptr() as *mut _, ready, &mut read)?;
                body.truncate(at + read as usize);
            }
        })();
        for h in [request, connect, session] {
            if !h.is_null() {
                let _ = WinHttpCloseHandle(h);
            }
        }
        String::from_utf8(body.map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }
}

/// For a URL: letters and digits as they are, the rest as UTF-8 bytes in hexadecimal.
fn escape(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// A city's place and name, or `None` when Open-Meteo knows none of that name.
fn geocode(city: &str) -> Result<Option<(f64, f64, String)>, String> {
    let text = get(&format!("https://geocoding-api.open-meteo.com/v1/search?name={}&count=1&language=es&format=json", escape(city)))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let r = &v["results"][0];
    Ok((|| Some((r["latitude"].as_f64()?, r["longitude"].as_f64()?, r["name"].as_str()?.to_string())))())
}

/// Whether Windows lets desktop apps know where the computer is: the switches of Settings › Privacy › Location, for the computer
/// and for this user.
fn place_allowed() -> bool {
    let read = |root: HKEY, path: PCWSTR| -> Option<String> {
        let mut buf = [0u16; 16];
        let mut len = (buf.len() * 2) as u32;
        let r = unsafe { RegGetValueW(root, path, w!("Value"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len)) };
        r.is_ok().then(|| String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]))
    };
    let store = w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\location");
    let desktop = w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\location\\NonPackaged");
    let denied = |v: Option<String>| v.is_some_and(|v| v.eq_ignore_ascii_case("Deny"));
    !denied(read(HKEY_LOCAL_MACHINE, store)) && !denied(read(HKEY_CURRENT_USER, store)) && !denied(read(HKEY_CURRENT_USER, desktop))
}

/// Where the computer is, rounded to a tenth of a degree.
fn place() -> Option<(f64, f64)> {
    if !place_allowed() {
        return None;
    }
    let allowed = Geolocator::RequestAccessAsync().and_then(|a| a.join()).ok()?;
    if allowed != GeolocationAccessStatus::Allowed {
        return None;
    }
    let g = Geolocator::new().ok()?;
    let _ = g.SetDesiredAccuracy(PositionAccuracy::Default);
    let p = g.GetGeopositionAsync().and_then(|a| a.join()).ok()?.Coordinate().ok()?.Point().ok()?.Position().ok()?;
    let round = |v: f64| (v * 10.0).round() / 10.0;
    Some((round(p.Latitude), round(p.Longitude)))
}

fn fetch(lat: f64, lon: f64) -> Result<Weather, String> {
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat:.1}&longitude={lon:.1}&current=temperature_2m,weather_code,is_day\
         &daily=temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=1"
    );
    let text = get(&url)?;
    // Open-Meteo answers a refusal (too many requests, a fault of its own) as {"error": true, "reason": …}.
    parse(&text).ok_or_else(|| format!("an answer of another shape: {}", text.chars().take(160).collect::<String>()))
}

fn parse(text: &str) -> Option<Weather> {
    let v: Value = serde_json::from_str(text).ok()?;
    let (c, d) = (&v["current"], &v["daily"]);
    Some(Weather {
        now: c["temperature_2m"].as_f64()? as f32,
        code: c["weather_code"].as_u64()? as u32,
        day: c["is_day"].as_u64().unwrap_or(1) == 1,
        high: d["temperature_2m_max"][0].as_f64()? as f32,
        low: d["temperature_2m_min"][0].as_f64()? as f32,
        place: None,
    })
}

/// In Spanish, like the rest of Cornisa's words.
pub fn describe(code: u32) -> &'static str {
    match code {
        0 => "Despejado",
        1 => "Casi despejado",
        2 => "Parcialmente nublado",
        3 => "Nublado",
        45 | 48 => "Niebla",
        51..=57 => "Llovizna",
        61 | 63 | 80 | 81 => "Lluvia",
        65 | 82 => "Lluvia fuerte",
        66 | 67 => "Lluvia helada",
        71..=77 | 85 | 86 => "Nieve",
        95..=99 => "Tormenta",
        _ => "—",
    }
}

/// A picture for the weather, as a colour emoji; the night has its own for a clear sky.
pub fn emoji(code: u32, day: bool) -> &'static str {
    match code {
        0 if day => "\u{2600}\u{fe0f}",
        0 => "\u{1f319}",
        1 if day => "\u{1f324}\u{fe0f}",
        1 => "\u{1f319}",
        2 => "\u{26c5}",
        3 => "\u{2601}\u{fe0f}",
        45 | 48 => "\u{1f32b}\u{fe0f}",
        51..=57 | 80 | 81 if day => "\u{1f326}\u{fe0f}",
        51..=67 | 80..=82 => "\u{1f327}\u{fe0f}",
        71..=77 | 85 | 86 => "\u{1f328}\u{fe0f}",
        95..=99 => "\u{26c8}\u{fe0f}",
        _ => "\u{1f321}\u{fe0f}",
    }
}

/// A plain symbol for the weather, of one colour, as the symbols of Apple's widgets: drawn with Segoe UI Symbol.
pub fn symbol(code: u32, day: bool) -> &'static str {
    match code {
        0 | 1 if day => "\u{2600}",
        0 | 1 => "\u{263e}",
        2 if day => "\u{26c5}",
        2 | 3 => "\u{2601}",
        45 | 48 => "\u{2261}",
        51..=67 | 80..=82 => "\u{26c6}",
        71..=77 | 85 | 86 => "\u{2744}",
        95..=99 => "\u{26c8}",
        _ => "\u{2601}",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_open_meteo() {
        let t = r#"{"current":{"temperature_2m":11.3,"weather_code":2,"is_day":0},
                    "daily":{"temperature_2m_max":[14.1],"temperature_2m_min":[5.9]}}"#;
        let w = parse(t).expect("parsed");
        assert_eq!(w, Weather { now: 11.3, high: 14.1, low: 5.9, code: 2, day: false, place: None });
        assert_eq!(describe(w.code), "Parcialmente nublado");
    }

    #[test]
    #[ignore = "asks Open-Meteo over the network"]
    fn a_city_has_weather() {
        // As on the weather's own thread.
        unsafe { _ = CoInitializeEx(None, COINIT_MULTITHREADED) };
        match ask(Some("Madrid")) {
            Ok(State::Ready(w)) => assert_eq!(w.place.as_deref(), Some("Madrid")),
            other => panic!("{other:?}"),
        }
        assert_eq!(ask(Some("Qwxzqwxz")), Ok(State::UnknownCity("Qwxzqwxz".into())));
    }

    #[test]
    fn cities_are_escaped_for_the_url() {
        assert_eq!(escape("Madrid"), "Madrid");
        assert_eq!(escape("A Coruña"), "A%20Coru%C3%B1a");
        assert_eq!(escape("x&y=1"), "x%26y%3D1");
    }
}
