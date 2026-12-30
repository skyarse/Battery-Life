use anyhow::{Context, Result};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
};

const ENTRY_NAME: &str = "battery-life.desktop";
const LEGACY_ENTRY_NAME: &str = "battery_life.desktop";

enum LaunchTarget {
    Executable(PathBuf),
    Flatpak(String),
}

impl LaunchTarget {
    fn exec_value(&self) -> Result<String> {
        Ok(match self {
            Self::Executable(path) => {
                let exec = format_exec(path)?;
                // GIO checks the executable before expanding %% in the command line.
                // Pass the escaped path as an argument so this check sees a literal executable.
                if exec.contains("%%") {
                    format!("env -- {exec}")
                } else {
                    exec
                }
            }
            Self::Flatpak(app_id) => format!("flatpak run {app_id}"),
        })
    }

    fn icon_name(&self) -> &str {
        match self {
            Self::Executable(_) => "battery-life",
            Self::Flatpak(app_id) => app_id.as_str(),
        }
    }
}

pub fn is_enabled() -> bool {
    let Some(dir) = autostart_dir() else {
        return false;
    };
    entry_enabled(&dir.join(ENTRY_NAME)) || entry_enabled(&dir.join(LEGACY_ENTRY_NAME))
}

pub fn set_enabled(enabled: bool) -> Result<()> {
    let dir = autostart_dir().context("Could not determine XDG autostart directory")?;
    set_enabled_in(&dir, enabled, &launch_target()?)
}

pub fn sync_if_enabled() -> Result<()> {
    let Some(dir) = autostart_dir() else {
        return Ok(());
    };
    sync_if_enabled_in(&dir, &launch_target()?)
}

fn sync_if_enabled_in(dir: &Path, target: &LaunchTarget) -> Result<()> {
    let primary = dir.join(ENTRY_NAME);
    let legacy = dir.join(LEGACY_ENTRY_NAME);
    if !entry_enabled(&primary) && !entry_enabled(&legacy) {
        return Ok(());
    }
    let expected_exec = format!("Exec={}", target.exec_value()?);
    let expected_icon = format!("Icon={}", target.icon_name());
    let primary_matches = fs::read_to_string(&primary).ok().is_some_and(|content| {
        content.lines().any(|line| line.trim() == expected_exec)
            && content.lines().any(|line| line.trim() == expected_icon)
    });
    if primary_matches && !legacy.exists() {
        return Ok(());
    }
    set_enabled_in(dir, true, target)
}

fn autostart_dir() -> Option<PathBuf> {
    crate::theme::host_xdg_config_home().map(|config| config.join("autostart"))
}

fn launch_target() -> Result<LaunchTarget> {
    if let Some(app_id) = crate::theme::flatpak_app_id() {
        return Ok(LaunchTarget::Flatpak(app_id));
    }
    if let Some(appimage) = env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return Ok(LaunchTarget::Executable(appimage));
    }
    env::current_exe()
        .map(LaunchTarget::Executable)
        .context("Could not determine executable path")
}

fn entry_enabled(path: &Path) -> bool {
    let Ok(content) = fs::read_to_string(path) else {
        return false;
    };
    !content.lines().any(|line| {
        let trimmed = line.trim();
        trimmed.eq_ignore_ascii_case("Hidden=true")
            || trimmed.eq_ignore_ascii_case("X-GNOME-Autostart-enabled=false")
    })
}

fn format_exec(path: &Path) -> Result<String> {
    let path = path
        .to_str()
        .context("Autostart requires a UTF-8 executable path")?;
    anyhow::ensure!(
        !path.chars().any(char::is_control),
        "Control character in autostart path"
    );
    let raw = path.replace('%', "%%");
    let needs_quotes = raw.chars().any(|c| {
        matches!(
            c,
            ' ' | '"'
                | '\''
                | '\\'
                | '>'
                | '<'
                | '~'
                | '|'
                | '&'
                | ';'
                | '$'
                | '*'
                | '?'
                | '#'
                | '('
                | ')'
                | '`'
        )
    });
    if !needs_quotes {
        return Ok(raw);
    }
    let mut escaped = String::with_capacity(raw.len() + 2);
    escaped.push('"');
    for ch in raw.chars() {
        // A desktop file unescapes the value before Exec argument parsing.
        match ch {
            '\\' => escaped.push_str(r"\\\\"),
            '"' | '`' | '$' => {
                escaped.push_str(r"\\");
                escaped.push(ch);
            }
            _ => escaped.push(ch),
        }
    }
    escaped.push('"');
    Ok(escaped)
}

fn set_enabled_in(dir: &Path, enabled: bool, target: &LaunchTarget) -> Result<()> {
    let primary = dir.join(ENTRY_NAME);
    let legacy = dir.join(LEGACY_ENTRY_NAME);
    if enabled {
        let content = format!(
            "[Desktop Entry]\nType=Application\nName=Battery Life\nComment=Wireless device battery levels\nComment[ru]=Заряд беспроводных устройств\nExec={}\nIcon={}\nTerminal=false\nCategories=Utility;\nStartupNotify=false\n",
            target.exec_value()?,
            target.icon_name()
        );
        crate::history::write_atomic(&primary, |writer| {
            writer.write_all(content.as_bytes())?;
            Ok(())
        })?;
        if legacy.exists() {
            let _ = fs::remove_file(&legacy);
        }
    } else {
        for path in [primary, legacy] {
            if path.exists() {
                fs::remove_file(path)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_keeps_escaped_percent_out_of_the_executable_name() {
        let exec = |path: &str| LaunchTarget::Executable(path.into()).exec_value().unwrap();
        assert_eq!(exec("/Apps%X/app"), "env -- /Apps%%X/app");
        assert_eq!(exec("/My Apps%f/app"), "env -- \"/My Apps%%f/app\"");
        assert_eq!(exec("/Apps/app"), "/Apps/app");
    }

    #[test]
    fn exec_escapes_both_desktop_and_argument_syntax() {
        assert_eq!(
            format_exec(Path::new(r#"/Мой каталог/a\b"$"#)).unwrap(),
            r#""/Мой каталог/a\\\\b\\"\\$""#
        );
        for path in ["/app\nExec=other", "/app\rHidden=true"] {
            assert!(format_exec(Path::new(path)).is_err());
        }
    }

    #[test]
    fn enables_disables_and_replaces_legacy_autostart_entry() -> Result<()> {
        let dir = env::temp_dir().join(format!(
            "battery-life-autostart-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir_all(&dir)?;
        let legacy = dir.join(LEGACY_ENTRY_NAME);
        fs::write(
            &legacy,
            "[Desktop Entry]\nType=Application\nExec=/old/app\n",
        )?;
        assert!(entry_enabled(&legacy));

        let appimage =
            LaunchTarget::Executable(PathBuf::from("/home/user/My Apps/Battery-Life.AppImage"));
        set_enabled_in(&dir, true, &appimage)?;
        assert!(!legacy.exists());
        let written = fs::read_to_string(dir.join(ENTRY_NAME))?;
        let original = dir.join("original");
        fs::hard_link(dir.join(ENTRY_NAME), &original)?;
        let invalid = LaunchTarget::Executable("/tmp/bad\nExec=other".into());
        assert!(set_enabled_in(&dir, true, &invalid).is_err());
        assert_eq!(fs::read_to_string(dir.join(ENTRY_NAME))?, written);
        set_enabled_in(&dir, true, &LaunchTarget::Executable("/tmp/app".into()))?;
        assert_eq!(fs::read_to_string(&original)?, written);
        assert!(fs::read_to_string(dir.join(ENTRY_NAME))?.contains("Exec=/tmp/app\n"));
        assert!(written.contains("Exec=\"/home/user/My Apps/Battery-Life.AppImage\""));
        assert!(written.contains("Icon=battery-life"));
        assert!(entry_enabled(&dir.join(ENTRY_NAME)));

        set_enabled_in(
            &dir,
            false,
            &LaunchTarget::Executable(PathBuf::from("/unused")),
        )?;
        assert!(!dir.join(ENTRY_NAME).exists());
        sync_if_enabled_in(
            &dir,
            &LaunchTarget::Executable(PathBuf::from("/home/user/New/Battery-Life.AppImage")),
        )?;
        assert!(!dir.join(ENTRY_NAME).exists());

        set_enabled_in(
            &dir,
            true,
            &LaunchTarget::Executable(PathBuf::from("/home/user/Old/Battery-Life.AppImage")),
        )?;
        sync_if_enabled_in(
            &dir,
            &LaunchTarget::Executable(PathBuf::from("/home/user/New Path/Battery-Life.AppImage")),
        )?;
        let refreshed = fs::read_to_string(dir.join(ENTRY_NAME))?;
        assert!(refreshed.contains("Exec=\"/home/user/New Path/Battery-Life.AppImage\""));

        let flatpak = LaunchTarget::Flatpak("io.github.skyarse.BatteryLife".into());
        sync_if_enabled_in(&dir, &flatpak)?;
        let migrated = fs::read_to_string(dir.join(ENTRY_NAME))?;
        assert!(migrated.contains("Exec=flatpak run io.github.skyarse.BatteryLife\n"));
        assert!(migrated.contains("Icon=io.github.skyarse.BatteryLife\n"));

        fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
