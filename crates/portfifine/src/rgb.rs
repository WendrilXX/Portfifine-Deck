//! Optional Windows accent on the side RGB. No key feedback or LCD rendering.
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use windows::core::IInspectable;
use windows::Foundation::TypedEventHandler;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use windows::UI::ViewManagement::{UIColorType, UISettings};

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

    /// Disabling releases the subscription and cancels pending repeats. It sends no colour:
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
        if let Some(color) = self.source.as_ref().and_then(AccentSource::take_changed) {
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
    // Drop after UISettings: COM remains initialized while releasing the object.
    _apartment: Apartment,
}

impl AccentSource {
    fn new() -> windows::core::Result<Self> {
        let apartment = Apartment::new()?;
        let settings = UISettings::new()?;
        let changed = Arc::new(AtomicBool::new(true));
        let notify = changed.clone();
        let handler = TypedEventHandler::<UISettings, IInspectable>::new(move |_, _| {
            notify.store(true, Ordering::Release);
            Ok(())
        });
        let token = settings.ColorValuesChanged(&handler)?;
        Ok(Self { settings, token, changed, _apartment: apartment })
    }

    fn take_changed(&self) -> Option<[u8; 3]> {
        if !self.changed.swap(false, Ordering::AcqRel) {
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
