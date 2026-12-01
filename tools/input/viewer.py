#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""viewer.py: a live window onto the hosted macOS, with its keyboard and pointer (WSLg or any X11/Wayland display).

Shows /dev/beringia-fb (the framebuffer macOS draws into) and sends this window's mouse moves, buttons, wheel and keys to
/dev/beringia-input as BeringiaInput records (the same records as tools/input/inject.py). Run as root, because both
devices are root-only:

    sudo -E tools/input/viewer.py [--fps 15] [--scale 1.0] [--view-only] [--instance N]
    sudo tools/input/viewer.py --bench 20        no window: time 20 frame grabs and conversions, then exit

Keys are sent as US-layout HID usages by key position (Tk keysyms mapped through inject.py's tables); the Super/Windows
key is Command, Alt is Option. Standard library only (python3-tk).
"""
import argparse
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import inject  # noqa: E402  (the record format and key tables)

# instance N's devices (docs/adr/0009-two-instances.md; --instance, default $BERINGIA_INSTANCE): set in main()
FB = GEOMETRY = INPUT = None


def use_instance(n=None):
    global FB, GEOMETRY, INPUT
    sfx = inject.instance_suffix(n)
    FB = "/dev/beringia-fb" + sfx
    GEOMETRY = "/sys/class/misc/beringia-fb%s/geometry" % sfx
    INPUT = os.environ.get("BERINGIA_INPUT_DEV") if n is None and os.environ.get("BERINGIA_INPUT_DEV") else \
        inject.input_device(n)


use_instance()

# Tk keysyms that differ from inject.py's names.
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
WHEEL = {4: (0, inject.NOTCH), 5: (0, -inject.NOTCH), 6: (-inject.NOTCH, 0), 7: (inject.NOTCH, 0)}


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
        self.send(inject.pointer_event(x * 32767 // max(self.w - 1, 1), y * 32767 // max(self.h - 1, 1), inject.KEEP))

    def button(self, number, down):
        if number in WHEEL:
            if down:
                self.send(inject.scroll_event(*WHEEL[number]))
            return
        bit = BUTTONS.get(number)
        if not bit:
            return
        self.buttons = self.buttons | bit if down else self.buttons & ~bit
        self.send(inject.pointer_event(-1, -1, self.buttons))

    def key(self, keysym, down):
        name = KEYSYMS.get(keysym, keysym)
        try:
            usage = inject.usage_for_name(name)
        except KeyError:
            return
        if down == (usage in self.down):
            return                     # detectable auto-repeat (press, press, ...): send the press once
        # plain X/XWayland auto-repeat sends release/press pairs: they reach macOS as repeated taps, like key repeat
        (self.down.add if down else self.down.discard)(usage)
        self.send(inject.key_event(usage, down))

    def release_all(self):
        for usage in list(self.down):
            self.send(inject.key_event(usage, False))
        self.down.clear()
        if self.buttons:
            self.buttons = 0
            self.send(inject.pointer_event(-1, -1, 0))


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
        label.bind("<MouseWheel>", lambda e: inp.send(inject.scroll_event(0, e.delta)))
        label.bind("<Shift-MouseWheel>", lambda e: inp.send(inject.scroll_event(-e.delta, 0)))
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
