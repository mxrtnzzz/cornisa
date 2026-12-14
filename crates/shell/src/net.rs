//! Network connection and radio switches (Wi-Fi, Bluetooth), kept up to date by Windows events.
//! Windows answers these slowly at times, so everything is read on background threads.

use crate::bluetooth::{self, Device};
use crate::notify::Listeners;
use crate::wifi::{self, Network};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, Once, OnceLock};
use std::time::Duration;
use windows::core::Result;
use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Foundation::TypedEventHandler;
use windows::Networking::Connectivity::{
    NetworkConnectivityLevel, NetworkInformation, NetworkStatusChangedEventHandler,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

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

/// What is in reach. Only read while the user looks at it.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Found<T> {
    #[default]
    Looking,
    /// Windows will not say without permission.
    Denied,
    All(Vec<T>),
}

impl<T> Found<T> {
    pub fn all(&self) -> &[T] {
        match self {
            Found::All(v) => v,
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Attempt {
    Going,
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Net {
    pub link: Link,
    pub name: String,
    pub internet: bool,
    /// The radios this computer has, and whether they are on.
    pub switches: Vec<(Switch, bool)>,
    pub networks: Found<Network>,
    pub devices: Found<Device>,
    /// The network or device last asked for, until it answers.
    pub attempt: Option<(String, Attempt)>,
}

static STATE: Mutex<Net> = Mutex::new(Net {
    link: Link::None,
    name: String::new(),
    internet: false,
    switches: Vec::new(),
    networks: Found::Looking,
    devices: Found::Looking,
    attempt: None,
});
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
        if pretend() {
            *STATE.lock().unwrap() = made_up();
            return LISTENERS.tell(0);
        }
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
    if pretend() {
        return change(|s| s.switches.iter_mut().filter(|(w, _)| *w == which).for_each(|w| w.1 = on));
    }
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

fn change(f: impl FnOnce(&mut Net)) {
    let mut s = STATE.lock().unwrap();
    let before = s.clone();
    f(&mut s);
    let same = *s == before;
    drop(s);
    if !same {
        LISTENERS.tell(0);
    }
}

/// Counts the times the user changed what they look at.
static TURN: AtomicU32 = AtomicU32::new(0);

/// Keep the list of networks or devices up to date while it is on show. `None`: no longer.
pub fn watch(what: Option<Switch>) {
    let turn = TURN.fetch_add(1, Relaxed) + 1;
    let Some(which) = what else { return };
    change(|s| s.attempt = None);
    std::thread::spawn(move || {
        unsafe { _ = CoInitializeEx(None, COINIT_MULTITHREADED) };
        for round in 0.. {
            if TURN.load(Relaxed) != turn {
                return;
            }
            if which == Switch::Wifi && round % 8 == 0 && !pretend() {
                wifi::scan();
            }
            read_list(which);
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

fn read_list(which: Switch) {
    if pretend() {
        return;
    }
    match which {
        Switch::Wifi => {
            let all = wifi::networks();
            change(|s| s.networks = all);
        }
        Switch::Bluetooth => {
            let all = bluetooth::devices();
            change(|s| s.devices = Found::All(all));
        }
    }
}

/// Join a network, or leave it if it is the one in use.
pub fn use_network(n: &Network) {
    let (n, on) = (n.clone(), !n.connected);
    attempt(Switch::Wifi, n.name.clone(), move || {
        let asked = if on { wifi::join(&n) } else { wifi::leave() };
        (asked, Box::new(move |s| s.networks.all().iter().any(|o| o.name == n.name && o.connected) == on))
    });
}

/// Connect a device, or disconnect it.
pub fn use_device(d: &Device) {
    let (id, on) = (d.id, !d.connected);
    attempt(Switch::Bluetooth, d.name.clone(), move || {
        (bluetooth::connect(id, on), Box::new(move |s| s.devices.all().iter().any(|o| o.id == id && o.connected) == on))
    });
}

type Done = Box<dyn Fn(&Net) -> bool>;

fn attempt(which: Switch, name: String, ask: impl FnOnce() -> (bool, Done) + Send + 'static) {
    change(|s| s.attempt = Some((name.clone(), Attempt::Going)));
    std::thread::spawn(move || {
        unsafe { _ = CoInitializeEx(None, COINIT_MULTITHREADED) };
        let ours = |s: &Net| s.attempt.as_ref().is_some_and(|(n, _)| *n == name);
        if pretend() {
            std::thread::sleep(Duration::from_millis(1500));
            return change(|s| pretend_done(s, which, &name));
        }
        let (asked, done) = ask();
        let mut worked = false;
        // It can take a while: a password to check, an address to get.
        for _ in 0..if asked { 20 } else { 0 } {
            std::thread::sleep(Duration::from_secs(1));
            read_list(which);
            let now = state();
            worked = done(&now);
            if worked || !ours(&now) {
                break;
            }
        }
        change(|s| {
            if ours(s) {
                s.attempt = (!worked).then(|| (name.clone(), Attempt::Failed));
            }
        });
    });
}

/// Tests on a computer without Wi-Fi, Bluetooth or a battery: pretend to be a laptop.
pub fn pretend() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CORNISA_TEST_LAPTOP").is_some())
}

fn made_up() -> Net {
    let network = |name: &str, bars, secure, known: bool| Network {
        name: name.into(),
        bars,
        connected: name == "Casa",
        secure,
        profile: if known { name.into() } else { String::new() },
    };
    let device = |name: &str, n, sound, connected| Device { name: name.into(), connected, sound, id: windows::core::GUID::from_u128(n) };
    Net {
        link: Link::Wifi(4),
        name: "Casa".into(),
        internet: true,
        switches: vec![(Switch::Wifi, true), (Switch::Bluetooth, true)],
        networks: Found::All(vec![
            network("Casa", 4, true, true),
            network("Casa 5G", 3, true, true),
            network("Vecino del quinto con un nombre muy largo", 5, true, false),
            network("Cafetería", 2, false, false),
            network("MOVISTAR_1234", 1, true, false),
        ]),
        devices: Found::All(vec![
            device("Auriculares", 1, true, true),
            device("Altavoz del salón", 2, true, false),
            device("Ratón", 3, false, true),
            device("Mando de Xbox", 4, false, false),
        ]),
        attempt: None,
    }
}

fn pretend_done(s: &mut Net, which: Switch, name: &str) {
    s.attempt = None;
    if which == Switch::Bluetooth {
        if let Found::All(all) = &mut s.devices {
            all.iter_mut().filter(|d| d.name == name).for_each(|d| d.connected = !d.connected);
        }
    } else if let Found::All(all) = &mut s.networks {
        all.iter_mut().for_each(|n| n.connected = n.name == name && !n.connected);
        let now = all.iter().find(|n| n.connected);
        s.link = now.map_or(Link::None, |n| Link::Wifi(n.bars));
        s.name = now.map(|n| n.name.clone()).unwrap_or_default();
        s.internet = now.is_some();
    }
}
