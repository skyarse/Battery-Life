use crate::i18n::{ResolvedLanguage, normalize_level};
use chrono::{DateTime, Local};
use serde::Serialize;
use std::time::{SystemTime, UNIX_EPOCH};

pub const LOW_BATTERY_PERCENT: u8 = 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Missing,
    Unavailable,
    PermissionDenied,
    Ready,
    Stale,
    Offline,
}

#[derive(Clone, Debug, Serialize)]
pub struct Device {
    pub id: String,
    #[serde(skip)]
    pub legacy_id: Option<String>,
    #[serde(skip)]
    pub receiver: Option<String>,
    pub name: String,
    pub percent: Option<u8>,
    pub level: Option<String>,
    pub charging: Option<bool>,
    pub approximate: bool,
    pub state: State,
    pub source: String,
    pub detail: String,
    pub updated_at: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub poll_time: bool,
}

impl Device {
    pub fn new(id: &str, name: &str, detail: &str) -> Self {
        Self {
            id: id.into(),
            legacy_id: None,
            receiver: None,
            name: name.into(),
            percent: None,
            level: None,
            charging: None,
            approximate: false,
            state: State::Missing,
            source: String::new(),
            detail: detail.into(),
            updated_at: None,
            poll_time: false,
        }
    }

    pub fn reading(
        &mut self,
        percent: Option<u8>,
        level: Option<String>,
        charging: Option<bool>,
        approximate: bool,
        source: &str,
    ) {
        let charging_only = percent.is_none() && level.is_none() && charging == Some(true);
        if percent.is_some_and(|p| p > 100)
            || (percent.is_none() && level.is_none() && !charging_only)
        {
            return;
        }
        self.percent = percent;
        self.level = level.map(|raw| normalize_level(&raw).map(str::to_owned).unwrap_or(raw));
        self.charging = charging;
        self.approximate = approximate;
        self.source = source.into();
        self.state = State::Ready;
        self.updated_at = Some(now());
        self.poll_time = false;
        self.detail = if charging_only {
            "The receiver does not report a percentage while charging"
        } else if approximate {
            "Approximate level reported by the device"
        } else {
            "Reading reported by the device"
        }
        .into();
    }

    pub fn source_label(&self, lang: ResolvedLanguage) -> String {
        match self.reading_time() {
            Some(time) if self.poll_time => {
                format!("{} · {} {time}", self.source, lang.t("polled_at"))
            }
            Some(time) => format!("{} · {time}", self.source),
            None => self.source.clone(),
        }
    }

    fn reading_time(&self) -> Option<String> {
        let timestamp = i64::try_from(self.updated_at?).ok()?;
        let datetime = DateTime::from_timestamp(timestamp, 0)?.with_timezone(&Local);
        Some(datetime.format("%d.%m.%Y %H:%M:%S").to_string())
    }

    pub fn is_low_battery(&self) -> bool {
        self.is_low_battery_at(LOW_BATTERY_PERCENT)
    }

    pub fn is_low_battery_at(&self, threshold: u8) -> bool {
        if self.state != State::Ready || self.charging == Some(true) {
            return false;
        }
        let level_low = self
            .level
            .as_deref()
            .and_then(normalize_level)
            .is_some_and(|lvl| matches!(lvl, "Critical" | "Low"));
        let percent_low = threshold > 0 && self.percent.is_some_and(|percent| percent <= threshold);
        percent_low || (threshold > 0 && level_low)
    }

    /// Returns a comparable 0..=100 value for tray icon level selection without inventing displayed percentages.
    pub fn effective_percent(&self) -> Option<u8> {
        if let Some(p) = self.percent {
            return Some(p);
        }
        match self.level.as_deref().and_then(normalize_level) {
            Some("Critical") => Some(5),
            Some("Low") => Some(15),
            Some("Medium") => Some(50),
            Some("High") => Some(80),
            Some("Full") => Some(100),
            _ => None,
        }
    }

    pub fn label(&self, lang: ResolvedLanguage) -> String {
        self.label_at(lang, LOW_BATTERY_PERCENT)
    }

    pub fn label_at(&self, lang: ResolvedLanguage, low_threshold: u8) -> String {
        if self.state == State::Ready
            && self.charging == Some(true)
            && self.percent.is_none()
            && self.level.is_none()
        {
            return lang.t("state_charging").into();
        }
        let value = match self.state {
            State::Offline if self.percent.is_none() && self.level.is_none() => {
                return lang.t("state_offline").into();
            }
            State::Ready | State::Stale | State::Offline => {
                if let Some(p) = self.percent {
                    format!("{}{p}%", if self.approximate { "≈" } else { "" })
                } else {
                    self.level
                        .as_deref()
                        .map(|lvl| lang.level(lvl))
                        .unwrap_or_else(|| lang.t("state_no_data").into())
                }
            }
            State::Missing => lang.t("state_missing").into(),
            State::Unavailable => lang.t("state_unavailable").into(),
            State::PermissionDenied => lang.t("state_permission_denied").into(),
        };
        let status = if self.state == State::Offline {
            Some(lang.t("state_offline_tag"))
        } else if self.charging == Some(true) {
            Some(lang.t("state_charging_tag"))
        } else if self.state == State::Stale {
            Some(lang.t("state_stale_tag"))
        } else if self.percent.is_some() && self.is_low_battery_at(low_threshold) {
            Some(lang.t("state_low_tag"))
        } else {
            None
        };
        match (self.percent, status) {
            (_, None) => value,
            (Some(_), Some(status)) => format!("{status} · {value}"),
            (None, Some(status)) => format!("{value} · {status}"),
        }
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn expected() -> Vec<Device> {
    vec![
        Device::new(
            "zaopin",
            "ZAOPIN Z2 Max",
            "Connect the mouse and its USB receiver",
        ),
        Device::new(
            "logitech",
            "Logitech G304",
            "Connect the mouse and its LIGHTSPEED receiver",
        ),
        Device::new(
            "8bitdo",
            "8BitDo Pro 2",
            "Connect the controller over Bluetooth in X mode",
        ),
        Device::new(
            "ciy",
            "CIY Tester 68",
            "The 2.4 GHz battery protocol is unconfirmed; checking system sources",
        ),
        Device::new(
            "mchose",
            "MCHOSE V9 PRO",
            "Connect the headset and its USB receiver",
        ),
    ]
}

pub fn identify(name: &str) -> Option<&'static str> {
    let n = name.to_lowercase();
    if n.contains("zaopin") || n.contains("z2 max") {
        Some("zaopin")
    } else if n.contains("g304") || n.contains("g305") {
        Some("logitech")
    } else if n.contains("8bitdo") || n.contains("8bit do") {
        Some("8bitdo")
    } else if n.contains("tester68")
        || n.contains("tester 68")
        || n.contains("ciy68")
        || n.contains("ciy 68")
    {
        Some("ciy")
    } else if n.contains("mchose") && n.contains("v9") {
        Some("mchose")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_keyboard_is_not_misidentified_as_ciy() {
        assert_eq!(identify("MonsGeek Keyboard"), None);
        assert_eq!(
            identify("G304 Lightspeed Wireless Gaming Mouse"),
            Some("logitech")
        );
    }

    #[test]
    fn labels_format_cleanly_in_english_and_russian() {
        let mut device = Device::new("mouse", "ZAOPIN Z2 Max", "");
        device.reading(Some(12), None, Some(false), true, "USB HID");
        assert_eq!(
            device.label(ResolvedLanguage::English),
            "low battery · ≈12%"
        );
        assert_eq!(
            device.label(ResolvedLanguage::Russian),
            "низкий заряд · ≈12%"
        );

        device.reading(None, Some("Низкий".into()), Some(false), true, "Bluetooth");
        assert!(device.is_low_battery());
        assert_eq!(device.label(ResolvedLanguage::English), "Low");
        assert_eq!(device.label(ResolvedLanguage::Russian), "Низкий");

        device.reading(Some(22), None, Some(false), false, "USB HID");
        assert_eq!(
            device.label_at(ResolvedLanguage::English, 25),
            "low battery · 22%"
        );
        assert_eq!(device.label_at(ResolvedLanguage::English, 15), "22%");
    }
}
