use crate::{
    i18n::Language,
    model::{Device, State},
    theme::ThemePreference,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::Path};

pub const DEFAULT_NOTIFICATION_THRESHOLD: u8 = 25;
pub const THRESHOLD_OPTIONS: [u8; 7] = [0, 10, 15, 20, 25, 30, 40];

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
    pub fn from_devices(devices: &[Device]) -> Self {
        let lowest = devices
            .iter()
            .filter(|d| d.state == State::Ready && d.charging != Some(true))
            .filter_map(Device::effective_percent)
            .min();
        match lowest {
            Some(p) if p <= 15 => Self::Low,
            Some(p) if p <= 50 => Self::Mid,
            Some(p) if p <= 85 => Self::High,
            Some(_) => Self::Full,
            None => Self::High,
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
    pub muted_devices: BTreeSet<String>,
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
            muted_devices: BTreeSet::new(),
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
    pub fn load() -> Self {
        let Some(path) = crate::history::state_path().map(|p| p.with_file_name("tray-icon.json")) else {
            return Self::default();
        };
        let data = match std::fs::read(&path) {
            Ok(data) => data,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(error) => {
                eprintln!("Battery Life: could not read settings: {error}");
                return Self::default();
            }
        };
        match serde_json::from_slice::<SavedAppearance>(&data) {
            Ok(SavedAppearance::Current(appearance)) => appearance,
            Ok(SavedAppearance::OrientationOnly(orientation)) => Self { orientation, ..Self::default() },
            Err(error) => {
                eprintln!("Battery Life: invalid settings file, using defaults: {error}");
                Self::default()
            }
        }
    }

    pub fn save(&self) -> anyhow::Result<()> {
        if let Some(path) = crate::history::state_path() {
            crate::history::save_json(&path.with_file_name("tray-icon.json"), self)?;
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
        let style = if self.style == Style::Color { "_color" } else { "" };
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

pub fn theme_path() -> String {
    let installed = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent()?.join("../share/battery-life/icons").canonicalize().ok());
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/tray-icons");
    installed
        .unwrap_or(source)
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
        assert_eq!(TrayLevel::from_devices(&[high.clone(), charging_low]), TrayLevel::Full);
        assert_eq!(TrayLevel::from_devices(&[high, mid]), TrayLevel::Mid);
        assert_eq!(TrayLevel::from_devices(&[]), TrayLevel::High);
    }

    #[test]
    fn icon_names_exist_for_every_orientation_style_and_level() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("packaging/tray-icons/hicolor/scalable/status");
        for orientation in Orientation::OPTIONS {
            for style in Style::OPTIONS {
                let appearance = Appearance { orientation, style, ..Appearance::default() };
                for level in [TrayLevel::Low, TrayLevel::Mid, TrayLevel::High, TrayLevel::Full] {
                    let name = appearance.icon_name(level);
                    assert!(dir.join(format!("{name}.svg")).is_file(), "missing icon {name}.svg");
                }
            }
        }
    }
}
