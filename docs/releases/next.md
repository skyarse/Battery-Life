### Added

- Multi-level tray icons reflecting the lowest charge across active non-charging devices (full, high, medium, and low) for all orientations and styles.
- Theme selector (`System`, `Light`, `Dark`) applied live to both the tray popup and the details window, with desktop color-scheme detection.
- `System` language mode with automatic OS locale detection, English fallback, and UTF-8 translation catalogs.
- Configurable low-battery notification threshold (`Off`, `10%`–`40%`), notification sound toggle, and per-device notification mute controls.
- Ability to remove disconnected devices from saved history directly in the popup and details window.
- **Start on login** autostart toggle in Settings with `$APPIMAGE`-aware desktop entry generation.
- HID++ 2.0 `UNIFIED_BATTERY` (`0x1004`) fallback and charging-state decoding for Logitech receivers, plus generic `power_supply` (`scope=Device`) and UPower `Wearable` device discovery.

### Changed

- Moved device scanning to a dedicated background thread so UI commands never block while waiting on sleeping receivers.
- Replaced the Wayland panel polling loop with event-driven `calloop` channels for zero idle wakeups and instant popup opening.
- Improved GitHub Actions CI with Cargo dependency caching, `dev` branch builds, and branch concurrency cancellation.
- Updated `README.md` with a UI preview screenshot, concise setup instructions, and license summary.

### Fixed

- Prevented startup crashes on login autostart when Plasma's `StatusNotifierWatcher` D-Bus service is not yet available.
- Preferred exact numeric `capacity` over coarse `capacity_level` in Linux `power_supply` readings and avoided overwriting exact readings with coarser UPower data.
- Handled HID++ offline error replies (`0x8f`) immediately so sleeping Logitech mice report as disconnected instead of stalling for a timeout.
- Preserved higher-priority HID failure states across multi-interface receivers and extended sysfs fallback detection to all supported Compx and Logitech receiver IDs.
- Stopped mutating user device names during translation and completed missing Russian/English protocol message translations.
- Passed language and theme settings in memory to notifications and the details window instead of re-reading from disk on every update.
- Hardened atomic JSON state saves with unique temporary filenames and `sync_all()` before rename.
- Avoided triggering a new device scan when clicking the tray icon to close the popup.

### Removed

- Removed the unused `ksni` crate dependency now that StatusNotifierItem is served directly via `zbus`.
