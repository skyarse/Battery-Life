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
    p[16] = 0x55u8.wrapping_sub(p[..16].iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)));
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
    Some(Reading { percent: Some(p[6]), level: None, charging, approximate: true })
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

fn is_hidpp_offline(p: &[u8]) -> bool {
    p.len() >= 6
        && matches!(p[0], 0x10 | 0x11)
        && p[1] == 1
        && p[2] == 0x8f
        && matches!(p[5], 0x08 | 0x09 | 0x0a)
}

pub fn parse_hidpp(p: &[u8], feature: u8, software_id: u8) -> Option<Reading> {
    if p.len() < 7
        || !matches!(p[0], 0x10 | 0x11)
        || p[1] != 1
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
    // BATTERY_STATUS 0x1000 is coarse on the AA-powered G304/G305.
    Some(Reading { percent: Some(p[4]), level: None, charging, approximate: true })
}

pub fn parse_hidpp_unified(p: &[u8], feature: u8, software_id: u8) -> Option<Reading> {
    if p.len() < 7
        || !matches!(p[0], 0x10 | 0x11)
        || p[1] != 1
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
        return Some(Reading { percent: Some(p[4]), level: None, charging, approximate: false });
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
    Some(Reading { percent: None, level: Some(level.into()), charging, approximate: true })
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
    Some(Reading { percent: None, level: Some(level.into()), charging: None, approximate: true })
}

fn response(dev: &HidDevice, budget: Duration, accept: impl Fn(&[u8]) -> bool) -> Result<Vec<u8>> {
    let until = Instant::now() + budget;
    let mut data = [0u8; 128];
    while Instant::now() < until {
        let remaining = until.saturating_duration_since(Instant::now()).as_millis().min(150) as i32;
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

pub fn zaopin(dev: &HidDevice, product_id: u16) -> Result<Reading> {
    // Compx receivers can use the same USB ID for different brands and models.
    let mut identify = compx_packet(1);
    identify[5] = 8;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    identify[6..10].copy_from_slice(&nonce.to_le_bytes());
    set_compx_checksum(&mut identify);
    write(dev, &identify).context("Compx, identification query 0x01")?;
    let identity = response(dev, Duration::from_millis(600), |p| compx_valid(p, 1) && p[5] >= 7)
        .context("Compx, identification reply 0x01")?;
    let (cid, mid) = (identity[10], identity[11]);
    check_zaopin_identity(product_id, cid, mid)?;
    std::thread::sleep(Duration::from_millis(10));
    // Confirm the mouse is online so a receiver's cached value is not treated as fresh.
    write(dev, &compx_packet(3)).context("Compx, connection query 0x03")?;
    let online = response(dev, Duration::from_millis(600), |p| compx_valid(p, 3) && p[5] >= 1)
        .with_context(|| format!("Compx, connection reply 0x03 (CID {cid}, MID {mid})"))?;
    if online[6] == 0 {
        return Err(DeviceOffline("The mouse is asleep or disconnected from the receiver").into());
    }
    std::thread::sleep(Duration::from_millis(10));
    write(dev, &compx_packet(4)).context("Compx, battery query 0x04")?;
    let p = response(dev, Duration::from_millis(600), |p| parse_compx(p).is_some())
        .with_context(|| format!("Compx, battery reply 0x04 (CID {cid}, MID {mid})"))?;
    Ok(parse_compx(&p).unwrap())
}

fn check_zaopin_identity(product_id: u16, cid: u8, mid: u8) -> Result<()> {
    // The reported Z2 Max uses the 3554:f517 receiver on usage ff02:0002,
    // but its valid handshake returns different model bytes. Limit the
    // exception to that receiver. Link and battery replies are still checked.
    if product_id != 0xf517 && (cid, mid) != (7, 5) {
        bail!("Receiver did not confirm ZAOPIN Z2 Max (CID {cid}, MID {mid})");
    }
    Ok(())
}

pub fn mchose(dev: &HidDevice) -> Result<Reading> {
    let mut request = [0u8; 64];
    request[..3].copy_from_slice(&[0x55, 0x65, 1]);
    write(dev, &request)?;
    let reply = response(dev, Duration::from_millis(1000), is_mchose_reply)?;
    parse_mchose(&reply)
}

fn query_hidpp_feature(dev: &HidDevice, feature_id: [u8; 2], software_id: u8) -> Result<u8> {
    write(dev, &[0x10, 1, 0, software_id, feature_id[0], feature_id[1], 0])?;
    let root = response(dev, Duration::from_millis(700), |p| {
        is_hidpp_offline(p)
            || (p.len() >= 7 && matches!(p[0], 0x10 | 0x11) && p[1] == 1 && p[2] == 0 && p[3] == software_id)
    })?;
    if is_hidpp_offline(&root) {
        return Err(DeviceOffline("The mouse is asleep or disconnected from the receiver").into());
    }
    Ok(root[4])
}

pub fn logitech(dev: &HidDevice) -> Result<Reading> {
    const SOFTWARE: u8 = 0x0b;
    // Discover BATTERY_STATUS (0x1000) first; fall back to UNIFIED_BATTERY (0x1004).
    let feature_status = query_hidpp_feature(dev, [0x10, 0x00], SOFTWARE)?;
    if feature_status != 0 {
        write(dev, &[0x10, 1, feature_status, SOFTWARE, 0, 0, 0])?;
        let p = response(dev, Duration::from_millis(700), |p| {
            is_hidpp_offline(p) || parse_hidpp(p, feature_status, SOFTWARE).is_some()
        })?;
        if is_hidpp_offline(&p) {
            return Err(DeviceOffline("The mouse is asleep or disconnected from the receiver").into());
        }
        return Ok(parse_hidpp(&p, feature_status, SOFTWARE).unwrap());
    }

    let feature_unified = query_hidpp_feature(dev, [0x10, 0x04], SOFTWARE)?;
    if feature_unified != 0 {
        write(dev, &[0x10, 1, feature_unified, 0x10 | SOFTWARE, 0, 0, 0])?;
        let p = response(dev, Duration::from_millis(700), |p| {
            is_hidpp_offline(p) || parse_hidpp_unified(p, feature_unified, SOFTWARE).is_some()
        })?;
        if is_hidpp_offline(&p) {
            return Err(DeviceOffline("The mouse is asleep or disconnected from the receiver").into());
        }
        return Ok(parse_hidpp_unified(&p, feature_unified, SOFTWARE).unwrap());
    }

    bail!("Mouse does not report HID++ battery feature")
}

/// Passive only: no mode-switching, vibration or controller setup commands.
pub fn xbox(dev: &HidDevice) -> Result<Reading> {
    let p = response(dev, Duration::from_millis(700), |p| parse_xbox_battery(p).is_some())?;
    Ok(parse_xbox_battery(&p).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reported_8k_receiver_does_not_require_the_reference_model_code() {
        assert!(check_zaopin_identity(0xf517, 7, 9).is_ok());
        assert!(check_zaopin_identity(0xf527, 7, 9).is_err());
        assert!(check_zaopin_identity(0xf527, 7, 5).is_ok());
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
        assert_eq!(parse_hidpp(&[0x10, 1, 5, 0x0b, 90, 50, 1], 5, 0x0b).unwrap().charging, Some(true));
        assert!(parse_hidpp(&p, 6, 0x0b).is_none());
        assert!(parse_hidpp(&p, 5, 0x0c).is_none());
        assert!(is_hidpp_offline(&[0x10, 1, 0x8f, 0x00, 0x0b, 0x08, 0x00]));
        assert!(!is_hidpp_offline(&[0x10, 1, 0x8f, 0x00, 0x0b, 0x01, 0x00]));

        let unified = parse_hidpp_unified(&[0x11, 1, 7, 0x1b, 84, 0x04, 1], 7, 0x0b).unwrap();
        assert_eq!(unified.percent, Some(84));
        assert_eq!(unified.charging, Some(true));
        assert!(!unified.approximate);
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
