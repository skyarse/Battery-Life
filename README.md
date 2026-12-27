# Battery Life

Monitor battery levels of wireless peripherals from the KDE Plasma system tray on Wayland. Built with Rust, Slint, and Wayland layer-shell.

![Battery Life tray popup](docs/panel-preview.png)

## Quick start (Fedora KDE / Linux x86_64)

### Flatpak (Skyarse Apps)

Recommended for automatic updates in Discover. Open [Battery-Life.flatpakref](https://skyarse.github.io/flatpak-repo/Battery-Life.flatpakref) (or add the [Skyarse Apps](https://skyarse.github.io/flatpak-repo/) repository) in Discover, or install from the terminal:

```sh
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak remote-add --user --if-not-exists skyarse https://skyarse.github.io/flatpak-repo/Skyarse.flatpakrepo
flatpak install --user skyarse io.github.skyarse.BatteryLife//stable
```

Alternatively, download the standalone `Battery-Life-<version>-x86_64.flatpak` bundle and `SHA256SUMS` from the [latest release](https://github.com/skyarse/Battery-Life/releases/latest):

```sh
sha256sum --check --ignore-missing SHA256SUMS
flatpak install --user Battery-Life-<version>-x86_64.flatpak
flatpak run io.github.skyarse.BatteryLife
```

### AppImage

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
# Flatpak:
flatpak run io.github.skyarse.BatteryLife --print-udev-rules > 70-battery-life.rules
# AppImage:
./Battery-Life-x86_64.AppImage --print-udev-rules > 70-battery-life.rules

sudo install -m 0644 70-battery-life.rules /etc/udev/rules.d/70-battery-life.rules
sudo udevadm control --reload-rules
```

Run Battery Life as your regular user. Use `--diagnose` for headless device and HID diagnostics (review device names and error messages for personal identifiers before sharing), or `--window` to open the details window at startup.

### Updating

AppImages from v0.1.13 onward include `.zsync` GitHub Releases update metadata for AppImage managers such as Gear Lever. Settings and device history are preserved across updates under `$XDG_STATE_HOME/battery-life/` (`~/.local/state/battery-life/`).

### Startup, device history and recovery

- A second launch reuses the running instance. Pass `--window` to open its details window. If the tray popup fails, either mouse button opens the details window, including a Quit button.
- Devices with separate hardware identities now have separate histories. A USB receiver without a serial number may get a new identity when moved to another port. Ambiguous old records stay separate. Back up the state directory before switching between versions.
- If a JSON file fails to parse, the original is preserved alongside it as `*.json.invalid-N` before replacement. If preservation fails, writes to that file are disabled for the session. To recover, quit Battery Life, restore a known-good file or repair a copy of the preserved JSON, then restart.
- Diagnostics mask Bluetooth addresses embedded in text. Arbitrary names can still contain personal information or serial numbers.

## Features

- **System tray popup & details window:** Left-click the tray icon to view devices, refresh readings, and expand rows for estimated remaining battery time (ETA), reading source, timestamp, per-device alert mute, hiding active devices, or removing disconnected ones. Open the details window to view charge history graphs, ETA and last-charged timestamps, rename devices, or mute/hide/remove them. Right-click opens a compact Quit menu.
- **Multi-level tray icon:** Reflects the lowest charge among visible active non-charging devices (full, high, medium, low) aligned with the configured alert threshold, with configurable orientation and monochrome/color styles.
- **Automatic polling, D-Bus events & charge history:** Polls on a configurable interval (`15 s`–`5 min`, default `30 s`), reacts to UPower/BlueZ changes and resume from sleep, remembers the last known reading when a device disconnects, and stores compact per-device charge samples under `$XDG_STATE_HOME/battery-life/samples.json` for sparkline graphs and discharge ETA.
- **Configurable low-battery alerts:** Choose the alert threshold (`Off`, `10%`–`40%`, default `25%`), toggle the bundled Warm notification sound, mute individual devices, or trigger a test notification from **Settings**. Automatic reminders are spaced at least one hour apart per device.
- **Themes, localization & autostart:** Supports `System`, `Light`, and `Dark` themes, `System` / `English` / `Русский` language selection (auto-detected with English fallback, applied without restart), and a **Start on login** toggle.

## Supported devices

Battery Life discovers wireless peripherals exposed through Linux `power_supply`, BlueZ, and UPower, and includes read-only HID protocols for receivers that do not report battery levels to the OS:

| Device | Battery source |
| --- | --- |
| ZAOPIN Z2 Max & compatible Compx 2.4 GHz mice | Compx `0x3554` receivers and dual-mode interfaces (`ff02:0002`, read-only handshake + battery). |
| Logitech G304 & HID++ receivers | LIGHTSPEED, Unifying (`046d:c52b`), and Bolt (`046d:c548`) HID++ (`0x1000` / `0x1004`), with multi-slot probing and sysfs/UPower deduplication. |
| 8BitDo Pro 2 | System battery info over Bluetooth in X mode, with passive Xbox HID fallback. |
| CIY Tester 68 | System battery info only (2.4 GHz query protocol unconfirmed). |
| MCHOSE V9 PRO | 2.4 GHz receiver (10% steps and cable charging state). |

Protocol notes and references are documented in [docs/PROTOCOLS.md](docs/PROTOCOLS.md).

## License

Licensed under **AGPL-3.0-only** — see [LICENSE](LICENSE) for the full text. Bundled tray icons and the notification audio clip (`packaging/sounds/low-battery.wav`) are project assets distributed under the same license; protocol references are credited in [docs/PROTOCOLS.md](docs/PROTOCOLS.md).
