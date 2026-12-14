### Changed

- Increased contrast and saturation of the color tray battery icons (and matched the low-battery bar height to the other levels) so they remain clearly legible on light and gray panels as well as dark panels.

### Fixed

- Detected KDE Plasma's panel style (`plasmarc` and `plasma/desktoptheme/*/colors`) separately from the application color scheme so the tray popup matches dark-panel / light-window setups (such as Breeze Twilight) immediately on open.
- Restored mouse-wheel scrolling inside open settings dropdowns (such as the notification threshold selector) while keeping closed dropdowns immune to accidental wheel changes.
- Sized settings dropdown menus cleanly so all notification threshold options fit without clipping.
