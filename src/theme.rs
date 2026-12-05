use serde::{Deserialize, Serialize};
use std::{env, fs, path::PathBuf};
use zbus::{blocking::Connection, zvariant::OwnedValue};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolvedTheme {
    Dark,
    Light,
}

impl ThemePreference {
    pub const OPTIONS: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn resolve(self, system: ResolvedTheme) -> ResolvedTheme {
        match self {
            Self::System => system,
            Self::Light => ResolvedTheme::Light,
            Self::Dark => ResolvedTheme::Dark,
        }
    }
}

pub fn detect_system_theme(session: Option<&Connection>) -> ResolvedTheme {
    if let Some(theme) = session.and_then(portal_color_scheme) {
        return theme;
    }
    kde_color_scheme().unwrap_or(ResolvedTheme::Dark)
}

fn portal_color_scheme(session: &Connection) -> Option<ResolvedTheme> {
    let reply = session
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Settings"),
            "Read",
            &("org.freedesktop.appearance", "color-scheme"),
        )
        .ok()?;
    let outer: OwnedValue = reply.body().deserialize().ok()?;
    let scheme = match &*outer {
        zbus::zvariant::Value::U32(n) => Some(*n),
        zbus::zvariant::Value::Value(inner) => u32::try_from(inner.as_ref()).ok(),
        _ => None,
    }?;
    match scheme {
        1 => Some(ResolvedTheme::Dark),
        2 => Some(ResolvedTheme::Light),
        _ => None,
    }
}

fn kde_color_scheme() -> Option<ResolvedTheme> {
    let mut dirs = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .into_iter()
        .collect::<Vec<_>>();
    dirs.extend(env::split_paths(&env::var_os("XDG_CONFIG_DIRS").unwrap_or_else(|| "/etc/xdg".into())));
    dirs.into_iter()
        .find_map(|dir| fs::read_to_string(dir.join("kdeglobals")).ok().and_then(|text| parse_kdeglobals_theme(&text)))
}

fn parse_kdeglobals_theme(config: &str) -> Option<ResolvedTheme> {
    let mut section = "";
    let mut bg_theme = None;
    let mut name_theme = None;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') {
            section = line;
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue; };
        let key = key.trim();
        let value = value.trim();
        if section == "[Colors:Window]" && key == "BackgroundNormal" {
            let rgb: Vec<u32> = value.split(',').filter_map(|part| part.trim().parse().ok()).collect();
            if rgb.len() >= 3 {
                let luminance = (rgb[0] * 299 + rgb[1] * 587 + rgb[2] * 114) / 1000;
                bg_theme = Some(if luminance >= 128 { ResolvedTheme::Light } else { ResolvedTheme::Dark });
            }
        } else if section == "[General]" && key == "ColorScheme" {
            let lower = value.to_ascii_lowercase();
            if lower.contains("dark") {
                name_theme = Some(ResolvedTheme::Dark);
            } else if lower.contains("light") {
                name_theme = Some(ResolvedTheme::Light);
            }
        }
    }
    bg_theme.or(name_theme)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kdeglobals_window_background_and_scheme_name() {
        assert_eq!(
            parse_kdeglobals_theme("[Colors:Window]\nBackgroundNormal=239,240,241\n"),
            Some(ResolvedTheme::Light)
        );
        assert_eq!(
            parse_kdeglobals_theme("[Colors:Window]\nBackgroundNormal=24,33,43\n"),
            Some(ResolvedTheme::Dark)
        );
        assert_eq!(
            parse_kdeglobals_theme("[General]\nColorScheme=BreezeLight\n"),
            Some(ResolvedTheme::Light)
        );
        assert_eq!(
            parse_kdeglobals_theme("[General]\nColorScheme=BreezeDark\n"),
            Some(ResolvedTheme::Dark)
        );
        assert_eq!(parse_kdeglobals_theme("[Other]\nColorScheme=BreezeLight\n"), None);
    }
}
