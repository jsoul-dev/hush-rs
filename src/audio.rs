use std::collections::HashSet;
use std::sync::Arc;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole, IMMDevice,
    IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator,
    eCapture, eCommunications, eConsole,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::core::{GUID, PCWSTR, Result, implement};

/// Custom GUID identifying mute events triggered by this app so our own
/// `VolumeCallback` can ignore self-echo notifications.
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicStatus {
    pub state: MicState,
    pub device_name: Option<String>,
    pub device_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioEvent {
    VolumeChanged,
    DevicesChanged,
}

pub type AudioNotifyCallback = Arc<dyn Fn(AudioEvent) + Send + Sync>;

trait CaptureEndpoint {
    fn name(&self) -> Option<&str>;
    fn get_mute(&self) -> Result<bool>;
    fn set_mute(&self, muted: bool) -> Result<()>;
}

trait CaptureBackend {
    type Endpoint: CaptureEndpoint;
    fn enumerate(&mut self, scope: MicScope) -> Vec<(String, Self::Endpoint)>;
}

struct MicControllerImpl<B: CaptureBackend> {
    backend: B,
    scope: MicScope,
    endpoints: Vec<B::Endpoint>,
}

/// Deep Windows Core Audio controller hiding COM/WASAPI endpoint management,
/// deduplication, multi-mic aggregation, and stale-handle recovery.
pub struct MicController(MicControllerImpl<WasapiBackend>);

impl MicController {
    /// Creates a Windows Core Audio controller. Pass `Some(callback)` in tray mode to
    /// receive asynchronous notifications when external mute or device changes happen.
    pub fn new(scope: MicScope, on_event: Option<AudioNotifyCallback>) -> Result<Self> {
        let backend = WasapiBackend::new(on_event)?;
        Ok(Self(MicControllerImpl::with_backend(backend, scope)))
    }

    pub fn set_scope(&mut self, scope: MicScope) {
        self.0.set_scope(scope);
    }

    pub fn refresh_endpoints(&mut self) {
        self.0.refresh_endpoints();
    }

    pub fn status(&mut self) -> MicStatus {
        self.0.status()
    }

    pub fn toggle(&mut self) -> MicStatus {
        self.0.toggle()
    }

    pub fn set_muted(&mut self, muted: bool) -> MicStatus {
        self.0.set_muted(muted)
    }
}

impl<B: CaptureBackend> MicControllerImpl<B> {
    fn with_backend(backend: B, scope: MicScope) -> Self {
        let mut controller = Self {
            backend,
            scope,
            endpoints: Vec::new(),
        };
        controller.refresh_endpoints();
        controller
    }

    fn set_scope(&mut self, scope: MicScope) {
        if self.scope != scope {
            self.scope = scope;
            self.refresh_endpoints();
        }
    }

    /// Re-enumerates target capture endpoints (deduplicated by ID) and binds fresh callbacks.
    pub fn refresh_endpoints(&mut self) {
        // Drop old endpoints first so existing volume callbacks unregister cleanly.
        self.endpoints.clear();

        let raw = self.backend.enumerate(self.scope);
        let mut seen = HashSet::with_capacity(raw.len());
        for (id, ep) in raw {
            if seen.insert(id) {
                self.endpoints.push(ep);
            }
        }
    }

    /// Reads current mute status, auto-refreshing once if any cached endpoint errored.
    pub fn status(&mut self) -> MicStatus {
        let (first, had_error) = self.read_status_once();
        if !had_error && let Some(status) = first {
            return status;
        }
        self.refresh_endpoints();
        self.read_status_once().0.unwrap_or(MicStatus {
            state: MicState::NoDevice,
            device_name: None,
            device_count: 0,
        })
    }

    /// Toggles microphone mute reliably. If any endpoint fails (e.g. Bluetooth switch or
    /// unplug), refreshes endpoints and retries once automatically.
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
            if ep.set_mute(muted).is_err() {
                had_error = true;
            }
        }

        if had_error {
            self.refresh_endpoints();
            for ep in &self.endpoints {
                let _ = ep.set_mute(muted);
            }
        }

        self.status()
    }

    /// Reads mute state across all managed endpoints. A single broken virtual device does not
    /// hide working microphones; `had_error` signals the caller to refresh stale handles.
    fn read_status_once(&self) -> (Option<MicStatus>, bool) {
        if self.endpoints.is_empty() {
            return (None, false);
        }

        let mut any_live = false;
        let mut valid_count = 0usize;
        let mut primary_name: Option<String> = None;
        let mut had_error = false;

        for ep in &self.endpoints {
            match ep.get_mute() {
                Ok(muted) => {
                    valid_count += 1;
                    if primary_name.is_none() {
                        primary_name = ep.name().map(ToOwned::to_owned);
                    }
                    if !muted {
                        any_live = true;
                    }
                }
                Err(_) => {
                    had_error = true;
                }
            }
        }

        if valid_count == 0 {
            return (None, true);
        }

        let status = MicStatus {
            state: if any_live {
                MicState::Live
            } else {
                MicState::Muted
            },
            device_name: primary_name,
            device_count: valid_count,
        };
        (Some(status), had_error)
    }
}

// --- Production WASAPI / Core Audio adapter ---

pub struct WasapiEndpoint {
    name: Option<String>,
    volume: IAudioEndpointVolume,
    callback: Option<IAudioEndpointVolumeCallback>,
}

impl CaptureEndpoint for WasapiEndpoint {
    fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    fn get_mute(&self) -> Result<bool> {
        unsafe { self.volume.GetMute().map(windows::core::BOOL::as_bool) }
    }

    fn set_mute(&self, muted: bool) -> Result<()> {
        let ctx = APP_EVENT_CONTEXT;
        unsafe { self.volume.SetMute(muted, &raw const ctx) }
    }
}

impl Drop for WasapiEndpoint {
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
    on_event: AudioNotifyCallback,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeCallback_Impl {
    fn OnNotify(&self, pnotify: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        // Ignore self-initiated mute changes to avoid redundant COM refreshes.
        if !pnotify.is_null() && unsafe { (*pnotify).guidEventContext } == APP_EVENT_CONTEXT {
            return Ok(());
        }
        (self.on_event)(AudioEvent::VolumeChanged);
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceNotificationClient {
    on_event: AudioNotifyCallback,
}

impl IMMNotificationClient_Impl for DeviceNotificationClient_Impl {
    fn OnDeviceStateChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _dwnewstate: DEVICE_STATE,
    ) -> Result<()> {
        (self.on_event)(AudioEvent::DevicesChanged);
        Ok(())
    }

    fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> Result<()> {
        (self.on_event)(AudioEvent::DevicesChanged);
        Ok(())
    }

    fn OnDeviceRemoved(&self, _pwstrdeviceid: &PCWSTR) -> Result<()> {
        (self.on_event)(AudioEvent::DevicesChanged);
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        _role: ERole,
        _pwstrdefaultdeviceid: &PCWSTR,
    ) -> Result<()> {
        if flow == eCapture {
            (self.on_event)(AudioEvent::DevicesChanged);
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _pwstrdeviceid: &PCWSTR, _key: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

pub struct WasapiBackend {
    enumerator: IMMDeviceEnumerator,
    on_event: Option<AudioNotifyCallback>,
    device_notifier: Option<IMMNotificationClient>,
}

impl WasapiBackend {
    fn new(on_event: Option<AudioNotifyCallback>) -> Result<Self> {
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };

        let device_notifier = on_event.as_ref().and_then(|cb| {
            let client: IMMNotificationClient = DeviceNotificationClient {
                on_event: Arc::clone(cb),
            }
            .into();
            unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }
                .ok()
                .map(|()| client)
        });

        Ok(Self {
            enumerator,
            on_event,
            device_notifier,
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
                && let Ok(count) = collection.GetCount()
            {
                for i in 0..count {
                    if let Ok(dev) = collection.Item(i) {
                        list.push(dev);
                    }
                }
            }
        }
        list
    }
}

impl CaptureBackend for WasapiBackend {
    type Endpoint = WasapiEndpoint;

    fn enumerate(&mut self, scope: MicScope) -> Vec<(String, WasapiEndpoint)> {
        let devices = match scope {
            MicScope::DefaultDevices => self.collect_default_capture_devices(),
            MicScope::AllActiveDevices => self.collect_all_active_capture_devices(),
        };

        let mut endpoints = Vec::with_capacity(devices.len());
        for device in devices {
            let Some(id) = get_device_id(&device) else {
                continue;
            };
            let Ok(volume) = (unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) })
            else {
                continue;
            };

            let callback = self.on_event.as_ref().and_then(|cb| {
                let vol_cb: IAudioEndpointVolumeCallback = VolumeCallback {
                    on_event: Arc::clone(cb),
                }
                .into();
                unsafe { volume.RegisterControlChangeNotify(&vol_cb) }
                    .ok()
                    .map(|()| vol_cb)
            });

            let name = get_device_friendly_name(&device);
            endpoints.push((
                id,
                WasapiEndpoint {
                    name,
                    volume,
                    callback,
                },
            ));
        }
        endpoints
    }
}

impl Drop for WasapiBackend {
    fn drop(&mut self) {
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
        CoTaskMemFree(Some(pwstr.0.cast::<core::ffi::c_void>()));
        s
    }
}

fn get_device_friendly_name(device: &IMMDevice) -> Option<String> {
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let key = PKEY_Device_FriendlyName;
        let value = store.GetValue(&raw const key).ok()?;
        let s = value.to_string();
        if s.is_empty() { None } else { Some(s) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;
    use windows::Win32::Foundation::E_FAIL;

    struct FakeDevice {
        id: String,
        name: String,
        muted: Rc<Cell<bool>>,
        fail_read: Rc<Cell<bool>>,
        fail_write: Rc<Cell<bool>>,
    }

    impl FakeDevice {
        fn new(id: &str, name: &str, muted: bool) -> Self {
            Self {
                id: id.to_string(),
                name: name.to_string(),
                muted: Rc::new(Cell::new(muted)),
                fail_read: Rc::new(Cell::new(false)),
                fail_write: Rc::new(Cell::new(false)),
            }
        }

        fn handle(&self) -> FakeEndpoint {
            FakeEndpoint {
                name: self.name.clone(),
                muted: Rc::clone(&self.muted),
                fail_read: Rc::clone(&self.fail_read),
                fail_write: Rc::clone(&self.fail_write),
            }
        }
    }

    struct FakeEndpoint {
        name: String,
        muted: Rc<Cell<bool>>,
        fail_read: Rc<Cell<bool>>,
        fail_write: Rc<Cell<bool>>,
    }

    impl CaptureEndpoint for FakeEndpoint {
        fn name(&self) -> Option<&str> {
            Some(&self.name)
        }

        fn get_mute(&self) -> Result<bool> {
            if self.fail_read.get() {
                return Err(windows::core::Error::from(E_FAIL));
            }
            Ok(self.muted.get())
        }

        fn set_mute(&self, muted: bool) -> Result<()> {
            if self.fail_write.get() {
                return Err(windows::core::Error::from(E_FAIL));
            }
            self.muted.set(muted);
            Ok(())
        }
    }

    type EnumerateHook = Box<dyn FnMut(&mut Vec<FakeDevice>)>;

    struct FakeBackend {
        default_devices: Vec<FakeDevice>,
        all_devices: Vec<FakeDevice>,
        on_enumerate: Option<EnumerateHook>,
    }

    impl FakeBackend {
        fn new(default_devices: Vec<FakeDevice>, all_devices: Vec<FakeDevice>) -> Self {
            Self {
                default_devices,
                all_devices,
                on_enumerate: None,
            }
        }
    }

    impl CaptureBackend for FakeBackend {
        type Endpoint = FakeEndpoint;

        fn enumerate(&mut self, scope: MicScope) -> Vec<(String, FakeEndpoint)> {
            if let Some(hook) = self.on_enumerate.as_mut() {
                hook(&mut self.default_devices);
            }
            let src = match scope {
                MicScope::DefaultDevices => &self.default_devices,
                MicScope::AllActiveDevices => &self.all_devices,
            };
            src.iter().map(|d| (d.id.clone(), d.handle())).collect()
        }
    }

    #[test]
    fn deduplicates_shared_console_and_communications_defaults() {
        let comms = FakeDevice::new("mic-1", "Headset Mic", false);
        let console = FakeDevice::new("mic-1", "Headset Mic", false);
        let backend = FakeBackend::new(vec![comms, console], vec![]);
        let mut mic = MicControllerImpl::with_backend(backend, MicScope::DefaultDevices);

        let status = mic.status();
        assert_eq!(status.state, MicState::Live);
        assert_eq!(status.device_count, 1);
        assert_eq!(status.device_name.as_deref(), Some("Headset Mic"));
    }

    #[test]
    fn multi_mic_any_live_converges_both_to_muted_on_toggle() {
        let mic_a = FakeDevice::new("a", "Desk Mic", false);
        let mic_b = FakeDevice::new("b", "Webcam Mic", true);
        let a_muted = Rc::clone(&mic_a.muted);
        let b_muted = Rc::clone(&mic_b.muted);

        let backend = FakeBackend::new(vec![], vec![mic_a, mic_b]);
        let mut mic = MicControllerImpl::with_backend(backend, MicScope::AllActiveDevices);

        assert_eq!(mic.status().state, MicState::Live);

        // Toggle when one is live and one is muted -> both become muted.
        let after = mic.toggle();
        assert_eq!(after.state, MicState::Muted);
        assert!(a_muted.get());
        assert!(b_muted.get());

        // Toggle again -> both become live.
        let after2 = mic.toggle();
        assert_eq!(after2.state, MicState::Live);
        assert!(!a_muted.get());
        assert!(!b_muted.get());
    }

    #[test]
    fn recovers_from_stale_endpoint_during_toggle() {
        let stale = FakeDevice::new("old", "Old Headset", false);
        let stale_write = Rc::clone(&stale.fail_write);

        let backend = FakeBackend::new(vec![stale], vec![]);
        let mut mic = MicControllerImpl::with_backend(backend, MicScope::DefaultDevices);

        // Simulate hot-swap: old handle starts failing writes; next enumeration yields replacement.
        stale_write.set(true);
        mic.backend.on_enumerate = Some(Box::new(|devs| {
            *devs = vec![FakeDevice::new("new", "USB Mic", false)];
        }));

        let status = mic.toggle();
        assert_eq!(status.state, MicState::Muted);
        assert_eq!(status.device_name.as_deref(), Some("USB Mic"));
    }

    #[test]
    fn broken_virtual_device_does_not_hide_working_microphone() {
        let broken = FakeDevice::new("virt", "Broken Virtual Mic", false);
        broken.fail_read.set(true);
        let good = FakeDevice::new("real", "Real Mic", true);

        let backend = FakeBackend::new(vec![], vec![broken, good]);
        let mut mic = MicControllerImpl::with_backend(backend, MicScope::AllActiveDevices);

        let status = mic.status();
        assert_eq!(status.state, MicState::Muted);
        assert_eq!(status.device_count, 1);
        assert_eq!(status.device_name.as_deref(), Some("Real Mic"));
    }

    #[test]
    fn reports_no_device_when_none_present() {
        let backend = FakeBackend::new(vec![], vec![]);
        let mut mic = MicControllerImpl::with_backend(backend, MicScope::DefaultDevices);

        assert_eq!(mic.status().state, MicState::NoDevice);
        assert_eq!(mic.toggle().state, MicState::NoDevice);
    }
}
