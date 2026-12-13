### Added

- Added configurable polling intervals (`15 s`, `30 s`, `1 min`, `5 min`) and live D-Bus refresh triggers for UPower, BlueZ, and resume from sleep.
- Added device hiding (with a restore control in Settings and the details window) and custom device renaming in the details window.
- Added a Refresh button to the tray popup header, per-device mute/hide actions to the details window, and `cargo clippy` enforcement in CI.

### Changed

- Updated low-battery color tray icons to red (`#e06c65`) to clearly distinguish low charge from medium charge.
- Preserved the tray icon charge level across temporary stale readings (`State::Stale`) so transient timeouts do not flicker the icon back to green.

### Fixed

- Populated localized tray popup strings and settings immediately at startup before the first hardware scan completes.
- Aligned tray icon low-battery level, popup/details low-battery highlighting, and low-battery tags with the configured alert threshold.
- Removed scrolling and wheel handling from the tray Settings view and sized it dynamically to fit all controls.
- Fixed card bottom padding, long device name truncation, and USB access hint sizing/visibility in the details window.
- Automatically refreshed enabled autostart entries when the AppImage path changes.
