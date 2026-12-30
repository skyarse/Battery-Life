use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, env, sync::OnceLock};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    System,
    English,
    Russian,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolvedLanguage {
    English,
    Russian,
}

impl Language {
    pub const OPTIONS: [Self; 3] = [Self::System, Self::English, Self::Russian];

    pub fn resolve(self) -> ResolvedLanguage {
        match self {
            Self::English => ResolvedLanguage::English,
            Self::Russian => ResolvedLanguage::Russian,
            Self::System => detect_system_language(),
        }
    }
}

fn detect_system_language() -> ResolvedLanguage {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = env::var(var) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return parse_locale(trimmed);
            }
        }
    }
    ResolvedLanguage::English
}

fn parse_locale(locale: &str) -> ResolvedLanguage {
    let primary = locale
        .split(['.', '@', '_', '-'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if primary == "ru" {
        ResolvedLanguage::Russian
    } else {
        ResolvedLanguage::English
    }
}

fn en_catalog() -> &'static BTreeMap<String, String> {
    static EN: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    EN.get_or_init(|| {
        serde_json::from_str(include_str!("../locales/en.json")).expect("valid en.json")
    })
}

fn ru_catalog() -> &'static BTreeMap<String, String> {
    static RU: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    RU.get_or_init(|| {
        serde_json::from_str(include_str!("../locales/ru.json")).expect("valid ru.json")
    })
}

impl ResolvedLanguage {
    pub fn t(self, key: &str) -> &'static str {
        let preferred = match self {
            Self::English => en_catalog(),
            Self::Russian => ru_catalog(),
        };
        preferred
            .get(key)
            .or_else(|| en_catalog().get(key))
            .map(String::as_str)
            .unwrap_or("")
    }

    pub fn t_fmt(self, key: &str, args: &[(&str, String)]) -> String {
        let mut text = self.t(key).to_owned();
        for (name, value) in args {
            text = text.replace(&format!("{{{name}}}"), value);
        }
        text
    }

    pub fn format_interval(self, seconds: u16) -> String {
        if seconds.is_multiple_of(60) {
            self.t_fmt("interval_minutes", &[("value", (seconds / 60).to_string())])
        } else {
            self.t_fmt("interval_seconds", &[("value", seconds.to_string())])
        }
    }

    /// Translates only known generic fallback device names; user/hardware device names are never altered.
    pub fn device_name(self, name: &str) -> String {
        match name {
            "Bluetooth device" | "Устройство Bluetooth" => {
                self.t("generic_bluetooth").to_owned()
            }
            "Wireless device" | "Беспроводное устройство" => {
                self.t("generic_wireless").to_owned()
            }
            _ => name.to_owned(),
        }
    }

    pub fn level(self, level: &str) -> String {
        match normalize_level(level) {
            Some("Critical") => self.t("level_critical").to_owned(),
            Some("Low") => self.t("level_low").to_owned(),
            Some("Medium") => self.t("level_medium").to_owned(),
            Some("High") => self.t("level_high").to_owned(),
            Some("Full") => self.t("level_full").to_owned(),
            _ => level.to_owned(),
        }
    }

    /// Translates internal message strings produced in canonical English (including composed detail/warning strings).
    pub fn message(self, text: &str) -> String {
        if self == Self::English || text.is_empty() {
            return text.to_owned();
        }
        let en = en_catalog();
        let ru = ru_catalog();
        if let Some(key) = en.iter().find_map(|(k, v)| (v == text).then_some(k))
            && let Some(translated) = ru.get(key)
        {
            return translated.clone();
        }
        // Handle composed detail messages with prefix/suffix or dynamic context.
        let prefix_en = en
            .get("detail_last_known_prefix")
            .map(String::as_str)
            .unwrap_or("");
        if let Some(rest) = text
            .strip_prefix(prefix_en)
            .filter(|_| !prefix_en.is_empty())
        {
            return format!(
                "{}{}",
                self.t("detail_last_known_prefix"),
                self.message(rest)
            );
        }
        let suffix_en = en
            .get("detail_last_known_suffix")
            .map(String::as_str)
            .unwrap_or("");
        if let Some(base) = text
            .strip_suffix(suffix_en)
            .filter(|_| !suffix_en.is_empty())
        {
            return format!(
                "{}{}",
                self.message(base),
                self.t("detail_last_known_suffix")
            );
        }
        for (warn_key, sep) in [
            ("warn_system_dbus", ": "),
            ("warn_save_history", ": "),
            ("warn_save_samples", ": "),
        ] {
            let prefix = format!(
                "{}{sep}",
                en.get(warn_key).map(String::as_str).unwrap_or("")
            );
            if let Some(rest) = text.strip_prefix(&prefix) {
                return format!("{}{sep}{rest}", self.t(warn_key));
            }
        }
        translate_dynamic_protocol_message(self, text).unwrap_or_else(|| text.to_owned())
    }
}

fn translate_dynamic_protocol_message(lang: ResolvedLanguage, text: &str) -> Option<String> {
    if lang == ResolvedLanguage::English {
        return None;
    }
    if let Some(rest) = text.strip_prefix("Unknown MCHOSE battery reply (level ")
        && let Some((percent, tail)) = rest.split_once(", status ")
        && let Some(status) = tail.strip_suffix(')')
    {
        return Some(lang.t_fmt(
            "detail_mchose_unknown",
            &[("percent", percent.into()), ("status", status.into())],
        ));
    }
    if let Some(rest) = text.strip_prefix("Incomplete query write: ")
        && let Some((written, expected)) = rest.split_once('/')
    {
        return Some(lang.t_fmt(
            "detail_incomplete_write",
            &[("written", written.into()), ("expected", expected.into())],
        ));
    }
    if let Some((head, tail)) = text.split_once(": ") {
        let translated_head = head
            .replace("identification query", "запрос идентификации")
            .replace("identification reply", "ответ идентификации")
            .replace("connection query", "запрос связи")
            .replace("connection reply", "ответ о связи")
            .replace("battery query", "запрос заряда")
            .replace("battery reply", "ответ о заряде");
        if translated_head != head {
            return Some(format!("{translated_head}: {}", lang.message(tail)));
        }
    }
    None
}

pub fn normalize_level(level: &str) -> Option<&'static str> {
    match level {
        "Critical" | "Критический" => Some("Critical"),
        "Low" | "Низкий" => Some("Low"),
        "Medium" | "Средний" => Some("Medium"),
        "High" | "Высокий" => Some("High"),
        "Full" | "Полный" => Some("Full"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn placeholders(s: &str) -> BTreeSet<String> {
        let mut set = BTreeSet::new();
        let mut rest = s;
        while let Some(start) = rest.find('{') {
            rest = &rest[start + 1..];
            if let Some(end) = rest.find('}') {
                set.insert(rest[..end].to_owned());
                rest = &rest[end + 1..];
            } else {
                break;
            }
        }
        set
    }

    #[test]
    fn translation_catalogs_have_matching_keys_and_placeholders() {
        let en = en_catalog();
        let ru = ru_catalog();
        assert_eq!(
            en.keys().collect::<BTreeSet<_>>(),
            ru.keys().collect::<BTreeSet<_>>()
        );
        for (key, en_val) in en {
            let ru_val = &ru[key];
            assert!(!en_val.is_empty(), "empty en value for {key}");
            assert!(!ru_val.is_empty(), "empty ru value for {key}");
            assert_eq!(
                placeholders(en_val),
                placeholders(ru_val),
                "placeholder mismatch for {key}"
            );
        }
    }

    #[test]
    fn user_device_names_are_never_mutated_by_translation() {
        assert_eq!(
            ResolvedLanguage::English.device_name("Наушники Заряд Низкий"),
            "Наушники Заряд Низкий"
        );
        assert_eq!(
            ResolvedLanguage::Russian.device_name("My Wireless Mouse"),
            "My Wireless Mouse"
        );
        assert_eq!(
            ResolvedLanguage::Russian.device_name("Bluetooth device"),
            "Устройство Bluetooth"
        );
        assert_eq!(
            ResolvedLanguage::English.device_name("Устройство Bluetooth"),
            "Bluetooth device"
        );
    }

    #[test]
    fn locale_detection_falls_back_to_english() {
        assert_eq!(parse_locale("ru_RU.UTF-8"), ResolvedLanguage::Russian);
        assert_eq!(parse_locale("ru"), ResolvedLanguage::Russian);
        assert_eq!(parse_locale("en_US.UTF-8"), ResolvedLanguage::English);
        assert_eq!(parse_locale("de_DE.UTF-8"), ResolvedLanguage::English);
        assert_eq!(parse_locale("C"), ResolvedLanguage::English);
    }

    #[test]
    fn saved_preferences_deserialize_all_language_variants() {
        let legacy: crate::tray_icon::Appearance =
            serde_json::from_str(r#"{"orientation":"left","style":"color"}"#).unwrap();
        assert_eq!(legacy.language, Language::System);
        let ru: crate::tray_icon::Appearance =
            serde_json::from_str(r#"{"language":"russian"}"#).unwrap();
        assert_eq!(ru.language, Language::Russian);
        let en: crate::tray_icon::Appearance =
            serde_json::from_str(r#"{"language":"english"}"#).unwrap();
        assert_eq!(en.language, Language::English);
    }

    #[test]
    fn dynamic_protocol_errors_translate_completely() {
        let msg = "Unknown MCHOSE battery reply (level 50, status 0x05)";
        assert_eq!(
            ResolvedLanguage::Russian.message(msg),
            "Неизвестный ответ MCHOSE о батарее (уровень 50, статус 0x05)"
        );
        assert_eq!(ResolvedLanguage::English.message(msg), msg);
    }
}
