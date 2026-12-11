# Airglow 2.9.2

2.9.2 makes Airglow much lighter on OpenRGB when your lights move slowly.

## Fewer OpenRGB updates for slow effects

Airglow renders at 30 frames a second. With a slow effect such as a gradient at low speed, each LED only moves a fraction of one colour step per frame, but across a keyboard and a graphics card some LED ticks by one step almost every frame. Airglow sent every one of those frames to OpenRGB, and OpenRGB passed each one on to the devices over USB and the graphics card's I2C bus, which costs CPU time in the drivers.

Now a frame where every LED moved by at most two steps waits up to a quarter of a second before it goes to OpenRGB. You can't see a two-step difference on a lit LED. Anything bigger is still sent right away, so fast effects run at the full 30 frames a second. LEDs that are close to black always update straight away, because one step is visible down there.

Measured on my PC over 20 seconds with a speed-14 gradient on an RTX 5080 and a Keychron K2 HE through OpenRGB:

| | 2.9.1 | 2.9.2 |
| --- | --- | --- |
| OpenRGB | 21.5% of one CPU thread | 6.2% |
| Windows kernel (System) | 25.3% of one CPU thread | 10.4% |

Devices Airglow drives itself (ASUS Aura, NZXT) are not affected by this change.

## Downloads

- **`Airglow.exe`**: standalone portable Windows x64 executable.
- **`Airglow-2.9.2-windows-x64-portable.zip`**: portable archive with `Airglow.exe`, `airglow.ico`, `README.md` and `LICENSE`.
- **`SHA256SUMS.txt`**: SHA-256 checksums.

---

**Website & guides:** [airglowrgb.com](https://airglowrgb.com/) · [Download & install guide](https://airglowrgb.com/download/) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
