### Fixed

- Deduplicated peripheral battery readings across Linux `power_supply`, BlueZ, and UPower for both Bluetooth MAC-named devices (such as DualSense and Switch controllers) and non-Bluetooth kernel `power_supply` devices (such as `hidpp_battery_*` and Wacom tablets), upgrading generic placeholder names when a richer source reports the device model.
