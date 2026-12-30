use crate::{
    model::{Device, State},
    tray_icon::Appearance,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use zbus::{Connection, Variant};

const REMINDER_INTERVAL: Duration = Duration::from_secs(60 * 60);

#[derive(Default)]
pub struct LowBatteryAlerts {
    last_notified: HashMap<String, Instant>,
}

impl LowBatteryAlerts {
    pub fn forget(&mut self, id: &str) {
        self.last_notified.remove(id);
    }

    pub fn update(&mut self, devices: &[Device], session: &Connection, appearance: &Appearance) {
        self.check(devices, Instant::now(), appearance, |device| {
            send(session, device, appearance)
        });
    }

    fn check(
        &mut self,
        devices: &[Device],
        now: Instant,
        appearance: &Appearance,
        mut notify: impl FnMut(&Device) -> zbus::Result<()>,
    ) {
        if appearance.notification_threshold == 0 {
            return;
        }
        for device in devices {
            if device.state != State::Ready
                || appearance.is_hidden(&device.id)
                || appearance.muted_devices.contains(&device.id)
            {
                continue;
            }
            let due = self
                .last_notified
                .get(&device.id)
                .is_none_or(|last| now.saturating_duration_since(*last) >= REMINDER_INTERVAL);
            let low = device.is_low_battery_at(appearance.notification_threshold);
            if low && due {
                match notify(device) {
                    Ok(()) => {
                        self.last_notified.insert(device.id.clone(), now);
                    }
                    Err(error) => {
                        eprintln!("Failed to send notification for {}: {error}", device.name)
                    }
                }
            }
        }
    }
}

fn send(session: &Connection, device: &Device, appearance: &Appearance) -> zbus::Result<()> {
    let lang = appearance.language.resolve();
    let display_name = appearance.display_name(device, lang);
    let label = device.label_at(lang, appearance.visual_low_threshold());
    let body = format!("{display_name} — {label}");
    send_notification(
        session,
        lang.t("notif_low_summary"),
        &body,
        appearance.notification_sound,
    )
}

pub fn send_test(session: &Connection, appearance: &Appearance) -> zbus::Result<()> {
    let lang = appearance.language.resolve();
    send_notification(
        session,
        lang.t("notif_test_summary"),
        lang.t("notif_test_body"),
        appearance.notification_sound,
    )
}

fn desktop_entry_name() -> String {
    crate::theme::flatpak_app_id().unwrap_or_else(|| "battery-life".into())
}

fn send_notification(
    session: &Connection,
    summary: &str,
    body: &str,
    with_sound: bool,
) -> zbus::Result<()> {
    let sound = with_sound.then(sound_path).flatten();
    let desktop_entry = desktop_entry_name();
    let mut hints = HashMap::from([
        ("desktop-entry", Variant::from(desktop_entry.as_str())),
        ("urgency", Variant::from(1u8)),
    ]);
    if with_sound {
        if let Some(path) = sound.as_deref().and_then(Path::to_str) {
            hints.insert("sound-file", Variant::from(path));
        } else {
            eprintln!("Battery Life: bundled notification sound not found");
        }
    } else {
        hints.insert("suppress-sound", Variant::from(true));
    }
    zbus::block_on(session.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "Notify",
        &(
            "Battery Life",
            0u32,
            "battery-caution-symbolic",
            summary,
            body,
            Vec::<&str>::new(),
            hints,
            -1i32,
        ),
    ))?;
    Ok(())
}

fn stage_sound_for_host(source: &Path, cache_root: &Path) -> Option<PathBuf> {
    let bytes = std::fs::read(source).ok()?;
    let dest_dir = cache_root.join("sounds");
    std::fs::create_dir_all(&dest_dir).ok()?;
    let dest = dest_dir.join("low-battery.wav");
    if std::fs::read(&dest).ok().as_deref() != Some(bytes.as_slice()) {
        std::fs::write(&dest, &bytes).ok()?;
    }
    Some(dest)
}

fn sound_path() -> Option<PathBuf> {
    let installed = std::env::current_exe().ok().and_then(|exe| {
        exe.parent()?
            .join("../share/battery-life/sounds/low-battery.wav")
            .canonicalize()
            .ok()
    });
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/sounds/low-battery.wav");
    let resolved = installed.or(Some(source)).filter(|path| path.is_file())?;
    if crate::theme::flatpak_app_id().is_some()
        && let Some(cache_root) = crate::theme::flatpak_cache_root()
    {
        return stage_sound_for_host(&resolved, &cache_root).or(Some(resolved));
    }
    Some(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_notification_sound_is_a_short_pcm_wave() {
        let bytes =
            std::fs::read(sound_path().expect("notification sound must be bundled")).unwrap();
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
                |_| {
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

        let disabled = Appearance {
            notification_threshold: 0,
            ..Appearance::default()
        };
        alerts.check(std::slice::from_ref(&device), now, &disabled, |_| {
            sent += 1;
            Ok(())
        });
        assert_eq!(sent, 0);

        let mut muted = Appearance::default();
        muted.muted_devices.insert("mouse".into());
        alerts.check(std::slice::from_ref(&device), now, &muted, |_| {
            sent += 1;
            Ok(())
        });
        assert_eq!(sent, 0);

        let mut hidden = Appearance::default();
        hidden.hidden_devices.insert("mouse".into());
        alerts.check(std::slice::from_ref(&device), now, &hidden, |_| {
            sent += 1;
            Ok(())
        });
        assert_eq!(sent, 0);

        let low_threshold = Appearance {
            notification_threshold: 15,
            ..Appearance::default()
        };
        alerts.check(std::slice::from_ref(&device), now, &low_threshold, |_| {
            sent += 1;
            Ok(())
        });
        assert_eq!(sent, 0);

        let custom = Appearance {
            notification_threshold: 20,
            ..Appearance::default()
        };
        alerts.check(std::slice::from_ref(&device), now, &custom, |_| {
            sent += 1;
            Ok(())
        });
        assert_eq!(sent, 1);
    }

    #[test]
    fn stage_sound_for_host_copies_wave_file() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/sounds/low-battery.wav");
        let cache =
            std::env::temp_dir().join(format!("battery-life-sound-stage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        let staged = stage_sound_for_host(&source, &cache).expect("sound file must stage");
        assert_eq!(
            std::fs::read(&staged).unwrap(),
            std::fs::read(&source).unwrap()
        );
        let _ = std::fs::remove_dir_all(&cache);
    }
}
