use crate::{
    history::{RECHARGE_JUMP_THRESHOLD, Sample, infer_last_charged_at},
    i18n::ResolvedLanguage,
    model::{Device, State},
};
use chrono::{DateTime, Local};

const SPARKLINE_BARS: usize = 20;
const MIN_NET_DROP: u8 = 10;
const MIN_DISTINCT_DROPS: usize = 2;
const MIN_ACTIVE_SECS: u64 = 15 * 60;
const SLEEP_GAP_SECS: u64 = 6 * 60 * 60;
const MAX_ETA_SECS: u64 = 365 * 24 * 60 * 60;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceAnalytics {
    pub eta_secs: Option<u64>,
    pub last_charged_at: Option<u64>,
    pub bars: Vec<u8>,
}

pub fn analyze(samples: &[Sample], stored_last_charged_at: Option<u64>, device: &Device) -> DeviceAnalytics {
    let last_charged_at = find_last_charged_at(samples, stored_last_charged_at, device);
    let bars = build_sparkline(samples);
    let eta_secs = estimate_eta(samples, device);
    DeviceAnalytics { eta_secs, last_charged_at, bars }
}

fn find_last_charged_at(samples: &[Sample], stored_last_charged_at: Option<u64>, device: &Device) -> Option<u64> {
    let live = (device.state == State::Ready && device.charging == Some(true))
        .then_some(device.updated_at)
        .flatten();
    let base = stored_last_charged_at.or_else(|| infer_last_charged_at(samples));
    [base, live].into_iter().flatten().max()
}

fn build_sparkline(samples: &[Sample]) -> Vec<u8> {
    let values: Vec<u8> = samples.iter().filter_map(|s| s.percent).map(|p| p.min(100)).collect();
    if values.len() < 2 {
        return Vec::new();
    }
    if values.len() <= SPARKLINE_BARS {
        return values;
    }
    let len = values.len();
    (0..SPARKLINE_BARS)
        .map(|slot| {
            // Map evenly so the first bar starts at the oldest visible sample and the last bar is the latest reading.
            let idx = (slot * (len - 1)) / (SPARKLINE_BARS - 1);
            values[idx]
        })
        .collect()
}

fn estimate_eta(samples: &[Sample], device: &Device) -> Option<u64> {
    if device.state != State::Ready || device.charging == Some(true) {
        return None;
    }
    let current_percent = device.percent?;
    if current_percent == 0 {
        return None;
    }

    // Locate the start of the current discharge cycle (after the most recent charging or upward jump).
    let mut cycle_start = 0;
    let mut prev_percent: Option<u8> = None;
    for (idx, sample) in samples.iter().enumerate() {
        if sample.charging == Some(true) {
            cycle_start = idx + 1;
            prev_percent = sample.percent;
            continue;
        }
        if let Some(p) = sample.percent {
            if let Some(prev) = prev_percent
                && p >= prev.saturating_add(RECHARGE_JUMP_THRESHOLD)
            {
                cycle_start = idx;
            }
            prev_percent = Some(p);
        }
    }

    let points: Vec<(u64, u8)> = samples
        .get(cycle_start..)?
        .iter()
        .filter(|s| s.charging != Some(true))
        .filter_map(|s| s.percent.map(|p| (s.ts, p.min(100))))
        .collect();
    if points.len() < 2 {
        return None;
    }

    // Start measuring from the first occurrence of the highest charge in this discharge cycle.
    let mut peak_idx = 0;
    let mut peak_val = points[0].1;
    for (idx, &(_, p)) in points.iter().enumerate().skip(1) {
        if p > peak_val {
            peak_val = p;
            peak_idx = idx;
        }
    }
    let active = &points[peak_idx..];
    if active.len() < 2 {
        return None;
    }

    let mut running_min = active[0].1;
    let mut drop_steps = 0usize;
    let mut active_secs = 0u64;
    for window in active.windows(2) {
        let (ts_a, pct_a) = window[0];
        let (ts_b, pct_b) = window[1];
        if pct_b < running_min {
            running_min = pct_b;
            drop_steps += 1;
        }
        let dt = ts_b.saturating_sub(ts_a);
        // Ignore long PC-sleep / idle gaps where battery stayed essentially unchanged.
        if dt > SLEEP_GAP_SECS && pct_a.saturating_sub(pct_b) <= 2 {
            continue;
        }
        active_secs = active_secs.saturating_add(dt);
    }

    let latest_percent = active.last()?.1.min(current_percent);
    let net_drop = peak_val.saturating_sub(latest_percent);
    if net_drop < MIN_NET_DROP || drop_steps < MIN_DISTINCT_DROPS || active_secs < MIN_ACTIVE_SECS {
        return None;
    }

    let secs_per_percent = active_secs as f64 / f64::from(net_drop);
    let eta = (secs_per_percent * f64::from(current_percent)).round() as u64;
    if eta == 0 || eta > MAX_ETA_SECS {
        return None;
    }
    Some(eta)
}

pub fn format_eta(secs: u64, lang: ResolvedLanguage) -> String {
    if secs < 3450 {
        let mins = ((secs + 150) / 300).max(1) * 5;
        lang.t_fmt("eta_minutes", &[("value", mins.to_string())])
    } else if secs < 47 * 3600 + 1800 {
        let hours = ((secs + 1800) / 3600).max(1);
        lang.t_fmt("eta_hours", &[("value", hours.to_string())])
    } else {
        let days = ((secs + 43_200) / 86_400).max(2);
        lang.t_fmt("eta_days", &[("value", days.to_string())])
    }
}

pub fn format_charged_time(ts: u64) -> Option<String> {
    let timestamp = i64::try_from(ts).ok()?;
    let datetime = DateTime::from_timestamp(timestamp, 0)?.with_timezone(&Local);
    Some(datetime.format("%d.%m.%Y %H:%M").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready_device(percent: Option<u8>, charging: Option<bool>) -> Device {
        let mut device = Device::new("test", "Test Mouse", "");
        if percent.is_some() || charging == Some(true) {
            device.reading(percent, None, charging, false, "test");
        } else {
            device.reading(None, Some("Medium".into()), Some(false), true, "test");
        }
        device
    }

    fn pt(ts: u64, percent: u8) -> Sample {
        Sample { ts, percent: Some(percent), charging: Some(false) }
    }

    #[test]
    fn stepwise_discharge_computes_stable_eta() {
        // 10% steps every 2 hours (like MCHOSE V9 PRO): 90 -> 80 -> 70 in 4 hours = 5%/h -> 70% = 14h.
        let samples = [pt(0, 90), pt(7_200, 80), pt(14_400, 70)];
        let device = ready_device(Some(70), Some(false));
        let info = analyze(&samples, None, &device);
        assert_eq!(info.eta_secs, Some(14 * 3600));
        assert_eq!(format_eta(info.eta_secs.unwrap(), ResolvedLanguage::English), "~14 h");
        assert_eq!(format_eta(info.eta_secs.unwrap(), ResolvedLanguage::Russian), "~14 ч");
    }

    #[test]
    fn excludes_long_pc_sleep_gaps_without_drain() {
        // 100 -> 90 (2h), then 12h PC sleep at 90%, then 90 -> 80 (2h) -> active 4h for 20% = 5%/h -> 80% = 16h.
        let samples = [
            pt(0, 100),
            pt(7_200, 90),
            pt(7_200 + 12 * 3600, 90),
            pt(14_400 + 12 * 3600, 80),
        ];
        let device = ready_device(Some(80), Some(false));
        let info = analyze(&samples, None, &device);
        assert_eq!(info.eta_secs, Some(16 * 3600));
    }

    #[test]
    fn resets_cycle_after_charging_and_hides_eta_while_charging() {
        let samples = [
            pt(0, 80),
            pt(3600, 60),
            pt(7200, 40),
            Sample { ts: 10_000, percent: Some(90), charging: Some(true) },
            pt(11_000, 100),
            pt(12_800, 95),
        ];
        let charging_dev = ready_device(Some(90), Some(true));
        assert_eq!(analyze(&samples, None, &charging_dev).eta_secs, None);

        // After recharge only 5% dropped (< 10% minimum), so ETA stays hidden; last_charged_at is tracked.
        let fresh_dev = ready_device(Some(95), Some(false));
        let info = analyze(&samples, None, &fresh_dev);
        assert_eq!(info.eta_secs, None);
        assert_eq!(info.last_charged_at, Some(11_000));

        // Stored last_charged_at survives even when samples are empty or older than 30 days.
        let long_lived = analyze(&[], Some(11_000), &fresh_dev);
        assert_eq!(long_lived.last_charged_at, Some(11_000));
    }

    #[test]
    fn noisy_or_flat_values_and_textual_devices_do_not_produce_eta() {
        let flat = [pt(0, 80), pt(1800, 80), pt(3600, 79), pt(5400, 80), pt(7200, 79)];
        assert_eq!(analyze(&flat, None, &ready_device(Some(79), Some(false))).eta_secs, None);

        // Single drop step is insufficient even if >= 10%.
        let single_step = [pt(0, 90), pt(3600, 80)];
        assert_eq!(analyze(&single_step, None, &ready_device(Some(80), Some(false))).eta_secs, None);

        // Textual-only device (e.g. 8BitDo) never gets an ETA.
        assert_eq!(analyze(&[], None, &ready_device(None, Some(false))).eta_secs, None);
    }

    #[test]
    fn sparkline_downsamples_and_keeps_endpoints() {
        let samples: Vec<Sample> = (0..50).map(|i| pt(i * 600, 100 - i as u8)).collect();
        let info = analyze(&samples, None, &ready_device(Some(51), Some(false)));
        assert_eq!(info.bars.len(), SPARKLINE_BARS);
        assert_eq!(info.bars.first().copied(), Some(100));
        assert_eq!(info.bars.last().copied(), Some(51));
    }

    #[test]
    fn format_eta_transitions_cleanly_at_hour_and_day_boundaries() {
        assert_eq!(format_eta(3449, ResolvedLanguage::English), "~55 min");
        assert_eq!(format_eta(3450, ResolvedLanguage::English), "~1 h");
        assert_eq!(format_eta(3599, ResolvedLanguage::Russian), "~1 ч");
        assert_eq!(format_eta(47 * 3600 + 1799, ResolvedLanguage::English), "~47 h");
        assert_eq!(format_eta(47 * 3600 + 1800, ResolvedLanguage::English), "~2 d");
    }
}
