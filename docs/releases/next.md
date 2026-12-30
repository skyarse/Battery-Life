### Fixed

- Fixed autostart when the executable path contains quotes, backslashes, dollar signs or backticks. Battery Life now checks the path before replacing the existing autostart entry and writes the new entry atomically.
- Restored scrolling in the tray popup on Wayland when the mouse reports high-resolution wheel steps without a continuous scroll value.
