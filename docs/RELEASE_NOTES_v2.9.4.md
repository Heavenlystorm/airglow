# Airglow 2.9.4

2.9.4 fixes opening Airglow from the system tray so only one window opens.

## Single window when opening from the tray

Opening Airglow from the tray could pop up two or three windows at once. Left-clicking the tray icon opened both the tray menu and the Airglow window, and double-clicking or clicking again while the window was still starting could trigger another open before the first window finished appearing.

Left-clicking the tray icon now opens or focuses the single Airglow window without popping up the menu, while right-clicking opens the tray menu. Rapid left-clicks and double-clicks are coalesced, right-button double-clicks no longer open the window, and Airglow tracks an in-flight window open so extra windows can't be opened while one is already starting or open.

## Downloads

- **`Airglow.exe`**: standalone portable Windows x64 executable.
- **`Airglow-2.9.4-windows-x64-portable.zip`**: portable archive with `Airglow.exe`, `airglow.ico`, `README.md` and `LICENSE`.
- **`SHA256SUMS.txt`**: SHA-256 checksums.

---

**Website & guides:** [airglowrgb.com](https://airglowrgb.com/) · [Download & install guide](https://airglowrgb.com/download/) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
