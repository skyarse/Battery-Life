### Added

- Configurable polling intervals (`15 s`, `30 s`, `1 min`, `5 min`) and live D-Bus refresh triggers for UPower, BlueZ, and resume from sleep.
- Device hiding (with a restore control in Settings and the details window) and custom device renaming in the details window.
- A Refresh button in the tray popup header and per-device mute/hide actions in the details window.
- Automated `cargo clippy` checks, Trivy pre-release and weekly security audits, Dependabot auto-merge, `main` -> `dev` sync, and weekly Friday stable patch releases.

### Changed

- Updated low-battery color tray icons to red (`#e06c65`) to clearly distinguish low charge from medium charge.
- Preserved the tray icon charge level across temporary stale readings (`State::Stale`) so transient timeouts do not reset the icon color to green.

### Fixed

- Populated localized tray popup strings and settings immediately at startup before the first hardware scan completes.
- Aligned tray icon low-battery level, popup/details low-battery highlighting, and low-battery tags with the configured alert threshold.
- Removed scrolling and mouse-wheel input handling from the tray Settings view and sized it dynamically to fit all controls.
- Fixed card bottom padding, long device name truncation, and USB access hint sizing/visibility in the details window.
- Automatically refreshed enabled autostart entries when the AppImage path changes.
