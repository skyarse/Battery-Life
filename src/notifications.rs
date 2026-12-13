use crate::{
    model::{Device, State},
    tray_icon::Appearance,
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use zbus::{blocking::Connection, zvariant::Value};

const REMINDER_INTERVAL: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AlertKind {
    Low,
    Full,
}

#[derive(Default)]
pub struct LowBatteryAlerts {
    last_notified: HashMap<String, Instant>,
    seen_charging_below_full: HashSet<String>,
    notified_full: HashSet<String>,
}

impl LowBatteryAlerts {
    pub fn forget(&mut self, id: &str) {
        self.last_notified.remove(id);
        self.seen_charging_below_full.remove(id);
        self.notified_full.remove(id);
    }

    pub fn update(&mut self, devices: &[Device], session: &Connection, appearance: &Appearance) {
        self.check(devices, Instant::now(), appearance, |device, kind| {
            send(session, device, appearance, kind)
        });
    }

    fn check(
        &mut self,
        devices: &[Device],
        now: Instant,
        appearance: &Appearance,
        mut notify: impl FnMut(&Device, AlertKind) -> zbus::Result<()>,
    ) {
        for device in devices {
            if device.state != State::Ready {
                continue;
            }
            let suppressed =
                appearance.is_hidden(&device.id) || appearance.muted_devices.contains(&device.id);

            // Track charging transitions even if full-charge alerts are toggled on mid-charge.
            let is_full = device.is_full_battery();
            if device.charging == Some(true) && !is_full {
                self.seen_charging_below_full.insert(device.id.clone());
                self.notified_full.remove(&device.id);
            } else if !is_full {
                self.notified_full.remove(&device.id);
                if device.charging == Some(false) {
                    self.seen_charging_below_full.remove(&device.id);
                }
            } else if appearance.notify_full_charge
                && !suppressed
                && self.seen_charging_below_full.contains(&device.id)
                && !self.notified_full.contains(&device.id)
            {
                match notify(device, AlertKind::Full) {
                    Ok(()) => {
                        self.notified_full.insert(device.id.clone());
                        self.seen_charging_below_full.remove(&device.id);
                    }
                    Err(error) => {
                        eprintln!("Failed to send full-charge notification for {}: {error}", device.name);
                    }
                }
            }

            if appearance.notification_threshold == 0 || suppressed {
                continue;
            }
            let due = self
                .last_notified
                .get(&device.id)
                .is_none_or(|last| now.saturating_duration_since(*last) >= REMINDER_INTERVAL);
            let low = device.is_low_battery_at(appearance.notification_threshold);
            if low && due {
                match notify(device, AlertKind::Low) {
                    Ok(()) => {
                        self.last_notified.insert(device.id.clone(), now);
                    }
                    Err(error) => eprintln!("Failed to send notification for {}: {error}", device.name),
                }
            }
        }
    }
}

fn send(
    session: &Connection,
    device: &Device,
    appearance: &Appearance,
    kind: AlertKind,
) -> zbus::Result<()> {
    let lang = appearance.language.resolve();
    let display_name = appearance.display_name(device, lang);
    let label = device.label_at(lang, appearance.visual_low_threshold());
    let body = format!("{display_name} — {label}");
    let (summary, icon) = match kind {
        AlertKind::Low => (lang.t("notif_low_summary"), "battery-caution-symbolic"),
        AlertKind::Full => (lang.t("notif_full_summary"), "battery-full-charged-symbolic"),
    };
    send_notification(session, icon, summary, &body, appearance.notification_sound)
}

pub fn send_test(session: &Connection, appearance: &Appearance) -> zbus::Result<()> {
    let lang = appearance.language.resolve();
    send_notification(
        session,
        "battery-caution-symbolic",
        lang.t("notif_test_summary"),
        lang.t("notif_test_body"),
        appearance.notification_sound,
    )
}

fn send_notification(
    session: &Connection,
    icon: &str,
    summary: &str,
    body: &str,
    with_sound: bool,
) -> zbus::Result<()> {
    let sound = with_sound.then(sound_path).flatten();
    let mut hints = HashMap::from([
        ("desktop-entry", Value::from("battery-life")),
        ("urgency", Value::from(1u8)),
    ]);
    if with_sound {
        if let Some(path) = sound.as_deref().and_then(Path::to_str) {
            hints.insert("sound-file", Value::from(path));
        } else {
            eprintln!("Battery Life: bundled notification sound not found");
        }
    } else {
        hints.insert("suppress-sound", Value::from(true));
    }
    session.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "Notify",
        &(
            "Battery Life",
            0u32,
            icon,
            summary,
            body,
            Vec::<&str>::new(),
            hints,
            -1i32,
        ),
    )?;
    Ok(())
}

fn sound_path() -> Option<PathBuf> {
    let installed = std::env::current_exe().ok().and_then(|exe| {
        exe.parent()?
            .join("../share/battery-life/sounds/low-battery.wav")
            .canonicalize()
            .ok()
    });
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/sounds/low-battery.wav");
    installed.or(Some(source)).filter(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_notification_sound_is_a_short_pcm_wave() {
        let bytes = std::fs::read(sound_path().expect("notification sound must be bundled")).unwrap();
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(&bytes[8..16], b"WAVEfmt ");
        assert_eq!(u16::from_le_bytes(bytes[20..22].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(bytes[22..24].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(bytes[34..36].try_into().unwrap()), 16);
        let sample_rate = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
        let duration = (bytes.len() - 44) as f64 / (sample_rate as f64 * 2.0);
        assert!((0.1..1.0).contains(&duration));
        assert!(bytes[44..].iter().any(|byte| *byte != 0));
    }

    #[test]
    fn alerts_start_at_threshold_and_keep_the_interval_across_fluctuations() {
        let mut alerts = LowBatteryAlerts::default();
        let appearance = Appearance::default();
        let mut device = Device::new("mouse", "Mouse", "");
        let start = Instant::now();
        let mut sent = 0;
        for (elapsed, percent, charging, state, expected) in [
            (0, 26, false, State::Ready, 0),
            (1, 25, false, State::Stale, 0),
            (2, 25, true, State::Ready, 0),
            (3, 25, false, State::Ready, 1),
            (60, 26, false, State::Ready, 1),
            (120, 25, false, State::Ready, 1),
            (150, 30, false, State::Ready, 1),
            (180, 24, false, State::Ready, 1),
            (3602, 25, false, State::Ready, 1),
            (3603, 25, false, State::Ready, 2),
            (3604, 26, false, State::Ready, 2),
            (3605, 25, false, State::Ready, 2),
        ] {
            device.reading(Some(percent), None, Some(charging), false, "test");
            device.state = state;
            alerts.check(
                std::slice::from_ref(&device),
                start + Duration::from_secs(elapsed),
                &appearance,
                |_, kind| {
                    assert_eq!(kind, AlertKind::Low);
                    sent += 1;
                    Ok(())
                },
            );
            assert_eq!(sent, expected, "at {elapsed} seconds");
        }
    }

    #[test]
    fn respects_disabled_threshold_custom_threshold_muted_and_hidden_devices() {
        let mut alerts = LowBatteryAlerts::default();
        let mut device = Device::new("mouse", "Mouse", "");
        device.reading(Some(18), None, Some(false), false, "test");
        let now = Instant::now();
        let mut sent = 0;

        let disabled = Appearance { notification_threshold: 0, ..Appearance::default() };
        alerts.check(std::slice::from_ref(&device), now, &disabled, |_, _| { sent += 1; Ok(()) });
        assert_eq!(sent, 0);

        let mut muted = Appearance::default();
        muted.muted_devices.insert("mouse".into());
        alerts.check(std::slice::from_ref(&device), now, &muted, |_, _| { sent += 1; Ok(()) });
        assert_eq!(sent, 0);

        let mut hidden = Appearance::default();
        hidden.hidden_devices.insert("mouse".into());
        alerts.check(std::slice::from_ref(&device), now, &hidden, |_, _| { sent += 1; Ok(()) });
        assert_eq!(sent, 0);

        let low_threshold = Appearance { notification_threshold: 15, ..Appearance::default() };
        alerts.check(std::slice::from_ref(&device), now, &low_threshold, |_, _| { sent += 1; Ok(()) });
        assert_eq!(sent, 0);

        let custom = Appearance { notification_threshold: 20, ..Appearance::default() };
        alerts.check(std::slice::from_ref(&device), now, &custom, |_, _| { sent += 1; Ok(()) });
        assert_eq!(sent, 1);
    }

    #[test]
    fn full_charge_alert_fires_once_after_charging_and_ignores_already_full_devices() {
        let mut alerts = LowBatteryAlerts::default();
        let appearance = Appearance { notify_full_charge: true, ..Appearance::default() };
        let mut device = Device::new("headset", "MCHOSE V9 PRO", "");
        let now = Instant::now();
        let mut full_sent = 0;

        // Already at 100% without having been seen charging must not alert.
        device.reading(Some(100), None, Some(false), false, "test");
        alerts.check(std::slice::from_ref(&device), now, &appearance, |_, kind| {
            if kind == AlertKind::Full {
                full_sent += 1;
            }
            Ok(())
        });
        assert_eq!(full_sent, 0);

        // Seen charging (even without percentage, like MCHOSE), then reaching 100% alerts once.
        device.reading(None, None, Some(true), false, "test");
        alerts.check(std::slice::from_ref(&device), now + Duration::from_secs(10), &appearance, |_, kind| {
            if kind == AlertKind::Full {
                full_sent += 1;
            }
            Ok(())
        });
        assert_eq!(full_sent, 0);

        device.reading(Some(100), None, Some(false), false, "test");
        alerts.check(std::slice::from_ref(&device), now + Duration::from_secs(20), &appearance, |_, kind| {
            if kind == AlertKind::Full {
                full_sent += 1;
            }
            Ok(())
        });
        assert_eq!(full_sent, 1);

        // Repeated 100% polls must not repeat the full-charge alert.
        alerts.check(std::slice::from_ref(&device), now + Duration::from_secs(50), &appearance, |_, kind| {
            if kind == AlertKind::Full {
                full_sent += 1;
            }
            Ok(())
        });
        assert_eq!(full_sent, 1);

        // Discharging then charging again re-arms the alert.
        device.reading(Some(80), None, Some(true), false, "test");
        alerts.check(std::slice::from_ref(&device), now + Duration::from_secs(80), &appearance, |_, _| Ok(()));
        device.reading(Some(100), None, Some(true), false, "test");
        alerts.check(std::slice::from_ref(&device), now + Duration::from_secs(110), &appearance, |_, kind| {
            if kind == AlertKind::Full {
                full_sent += 1;
            }
            Ok(())
        });
        assert_eq!(full_sent, 2);
    }
}
