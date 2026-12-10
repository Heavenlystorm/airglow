# Airglow 2.9.1

2.9.1 fixes one thing: the Airglow window no longer trails behind the mouse when you drag it quickly around the desktop.

## Smooth window dragging

Windows reports a new position for every step of the mouse while you drag a window. Airglow used to redraw its whole window for each of those steps just to remember where it was. Windows moves the window on the same thread, so it waited for every redraw and the window fell behind the cursor.

Airglow now notes the newest position without redrawing and saves it a moment after you let go, or when you close the window.

Measured on my PC with a scripted 3-second drag at up to about 2,800 pixels per second, hardware output turned off. Lag is how far the window was from where the cursor had put it:

| | 2.9.0 | 2.9.1 | Plain Windows window |
| --- | --- | --- | --- |
| Average lag | 3.3 to 22 px | 0.7 px | 0.5 px |
| 95% of the time under | 9 to 67 px | 1.4 px | 1.4 px |
| Worst | 15 to 126 px | 11 px | 5 px |

2.9.0 varied from run to run, so its column shows the best and worst of several runs.

## Downloads

- **`Airglow.exe`**: standalone portable Windows x64 executable.
- **`Airglow-2.9.1-windows-x64-portable.zip`**: portable archive with `Airglow.exe`, `airglow.ico`, `README.md` and `LICENSE`.
- **`SHA256SUMS.txt`**: SHA-256 checksums.

---

**Website & guides:** [airglowrgb.com](https://airglowrgb.com/) · [Download & install guide](https://airglowrgb.com/download/) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
