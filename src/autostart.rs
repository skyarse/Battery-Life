use anyhow::{Context, Result};
use std::{env, fs, path::{Path, PathBuf}};

const ENTRY_NAME: &str = "battery-life.desktop";
const LEGACY_ENTRY_NAME: &str = "battery_life.desktop";

pub fn is_enabled() -> bool {
    let Some(dir) = autostart_dir() else { return false; };
    entry_enabled(&dir.join(ENTRY_NAME)) || entry_enabled(&dir.join(LEGACY_ENTRY_NAME))
}

pub fn set_enabled(enabled: bool) -> Result<()> {
    let dir = autostart_dir().context("Could not determine XDG autostart directory")?;
    set_enabled_in(&dir, enabled, &exec_path()?)
}

pub fn sync_if_enabled() -> Result<()> {
    let Some(dir) = autostart_dir() else { return Ok(()); };
    sync_if_enabled_in(&dir, &exec_path()?)
}

fn sync_if_enabled_in(dir: &Path, executable: &Path) -> Result<()> {
    let primary = dir.join(ENTRY_NAME);
    let legacy = dir.join(LEGACY_ENTRY_NAME);
    if !entry_enabled(&primary) && !entry_enabled(&legacy) {
        return Ok(());
    }
    let expected_exec = format!("Exec={}", format_exec(executable));
    let primary_matches = fs::read_to_string(&primary)
        .ok()
        .is_some_and(|content| content.lines().any(|line| line.trim() == expected_exec));
    if primary_matches && !legacy.exists() {
        return Ok(());
    }
    set_enabled_in(dir, true, executable)
}

fn autostart_dir() -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|path| path.join(".config"))
        })
        .map(|config| config.join("autostart"))
}

fn exec_path() -> Result<PathBuf> {
    if let Some(appimage) = env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_absolute()) {
        return Ok(appimage);
    }
    env::current_exe().context("Could not determine executable path")
}

fn entry_enabled(path: &Path) -> bool {
    let Ok(content) = fs::read_to_string(path) else { return false; };
    !content.lines().any(|line| {
        let trimmed = line.trim();
        trimmed.eq_ignore_ascii_case("Hidden=true")
            || trimmed.eq_ignore_ascii_case("X-GNOME-Autostart-enabled=false")
    })
}

fn format_exec(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let needs_quotes = raw.chars().any(|c| matches!(c, ' ' | '\t' | '\n' | '"' | '\'' | '\\' | '>' | '<' | '~' | '|' | '&' | ';' | '$' | '*' | '?' | '#' | '(' | ')' | '`'));
    if !needs_quotes {
        return raw.into_owned();
    }
    let mut escaped = String::with_capacity(raw.len() + 2);
    escaped.push('"');
    for ch in raw.chars() {
        if matches!(ch, '"' | '`' | '$' | '\\') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped.push('"');
    escaped
}

fn set_enabled_in(dir: &Path, enabled: bool, executable: &Path) -> Result<()> {
    let primary = dir.join(ENTRY_NAME);
    let legacy = dir.join(LEGACY_ENTRY_NAME);
    if enabled {
        fs::create_dir_all(dir)?;
        let content = format!(
            "[Desktop Entry]\nType=Application\nName=Battery Life\nComment=Wireless device battery levels\nComment[ru]=Заряд беспроводных устройств\nExec={}\nIcon=battery-life\nTerminal=false\nCategories=Utility;\nStartupNotify=false\n",
            format_exec(executable)
        );
        fs::write(&primary, content)?;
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
    fn enables_disables_and_replaces_legacy_autostart_entry() -> Result<()> {
        let dir = env::temp_dir().join(format!(
            "battery-life-autostart-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()
        ));
        fs::create_dir_all(&dir)?;
        let legacy = dir.join(LEGACY_ENTRY_NAME);
        fs::write(&legacy, "[Desktop Entry]\nType=Application\nExec=/old/app\n")?;
        assert!(entry_enabled(&legacy));

        set_enabled_in(&dir, true, Path::new("/home/user/My Apps/Battery-Life.AppImage"))?;
        assert!(!legacy.exists());
        let written = fs::read_to_string(dir.join(ENTRY_NAME))?;
        assert!(written.contains("Exec=\"/home/user/My Apps/Battery-Life.AppImage\""));
        assert!(entry_enabled(&dir.join(ENTRY_NAME)));

        set_enabled_in(&dir, false, Path::new("/unused"))?;
        assert!(!dir.join(ENTRY_NAME).exists());
        sync_if_enabled_in(&dir, Path::new("/home/user/New/Battery-Life.AppImage"))?;
        assert!(!dir.join(ENTRY_NAME).exists());

        set_enabled_in(&dir, true, Path::new("/home/user/Old/Battery-Life.AppImage"))?;
        sync_if_enabled_in(&dir, Path::new("/home/user/New Path/Battery-Life.AppImage"))?;
        let refreshed = fs::read_to_string(dir.join(ENTRY_NAME))?;
        assert!(refreshed.contains("Exec=\"/home/user/New Path/Battery-Life.AppImage\""));

        fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
