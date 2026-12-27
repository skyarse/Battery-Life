### Added

- Added a Quit button to the details window. If the tray popup is unavailable, either mouse button opens this window.
- Added recovery copies for damaged settings and history files. Battery Life preserves the original as `*.json.invalid-N` before replacing it and disables writes to that file if recovery fails.

### Changed

- Separated histories and preferences for devices of the same model and for multiple USB receivers. Existing records migrate only when the match is unambiguous. Moving a receiver without a serial number to another USB port may create a new entry.
- Reduced the number of writes when saving history and skipped system theme checks when a fixed theme is selected.
- Improved diagnostics by masking Bluetooth addresses in text and checking write access where needed. Review device names for personal information before sharing reports.

### Fixed

- Prevented duplicate alerts and lost history on repeated launches. Running `battery-life --window` now opens the existing instance.
- Preserved charging status across battery sources and stopped treating cached UPower readings as new measurements.
- Corrected detection of disconnected Logitech devices and limited the effect of stale readings on the tray icon to 15 minutes.
- Prevented small charge fluctuations from resetting discharge estimates or shortening the 30-day history.
- Fixed autostart for AppImage paths containing a percent sign.
- Prevented scheduled releases from publishing older code over a newer version.

### Removed

- Removed the unused X11 fallback permission from Flatpak. The graphical interface requires Wayland.
