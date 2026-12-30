use crate::{
    model::{Device, State, identify},
    protocols,
    system::{detected_id, find_bluetooth_id},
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
    CompxReceiver {
        vid: 0x3554,
        pid: 0xf517,
        label: "ZAOPIN 8K Receiver",
    },
    CompxReceiver {
        vid: 0x3554,
        pid: 0xf524,
        label: "Compx 2.4 GHz Receiver",
    },
    CompxReceiver {
        vid: 0x3554,
        pid: 0xf50d,
        label: "Compx 2.4 GHz Receiver",
    },
    CompxReceiver {
        vid: 0x3554,
        pid: 0xf527,
        label: "Compx 8K Receiver",
    },
    CompxReceiver {
        vid: 0x3554,
        pid: 0xf526,
        label: "Compx Wired Mouse",
    },
    CompxReceiver {
        vid: 0x3554,
        pid: 0xf50f,
        label: "Compx Wired Mouse",
    },
    CompxReceiver {
        vid: 0x3554,
        pid: 0xf511,
        label: "Compx Dual-Mode Mouse",
    },
    CompxReceiver {
        vid: 0x3554,
        pid: 0xf5d5,
        label: "Compx 1K Receiver",
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogitechReceiver {
    pub pid: u16,
    pub max_slots: u8,
    pub label: &'static str,
}

/// Verified Logitech LIGHTSPEED, Unifying, and Bolt receivers (Solaar device table).
pub const LOGITECH_RECEIVERS: &[LogitechReceiver] = &[
    LogitechReceiver {
        pid: 0xc53f,
        max_slots: 1,
        label: "Logitech LIGHTSPEED",
    },
    LogitechReceiver {
        pid: 0xc539,
        max_slots: 1,
        label: "Logitech LIGHTSPEED",
    },
    LogitechReceiver {
        pid: 0xc547,
        max_slots: 1,
        label: "Logitech LIGHTSPEED",
    },
    LogitechReceiver {
        pid: 0xc52b,
        max_slots: 6,
        label: "Logitech Unifying",
    },
    LogitechReceiver {
        pid: 0xc548,
        max_slots: 6,
        label: "Logitech Bolt",
    },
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
            Self::Xbox => None,
        }
    }
}

fn find_compx(vendor: u16, pid: u16) -> Option<&'static CompxReceiver> {
    COMPX_RECEIVERS
        .iter()
        .find(|entry| entry.vid == vendor && entry.pid == pid)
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
    } else if vendor == 0x291d && pid == 0x385d && info.usage_page() == 0xff90 && info.usage() == 1
    {
        Some(Target::Mchose)
    } else if let Some(rx) = find_logitech(vendor, pid)
        && info.usage_page() >= 0xff00
    {
        Some(Target::Logitech(rx))
    } else if matches!(info.bus_type(), BusType::Bluetooth)
        && ((vendor == 0x2dc8
            && identify(info.product_string().unwrap_or_default()) == Some("8bitdo"))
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

fn same_model(left: &str, right: &str) -> bool {
    let a = normalize_name(left);
    let b = normalize_name(right);
    let a = a.strip_prefix("logitech").unwrap_or(&a);
    let b = b.strip_prefix("logitech").unwrap_or(&b);
    !a.is_empty() && a == b
}

pub(crate) fn usb_receiver_key(path: &Path) -> Option<String> {
    let resolved = path.canonicalize().ok()?;
    let usb = resolved
        .ancestors()
        .find(|p| p.join("idVendor").is_file() && p.join("idProduct").is_file())?;
    // Multiple hidraw interfaces share this USB parent. Without a serial, use its port.
    let serial = fs::read_to_string(usb.join("serial")).unwrap_or_default();
    let serial = serial.trim();
    let identity = if serial.trim_matches('0').is_empty() {
        usb.to_str()?
    } else {
        serial
    };
    let vendor = fs::read_to_string(usb.join("idVendor")).ok()?;
    let product = fs::read_to_string(usb.join("idProduct")).ok()?;
    Some(detected_id(
        "usb",
        &format!("{}:{}:{identity}", vendor.trim(), product.trim()),
    ))
}

fn receiver_key(info: &DeviceInfo) -> String {
    let path = info.path().to_string_lossy();
    if matches!(info.bus_type(), BusType::Bluetooth) {
        return detected_id(
            "hid",
            info.serial_number()
                .filter(|s| !s.is_empty())
                .unwrap_or(&path),
        );
    }
    Path::new(path.as_ref())
        .file_name()
        .and_then(|node| usb_receiver_key(&Path::new("/sys/class/hidraw").join(node)))
        .unwrap_or_else(|| {
            detected_id(
                "hid",
                info.serial_number()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&path),
            )
        })
}

pub(crate) fn slot_id(receiver: &str, pid: u16, slot: u8) -> String {
    format!("{receiver}-{pid:04x}-slot{slot}")
}

fn claim_system_reading(
    rows: &[Device],
    claimed: &mut HashSet<String>,
    receiver: &str,
    name: &str,
) -> bool {
    // Each system reading can account for only one HID slot.
    rows.iter().any(|row| {
        row.state == State::Ready
            && !row.id.starts_with("auto-bluetooth-")
            && matches!(row.source.as_str(), "Linux power_supply" | "UPower")
            && row.receiver.as_deref().is_none_or(|key| key == receiver)
            && same_model(&row.name, name)
            && claimed.insert(row.id.clone())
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
    let mut claimed = HashSet::new();
    let mut probed_logitech = HashSet::new();
    for info in api.device_list() {
        let Some(kind) = target(info) else {
            continue;
        };
        if !attempted.insert(info.path().to_bytes().to_vec()) {
            continue;
        }
        let receiver = receiver_key(info);
        match kind {
            Target::Compx(rx) => {
                if rows
                    .iter()
                    .any(|r| r.receiver.as_ref() == Some(&receiver) && r.state == State::Ready)
                {
                    continue;
                }
                let id = format!("{receiver}-compx-{:04x}", rx.pid);
                let result = info
                    .open_device(&api)
                    .map_err(anyhow::Error::from)
                    .and_then(|dev| protocols::compx(&dev));
                match result {
                    Ok(reply) => {
                        let z2 = protocols::is_zaopin_z2_max(rx.pid, reply.cid, reply.mid);
                        let name = if z2 {
                            "ZAOPIN Z2 Max"
                        } else {
                            protocols::compx_model_name(reply.cid, reply.mid)
                                .or_else(|| {
                                    info.product_string()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                })
                                .unwrap_or(rx.label)
                        };
                        if claim_system_reading(rows, &mut claimed, &receiver, name) {
                            continue;
                        }
                        let row = upsert_auto_device(rows, &id, name);
                        row.legacy_id = Some(if z2 {
                            "zaopin".into()
                        } else {
                            format!(
                                "auto-compx-{:04x}-{:04x}-{:02x}-{:02x}",
                                rx.vid, rx.pid, reply.cid, reply.mid
                            )
                        });
                        let r = reply.reading;
                        row.reading(
                            r.percent,
                            r.level,
                            r.charging,
                            r.approximate,
                            "USB HID · Compx",
                        );
                    }
                    Err(error) if rx.pid == 0xf517 || is_permission_denied(&error) => {
                        let name = if rx.pid == 0xf517 {
                            "ZAOPIN Z2 Max"
                        } else {
                            rx.label
                        };
                        let row = upsert_auto_device(rows, &id, name);
                        row.legacy_id = kind.built_in_id().map(str::to_owned);
                        apply_error(row, error);
                    }
                    Err(_) => {}
                }
            }
            Target::Logitech(rx) => {
                let is_g304 = rx.pid == 0xc53f;
                if probed_logitech.contains(&receiver)
                    || (is_g304
                        && rows.iter().any(|r| {
                            r.state == State::Ready
                                && r.legacy_id.as_deref() == Some("logitech")
                                && r.receiver.as_deref() == Some(&receiver)
                        }))
                {
                    continue;
                }
                let dev = match info.open_device(&api) {
                    Ok(dev) => dev,
                    Err(error) => {
                        let err = anyhow::Error::from(error);
                        if is_g304
                            || (is_permission_denied(&err)
                                && !rows.iter().any(|r| {
                                    r.state == State::Ready
                                        && r.receiver.as_deref() == Some(&receiver)
                                }))
                        {
                            let name = if is_g304 { "Logitech G304" } else { rx.label };
                            let id = slot_id(&receiver, rx.pid, u8::from(is_g304));
                            let row = upsert_auto_device(rows, &id, name);
                            row.legacy_id = kind.built_in_id().map(str::to_owned);
                            apply_error(row, err);
                        }
                        continue;
                    }
                };
                for slot in 1..=rx.max_slots {
                    let id = slot_id(&receiver, rx.pid, slot);
                    match protocols::logitech_slot(&dev, slot, !is_g304) {
                        Ok(reply) => {
                            probed_logitech.insert(receiver.clone());
                            let name = reply.name.unwrap_or_else(|| {
                                if is_g304 {
                                    "Logitech G304".into()
                                } else {
                                    format!("{} #{slot}", rx.label)
                                }
                            });
                            if claim_system_reading(rows, &mut claimed, &receiver, &name) {
                                continue;
                            }
                            let row = upsert_auto_device(rows, &id, &name);
                            row.receiver = Some(receiver.clone());
                            row.legacy_id =
                                Some(identify(&name).map(str::to_owned).unwrap_or_else(|| {
                                    format!("auto-logitech-{:04x}-slot{slot}", rx.pid)
                                }));
                            let r = reply.reading;
                            row.reading(
                                r.percent,
                                r.level,
                                r.charging,
                                r.approximate,
                                "USB HID · HID++",
                            );
                        }
                        Err(error) => {
                            if error.is::<protocols::DeviceOffline>() {
                                probed_logitech.insert(receiver.clone());
                            }
                            if is_g304 {
                                let row = upsert_auto_device(rows, &id, "Logitech G304");
                                row.legacy_id = Some("logitech".into());
                                apply_error(row, error);
                            }
                        }
                    }
                }
            }
            Target::Mchose | Target::Xbox => {
                let (id, name, legacy) = if kind == Target::Xbox {
                    let id = info
                        .serial_number()
                        .and_then(find_bluetooth_id)
                        .unwrap_or(receiver);
                    let name = info
                        .product_string()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("Xbox controller");
                    (id, name, identify(name))
                } else {
                    if claim_system_reading(rows, &mut claimed, &receiver, "MCHOSE V9 PRO") {
                        continue;
                    }
                    (
                        format!("{receiver}-mchose"),
                        "MCHOSE V9 PRO",
                        Some("mchose"),
                    )
                };
                if rows.iter().any(|d| d.id == id && d.state == State::Ready) {
                    continue;
                }
                let row = upsert_auto_device(rows, &id, name);
                row.legacy_id = legacy.map(str::to_owned);
                let result = info
                    .open_device(&api)
                    .map_err(anyhow::Error::from)
                    .and_then(|dev| match kind {
                        Target::Mchose => protocols::mchose(&dev),
                        Target::Xbox => protocols::xbox(&dev),
                        _ => unreachable!(),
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
            let Ok(uevent) = fs::read_to_string(path.join("device/uevent")) else {
                continue;
            };
            if let Some(id) = identify_sysfs_uevent(&uevent)
                && !rows.iter().any(|r| {
                    r.legacy_id.as_deref() == Some(id)
                        || identify(&r.name) == Some(id) && r.state != State::Missing
                })
                && let Some(row) = rows.iter_mut().find(|r| r.id == id)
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

fn access_status(path: &Path, needs_write: bool) -> &'static str {
    if !path.exists() {
        return "missing";
    }
    match fs::OpenOptions::new()
        .read(true)
        .write(needs_write)
        .open(path)
    {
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
                    udev_access: access_status(node_path, matched.is_some()),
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
                if iface.product.is_empty() {
                    iface.bus.as_str()
                } else {
                    iface.product.as_str()
                },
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
        assert_eq!(
            identify_sysfs_uevent("HID_ID=0003:00003554:0000F517\nHID_NAME=2.4G Receiver"),
            Some("zaopin")
        );
        assert_eq!(
            identify_sysfs_uevent("HID_ID=0003:00003554:0000F527\nHID_NAME=2.4G Receiver"),
            None
        );
        assert_eq!(
            identify_sysfs_uevent("HID_ID=0003:0000046D:0000C53F\nHID_NAME=USB Receiver"),
            Some("logitech")
        );
        assert_eq!(
            identify_sysfs_uevent("HID_ID=0003:0000291D:0000385D\nHID_NAME=Headset"),
            Some("mchose")
        );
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
            assert!(
                rules.contains(&expected),
                "missing udev rule for Compx {expected}"
            );
        }
        for rx in LOGITECH_RECEIVERS {
            let expected = format!(
                "ATTRS{{idVendor}}==\"046d\", ATTRS{{idProduct}}==\"{:04x}\"",
                rx.pid
            );
            assert!(
                rules.contains(&expected),
                "missing udev rule for Logitech {expected}"
            );
        }
        assert!(rules.contains("ATTRS{idVendor}==\"291d\", ATTRS{idProduct}==\"385d\""));
    }

    #[test]
    fn receiver_identity_is_shared_by_interfaces_but_not_ports() -> anyhow::Result<()> {
        let dir = std::env::temp_dir().join(format!("receiver-test-{}", std::process::id()));
        for port in ["one", "two"] {
            let parent = dir.join(port);
            fs::create_dir_all(parent.join("if1"))?;
            fs::create_dir_all(parent.join("if2"))?;
            fs::write(parent.join("idVendor"), "046d")?;
            fs::write(parent.join("idProduct"), "c548")?;
        }
        let first = usb_receiver_key(&dir.join("one/if1")).unwrap();
        assert_eq!(first, usb_receiver_key(&dir.join("one/if2")).unwrap());
        assert_ne!(first, usb_receiver_key(&dir.join("two/if1")).unwrap());
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn access_check_includes_write_for_supported_devices() -> anyhow::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let file = std::env::temp_dir().join(format!("hid-access-test-{}", std::process::id()));
        fs::write(&file, "")?;
        assert_eq!(access_status(&file, true), "ok");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o400))?;
        assert_eq!(access_status(&file, false), "ok");
        if fs::OpenOptions::new().write(true).open(&file).is_err() {
            assert_eq!(access_status(&file, true), "permission_denied");
        }
        fs::remove_file(file)?;
        Ok(())
    }

    #[test]
    fn ready_device_deduplication_matches_normalized_names() {
        let mut mouse = Device::new("auto-upower-1", "Logitech MX Master 3S", "");
        mouse.reading(Some(85), None, Some(false), false, "UPower");
        let mut claimed = HashSet::new();
        let rows = [mouse];
        assert!(!claim_system_reading(
            &rows,
            &mut claimed,
            "rx1",
            "MX Master 3"
        ));
        assert!(!claim_system_reading(&rows, &mut claimed, "rx1", "MX Keys"));
        assert!(claim_system_reading(
            &rows,
            &mut claimed,
            "rx1",
            "MX Master 3S"
        ));
        assert!(!claim_system_reading(
            &rows,
            &mut claimed,
            "rx2",
            "MX Master 3S"
        ));
        assert_ne!(slot_id("rx1", 0xc548, 1), slot_id("rx2", 0xc548, 1));
    }
}
