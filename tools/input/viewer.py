#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""viewer.py: a live window onto the hosted macOS, with its keyboard and pointer (WSLg or any X11/Wayland display).

Shows /dev/beringia-fb (the framebuffer macOS draws into) and sends this window's mouse moves, buttons, wheel and keys to
/dev/beringia-input as BeringiaInput records (struct beringia_input_event, native/include/beringia/abi.h; the same
records as `beringia input`, crates/cli/src/input.rs). It is the live view of the software display path (beringia
experiment, beringia demo chrome: no gpud); beringia-windows.exe shows gpud's. Run as root, because both devices are
root-only:

    sudo -E tools/input/viewer.py [--fps 15] [--scale 1.0] [--view-only] [--instance N]
    sudo tools/input/viewer.py --bench 20        no window: time 20 frame grabs and conversions, then exit

Keys are sent as US-layout HID usages by key position (Tk keysyms mapped to `beringia input`'s key names, below); the
Super/Windows key is Command, Alt is Option. Standard library only (python3-tk).
"""
import argparse
import os
import struct
import sys
import time

# struct beringia_input_event (native/include/beringia/abi.h): u32 type, u32 code, s32 x, s32 y, u32 buttons, u32 down,
# u64 timestamp
EVENT = struct.Struct("<IIiiIIQ")
TYPE_KEY = 1
TYPE_POINTER = 2
TYPE_SCROLL = 3
KEEP = 0xFFFFFFFF    # BERINGIA_INPUT_KEEP: the buttons as they are
NOTCH = 120          # BERINGIA_INPUT_WHEEL_NOTCH: scroll units per wheel notch

# Keyboard/Keypad page (0x07) usages, the key names of `beringia input` (crates/cli/src/input.rs)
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


def usage_for_name(name):
    """A key name's usage (one character: its key, shift not included); raises KeyError."""
    key = name.lower()
    if len(key) == 1:
        ch = key
        if ch in CHARS:
            return CHARS[ch]
        if ch in SHIFTED:
            return SHIFTED[ch]
        if "a" <= ch <= "z":
            return 0x04 + (ord(ch) - ord("a"))
        raise KeyError(ch)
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


def instance_suffix(n=None):
    """The device suffix of instance n (default $BERINGIA_INSTANCE): "" for instance 0, else the number."""
    n = str(os.environ.get("BERINGIA_INSTANCE", "") if n is None else n) or "0"
    if not n.isdigit():
        raise SystemExit("not an instance number: %s" % n)
    return "" if int(n) == 0 else str(int(n))


# instance N's devices (docs/adr/0009-two-instances.md; --instance, default $BERINGIA_INSTANCE): set in main()
FB = GEOMETRY = INPUT = None


def use_instance(n=None):
    global FB, GEOMETRY, INPUT
    sfx = instance_suffix(n)
    FB = "/dev/beringia-fb" + sfx
    GEOMETRY = "/sys/class/misc/beringia-fb%s/geometry" % sfx
    INPUT = os.environ.get("BERINGIA_INPUT_DEV") if n is None and os.environ.get("BERINGIA_INPUT_DEV") else \
        "/dev/beringia-input" + instance_suffix(n)


use_instance()

# Tk keysyms that differ from the key names.
KEYSYMS = {
    "Return": "return", "KP_Enter": "return", "BackSpace": "backspace", "Tab": "tab", "ISO_Left_Tab": "tab",
    "Escape": "escape", "space": "space", "Delete": "delete", "Insert": "insert", "Home": "home", "End": "end",
    "Prior": "pageup", "Next": "pagedown", "Up": "up", "Down": "down", "Left": "left", "Right": "right",
    "Caps_Lock": "capslock", "Shift_L": "lshift", "Shift_R": "rshift", "Control_L": "lctrl",
    "Control_R": "rctrl", "Alt_L": "lalt", "Alt_R": "ralt", "Meta_L": "cmd", "Meta_R": "rcmd",
    "Super_L": "cmd", "Super_R": "rcmd",
    "minus": "-", "equal": "=", "bracketleft": "[", "bracketright": "]", "backslash": "\\", "semicolon": ";",
    "apostrophe": "'", "grave": "`", "comma": ",", "period": ".", "slash": "/",
    # shifted keysyms: the key position is the unshifted one (Shift is its own key event)
    "exclam": "1", "at": "2", "numbersign": "3", "dollar": "4", "percent": "5", "asciicircum": "6",
    "ampersand": "7", "asterisk": "8", "parenleft": "9", "parenright": "0", "underscore": "-", "plus": "=",
    "braceleft": "[", "braceright": "]", "bar": "\\", "colon": ";", "quotedbl": "'", "asciitilde": "`",
    "less": ",", "greater": ".", "question": "/",
}
BUTTONS = {1: 1, 3: 2, 2: 4}    # Tk button number -> HID button bit (left, right, middle)
# X11 reports a wheel notch as a press of button 4 (up), 5 (down), 6 (left) or 7 (right); Tk 8.6 passes those on
WHEEL = {4: (0, NOTCH), 5: (0, -NOTCH), 6: (-NOTCH, 0), 7: (NOTCH, 0)}


def geometry():
    with open(GEOMETRY) as f:
        w, h, stride, fmt = f.read().split()
    if fmt != "xrgb8888":
        raise SystemExit("unsupported pixel format %s" % fmt)
    return int(w), int(h), int(stride)


class Frames:
    """Reads XRGB8888 frames and converts them to PPM (P6) bytes for Tk."""

    def __init__(self):
        self.w, self.h, self.stride = geometry()
        self.fd = os.open(FB, os.O_RDONLY)
        self.raw = bytearray(self.stride * self.h)
        self.rgb = bytearray(self.w * self.h * 3)
        self.header = b"P6 %d %d 255\n" % (self.w, self.h)

    def grab(self):
        view = memoryview(self.raw)
        done = 0
        while done < len(self.raw):
            n = os.preadv(self.fd, [view[done:]], done)
            if n <= 0:
                raise SystemExit("short read from %s" % FB)
            done += n
        src = self.raw if self.stride == self.w * 4 else b"".join(
            self.raw[y * self.stride:y * self.stride + self.w * 4] for y in range(self.h))
        self.rgb[0::3] = src[2::4]     # bytes are B, G, R, X
        self.rgb[1::3] = src[1::4]
        self.rgb[2::3] = src[0::4]
        return self.header + bytes(self.rgb)


class Input:
    def __init__(self, w, h, enabled):
        self.w, self.h = w, h
        self.fd = os.open(INPUT, os.O_WRONLY) if enabled else None
        self.buttons = 0
        self.down = set()

    def send(self, record):
        if self.fd is not None:
            os.write(self.fd, record)

    def move(self, x, y):
        x = min(max(x, 0), self.w - 1)
        y = min(max(y, 0), self.h - 1)
        self.send(pointer_event(x * 32767 // max(self.w - 1, 1), y * 32767 // max(self.h - 1, 1), KEEP))

    def button(self, number, down):
        if number in WHEEL:
            if down:
                self.send(scroll_event(*WHEEL[number]))
            return
        bit = BUTTONS.get(number)
        if not bit:
            return
        self.buttons = self.buttons | bit if down else self.buttons & ~bit
        self.send(pointer_event(-1, -1, self.buttons))

    def key(self, keysym, down):
        name = KEYSYMS.get(keysym, keysym)
        try:
            usage = usage_for_name(name)
        except KeyError:
            return
        if down == (usage in self.down):
            return                     # detectable auto-repeat (press, press, ...): send the press once
        # plain X/XWayland auto-repeat sends release/press pairs: they reach macOS as repeated taps, like key repeat
        (self.down.add if down else self.down.discard)(usage)
        self.send(key_event(usage, down))

    def release_all(self):
        for usage in list(self.down):
            self.send(key_event(usage, False))
        self.down.clear()
        if self.buttons:
            self.buttons = 0
            self.send(pointer_event(-1, -1, 0))


def bench(n):
    frames = Frames()
    t = time.monotonic()
    for _ in range(n):
        frames.grab()
    dt = (time.monotonic() - t) / n
    print("%dx%d: %.1f ms per frame (%.1f fps possible)" % (frames.w, frames.h, dt * 1000, 1 / dt))


def run(args):
    import tkinter as tk

    frames = Frames()
    inp = Input(frames.w, frames.h, not args.view_only)
    root = tk.Tk()
    root.title("Beringia %dx%d%s" % (frames.w, frames.h, " (view only)" if args.view_only else ""))
    label = tk.Label(root, borderwidth=0, highlightthickness=0, cursor="none" if not args.view_only else "")
    label.pack()
    state = {"image": None, "frames": 0, "since": time.monotonic()}
    # Tk scales images by whole numbers only: draw and map input with the same effective factor
    if args.scale >= 1:
        up, down = int(args.scale), 1
    else:
        up, down = 1, max(1, int(round(1 / args.scale)))
    zoom = up / down

    def refresh():
        try:
            data = frames.grab()
        except (OSError, SystemExit) as e:
            print("viewer: the framebuffer went away (%s); closing" % e, file=sys.stderr)
            root.destroy()
            return
        image = tk.PhotoImage(data=data, format="PPM")
        if up > 1:
            image = image.zoom(up)
        elif down > 1:
            image = image.subsample(down)
        label.configure(image=image)
        state["image"] = image
        state["frames"] += 1
        now = time.monotonic()
        if now - state["since"] >= 5:
            root.title("Beringia %dx%d - %.1f fps" % (frames.w, frames.h, state["frames"] / (now - state["since"])))
            state["frames"], state["since"] = 0, now
        root.after(max(1, int(1000 / args.fps)), refresh)

    if not args.view_only:
        def pos(e):
            return int(e.x / zoom), int(e.y / zoom)
        label.bind("<Motion>", lambda e: inp.move(*pos(e)))
        label.bind("<ButtonPress>", lambda e: (inp.move(*pos(e)), inp.button(e.num, True)))
        label.bind("<ButtonRelease>", lambda e: inp.button(e.num, False))
        # Tk 8.7 and later turn the wheel buttons into MouseWheel events, delta 120 per notch (up > 0)
        label.bind("<MouseWheel>", lambda e: inp.send(scroll_event(0, e.delta)))
        label.bind("<Shift-MouseWheel>", lambda e: inp.send(scroll_event(-e.delta, 0)))
        root.bind("<KeyPress>", lambda e: inp.key(e.keysym, True))
        root.bind("<KeyRelease>", lambda e: inp.key(e.keysym, False))
        root.bind("<FocusOut>", lambda e: inp.release_all())
    refresh()
    root.mainloop()
    inp.release_all()


def main():
    p = argparse.ArgumentParser(description=__doc__.strip().splitlines()[0])
    p.add_argument("--fps", type=float, default=15)
    p.add_argument("--scale", type=float, default=1.0, help="2 = double size, 0.5 = half size")
    p.add_argument("--view-only", action="store_true", help="do not send input")
    p.add_argument("--bench", type=int, metavar="N", help="time N frame conversions without a window")
    p.add_argument("--instance", metavar="N", help="instance N's display and input (default $BERINGIA_INSTANCE, else 0)")
    args = p.parse_args()
    if args.instance is not None:
        use_instance(args.instance)
    if args.scale <= 0 or args.fps <= 0:
        p.error("--scale and --fps must be positive")
    if args.bench:
        bench(args.bench)
    else:
        run(args)


if __name__ == "__main__":
    main()
