"""Private Xvfb driver for test-layouts.sh. No installed Airglow profile is used."""

import json
import os
import re
import subprocess
import sys
import time
from contextlib import contextmanager
from pathlib import Path

from PIL import ImageChops, ImageGrab, ImageStat
from Xlib import X, display, error
from Xlib.ext import xtest
from Xlib.protocol import event


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def check_sandbox():
    """Reject direct invocations against an existing X11 or Wayland desktop."""
    env = os.environ
    require(env.get("CI") == "true" and env.get("AIRGLOW_NO_HARDWARE") == "1"
            and env.get("AIRGLOW_PREVIEW") == "1", "Run via CI=true bash test-layouts.sh")
    work = Path(env["HOME"]).resolve().parent
    require(work.parent.parent == Path("/tmp").resolve()
            and re.fullmatch(r"airglow-layouts\.\w{8}", work.parent.name)
            and re.fullmatch(r"\d+x\d+", work.name),
            "Expected a new layout test directory")
    for key, sub in [("HOME", "home"), ("XDG_CONFIG_HOME", "config"),
                     ("XDG_RUNTIME_DIR", "run"), ("XAUTHORITY", "Xauthority")]:
        require(Path(env[key]).resolve() == work / sub, f"Unexpected {key}")
    match = re.fullmatch(r"(:\d+)(?:\.0)?", env["DISPLAY"])
    require(match, "Expected a local Xvfb display")
    name = match.group(1)
    pid = int(Path(f"/tmp/.X{name[1:]}-lock").read_text())
    argv = Path(f"/proc/{pid}/cmdline").read_bytes().decode().split("\0")
    require(Path(argv[0]).name == "Xvfb" and name in argv and "-auth" in argv
            and argv[argv.index("-auth") + 1] == env["XAUTHORITY"],
            "Display does not belong to this Xvfb instance")
    return work


def keyboard():
    # 87-key tenkeyless board with physical gaps and a separate arrow cluster.
    rows = [
        [0, 2, 3, 4, 5, 7, 8, 9, 10, 12, 13, 14, 15, 17, 18, 19],
        [*range(14), 17, 18, 19], [*range(14), 17, 18, 19],
        list(range(13)), [*range(12), 18], [0, 1, 2, 6, 10, 11, 12, 13, 17, 18, 19],
    ]
    leds = iter(range(87))
    cells = [next(leds) if c in row else -1 for row in rows for c in range(20)]
    return zone("Keyboard", "matrix", leds=87, rows=6, cols=20, map=cells, length=0.36)


def zone(name, shape, **params):
    layout = dict(shape=shape, x=0.8, y=0.5, angle=0.0, reverse=False, **params)
    return dict(id="preview-" + name.lower().replace(" ", "-"), name=name, enabled=True,
                color_order="GRB" if shape == "fans" else "RGB", layout=layout)


def fans(name, count):
    return zone(name, "fans", fans=count, leds_per_fan=12, size=0.12)


def strip(name, leds):
    return zone(name, "strip", leds=leds, length=0.23)


EXTERNAL = {"desk_left", "desk_right", "laptop", "handheld", "keyboard", "peripherals"}


def fixtures(preset):
    if preset in {"desk_left", "desk_right"}:
        return [keyboard(), strip("Mouse", 8), strip("Monitor", 48), strip("Desk strip", 60),
                fans("Front intake", 3), fans("Top radiator", 2), fans("Rear exhaust", 1), strip("GPU", 18)]
    if preset in {"mid_tower", "right_glass", "inverted", "open_bench"}:
        return [fans("Front intake", 3), fans("Top radiator", 2), fans("Rear exhaust", 1),
                fans("CPU pump", 1), strip("DDR5 memory", 12), strip("GPU edge", 24)]
    if preset in {"mini_itx", "vertical_itx", "horizontal"}:
        return [fans("Front intake", 2), fans("Top exhaust", 1), fans("Rear exhaust", 1),
                strip("GPU edge", 18), strip("RAM", 8)]
    return {
        "dual_chamber": [fans("Side intake", 3), fans("Top radiator", 3),
                         fans("Bottom intake", 3), fans("Rear exhaust", 1),
                         fans("CPU pump", 1), strip("DDR5 memory", 12), strip("GPU edge", 24)],
        "full_tower": [fans("Front intake", 4), fans("Top radiator", 3), fans("Rear exhaust", 1),
                       fans("Bottom intake", 3), fans("CPU pump", 1), strip("DDR5 memory", 12),
                       strip("GPU top", 24), strip("GPU bottom", 24)],
        "micro_atx": [fans("Front intake", 2), fans("Top exhaust", 2), fans("Rear exhaust", 1),
                      strip("GPU", 18), strip("RAM", 8)],
        "rackmount": [fans("Front intake", 4), fans("Rear exhaust", 2), strip("Top panel", 36),
                      strip("GPU", 20), strip("RAM", 10)],
        "keyboard": [keyboard()],
        "handheld": [strip("Left grip", 16), strip("Right grip", 16), strip("Display edge", 24)],
        "laptop": [keyboard(), strip("Display edge", 48), strip("Desk strip", 36), strip("Mouse", 8)],
        "peripherals": [keyboard(), strip("Mouse", 8), strip("Mousepad", 28),
                        strip("Monitor", 48), strip("Speakers", 12)],
    }[preset]


def wiring(zones):
    result = []
    for z in zones:
        layout = {k: v for k, v in z["layout"].items() if k not in {"x", "y", "angle", "size", "length"}}
        result.append((z["id"], z["name"], z["enabled"], z["color_order"], layout))
    return result


def mouse(*args):
    subprocess.run(["xdotool", *map(str, args)], check=True, timeout=4)


def changed_pixels(before, after, tolerance=12):
    diff = ImageChops.difference(before, after).convert("L")
    return sum(diff.histogram()[tolerance + 1:])


def verify_positions(preset, zones):
    positions = {z["name"]: z["layout"] for z in zones}
    centers = {(p["x"], p["y"]) for p in positions.values()}
    require(len(centers) == len(zones) and all(0 <= x <= 1.6 and 0 <= y <= 1 for x, y in centers),
            f"Unexpected {preset} positions: {centers}")
    if preset == "vertical_itx":
        # A quarter turn puts the intake across the top and the rear at the
        # bottom. A generic portrait tower or a stale landscape fit fails here.
        for name, x, y, angle in [("Front intake", 0.8, 0.14045, 0),
                                  ("Rear exhaust", 0.766925, 0.8619, 270)]:
            p = positions[name]
            require(abs(p["x"] - x) < 0.003 and abs(p["y"] - y) < 0.003 and p["angle"] == angle,
                    f"Unexpected {preset} anchor for {name}: {p}")


class Editor:
    def __init__(self, server, screen, binary, work, output):
        self.server = server
        self.root = server.screen().root
        self.screen = screen
        self.binary = binary
        self.work = work
        self.output = output
        self.config = work / "config/airglow/Preview/config.json"
        size = self.root.get_geometry()
        require((size.width, size.height) == screen, "Unexpected Xvfb resolution")

    def wait(self, label, check, seconds=24):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            require(self.process.poll() is None, f"Airglow exited while waiting for {label}")
            value = check()
            if value:
                return value
            time.sleep(0.10)
        raise TimeoutError(f"{self.screen}: timed out waiting for {label}")

    def window(self):
        atom = self.server.intern_atom("_NET_WM_PID")
        for win in self.root.query_tree().children:
            try:
                if win.get_attributes().map_state != X.IsViewable or win.get_geometry().width < 390:
                    continue
                owner = win.get_full_property(atom, X.AnyPropertyType)
                if owner and owner.value[0] == self.process.pid:
                    return win
                if not owner and "airglow" in str(win.get_wm_name()).lower():
                    return win
            except (error.BadWindow, error.BadDrawable):
                # Transient windows can close after query_tree returns.
                continue

    def capture(self):
        g = self.win.get_geometry()
        box = (g.x, g.y, g.x + g.width, g.y + g.height)
        require(min(box[:2]) >= 0 and box[2] <= self.screen[0] and box[3] <= self.screen[1],
                f"Window {box} extends beyond {self.screen}")
        # An explicit display disables ImageGrab's automatic desktop fallbacks.
        return ImageGrab.grab(bbox=box, xdisplay=os.environ["DISPLAY"]).convert("RGB")

    def header(self):
        # Chapters uses apricot for Done. Retain the Aurora blue anchor too.
        frame = self.capture()
        # A stacked header wraps Done and Cancel to a second, left-aligned row.
        for left in [frame.width - 146, 145]:
            crop = frame.crop((left, 66, left + 130, 162))
            pixels = crop.get_flattened_data() if hasattr(crop, "get_flattened_data") else crop.getdata()
            dots = [(i % crop.width, i // crop.width)
                    for i, (r, g, b) in enumerate(pixels)
                    if (r > 230 and 160 < g < 212 and 120 < b < 170)
                    or (b > 185 and g > 145 and g - r > 55)]
            if len(dots) > 825:
                return (left + sum(x for x, _ in dots) // len(dots),
                        66 + sum(y for _, y in dots) // len(dots))

    @contextmanager
    def launch(self, name):
        print(f"Testing {name} on {self.screen[0]}×{self.screen[1]}")
        self.win = None
        self.process = subprocess.Popen([self.binary, "--preview", "--arrange"], cwd=self.work)
        try:
            self.win = self.wait("Airglow window", self.window, 40)
            mouse("windowfocus", self.win.id)
            mouse("mousemove", 0, 0)
            self.wait("layout editor", self.header)
            g = self.win.get_geometry()
            require((g.width, g.height) == (min(1440, self.screen[0] - 28), min(900, self.screen[1] - 56)),
                    f"Unexpected launch geometry {g.width}×{g.height} on {self.screen}")
            if name == "keyboard":
                # Exercise the stacked inspector and include every control in the portrait image.
                mouse("windowmove", self.win.id, 14, 28)
                mouse("windowsize", self.win.id, g.width, self.screen[1] - 56)
                self.wait("portrait geometry", lambda: self.win.get_geometry().height == self.screen[1] - 56)
            # A mapped window may still show a transitional header before
            # winit starts handling pointer events. Anchor after that first paint.
            time.sleep(0.7)
            self.done_x, self.done_y = self.wait("Done button", self.header)
            # At unit scaling the 64 px rail becomes a 224 px sidebar at
            # 1180. The editor stacks below 798 px of usable content width.
            self.sidebar = 64 if g.width < 1180 else 224
            content_w = g.width - self.sidebar - 52 - (16 if g.width >= 960 else 0)
            self.stacked = content_w < 798
            self.fit_x = self.sidebar + (286 if self.stacked else 430)
            self.fit_y = self.done_y + (42 if self.stacked else 0)
            yield
            self.win.send_event(event.ClientMessage(
                window=self.win, client_type=self.server.intern_atom("WM_PROTOCOLS"),
                data=(32, [self.server.intern_atom("WM_DELETE_WINDOW"), X.CurrentTime, 0, 0, 0])))
            self.server.flush()
            require(self.process.wait(timeout=20) == 0, "Airglow did not shut down cleanly")
        except Exception:
            if self.win is not None and self.process.poll() is None:
                try:
                    self.capture().save(self.output / f"{name}-failure.png")
                except (error.BadWindow, error.BadDrawable, OSError, RuntimeError) as err:
                    print(f"Could not capture failure image: {err}", file=sys.stderr)
            raise
        finally:
            if self.process.poll() is None:
                self.process.kill()
                self.process.wait()

    def click(self, x, y, watch_hover=False):
        # Send ordinary XTEST input in root coordinates. Directed XSendEvent
        # clicks can be ignored by winit, and a press needs a frame before release.
        g = self.win.get_geometry()
        if watch_hover:
            box = (x - 30, y - 10, x + 30, y + 10)
            idle = self.capture().crop(box)
        # Enter the window, then move inside it. A single warp from the root
        # can yield only a cursor-enter event with no client-relative position.
        for offset in (-12, -6, -2, 0):
            xtest.fake_input(self.server, X.MotionNotify, root=self.root, x=g.x + x + offset, y=g.y + y)
            self.server.sync()
            time.sleep(0.06)
        p = self.win.query_pointer()
        require((p.win_x, p.win_y) == (x, y), f"Pointer missed target {x}, {y}")
        if watch_hover:
            def hover():
                if changed_pixels(idle, self.capture().crop(box), 5) > 200:
                    return True
                # A cursor-enter during startup can arrive before winit's
                # first position update. Keep moving within the actual control.
                for dx in (-2, 0):
                    xtest.fake_input(self.server, X.MotionNotify, root=self.root, x=g.x + x + dx, y=g.y + y)
                self.server.sync()
            self.wait("Auto-place hover", hover)
        xtest.fake_input(self.server, X.ButtonPress, 1)
        self.server.sync()
        time.sleep(0.35)
        xtest.fake_input(self.server, X.ButtonRelease, 1)
        self.server.sync()
        # Keep the pointer on its target until the caller observes a state
        # change. Software rendering can batch all three events into one frame.

    def auto_place(self):
        self.click(self.fit_x, self.fit_y, watch_hover=True)

    def finish(self, cancel=False):
        self.click(self.done_x - (75 if cancel else 0), self.done_y)
        self.wait("editor to close", lambda: not self.header())

    def saved(self, label, predicate):
        def check():
            if self.config.is_file():
                cfg = json.loads(self.config.read_text())
                if predicate(cfg):
                    return cfg
        try:
            return self.wait(label, check)
        except TimeoutError:
            if self.config.is_file():
                cfg = json.loads(self.config.read_text())
                print("Last saved preset:", cfg.get("pc_layout"))
            else:
                print("No preview config written")
            raise

    def run(self, presets):
        # Let the real app generate all defaults and native config schema.
        with self.launch("first-run"):
            self.auto_place()
            base = self.saved("first save", lambda c: c.get("pc_layout", {}).get("preset") == "mid_tower")
            self.finish()
        base.pop("window_state", None)
        # The mask below isolates blue LEDs from the case and labels. Keep the
        # fixture independent of the current preview preset and its animation.
        base["active_preset"] = None
        base["scene"]["params"].update(colors=[[45, 70, 255], [95, 98, 255]], speed=0)
        for preset in presets:
            zones = fixtures(preset)
            plan = dict(preset=preset, peripherals=preset in EXTERNAL, automatic=False)
            self.config.write_text(json.dumps(dict(base, zones=zones, pc_layout=plan)))
            with self.launch(preset):
                self.auto_place()
                saved = self.saved("placed zones", lambda c: c["zones"] != zones)
                require(saved.get("pc_layout") == plan, f"Preset lost: {preset}")
                require(wiring(saved["zones"]) == wiring(zones), f"Binding or LED map changed: {preset}")
                verify_positions(preset, saved["zones"])
                mouse("mousemove", 0, 0)
                self.screenshot(preset)
                self.finish()
            done = json.loads(self.config.read_text())
            require(done["zones"] == saved["zones"] and done["pc_layout"] == plan,
                    f"Done lost the saved layout for {preset}")
            if preset == "dual_chamber":
                self.verify_cancel(saved)
                print("  Saved layout survived reopen, an arrow nudge, a dropdown change and Cancel")
        require(not (self.work / "config/airglow/config.json").exists(), "Preview wrote a live profile")

    def verify_cancel(self, saved):
        with self.launch("cancel"):
            # First zone is selected on launch. Confirm the nudge reaches disk
            # before cancelling so an ignored keystroke cannot pass the test.
            x = saved["zones"][0]["layout"]["x"]
            mouse("key", "Right")
            self.saved("one arrow nudge", lambda c: abs(c["zones"][0]["layout"]["x"] - x - 0.02) < 0.001)
            # Use the actual preset picker and choose its first row. Waiting
            # on the menu's top two lines avoids racing the software renderer.
            px, py = self.fit_x - 155, self.fit_y
            menu_top = (px - 84, py + 18, px + 84, py + 62)
            closed = self.capture().crop(menu_top)
            self.click(px, py)
            self.wait("preset menu", lambda: changed_pixels(closed, self.capture().crop(menu_top)) > 100)
            self.click(px, py + 28)
            changed = self.saved("Mid tower from the dropdown",
                                 lambda c: c["pc_layout"]["preset"] == "mid_tower")
            require(wiring(changed["zones"]) == wiring(saved["zones"])
                    and changed["zones"] != saved["zones"], "Dropdown did not refit the same rig")
            self.finish(cancel=True)
            self.saved("cancel rollback", lambda c: c["zones"] == saved["zones"]
                       and c["pc_layout"] == saved["pc_layout"])
        restored = json.loads(self.config.read_text())
        require(restored["zones"] == saved["zones"] and restored["pc_layout"] == saved["pc_layout"],
                "Cancel did not survive shutdown")

    def screenshot(self, preset):
        g = self.win.get_geometry()
        w, h = g.width, g.height
        if self.stacked:
            top = self.done_y + 105
            height = min(425, max(224, round((w - self.sidebar - 52) * 0.56)))
            box = (self.sidebar + 32, top, w - 45, top + height)
        else:
            box = (self.sidebar + 46, self.done_y + 63, w - 370, h - 46)

        def settled():
            # Saving may finish before a software-rendered frame is presented.
            # Reject a blank stage or the original pile of
            # unplaced fixtures in the middle. Vertical towers fill the height
            # of the stage but legitimately leave empty space on either side.
            frame = self.capture()
            self.render_check = f"{preset} at {self.screen}"
            # Cancel and Auto-place use identical secondary buttons. Compare
            # their median fill on this very frame so glyphs, startup fades
            # and fractional placement cannot corrupt a single reference pixel.
            def fill(x, y):
                return ImageStat.Stat(frame.crop((x - 22, y - 10, x + 22, y + 10))).median

            idle = fill(self.done_x - 75, self.done_y)
            fit = fill(self.fit_x, self.fit_y)
            if max(abs(a - b) for a, b in zip(idle, fit)) > 5:
                self.render_check += f", hover or tooltip still visible ({fit} vs {idle})"
                return None
            stage = frame.crop(box)
            _, green, blue = stage.split()
            bright = blue.point(lambda x: 255 if x > 155 else 0)
            saturated = ImageChops.subtract(blue, green).point(lambda x: 255 if x > 40 else 0)
            mask = ImageChops.multiply(bright, saturated)
            if preset == "vertical_itx":
                # The initial overlapping strips run through the center. This
                # area is empty after placement, even with both fan sets lit.
                cx, cy = mask.width // 2, mask.height // 2
                radius = min(mask.width // 40, mask.height // 32)
                center = mask.crop((cx - 2 * radius, cy - radius, cx + 2 * radius, cy + radius))
                ghosts = center.histogram()[255]
                if ghosts > 20:
                    self.render_check += f", {ghosts} old LEDs still visible at the center"
                    return None
                mask = mask.rotate(90, expand=True)
            third = mask.width // 3
            for start in [0, mask.width - third]:
                part = mask.crop((start, 0, start + third, mask.height))
                lit = part.histogram()[255]
                self.render_check += f", section {start} has {lit} lit pixels"
                if lit < 100:
                    return None
            return frame

        try:
            frame = self.wait(f"visible placed LEDs on both sides of {preset}", settled)
        except TimeoutError:
            print(self.render_check)
            raise
        path = self.output / (preset.replace("_", "-") + ".png")
        frame.save(path)
        print(f"  {path.name}  {w}×{h}")


if __name__ == "__main__":
    work = check_sandbox()
    app, output, size, *cases = sys.argv[1:]
    server = display.Display(os.environ["DISPLAY"])
    try:
        Editor(server, tuple(map(int, size.split("x"))), app, work, Path(output)).run(cases)
    finally:
        server.close()
