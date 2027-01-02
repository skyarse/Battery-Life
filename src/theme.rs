use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    path::{Path, PathBuf},
};
use zbus::{Connection, OwnedVariant};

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
}

fn detect_system_theme(session: &Connection) -> ResolvedTheme {
    portal_color_scheme(session)
        .or_else(kde_color_scheme)
        .unwrap_or(ResolvedTheme::Dark)
}

pub fn resolve_themes(
    preference: ThemePreference,
    session: &Connection,
) -> (ResolvedTheme, ResolvedTheme) {
    resolve_with(
        preference,
        || detect_system_theme(session),
        plasma_panel_theme,
    )
}

fn resolve_with(
    preference: ThemePreference,
    window: impl FnOnce() -> ResolvedTheme,
    panel: impl FnOnce() -> Option<ResolvedTheme>,
) -> (ResolvedTheme, ResolvedTheme) {
    match preference {
        ThemePreference::Light => (ResolvedTheme::Light, ResolvedTheme::Light),
        ThemePreference::Dark => (ResolvedTheme::Dark, ResolvedTheme::Dark),
        ThemePreference::System => {
            let system = window();
            (system, panel().unwrap_or(system))
        }
    }
}

fn portal_color_scheme(session: &Connection) -> Option<ResolvedTheme> {
    let reply = zbus::block_on(session.call_method(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some("org.freedesktop.portal.Settings"),
        "Read",
        &("org.freedesktop.appearance", "color-scheme"),
    ))
    .ok()?;
    let outer: OwnedVariant = reply.body().deserialize().ok()?;
    let scheme = match &*outer {
        zbus::Variant::U32(n) => Some(*n),
        zbus::Variant::Variant(inner) => u32::try_from(inner.as_ref()).ok(),
        _ => None,
    }?;
    match scheme {
        1 => Some(ResolvedTheme::Dark),
        2 => Some(ResolvedTheme::Light),
        _ => None,
    }
}

// Cargo can reuse a test binary built in a different, temporary checkout.
pub(crate) fn source_assets() -> PathBuf {
    if cfg!(any(test, debug_assertions))
        && let Some(root) = env::var_os("CARGO_MANIFEST_DIR")
    {
        return PathBuf::from(root).join("packaging");
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging")
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

pub(crate) fn is_valid_flatpak_id(id: &str) -> bool {
    !id.is_empty()
        && id.contains('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

pub(crate) fn flatpak_app_id() -> Option<String> {
    if !Path::new("/.flatpak-info").is_file() {
        return None;
    }
    env::var("FLATPAK_ID")
        .ok()
        .filter(|id| is_valid_flatpak_id(id))
}

pub(crate) fn xdg_config_home() -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| home_dir().map(|path| path.join(".config")))
}

pub(crate) fn host_xdg_config_home() -> Option<PathBuf> {
    if flatpak_app_id().is_some() {
        return home_dir()
            .map(|path| path.join(".config"))
            .or_else(xdg_config_home);
    }
    xdg_config_home()
}

pub(crate) fn flatpak_cache_root() -> Option<PathBuf> {
    let base = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| home_dir().map(|path| path.join(".cache")))?;
    Some(base.join("battery-life"))
}

pub(crate) fn xdg_config_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = xdg_config_home().into_iter().collect();
    if let Some(host_config) = host_xdg_config_home()
        && !dirs.contains(&host_config)
    {
        dirs.push(host_config);
    }
    let system_dirs: Vec<PathBuf> = env::var_os("XDG_CONFIG_DIRS")
        .map(|val| {
            env::split_paths(&val)
                .filter(|path| path.is_absolute())
                .collect()
        })
        .unwrap_or_default();
    if system_dirs.is_empty() {
        dirs.push(PathBuf::from("/etc/xdg"));
    } else {
        dirs.extend(system_dirs);
    }
    dirs
}

fn xdg_data_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| home_dir().map(|path| path.join(".local/share")))
        .into_iter()
        .collect();
    if flatpak_app_id().is_some()
        && let Some(host_data) = home_dir().map(|path| path.join(".local/share"))
        && !dirs.contains(&host_data)
    {
        dirs.push(host_data);
    }
    let system_dirs: Vec<PathBuf> = env::var_os("XDG_DATA_DIRS")
        .map(|val| {
            env::split_paths(&val)
                .filter(|path| path.is_absolute())
                .collect()
        })
        .unwrap_or_default();
    if system_dirs.is_empty() {
        dirs.push(PathBuf::from("/usr/local/share"));
        dirs.push(PathBuf::from("/usr/share"));
    } else {
        dirs.extend(system_dirs);
    }
    dirs
}

fn kde_color_scheme() -> Option<ResolvedTheme> {
    xdg_config_dirs().into_iter().find_map(|dir| {
        fs::read_to_string(dir.join("kdeglobals"))
            .ok()
            .and_then(|text| parse_kdeglobals_theme(&text))
    })
}

fn plasma_panel_theme() -> Option<ResolvedTheme> {
    let theme_name = xdg_config_dirs().into_iter().find_map(|dir| {
        fs::read_to_string(dir.join("plasmarc"))
            .ok()
            .and_then(|text| parse_plasmarc_theme_name(&text))
    })?;
    resolve_plasma_theme_from_dirs(&theme_name, &xdg_data_dirs())
}

fn parse_plasmarc_theme_name(config: &str) -> Option<String> {
    let mut in_theme = false;
    let mut name = None;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') {
            in_theme = line == "[Theme]" || line == "[Theme][$i]";
            continue;
        }
        if !in_theme {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim().trim_end_matches("[$i]") == "name" {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                name = Some(trimmed.to_owned());
            }
        }
    }
    name
}

fn resolve_plasma_theme_from_dirs(
    theme_name: &str,
    data_dirs: &[PathBuf],
) -> Option<ResolvedTheme> {
    let trimmed = theme_name.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
        // Plasma's "default" (Breeze) style adapts to the active application color scheme.
        return None;
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains("..") {
        return None;
    }
    for dir in data_dirs {
        let colors_path = dir.join("plasma/desktoptheme").join(trimmed).join("colors");
        if let Ok(text) = fs::read_to_string(&colors_path)
            && let Some(resolved) = parse_kdeglobals_theme(&text)
        {
            return Some(resolved);
        }
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("dark") {
        Some(ResolvedTheme::Dark)
    } else if lower.contains("light") {
        Some(ResolvedTheme::Light)
    } else {
        None
    }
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
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if section == "[Colors:Window]" && key == "BackgroundNormal" {
            let rgb: Vec<u32> = value
                .split(',')
                .filter_map(|part| part.trim().parse().ok())
                .collect();
            if rgb.len() >= 3 {
                let luminance = (rgb[0] * 299 + rgb[1] * 587 + rgb[2] * 114) / 1000;
                bg_theme = Some(if luminance >= 128 {
                    ResolvedTheme::Light
                } else {
                    ResolvedTheme::Dark
                });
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
    fn cached_test_binary_uses_assets_from_the_current_checkout() {
        // Cargo runs each test binary in the package root, even for a shared target.
        assert_eq!(
            source_assets().canonicalize().unwrap(),
            env::current_dir()
                .unwrap()
                .join("packaging")
                .canonicalize()
                .unwrap()
        );
    }

    #[test]
    fn fixed_theme_skips_probes_and_default_panel_reuses_window_theme() {
        let light = ResolvedTheme::Light;
        assert_eq!(
            resolve_with(ThemePreference::Light, || panic!(), || panic!()),
            (light, light)
        );
        assert_eq!(
            resolve_with(ThemePreference::System, || light, || None),
            (light, light)
        );
    }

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
        assert_eq!(
            parse_kdeglobals_theme("[Other]\nColorScheme=BreezeLight\n"),
            None
        );
    }

    #[test]
    fn parses_plasmarc_and_resolves_panel_theme_from_desktoptheme_colors() {
        assert_eq!(
            parse_plasmarc_theme_name("[Theme]\nname=breeze-dark\n"),
            Some("breeze-dark".into())
        );
        assert_eq!(
            parse_plasmarc_theme_name("[Theme][$i]\nname[$i]=default\n"),
            Some("default".into())
        );
        assert_eq!(
            parse_plasmarc_theme_name("[Other]\nname=breeze-dark\n"),
            None
        );

        let base = env::temp_dir().join(format!("battery-life-theme-test-{}", std::process::id()));
        let dark_dir = base.join("plasma/desktoptheme/custom-panel");
        fs::create_dir_all(&dark_dir).unwrap();
        fs::write(
            dark_dir.join("colors"),
            "[Colors:Window]\nBackgroundNormal=20,22,24\n",
        )
        .unwrap();

        assert_eq!(
            resolve_plasma_theme_from_dirs("default", std::slice::from_ref(&base)),
            None
        );
        assert_eq!(
            resolve_plasma_theme_from_dirs("custom-panel", std::slice::from_ref(&base)),
            Some(ResolvedTheme::Dark)
        );
        assert_eq!(
            resolve_plasma_theme_from_dirs("breeze-dark", &[]),
            Some(ResolvedTheme::Dark)
        );
        assert_eq!(
            resolve_plasma_theme_from_dirs("breeze-light", &[]),
            Some(ResolvedTheme::Light)
        );
        assert_eq!(
            resolve_plasma_theme_from_dirs("../escape", std::slice::from_ref(&base)),
            None
        );
        let _ = fs::remove_dir_all(&base);
    }
}
