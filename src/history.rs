use crate::{
    i18n::normalize_level,
    model::{Device, State},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    env, fs,
    io::{BufWriter, ErrorKind, Write},
    os::unix::fs::MetadataExt,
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    poll_time: bool,
    #[serde(skip)]
    persisted_at: u64,
}

const HISTORY_TIMESTAMP_PERSIST_INTERVAL_SECS: u64 = 15 * 60;

impl SavedReading {
    fn from_device(device: &Device) -> Option<Self> {
        if device.percent.is_none() && device.level.is_none() {
            return None;
        }
        let updated_at = device.updated_at?;
        Some(Self {
            name: device.id.starts_with("auto-").then(|| device.name.clone()),
            percent: device.percent,
            level: device.level.clone(),
            approximate: device.approximate,
            source: device.source.clone(),
            updated_at,
            poll_time: device.poll_time,
            persisted_at: updated_at,
        })
    }

    fn same_value(&self, other: &Self) -> bool {
        self.name == other.name
            && self.percent == other.percent
            && self.level == other.level
            && self.approximate == other.approximate
            && self.source == other.source
            && self.poll_time == other.poll_time
    }

    fn apply_to(&self, device: &mut Device) {
        device.percent = self.percent;
        device.level = self.level.as_deref().map(|lvl| {
            normalize_level(lvl)
                .map(str::to_owned)
                .unwrap_or_else(|| lvl.to_owned())
        });
        device.approximate = self.approximate;
        device.source.clone_from(&self.source);
        device.updated_at = Some(self.updated_at);
        device.poll_time = self.poll_time;
        device.charging = None;
    }
}

pub fn state_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            crate::theme::flatpak_app_id()?;
            env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        })
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|path| path.join(".local/state"))
        })?;
    Some(base.join("battery-life/devices.json"))
}

pub fn samples_path() -> Option<PathBuf> {
    state_path().map(|path| path.with_file_name("samples.json"))
}

const RECHARGE_JUMP_THRESHOLD: u8 = 3;
const MAX_SAMPLES_PER_DEVICE: usize = 768;
const MAX_SAMPLE_AGE_SECS: u64 = 30 * 24 * 60 * 60;
const PERIODIC_SAMPLE_INTERVAL_SECS: u64 = 30 * 60;
const DETAILED_WINDOW_SECS: u64 = 7 * 24 * 60 * 60;
const COMPACT_BUCKET_SECS: u64 = 3 * 60 * 60;
const EMERGENCY_RECENT_WINDOW_SECS: u64 = 24 * 60 * 60;
const EMERGENCY_INNER_BUCKET_SECS: u64 = 10 * 60;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Sample {
    pub ts: u64,
    pub percent: Option<u8>,
    pub charging: Option<bool>,
}

#[derive(Default, Deserialize, Serialize)]
struct DeviceSamples {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_charged_at: Option<u64>,
    #[serde(default)]
    samples: Vec<Sample>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SavedDeviceSamples {
    Current(DeviceSamples),
    Legacy(Vec<Sample>),
}

#[derive(Default, Serialize)]
#[serde(transparent)]
pub struct SampleHistory(BTreeMap<String, DeviceSamples>);

fn rose(from: &Sample, to: &Sample) -> bool {
    matches!((from.percent, to.percent), (Some(a), Some(b)) if b.saturating_sub(a) >= RECHARGE_JUMP_THRESHOLD)
}

pub(crate) fn explicit_charge(samples: &[Sample]) -> Option<u64> {
    let index = samples.iter().rposition(|s| s.charging == Some(true))?;
    let charged = &samples[index];
    Some(match samples.get(index + 1) {
        Some(unplugged) if rose(charged, unplugged) => unplugged.ts,
        _ => charged.ts,
    })
}

// A single upward step can be sensor noise. Confirm it with the next
// independent measurement unless the device explicitly reported charging.
fn charge_event(samples: &[Sample]) -> Option<u64> {
    if let Some(ts) = explicit_charge(&samples[samples.len().saturating_sub(2)..]) {
        return Some(ts);
    }
    let [.., baseline, previous, last] = samples else {
        return None;
    };
    (last.ts > previous.ts && rose(baseline, previous) && rose(baseline, last))
        .then_some(previous.ts)
}

fn infer_last_charged_at(samples: &[Sample]) -> Option<u64> {
    (1..=samples.len())
        .rev()
        .find_map(|end| charge_event(&samples[..end]))
}

fn compact_older_than(samples: &mut Vec<Sample>, cutoff: u64, bucket_secs: u64) -> bool {
    // Preserve the oldest point and the raw tail needed for charge confirmation.
    let before = samples.len();
    let split = samples
        .partition_point(|sample| sample.ts < cutoff)
        .min(before.saturating_sub(3));
    if split < 3 {
        return false;
    }
    let mut write = 1;
    for read in 1..split {
        if read + 1 == split || samples[read].ts / bucket_secs != samples[read + 1].ts / bucket_secs
        {
            samples[write] = samples[read];
            write += 1;
        }
    }
    if write == split {
        return false;
    }
    samples.drain(write..split);
    true
}

fn compact_samples(samples: &mut Vec<Sample>, now: u64) -> bool {
    let mut changed = compact_older_than(
        samples,
        now.saturating_sub(DETAILED_WINDOW_SECS),
        COMPACT_BUCKET_SECS,
    );
    if samples.len() > MAX_SAMPLES_PER_DEVICE {
        changed |= compact_older_than(
            samples,
            now.saturating_sub(EMERGENCY_RECENT_WINDOW_SECS),
            COMPACT_BUCKET_SECS,
        );
    }
    if samples.len() > MAX_SAMPLES_PER_DEVICE {
        changed |= compact_older_than(samples, now.saturating_add(1), EMERGENCY_INNER_BUCKET_SECS);
    }
    changed
}

impl SampleHistory {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        match fs::File::open(path) {
            Ok(file) => {
                let raw: BTreeMap<String, SavedDeviceSamples> = serde_json::from_reader(file)?;
                let map = raw
                    .into_iter()
                    .map(|(id, saved)| {
                        let entry = match saved {
                            // Compaction can make unrelated readings adjacent. Never infer new jumps from it.
                            SavedDeviceSamples::Current(current) => current,
                            SavedDeviceSamples::Legacy(samples) => DeviceSamples {
                                last_charged_at: infer_last_charged_at(&samples),
                                samples,
                            },
                        };
                        (id, entry)
                    })
                    .collect();
                Ok(Self(map))
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        save_json(path, self)
    }

    pub fn samples_for(&self, id: &str) -> &[Sample] {
        self.0
            .get(id)
            .map(|entry| entry.samples.as_slice())
            .unwrap_or(&[])
    }

    pub fn last_charged_at(&self, id: &str) -> Option<u64> {
        self.0.get(id).and_then(|entry| entry.last_charged_at)
    }

    pub fn forget(&mut self, id: &str) -> bool {
        self.0.remove(id).is_some()
    }

    pub fn record(&mut self, devices: &[Device], now: u64) -> bool {
        let cutoff = now.saturating_sub(MAX_SAMPLE_AGE_SECS);
        let mut changed = false;
        self.0.retain(|_, entry| {
            let before = entry.samples.len();
            entry.samples.retain(|sample| sample.ts >= cutoff);
            if entry.samples.len() != before {
                changed = true;
            }
            !entry.samples.is_empty() || entry.last_charged_at.is_some()
        });
        for device in devices {
            if device.state != State::Ready {
                continue;
            }
            if device.percent.is_none() && device.charging != Some(true) {
                continue;
            }
            let ts = device.updated_at.unwrap_or(now);
            if ts < cutoff || ts > now {
                continue;
            }
            let entry = self.0.entry(device.id.clone()).or_default();
            if entry.samples.last().is_some_and(|last| ts < last.ts) {
                continue;
            }
            let should_push = match entry.samples.last() {
                None => true,
                Some(last) => {
                    last.percent != device.percent
                        || last.charging != device.charging
                        || ts.saturating_sub(last.ts) >= PERIODIC_SAMPLE_INTERVAL_SECS
                }
            };
            if should_push {
                entry.samples.push(Sample {
                    ts,
                    percent: device.percent,
                    charging: device.charging,
                });
                if let Some(charged) = charge_event(&entry.samples) {
                    entry.last_charged_at = Some(
                        entry
                            .last_charged_at
                            .map_or(charged, |old| old.max(charged)),
                    );
                }
                compact_samples(&mut entry.samples, now);
                changed = true;
            } else {
                changed |= compact_samples(&mut entry.samples, now);
            }
        }
        changed
    }
}

impl DeviceHistory {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        match fs::File::open(path) {
            Ok(file) => {
                let mut loaded: Self = serde_json::from_reader(file)?;
                for reading in loaded.0.values_mut().flatten() {
                    reading.persisted_at = reading.updated_at;
                }
                Ok(loaded)
            }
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
        let mut added_auto = false;
        for (id, reading) in &self.0 {
            if let Some(name) = reading.as_ref().and_then(|r| r.name.as_deref())
                && id.starts_with("auto-")
                && !devices.iter().any(|device| device.id == *id)
            {
                devices.push(Device::new(id, name, ""));
                added_auto = true;
            }
        }
        if added_auto
            && let Some(auto_start) = devices.iter().position(|d| d.id.starts_with("auto-"))
        {
            devices[auto_start..].sort_by(|left, right| {
                left.name
                    .cmp(&right.name)
                    .then_with(|| left.id.cmp(&right.id))
            });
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
                    if let Some(mut reading) = SavedReading::from_device(device) {
                        match saved.as_mut() {
                            None => {
                                *saved = Some(reading);
                                changed = true;
                            }
                            Some(prev) => {
                                let persist = !prev.same_value(&reading)
                                    || reading.updated_at.saturating_sub(prev.persisted_at)
                                        >= HISTORY_TIMESTAMP_PERSIST_INTERVAL_SECS;
                                if persist {
                                    reading.persisted_at = reading.updated_at;
                                    *prev = reading;
                                    changed = true;
                                } else {
                                    // Keep the in-memory timestamp fresh (for sleep-grace checks) without rewriting disk.
                                    prev.updated_at = reading.updated_at;
                                }
                            }
                        }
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

fn move_key<T>(map: &mut BTreeMap<String, T>, from: &str, to: &str) -> bool {
    if !map.contains_key(to)
        && let Some(value) = map.remove(from)
    {
        map.insert(to.to_owned(), value);
        return true;
    }
    false
}

#[derive(Default)]
pub struct Migration {
    pub devices: bool,
    pub samples: bool,
    pub settings: bool,
}

pub fn migrate_ids(
    devices: &[Device],
    history: &mut DeviceHistory,
    samples: &mut SampleHistory,
    prefs: &mut crate::tray_icon::Appearance,
) -> Migration {
    let mut changed = Migration::default();
    for device in devices {
        let Some(old) = device.legacy_id.as_deref() else {
            continue;
        };
        let id = &device.id;
        // Never guess which of several candidates owned the old shared history.
        if device.state == State::Missing
            || devices.iter().any(|other| {
                other.id != *id
                    && other.state != State::Missing
                    && (other.legacy_id.as_deref() == Some(old) || other.id == old)
            })
            || (history.0.contains_key(old) && history.0.contains_key(id))
        {
            continue;
        }
        let moved = move_key(&mut history.0, old, id);
        if moved && let Some(Some(reading)) = history.0.get_mut(id) {
            reading.name = Some(device.name.clone());
        }
        changed.devices |= moved;
        changed.samples |= move_key(&mut samples.0, old, id);
        changed.settings |= move_key(&mut prefs.custom_names, old, id);
        for set in [&mut prefs.hidden_devices, &mut prefs.muted_devices] {
            if set.remove(old) {
                set.insert(id.clone());
                changed.settings = true;
            }
        }
    }
    changed
}

pub fn load_protected<T: Default>(
    path: &mut Option<PathBuf>,
    load: impl FnOnce(&Path) -> anyhow::Result<T>,
    warnings: &mut Vec<String>,
) -> T {
    let Some(file) = path.as_deref() else {
        return T::default();
    };
    let error = match load(file) {
        Ok(value) => return value,
        Err(error) => error,
    };
    eprintln!("Battery Life: {}: {error:#}", file.display());
    // Our writes replace the inode by rename. Keep the original under a unique name first.
    if error
        .downcast_ref::<serde_json::Error>()
        .is_some_and(|e| !e.is_io())
        && let Ok(original) = fs::symlink_metadata(file)
        && original.is_file()
    {
        for suffix in 0..100 {
            let backup = file.with_extension(format!("json.invalid-{suffix}"));
            match fs::hard_link(file, &backup) {
                Ok(()) => eprintln!("Battery Life: preserved {}", backup.display()),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    // A previous launch may have preserved this file without replacing it yet.
                    if !fs::symlink_metadata(&backup)
                        .is_ok_and(|m| m.dev() == original.dev() && m.ino() == original.ino())
                    {
                        continue;
                    }
                }
                Err(_) => break,
            }
            warnings.push("Unreadable data was preserved in a .json.invalid-* file".into());
            return T::default();
        }
    }
    *path = None;
    warnings
        .push("Could not read a state file. Saving that file is disabled for this session".into());
    T::default()
}

pub fn save_json(path: &Path, value: &impl Serialize) -> anyhow::Result<()> {
    write_atomic(path, |writer| {
        serde_json::to_writer(writer, value)?;
        Ok(())
    })
}

pub(crate) fn write_atomic(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<fs::File>) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let dir = path
        .parent()
        .expect("the state file has a parent directory");
    fs::create_dir_all(dir)?;
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temporary = path.with_extension(format!("{}.{seq}.tmp", std::process::id()));
    let mut writer = BufWriter::new(fs::File::create_new(&temporary)?);
    let result = (|| -> anyhow::Result<()> {
        write(&mut writer)?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
        fs::rename(&temporary, path)?;
        Ok(())
    })();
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
    fn migrate_only_unambiguous_devices_and_keep_history_across_restart() -> anyhow::Result<()> {
        let mut old = expected();
        old[2].reading(Some(72), None, Some(false), false, "BlueZ");
        let mut history = DeviceHistory::default();
        let mut samples = SampleHistory::default();
        let mut prefs = crate::tray_icon::Appearance::default();
        history.update(&mut old);
        samples.record(&old, crate::model::now());
        prefs.muted_devices.insert("8bitdo".into());
        prefs.hidden_devices.insert("8bitdo".into());
        prefs.set_custom_name("8bitdo".into(), "Pad");
        let mut one = Device::new("auto-bluetooth-1", "8BitDo Pro 2", "");
        one.legacy_id = Some("8bitdo".into());
        one.state = State::Unavailable;
        let mut two = one.clone();
        two.id = "auto-bluetooth-2".into();
        let mut devices = vec![one, two];
        migrate_ids(&devices, &mut history, &mut samples, &mut prefs);
        assert!(prefs.is_hidden("8bitdo"));
        assert_eq!(samples.samples_for("8bitdo").len(), 1);
        devices.pop();
        let changed = migrate_ids(&devices, &mut history, &mut samples, &mut prefs);
        assert!(changed.devices && changed.samples && changed.settings);
        let id = &devices[0].id;
        assert_eq!(prefs.custom_names[id], "Pad");
        assert!(prefs.is_hidden(id) && prefs.muted_devices.contains(id));
        assert_eq!(samples.samples_for(id)[0].percent, Some(72));
        let dir = env::temp_dir().join(format!("battery-life-migration-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let file = dir.join("devices.json");
        history.save(&file)?;
        let mut reloaded = DeviceHistory::load(&file)?;
        let mut disconnected = expected();
        reloaded.update(&mut disconnected);
        assert_eq!(disconnected.last().unwrap().percent, Some(72));
        assert_eq!(disconnected[2].state, State::Missing);
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn unreadable_state_is_preserved_or_writes_are_disabled() -> anyhow::Result<()> {
        let dir = env::temp_dir().join(format!("battery-life-recovery-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let file = dir.join("samples.json");
        let bad = br#"{"valid":[],"bad":{"samples":"wrong"}}"#;
        fs::write(&file, bad)?;
        fs::write(dir.join("samples.json.invalid-0"), "older")?;
        let mut path = Some(file.clone());
        let mut warnings = Vec::new();
        let data = load_protected(&mut path, SampleHistory::load, &mut warnings);
        load_protected(&mut path, SampleHistory::load, &mut Vec::new());
        assert!(!dir.join("samples.json.invalid-2").exists());
        data.save(path.as_ref().unwrap())?;
        assert_eq!(fs::read(dir.join("samples.json.invalid-1"))?, bad);
        assert_eq!(fs::read(dir.join("samples.json.invalid-0"))?, b"older");
        assert!(SampleHistory::load(&file)?.0.is_empty());
        let mut blocked = Some(dir.clone());
        load_protected(&mut blocked, DeviceHistory::load, &mut warnings);
        assert!(blocked.is_none());
        assert_eq!(warnings.len(), 2);
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn disconnect_after_restart_restores_reading_and_hides_unseen_devices() -> anyhow::Result<()> {
        let dir = env::temp_dir().join(format!(
            "battery-life-history-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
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
        assert_eq!(
            devices[0].label(ResolvedLanguage::Russian),
            "отключено · ≈12%"
        );
        assert_eq!(
            devices[0].label(ResolvedLanguage::English),
            "disconnected · ≈12%"
        );
        assert_eq!(devices[0].updated_at, Some(100));
        assert_eq!(devices[0].charging, None);
        assert!(!devices[0].is_low_battery());
        assert!(
            devices[1..]
                .iter()
                .all(|device| device.state == State::Missing)
        );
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
        assert_eq!(
            devices[4].label(ResolvedLanguage::Russian),
            "устарело · ≈60%"
        );

        let mut devices = expected();
        devices[4].state = State::Offline;
        assert!(!history.update(&mut devices));
        assert_eq!(
            devices[4].label(ResolvedLanguage::Russian),
            "отключено · ≈60%"
        );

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
        assert_eq!(
            devices[3].label(ResolvedLanguage::Russian),
            "Заряд недоступен"
        );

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
        assert_eq!(
            devices[2].label(ResolvedLanguage::English),
            "Medium · disconnected"
        );
        assert_eq!(
            devices[2].label(ResolvedLanguage::Russian),
            "Средний · отключено"
        );
    }

    #[test]
    fn sample_history_throttles_prunes_caps_and_persists() -> anyhow::Result<()> {
        let mut samples = SampleHistory::default();
        let mut dev = Device::new("zaopin", "ZAOPIN Z2 Max", "");
        let t0 = 1_700_000_000;

        dev.reading(Some(80), None, Some(false), false, "USB HID");
        dev.updated_at = Some(t0);
        assert!(samples.record(std::slice::from_ref(&dev), t0));
        assert_eq!(samples.samples_for("zaopin").len(), 1);

        // Same reading within 30 min does not write a duplicate sample.
        dev.updated_at = Some(t0 + 60);
        assert!(!samples.record(std::slice::from_ref(&dev), t0 + 60));
        assert_eq!(samples.samples_for("zaopin").len(), 1);

        // Periodic heartbeat after 30 min records a sample.
        dev.updated_at = Some(t0 + PERIODIC_SAMPLE_INTERVAL_SECS);
        assert!(samples.record(
            std::slice::from_ref(&dev),
            t0 + PERIODIC_SAMPLE_INTERVAL_SECS
        ));
        assert_eq!(samples.samples_for("zaopin").len(), 2);

        // Immediate percent or charging change records immediately.
        dev.reading(Some(79), None, Some(false), false, "USB HID");
        dev.updated_at = Some(t0 + PERIODIC_SAMPLE_INTERVAL_SECS + 30);
        assert!(samples.record(
            std::slice::from_ref(&dev),
            t0 + PERIODIC_SAMPLE_INTERVAL_SECS + 30
        ));
        assert_eq!(samples.samples_for("zaopin").len(), 3);

        // Samples older than 30 days are pruned across all devices, including offline ones.
        let mut offline_dev = Device::new("old-mouse", "Old Mouse", "");
        offline_dev.reading(Some(50), None, Some(false), false, "USB HID");
        offline_dev.updated_at = Some(t0);
        assert!(samples.record(std::slice::from_ref(&offline_dev), t0));
        assert_eq!(samples.samples_for("old-mouse").len(), 1);

        let future = t0 + MAX_SAMPLE_AGE_SECS + 10_000;
        dev.reading(Some(75), None, Some(false), false, "USB HID");
        dev.updated_at = Some(future);
        assert!(samples.record(std::slice::from_ref(&dev), future));
        assert_eq!(samples.samples_for("zaopin").len(), 1);
        assert_eq!(samples.samples_for("zaopin")[0].ts, future);
        assert!(samples.samples_for("old-mouse").is_empty());

        // Compaction keeps long continuous runs well under the per-device cap while preserving full span.
        for i in 1..=(MAX_SAMPLES_PER_DEVICE + 20) {
            let ts = future + (i as u64) * PERIODIC_SAMPLE_INTERVAL_SECS;
            dev.updated_at = Some(ts);
            samples.record(std::slice::from_ref(&dev), ts);
        }
        let compacted_len = samples.samples_for("zaopin").len();
        assert!(compacted_len <= MAX_SAMPLES_PER_DEVICE);
        assert!(compacted_len < MAX_SAMPLES_PER_DEVICE);

        // Persistence round-trip and forget.
        let dir = env::temp_dir().join(format!(
            "battery-life-samples-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&dir)?;
        let path = dir.join("samples.json");
        samples.save(&path)?;
        let mut reloaded = SampleHistory::load(&path)?;
        fs::remove_dir_all(dir)?;
        assert_eq!(reloaded.samples_for("zaopin").len(), compacted_len);
        assert!(reloaded.forget("zaopin"));
        assert!(reloaded.samples_for("zaopin").is_empty());
        assert_eq!(reloaded.last_charged_at("zaopin"), None);
        Ok(())
    }

    #[test]
    fn noise_does_not_create_charge_events_or_truncate_the_month() {
        for delta in [1, 3, 5, 10] {
            let mut history = SampleHistory::default();
            let mut device = Device::new("x", "Mouse", "");
            for i in 0..=8640 {
                let ts = 1_700_000_000 + i * 300;
                device.reading(
                    Some(if i % 2 == 0 { 50 } else { 50 + delta }),
                    None,
                    Some(false),
                    true,
                    "HID",
                );
                device.updated_at = Some(ts);
                history.record(std::slice::from_ref(&device), ts);
            }
            let stored = history.samples_for("x");
            assert!(stored.len() <= MAX_SAMPLES_PER_DEVICE);
            assert_eq!(
                stored.last().unwrap().ts - stored[0].ts,
                MAX_SAMPLE_AGE_SECS
            );
            assert_eq!(history.last_charged_at("x"), None);
            assert_eq!(
                crate::analytics::analyze(stored, None, &device).last_charged_at,
                None
            );
        }
    }

    #[test]
    fn charge_between_polls_needs_confirmation() {
        let mut points = [30, 95, 94].map(|p| Sample {
            ts: 0,
            percent: Some(p),
            charging: Some(false),
        });
        points[1].ts = 300;
        points[2].ts = 600;
        assert_eq!(infer_last_charged_at(&points[..2]), None);
        assert_eq!(infer_last_charged_at(&points), Some(300));
    }

    #[test]
    fn month_long_history_compacts_preserves_last_charge_and_handles_noisy_sensors()
    -> anyhow::Result<()> {
        let mut samples = SampleHistory::default();
        let mut dev = Device::new("zaopin", "ZAOPIN Z2 Max", "");
        let t0 = 1_700_000_000_u64;
        let day = 24 * 60 * 60_u64;

        // Day 0: charged on cable, then unplugged at 100%.
        dev.reading(Some(95), None, Some(true), false, "USB HID");
        dev.updated_at = Some(t0);
        samples.record(std::slice::from_ref(&dev), t0);
        assert_eq!(samples.last_charged_at("zaopin"), Some(t0));

        // Simulate 30 full days of 24/7 uptime with 30-minute ticks and gradual discharge 100% -> 40%.
        let total_ticks = 30 * 48_u64;
        for tick in 1..=total_ticks {
            let ts = t0 + tick * PERIODIC_SAMPLE_INTERVAL_SECS;
            let pct = 100 - ((tick * 60) / total_ticks) as u8;
            dev.reading(Some(pct), None, Some(false), false, "USB HID");
            dev.updated_at = Some(ts);
            samples.record(std::slice::from_ref(&dev), ts);
        }

        let expected_charged_at = t0 + PERIODIC_SAMPLE_INTERVAL_SECS;
        let stored = samples.samples_for("zaopin");
        assert!(
            stored.len() <= MAX_SAMPLES_PER_DEVICE,
            "len={}",
            stored.len()
        );
        let span = stored.last().unwrap().ts - stored.first().unwrap().ts;
        assert!(span >= 29 * day, "expected ~30d span, got {}d", span / day);
        assert_eq!(samples.last_charged_at("zaopin"), Some(expected_charged_at));

        let info = crate::analytics::analyze(stored, samples.last_charged_at("zaopin"), &dev);
        assert_eq!(info.last_charged_at, Some(expected_charged_at));
        assert_eq!(info.bars.len(), 20);
        assert_eq!(info.bars.first().copied(), Some(95));
        assert_eq!(info.bars.last().copied(), Some(40));
        // 60% drop in 30 days -> 40% remaining should estimate ~20 days.
        let eta_days = info.eta_secs.expect("ETA should be computed") / day;
        assert!((18..=22).contains(&eta_days), "eta_days={eta_days}");

        // Day 45 without recharge: Day 0 samples age out past 30 days, yet last_charged_at survives.
        let day45 = t0 + 45 * day;
        dev.reading(Some(20), None, Some(false), false, "USB HID");
        dev.updated_at = Some(day45);
        samples.record(std::slice::from_ref(&dev), day45);
        assert_eq!(samples.last_charged_at("zaopin"), Some(expected_charged_at));

        // Pathological noisy sensor flickering every 5 minutes for 30 days still keeps 30d span & last charge.
        let mut noisy = Device::new("noisy", "Noisy Mouse", "");
        noisy.reading(Some(90), None, Some(true), false, "USB HID");
        noisy.updated_at = Some(t0);
        samples.record(std::slice::from_ref(&noisy), t0);
        for step in 1..=(30 * 24 * 12_u64) {
            let ts = t0 + step * 300;
            let pct = if step % 2 == 0 { 50 } else { 51 };
            noisy.reading(Some(pct), None, Some(false), false, "USB HID");
            noisy.updated_at = Some(ts);
            samples.record(std::slice::from_ref(&noisy), ts);
        }
        let noisy_stored = samples.samples_for("noisy");
        assert!(
            noisy_stored.len() <= MAX_SAMPLES_PER_DEVICE,
            "noisy len={}",
            noisy_stored.len()
        );
        let noisy_span = noisy_stored.last().unwrap().ts - noisy_stored.first().unwrap().ts;
        assert!(noisy_span >= 29 * day, "noisy span={}d", noisy_span / day);
        assert_eq!(samples.last_charged_at("noisy"), Some(t0));

        // Legacy v1.1.1 samples.json format (plain array per device) loads and infers last_charged_at.
        let dir = env::temp_dir().join(format!(
            "battery-life-legacy-samples-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&dir)?;
        let path = dir.join("samples.json");
        fs::write(
            &path,
            r#"{"zaopin":[{"ts":1000,"percent":90,"charging":true},{"ts":2000,"percent":100,"charging":false}]}"#,
        )?;
        let legacy = SampleHistory::load(&path)?;
        assert_eq!(legacy.samples_for("zaopin").len(), 2);
        assert_eq!(legacy.last_charged_at("zaopin"), Some(2000));
        legacy.save(&path)?;
        let upgraded = SampleHistory::load(&path)?;
        fs::remove_dir_all(dir)?;
        assert_eq!(upgraded.samples_for("zaopin").len(), 2);
        assert_eq!(upgraded.last_charged_at("zaopin"), Some(2000));
        Ok(())
    }

    #[test]
    fn device_history_throttles_unchanged_saves_and_keeps_offline_auto_sorted() {
        let mut history = DeviceHistory::default();
        let mut devices = expected();
        let mut alpha = Device::new("auto-bt-a", "Alpha Buds", "");
        alpha.reading(Some(80), None, Some(false), false, "BlueZ");
        alpha.updated_at = Some(1_000);
        let mut zeta = Device::new("auto-bt-z", "Zeta Mouse", "");
        zeta.reading(Some(60), None, Some(false), false, "UPower");
        zeta.updated_at = Some(1_000);
        devices.push(alpha);
        devices.push(zeta);
        assert!(history.update(&mut devices));

        // Unchanged readings 30s later do not trigger a disk rewrite.
        devices[5].updated_at = Some(1_030);
        devices[6].updated_at = Some(1_030);
        assert!(!history.update(&mut devices));

        // After 15 minutes, timestamp refresh persists.
        devices[5].updated_at = Some(1_000 + HISTORY_TIMESTAMP_PERSIST_INTERVAL_SECS);
        assert!(history.update(&mut devices));

        // Restored offline auto-* devices remain sorted alphabetically with active ones.
        let mut next = expected();
        let mut zeta_online = Device::new("auto-bt-z", "Zeta Mouse", "");
        zeta_online.reading(Some(58), None, Some(false), false, "UPower");
        zeta_online.updated_at = Some(2_000);
        next.push(zeta_online);
        history.update(&mut next);
        let auto_names: Vec<&str> = next
            .iter()
            .filter(|d| d.id.starts_with("auto-"))
            .map(|d| d.name.as_str())
            .collect();
        assert_eq!(auto_names, vec!["Alpha Buds", "Zeta Mouse"]);
    }
}
