use crate::{
    model::{Device, State, identify},
    protocols::{self, Reading},
};
use hidapi::{BusType, DeviceInfo, HidApi, HidDevice};
use serde::Serialize;
use std::{collections::HashSet, fs, path::Path};

const COMPX_PIDS: [u16; 6] = [0xf517, 0xf524, 0xf50d, 0xf527, 0xf526, 0xf50f];

fn target(info: &DeviceInfo) -> Option<&'static str> {
    let vendor = info.vendor_id();
    let pid = info.product_id();
    if vendor == 0x3554 && COMPX_PIDS.contains(&pid) && info.usage_page() == 0xff02 && info.usage() == 2 {
        Some("zaopin")
    } else if vendor == 0x291d && pid == 0x385d && info.usage_page() == 0xff90 && info.usage() == 1 {
        Some("mchose")
    } else if vendor == 0x046d && pid == 0xc53f && info.usage_page() >= 0xff00 {
        Some("logitech")
    } else if matches!(info.bus_type(), BusType::Bluetooth)
        && ((vendor == 0x2dc8 && identify(info.product_string().unwrap_or_default()) == Some("8bitdo"))
            || (vendor == 0x045e && [0x02e0, 0x02fd, 0x0b13].contains(&pid)))
    {
        Some("8bitdo")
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
    } else if COMPX_PIDS
        .iter()
        .any(|pid| uevent.contains(&format!("00003554:0000{pid:04X}")))
    {
        Some("zaopin")
    } else if uevent.contains("0000046D:0000C53F") {
        Some("logitech")
    } else {
        identify(uevent)
    }
}

pub fn scan(rows: &mut [Device], warnings: &mut Vec<String>) {
    let api = match HidApi::new() {
        Ok(a) => a,
        Err(e) => {
            warnings.push(format!("HID: {e}"));
            return;
        }
    };
    let mut attempted = HashSet::new();
    for info in api.device_list() {
        let Some(id) = target(info) else { continue; };
        let Some(row) = rows.iter_mut().find(|r| r.id == id) else { continue; };
        if row.state == State::Ready || !attempted.insert(info.path().to_bytes().to_vec()) {
            continue;
        }
        let result = info
            .open_device(&api)
            .map_err(anyhow::Error::from)
            .and_then(|dev| query(&dev, id, info.product_id()));
        match result {
            Ok(r) => row.reading(
                r.percent,
                r.level,
                r.charging,
                r.approximate,
                match id {
                    "zaopin" => "USB HID · Compx",
                    "mchose" => "USB HID · MCHOSE",
                    "logitech" => "USB HID · HID++",
                    _ => "Bluetooth HID · XInput",
                },
            ),
            Err(e) if e.is::<protocols::DeviceOffline>() => {
                if failure_priority(State::Offline) >= failure_priority(row.state) {
                    row.state = State::Offline;
                    row.detail = e.to_string();
                }
            }
            Err(e) => {
                let text = format!("{e:#}");
                let (next_state, next_detail) =
                    if text.to_lowercase().contains("permission denied") || text.contains("os error 13") {
                        (
                            State::PermissionDenied,
                            "Install the udev rules from the README and reconnect the device".into(),
                        )
                    } else {
                        (State::Unavailable, text)
                    };
                if failure_priority(next_state) >= failure_priority(row.state) {
                    row.state = next_state;
                    row.detail = next_detail;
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

fn query(dev: &HidDevice, id: &str, product_id: u16) -> anyhow::Result<Reading> {
    match id {
        "zaopin" => protocols::zaopin(dev, product_id),
        "mchose" => protocols::mchose(dev),
        "logitech" => protocols::logitech(dev),
        "8bitdo" => protocols::xbox(dev),
        _ => anyhow::bail!("Protocol not implemented"),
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
    node_exists: bool,
}

/// Does not include serial numbers or Bluetooth MAC addresses.
pub fn inventory() -> serde_json::Value {
    let mut interfaces = Vec::new();
    let mut errors = Vec::new();
    match HidApi::new() {
        Ok(api) => {
            for i in api.device_list() {
                let raw_path = i.path().to_string_lossy();
                // hidraw paths are safe; avoid emitting other transports' identifiers.
                let path = if raw_path.starts_with("/dev/hidraw") {
                    raw_path.to_string()
                } else {
                    "[hidden]".into()
                };
                interfaces.push(Interface {
                    node_exists: Path::new(raw_path.as_ref()).exists(),
                    path,
                    vendor_id: format!("{:04x}", i.vendor_id()),
                    product_id: format!("{:04x}", i.product_id()),
                    product: i.product_string().unwrap_or_default().into(),
                    interface: i.interface_number(),
                    usage_page: format!("{:04x}", i.usage_page()),
                    usage: format!("{:04x}", i.usage()),
                    bus: format!("{:?}", i.bus_type()),
                    provider: target(i).map(String::from),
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
    serde_json::json!({"hid_interfaces": interfaces, "sysfs_devices": sysfs, "errors": errors})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sysfs_fallback_recognizes_all_compx_and_logitech_receivers() {
        assert_eq!(identify_sysfs_uevent("HID_ID=0003:00003554:0000F527\nHID_NAME=2.4G Receiver"), Some("zaopin"));
        assert_eq!(identify_sysfs_uevent("HID_ID=0003:0000046D:0000C53F\nHID_NAME=USB Receiver"), Some("logitech"));
        assert_eq!(identify_sysfs_uevent("HID_ID=0003:0000291D:0000385D\nHID_NAME=Headset"), Some("mchose"));
    }
}
