//! Read-only query formats. Protocol references and limitations: docs/PROTOCOLS.md.
//! No settings, pairing, firmware, EQ or memory writes are implemented.
use anyhow::{Context, Result, bail};
use hidapi::HidDevice;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    pub percent: Option<u8>,
    pub level: Option<String>,
    pub charging: Option<bool>,
    pub approximate: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompxReading {
    pub reading: Reading,
    pub cid: u8,
    pub mid: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HidppSlotReading {
    pub reading: Reading,
    pub name: Option<String>,
}

pub fn compx_model_name(cid: u8, mid: u8) -> Option<&'static str> {
    match (cid, mid) {
        (7, 1) => Some("ZAOPIN Z1 Pro"),
        (7, 2 | 11) => Some("ZAOPIN Z2"),
        (7, 3) => Some("ZAOPIN Z2 Mini"),
        (7, 4) => Some("ZAOPIN Z1 Pro Max"),
        (7, 5) => Some("ZAOPIN Z2 Max"),
        (7, 6) => Some("ZAOPIN Z2 Mini Max"),
        (7, 9) => Some("ZAOPIN Z11"),
        _ => None,
    }
}

pub fn is_zaopin_z2_max(product_id: u16, cid: u8, mid: u8) -> bool {
    product_id == 0xf517 || (cid, mid) == (7, 5)
}

#[derive(Debug)]
pub struct DeviceOffline(&'static str);

impl std::fmt::Display for DeviceOffline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for DeviceOffline {}

pub fn compx_packet(command: u8) -> [u8; 17] {
    let mut p = [0; 17];
    p[0] = 8;
    p[1] = command;
    set_compx_checksum(&mut p);
    p
}

fn set_compx_checksum(p: &mut [u8; 17]) {
    p[16] = 0x55u8.wrapping_sub(
        p[..16]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_add(*byte)),
    );
}

fn compx_valid(p: &[u8], command: u8) -> bool {
    p.len() == 17
        && p[0] == 8
        && p[1] == command
        && p[2] == 0
        && p[5] <= 10
        && p.iter().fold(0u8, |s, b| s.wrapping_add(*b)) == 0x55
}

pub fn parse_compx(p: &[u8]) -> Option<Reading> {
    if !compx_valid(p, 4) || p[5] < 2 || p[6] > 100 {
        return None;
    }
    let charging = match p[7] {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    };
    Some(Reading {
        percent: Some(p[6]),
        level: None,
        charging,
        approximate: true,
    })
}

fn is_mchose_reply(report: &[u8]) -> bool {
    if report.len() < 4 || report[..2] != [0x55, 0x65] {
        return false;
    }
    // An echoed request has the same prefix as a status reply.
    !(report[2] == 1 && report[3..].iter().all(|byte| *byte == 0))
}

fn parse_mchose(report: &[u8]) -> Result<Reading> {
    if !is_mchose_reply(report) {
        bail!("MCHOSE reply has no battery status");
    }
    let (percent, status) = (report[2], report[3]);
    match status {
        0x02 if percent <= 100 => Ok(Reading {
            percent: Some(percent),
            level: None,
            charging: Some(false),
            approximate: true,
        }),
        // The reported level can freeze while the cable is plugged in.
        0x00 | 0x03 => Ok(Reading {
            percent: None,
            level: None,
            charging: Some(true),
            approximate: false,
        }),
        0x1a => Err(DeviceOffline("The receiver reports that the headset is off").into()),
        _ => bail!("Unknown MCHOSE battery reply (level {percent}, status {status:#04x})"),
    }
}

fn is_hidpp_offline(p: &[u8], slot: u8) -> bool {
    if p.len() < 6 || !matches!(p[0], 0x10 | 0x11) || p[1] != slot {
        return false;
    }
    // HID++ 1.0 errors (0x8f) and HID++ 2.0 errors (0xff) indicating an absent/sleeping slot.
    (p[2] == 0x8f && matches!(p[5], 0x05 | 0x08..=0x0a))
        || (p[2] == 0xff && matches!(p[5], 0x01 | 0x07 | 0x08 | 0x09))
}

pub fn parse_hidpp_slot(p: &[u8], slot: u8, feature: u8, software_id: u8) -> Option<Reading> {
    if p.len() < 7
        || !matches!(p[0], 0x10 | 0x11)
        || p[1] != slot
        || p[2] != feature
        || p[3] != software_id
        || p[4] > 100
    {
        return None;
    }
    let charging = match p[6] {
        1 | 2 | 4 => Some(true),
        0 | 3 => Some(false),
        _ => None,
    };
    // BATTERY_STATUS 0x1000 is coarse on AA-powered mice such as G304/G305.
    Some(Reading {
        percent: Some(p[4]),
        level: None,
        charging,
        approximate: true,
    })
}

#[cfg(test)]
pub fn parse_hidpp(p: &[u8], feature: u8, software_id: u8) -> Option<Reading> {
    parse_hidpp_slot(p, 1, feature, software_id)
}

pub fn parse_hidpp_unified_slot(
    p: &[u8],
    slot: u8,
    feature: u8,
    software_id: u8,
) -> Option<Reading> {
    if p.len() < 7
        || !matches!(p[0], 0x10 | 0x11)
        || p[1] != slot
        || p[2] != feature
        || p[3] != (0x10 | software_id)
    {
        return None;
    }
    let charging = match p[6] {
        1 | 2 => Some(true),
        0 | 3 => Some(false),
        _ => None,
    };
    if (1..=100).contains(&p[4]) {
        return Some(Reading {
            percent: Some(p[4]),
            level: None,
            charging,
            approximate: false,
        });
    }
    let level = if p[5] & 0x08 != 0 {
        Some("Full")
    } else if p[5] & 0x04 != 0 {
        Some("High")
    } else if p[5] & 0x02 != 0 {
        Some("Low")
    } else if p[5] & 0x01 != 0 {
        Some("Critical")
    } else {
        None
    }?;
    Some(Reading {
        percent: None,
        level: Some(level.into()),
        charging,
        approximate: true,
    })
}

#[cfg(test)]
pub fn parse_hidpp_unified(p: &[u8], feature: u8, software_id: u8) -> Option<Reading> {
    parse_hidpp_unified_slot(p, 1, feature, software_id)
}

pub fn parse_xbox_battery(p: &[u8]) -> Option<Reading> {
    if p.len() != 2 || p[0] != 4 || p[1] & !0x0f != 0 {
        return None;
    }
    let power_type = (p[1] >> 2) & 3;
    if power_type == 3 {
        return None;
    }
    let level = match p[1] & 3 {
        0 => "Critical",
        1 => "Low",
        2 => "Medium",
        _ => "High",
    };
    // Four levels are not four exact percentages. USB power does not prove charging.
    Some(Reading {
        percent: None,
        level: Some(level.into()),
        charging: None,
        approximate: true,
    })
}

fn response(dev: &HidDevice, budget: Duration, accept: impl Fn(&[u8]) -> bool) -> Result<Vec<u8>> {
    let until = Instant::now() + budget;
    let mut data = [0u8; 128];
    while Instant::now() < until {
        let remaining = until
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(150) as i32;
        let n = dev.read_timeout(&mut data, remaining.max(1))?;
        if n > 0 && accept(&data[..n]) {
            return Ok(data[..n].to_vec());
        }
    }
    bail!("No response: the device is off, asleep, or its protocol is unsupported")
}

fn write(dev: &HidDevice, data: &[u8]) -> Result<()> {
    let n = dev.write(data)?;
    if n != data.len() {
        bail!("Incomplete query write: {n}/{}", data.len());
    }
    Ok(())
}

pub fn compx(dev: &HidDevice) -> Result<CompxReading> {
    // Compx receivers share USB IDs across brands; handshake + checksum validate every reply.
    let mut identify = compx_packet(1);
    identify[5] = 8;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    identify[6..10].copy_from_slice(&nonce.to_le_bytes());
    set_compx_checksum(&mut identify);
    write(dev, &identify).context("Compx, identification query 0x01")?;
    let identity = response(dev, Duration::from_millis(600), |p| {
        compx_valid(p, 1) && p[5] >= 7
    })
    .context("Compx, identification reply 0x01")?;
    let (cid, mid) = (identity[10], identity[11]);
    // Per hrtz protocol docs, (0, 0) indicates a sleeping or unpaired Compx receiver.
    if (cid, mid) == (0, 0) {
        return Err(DeviceOffline("The mouse is asleep or disconnected from the receiver").into());
    }
    std::thread::sleep(Duration::from_millis(10));
    // Confirm the mouse is online so a receiver's cached value is not treated as fresh.
    write(dev, &compx_packet(3)).context("Compx, connection query 0x03")?;
    let online = response(dev, Duration::from_millis(600), |p| {
        compx_valid(p, 3) && p[5] >= 1
    })
    .with_context(|| format!("Compx, connection reply 0x03 (CID {cid}, MID {mid})"))?;
    if online[6] == 0 {
        return Err(DeviceOffline("The mouse is asleep or disconnected from the receiver").into());
    }
    std::thread::sleep(Duration::from_millis(10));
    write(dev, &compx_packet(4)).context("Compx, battery query 0x04")?;
    let p = response(dev, Duration::from_millis(600), |p| {
        parse_compx(p).is_some()
    })
    .with_context(|| format!("Compx, battery reply 0x04 (CID {cid}, MID {mid})"))?;
    Ok(CompxReading {
        reading: parse_compx(&p).unwrap(),
        cid,
        mid,
    })
}

pub fn mchose(dev: &HidDevice) -> Result<Reading> {
    let mut request = [0u8; 64];
    request[..3].copy_from_slice(&[0x55, 0x65, 1]);
    write(dev, &request)?;
    let reply = response(dev, Duration::from_millis(1000), is_mchose_reply)?;
    parse_mchose(&reply)
}

fn query_hidpp_feature(
    dev: &HidDevice,
    slot: u8,
    feature_id: [u8; 2],
    software_id: u8,
    timeout: Duration,
) -> Result<u8> {
    write(
        dev,
        &[0x10, slot, 0, software_id, feature_id[0], feature_id[1], 0],
    )?;
    let root = response(dev, timeout, |p| {
        is_hidpp_offline(p, slot)
            || (p.len() >= 7
                && matches!(p[0], 0x10 | 0x11)
                && p[1] == slot
                && p[2] == 0
                && p[3] == software_id)
    })?;
    if is_hidpp_offline(&root, slot) {
        return Err(DeviceOffline("The mouse is asleep or disconnected from the receiver").into());
    }
    Ok(root[4])
}

fn query_hidpp_device_name(dev: &HidDevice, slot: u8, software_id: u8) -> Option<String> {
    let feature_name = query_hidpp_feature(
        dev,
        slot,
        [0x00, 0x05],
        software_id,
        Duration::from_millis(300),
    )
    .ok()?;
    if feature_name == 0 {
        return None;
    }
    // Function 0x00: getDeviceNameCount -> byte 4 holds byte length of name.
    write(dev, &[0x10, slot, feature_name, software_id, 0, 0, 0]).ok()?;
    let count_reply = response(dev, Duration::from_millis(300), |p| {
        p.len() >= 5
            && matches!(p[0], 0x10 | 0x11)
            && p[1] == slot
            && p[2] == feature_name
            && p[3] == software_id
    })
    .ok()?;
    let total_len = usize::from(count_reply[4]).min(64);
    if total_len == 0 {
        return None;
    }
    let mut raw = Vec::with_capacity(total_len);
    while raw.len() < total_len {
        let offset = raw.len() as u8;
        // Function 0x10: getDeviceName(charIndex) -> returns UTF-8 bytes starting at byte 4.
        write(
            dev,
            &[0x10, slot, feature_name, 0x10 | software_id, offset, 0, 0],
        )
        .ok()?;
        let chunk = response(dev, Duration::from_millis(300), |p| {
            p.len() >= 7
                && matches!(p[0], 0x10 | 0x11)
                && p[1] == slot
                && p[2] == feature_name
                && p[3] == (0x10 | software_id)
        })
        .ok()?;
        let payload = &chunk[4..];
        let need = total_len - raw.len();
        let take = need.min(payload.len());
        if take == 0 {
            break;
        }
        raw.extend_from_slice(&payload[..take]);
    }
    let cleaned = String::from_utf8_lossy(&raw)
        .trim_matches(['\0', ' ', '\t'])
        .to_owned();
    (!cleaned.is_empty()).then_some(cleaned)
}

pub fn logitech_slot(dev: &HidDevice, slot: u8, query_name: bool) -> Result<HidppSlotReading> {
    const SOFTWARE: u8 = 0x0b;
    let probe_timeout = if slot == 1 {
        Duration::from_millis(700)
    } else {
        Duration::from_millis(250)
    };
    // Discover BATTERY_STATUS (0x1000) first; fall back to UNIFIED_BATTERY (0x1004).
    let feature_status = query_hidpp_feature(dev, slot, [0x10, 0x00], SOFTWARE, probe_timeout)?;
    let reading = if feature_status != 0 {
        write(dev, &[0x10, slot, feature_status, SOFTWARE, 0, 0, 0])?;
        let p = response(dev, Duration::from_millis(700), |p| {
            is_hidpp_offline(p, slot)
                || parse_hidpp_slot(p, slot, feature_status, SOFTWARE).is_some()
        })?;
        if is_hidpp_offline(&p, slot) {
            return Err(
                DeviceOffline("The mouse is asleep or disconnected from the receiver").into(),
            );
        }
        parse_hidpp_slot(&p, slot, feature_status, SOFTWARE).unwrap()
    } else {
        let feature_unified = query_hidpp_feature(
            dev,
            slot,
            [0x10, 0x04],
            SOFTWARE,
            Duration::from_millis(700),
        )?;
        if feature_unified == 0 {
            bail!("Mouse does not report HID++ battery feature");
        }
        write(
            dev,
            &[0x10, slot, feature_unified, 0x10 | SOFTWARE, 0, 0, 0],
        )?;
        let p = response(dev, Duration::from_millis(700), |p| {
            is_hidpp_offline(p, slot)
                || parse_hidpp_unified_slot(p, slot, feature_unified, SOFTWARE).is_some()
        })?;
        if is_hidpp_offline(&p, slot) {
            return Err(
                DeviceOffline("The mouse is asleep or disconnected from the receiver").into(),
            );
        }
        parse_hidpp_unified_slot(&p, slot, feature_unified, SOFTWARE).unwrap()
    };
    let name = if query_name {
        query_hidpp_device_name(dev, slot, SOFTWARE)
    } else {
        None
    };
    Ok(HidppSlotReading { reading, name })
}

/// Passive only: no mode-switching, vibration or controller setup commands.
pub fn xbox(dev: &HidDevice) -> Result<Reading> {
    let p = response(dev, Duration::from_millis(700), |p| {
        parse_xbox_battery(p).is_some()
    })?;
    Ok(parse_xbox_battery(&p).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compx_identifies_known_zaopin_models_and_8k_receiver() {
        assert!(is_zaopin_z2_max(0xf517, 7, 9));
        assert!(!is_zaopin_z2_max(0xf527, 7, 9));
        assert!(is_zaopin_z2_max(0xf527, 7, 5));
        assert_eq!(compx_model_name(7, 4), Some("ZAOPIN Z1 Pro Max"));
        assert_eq!(compx_model_name(7, 5), Some("ZAOPIN Z2 Max"));
        assert_eq!(compx_model_name(7, 9), Some("ZAOPIN Z11"));
        assert_eq!(compx_model_name(1, 2), None);
    }

    fn compx_reply() -> [u8; 17] {
        let mut p = compx_packet(4);
        p[5] = 4;
        p[6] = 76;
        p[7] = 1;
        set_compx_checksum(&mut p);
        p
    }

    #[test]
    fn compx_rejects_corruption_echoes_and_other_commands() {
        let p = compx_reply();
        assert_eq!(parse_compx(&p).unwrap().percent, Some(76));
        assert_eq!(parse_compx(&p).unwrap().charging, Some(true));
        for i in 0..17 {
            let mut bad = p;
            bad[i] ^= 1;
            assert!(parse_compx(&bad).is_none(), "corrupted byte {i}");
        }
        assert!(parse_compx(&compx_packet(4)).is_none());
        assert!(parse_compx(&p[..8]).is_none());
    }

    #[test]
    fn mchose_does_not_show_request_echo_as_one_percent() {
        let mut request = [0; 64];
        request[..3].copy_from_slice(&[0x55, 0x65, 1]);
        assert!(!is_mchose_reply(&request));
        assert!(!is_mchose_reply(&[0x55, 0x11, 80, 0]));
    }

    #[test]
    fn mchose_uses_the_reported_power_state() {
        let battery = parse_mchose(&[0x55, 0x65, 0x5a, 0x02]).unwrap();
        assert_eq!(battery.percent, Some(90));
        assert!(battery.approximate);
        for frame in [[0x55, 0x65, 0x32, 0x03], [0x55, 0x65, 0x5a, 0x00]] {
            let charging = parse_mchose(&frame).unwrap();
            assert_eq!(charging.charging, Some(true));
            assert_eq!(charging.percent, None);
        }
        let offline = parse_mchose(&[0x55, 0x65, 0, 0x1a]).unwrap_err();
        assert!(offline.is::<DeviceOffline>());
        assert!(parse_mchose(&[0x55, 0x65, 101, 0x02]).is_err());
    }

    #[test]
    fn hidpp_matches_feature_request_id_charging_and_offline_errors() {
        let p = [0x10, 1, 5, 0x0b, 90, 50, 0];
        let reading = parse_hidpp(&p, 5, 0x0b).unwrap();
        assert_eq!(reading.percent, Some(90));
        assert_eq!(reading.charging, Some(false));
        assert_eq!(
            parse_hidpp(&[0x10, 1, 5, 0x0b, 90, 50, 1], 5, 0x0b)
                .unwrap()
                .charging,
            Some(true)
        );
        assert!(parse_hidpp(&p, 6, 0x0b).is_none());
        assert!(parse_hidpp(&p, 5, 0x0c).is_none());
        assert!(is_hidpp_offline(
            &[0x10, 1, 0x8f, 0x00, 0x0b, 0x08, 0x00],
            1
        ));
        assert!(is_hidpp_offline(
            &[0x10, 3, 0x8f, 0x00, 0x0b, 0x05, 0x00],
            3
        ));
        assert!(!is_hidpp_offline(
            &[0x10, 1, 0x8f, 0x00, 0x0b, 0x01, 0x00],
            1
        ));
        assert!(is_hidpp_offline(
            &[0x11, 2, 0xff, 0x00, 0x0b, 0x09, 0x00],
            2
        ));
        assert!(is_hidpp_offline(
            &[0x11, 4, 0xff, 0x00, 0x0b, 0x07, 0x00],
            4
        ));
        assert!(!is_hidpp_offline(
            &[0x11, 2, 0xff, 0x00, 0x0b, 0x02, 0x00],
            2
        ));

        let unified = parse_hidpp_unified(&[0x11, 1, 7, 0x1b, 84, 0x04, 1], 7, 0x0b).unwrap();
        assert_eq!(unified.percent, Some(84));
        assert_eq!(unified.charging, Some(true));
        assert!(!unified.approximate);

        let slot2 = parse_hidpp_unified_slot(&[0x11, 2, 7, 0x1b, 65, 0x04, 0], 2, 7, 0x0b).unwrap();
        assert_eq!(slot2.percent, Some(65));
        assert_eq!(slot2.charging, Some(false));
        assert!(parse_hidpp_unified_slot(&[0x11, 2, 7, 0x1b, 65, 0x04, 0], 1, 7, 0x0b).is_none());
    }

    #[test]
    fn xbox_reports_levels_without_inventing_percentages() {
        let r = parse_xbox_battery(&[4, 6]).unwrap();
        assert_eq!(r.percent, None);
        assert_eq!(r.level.as_deref(), Some("Medium"));
        assert!(parse_xbox_battery(&[4, 255]).is_none());
        assert!(parse_xbox_battery(&[4, 6, 0]).is_none());
        assert!(parse_xbox_battery(&[1, 6]).is_none());
    }
}
