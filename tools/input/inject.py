#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""
inject.py: drive Beringia's synthetic keyboard, absolute pointer and wheel from Linux.

Writes fixed-size struct beringia_input_event records to /dev/beringia-input
(the ring the hosted kernel drains through BERINGIA_CALL_INPUT_READ).  The
layout is struct beringia_input_event in native/include/beringia/abi.h:

    u32 type, u32 code, s32 x, s32 y, u32 buttons, u32 down, u64 timestamp

A scroll record (type 3) carries wheel deltas in x (right > 0) and y (away from
the user, up > 0), 120 per notch.

Usage:
    inject.py key a                 tap 'a' (press + release)
    inject.py key a down            hold 'a'
    inject.py key a up              release 'a'
    inject.py key lshift down       hold the left shift modifier
    inject.py text "Hello 1"        type a string (US layout)
    inject.py move 0.5 0.6          move to 50% / 60% of the screen
    inject.py move 640 400          move to raw coordinates 0..32767
    inject.py click                  left click
    inject.py click right down      hold the right button
    inject.py click right up        release it
    inject.py scroll down 5         turn the wheel 5 notches towards you (the page moves down
                                    with macOS's "natural" scrolling off, as image patch gui-user sets it)
    inject.py scroll up 0.5         half a notch away from you (fractions add up in the kext)
    inject.py scroll left 2         tilt the wheel left (also: right)
    inject.py raw 1 0x04 0 0 0 1    raw record: type code x y buttons down

Options:
    -d DEV / --device DEV   default $BERINGIA_INPUT_DEV, else the instance's device
    -i N / --instance N     instance N's device (docs/adr/0009-two-instances.md): /dev/beringia-input for 0,
                            /dev/beringia-inputN for N >= 1; default $BERINGIA_INSTANCE, else 0
    -n / --dry-run          print the 32-byte records instead of writing
    --delay MS              down/up gap for taps and text (default 25 ms)

Only the Linux side parses names; the ring and the kext see HID usages.
"""
import os
import stat
import struct
import sys
import time

KEEP = 0xFFFFFFFF
EVENT = struct.Struct("<IIiiIIQ")
TYPE_KEY = 1
TYPE_POINTER = 2
TYPE_SCROLL = 3
NOTCH = 120          # scroll units per wheel notch
SCROLL = {"up": (0, 1), "down": (0, -1), "left": (-1, 0), "right": (1, 0)}   # direction -> (x, y) sign
BUTTONS = {"left": 1, "right": 2, "middle": 4}


def instance_suffix(n=None):
    """The device suffix of instance n (default $BERINGIA_INSTANCE): "" for instance 0, as before, else the number."""
    n = str(os.environ.get("BERINGIA_INSTANCE", "") if n is None else n) or "0"
    if not n.isdigit():
        raise SystemExit("not an instance number: %s" % n)
    return "" if int(n) == 0 else str(int(n))


def input_device(n=None):
    return "/dev/beringia-input" + instance_suffix(n)

# Keyboard/Keypad page (0x07) usages.  The kext passes them to IOHIDDevice as
# report bytes; IOHIDEventDriver maps them to macOS keycodes.
CHARS = {
    "1": 0x1E, "2": 0x1F, "3": 0x20, "4": 0x21, "5": 0x22, "6": 0x23,
    "7": 0x24, "8": 0x25, "9": 0x26, "0": 0x27, "\n": 0x28, "\x1b": 0x29,
    "\b": 0x2A, "\t": 0x2B, " ": 0x2C, "-": 0x2D, "=": 0x2E, "[": 0x2F,
    "]": 0x30, "\\": 0x31, ";": 0x33, "'": 0x34, "`": 0x35, ",": 0x36,
    ".": 0x37, "/": 0x38,
}
SHIFTED = {
    "!": 0x1E, "@": 0x1F, "#": 0x20, "$": 0x21, "%": 0x22, "^": 0x23,
    "&": 0x24, "*": 0x25, "(": 0x26, ")": 0x27, "_": 0x2D, "+": 0x2E,
    "{": 0x2F, "}": 0x30, "|": 0x31, ":": 0x33, '"': 0x34, "~": 0x35,
    "<": 0x36, ">": 0x37, "?": 0x38,
}
NAMED = {
    "enter": 0x28, "return": 0x28, "esc": 0x29, "escape": 0x29,
    "backspace": 0x2A, "tab": 0x2B, "space": 0x2C, "capslock": 0x39,
    "f1": 0x3A, "f2": 0x3B, "f3": 0x3C, "f4": 0x3D, "f5": 0x3E, "f6": 0x3F,
    "f7": 0x40, "f8": 0x41, "f9": 0x42, "f10": 0x43, "f11": 0x44, "f12": 0x45,
    "insert": 0x49, "home": 0x4A, "pageup": 0x4B, "delete": 0x4C,
    "end": 0x4D, "pagedown": 0x4E, "right": 0x4F, "left": 0x50,
    "down": 0x51, "up": 0x52, "numlock": 0x53,
    "ctrl": 0xE0, "control": 0xE0, "lctrl": 0xE0,
    "shift": 0xE1, "lshift": 0xE1,
    "alt": 0xE2, "option": 0xE2, "lalt": 0xE2, "loption": 0xE2,
    "cmd": 0xE3, "command": 0xE3, "gui": 0xE3, "super": 0xE3, "win": 0xE3,
    "rctrl": 0xE4, "rshift": 0xE5, "ralt": 0xE6, "roption": 0xE6, "rcmd": 0xE7,
}
LSHIFT = 0xE1


def usage_for_char(ch):
    """(usage, needs_shift) for one US-layout character; raises KeyError."""
    if ch in CHARS:
        return CHARS[ch], False
    if ch in SHIFTED:
        return SHIFTED[ch], True
    if "a" <= ch <= "z":
        return 0x04 + (ord(ch) - ord("a")), False
    if "A" <= ch <= "Z":
        return 0x04 + (ord(ch) - ord("A")), True
    raise KeyError(ch)


def usage_for_name(name):
    key = name.lower()
    if len(key) == 1:
        return usage_for_char(key)[0]
    if key not in NAMED:
        raise KeyError(name)
    return NAMED[key]


def key_event(usage, down):
    return EVENT.pack(TYPE_KEY, usage, 0, 0, 0, 1 if down else 0, 0)


def pointer_event(x, y, buttons):
    return EVENT.pack(TYPE_POINTER, 0, x, y, buttons, 0, 0)


def scroll_event(dx, dy):
    """dx, dy in 120ths of a notch: right and away from the user (up) are positive."""
    return EVENT.pack(TYPE_SCROLL, 0, dx, dy, 0, 0, 0)


class Injector:
    def __init__(self, device, dry_run=False, delay_ms=25):
        self.device = device
        self.dry_run = dry_run
        self.delay = max(0, delay_ms) / 1000.0
        self.records = []

    def emit(self, record):
        if self.dry_run:
            self.records.append(record)
            return
        # O_WRONLY only: "wb" would create a regular file when the device node is missing (a run before the modules
        # load, or a tree whose module failed to register it), and every later write would silently go to that file
        # instead of the guest. A stale file also shadows the misc device on the next load, so the run looks deaf.
        fd = os.open(self.device, os.O_WRONLY | os.O_CLOEXEC)
        try:
            st = os.fstat(fd)
            if not stat.S_ISCHR(st.st_mode):
                raise SystemExit("inject.py: %s is not a character device (is beringia_host loaded? remove the file)"
                                 % self.device)
            n = os.write(fd, record)
            if n != len(record):
                raise SystemExit("inject.py: %s: short write (%d of %d)" % (self.device, n, len(record)))
        finally:
            os.close(fd)

    def tap_key(self, usage):
        self.emit(key_event(usage, True))
        time.sleep(self.delay)
        self.emit(key_event(usage, False))

    def key(self, name, action="tap"):
        usage = usage_for_name(name)
        if action == "down":
            self.emit(key_event(usage, True))
        elif action == "up":
            self.emit(key_event(usage, False))
        else:
            self.tap_key(usage)

    def text(self, s):
        shift = False
        for ch in s:
            usage, need = usage_for_char(ch)
            if need != shift:
                self.emit(key_event(LSHIFT, need))
                shift = need
            self.tap_key(usage)
        if shift:
            self.emit(key_event(LSHIFT, False))

    def move(self, a, b):
        fx, fy = float(a), float(b)
        if 0.0 <= fx <= 1.0 and 0.0 <= fy <= 1.0:
            x = round(fx * 32767)
            y = round(fy * 32767)
        else:
            x = max(0, min(32767, round(fx)))
            y = max(0, min(32767, round(fy)))
        self.emit(pointer_event(x, y, KEEP))

    def click(self, button="left", action="tap"):
        mask = BUTTONS[button.lower()]
        if action == "down":
            self.emit(pointer_event(-1, -1, mask))
        elif action == "up":
            self.emit(pointer_event(-1, -1, 0))
        else:
            self.emit(pointer_event(-1, -1, mask))
            time.sleep(self.delay)
            self.emit(pointer_event(-1, -1, 0))

    def scroll(self, direction, notches=1.0):
        """One record per notch, `delay` apart, as a wheel turns: macOS accelerates a fast turn."""
        sx, sy = SCROLL[direction.lower()]
        units = round(float(notches) * NOTCH)
        if units <= 0:
            raise SystemExit("inject.py: scroll needs a positive number of notches")
        while units > 0:
            step = min(units, NOTCH)
            self.emit(scroll_event(sx * step, sy * step))
            units -= step
            if units:
                time.sleep(self.delay)


def parse_args(argv):
    opts = {"dry_run": False, "delay": 25}
    device = instance = None
    args = list(argv)
    while args and args[0].startswith("-"):
        a = args.pop(0)
        if a in ("-d", "--device"):
            device = args.pop(0)
        elif a in ("-i", "--instance"):
            instance = args.pop(0)
        elif a in ("-n", "--dry-run"):
            opts["dry_run"] = True
        elif a == "--delay":
            opts["delay"] = int(args.pop(0))
        elif a in ("-h", "--help"):
            print(__doc__)
            sys.exit(0)
        else:
            raise SystemExit("inject.py: unknown option %s" % a)
    # an explicit -d wins, in whatever order; then -i; then $BERINGIA_INPUT_DEV, then $BERINGIA_INSTANCE's device
    if device is not None:
        opts["device"] = device
    elif instance is not None:
        opts["device"] = input_device(instance)
    else:
        opts["device"] = os.environ.get("BERINGIA_INPUT_DEV") or input_device()
    return opts, args


def main(argv):
    opts, args = parse_args(argv)
    if not args:
        print(__doc__)
        return 2
    inj = Injector(opts["device"], opts["dry_run"], opts["delay"])
    cmd, rest = args[0].lower(), args[1:]

    if cmd in ("key", "keydown", "keyup"):
        if not rest:
            raise SystemExit("inject.py: key needs a name")
        action = {"keydown": "down", "keyup": "up"}.get(cmd, "tap")
        if cmd == "key" and len(rest) > 1 and rest[1] in ("down", "up", "tap"):
            action = rest[1]
        inj.key(rest[0], action)
    elif cmd == "text":
        if not rest:
            raise SystemExit("inject.py: text needs a string")
        inj.text(" ".join(rest))
    elif cmd == "move":
        if len(rest) != 2:
            raise SystemExit("inject.py: move needs X Y")
        inj.move(rest[0], rest[1])
    elif cmd == "click":
        button = "left"
        action = "tap"
        if rest and rest[0].lower() in BUTTONS:
            button = rest.pop(0)
        if rest:
            if rest[0] not in ("down", "up", "tap"):
                raise SystemExit("inject.py: click action must be down/up")
            action = rest[0]
        inj.click(button, action)
    elif cmd == "scroll":
        if not rest or rest[0].lower() not in SCROLL or len(rest) > 2:
            raise SystemExit("inject.py: scroll up|down|left|right [NOTCHES]")
        inj.scroll(rest[0], rest[1] if len(rest) > 1 else 1)
    elif cmd == "raw":
        if len(rest) != 6:
            raise SystemExit("inject.py: raw TYPE CODE X Y BUTTONS DOWN")
        etype, code, x, y, buttons, down = (int(v, 0) for v in rest)
        inj.emit(EVENT.pack(etype, code, x, y, buttons, down, 0))
    elif cmd == "state":
        try:
            with open("/sys/class/misc/beringia-input/stats") as f:
                sys.stdout.write(f.read())
        except OSError as exc:
            print("inject.py: host stats unavailable: %s" % exc)
            return 1
    else:
        raise SystemExit("inject.py: unknown command %s" % cmd)

    if opts["dry_run"]:
        for i, rec in enumerate(inj.records):
            print("%2d: %s" % (i, rec.hex(" ")))
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except KeyError as exc:
        raise SystemExit("inject.py: no key named %s" % exc)
    except FileNotFoundError as exc:
        raise SystemExit("inject.py: no input device %s; /dev/beringia-input (instance N: /dev/beringia-inputN) exists "
                         "while beringia_host.ko (beringia_hostN.ko) is loaded" % exc.filename)
    except PermissionError as exc:
        raise SystemExit("inject.py: permission denied; run with access to %s" % exc.filename)
