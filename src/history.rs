use crate::{i18n::normalize_level, model::{Device, State}};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    env, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Default, Deserialize, Serialize)]
#[serde(transparent)]
pub struct DeviceHistory(BTreeMap<String, Option<SavedReading>>);

#[derive(Deserialize, PartialEq, Serialize)]
struct SavedReading {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    percent: Option<u8>,
    level: Option<String>,
    approximate: bool,
    source: String,
    updated_at: u64,
}

impl SavedReading {
    fn from_device(device: &Device) -> Option<Self> {
        if device.percent.is_none() && device.level.is_none() {
            return None;
        }
        Some(Self {
            name: device.id.starts_with("auto-").then(|| device.name.clone()),
            percent: device.percent,
            level: device.level.clone(),
            approximate: device.approximate,
            source: device.source.clone(),
            updated_at: device.updated_at?,
        })
    }

    fn apply_to(&self, device: &mut Device) {
        device.percent = self.percent;
        device.level = self
            .level
            .as_deref()
            .map(|lvl| normalize_level(lvl).map(str::to_owned).unwrap_or_else(|| lvl.to_owned()));
        device.approximate = self.approximate;
        device.source.clone_from(&self.source);
        device.updated_at = Some(self.updated_at);
        device.charging = None;
    }
}

pub fn state_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|path| path.join(".local/state"))
        })?;
    Some(base.join("battery-life/devices.json"))
}

impl DeviceHistory {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        match fs::File::open(path) {
            Ok(file) => Ok(serde_json::from_reader(file)?),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        save_json(path, self)
    }

    pub fn forget(&mut self, id: &str) -> bool {
        self.0.remove(id).is_some()
    }

    pub fn update(&mut self, devices: &mut Vec<Device>) -> bool {
        for (id, reading) in &self.0 {
            if let Some(name) = reading.as_ref().and_then(|r| r.name.as_deref())
                && id.starts_with("auto-")
                && !devices.iter().any(|device| device.id == *id)
            {
                devices.push(Device::new(id, name, ""));
            }
        }
        let mut changed = false;
        for device in devices {
            let saved = match self.0.entry(device.id.clone()) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(_) if device.state == State::Missing => continue,
                Entry::Vacant(entry) => {
                    changed = true;
                    entry.insert(None)
                }
            };
            match device.state {
                State::Ready => {
                    if let Some(reading) = SavedReading::from_device(device)
                        && saved.as_ref() != Some(&reading)
                    {
                        *saved = Some(reading);
                        changed = true;
                    }
                }
                State::Missing | State::Offline => {
                    if device.state == State::Missing {
                        device.state = State::Offline;
                        device.detail = "Device disconnected".into();
                    }
                    if let Some(reading) = saved {
                        reading.apply_to(device);
                        device.detail.push_str(". Showing the last known charge");
                    }
                }
                State::Unavailable => {
                    if let Some(reading) = saved {
                        reading.apply_to(device);
                        device.state = State::Stale;
                        device.detail = format!("Showing the last known charge. {}", device.detail);
                    }
                }
                State::PermissionDenied | State::Stale => {}
            }
        }
        changed
    }
}

pub fn save_json(path: &Path, value: &impl Serialize) -> anyhow::Result<()> {
    let dir = path.parent().expect("the state file has a parent directory");
    fs::create_dir_all(dir)?;
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temporary = path.with_extension(format!("{}.{seq}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&temporary)?;
    let result = serde_json::to_writer(&mut file, value)
        .map_err(anyhow::Error::from)
        .and_then(|()| Ok(file.sync_all()?))
        .and_then(|()| {
            drop(file);
            Ok(fs::rename(&temporary, path)?)
        });
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{i18n::ResolvedLanguage, model::expected};

    #[test]
    fn disconnect_after_restart_restores_reading_and_hides_unseen_devices() -> anyhow::Result<()> {
        let dir = env::temp_dir().join(format!(
            "battery-life-history-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()
        ));
        fs::create_dir(&dir)?;
        let path = dir.join("battery-life/devices.json");
        let mut history = DeviceHistory::load(&path)?;
        let mut devices = expected();
        assert!(!history.update(&mut devices));
        devices[0].reading(Some(12), None, Some(true), true, "USB HID");
        devices[0].updated_at = Some(100);
        assert!(history.update(&mut devices));
        history.save(&path)?;

        let mut history = DeviceHistory::load(&path)?;
        fs::remove_dir_all(dir)?;
        let mut devices = expected();
        assert!(!history.update(&mut devices));
        assert_eq!(devices[0].state, State::Offline);
        assert_eq!(devices[0].label(ResolvedLanguage::Russian), "отключено · ≈12%");
        assert_eq!(devices[0].label(ResolvedLanguage::English), "disconnected · ≈12%");
        assert_eq!(devices[0].updated_at, Some(100));
        assert_eq!(devices[0].charging, None);
        assert!(!devices[0].is_low_battery());
        assert!(devices[1..].iter().all(|device| device.state == State::Missing));
        Ok(())
    }

    #[test]
    fn charging_without_a_level_keeps_the_previous_reading_until_reconnected() {
        let mut history = DeviceHistory::default();
        let mut devices = expected();
        devices[4].reading(Some(60), None, Some(false), true, "USB HID");
        assert!(history.update(&mut devices));

        let mut devices = expected();
        devices[4].reading(None, None, Some(true), false, "USB HID");
        assert!(!history.update(&mut devices));
        assert_eq!(devices[4].label(ResolvedLanguage::Russian), "Заряжается");

        let mut devices = expected();
        devices[4].state = State::Unavailable;
        assert!(!history.update(&mut devices));
        assert_eq!(devices[4].label(ResolvedLanguage::Russian), "устарело · ≈60%");

        let mut devices = expected();
        devices[4].state = State::Offline;
        assert!(!history.update(&mut devices));
        assert_eq!(devices[4].label(ResolvedLanguage::Russian), "отключено · ≈60%");

        devices[4].reading(Some(80), None, Some(false), true, "USB HID");
        assert!(history.update(&mut devices));
        assert_eq!(devices[4].label(ResolvedLanguage::Russian), "≈80%");
    }

    #[test]
    fn detected_device_without_a_reading_can_go_offline_and_be_forgotten() {
        let mut history = DeviceHistory::default();
        let mut devices = expected();
        devices[3].state = State::Unavailable;
        assert!(history.update(&mut devices));
        assert_eq!(devices[3].label(ResolvedLanguage::Russian), "Заряд недоступен");

        let mut devices = expected();
        assert!(!history.update(&mut devices));
        assert_eq!(devices[3].label(ResolvedLanguage::Russian), "Отключено");
        assert_eq!(devices[3].updated_at, None);

        assert!(history.forget("ciy"));
        assert!(!history.forget("ciy"));
        let mut devices = expected();
        assert!(!history.update(&mut devices));
        assert_eq!(devices[3].state, State::Missing);
    }

    #[test]
    fn legacy_russian_saved_levels_are_normalized_on_apply() {
        let mut history: DeviceHistory = serde_json::from_str(
            r#"{"8bitdo":{"percent":null,"level":"Средний","approximate":true,"source":"UPower","updated_at":42}}"#,
        )
        .unwrap();
        let mut devices = expected();
        history.update(&mut devices);
        assert_eq!(devices[2].level.as_deref(), Some("Medium"));
        assert_eq!(devices[2].label(ResolvedLanguage::English), "Medium · disconnected");
        assert_eq!(devices[2].label(ResolvedLanguage::Russian), "Средний · отключено");
    }
}
