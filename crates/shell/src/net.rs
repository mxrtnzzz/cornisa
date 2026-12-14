//! Network connection and radio switches (Wi-Fi, Bluetooth), kept up to date by Windows events.
//! Windows answers these slowly at times, so everything is read on background threads.

use crate::notify::Listeners;
use std::sync::{Mutex, Once};
use windows::core::Result;
use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Foundation::TypedEventHandler;
use windows::Networking::Connectivity::{
    NetworkConnectivityLevel, NetworkInformation, NetworkStatusChangedEventHandler,
};
use windows::Win32::Foundation::HWND;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Link {
    #[default]
    None,
    Wired,
    /// Signal, 0..=5 bars.
    Wifi(u8),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Switch {
    Wifi,
    Bluetooth,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Net {
    pub link: Link,
    pub name: String,
    pub internet: bool,
    /// The radios this computer has, and whether they are on.
    pub switches: Vec<(Switch, bool)>,
}

static STATE: Mutex<Net> = Mutex::new(Net { link: Link::None, name: String::new(), internet: false, switches: Vec::new() });
static RADIOS: Mutex<Vec<Radio>> = Mutex::new(Vec::new());

pub fn state() -> Net {
    STATE.lock().unwrap().clone()
}

static LISTENERS: Listeners = Listeners::new();

/// `listener` gets `message` on every change. Starts reading with the first listener.
pub fn listen(listener: HWND, message: u32) {
    static START: Once = Once::new();
    LISTENERS.add(listener, message);
    LISTENERS.tell(0);
    START.call_once(|| {
        std::thread::spawn(|| {
            read_link();
            LISTENERS.tell(0);
            let _ = NetworkInformation::NetworkStatusChanged(&NetworkStatusChangedEventHandler::new(|_| {
                read_link();
                LISTENERS.tell(0);
                Ok(())
            }));
            if let Err(e) = find_radios() {
                cornisa_config::note!("cornisa: no radio switches: {e}");
            }
            read_switches();
            LISTENERS.tell(0);
        });
    });
}

fn read_link() {
    let read = || -> Result<(Link, String, bool)> {
        let p = NetworkInformation::GetInternetConnectionProfile()?;
        let wifi = p.IsWlanConnectionProfile()?;
        let link = if wifi { Link::Wifi(p.GetSignalBars().and_then(|b| b.Value()).unwrap_or(5)) } else { Link::Wired };
        let internet = p.GetNetworkConnectivityLevel()? == NetworkConnectivityLevel::InternetAccess;
        Ok((link, p.ProfileName()?.to_string(), internet))
    };
    // No profile means no connection, which Windows reports as an error.
    let (link, name, internet) = read().unwrap_or_default();
    let mut s = STATE.lock().unwrap();
    (s.link, s.name, s.internet) = (link, name, internet);
}

fn kind(r: &Radio) -> Option<Switch> {
    match r.Kind().ok()? {
        RadioKind::WiFi => Some(Switch::Wifi),
        RadioKind::Bluetooth => Some(Switch::Bluetooth),
        _ => None,
    }
}

fn find_radios() -> Result<()> {
    let mut found = Vec::new();
    for r in Radio::GetRadiosAsync()?.join()? {
        if kind(&r).is_some() {
            r.StateChanged(&TypedEventHandler::new(|_, _| {
                read_switches();
                LISTENERS.tell(0);
                Ok(())
            }))?;
            found.push(r);
        }
    }
    *RADIOS.lock().unwrap() = found;
    Ok(())
}

fn read_switches() {
    let radios = RADIOS.lock().unwrap().clone();
    let list = radios.iter().filter_map(|r| Some((kind(r)?, r.State().ok()? == RadioState::On))).collect();
    STATE.lock().unwrap().switches = list;
}

pub fn set_switch(which: Switch, on: bool) {
    std::thread::spawn(move || {
        let radios = RADIOS.lock().unwrap().clone();
        for r in radios.iter().filter(|r| kind(r) == Some(which)) {
            let state = if on { RadioState::On } else { RadioState::Off };
            if let Err(e) = r.SetStateAsync(state).and_then(|a| a.join()) {
                cornisa_config::note!("cornisa: radio not switched: {e}");
            }
        }
    });
}
