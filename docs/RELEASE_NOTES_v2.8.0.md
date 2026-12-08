# Airglow 2.8.0 — Fan auto-tune

Airglow 2.8.0 adds **Auto-tune** to the Fans page. It measures your own fans under your own game or benchmark, then proposes a curve that is as quiet as it can be without running warmer. Builds on [2.7.1](https://github.com/Heavenlystorm/airglow/releases/tag/v2.7.1).

## Fan auto-tune

Open **Fans** and click **Start auto-tune** in the new Auto-tune card under the curve chart. A run has two parts:

1. **Fan speed test (about a minute).** Airglow steps each fan that reports RPM from 100% down to 20%. It notes where the fan stops spinning and the speed it needs to start again. From that it picks the lowest safe speed: a little above the stop point and the restart point, and never under the 20% safety floor.
2. **Under load (about 10–20 minutes).** When the card asks, start a game or benchmark and leave it running. Airglow steps the fans down from 100% and waits at each step until temperatures settle. It looks for the **quiet knee**: the speed below which another 10% of fan speed cools less than 1 °C.

When the run finishes:

- The proposed curve shows as a **dashed line** on the chart, labelled *Tuned (proposed)*.
- It is saved as a new **Tuned** curve next to Silent, Balanced and Performance, on the Fans page, the Overview and the tray's **Fan Curves** menu.
- **Nothing changes until you apply it.** Click **Apply Tuned curve**, or pick Tuned like any other curve. You can still drag its points afterwards.
- The card lists what was measured: each fan's RPM at every step, where it stopped and restarted, the temperature at each speed under load, and the resulting curve.

### Safety

- **The run stops at 85 °C** or if the sensors stop reporting.
- **Your fans always go back to your own curve** when a run finishes, stops or is cancelled. **Cancel** works at any time.
- **If the load drops** (you quit the game or it goes to a menu), the run pauses and waits for you, and gives up after 5 minutes.
- If a run stops at 85 °C or gives up after a pause, and at least two speeds were already measured under load, it still proposes a curve, marked as partial. That curve keeps one step of extra fan speed below the point where it got too hot.
- The 90 °C emergency override and the 20% safety floor stay active the whole time. Pumps are never part of a tune.
- Fans that report no RPM (an empty header, or a fan without a speed wire) can't be stop-tested. They get the same lowest speed as the tested fans, and the card says so.

## Also improved

- In a narrow window the Fans page header now puts the curve presets on their own line, so all of them stay visible.

## Downloads

- **`Airglow.exe`** — Standalone portable Windows x64 executable.
- **`Airglow-2.8.0-windows-x64-portable.zip`** — Portable archive with `Airglow.exe`, `airglow.ico`, `README.md` and `LICENSE`.
- **`SHA256SUMS.txt`** — SHA-256 checksums.

---

**Website & guides:** [airglowrgb.com](https://airglowrgb.com/) · [Download & install guide](https://airglowrgb.com/download/) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
