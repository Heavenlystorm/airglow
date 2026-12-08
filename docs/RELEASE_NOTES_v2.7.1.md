# Airglow 2.7.1 — Smoother Screen ambience, config repair

Airglow 2.7.1 is a small reliability release on top of [2.7.0](https://github.com/Heavenlystorm/airglow/releases/tag/v2.7.0). Screen ambience no longer slows down the lighting and fan loop, one bad config value no longer resets all your settings, and cooling recordings no longer cause stutters.

## Screen ambience no longer holds up lighting and fans

- **Screen capture now runs on a separate background thread.** Screen ambience copies a scaled-down version of your desktop about 20 times a second. Each copy takes about 25–45 ms. Until now that ran on the same thread that renders LED frames and steers the fans, and the thread only has about 33 ms per frame. So with Screen ambience on, frames came late and every other effect step was delayed. The engine now just picks up the newest copy, which takes well under 0.1 ms.
- The look is unchanged: same 20 captures per second, same smoothing, same colour boost. The capture thread sleeps while no zone uses Screen ambience.

## One bad setting no longer resets your whole config

Until now, a single value Airglow didn't recognise in `config.json` made the whole file count as unreadable. Airglow then started with default settings. That could happen after going back to an older version that doesn't know a newer effect, or after a typo in a hand edit.

- **Airglow now repairs just the entry it can't read.** A setting goes back to its default, a missing value is filled in from the defaults, and an unreadable zone, profile or rule is removed. Everything else stays: your design, zones, profiles, curves and automations.
- **A banner names each change**, for example *"reset scene.effect to default (unknown variant `…`)"*.
- **Your original file is kept**, saved next to it as `config.json.pre-repair-<time>`. Copy it back if you upgrade again.
- A file that isn't valid JSON at all is still handled as before: it is backed up as `config.json.corrupt-<time>` and Airglow starts with defaults.

## Cooling recordings no longer cause stutters

- **Recording checkpoints are saved on a separate background thread.** Before, every save during a cooling recording stopped the lighting and fan loop while the history was written and flushed to disk. With a full history (12 recordings, about 11 MB) that took around 30 ms on a fast SSD, roughly one skipped frame every 15 seconds. The engine now spends about 1 ms handing the data over.
- Only the newest checkpoint is written if saves pile up. Starting, stopping and deleting a recording still wait for their save, and quitting Airglow finishes any pending save first, so nothing recorded is lost.

## Also fixed

- The notice shown when `config.json` can't be read at startup no longer has a run of spaces in the middle of a sentence.

## Downloads

- **`Airglow.exe`** — Standalone portable Windows x64 executable.
- **`Airglow-2.7.1-windows-x64-portable.zip`** — Portable archive with `Airglow.exe`, `airglow.ico`, `README.md` and `LICENSE`.
- **`SHA256SUMS.txt`** — SHA-256 checksums.

---

**Website & guides:** [airglowrgb.com](https://airglowrgb.com/) · [Download & install guide](https://airglowrgb.com/download/) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
