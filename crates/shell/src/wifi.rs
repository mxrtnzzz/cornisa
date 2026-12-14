//! Wireless networks in reach, and joining the ones Windows already has the password of.

use crate::net::Found;
use windows::core::{GUID, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, HANDLE};
use windows::Win32::NetworkManagement::WiFi::*;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Network {
    pub name: String,
    /// Signal, 0..=5 bars.
    pub bars: u8,
    pub connected: bool,
    pub secure: bool,
    /// What Windows saved about it: its password, mostly. Empty when it was never used.
    pub profile: String,
}

impl Network {
    /// Without asking for anything.
    pub fn can_join(&self) -> bool {
        !self.secure || !self.profile.is_empty()
    }
}

struct Wlan(HANDLE);

impl Wlan {
    fn open() -> Option<Self> {
        let (mut version, mut h) = (0, HANDLE::default());
        (unsafe { WlanOpenHandle(2, None, &mut version, &mut h) } == 0).then_some(Self(h))
    }

    fn adapters(&self) -> Vec<GUID> {
        let mut list = std::ptr::null_mut::<WLAN_INTERFACE_INFO_LIST>();
        unsafe {
            if WlanEnumInterfaces(self.0, None, &mut list) != 0 || list.is_null() {
                return Vec::new();
            }
            let all = std::slice::from_raw_parts((&raw const (*list).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>(), (*list).dwNumberOfItems as usize);
            let out = all.iter().map(|i| i.InterfaceGuid).collect();
            WlanFreeMemory(list.cast());
            out
        }
    }
}

impl Drop for Wlan {
    fn drop(&mut self) {
        unsafe { _ = WlanCloseHandle(self.0, None) };
    }
}

pub fn scan() {
    if let Some(w) = Wlan::open() {
        w.adapters().iter().for_each(|a| unsafe { _ = WlanScan(w.0, a, None, None, None) });
    }
}

pub fn networks() -> Found<Network> {
    let Some(w) = Wlan::open() else { return Found::All(Vec::new()) };
    let mut out = Vec::new();
    for a in w.adapters() {
        let mut list = std::ptr::null_mut::<WLAN_AVAILABLE_NETWORK_LIST>();
        unsafe {
            let e = WlanGetAvailableNetworkList(w.0, &a, 0, None, &mut list);
            // The names around tell where the computer is, so Windows asks for the location to be on.
            if e == ERROR_ACCESS_DENIED.0 {
                return Found::Denied;
            }
            if e != 0 || list.is_null() {
                continue;
            }
            let first = (&raw const (*list).Network).cast::<WLAN_AVAILABLE_NETWORK>();
            out.extend(std::slice::from_raw_parts(first, (*list).dwNumberOfItems as usize).iter().map(read));
            WlanFreeMemory(list.cast());
        }
    }
    Found::All(tidy(out))
}

fn read(n: &WLAN_AVAILABLE_NETWORK) -> Network {
    let name = &n.dot11Ssid.ucSSID[..(n.dot11Ssid.uSSIDLength as usize).min(32)];
    let end = n.strProfileName.iter().position(|&c| c == 0).unwrap_or(n.strProfileName.len());
    Network {
        name: String::from_utf8_lossy(name).into_owned(),
        bars: n.wlanSignalQuality.min(100).div_ceil(20) as u8,
        connected: n.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
        secure: n.bSecurityEnabled.as_bool(),
        profile: String::from_utf16_lossy(&n.strProfileName[..end]),
    }
}

/// Each name once (Windows tells a saved network apart from the same one in reach), hidden ones left
/// out, and first those that can be used.
fn tidy(mut all: Vec<Network>) -> Vec<Network> {
    all.retain(|n| !n.name.trim().is_empty());
    all.sort_by_key(|n| std::cmp::Reverse((n.connected, !n.profile.is_empty(), n.bars)));
    let mut seen: Vec<String> = Vec::new();
    all.retain(|n| !seen.contains(&n.name) && { seen.push(n.name.clone()); true });
    all
}

/// Asks for it; whether it worked is seen later in the list.
pub fn join(n: &Network) -> bool {
    let Some(w) = Wlan::open() else { return false };
    let profile = HSTRING::from(&n.profile);
    let mut ssid = DOT11_SSID { uSSIDLength: n.name.len().min(32) as u32, ..Default::default() };
    ssid.ucSSID[..n.name.len().min(32)].copy_from_slice(&n.name.as_bytes()[..n.name.len().min(32)]);
    let how = if n.profile.is_empty() {
        WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_discovery_unsecure,
            pDot11Ssid: &mut ssid,
            dot11BssType: dot11_BSS_type_infrastructure,
            ..Default::default()
        }
    } else {
        WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: PCWSTR(profile.as_ptr()),
            dot11BssType: dot11_BSS_type_infrastructure,
            ..Default::default()
        }
    };
    w.adapters().iter().any(|a| unsafe { WlanConnect(w.0, a, &how, None) } == 0)
}

pub fn leave() -> bool {
    let Some(w) = Wlan::open() else { return false };
    w.adapters().iter().filter(|a| unsafe { WlanDisconnect(w.0, *a, None) } == 0).count() > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn networks_come_once_and_useful_ones_first() {
        let n = |name: &str, bars, connected, profile: &str| Network {
            name: name.into(),
            bars,
            connected,
            secure: true,
            profile: profile.into(),
        };
        let all = tidy(vec![
            n("Vecino", 5, false, ""),
            n("Casa", 3, false, ""),
            n("", 5, false, ""),
            n("Trabajo", 1, false, "Trabajo"),
            n("Casa", 3, true, "Casa"),
        ]);
        assert_eq!(all.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["Casa", "Trabajo", "Vecino"]);
        assert!(all[0].connected && all[0].can_join() && !all[2].can_join());
    }

    #[test]
    fn names_and_signal_are_read() {
        let mut w = WLAN_AVAILABLE_NETWORK { wlanSignalQuality: 61, dwFlags: 3, ..Default::default() };
        w.dot11Ssid.ucSSID[..5].copy_from_slice("Caño".as_bytes());
        w.dot11Ssid.uSSIDLength = 5;
        w.strProfileName[0] = b'P' as u16;
        let n = read(&w);
        assert_eq!((n.name.as_str(), n.bars, n.connected, n.profile.as_str()), ("Caño", 4, true, "P"));
    }

    /// Also on a computer without Wi-Fi.
    #[test]
    fn looking_does_not_fail() {
        _ = networks();
    }
}
