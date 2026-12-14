//! Bluetooth devices this computer is paired with. Windows only lets programs connect those with
//! sound; mice, keyboards and gamepads connect by themselves when they are switched on.

use std::ffi::c_void;
use windows::core::{Interface, Result, GUID, HSTRING};
use windows::Devices::Bluetooth::{BluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::DeviceInformation;
use windows::Foundation::IReference;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_ContainerId;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::*;
use windows::Win32::System::Com::StructuredStorage::PropVariantToGUID;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub name: String,
    pub connected: bool,
    /// It plays or records sound, so it can be connected from here.
    pub sound: bool,
    /// What Windows groups the parts of one device by.
    pub id: GUID,
}

const CONNECTED: &str = "System.Devices.Aep.IsConnected";
const CONTAINER: &str = "System.Devices.Aep.ContainerId";

pub fn devices() -> Vec<Device> {
    let sound: Vec<GUID> = endpoints().unwrap_or_default().into_iter().map(|(id, _)| id).collect();
    let mut out: Vec<Device> = Vec::new();
    let kinds = [BluetoothDevice::GetDeviceSelectorFromPairingState(true), BluetoothLEDevice::GetDeviceSelectorFromPairingState(true)];
    for filter in kinds.into_iter().flatten() {
        for d in paired(&filter, &sound).unwrap_or_default() {
            // Some speak both kinds of Bluetooth.
            match out.iter_mut().find(|o| o.id == d.id && d.id != GUID::zeroed()) {
                Some(o) => o.connected |= d.connected,
                None => out.push(d),
            }
        }
    }
    out.retain(|d| !d.name.trim().is_empty());
    out.sort_by_key(|d| (!d.connected, !d.sound, d.name.to_lowercase()));
    out
}

fn paired(filter: &HSTRING, sound: &[GUID]) -> Result<Vec<Device>> {
    let more = windows_collections::IIterable::<HSTRING>::from(vec![CONNECTED.into(), CONTAINER.into()]);
    let found = DeviceInformation::FindAllAsyncAqsFilterAndAdditionalProperties(filter, &more)?.join()?;
    let mut out = Vec::new();
    for d in found {
        let about = d.Properties()?;
        let get = |k: &str| about.Lookup(&HSTRING::from(k));
        let connected = get(CONNECTED).and_then(|v| v.cast::<IReference<bool>>()?.Value()).unwrap_or(false);
        let id = get(CONTAINER).and_then(|v| v.cast::<IReference<GUID>>()?.Value()).unwrap_or_default();
        out.push(Device { name: d.Name()?.to_string(), connected, sound: sound.contains(&id), id });
    }
    Ok(out)
}

/// Every sound device, also those out of reach now, with the device it is a part of.
fn endpoints() -> Result<Vec<(GUID, IMMDevice)>> {
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let all = all.EnumAudioEndpoints(eAll, DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_UNPLUGGED.0))?;
        let one = |i: u32| -> Result<(GUID, IMMDevice)> {
            let d = all.Item(i)?;
            let id = PropVariantToGUID(&d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_ContainerId)?)?;
            Ok((id, d))
        };
        Ok((0..all.GetCount()?).filter_map(|i| one(i).ok()).collect())
    }
}

/// Asks the driver of each of its sound devices; whether it worked is seen later in the list.
pub fn connect(id: GUID, on: bool) -> bool {
    let parts = endpoints().unwrap_or_default();
    parts.iter().filter(|(of, _)| *of == id).fold(false, |done, (_, d)| ask(d, on).is_ok() || done)
}

fn ask(endpoint: &IMMDevice, on: bool) -> Result<()> {
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let driver = endpoint.Activate::<IDeviceTopology>(CLSCTX_ALL, None)?.GetConnector(0)?.GetDeviceIdConnectedTo()?;
        let device = all.GetDevice(driver);
        CoTaskMemFree(Some(driver.0 as *const c_void));
        let control: IKsControl = device?.Activate(CLSCTX_ALL, None)?;
        let what = if on { KSPROPERTY_ONESHOT_RECONNECT } else { KSPROPERTY_ONESHOT_DISCONNECT };
        let property = KSIDENTIFIER {
            Anonymous: KSIDENTIFIER_0 {
                Anonymous: KSIDENTIFIER_0_0 { Set: KSPROPSETID_BtAudio, Id: what.0 as u32, Flags: KSPROPERTY_TYPE_GET },
            },
        };
        let mut returned = 0;
        control.KsProperty(&property, size_of::<KSIDENTIFIER>() as u32, std::ptr::null_mut(), 0, &mut returned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    /// Also on a computer without Bluetooth.
    #[test]
    fn looking_does_not_fail() {
        unsafe { _ = CoInitializeEx(None, COINIT_MULTITHREADED) };
        for f in [BluetoothDevice::GetDeviceSelectorFromPairingState(true), BluetoothLEDevice::GetDeviceSelectorFromPairingState(true)] {
            paired(&f.unwrap(), &[]).unwrap();
        }
        assert!(!connect(GUID::from_u128(1), true));
    }
}
