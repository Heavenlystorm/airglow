#!/usr/bin/env python3
"""Read three pre-detection outputs from a locally built Qt trial in an already isolated Linux VM."""

import argparse
import ctypes
import errno
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from ownership import AFTER, BRIDGE_DIGEST, DETECT
from source import STABLE, TRIAL, check, verify

# These exact files were reviewed for startup order, static CLI exits, and
# the implementation that writes registered rules to stdout before discovery.
STARTUP = "68017cb020cefcba0d62ecd64663e65c8cfa2c38ada96df47626b1fff7a33ffa"
REVIEW = {
    "stable": (STABLE, BRIDGE_DIGEST,
               "ccc66140600d00571daf4b4bf757de04be201c2efcf4aa80d289a85d0fd344af",
               "56bc27df7c7fdc347961ae5110008577db92cb39c61fbb19ddd5b3670291d416"),
    "candidate": (TRIAL, AFTER,
                  "e9ada4a8c8a77ead6400c078d023fb8f5d5e3c0bea7353a7ce7c124ffa8b32e1",
                  "ee63a58cc85a4d886c241ff45960ba269845a85aff44cca3ea65c978873377fb"),
}
# Default deny, including sockets, device ioctl, io_uring and mount syscalls.
# The static registration constructors create an idle background thread.
ALLOW = """read write close pread64 readv writev lseek fstat newfstatat statx openat access faccessat faccessat2
readlink readlinkat getcwd getdents64 fcntl mmap mprotect madvise mremap munmap brk
arch_prctl set_tid_address set_robust_list rseq prlimit64 getrandom getuid geteuid getgid getegid
getpid getppid gettid getresuid getresgid getgroups sched_getaffinity uname sysinfo
rt_sigaction rt_sigprocmask rt_sigreturn sigaltstack clock_gettime clock_nanosleep gettimeofday
nanosleep futex clone clone3 sched_yield restart_syscall wait4 waitid execve exit exit_group""".split()
CANARY = r"""
#include <errno.h>
#include <stdio.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <unistd.h>
int main(void) {
    if (!getuid() || !geteuid() || !getgid()) return 9;
    const char *paths[] = {"/dev/null","/dev/bus","/dev/port","/dev/i2c-0","/dev/hidraw0",
        "/sys/bus","/proc/1","/run","/mnt/c","/usr/bin/sh","/root","/home/config",NULL};
    for (int i=0; paths[i]; ++i) if (access(paths[i],F_OK)==0) return 10;
    if (socket(AF_INET,SOCK_STREAM,0) != -1 || errno != EPERM) return 11;
    if (socket(AF_UNIX,SOCK_DGRAM,0) != -1 || errno != EPERM) return 12;
    if (ioctl(-1, FIONREAD, NULL) != -1 || errno != EPERM) return 13;
    puts("isolated");
    return 0;
}
"""


def write_filter(fd):
    lib = ctypes.CDLL("libseccomp.so.2")
    pointer, integer, unsigned = ctypes.c_void_p, ctypes.c_int, ctypes.c_uint
    lib.seccomp_init.argtypes = [unsigned]
    lib.seccomp_init.restype = pointer
    lib.seccomp_syscall_resolve_name.argtypes = [ctypes.c_char_p]
    lib.seccomp_rule_add.argtypes = [pointer, unsigned, integer, unsigned]
    lib.seccomp_export_bpf.argtypes = [pointer, integer]
    lib.seccomp_release.argtypes = [pointer]
    lib.seccomp_release.restype = None
    ctx = lib.seccomp_init(0x00050000 | errno.EPERM)  # SCMP_ACT_ERRNO
    check(ctx, "Cannot create seccomp filter")
    try:
        for name in ALLOW:
            number = lib.seccomp_syscall_resolve_name(name.encode())
            check(number >= 0 and lib.seccomp_rule_add(ctx, 0x7fff0000, number, 0) == 0,
                  f"Cannot allow required syscall {name}")
        check(lib.seccomp_export_bpf(ctx, fd) == 0, "Cannot export seccomp filter")
    finally:
        lib.seccomp_release(ctx)


def sandbox(binary, libs, *flags):
    with tempfile.TemporaryFile() as filt:
        fd = filt.fileno()
        write_filter(fd)
        filt.seek(0)
        cmd = [
            "/usr/bin/bwrap", "--die-with-parent", "--new-session", "--unshare-all", "--unshare-user",
            "--disable-userns", "--cap-drop", "ALL", "--uid", str(os.getuid()), "--gid", str(os.getgid()),
            "--ro-bind", "/usr/lib", "/usr/lib", "--ro-bind", "/usr/lib64", "/usr/lib64",
            "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64",
            "--ro-bind", str(libs), "/bridge", "--ro-bind", str(binary), "/probe",
            "--dir", "/dev", "--dir", "/sys", "--dir", "/proc", "--dir", "/home", "--dir", "/tmp",
            "--remount-ro", "/", "--clearenv", "--setenv", "HOME", "/home", "--setenv", "TMPDIR", "/tmp",
            "--setenv", "QT_QPA_PLATFORM", "offscreen", "--setenv", "LD_LIBRARY_PATH", "/bridge",
            "--setenv", "AIRGLOW_NO_HARDWARE", "1", "--setenv", "LANG", "C",
            "--seccomp", str(fd), "--", "/probe", *flags,
        ]
        result = subprocess.run(cmd, pass_fds=(fd,), stdin=subprocess.DEVNULL, capture_output=True, timeout=12)
        check(result.returncode == 0 and not result.stderr,
              f"Isolated probe failed ({result.returncode}): {result.stderr[:500]!r}")
        return result.stdout


def inspect(variant, tree, build, prefix, out):
    check(sys.platform == "linux" and os.uname().machine == "x86_64", "Requires x86-64 Linux")
    check(os.geteuid() and os.getegid() and os.environ.get("AIRGLOW_NO_HARDWARE") == "1",
          "Run unprivileged with AIRGLOW_NO_HARDWARE=1")
    check([s.split(":")[0].strip() for s in Path("/proc/net/dev").read_text().splitlines() if ":" in s]
          == ["lo"], "Use a separate, offline network namespace")
    check(not any(Path(p).exists() for p in ("/sys/bus", "/dev/bus", "/dev/port", "/mnt/c"))
          and not list(Path("/dev").glob("hidraw*")) and not list(Path("/dev").glob("i2c-*")),
          "Device mounts must be hidden in the outer build environment")
    revision, detector, cli, manager = REVIEW[variant]
    for path, digest in [(DETECT, detector), ("startup/main_FreeBSD_Linux_MacOS.cpp", STARTUP),
                         ("cli.cpp", cli), ("DetectionManager.cpp", manager)]:
        verify(tree / path, digest)
    app = build / "openrgb"
    check(app.is_file() and not app.is_symlink() and (build / "Makefile").is_file(), "Expected a Qt build")
    makefile = (build / "Makefile").read_text(encoding="utf-8")
    projects = [line.partition(":")[2].strip() for line in makefile.splitlines() if line.startswith("# Project:")]
    check(len(projects) == 1 and (build / projects[0]).resolve() == tree / "OpenRGB.pro"
          and "-DHID_HOTPLUG_ENABLED=1" in makefile and "-lhidapi-hotplug-hidraw" in makefile,
          "Qt project path or private HID configuration mismatch")
    check(not out.is_relative_to(Path(__file__).resolve().parents[2]), "Keep results outside the repository")
    libs = prefix / "lib"
    check((libs / "libhidapi-hotplug-hidraw.so.0").is_file(), "Missing private HID prefix")
    with tempfile.TemporaryDirectory() as work:
        canary = Path(work) / "check"
        subprocess.run(["cc", "-x", "c", "-", "-o", str(canary)], input=CANARY.encode(), check=True, timeout=20)
        check(sandbox(canary, libs) == b"isolated\n", "Syscall or device isolation failed")
    info = {"revision": revision, "elf_sha256": hashlib.sha256(app.read_bytes()).hexdigest(),
            "static_stdout_sha256": {}}
    outputs = {}
    version = b"OpenRGB 1.1+ (git)," if variant == "candidate" else b"OpenRGB 1.1,"
    for flag, text in [("version", version), ("help", b"Usage: OpenRGB"),
                       ("print-udev-rules", b"OpenRGB udev rules")]:
        output = sandbox(app, libs, "--nodetect", "--noautoconnect", "--" + flag)
        check(text in output, f"Unexpected {flag} output")
        outputs[flag] = output
        info["static_stdout_sha256"][flag] = hashlib.sha256(output).hexdigest()
    for label in (b"Corsair K70 PRO MINI WIRELESS Black", b"Corsair K70 PRO MINI WIRELESS White",
                  b"NZXT Kraken 2024 Plus", b"NZXT RGB & Fan Controller (six-channel)"):
        check((label in outputs["print-udev-rules"]) == (variant == "candidate"),
              "Unexpected detector set in linked executable")
    verify(app, info["elf_sha256"])
    out.mkdir(parents=True, exist_ok=False)
    for name, output in outputs.items():
        (out / (name + ".txt")).write_bytes(output)
    (out / "capture.json").write_text(json.dumps(info, indent=2) + "\n", encoding="utf-8")
    print(f"Checked {variant} under Bubblewrap and seccomp. Wrote three static outputs to {out}.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("variant", choices=REVIEW)
    for name in ("source", "build", "prefix", "out"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    inspect(args.variant, args.source.resolve(), args.build.resolve(), args.prefix.resolve(), args.out.resolve())
