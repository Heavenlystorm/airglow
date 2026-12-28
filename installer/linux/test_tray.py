"""Exercise the packaged Linux StatusNotifierItem on a private Xvfb/D-Bus pair."""

import os
import re
import subprocess
import sys
import time
from pathlib import Path

import dbus
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib
from PIL import Image, ImageChops
from Xlib import X, display, error
from Xlib.protocol import event

WATCHER = "org.kde.StatusNotifierWatcher"
ITEM = "org.kde.StatusNotifierItem"
PROPERTIES = "org.freedesktop.DBus.Properties"


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def check_sandbox():
    env = os.environ
    work = Path(env["HOME"]).resolve().parent
    require(env.get("CI") == "true" and env.get("AIRGLOW_NO_HARDWARE") == "1"
            and work.parent == Path("/tmp").resolve()
            and re.fullmatch(r"airglow-tray\.\w{8}", work.name)
            and env.get("AIRGLOW_INSTANCE_TAG") == work.name, "Run via test-tray.sh")
    for key, sub in [("HOME", "home"), ("XDG_CONFIG_HOME", "config"),
                     ("XDG_RUNTIME_DIR", "run"), ("XAUTHORITY", "Xauthority")]:
        require(Path(env[key]).resolve() == work / sub, f"Unexpected {key}")
    links = Path("/proc/net/dev").read_text().splitlines()
    require(all(line.split(":")[0].strip() == "lo" for line in links if ":" in line)
            and not Path("/dev/bus/usb").exists() and not any(Path("/dev").glob("hidraw*")),
            "Run in an offline builder without USB or HID devices")
    parent = Path(f"/proc/{os.getppid()}/cmdline").read_bytes().decode().split("\0")[0]
    require(Path(parent).name == "dbus-run-session" and env.get("DBUS_SESSION_BUS_ADDRESS"),
            "Expected a new dbus-run-session")
    match = re.fullmatch(r"(:\d+)(?:\.0)?", env["DISPLAY"])
    require(match, "Expected local Xvfb")
    pid = int(Path(f"/tmp/.X{match.group(1)[1:]}-lock").read_text())
    argv = Path(f"/proc/{pid}/cmdline").read_bytes().decode().split("\0")
    require(Path(argv[0]).name == "Xvfb" and match.group(1) in argv and "-auth" in argv
            and argv[argv.index("-auth") + 1] == env["XAUTHORITY"], "Unexpected X server")
    return work


class Watcher(dbus.service.Object):
    """A minimal panel accepting either a service name or an object path."""

    def __init__(self, bus):
        super().__init__(bus, "/StatusNotifierWatcher")
        self.item = None
        self.items = dbus.Array([], signature="s")

    @dbus.service.method(WATCHER, in_signature="s", out_signature="", sender_keyword="sender")
    def RegisterStatusNotifierItem(self, service, sender=None):
        if service.startswith("/"):
            self.item = (sender, str(service))
        else:
            self.item = (str(service), "/StatusNotifierItem")
        name = "".join(self.item)
        self.items.append(name)
        self.StatusNotifierItemRegistered(name)

    @dbus.service.signal(WATCHER, signature="s")
    def StatusNotifierItemRegistered(self, name):
        pass

    @dbus.service.method(PROPERTIES, in_signature="s", out_signature="a{sv}")
    def GetAll(self, interface):
        return {"ProtocolVersion": dbus.Int32(0), "IsStatusNotifierHostRegistered": dbus.Boolean(True),
                "RegisteredStatusNotifierItems": self.items} if interface == WATCHER else {}

    @dbus.service.method(PROPERTIES, in_signature="ss", out_signature="v")
    def Get(self, interface, name):
        return self.GetAll(interface)[name]


def check_item(bus, address, pid):
    name, path = address
    daemon = bus.get_object("org.freedesktop.DBus", "/org/freedesktop/DBus", introspect=False)
    owner = daemon.GetConnectionUnixProcessID(name, dbus_interface="org.freedesktop.DBus",
                                              signature="s", timeout=5)
    require(owner == pid, "The registered item did not belong to Airglow")
    item = bus.get_object(name, path, introspect=False)
    props = item.GetAll(ITEM, dbus_interface=PROPERTIES, signature="s", byte_arrays=True, timeout=5)
    require(props["Id"] == "airglow" and props["Title"] == "Airglow"
            and props["IconName"] == "io.github.Heavenlystorm.Airglow", "Wrong tray identity")
    require(any(w == h == 32 and len(data) == 4096 and len(set(bytes(data))) > 8
                for w, h, data in props["IconPixmap"]), "Missing 32×32 ARGB icon")
    menu = bus.get_object(name, str(props["Menu"]), introspect=False)
    _, layout = menu.GetLayout(0, 1, ["label"], dbus_interface="com.canonical.dbusmenu",
                               signature="iias", timeout=5)
    labels = {str(child[1].get("label", "")) for child in layout[2]}
    require({"Open Airglow", "Quit Airglow"} <= labels, f"Incomplete tray menu: {labels}")
    print("Verified tray registration, owner PID, title, icon and menu")
    return item


def window(server, pid):
    atom = server.intern_atom("_NET_WM_PID")
    for win in server.screen().root.query_tree().children:
        try:
            if win.get_attributes().map_state != X.IsViewable or win.get_geometry().width < 390:
                continue
            owner = win.get_full_property(atom, X.AnyPropertyType)
            if owner and owner.value[0] == pid:
                return win
        except (error.BadWindow, error.BadDrawable):
            continue


def close_window(server, win):
    win.send_event(event.ClientMessage(
        window=win, client_type=server.intern_atom("WM_PROTOCOLS"),
        data=(32, [server.intern_atom("WM_DELETE_WINDOW"), X.CurrentTime, 0, 0, 0])))
    server.flush()


def fill_mask(frame, rgb):
    """Allow small raster differences while excluding text and tinted surfaces."""
    red, green, blue = ImageChops.difference(frame, Image.new("RGB", frame.size, rgb)).split()
    distance = ImageChops.lighter(red, ImageChops.lighter(green, blue))
    return distance.point(lambda n: 255 if n <= 6 else 0)


def button_rows(mask):
    # Look for several rows of solid button fill, never runs across a row break.
    pixels = mask.tobytes()
    return [y for y in range(mask.height)
            if b"\xff" * 60 in pixels[y * mask.width:(y + 1) * mask.width]]


def destination_visible(win, flag):
    """Distinguish navigation from simply revealing the previous dashboard."""
    if not win:
        return False
    try:
        geometry = win.get_geometry()
        w, h = geometry.width, geometry.height
        # Read only this process's window on the wrapper's 24-bit Xvfb display.
        if flag == "--arrange":
            x, y, width, height = 0, 0, w, min(h, 162)
        else:
            x, y, width, height = w // 2, 165, w // 2 - 30, min(h, 580) - 165
        image = win.get_image(x, y, width, height, X.ZPixmap, 0xFFFFFFFF)
    except (error.BadWindow, error.BadDrawable, error.BadMatch):
        return False
    frame = Image.frombytes("RGB", (width, height), image.data, "raw", "BGRX")
    if flag == "--arrange":
        # A fresh profile uses Chapters. The apricot Done button in the editor
        # is distinctive in both size and colour, even beside Cancel.
        # A narrow header wraps Done and Cancel onto a left-aligned row.
        for left in (w - 154, 145):
            done = fill_mask(frame.crop((left, 0, left + 144, height)), (255, 190, 148))
            bounds = done.getbbox()
            if (bounds and 55 <= bounds[2] - bounds[0] <= 78
                    and 20 <= bounds[3] - bounds[1] <= 38 and done.histogram()[255] > 825):
                return True
        return False
    # Overview also has white cards. Require the selected Lighting tab and a
    # separate navy primary action below it on the right-hand guide card.
    selected = button_rows(fill_mask(frame, (17, 47, 134)))
    primary = button_rows(fill_mask(frame, (11, 33, 73)))
    return len(selected) >= 5 and len(primary) >= 5 and selected[0] + 45 < primary[0]


def test_tray(app, work, server):
    DBusGMainLoop(set_as_default=True)
    bus = dbus.SessionBus()
    panel = Watcher(bus)
    bus.request_name(WATCHER, dbus.bus.NAME_FLAG_DO_NOT_QUEUE)
    require(bus.get_name_owner(WATCHER) == bus.get_unique_name(), "Unable to own watcher")
    context = GLib.MainContext.default()
    process = subprocess.Popen([app, "--background"], cwd=work)

    def wait(label, condition, stable=0.0):
        deadline = time.monotonic() + 24
        since = None
        while time.monotonic() < deadline:
            while context.pending():
                context.iteration(False)
            require(process.poll() is None, f"Airglow exited while waiting for {label}")
            result = condition()
            if result:
                since = since or time.monotonic()
                if time.monotonic() - since >= stable:
                    return result
            else:
                since = None
            time.sleep(0.025)
        raise TimeoutError(f"Timed out waiting for {label}")

    def visible():
        return window(server, process.pid)

    try:
        address = wait("StatusNotifierItem registration", lambda: panel.item)
        item = check_item(bus, address, process.pid)
        wait("a hidden background launch", lambda: not visible(), stable=1.2)
        item.Activate(0, 0, dbus_interface=ITEM, signature="ii", timeout=5)
        win = wait("activation to open the window", visible, stable=0.6)
        require(not destination_visible(win, "--arrange"), "Tray activation already looks like Arrange")
        close_window(server, win)
        wait("close to tray", lambda: not visible(), stable=0.5)
        print("Verified hidden startup, tray activation and close to tray")
        # Exercise the desktop shortcut while hidden, then switch to the guide
        # while visible. Both routes must go to the original process.
        for flag in ["--arrange", "--setup-guide"]:
            subprocess.run([app, flag], cwd=work, check=True, timeout=5)
            wait(f"primary window to display {flag}", lambda: destination_visible(visible(), flag),
                 stable=0.35)
            other = "--setup-guide" if flag == "--arrange" else "--arrange"
            require(not destination_visible(visible(), other), f"Ambiguous navigation to {flag}")
        close_window(server, visible())
        wait("guide to close to tray", lambda: not visible(), stable=0.5)
        print("Verified Arrange lighting and Setup guide in the existing instance")
        panel.remove_from_connection()
        bus.release_name(WATCHER)
        win = wait("recovery after the tray host disappeared", visible, stable=0.6)
        close_window(server, win)
        require(process.wait(timeout=20) == 0, "Airglow did not exit cleanly without a tray")
        print("Verified watcher-loss recovery and clean exit")
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()


if __name__ == "__main__":
    scratch = check_sandbox()
    connection = display.Display(os.environ["DISPLAY"])
    try:
        test_tray(sys.argv[1], scratch, connection)
    finally:
        connection.close()
