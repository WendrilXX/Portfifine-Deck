//! Optional Windows accent on the side RGB. No key feedback or LCD rendering.
use std::io;
use std::marker::PhantomData;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use windows::core::{IInspectable, Interface, RuntimeName, HSTRING};
use windows::Foundation::TypedEventHandler;
use windows::Win32::System::WinRT::{RoActivateInstance, RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use windows::UI::ViewManagement::{UIColorType, UISettings};
use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegNotifyChangeKeyValue, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_NOTIFY,
    REG_NOTIFY_CHANGE_LAST_SET,
};
use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

const DWM_DEBOUNCE: Duration = Duration::from_millis(250);
const REPEAT_EVERY: Duration = Duration::from_millis(50);
const SETTLE: Duration = Duration::from_millis(250);

/// Configure and update on the device's owning thread. HID writes are supplied by that
/// thread, after its complete LCD batch. Disabled/unsupported devices never subscribe.
pub struct WindowsAccentSync {
    supported: bool,
    source: Option<AccentSource>,
    sync: SyncState,
}

impl WindowsAccentSync {
    pub fn new(supported: bool) -> Self {
        Self { supported, source: None, sync: SyncState::default() }
    }

    /// Disabling releases both subscriptions and cancels pending repeats. It sends no colour:
    /// the device keeps its last colour until the rear button selects a built-in effect.
    pub fn configure(&mut self, enabled: bool) -> windows::core::Result<()> {
        if !enabled || !self.supported {
            self.source = None;
            self.sync = SyncState::default();
        } else if self.source.is_none() {
            self.source = Some(AccentSource::new()?);
            self.sync = SyncState::default();
        }
        Ok(())
    }

    pub fn update(&mut self, send: impl FnOnce([u8; 3]) -> Result<()>) -> Result<bool> {
        if let Some(color) =
            self.source.as_mut().and_then(AccentSource::take_changed).filter(|c| Some(*c) != self.sync.color)
        {
            self.sync.set_color(color);
            winsys::log::info(format!("side RGB Windows accent #{:02X}{:02X}{:02X}", color[0], color[1], color[2]));
        }
        self.sync.update(Instant::now(), send)
    }
}

// WinRT initialization must be balanced on the same thread, including S_FALSE. Rc makes
// this guard !Send/!Sync even though UISettings itself is agile.
struct Apartment(PhantomData<Rc<()>>);

impl Apartment {
    fn new() -> windows::core::Result<Self> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        Ok(Self(PhantomData))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

struct AccentSource {
    settings: UISettings,
    token: i64,
    changed: Arc<AtomicBool>,
    watch: Option<DwmWatch>,
    recheck: Recheck,
    // Drop after UISettings: COM remains initialized while releasing the object.
    _apartment: Apartment,
}

impl AccentSource {
    fn new() -> windows::core::Result<Self> {
        let apartment = Apartment::new()?;
        // UISettings::new caches its factory across RoUninitialize. It can be stale
        // when sync is enabled again after the last apartment has shut down.
        let settings: UISettings = unsafe { RoActivateInstance(&HSTRING::from(UISettings::NAME))? }.cast()?;
        let changed = Arc::new(AtomicBool::new(true));
        let notify = changed.clone();
        let handler = TypedEventHandler::<UISettings, IInspectable>::new(move |_, _| {
            notify.store(true, Ordering::Release);
            Ok(())
        });
        let token = settings.ColorValuesChanged(&handler)?;
        let watch =
            DwmWatch::new().inspect_err(|e| winsys::log::warn(format!("accent fallback unavailable: {e}"))).ok();
        Ok(Self { settings, token, changed, watch, recheck: Recheck::default(), _apartment: apartment })
    }

    fn take_changed(&mut self) -> Option<[u8; 3]> {
        let notified = self.changed.swap(false, Ordering::AcqRel);
        let dwm_changed = match self.watch.as_ref().map(DwmWatch::changed) {
            Some(Ok(changed)) => changed,
            Some(Err(e)) => {
                winsys::log::warn(format!("accent fallback stopped: {e}"));
                self.watch = None;
                // Re-arming can fail after a real change. Allow one last recheck.
                true
            }
            None => false,
        };
        if !self.recheck.due(Instant::now(), notified, dwm_changed) {
            return None;
        }
        match self.settings.GetColorValue(UIColorType::Accent) {
            Ok(color) => Some([color.R, color.G, color.B]),
            Err(error) => {
                winsys::log::warn(format!("reading Windows accent: {error}"));
                None
            }
        }
    }
}

impl Drop for AccentSource {
    fn drop(&mut self) {
        let _ = self.settings.RemoveColorValuesChanged(self.token);
    }
}

// A second change signal only. WinRT remains the source of the colour.
struct DwmWatch {
    key: HKEY,
    event: OwnedHandle,
}

impl DwmWatch {
    fn new() -> io::Result<Self> {
        // Auto-reset, initially unsignalled. Both handles belong to the deck thread.
        let event = unsafe { CreateEventW(null(), 0, 0, null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        let event = unsafe { OwnedHandle::from_raw_handle(event) };
        let mut key = null_mut();
        let path = windows::core::w!("Software\\Microsoft\\Windows\\DWM");
        let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_NOTIFY, &mut key) };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let watch = Self { key, event };
        watch.arm()?;
        Ok(watch)
    }

    fn arm(&self) -> io::Result<()> {
        let status =
            unsafe { RegNotifyChangeKeyValue(self.key, 0, REG_NOTIFY_CHANGE_LAST_SET, self.event.as_raw_handle(), 1) };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        Ok(())
    }

    fn changed(&self) -> io::Result<bool> {
        match unsafe { WaitForSingleObject(self.event.as_raw_handle(), 0) } {
            WAIT_TIMEOUT => Ok(false),
            WAIT_OBJECT_0 => {
                // Registry notifications are one-shot. Re-arm before reading the colour.
                self.arm()?;
                Ok(true)
            }
            _ => Err(io::Error::last_os_error()),
        }
    }
}

impl Drop for DwmWatch {
    fn drop(&mut self) {
        // Closing the key cancels the subscription before the event is dropped.
        unsafe { RegCloseKey(self.key) };
    }
}

// A DWM write can precede the new WinRT colour. Coalesce the writes and read
// once after they settle, even if ColorValuesChanged never reached this instance.
#[derive(Default)]
struct Recheck {
    deadline: Option<Instant>,
}

impl Recheck {
    fn due(&mut self, now: Instant, notified: bool, dwm_changed: bool) -> bool {
        if dwm_changed {
            self.deadline = Some(now + DWM_DEBOUNCE);
        }
        if self.deadline.is_some_and(|deadline| now >= deadline) {
            self.deadline = None;
            return true;
        }
        notified
    }
}

#[derive(Default)]
struct SyncState {
    color: Option<[u8; 3]>,
    last_sent: Option<[u8; 3]>,
    next_send: Option<Instant>,
    repeat_until: Option<Instant>,
}

impl SyncState {
    fn set_color(&mut self, color: [u8; 3]) {
        self.color = Some(color);
    }

    fn update(&mut self, now: Instant, send: impl FnOnce([u8; 3]) -> Result<()>) -> Result<bool> {
        let Some(color) = self.color else { return Ok(false) };
        let changed = self.last_sent != Some(color);
        let repeating = self.repeat_until.is_some_and(|until| now < until);
        if !changed && (!repeating || self.next_send.is_some_and(|at| now < at)) {
            return Ok(false);
        }
        send(color)?;
        if changed {
            // Host success is not an LED acknowledgement. Briefly reapply this same colour,
            // then stop completely; there is no periodic colour query or idle RGB traffic.
            self.repeat_until = Some(now + SETTLE);
        }
        self.last_sent = Some(color);
        self.next_send = Some(now + REPEAT_EVERY);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_can_restart_on_the_same_thread() {
        let mut rgb = WindowsAccentSync::new(true);
        for _ in 0..2 {
            rgb.configure(true).unwrap();
            assert!(rgb.update(|_| Ok(())).unwrap());
            rgb.configure(false).unwrap();
            assert!(rgb.source.is_none());
            assert!(!rgb.update(|_| panic!("disabled RGB")).unwrap());
        }
    }

    #[test]
    fn missed_winrt_notification_gets_one_delayed_read_after_dwm_writes() {
        let mut recheck = Recheck::default();
        let start = Instant::now();
        assert!(!recheck.due(start, false, false));
        assert!(!recheck.due(start, false, true));
        let last = start + Duration::from_millis(100);
        assert!(!recheck.due(last, false, true));
        assert!(!recheck.due(last + Duration::from_millis(249), false, false));
        assert!(recheck.due(last + Duration::from_millis(250), false, false));
        assert!(!recheck.due(start + Duration::from_secs(60), false, false));
    }

    #[test]
    fn winrt_stays_immediate_and_recheck_does_not_restart_rgb_writes() {
        let mut recheck = Recheck::default();
        let mut sync = SyncState::default();
        let now = Instant::now();
        assert!(recheck.due(now, true, true));
        sync.set_color([10, 20, 30]);
        assert!(sync.update(now, |_| Ok(())).unwrap());
        assert!(recheck.due(now + DWM_DEBOUNCE, false, false));
        sync.set_color([10, 20, 30]);
        assert!(!sync.update(now + SETTLE, |_| panic!("duplicate write")).unwrap());
        assert!(recheck.due(now + SETTLE * 2, true, false));
    }

    #[test]
    fn follows_colour_changes_then_stays_quiet() {
        let mut sync = SyncState::default();
        let now = Instant::now();
        let first = [211, 69, 57];
        let next = [20, 40, 80];
        let mut sent = Vec::new();
        sync.set_color(first);
        sync.update(now, |c| {
            sent.push(c);
            Ok(())
        })
        .unwrap();
        assert!(!sync.update(now + REPEAT_EVERY / 2, |_| panic!("too soon")).unwrap());
        sync.update(now + REPEAT_EVERY, |c| {
            sent.push(c);
            Ok(())
        })
        .unwrap();
        assert!(!sync.update(now + SETTLE, |_| panic!("repeats must stop")).unwrap());
        sync.set_color(first);
        assert!(!sync.update(now + Duration::from_secs(60), |_| panic!("unchanged notification")).unwrap());
        sync.set_color(next);
        sync.update(now + Duration::from_secs(61), |c| {
            sent.push(c);
            Ok(())
        })
        .unwrap();
        assert!(!sync.update(now + Duration::from_secs(62), |_| panic!("idle traffic")).unwrap());
        assert_eq!(sent, [first, first, next]);
    }

    #[test]
    fn failed_writes_retry_and_reconnection_reapplies_the_colour() {
        let now = Instant::now();
        let mut sync = SyncState::default();
        sync.set_color([20, 40, 80]);
        assert!(sync.update(now, |_| anyhow::bail!("USB unavailable")).is_err());
        assert!(sync.update(now, |_| Ok(())).unwrap());
        let mut reconnected = SyncState::default();
        reconnected.set_color([20, 40, 80]);
        assert!(reconnected.update(now, |_| Ok(())).unwrap());
    }

    #[test]
    fn no_accent_does_not_send_a_fallback_colour() {
        assert!(!SyncState::default().update(Instant::now(), |_| panic!("no accent")).unwrap());
    }

    #[test]
    fn unsupported_devices_and_disabling_do_not_write() {
        let mut unsupported = WindowsAccentSync::new(false);
        unsupported.configure(true).unwrap();
        assert!(!unsupported.update(|_| panic!("unsupported RGB")).unwrap());
        let mut disabled = WindowsAccentSync::new(true);
        // A pending colour burst must be cancelled immediately, even before its next write.
        disabled.sync.set_color([20, 40, 80]);
        disabled.sync.update(Instant::now(), |_| Ok(())).unwrap();
        disabled.configure(false).unwrap();
        assert!(!disabled.update(|_| panic!("disabled RGB")).unwrap());
    }
}
