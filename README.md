# Battery Life

Monitor battery levels of wireless peripherals from the KDE Plasma system tray on Wayland. Built with Rust, Slint, and Wayland layer-shell.

![Battery Life tray popup](docs/panel-preview.png)

## Quick start (Fedora KDE / Linux x86_64)

1. Download **Battery-Life-x86_64.AppImage** from the [latest release](https://github.com/skyarse/Battery-Life/releases/latest).
2. Make it executable and run it (expand Plasma's system tray if the icon is hidden):

```sh
chmod +x Battery-Life-x86_64.AppImage
./Battery-Life-x86_64.AppImage
```

If FUSE is unavailable, run `./Battery-Life-x86_64.AppImage --appimage-extract-and-run`.

### Receiver permissions (udev)

If Battery Life reports that access permissions are required for a USB receiver or Bluetooth controller, install the udev rules once for your local session and reconnect the device:

```sh
./Battery-Life-x86_64.AppImage --print-udev-rules > 70-battery-life.rules
sudo install -m 0644 70-battery-life.rules /etc/udev/rules.d/70-battery-life.rules
sudo udevadm control --reload-rules
```

Run Battery Life as your regular user. Use `--diagnose` for headless device and HID diagnostics (serial numbers and Bluetooth MAC addresses are excluded), or `--window` to open the details window at startup.

### Updating

AppImages from v0.1.13 onward include `.zsync` GitHub Releases update metadata for AppImage managers such as Gear Lever. Settings and device history are preserved across updates under `$XDG_STATE_HOME/battery-life/` (`~/.local/state/battery-life/`).

## Features

- **System tray popup & details window:** Left-click the tray icon to view devices, refresh readings, and expand rows for reading source, timestamp, per-device alert mute, hiding active devices, or removing disconnected ones. Open the details window to rename devices, mute/hide/remove them, or view charge bars. Right-click opens a compact Quit menu.
- **Multi-level tray icon:** Reflects the lowest charge among visible active non-charging devices (full, high, medium, low) aligned with the configured alert threshold, with configurable orientation and monochrome/color styles.
- **Automatic polling, D-Bus events & history:** Polls on a configurable interval (`15 s`–`5 min`, default `30 s`), reacts to UPower/BlueZ changes and resume from sleep, and remembers the last known reading when a device disconnects or does not respond.
- **Configurable battery alerts:** Choose the low-battery threshold (`Off`, `10%`–`40%`, default `25%`), optionally notify when a charging device reaches 100%, toggle the bundled Warm notification sound, mute individual devices, or trigger a test notification from **Settings**. Automatic low-battery reminders are spaced at least one hour apart per device.
- **Themes, localization & autostart:** Supports `System`, `Light`, and `Dark` themes, `System` / `English` / `Русский` language selection (auto-detected with English fallback, applied without restart), and a **Start on login** toggle.

## Supported devices

Battery Life discovers wireless peripherals exposed through Linux `power_supply`, BlueZ, and UPower, and includes read-only HID protocols for receivers that do not report battery levels to the OS:

| Device | Battery source |
| --- | --- |
| ZAOPIN Z2 Max | Compx 2.4 GHz receiver. |
| Logitech G304 | LIGHTSPEED HID++ (`0x1000` / `0x1004`). |
| 8BitDo Pro 2 | System battery info over Bluetooth in X mode, with passive Xbox HID fallback. |
| CIY Tester 68 | System battery info only (2.4 GHz query protocol unconfirmed). |
| MCHOSE V9 PRO | 2.4 GHz receiver (10% steps and cable charging state). |

Protocol notes and references are documented in [docs/PROTOCOLS.md](docs/PROTOCOLS.md).

## License

Licensed under **AGPL-3.0-only** — see [LICENSE](LICENSE) for the full text. Bundled tray icons and the notification audio clip (`packaging/sounds/low-battery.wav`) are project assets distributed under the same license; protocol references are credited in [docs/PROTOCOLS.md](docs/PROTOCOLS.md).
