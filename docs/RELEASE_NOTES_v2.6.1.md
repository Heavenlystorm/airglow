# Airglow 2.6.1 — Accurate Lighting Colours

Airglow 2.6.1 fixes colours coming out wrong on real hardware: picking green on the Lighting wheel could light fans pink, and pink could light them green. It builds on [2.6.0](https://github.com/Heavenlystorm/airglow/releases/tag/v2.6.0).

## Fixes

- **NZXT fans show the colour you pick.** The NZXT HUE 2 / Control Hub reads each LED as green, red, blue. Airglow now applies that swap itself, so a zone left on `RGB` comes out right. A zone's colour order is now a correction on top of the hub's own order. If you had set an NZXT zone to `GRB` as a workaround, set it back to `RGB`.
- **Channels follow their zone, not list position.** NZXT channels and ASUS ARGB headers are matched to `nzxt-hub/chN` and `asus-aura/argbN` by zone id, so a reordered or extended zone list no longer shifts colours (or per-zone colour order and overrides) onto the wrong header. Rigs without these ids keep the old positional mapping.
- **OpenRGB devices get their own LEDs.** Each OpenRGB controller (GPU, keyboard, …) now receives only the LEDs of its own zones instead of one combined list of the whole rig. Configs with no `openrgb:` zones keep the previous behaviour.
- **Identify doubles as a colour-order test.** The Identify button now cycles pure red, green, blue, then white on a zone. If the lights don't follow that order, the zone's colour order is wrong.

## Downloads

- **`Airglow.exe`** — Standalone portable Windows x64 executable.
- **`Airglow-2.6.1-windows-x64-portable.zip`** — Portable archive with `Airglow.exe`, `airglow.ico`, `README.md` and `LICENSE`.
- **`SHA256SUMS.txt`** — SHA-256 checksums.

---

**Website & guides:** [airglowrgb.com](https://airglowrgb.com/) · [Download & install guide](https://airglowrgb.com/download/) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
