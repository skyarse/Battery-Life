use crate::{
    i18n::{Language, ResolvedLanguage},
    model::{Device, LOW_BATTERY_PERCENT, State},
    theme::ThemePreference,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

pub const DEFAULT_NOTIFICATION_THRESHOLD: u8 = 25;
pub const THRESHOLD_OPTIONS: [u8; 7] = [0, 10, 15, 20, 25, 30, 40];
pub const DEFAULT_POLL_INTERVAL_SECS: u16 = 30;
pub const POLL_INTERVAL_OPTIONS: [u16; 4] = [15, 30, 60, 300];
pub const SLEEP_GRACE_SECS: u64 = 15 * 60;
const HYSTERESIS_PERCENT: u8 = 5;
const MAX_CUSTOM_NAME_CHARS: usize = 80;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Orientation {
    #[default]
    Default,
    Left,
    Right,
    UpsideDown,
}

impl Orientation {
    pub const OPTIONS: [Self; 4] = [Self::Default, Self::Left, Self::Right, Self::UpsideDown];
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Style {
    Color,
    #[default]
    Monochrome,
}

impl Style {
    pub const OPTIONS: [Self; 2] = [Self::Color, Self::Monochrome];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayLevel {
    Low,
    Mid,
    High,
    Full,
}

impl TrayLevel {
    #[cfg(test)]
    pub fn from_devices(devices: &[Device]) -> Self {
        Self::from_devices_with_threshold(devices, LOW_BATTERY_PERCENT)
    }

    #[cfg(test)]
    pub fn from_devices_with_threshold<'a>(
        devices: impl IntoIterator<Item = &'a Device>,
        low_threshold: u8,
    ) -> Self {
        Self::from_devices_smoothed(devices, low_threshold, None, 0)
    }

    pub fn from_devices_smoothed<'a>(
        devices: impl IntoIterator<Item = &'a Device>,
        low_threshold: u8,
        previous: Option<Self>,
        now: u64,
    ) -> Self {
        let low_cutoff = if low_threshold > 0 {
            low_threshold
        } else {
            LOW_BATTERY_PERCENT
        };
        let mut lowest: Option<u8> = None;
        let mut any_low = false;
        for d in devices.into_iter().filter(|d| {
            if d.charging == Some(true) {
                return false;
            }
            match d.state {
                State::Ready => true,
                // Keep recently-sleeping wireless devices in the icon level for a short grace window.
                State::Offline | State::Stale => d
                    .updated_at
                    .is_some_and(|ts| now > 0 && now.saturating_sub(ts) <= SLEEP_GRACE_SECS),
                State::Missing | State::Unavailable | State::PermissionDenied => false,
            }
        }) {
            if d.is_low_battery_at(low_cutoff) {
                any_low = true;
            }
            if let Some(p) = d.effective_percent() {
                lowest = Some(lowest.map_or(p, |cur| cur.min(p)));
            }
        }
        if any_low {
            return Self::Low;
        }
        let Some(p) = lowest else {
            return Self::High;
        };
        let raw = if p <= low_cutoff {
            Self::Low
        } else if p <= 50 {
            Self::Mid
        } else if p <= 85 {
            Self::High
        } else {
            Self::Full
        };
        // Apply upward-only hysteresis so small voltage bounces right on a threshold do not flicker the icon.
        match (previous, raw) {
            (Some(Self::Low), Self::Mid) if p <= low_cutoff.saturating_add(HYSTERESIS_PERCENT) => {
                Self::Low
            }
            (Some(Self::Mid), Self::High) if p <= 50 + HYSTERESIS_PERCENT => Self::Mid,
            (Some(Self::High), Self::Full) if p <= 85 + HYSTERESIS_PERCENT => Self::High,
            _ => raw,
        }
    }

    pub fn fallback_system_icon(self) -> &'static str {
        match self {
            Self::Low => "battery-caution-symbolic",
            Self::Mid => "battery-low-symbolic",
            Self::High => "battery-good-symbolic",
            Self::Full => "battery-full-symbolic",
        }
    }
}

fn default_threshold() -> u8 {
    DEFAULT_NOTIFICATION_THRESHOLD
}

fn default_true() -> bool {
    true
}

fn default_poll_interval() -> u16 {
    DEFAULT_POLL_INTERVAL_SECS
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct Appearance {
    pub orientation: Orientation,
    pub style: Style,
    pub language: Language,
    pub theme: ThemePreference,
    #[serde(default = "default_threshold")]
    pub notification_threshold: u8,
    #[serde(default = "default_true")]
    pub notification_sound: bool,
    #[serde(default = "default_poll_interval")]
    pub poll_interval_secs: u16,
    pub muted_devices: BTreeSet<String>,
    #[serde(default)]
    pub hidden_devices: BTreeSet<String>,
    #[serde(default)]
    pub custom_names: BTreeMap<String, String>,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            orientation: Orientation::Default,
            style: Style::Monochrome,
            language: Language::System,
            theme: ThemePreference::System,
            notification_threshold: DEFAULT_NOTIFICATION_THRESHOLD,
            notification_sound: true,
            poll_interval_secs: DEFAULT_POLL_INTERVAL_SECS,
            muted_devices: BTreeSet::new(),
            hidden_devices: BTreeSet::new(),
            custom_names: BTreeMap::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SavedAppearance {
    Current(Appearance),
    OrientationOnly(Orientation),
}

impl Appearance {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let data = match fs::read(path) {
            Ok(data) => data,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(error.into()),
        };
        let mut loaded = match serde_json::from_slice::<SavedAppearance>(&data)? {
            SavedAppearance::Current(appearance) => appearance,
            SavedAppearance::OrientationOnly(orientation) => Self {
                orientation,
                ..Self::default()
            },
        };
        loaded.sanitize();
        Ok(loaded)
    }

    fn sanitize(&mut self) {
        if !POLL_INTERVAL_OPTIONS.contains(&self.poll_interval_secs) {
            self.poll_interval_secs = DEFAULT_POLL_INTERVAL_SECS;
        }
        if !THRESHOLD_OPTIONS.contains(&self.notification_threshold) {
            self.notification_threshold = DEFAULT_NOTIFICATION_THRESHOLD;
        }
    }

    pub fn visual_low_threshold(&self) -> u8 {
        if self.notification_threshold > 0 {
            self.notification_threshold
        } else {
            LOW_BATTERY_PERCENT
        }
    }

    pub fn poll_interval(&self) -> Duration {
        let secs = if POLL_INTERVAL_OPTIONS.contains(&self.poll_interval_secs) {
            self.poll_interval_secs
        } else {
            DEFAULT_POLL_INTERVAL_SECS
        };
        Duration::from_secs(u64::from(secs))
    }

    pub fn is_hidden(&self, id: &str) -> bool {
        self.hidden_devices.contains(id)
    }

    pub fn display_name(&self, device: &Device, lang: ResolvedLanguage) -> String {
        self.custom_names
            .get(&device.id)
            .map(|name| name.trim())
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| lang.device_name(&device.name))
    }

    pub fn set_custom_name(&mut self, id: String, name: &str) {
        let trimmed: String = name.trim().chars().take(MAX_CUSTOM_NAME_CHARS).collect();
        if trimmed.is_empty() {
            self.custom_names.remove(&id);
        } else {
            self.custom_names.insert(id, trimmed);
        }
    }

    pub fn save(&self, path: Option<&Path>) -> anyhow::Result<()> {
        if let Some(path) = path {
            crate::history::save_json(path, self)?;
        }
        Ok(())
    }

    pub fn icon_name(&self, level: TrayLevel) -> String {
        let orientation = match self.orientation {
            Orientation::Default => "normal",
            Orientation::Left => "left",
            Orientation::Right => "right",
            Orientation::UpsideDown => "inverted",
        };
        let style = if self.style == Style::Color {
            "_color"
        } else {
            ""
        };
        let suffix = match level {
            TrayLevel::Low => "_low",
            TrayLevel::Mid => "_mid",
            TrayLevel::High => "",
            TrayLevel::Full => "_full",
        };
        // KDE uses hyphen-separated prefixes to look up fallback icons.
        format!("battery_life_tray_{orientation}{style}{suffix}-symbolic")
    }
}

fn stage_icons_for_host(source_root: &Path, cache_root: &Path) -> Option<PathBuf> {
    let src_status = source_root.join("hicolor/scalable/status");
    let entries = fs::read_dir(&src_status).ok()?;
    let dest_root = cache_root.join("icons");
    let dest_status = dest_root.join("hicolor/scalable/status");
    fs::create_dir_all(&dest_status).ok()?;
    let mut staged = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("svg") || !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name() else {
            continue;
        };
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let dest = dest_status.join(name);
        if fs::read(&dest).ok().as_deref() != Some(bytes.as_slice()) {
            fs::write(&dest, &bytes).ok()?;
        }
        staged += 1;
    }
    (staged > 0).then_some(dest_root)
}

pub fn theme_path() -> String {
    let installed = std::env::current_exe().ok().and_then(|exe| {
        exe.parent()?
            .join("../share/battery-life/icons")
            .canonicalize()
            .ok()
    });
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/tray-icons");
    let resolved = installed.unwrap_or(source);
    let host_visible = if crate::theme::flatpak_app_id().is_some()
        && let Some(cache_root) = crate::theme::flatpak_cache_root()
    {
        stage_icons_for_host(&resolved, &cache_root).unwrap_or(resolved)
    } else {
        resolved
    };
    host_visible
        .to_str()
        .map(str::to_owned)
        .filter(|path| Path::new(path).is_dir())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_level_picks_lowest_active_non_charging_device() {
        let mut high = Device::new("a", "Mouse", "");
        high.reading(Some(92), None, Some(false), false, "test");
        let mut mid = Device::new("b", "Headset", "");
        mid.reading(Some(40), None, Some(false), false, "test");
        let mut charging_low = Device::new("c", "Pad", "");
        charging_low.reading(Some(10), None, Some(true), false, "test");

        assert_eq!(TrayLevel::from_devices(&[high.clone()]), TrayLevel::Full);
        assert_eq!(
            TrayLevel::from_devices(&[high.clone(), charging_low]),
            TrayLevel::Full
        );
        assert_eq!(TrayLevel::from_devices(&[high, mid]), TrayLevel::Mid);
        assert_eq!(TrayLevel::from_devices(&[]), TrayLevel::High);

        let mut twenty_two = Device::new("d", "Mouse", "");
        twenty_two.reading(Some(22), None, Some(false), false, "test");
        assert_eq!(
            TrayLevel::from_devices_with_threshold(&[twenty_two.clone()], 25),
            TrayLevel::Low
        );
        assert_eq!(
            TrayLevel::from_devices_with_threshold(&[twenty_two.clone()], 15),
            TrayLevel::Mid
        );

        let mut stale_mid = twenty_two.clone();
        stale_mid.state = State::Stale;
        stale_mid.updated_at = Some(10);
        for (now, expected) in [(910, TrayLevel::Mid), (911, TrayLevel::High)] {
            assert_eq!(
                TrayLevel::from_devices_smoothed([&stale_mid], 15, None, now),
                expected
            );
        }

        let mut offline_low = twenty_two;
        offline_low.state = State::Offline;
        assert_eq!(
            TrayLevel::from_devices_with_threshold(&[offline_low], 25),
            TrayLevel::High
        );

        // Textual Low level must still show TrayLevel::Low even when numeric threshold is 10%.
        let mut textual_low = Device::new("pad", "8BitDo Pro 2", "");
        textual_low.reading(None, Some("Low".into()), Some(false), true, "UPower");
        assert_eq!(
            TrayLevel::from_devices_with_threshold(&[textual_low], 10),
            TrayLevel::Low
        );
    }

    #[test]
    fn tray_level_smooths_brief_sleep_and_threshold_voltage_bounce() {
        let now = 10_000;
        let mut mouse = Device::new("zaopin", "ZAOPIN Z2 Max", "");
        mouse.reading(Some(50), None, Some(false), true, "USB HID");
        mouse.updated_at = Some(now - 120);
        let mut headset = Device::new("mchose", "MCHOSE V9 PRO", "");
        headset.reading(Some(60), None, Some(false), true, "USB HID");
        headset.updated_at = Some(now);

        // Active at 50% -> Mid (orange).
        let level =
            TrayLevel::from_devices_smoothed(&[mouse.clone(), headset.clone()], 25, None, now);
        assert_eq!(level, TrayLevel::Mid);

        // Mouse falls asleep for 2 minutes (within 15 min grace) -> icon stays Mid instead of flipping to green.
        mouse.state = State::Offline;
        let sleeping = TrayLevel::from_devices_smoothed(
            &[mouse.clone(), headset.clone()],
            25,
            Some(level),
            now,
        );
        assert_eq!(sleeping, TrayLevel::Mid);

        // After > 15 minutes offline, mouse is ignored and icon switches to High (60% headset).
        let long_offline = TrayLevel::from_devices_smoothed(
            &[mouse.clone(), headset.clone()],
            25,
            Some(sleeping),
            now + SLEEP_GRACE_SECS + 1,
        );
        assert_eq!(long_offline, TrayLevel::High);

        // Voltage bounce 50% -> 55% stays Mid (hysteresis); rising to 56%+ transitions cleanly to High.
        mouse.state = State::Ready;
        mouse.percent = Some(55);
        assert_eq!(
            TrayLevel::from_devices_smoothed(
                &[mouse.clone(), headset.clone()],
                25,
                Some(TrayLevel::Mid),
                now
            ),
            TrayLevel::Mid
        );
        mouse.percent = Some(56);
        assert_eq!(
            TrayLevel::from_devices_smoothed(&[mouse, headset], 25, Some(TrayLevel::Mid), now),
            TrayLevel::High
        );
    }

    #[test]
    fn custom_names_hidden_devices_and_thresholds_behave_consistently() {
        let mut appearance = Appearance {
            notification_threshold: 18,
            poll_interval_secs: 42,
            ..Appearance::default()
        };
        appearance.sanitize();
        assert_eq!(
            appearance.notification_threshold,
            DEFAULT_NOTIFICATION_THRESHOLD
        );
        assert_eq!(appearance.poll_interval_secs, DEFAULT_POLL_INTERVAL_SECS);
        assert_eq!(appearance.visual_low_threshold(), 25);
        appearance.notification_threshold = 0;
        assert_eq!(appearance.visual_low_threshold(), LOW_BATTERY_PERCENT);
        assert_eq!(appearance.poll_interval(), Duration::from_secs(30));

        let device = Device::new("auto-bt-1", "Bluetooth device", "");
        assert_eq!(
            appearance.display_name(&device, ResolvedLanguage::Russian),
            "Устройство Bluetooth"
        );
        appearance.set_custom_name(device.id.clone(), "  Рабочие наушники  ");
        assert_eq!(
            appearance.display_name(&device, ResolvedLanguage::English),
            "Рабочие наушники"
        );
        appearance.set_custom_name(device.id.clone(), "   ");
        assert_eq!(
            appearance.display_name(&device, ResolvedLanguage::English),
            "Bluetooth device"
        );
    }

    #[test]
    fn icon_names_exist_for_every_orientation_style_and_level() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("packaging/tray-icons/hicolor/scalable/status");
        for orientation in Orientation::OPTIONS {
            for style in Style::OPTIONS {
                let appearance = Appearance {
                    orientation,
                    style,
                    ..Appearance::default()
                };
                for level in [
                    TrayLevel::Low,
                    TrayLevel::Mid,
                    TrayLevel::High,
                    TrayLevel::Full,
                ] {
                    let name = appearance.icon_name(level);
                    assert!(
                        dir.join(format!("{name}.svg")).is_file(),
                        "missing icon {name}.svg"
                    );
                }
            }
        }
    }

    #[test]
    fn stage_icons_for_host_copies_status_svgs_to_cache() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/tray-icons");
        let cache =
            std::env::temp_dir().join(format!("battery-life-icons-stage-{}", std::process::id()));
        let _ = fs::remove_dir_all(&cache);
        let staged = stage_icons_for_host(&source, &cache).expect("status icons must stage");
        assert!(
            staged
                .join("hicolor/scalable/status/battery_life_tray_normal-symbolic.svg")
                .is_file()
        );
        let _ = fs::remove_dir_all(&cache);
    }
}
