use crate::{
    model::{Device, State, identify},
    protocols,
};
use hidapi::{BusType, DeviceInfo, HidApi};
use serde::Serialize;
use std::{collections::HashSet, fs, io::ErrorKind, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompxReceiver {
    pub vid: u16,
    pub pid: u16,
    pub label: &'static str,
}

/// Verified Compx 2.4 GHz receivers and dual-mode mice sharing the 0xff02:0x02 read-only battery protocol.
pub const COMPX_RECEIVERS: &[CompxReceiver] = &[
    CompxReceiver { vid: 0x3554, pid: 0xf517, label: "ZAOPIN 8K Receiver" },
    CompxReceiver { vid: 0x3554, pid: 0xf524, label: "Compx 2.4 GHz Receiver" },
    CompxReceiver { vid: 0x3554, pid: 0xf50d, label: "Compx 2.4 GHz Receiver" },
    CompxReceiver { vid: 0x3554, pid: 0xf527, label: "Compx 8K Receiver" },
    CompxReceiver { vid: 0x3554, pid: 0xf526, label: "Compx Wired Mouse" },
    CompxReceiver { vid: 0x3554, pid: 0xf50f, label: "Compx Wired Mouse" },
    CompxReceiver { vid: 0x3554, pid: 0xf511, label: "Compx Dual-Mode Mouse" },
    CompxReceiver { vid: 0x3554, pid: 0xf5d5, label: "Compx 1K Receiver" },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogitechReceiver {
    pub pid: u16,
    pub max_slots: u8,
    pub label: &'static str,
}

/// Verified Logitech LIGHTSPEED, Unifying, and Bolt receivers (Solaar device table).
pub const LOGITECH_RECEIVERS: &[LogitechReceiver] = &[
    LogitechReceiver { pid: 0xc53f, max_slots: 1, label: "Logitech LIGHTSPEED" },
    LogitechReceiver { pid: 0xc539, max_slots: 1, label: "Logitech LIGHTSPEED" },
    LogitechReceiver { pid: 0xc547, max_slots: 1, label: "Logitech LIGHTSPEED" },
    LogitechReceiver { pid: 0xc52b, max_slots: 6, label: "Logitech Unifying" },
    LogitechReceiver { pid: 0xc548, max_slots: 6, label: "Logitech Bolt" },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Compx(&'static CompxReceiver),
    Logitech(&'static LogitechReceiver),
    Mchose,
    Xbox,
}

impl Target {
    fn protocol_name(self) -> &'static str {
        match self {
            Self::Compx(_) => "compx",
            Self::Logitech(_) => "logitech-hidpp",
            Self::Mchose => "mchose",
            Self::Xbox => "xbox-hid",
        }
    }

    fn built_in_id(self) -> Option<&'static str> {
        match self {
            Self::Compx(rx) if rx.pid == 0xf517 => Some("zaopin"),
            Self::Compx(_) => None,
            Self::Logitech(rx) if rx.pid == 0xc53f => Some("logitech"),
            Self::Logitech(_) => None,
            Self::Mchose => Some("mchose"),
            Self::Xbox => Some("8bitdo"),
        }
    }
}

fn find_compx(vendor: u16, pid: u16) -> Option<&'static CompxReceiver> {
    COMPX_RECEIVERS.iter().find(|entry| entry.vid == vendor && entry.pid == pid)
}

fn find_logitech(vendor: u16, pid: u16) -> Option<&'static LogitechReceiver> {
    (vendor == 0x046d)
        .then(|| LOGITECH_RECEIVERS.iter().find(|entry| entry.pid == pid))
        .flatten()
}

fn target(info: &DeviceInfo) -> Option<Target> {
    let vendor = info.vendor_id();
    let pid = info.product_id();
    if let Some(rx) = find_compx(vendor, pid)
        && info.usage_page() == 0xff02
        && info.usage() == 2
    {
        Some(Target::Compx(rx))
    } else if vendor == 0x291d && pid == 0x385d && info.usage_page() == 0xff90 && info.usage() == 1 {
        Some(Target::Mchose)
    } else if let Some(rx) = find_logitech(vendor, pid)
        && info.usage_page() >= 0xff00
    {
        Some(Target::Logitech(rx))
    } else if matches!(info.bus_type(), BusType::Bluetooth)
        && ((vendor == 0x2dc8 && identify(info.product_string().unwrap_or_default()) == Some("8bitdo"))
            || (vendor == 0x045e && [0x02e0, 0x02fd, 0x0b13].contains(&pid)))
    {
        Some(Target::Xbox)
    } else {
        None
    }
}

fn failure_priority(state: State) -> u8 {
    match state {
        State::Missing => 0,
        State::Unavailable => 1,
        State::Offline => 2,
        State::PermissionDenied => 3,
        State::Stale | State::Ready => 4,
    }
}

fn identify_sysfs_uevent(uevent: &str) -> Option<&'static str> {
    if uevent.contains("0000291D:0000385D") {
        Some("mchose")
    } else if uevent.contains("00003554:0000F517") {
        Some("zaopin")
    } else if uevent.contains("0000046D:0000C53F") {
        Some("logitech")
    } else {
        identify(uevent)
    }
}

fn is_permission_denied(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}");
    text.to_lowercase().contains("permission denied") || text.contains("os error 13")
}

fn apply_error(row: &mut Device, error: anyhow::Error) {
    if error.is::<protocols::DeviceOffline>() {
        if failure_priority(State::Offline) >= failure_priority(row.state) {
            row.state = State::Offline;
            row.detail = error.to_string();
        }
        return;
    }
    let (next_state, next_detail) = if is_permission_denied(&error) {
        (
            State::PermissionDenied,
            "Install the udev rules from the README and reconnect the device".into(),
        )
    } else {
        (State::Unavailable, format!("{error:#}"))
    };
    if failure_priority(next_state) >= failure_priority(row.state) {
        row.state = next_state;
        row.detail = next_detail;
    }
}

fn normalize_name(name: &str) -> String {
    name.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

fn has_ready_matching_device(rows: &[Device], name: &str) -> bool {
    let target = normalize_name(name);
    if target.is_empty() {
        return false;
    }
    rows.iter().any(|row| {
        if row.state != State::Ready {
            return false;
        }
        let existing = normalize_name(&row.name);
        !existing.is_empty() && (existing == target || existing.contains(&target) || target.contains(&existing))
    })
}

fn upsert_auto_device<'a>(rows: &'a mut Vec<Device>, id: &str, name: &str) -> &'a mut Device {
    if let Some(index) = rows.iter().position(|row| row.id == id) {
        if !name.is_empty() {
            rows[index].name = name.into();
        }
        return &mut rows[index];
    }
    rows.push(Device::new(id, name, ""));
    rows.last_mut().expect("just inserted auto device")
}

pub fn scan(rows: &mut Vec<Device>, warnings: &mut Vec<String>) {
    let api = match HidApi::new() {
        Ok(a) => a,
        Err(e) => {
            warnings.push(format!("HID: {e}"));
            return;
        }
    };
    let mut attempted = HashSet::new();
    let mut probed_logitech_pids = HashSet::new();
    for info in api.device_list() {
        let Some(kind) = target(info) else { continue; };
        if !attempted.insert(info.path().to_bytes().to_vec()) {
            continue;
        }
        match kind {
            Target::Compx(rx) => {
                let result = info
                    .open_device(&api)
                    .map_err(anyhow::Error::from)
                    .and_then(|dev| protocols::compx(&dev));
                match result {
                    Ok(reply) => {
                        if protocols::is_zaopin_z2_max(info.product_id(), reply.cid, reply.mid) {
                            if let Some(row) = rows.iter_mut().find(|r| r.id == "zaopin")
                                && row.state != State::Ready
                            {
                                row.reading(
                                    reply.reading.percent,
                                    reply.reading.level,
                                    reply.reading.charging,
                                    reply.reading.approximate,
                                    "USB HID · Compx",
                                );
                            }
                        } else {
                            let auto_id = format!(
                                "auto-compx-{:04x}-{:04x}-{:02x}-{:02x}",
                                info.vendor_id(),
                                info.product_id(),
                                reply.cid,
                                reply.mid
                            );
                            let name = protocols::compx_model_name(reply.cid, reply.mid)
                                .map(str::to_owned)
                                .or_else(|| {
                                    let prod = info.product_string().unwrap_or_default().trim();
                                    (!prod.is_empty()).then(|| prod.to_owned())
                                })
                                .unwrap_or_else(|| rx.label.to_owned());
                            let row = upsert_auto_device(rows, &auto_id, &name);
                            if row.state != State::Ready {
                                row.reading(
                                    reply.reading.percent,
                                    reply.reading.level,
                                    reply.reading.charging,
                                    reply.reading.approximate,
                                    "USB HID · Compx",
                                );
                            }
                        }
                    }
                    Err(error) => {
                        if rx.pid == 0xf517 {
                            if let Some(row) = rows.iter_mut().find(|r| r.id == "zaopin")
                                && row.state != State::Ready
                            {
                                apply_error(row, error);
                            }
                        } else if is_permission_denied(&error) {
                            let auto_id = format!("auto-compx-{:04x}-{:04x}", rx.vid, rx.pid);
                            let name = info
                                .product_string()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or(rx.label)
                                .to_owned();
                            let row = upsert_auto_device(rows, &auto_id, &name);
                            if row.state != State::Ready {
                                apply_error(row, error);
                            }
                        }
                    }
                }
            }
            Target::Logitech(rx) => {
                let is_g304_rx = rx.pid == 0xc53f;
                if is_g304_rx && rows.iter().any(|r| r.id == "logitech" && r.state == State::Ready) {
                    continue;
                }
                if !is_g304_rx && probed_logitech_pids.contains(&rx.pid) {
                    continue;
                }
                let dev = match info.open_device(&api) {
                    Ok(dev) => dev,
                    Err(error) => {
                        let err: anyhow::Error = error.into();
                        if is_g304_rx {
                            if let Some(row) = rows.iter_mut().find(|r| r.id == "logitech")
                                && row.state != State::Ready
                            {
                                apply_error(row, err);
                            }
                        } else if is_permission_denied(&err)
                            && !rows.iter().any(|r| {
                                r.state == State::Ready && r.name.to_ascii_lowercase().contains("logitech")
                            })
                        {
                            let auto_id = format!("auto-logitech-{:04x}", rx.pid);
                            let row = upsert_auto_device(rows, &auto_id, rx.label);
                            if row.state != State::Ready {
                                apply_error(row, err);
                            }
                        }
                        continue;
                    }
                };
                let mut saw_hidpp_reply = false;
                for slot in 1..=rx.max_slots {
                    let query_name = !is_g304_rx || rx.max_slots > 1;
                    match protocols::logitech_slot(&dev, slot, query_name) {
                        Ok(slot_reading) => {
                            saw_hidpp_reply = true;
                            let resolved_name = slot_reading
                                .name
                                .unwrap_or_else(|| format!("{} #{slot}", rx.label));
                            if is_g304_rx && slot == 1 {
                                if let Some(row) = rows.iter_mut().find(|r| r.id == "logitech")
                                    && row.state != State::Ready
                                {
                                    row.reading(
                                        slot_reading.reading.percent,
                                        slot_reading.reading.level,
                                        slot_reading.reading.charging,
                                        slot_reading.reading.approximate,
                                        "USB HID · HID++",
                                    );
                                }
                            } else if let Some(known_id) = identify(&resolved_name) {
                                if let Some(row) = rows.iter_mut().find(|r| r.id == known_id)
                                    && row.state != State::Ready
                                {
                                    row.reading(
                                        slot_reading.reading.percent,
                                        slot_reading.reading.level,
                                        slot_reading.reading.charging,
                                        slot_reading.reading.approximate,
                                        "USB HID · HID++",
                                    );
                                }
                            } else if !has_ready_matching_device(rows, &resolved_name) {
                                // Skip if Linux hid-logitech-hidpp already exposed this device via sysfs/UPower.
                                let auto_id = format!("auto-logitech-{:04x}-slot{slot}", rx.pid);
                                let row = upsert_auto_device(rows, &auto_id, &resolved_name);
                                if row.state != State::Ready {
                                    row.reading(
                                        slot_reading.reading.percent,
                                        slot_reading.reading.level,
                                        slot_reading.reading.charging,
                                        slot_reading.reading.approximate,
                                        "USB HID · HID++",
                                    );
                                }
                            }
                        }
                        Err(error) => {
                            if error.is::<protocols::DeviceOffline>() {
                                saw_hidpp_reply = true;
                            }
                            if is_g304_rx
                                && slot == 1
                                && let Some(row) = rows.iter_mut().find(|r| r.id == "logitech")
                                && row.state != State::Ready
                            {
                                apply_error(row, error);
                            }
                        }
                    }
                }
                if saw_hidpp_reply {
                    probed_logitech_pids.insert(rx.pid);
                }
            }
            Target::Mchose | Target::Xbox => {
                let id = kind.built_in_id().expect("mchose/xbox have built-in IDs");
                let Some(row) = rows.iter_mut().find(|r| r.id == id) else { continue; };
                if row.state == State::Ready {
                    continue;
                }
                let result = info.open_device(&api).map_err(anyhow::Error::from).and_then(|dev| {
                    match kind {
                        Target::Mchose => protocols::mchose(&dev),
                        Target::Xbox => protocols::xbox(&dev),
                        _ => unreachable!(),
                    }
                });
                match result {
                    Ok(r) => row.reading(
                        r.percent,
                        r.level,
                        r.charging,
                        r.approximate,
                        if kind == Target::Mchose {
                            "USB HID · MCHOSE"
                        } else {
                            "Bluetooth HID · XInput"
                        },
                    ),
                    Err(error) => apply_error(row, error),
                }
            }
        }
    }
    // Sysfs can still identify connected receivers when /dev is hidden by a sandbox.
    if let Ok(entries) = fs::read_dir("/sys/class/hidraw") {
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(uevent) = fs::read_to_string(path.join("device/uevent")) else { continue; };
            if let Some(row) = identify_sysfs_uevent(&uevent).and_then(|id| rows.iter_mut().find(|r| r.id == id))
                && row.state == State::Missing
            {
                row.state = State::Unavailable;
                row.detail =
                    "Receiver detected, but its HID interface is inaccessible. Check permissions and sandbox restrictions"
                        .into();
            }
        }
    }
}

fn access_status(path: &Path) -> &'static str {
    if !path.exists() {
        return "missing";
    }
    match fs::OpenOptions::new().read(true).open(path) {
        Ok(_) => "ok",
        Err(error) if error.kind() == ErrorKind::PermissionDenied => "permission_denied",
        Err(_) => "unavailable",
    }
}

#[derive(Serialize)]
struct Interface {
    path: String,
    vendor_id: String,
    product_id: String,
    product: String,
    interface: i32,
    usage_page: String,
    usage: String,
    bus: String,
    provider: Option<String>,
    protocol: Option<String>,
    node_exists: bool,
    udev_access: &'static str,
}

/// Does not include serial numbers or Bluetooth MAC addresses.
pub fn inventory() -> serde_json::Value {
    let mut interfaces = Vec::new();
    let mut errors = Vec::new();
    match HidApi::new() {
        Ok(api) => {
            for i in api.device_list() {
                let raw_path = i.path().to_string_lossy();
                let node_path = Path::new(raw_path.as_ref());
                // hidraw paths are safe; avoid emitting other transports' identifiers.
                let path = if raw_path.starts_with("/dev/hidraw") {
                    raw_path.to_string()
                } else {
                    "[hidden]".into()
                };
                let matched = target(i);
                interfaces.push(Interface {
                    node_exists: node_path.exists(),
                    udev_access: access_status(node_path),
                    path,
                    vendor_id: format!("{:04x}", i.vendor_id()),
                    product_id: format!("{:04x}", i.product_id()),
                    product: i.product_string().unwrap_or_default().into(),
                    interface: i.interface_number(),
                    usage_page: format!("{:04x}", i.usage_page()),
                    usage: format!("{:04x}", i.usage()),
                    bus: format!("{:?}", i.bus_type()),
                    provider: matched.and_then(Target::built_in_id).map(String::from),
                    protocol: matched.map(|t| t.protocol_name().to_owned()),
                });
            }
        }
        Err(e) => errors.push(e.to_string()),
    }
    let sysfs: Vec<_> = fs::read_dir("/sys/class/hidraw")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let uevent = fs::read_to_string(e.path().join("device/uevent")).ok()?;
            let public: Vec<_> = uevent
                .lines()
                .filter(|s| s.starts_with("HID_ID=") || s.starts_with("HID_NAME="))
                .collect();
            Some(serde_json::json!({"node": e.file_name().to_string_lossy(), "device": public}))
        })
        .collect();

    let issue_summary = build_issue_summary(&interfaces);
    serde_json::json!({
        "issue_summary": issue_summary,
        "hid_interfaces": interfaces,
        "sysfs_devices": sysfs,
        "errors": errors,
    })
}

fn build_issue_summary(interfaces: &[Interface]) -> String {
    let mut lines = vec![format!("Battery Life v{}", env!("CARGO_PKG_VERSION"))];
    let matched: Vec<&Interface> = interfaces.iter().filter(|i| i.protocol.is_some()).collect();
    if matched.is_empty() {
        lines.push("Matched HID interfaces: none".into());
    } else {
        lines.push("Matched HID interfaces:".into());
        for iface in matched {
            lines.push(format!(
                "- {}:{} usage {}:{} protocol={} access={} ({})",
                iface.vendor_id,
                iface.product_id,
                iface.usage_page,
                iface.usage,
                iface.protocol.as_deref().unwrap_or("none"),
                iface.udev_access,
                if iface.product.is_empty() { iface.bus.as_str() } else { iface.product.as_str() },
            ));
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sysfs_fallback_recognizes_built_in_receivers_without_mislabeling_other_compx() {
        assert_eq!(identify_sysfs_uevent("HID_ID=0003:00003554:0000F517\nHID_NAME=2.4G Receiver"), Some("zaopin"));
        assert_eq!(identify_sysfs_uevent("HID_ID=0003:00003554:0000F527\nHID_NAME=2.4G Receiver"), None);
        assert_eq!(identify_sysfs_uevent("HID_ID=0003:0000046D:0000C53F\nHID_NAME=USB Receiver"), Some("logitech"));
        assert_eq!(identify_sysfs_uevent("HID_ID=0003:0000291D:0000385D\nHID_NAME=Headset"), Some("mchose"));
    }

    #[test]
    fn apply_error_respects_priority_and_detects_permission_denied() {
        let mut dev = Device::new("zaopin", "ZAOPIN Z2 Max", "");
        apply_error(&mut dev, anyhow::anyhow!("temporary timeout"));
        assert_eq!(dev.state, State::Unavailable);

        apply_error(&mut dev, anyhow::anyhow!("Permission denied (os error 13)"));
        assert_eq!(dev.state, State::PermissionDenied);

        // Lower-priority unavailable error must not overwrite PermissionDenied.
        apply_error(&mut dev, anyhow::anyhow!("another timeout"));
        assert_eq!(dev.state, State::PermissionDenied);

        // Ready state is never downgraded by errors.
        dev.reading(Some(80), None, Some(false), false, "USB HID");
        apply_error(&mut dev, anyhow::anyhow!("Permission denied (os error 13)"));
        assert_eq!(dev.state, State::Ready);
    }

    #[test]
    fn udev_rules_cover_every_supported_usb_receiver() {
        let rules = include_str!("../packaging/70-battery-life.rules");
        for rx in COMPX_RECEIVERS {
            let expected = format!(
                "ATTRS{{idVendor}}==\"{:04x}\", ATTRS{{idProduct}}==\"{:04x}\"",
                rx.vid, rx.pid
            );
            assert!(rules.contains(&expected), "missing udev rule for Compx {expected}");
        }
        for rx in LOGITECH_RECEIVERS {
            let expected = format!(
                "ATTRS{{idVendor}}==\"046d\", ATTRS{{idProduct}}==\"{:04x}\"",
                rx.pid
            );
            assert!(rules.contains(&expected), "missing udev rule for Logitech {expected}");
        }
        assert!(rules.contains("ATTRS{idVendor}==\"291d\", ATTRS{idProduct}==\"385d\""));
    }

    #[test]
    fn ready_device_deduplication_matches_normalized_names() {
        let mut mouse = Device::new("auto-upower-1", "Logitech MX Master 3S", "");
        mouse.reading(Some(85), None, Some(false), false, "UPower");
        assert!(has_ready_matching_device(&[mouse.clone()], "MX Master 3S"));
        assert!(!has_ready_matching_device(&[mouse], "MX Keys"));
    }
}
