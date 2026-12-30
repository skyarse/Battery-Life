use crate::{
    Command, Event,
    model::{Device, State, identify},
};
use anyhow::Result;
use futures_util::StreamExt;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};
use zbus::{
    Connection, MatchRule, MessageStream, OwnedObjectPath, OwnedVariant, Proxy, block_on,
    connection::Builder, fdo::DBusProxy, message::Type as MessageType,
};

type Properties = HashMap<String, OwnedVariant>;
type Objects = HashMap<OwnedObjectPath, HashMap<String, Properties>>;

fn text(props: &Properties, key: &str) -> String {
    props
        .get(key)
        .and_then(|v| <&str>::try_from(v).ok())
        .unwrap_or_default()
        .into()
}
fn boolean(props: &Properties, key: &str) -> Option<bool> {
    props.get(key).and_then(|v| bool::try_from(v).ok())
}
fn byte(props: &Properties, key: &str) -> Option<u8> {
    props.get(key).and_then(|v| u8::try_from(v).ok())
}
fn uint(props: &Properties, key: &str) -> Option<u32> {
    props.get(key).and_then(|v| u32::try_from(v).ok())
}

pub fn scan(rows: &mut Vec<Device>, warnings: &mut Vec<String>) {
    let sysfs_entries = sysfs(rows);
    let connection = block_on(
        Builder::system()
            .method_timeout(Duration::from_secs(3))
            .build(),
    );
    match connection {
        Ok(c) => {
            if let Err(e) = bluez(&c, rows) {
                warnings.push(format!("BlueZ: {e}"));
            }
            if let Err(e) = upower(&c, rows, &sysfs_entries) {
                warnings.push(format!("UPower: {e}"));
            }
        }
        Err(e) => warnings.push(format!("System D-Bus unavailable: {e}")),
    }
}

const WATCHER_DEBOUNCE: Duration = Duration::from_millis(500);
const WATCHER_MAX_DELAY: Duration = Duration::from_secs(2);

/// Listens for UPower, BlueZ, and sleep-resume signals on the system bus and triggers debounced refreshes.
pub fn spawn_watcher(event_tx: mpsc::Sender<Event>) {
    let Ok(connection) = block_on(
        Builder::system()
            .method_timeout(Duration::from_secs(3))
            .build(),
    ) else {
        return;
    };
    spawn_watcher_on(connection, event_tx, WATCHER_DEBOUNCE, WATCHER_MAX_DELAY);
}

fn spawn_watcher_on(
    connection: Connection,
    event_tx: mpsc::Sender<Event>,
    debounce: Duration,
    max_delay: Duration,
) {
    let (signal_tx, signal_rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        while signal_rx.recv().is_ok() {
            let deadline = Instant::now() + max_delay;
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                match signal_rx.recv_timeout(debounce.min(remaining)) {
                    Ok(()) => continue,
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
            if event_tx.send(Event::Command(Command::Refresh)).is_err() {
                return;
            }
        }
    });

    std::thread::spawn(move || {
        let Ok(dbus) = block_on(DBusProxy::new(&connection)) else {
            return;
        };
        let rules = [
            MatchRule::builder()
                .msg_type(MessageType::Signal)
                .interface("org.freedesktop.UPower")
                .build(),
            MatchRule::builder()
                .msg_type(MessageType::Signal)
                .interface("org.freedesktop.DBus.Properties")
                .member("PropertiesChanged")
                .arg(0, "org.freedesktop.UPower.Device")
                .build(),
            MatchRule::builder()
                .msg_type(MessageType::Signal)
                .interface("org.freedesktop.DBus.Properties")
                .member("PropertiesChanged")
                .arg(0, "org.bluez.Device1")
                .build(),
            MatchRule::builder()
                .msg_type(MessageType::Signal)
                .interface("org.freedesktop.DBus.Properties")
                .member("PropertiesChanged")
                .arg(0, "org.bluez.Battery1")
                .build(),
            MatchRule::builder()
                .msg_type(MessageType::Signal)
                .interface("org.freedesktop.DBus.ObjectManager")
                .sender("org.bluez")
                .build(),
            MatchRule::builder()
                .msg_type(MessageType::Signal)
                .interface("org.freedesktop.login1.Manager")
                .member("PrepareForSleep")
                .build(),
        ];
        for rule in rules.into_iter().flatten() {
            let _ = block_on(dbus.add_match_rule(rule));
        }
        let mut messages = MessageStream::from(&connection);
        while let Some(message) = block_on(messages.next()) {
            let Ok(message) = message else {
                break;
            };
            if should_refresh_for_signal(&message) && signal_tx.send(()).is_err() {
                break;
            }
        }
    });
}

fn should_refresh_for_signal(message: &zbus::Message) -> bool {
    let header = message.header();
    if header.message_type() != MessageType::Signal {
        return false;
    }
    let interface = header.interface().map(|i| i.as_str());
    let member = header.member().map(|m| m.as_str());
    match (interface, member) {
        (Some("org.freedesktop.UPower"), Some("DeviceAdded" | "DeviceRemoved")) => true,
        (
            Some("org.freedesktop.DBus.ObjectManager"),
            Some("InterfacesAdded" | "InterfacesRemoved"),
        ) => true,
        (Some("org.freedesktop.DBus.Properties"), Some("PropertiesChanged")) => {
            let path = header.path().map(|p| p.as_str()).unwrap_or_default();
            if path.ends_with("/DisplayDevice") || path.contains("/line_power_") {
                return false;
            }
            let Ok((changed_iface, changed_props, invalidated_props)) = message
                .body()
                .deserialize::<(String, HashMap<String, OwnedVariant>, Vec<String>)>()
            else {
                return false;
            };
            let has_any = |keys: &[&str]| {
                keys.iter().any(|k| {
                    changed_props.contains_key(*k) || invalidated_props.iter().any(|inv| inv == k)
                })
            };
            match changed_iface.as_str() {
                "org.freedesktop.UPower.Device" => {
                    has_any(&["Percentage", "BatteryLevel", "State", "IsPresent"])
                }
                "org.bluez.Device1" => has_any(&["Connected", "ServicesResolved", "Name", "Alias"]),
                "org.bluez.Battery1" => has_any(&["Percentage"]),
                _ => false,
            }
        }
        (Some("org.freedesktop.login1.Manager"), Some("PrepareForSleep")) => {
            // Trigger refresh only on resume (active == false), not when entering sleep.
            message
                .body()
                .deserialize::<bool>()
                .is_ok_and(|going_to_sleep| !going_to_sleep)
        }
        _ => false,
    }
}

fn bluez(c: &Connection, rows: &mut Vec<Device>) -> Result<()> {
    let manager = block_on(Proxy::new(
        c,
        "org.bluez",
        "/",
        "org.freedesktop.DBus.ObjectManager",
    ))?;
    let objects: Objects = block_on(manager.call("GetManagedObjects", &()))?;
    for interfaces in objects.values() {
        apply_bluez(rows, interfaces);
    }
    Ok(())
}

fn apply_bluez(rows: &mut Vec<Device>, interfaces: &HashMap<String, Properties>) {
    let Some(device) = interfaces.get("org.bluez.Device1") else {
        return;
    };
    if boolean(device, "Connected") != Some(true) {
        return;
    }
    let Some(id) = bluetooth_id(&text(device, "Address")) else {
        return;
    };
    let name = text(device, "Name");
    let alias = text(device, "Alias");
    let known = identify(&format!("{name} {alias}"));
    let percent = interfaces
        .get("org.bluez.Battery1")
        .and_then(|props| byte(props, "Percentage"))
        .filter(|p| *p <= 100);
    if percent.is_none() && known.is_none() {
        return;
    }
    let label = if alias.trim().is_empty() {
        name.trim()
    } else {
        alias.trim()
    };
    let row = system_device(rows, &id, public_name(label, "Bluetooth device"));
    if let Some(key) = known {
        row.legacy_id = Some(key.into());
    }
    if let Some(p) = percent {
        row.reading(
            Some(p),
            None,
            row.charging,
            known == Some("logitech"),
            "BlueZ · Bluetooth",
        );
    } else if row.state != State::Ready {
        row.state = State::Unavailable;
        row.detail = "Bluetooth is connected, but BlueZ has no battery reading".into();
    }
}

fn public_name<'a>(name: &'a str, fallback: &'a str) -> &'a str {
    if name.is_empty() || bluetooth_id(name).is_some() {
        fallback
    } else {
        name
    }
}

#[derive(Default)]
struct PowerSupplies {
    ids: HashMap<String, String>,
    offline: HashSet<String>,
}

fn upower(c: &Connection, rows: &mut Vec<Device>, sysfs_entries: &PowerSupplies) -> Result<()> {
    let root = block_on(Proxy::new(
        c,
        "org.freedesktop.UPower",
        "/org/freedesktop/UPower",
        "org.freedesktop.UPower",
    ))?;
    let paths: Vec<OwnedObjectPath> = block_on(root.call("EnumerateDevices", &()))?;
    for path in paths {
        let proxy = block_on(Proxy::new(
            c,
            "org.freedesktop.UPower",
            path.as_str(),
            "org.freedesktop.DBus.Properties",
        ))?;
        let Ok(props) =
            block_on(proxy.call::<_, _, Properties>("GetAll", &("org.freedesktop.UPower.Device",)))
        else {
            // A device can disappear between enumeration and GetAll.
            continue;
        };
        apply_upower(rows, path.as_str(), &props, sysfs_entries);
    }
    Ok(())
}

fn apply_upower(
    rows: &mut Vec<Device>,
    path: &str,
    props: &Properties,
    sysfs_entries: &PowerSupplies,
) {
    if boolean(props, "IsPresent") == Some(false) || boolean(props, "PowerSupply") == Some(true) {
        return;
    }
    let name = format!("{} {}", text(props, "Vendor"), text(props, "Model"));
    let name = name.trim();
    let known = identify(name);
    if known.is_none()
        && (boolean(props, "PowerSupply") != Some(false)
            || !matches!(
                uint(props, "Type"),
                Some(5 | 6 | 12..=14 | 17..=19 | 21 | 22 | 26 | 28)
            ))
    {
        return;
    }
    let native = text(props, "NativePath");
    let native_name = native.rsplit('/').next().unwrap_or_default();
    if sysfs_entries.offline.contains(native_name) {
        return;
    }
    let id = resolve_upower_id(
        native_name,
        path,
        name,
        &text(props, "Serial"),
        &sysfs_entries.ids,
    );
    let status = match uint(props, "State") {
        Some(1) => Some(true),
        Some(2 | 4) => Some(false),
        _ => None,
    };
    let level_code = uint(props, "BatteryLevel").unwrap_or(0);
    let coarse = match level_code {
        3 => Some("Low"),
        4 => Some("Critical"),
        6 => Some("Medium"),
        7 => Some("High"),
        8 => Some("Full"),
        _ => None,
    };
    let percent = (level_code == 1)
        .then(|| props.get("Percentage").and_then(|v| f64::try_from(v).ok()))
        .flatten()
        .filter(|p| (0.0..=100.0).contains(p))
        .map(|p| p.round() as u8);
    if percent.is_none() && coarse.is_none() && !rows.iter().any(|d| d.id == id) {
        return;
    }
    let row = system_device(rows, &id, public_name(name, "Wireless device"));
    if let Some(key) = known {
        row.legacy_id = Some(key.into());
    }
    if row.state == State::Ready {
        row.charging = row.charging.or(status);
        if row.percent.is_some() || percent.is_none() {
            return;
        }
    }
    if percent.is_none() && coarse.is_none() {
        return;
    }
    row.reading(
        percent,
        coarse.map(str::to_owned),
        row.charging.or(status),
        coarse.is_some() || known == Some("logitech"),
        "UPower",
    );
    if let Some(ts) = props.get("UpdateTime").and_then(|v| u64::try_from(v).ok())
        && ts > 0
        && ts <= row.updated_at.unwrap_or_default()
    {
        row.updated_at = Some(ts);
    } else {
        row.poll_time = true;
    }
}

fn is_generic_name(name: &str) -> bool {
    matches!(name, "" | "Wireless device" | "Bluetooth device")
}

fn system_device<'a>(rows: &'a mut Vec<Device>, id: &str, name: &str) -> &'a mut Device {
    if let Some(index) = rows.iter().position(|row| row.id == id) {
        if is_generic_name(&rows[index].name) && !is_generic_name(name) {
            rows[index].name = name.into();
        }
        return &mut rows[index];
    }
    rows.push(Device::new(id, name, ""));
    rows.last_mut().expect("just inserted a device")
}

pub(crate) fn bluetooth_id(address: &str) -> Option<String> {
    let mut parts = address.split([':', '_', '-']);
    let mut canonical = String::with_capacity(12);
    for _ in 0..6 {
        let part = parts.next()?;
        if part.len() != 2 || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        canonical.push_str(&part.to_ascii_lowercase());
    }
    parts
        .next()
        .is_none()
        .then(|| detected_id("bluetooth", &canonical))
}

pub(crate) fn find_bluetooth_id(text: &str) -> Option<String> {
    let offset = address_offset(text, true)?;
    bluetooth_id(&text[offset..offset + 17])
}

pub fn redact_addresses(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(fields) => fields.values_mut().for_each(redact_addresses),
        serde_json::Value::Array(items) => items.iter_mut().for_each(redact_addresses),
        serde_json::Value::String(text) => {
            while let Some(start) = address_offset(text, false) {
                text.replace_range(start..start + 17, "[hidden]");
            }
        }
        _ => {}
    }
}

fn address_offset(text: &str, require_boundary: bool) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.len() < 17 {
        return None;
    }
    for start in 0..=bytes.len() - 17 {
        if require_boundary && start > 0 && bytes[start - 1].is_ascii_hexdigit() {
            continue;
        }
        if require_boundary && start + 17 < bytes.len() && bytes[start + 17].is_ascii_hexdigit() {
            continue;
        }
        let candidate = &bytes[start..start + 17];
        let sep = candidate[2];
        if !matches!(sep, b':' | b'_' | b'-') {
            continue;
        }
        let valid = candidate.iter().enumerate().all(|(idx, byte)| {
            if idx % 3 == 2 {
                *byte == sep
            } else {
                byte.is_ascii_hexdigit()
            }
        });
        if valid {
            return Some(start);
        }
    }
    None
}

fn resolve_sysfs_id(entry_name: &str, name: &str, serial: &str) -> String {
    find_bluetooth_id(serial)
        .or_else(|| find_bluetooth_id(entry_name))
        .unwrap_or_else(|| {
            if !serial.is_empty() {
                detected_id("upower", &format!("{name}:{serial}"))
            } else {
                detected_id("sysfs", entry_name)
            }
        })
}

fn resolve_upower_id(
    native_name: &str,
    path: &str,
    name: &str,
    serial: &str,
    sysfs_entries: &HashMap<String, String>,
) -> String {
    sysfs_entries
        .get(native_name)
        .cloned()
        .or_else(|| find_bluetooth_id(serial))
        .or_else(|| find_bluetooth_id(native_name))
        .unwrap_or_else(|| {
            let identity = if serial.is_empty() {
                path.to_owned()
            } else {
                format!("{name}:{serial}")
            };
            detected_id("upower", &identity)
        })
}

pub(crate) fn detected_id(source: &str, identity: &str) -> String {
    // FNV-1a keeps the on-disk key stable across upgrades without storing raw addresses.
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in identity.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
    }
    format!("auto-{source}-{hash:016x}")
}

fn read(path: &Path, name: &str) -> String {
    fs::read_to_string(path.join(name))
        .unwrap_or_default()
        .trim()
        .into()
}

fn sysfs_reading(capacity: &str, capacity_level: &str) -> (Option<u8>, Option<&'static str>) {
    // Prefer exact numeric capacity when a kernel driver exposes both capacity and capacity_level.
    if let Ok(percent) = capacity.parse::<u8>()
        && percent <= 100
    {
        return (Some(percent), None);
    }
    let level = match capacity_level {
        "Critical" => Some("Critical"),
        "Low" => Some("Low"),
        "Normal" => Some("Medium"),
        "High" => Some("High"),
        "Full" => Some("Full"),
        _ => None,
    };
    (None, level)
}

fn hidpp_offline(name: &str, path: &Path) -> bool {
    name.starts_with("hidpp_battery_")
        && read(path, "online") == "0"
        && read(path, "status") == "Unknown"
}

fn sysfs(rows: &mut Vec<Device>) -> PowerSupplies {
    let mut seen = PowerSupplies::default();
    let Ok(entries) = fs::read_dir("/sys/class/power_supply") else {
        return seen;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let entry_name = entry.file_name().to_string_lossy().into_owned();
        if read(&p, "present") == "0" || hidpp_offline(&entry_name, &p) {
            seen.offline.insert(entry_name);
            continue;
        }
        let raw_name = format!("{} {}", read(&p, "manufacturer"), read(&p, "model_name"));
        let trimmed_name = raw_name.trim();
        let (percent, level) = sysfs_reading(&read(&p, "capacity"), &read(&p, "capacity_level"));
        if percent.is_none() && level.is_none() {
            continue;
        }
        let charging = match read(&p, "status").as_str() {
            "Charging" => Some(true),
            "Discharging" | "Full" => Some(false),
            _ => None,
        };
        let known = identify(trimmed_name);
        if known.is_none() && read(&p, "scope") != "Device" {
            continue;
        }
        let serial = read(&p, "serial_number");
        let receiver = crate::hardware::usb_receiver_key(&p);
        let id = match (receiver.as_deref(), known) {
            (Some(key), Some("logitech")) => crate::hardware::slot_id(key, 0xc53f, 1),
            (Some(key), Some("mchose")) => format!("{key}-mchose"),
            _ => resolve_sysfs_id(&entry_name, trimmed_name, &serial),
        };
        seen.ids.insert(entry_name, id.clone());
        let row = system_device(rows, &id, public_name(trimmed_name, "Wireless device"));
        row.receiver = receiver;
        row.legacy_id = known.map(str::to_owned);
        row.reading(
            percent,
            level.map(str::to_owned),
            charging,
            level.is_some() || known == Some("logitech"),
            "Linux power_supply",
        );
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(value: &str) -> OwnedVariant {
        OwnedVariant::from(zbus::Str::from(value.to_owned()))
    }

    fn bluetooth(name: &str, address: &str, percent: u8) -> HashMap<String, Properties> {
        HashMap::from([
            (
                "org.bluez.Device1".into(),
                HashMap::from([
                    ("Address".into(), string(address)),
                    ("Name".into(), string(name)),
                    ("Connected".into(), true.into()),
                ]),
            ),
            (
                "org.bluez.Battery1".into(),
                HashMap::from([("Percentage".into(), percent.into())]),
            ),
        ])
    }

    fn power(address: &str) -> Properties {
        HashMap::from([
            ("Model".into(), string("Test Headset")),
            ("PowerSupply".into(), false.into()),
            ("Type".into(), 17u32.into()),
            ("BatteryLevel".into(), 1u32.into()),
            ("Percentage".into(), 10f64.into()),
            ("State".into(), 1u32.into()),
            ("Serial".into(), string(address)),
        ])
    }

    #[test]
    fn separate_controllers_keep_their_own_percent_in_either_order() {
        let a = bluetooth("8BitDo Ultimate", "02:00:00:00:00:01", 10);
        let b = bluetooth("8BitDo Pro 2", "02:00:00:00:00:02", 95);
        for order in [[&a, &b], [&b, &a]] {
            let mut rows = Vec::new();
            for entry in order {
                apply_bluez(&mut rows, entry);
            }
            assert_eq!(rows.len(), 2);
            assert_ne!(rows[0].id, rows[1].id);
            rows.sort_by_key(|row| row.percent);
            assert_eq!(rows[0].name, "8BitDo Ultimate");
            assert_eq!(rows[1].name, "8BitDo Pro 2");
        }
    }

    #[test]
    fn sources_merge_status_only_for_the_same_device() {
        let address = "02:00:00:00:00:01";
        let bt = bluetooth("Test Headset", address, 9);
        let mut rows = Vec::new();
        apply_bluez(&mut rows, &bt);
        apply_upower(
            &mut rows,
            "/other",
            &power("02:00:00:00:00:02"),
            &PowerSupplies::default(),
        );
        assert_eq!(rows[0].charging, None);
        apply_upower(
            &mut rows,
            "/first",
            &power(address),
            &PowerSupplies::default(),
        );
        assert_eq!(rows[0].charging, Some(true));
        assert_eq!(rows[0].percent, Some(9));
        assert!(!rows[0].is_low_battery_at(25));
        apply_bluez(&mut rows, &bt);
        assert_eq!(rows[0].charging, Some(true));
        let mut unplugged = power(address);
        unplugged.insert("State".into(), 2u32.into());
        rows.clear();
        apply_bluez(&mut rows, &bt);
        apply_upower(&mut rows, "/first", &unplugged, &PowerSupplies::default());
        assert!(rows[0].is_low_battery_at(25));
    }

    #[test]
    fn upower_repoll_does_not_refresh_a_cached_measurement() {
        let now = crate::model::now();
        let mut props = power("02:00:00:00:00:01");
        let mut history = crate::history::SampleHistory::default();
        props.insert("UpdateTime".into(), (now - 86400).into());
        for elapsed in [0, 1860] {
            let mut rows = Vec::new();
            apply_upower(&mut rows, "/test", &props, &PowerSupplies::default());
            assert_eq!(rows[0].updated_at, Some(now - 86400));
            assert!(!rows[0].poll_time);
            history.record(&rows, now + elapsed);
            assert_eq!(history.samples_for(&rows[0].id).len(), 1);
        }
        props.insert("UpdateTime".into(), 0u64.into());
        let mut rows = Vec::new();
        apply_upower(&mut rows, "/test", &props, &PowerSupplies::default());
        assert!(rows[0].updated_at.unwrap() >= now);
        assert!(
            rows[0]
                .source_label(crate::i18n::ResolvedLanguage::Russian)
                .contains("опрос")
        );
    }

    #[test]
    fn diagnostic_masks_addresses_in_every_string() {
        let mut value = serde_json::json!({
            "name": "Наушники 02:00:00:00:00:01 🎵",
            "hardware": {"summary": ["dev_02_00_00_00_00_01 and 02-00-00-00-00-01"]}
        });
        redact_addresses(&mut value);
        assert_eq!(value["name"], "Наушники [hidden] 🎵");
        assert_eq!(value["hardware"]["summary"][0], "dev_[hidden] and [hidden]");
    }

    #[test]
    fn offline_hidpp_does_not_override_other_driver_semantics() -> Result<()> {
        let path = std::env::temp_dir().join(format!("hidpp-test-{}", std::process::id()));
        fs::create_dir(&path)?;
        fs::write(path.join("status"), "Unknown")?;
        fs::write(path.join("online"), "0")?;
        assert!(hidpp_offline("hidpp_battery_0", &path));
        assert!(!hidpp_offline("BAT0", &path));
        let mut supplies = PowerSupplies::default();
        supplies.offline.insert("hidpp_battery_0".into());
        let mut props = power("mouse-serial");
        props.insert(
            "NativePath".into(),
            string("/sys/class/power_supply/hidpp_battery_0"),
        );
        let mut rows = Vec::new();
        apply_upower(&mut rows, "/mouse", &props, &supplies);
        assert!(rows.is_empty());
        fs::write(path.join("online"), "1")?;
        assert!(!hidpp_offline("hidpp_battery_0", &path));
        fs::remove_dir_all(path)?;
        Ok(())
    }

    #[test]
    fn sysfs_prefers_exact_capacity_over_coarse_capacity_level() {
        assert_eq!(sysfs_reading("74", "Normal"), (Some(74), None));
        assert_eq!(sysfs_reading("", "Normal"), (None, Some("Medium")));
        assert_eq!(sysfs_reading("150", "Low"), (None, Some("Low")));
        assert_eq!(sysfs_reading("", "Unknown"), (None, None));
    }

    #[test]
    fn bluetooth_address_deduplicates_across_sysfs_bluez_and_upower() {
        let expected = bluetooth_id("AA:BB:CC:DD:EE:FF");
        assert!(expected.is_some());
        for sample in [
            "hid-aa:bb:cc:dd:ee:ff-battery",
            "ps-controller-battery-aa:bb:cc:dd:ee:ff",
            "sony_controller_battery_aa:bb:cc:dd:ee:ff",
            "nintendo_switch_controller_battery_aa:bb:cc:dd:ee:ff",
            "dev_AA_BB_CC_DD_EE_FF",
        ] {
            assert_eq!(find_bluetooth_id(sample), expected, "sample={sample}");
        }
        assert_eq!(find_bluetooth_id("hidpp_battery_0"), None);
        assert_eq!(find_bluetooth_id("fff_aa:bb:cc:dd:ee:ff_00"), expected);
        assert_eq!(find_bluetooth_id("aaa:bb:cc:dd:ee:ff"), None);
    }

    #[test]
    fn non_bluetooth_power_supply_devices_deduplicate_between_sysfs_and_upower() {
        let mut sysfs_entries = HashMap::new();
        let sysfs_id = resolve_sysfs_id("hidpp_battery_0", "Logitech MX Master 3S", "");
        sysfs_entries.insert("hidpp_battery_0".into(), sysfs_id.clone());

        let upower_id = resolve_upower_id(
            "hidpp_battery_0",
            "/org/freedesktop/UPower/devices/mouse_hidpp_battery_0",
            "Logitech MX Master 3S",
            "ABC12345",
            &sysfs_entries,
        );
        assert_eq!(sysfs_id, upower_id);

        let serial_sysfs_id = resolve_sysfs_id("wacom_battery_0", "Wacom Intuos", "SER-999");
        let serial_upower_id = resolve_upower_id(
            "wacom_battery_1",
            "/org/freedesktop/UPower/devices/tablet_wacom_battery_1",
            "Wacom Intuos",
            "SER-999",
            &HashMap::new(),
        );
        assert_eq!(serial_sysfs_id, serial_upower_id);
    }

    #[test]
    fn generic_placeholder_name_is_upgraded_when_real_name_arrives() {
        let mut rows = Vec::new();
        system_device(&mut rows, "auto-sysfs-1", "Wireless device");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Wireless device");

        system_device(&mut rows, "auto-sysfs-1", "Logitech MX Master 3S");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Logitech MX Master 3S");
    }

    #[test]
    fn dbus_watcher_refreshes_on_resume_and_device_signals_and_debounces_bursts() -> Result<()> {
        use std::{
            io::{BufRead, BufReader},
            process::{Command as ProcessCommand, Stdio},
        };
        struct Bus(std::process::Child);
        impl Drop for Bus {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let address_arg = format!(
            "--address=unix:abstract=battery-life-sys-test-{}",
            std::process::id()
        );
        let mut bus = Bus(ProcessCommand::new("dbus-daemon")
            .args(["--session", "--nofork", &address_arg, "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn()?);
        let mut address = String::new();
        BufReader::new(bus.0.stdout.as_mut().unwrap()).read_line(&mut address)?;
        let address = address.trim().to_owned();

        let watcher_conn = block_on(
            Builder::address(address.as_str())
                .method_timeout(Duration::from_secs(3))
                .build(),
        )?;
        let emitter_conn = block_on(
            Builder::address(address.as_str())
                .method_timeout(Duration::from_secs(3))
                .build(),
        )?;
        let (tx, rx) = mpsc::channel();
        spawn_watcher_on(
            watcher_conn,
            tx,
            Duration::from_millis(80),
            Duration::from_millis(300),
        );
        std::thread::sleep(Duration::from_millis(120));

        // Entering sleep and unrelated property churn (RSSI, UpdateTime, DisplayDevice) must not trigger a refresh.
        block_on(emitter_conn.emit_signal(
            None::<&str>,
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "PrepareForSleep",
            &(true,),
        ))?;
        let rssi_props: HashMap<&str, zbus::Variant<'_>> =
            HashMap::from([("RSSI", zbus::Variant::I16(-60))]);
        let empty_invalid: Vec<&str> = Vec::new();
        block_on(emitter_conn.emit_signal(
            None::<&str>,
            "/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF",
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            &("org.bluez.Device1", rssi_props, empty_invalid.clone()),
        ))?;
        let display_props: HashMap<&str, zbus::Variant<'_>> =
            HashMap::from([("Percentage", zbus::Variant::F64(80.0))]);
        block_on(emitter_conn.emit_signal(
            None::<&str>,
            "/org/freedesktop/UPower/devices/DisplayDevice",
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            &(
                "org.freedesktop.UPower.Device",
                display_props,
                empty_invalid.clone(),
            ),
        ))?;
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());

        // Burst of resume + relevant UPower percentage signal should coalesce into a single refresh.
        block_on(emitter_conn.emit_signal(
            None::<&str>,
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "PrepareForSleep",
            &(false,),
        ))?;
        let pct_props: HashMap<&str, zbus::Variant<'_>> =
            HashMap::from([("Percentage", zbus::Variant::F64(75.0))]);
        block_on(emitter_conn.emit_signal(
            None::<&str>,
            "/org/freedesktop/UPower/devices/mouse_0",
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            &("org.freedesktop.UPower.Device", pct_props, empty_invalid),
        ))?;
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(Event::Command(Command::Refresh))
        ));
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
        Ok(())
    }
}
