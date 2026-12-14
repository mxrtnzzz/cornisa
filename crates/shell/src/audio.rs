//! Output volume: the whole device's and each application's. Changes made elsewhere (keyboard keys,
//! the Windows mixer, a headset plugged in) arrive as events.

use crate::windows_list::{class, exe_path, hwnd, process_id};
use std::collections::HashMap;
use std::ffi::c_void;
use windows::core::{implement, interface, IUnknown, Interface, IUnknown_Vtbl, Result, BOOL, GUID, HRESULT, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, PROPERTYKEY, WPARAM};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, PostMessageW};

/// What the listener's message says in wParam.
pub const VOLUME_CHANGED: usize = 0;
pub const DEVICES_CHANGED: usize = 1;

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub current: bool,
}

#[derive(Clone, Copy)]
struct Listener(isize, u32);

impl Listener {
    fn tell(self, what: usize) {
        unsafe { _ = PostMessageW(Some(hwnd(self.0)), self.1, WPARAM(what), LPARAM(0)) };
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct OnVolume(Listener);

impl IAudioEndpointVolumeCallback_Impl for OnVolume_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        self.0.tell(VOLUME_CHANGED);
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct OnDevices(Listener);

impl IMMNotificationClient_Impl for OnDevices_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        self.0.tell(DEVICES_CHANGED);
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender && role == eConsole {
            self.0.tell(DEVICES_CHANGED);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

/// Changing the default device has no public API. This interface is what the Windows sound panel
/// itself uses; it has not changed since Windows 7, and if it ever does the call just fails.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn a(&self) -> HRESULT;
    fn b(&self) -> HRESULT;
    fn c(&self) -> HRESULT;
    fn d(&self) -> HRESULT;
    fn e(&self) -> HRESULT;
    fn f(&self) -> HRESULT;
    fn g(&self) -> HRESULT;
    fn h(&self) -> HRESULT;
    fn i(&self) -> HRESULT;
    fn j(&self) -> HRESULT;
    fn set_default_endpoint(&self, id: PCWSTR, role: i32) -> HRESULT;
}
const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

struct Output {
    device: IMMDevice,
    volume: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
}

impl Drop for Output {
    fn drop(&mut self) {
        unsafe { _ = self.volume.UnregisterControlChangeNotify(&self.callback) };
    }
}

pub struct Audio {
    devices: IMMDeviceEnumerator,
    on_devices: IMMNotificationClient,
    listener: Listener,
    /// `None` when there is no output device at all.
    output: Option<Output>,
}

impl Audio {
    /// `listener` gets `message` with `VOLUME_CHANGED` or `DEVICES_CHANGED`.
    pub fn new(listener: HWND, message: u32) -> Result<Self> {
        let listener = Listener(listener.0 as isize, message);
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let on_devices: IMMNotificationClient = OnDevices(listener).into();
            devices.RegisterEndpointNotificationCallback(&on_devices)?;
            let mut a = Self { devices, on_devices, listener, output: None };
            a.reconnect();
            Ok(a)
        }
    }

    /// Follow the current default device.
    pub fn reconnect(&mut self) {
        self.output = None;
        self.output = unsafe {
            (|| -> Result<Output> {
                let device = self.devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
                let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
                let callback: IAudioEndpointVolumeCallback = OnVolume(self.listener).into();
                volume.RegisterControlChangeNotify(&callback)?;
                Ok(Output { device, volume, callback })
            })()
            .ok()
        };
    }

    /// Level 0..=1 and whether it is muted.
    pub fn level(&self) -> Option<(f32, bool)> {
        let v = &self.output.as_ref()?.volume;
        unsafe { Some((v.GetMasterVolumeLevelScalar().ok()?, v.GetMute().ok()?.as_bool())) }
    }

    /// Raising the volume also unmutes, as the keyboard keys do.
    pub fn set_level(&self, level: f32) {
        if let Some(o) = &self.output {
            unsafe {
                let _ = o.volume.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null());
                let _ = o.volume.SetMute(level <= 0.0, std::ptr::null());
            }
        }
    }

    pub fn toggle_mute(&self) {
        if let (Some(o), Some((_, muted))) = (&self.output, self.level()) {
            unsafe { _ = o.volume.SetMute(!muted, std::ptr::null()) };
        }
    }

    pub fn outputs(&self) -> Vec<Device> {
        unsafe {
            let id = |d: &IMMDevice| {
                let p = d.GetId().ok()?;
                let s = p.to_string().ok();
                CoTaskMemFree(Some(p.0 as *const c_void));
                s
            };
            let current = self.output.as_ref().and_then(|o| id(&o.device));
            let Ok(all) = self.devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else { return Vec::new() };
            (0..all.GetCount().unwrap_or(0))
                .filter_map(|i| {
                    let d = all.Item(i).ok()?;
                    let id = id(&d)?;
                    let name = d.OpenPropertyStore(STGM_READ).ok()?.GetValue(&PKEY_Device_FriendlyName).ok()?.to_string();
                    Some(Device { current: Some(&id) == current.as_ref(), id, name })
                })
                .collect()
        }
    }

    pub fn use_output(&self, id: &str) {
        let id = windows::core::HSTRING::from(id);
        let set = || unsafe {
            let p: IPolicyConfig = CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL)?;
            [eConsole, eMultimedia, eCommunications]
                .into_iter()
                .try_for_each(|role| p.set_default_endpoint(PCWSTR(id.as_ptr()), role.0).ok())
        };
        if let Err(e) = set() {
            cornisa_config::note!("cornisa: output not changed: {e}");
        }
    }

    /// The sound of the application that owns these windows, or `None` if it has played nothing.
    pub fn app(&self, windows: &[isize]) -> Option<AppVolume> {
        let owners: Vec<u32> = windows.iter().flat_map(|&h| owners(h)).collect();
        let exes: Vec<String> = owners.iter().filter_map(|&p| exe_path(p)).map(|e| e.to_lowercase()).collect();
        let parents = parents();
        // Browsers and games often play from a helper: same exe, or started by the window's process.
        let is_ours = |pid: u32| {
            let same_exe = || exe_path(pid).is_some_and(|e| exes.contains(&e.to_lowercase()));
            let mut up = pid;
            let descends = (0..8).any(|_| {
                let found = owners.contains(&up);
                up = parents.get(&up).copied().unwrap_or(0);
                found
            });
            pid != 0 && (descends || same_exe())
        };
        self.sessions(is_ours)
    }

    /// The sound of a media player, known by the name it gives Windows: `Spotify.exe`,
    /// `SpotifyAB.SpotifyMusic_...!Spotify`, `MSEdge`...
    pub fn player(&self, source: &str) -> Option<AppVolume> {
        let source = source.to_lowercase();
        self.sessions(|pid| {
            let exe = exe_path(pid).unwrap_or_default().to_lowercase();
            let stem = exe.rsplit('\\').next().unwrap_or("").trim_end_matches(".exe");
            stem.len() > 2 && (source.contains(stem) || stem.contains(source.as_str()))
        })
    }

    fn sessions(&self, is_ours: impl Fn(u32) -> bool) -> Option<AppVolume> {
        let mut sessions = Vec::new();
        unsafe {
            let manager: IAudioSessionManager2 = self.output.as_ref()?.device.Activate(CLSCTX_ALL, None).ok()?;
            let all = manager.GetSessionEnumerator().ok()?;
            for i in 0..all.GetCount().ok()? {
                let Ok(s) = all.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
                if s.GetProcessId().is_ok_and(&is_ours) {
                    sessions.extend(s.cast::<ISimpleAudioVolume>().ok());
                }
            }
        }
        (!sessions.is_empty()).then_some(AppVolume(sessions))
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        unsafe { _ = self.devices.UnregisterEndpointNotificationCallback(&self.on_devices) };
    }
}

/// An application may play through several sessions; they move together.
pub struct AppVolume(Vec<ISimpleAudioVolume>);

impl AppVolume {
    pub fn level(&self) -> (f32, bool) {
        let each = self.0.iter().map(|s| unsafe {
            (s.GetMasterVolume().unwrap_or(0.0), s.GetMute().unwrap_or_default().as_bool())
        });
        each.fold((0.0, true), |(v, m), (sv, sm)| (f32::max(v, sv), m && sm))
    }

    pub fn set_level(&self, level: f32) {
        for s in &self.0 {
            unsafe {
                let _ = s.SetMasterVolume(level.clamp(0.0, 1.0), std::ptr::null());
                let _ = s.SetMute(level <= 0.0, std::ptr::null());
            }
        }
    }
}

/// The process of a window. A Store app's frame belongs to a Windows host; the app is inside it.
fn owners(h: isize) -> Vec<u32> {
    unsafe extern "system" fn each(h: HWND, p: LPARAM) -> BOOL {
        unsafe { (*(p.0 as *mut Vec<u32>)).push(process_id(h)) };
        true.into()
    }
    let window = hwnd(h);
    if class(window) != "ApplicationFrameWindow" {
        return vec![process_id(window)];
    }
    let mut inside: Vec<u32> = Vec::new();
    unsafe { _ = EnumChildWindows(Some(window), Some(each), LPARAM(&mut inside as *mut _ as isize)) };
    let host = process_id(window);
    inside.retain(|&p| p != host);
    inside.dedup();
    inside
}

/// Parent of each running process.
fn parents() -> HashMap<u32, u32> {
    let mut map = HashMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return map };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        while more {
            map.insert(e.th32ProcessID, e.th32ParentProcessID);
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    map
}
