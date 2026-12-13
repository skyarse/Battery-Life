### Added

- Per-device charge history time series stored in `$XDG_STATE_HOME/battery-life/samples.json` (throttled writes, 30-day retention, ring-buffer cap, and cleanup when forgetting a device).
- Discharge ETA estimation and last-charged timestamps in `src/analytics.rs`, displayed as a compact sparkline bar chart and summary line in the details window and as an ETA line in expanded tray popup rows.
- Declarative Compx `0x3554` receiver table (covering ZAOPIN Z1/Z2/Z11 and compatible `ff02:0002` receivers) and generalized multi-slot Logitech HID++ support for LIGHTSPEED, Unifying (`046d:c52b`), and Bolt (`046d:c548`) receivers with sysfs/UPower deduplication.
- Synchronized `packaging/70-battery-life.rules` and `--print-udev-rules` with all newly supported USB receivers, plus a copy-pasteable `issue_summary` and per-interface `protocol`/`udev_access` fields in `--diagnose`.

### Fixed

- Added scheduled fallback triggers to `sync-main-to-dev.yml` so Dependabot PRs auto-merged via `GITHUB_TOKEN` sync back into `dev` reliably.
