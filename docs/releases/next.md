### Changed

- Increased contrast and saturation of the color tray battery icons (and matched the low-battery bar height to the other levels) so they remain clearly legible on light and gray panels as well as dark panels.
- Smoothed tray icon level transitions with a 15-minute sleep grace window for recently active devices and a 5% upward hysteresis buffer so sleeping mice or voltage bounces near 50% no longer flicker the icon between orange and green.
- Throttled unchanged `devices.json` writes to at most once every 15 minutes (while persisting battery/state changes immediately) and pruned expired charge samples across offline devices as well.
- Filtered system D-Bus `PropertiesChanged` and tray `NameOwnerChanged` subscriptions so unrelated signals (such as Bluetooth RSSI churn or internal laptop battery ticks) no longer trigger unnecessary wakeups or HID scans.

### Fixed

- Detected KDE Plasma's panel style (`plasmarc` and `plasma/desktoptheme/*/colors`) separately from the application color scheme so the tray popup matches dark-panel / light-window setups (such as Breeze Twilight) immediately on open.
- Restored mouse-wheel scrolling inside open settings dropdowns while keeping closed dropdowns immune to accidental wheel changes, sized dropdown menus so all threshold options fit without clipping, and made `Escape` close only an open dropdown before dismissing the tray panel.
- Updated device list models in place so background refreshes no longer drop keyboard focus while renaming a device in the details window.
- Prevented non-ZAOPIN Compx errors from overwriting the `ZAOPIN Z2 Max` entry, surfaced permission errors for additional Compx and Logitech receivers, deduplicated multi-interface Logitech HID++ probes, and recognized HID++ 2.0 offline error frames (`0xff`).
- Fixed ETA rounding at the 1-hour boundary (`~1 h` instead of `~60 min`), aligned tray low-battery icons with textual `Low` devices at a `10%` threshold, validated loaded notification thresholds, kept restored offline devices sorted alphabetically, and ignored empty/relative `XDG_CONFIG_HOME` / `XDG_DATA_HOME` values.
