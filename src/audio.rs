use std::collections::HashSet;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{HWND, LPARAM, PROPERTYKEY, WPARAM};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole,
    IMMDevice, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl,
    MMDeviceEnumerator, eCapture, eCommunications, eConsole,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{GUID, PCWSTR, Result, implement};

/// Custom GUID identifying mute events triggered by this app.
const APP_EVENT_CONTEXT: GUID = GUID::from_u128(0x7c9a_5e12_4f3b_4d2a_9b8c_2e7a_6c4d_1f09);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicScope {
    /// Control default console & default communications capture devices.
    DefaultDevices,
    /// Control every active capture device in Windows.
    AllActiveDevices,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicState {
    Live,
    Muted,
    NoDevice,
}

#[derive(Debug, Clone)]
pub struct MicStatus {
    pub state: MicState,
    pub device_name: Option<String>,
    pub device_count: usize,
}

struct ManagedEndpoint {
    name: Option<String>,
    volume: IAudioEndpointVolume,
    callback: Option<IAudioEndpointVolumeCallback>,
}

impl Drop for ManagedEndpoint {
    fn drop(&mut self) {
        if let Some(cb) = self.callback.take() {
            unsafe {
                let _ = self.volume.UnregisterControlChangeNotify(&cb);
            }
        }
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeCallback {
    hwnd_raw: isize,
    msg_volume_changed: u32,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeCallback_Impl {
    fn OnNotify(&self, _pnotify: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        if self.hwnd_raw != 0 {
            unsafe {
                let hwnd = HWND(self.hwnd_raw as *mut core::ffi::c_void);
                let _ = PostMessageW(Some(hwnd), self.msg_volume_changed, WPARAM(0), LPARAM(0));
            }
        }
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceNotificationClient {
    hwnd_raw: isize,
    msg_devices_changed: u32,
}

impl DeviceNotificationClient {
    fn notify(&self) {
        if self.hwnd_raw != 0 {
            unsafe {
                let hwnd = HWND(self.hwnd_raw as *mut core::ffi::c_void);
                let _ = PostMessageW(Some(hwnd), self.msg_devices_changed, WPARAM(0), LPARAM(0));
            }
        }
    }
}

impl IMMNotificationClient_Impl for DeviceNotificationClient_Impl {
    fn OnDeviceStateChanged(&self, _pwstrdeviceid: &PCWSTR, _dwnewstate: DEVICE_STATE) -> Result<()> {
        self.notify();
        Ok(())
    }

    fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> Result<()> {
        self.notify();
        Ok(())
    }

    fn OnDeviceRemoved(&self, _pwstrdeviceid: &PCWSTR) -> Result<()> {
        self.notify();
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        _role: ERole,
        _pwstrdefaultdeviceid: &PCWSTR,
    ) -> Result<()> {
        if flow == eCapture {
            self.notify();
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _pwstrdeviceid: &PCWSTR, _key: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

pub struct MicController {
    enumerator: IMMDeviceEnumerator,
    scope: MicScope,
    endpoints: Vec<ManagedEndpoint>,
    hwnd_raw: isize,
    msg_volume_changed: u32,
    device_notifier: Option<IMMNotificationClient>,
}

impl MicController {
    /// Creates a controller. Pass `Some((hwnd, msg_vol, msg_dev))` in tray mode
    /// to receive real-time callbacks when devices or mute state change externally.
    pub fn new(
        scope: MicScope,
        notify_target: Option<(HWND, u32, u32)>,
    ) -> Result<Self> {
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };

        let (hwnd_raw, msg_volume_changed, device_notifier) =
            if let Some((hwnd, msg_vol, msg_dev)) = notify_target {
                let raw = hwnd.0 as isize;
                let client: IMMNotificationClient = DeviceNotificationClient {
                    hwnd_raw: raw,
                    msg_devices_changed: msg_dev,
                }
                .into();
                unsafe {
                    let _ = enumerator.RegisterEndpointNotificationCallback(&client);
                }
                (raw, msg_vol, Some(client))
            } else {
                (0, 0, None)
            };

        let mut controller = Self {
            enumerator,
            scope,
            endpoints: Vec::new(),
            hwnd_raw,
            msg_volume_changed,
            device_notifier,
        };
        controller.refresh_endpoints();
        Ok(controller)
    }

    pub fn scope(&self) -> MicScope {
        self.scope
    }

    pub fn set_scope(&mut self, scope: MicScope) {
        if self.scope != scope {
            self.scope = scope;
            self.refresh_endpoints();
        }
    }

    /// Re-enumerates target capture endpoints and binds fresh volume callbacks.
    pub fn refresh_endpoints(&mut self) {
        // Drop old endpoints first so their volume callbacks unregister cleanly.
        self.endpoints.clear();

        let devices = match self.scope {
            MicScope::DefaultDevices => self.collect_default_capture_devices(),
            MicScope::AllActiveDevices => self.collect_all_active_capture_devices(),
        };

        let mut seen = HashSet::with_capacity(devices.len());
        for device in devices {
            let Some(id) = get_device_id(&device) else {
                continue;
            };
            if !seen.insert(id) {
                continue;
            }
            let volume: IAudioEndpointVolume = match unsafe { device.Activate(CLSCTX_ALL, None) } {
                Ok(v) => v,
                Err(_) => continue,
            };

            let callback = if self.hwnd_raw != 0 {
                let cb: IAudioEndpointVolumeCallback = VolumeCallback {
                    hwnd_raw: self.hwnd_raw,
                    msg_volume_changed: self.msg_volume_changed,
                }
                .into();
                if unsafe { volume.RegisterControlChangeNotify(&cb) }.is_ok() {
                    Some(cb)
                } else {
                    None
                }
            } else {
                None
            };

            let name = get_device_friendly_name(&device);
            self.endpoints.push(ManagedEndpoint {
                name,
                volume,
                callback,
            });
        }
    }

    /// Reads the current mute status. Automatically rebinds if a cached endpoint became stale.
    pub fn status(&mut self) -> MicStatus {
        if let Some(status) = self.read_status_once() {
            return status;
        }
        self.refresh_endpoints();
        self.read_status_once().unwrap_or(MicStatus {
            state: MicState::NoDevice,
            device_name: None,
            device_count: 0,
        })
    }

    /// Toggles microphone mute reliably. If any endpoint fails (e.g. device just switched),
    /// refreshes endpoints and retries once automatically.
    pub fn toggle(&mut self) -> MicStatus {
        let current = self.status();
        if current.state == MicState::NoDevice {
            return current;
        }
        let target_muted = current.state != MicState::Muted;
        self.set_muted(target_muted)
    }

    /// Explicitly sets mute state (`true` = muted/OFF, `false` = live/ON).
    pub fn set_muted(&mut self, muted: bool) -> MicStatus {
        if self.endpoints.is_empty() {
            self.refresh_endpoints();
        }
        if self.endpoints.is_empty() {
            return MicStatus {
                state: MicState::NoDevice,
                device_name: None,
                device_count: 0,
            };
        }

        let mut had_error = false;
        for ep in &self.endpoints {
            if unsafe { ep.volume.SetMute(muted, &APP_EVENT_CONTEXT) }.is_err() {
                had_error = true;
            }
        }

        if had_error {
            self.refresh_endpoints();
            for ep in &self.endpoints {
                let _ = unsafe { ep.volume.SetMute(muted, &APP_EVENT_CONTEXT) };
            }
        }

        self.status()
    }

    fn read_status_once(&self) -> Option<MicStatus> {
        if self.endpoints.is_empty() {
            return None;
        }

        let mut any_live = false;
        let mut valid_count = 0usize;
        let primary_name = self.endpoints.first().and_then(|e| e.name.clone());

        for ep in &self.endpoints {
            match unsafe { ep.volume.GetMute() } {
                Ok(muted) => {
                    valid_count += 1;
                    if !muted.as_bool() {
                        any_live = true;
                    }
                }
                Err(_) => return None,
            }
        }

        if valid_count == 0 {
            return None;
        }

        Some(MicStatus {
            state: if any_live {
                MicState::Live
            } else {
                MicState::Muted
            },
            device_name: primary_name,
            device_count: valid_count,
        })
    }

    fn collect_default_capture_devices(&self) -> Vec<IMMDevice> {
        let mut list = Vec::with_capacity(2);
        unsafe {
            if let Ok(dev) = self
                .enumerator
                .GetDefaultAudioEndpoint(eCapture, eCommunications)
            {
                list.push(dev);
            }
            if let Ok(dev) = self.enumerator.GetDefaultAudioEndpoint(eCapture, eConsole) {
                list.push(dev);
            }
        }
        list
    }

    fn collect_all_active_capture_devices(&self) -> Vec<IMMDevice> {
        let mut list = Vec::new();
        unsafe {
            if let Ok(collection) = self
                .enumerator
                .EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)
            {
                if let Ok(count) = collection.GetCount() {
                    for i in 0..count {
                        if let Ok(dev) = collection.Item(i) {
                            list.push(dev);
                        }
                    }
                }
            }
        }
        list
    }
}

impl Drop for MicController {
    fn drop(&mut self) {
        self.endpoints.clear();
        if let Some(client) = self.device_notifier.take() {
            unsafe {
                let _ = self
                    .enumerator
                    .UnregisterEndpointNotificationCallback(&client);
            }
        }
    }
}

fn get_device_id(device: &IMMDevice) -> Option<String> {
    unsafe {
        let pwstr = device.GetId().ok()?;
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const core::ffi::c_void));
        s
    }
}

fn get_device_friendly_name(device: &IMMDevice) -> Option<String> {
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let value = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let s = value.to_string();
        if s.is_empty() { None } else { Some(s) }
    }
}
