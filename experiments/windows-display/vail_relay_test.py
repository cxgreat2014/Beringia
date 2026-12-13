#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Exercise viewer-link -> system WSLg VAIL -> native no-trigger presenter."""
import argparse
import pathlib
import queue
import subprocess
import sys
import threading
import time


def first_line(process, timeout):
    lines = queue.Queue(maxsize=1)

    def read():
        try:
            lines.put(process.stdout.readline())
        except Exception as error:  # Preserve the launcher error in the test log.
            lines.put(f"launcher read error: {error}\n")

    thread = threading.Thread(target=read, daemon=True)
    thread.start()
    try:
        return lines.get(timeout=timeout)
    except queue.Empty:
        return ""


def launch(command):
    return subprocess.Popen(
        command,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        encoding="utf-8",
        errors="replace",
    )


def finish(process, timeout):
    try:
        output, _ = process.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        return "process did not exit before the test timeout\n", None
    return output, process.returncode


def capture_window(path, delay, result):
    window_dc = memory_dc = bitmap = None
    try:
        import ctypes
        from ctypes import wintypes
        from PIL import Image

        class BitmapInfoHeader(ctypes.Structure):
            _fields_ = [
                ("size", wintypes.DWORD), ("width", wintypes.LONG), ("height", wintypes.LONG),
                ("planes", wintypes.WORD), ("bit_count", wintypes.WORD),
                ("compression", wintypes.DWORD), ("size_image", wintypes.DWORD),
                ("x_ppm", wintypes.LONG), ("y_ppm", wintypes.LONG),
                ("colors_used", wintypes.DWORD), ("colors_important", wintypes.DWORD),
            ]

        class RgbQuad(ctypes.Structure):
            _fields_ = [("blue", wintypes.BYTE), ("green", wintypes.BYTE),
                        ("red", wintypes.BYTE), ("reserved", wintypes.BYTE)]

        class BitmapInfo(ctypes.Structure):
            _fields_ = [("header", BitmapInfoHeader), ("colors", RgbQuad * 1)]

        time.sleep(delay)
        user32 = ctypes.windll.user32
        gdi32 = ctypes.windll.gdi32
        user32.SetProcessDPIAware()
        user32.GetWindowDC.restype = wintypes.HDC
        user32.GetWindowDC.argtypes = [wintypes.HWND]
        user32.PrintWindow.argtypes = [wintypes.HWND, wintypes.HDC, wintypes.UINT]
        user32.PrintWindow.restype = wintypes.BOOL
        user32.ReleaseDC.argtypes = [wintypes.HWND, wintypes.HDC]
        user32.ReleaseDC.restype = ctypes.c_int
        gdi32.CreateCompatibleDC.restype = wintypes.HDC
        gdi32.CreateCompatibleDC.argtypes = [wintypes.HDC]
        gdi32.CreateCompatibleBitmap.restype = wintypes.HBITMAP
        gdi32.CreateCompatibleBitmap.argtypes = [wintypes.HDC, ctypes.c_int, ctypes.c_int]
        gdi32.SelectObject.restype = wintypes.HGDIOBJ
        gdi32.SelectObject.argtypes = [wintypes.HDC, wintypes.HGDIOBJ]
        gdi32.GetDIBits.argtypes = [wintypes.HDC, wintypes.HBITMAP, wintypes.UINT, wintypes.UINT,
                                    wintypes.LPVOID, wintypes.LPVOID, wintypes.UINT]
        gdi32.DeleteObject.argtypes = [wintypes.HGDIOBJ]
        gdi32.DeleteDC.argtypes = [wintypes.HDC]
        hwnd = user32.FindWindowW("BeringiaWinview144", None)
        if not hwnd:
            raise RuntimeError("native viewer window was not found")
        user32.ShowWindow(hwnd, 9)  # SW_RESTORE; do not depend on foreground focus.
        rect = wintypes.RECT()
        if not user32.GetWindowRect(hwnd, ctypes.byref(rect)):
            raise RuntimeError("GetWindowRect failed")
        client = wintypes.RECT()
        origin = wintypes.POINT()
        if not user32.GetClientRect(hwnd, ctypes.byref(client)) or not user32.ClientToScreen(hwnd, ctypes.byref(origin)):
            raise RuntimeError("GetClientRect/ClientToScreen failed")
        width, height = rect.right - rect.left, rect.bottom - rect.top
        if width <= 0 or height <= 0:
            raise RuntimeError("invalid viewer dimensions")
        window_dc = user32.GetWindowDC(hwnd)
        if not window_dc:
            raise RuntimeError("GetWindowDC failed")
        memory_dc = gdi32.CreateCompatibleDC(window_dc)
        bitmap = gdi32.CreateCompatibleBitmap(window_dc, width, height)
        if not memory_dc or not bitmap:
            raise RuntimeError("CreateCompatibleDC/Bitmap failed")
        old_bitmap = gdi32.SelectObject(memory_dc, bitmap)
        if not user32.PrintWindow(hwnd, memory_dc, 2):  # PW_RENDERFULLCONTENT
            raise RuntimeError("PrintWindow failed")
        info = BitmapInfo()
        info.header.size = ctypes.sizeof(BitmapInfoHeader)
        info.header.width = width
        info.header.height = -height  # top-down BGRA rows
        info.header.planes = 1
        info.header.bit_count = 32
        info.header.compression = 0  # BI_RGB
        pixels = ctypes.create_string_buffer(width * height * 4)
        rows = gdi32.GetDIBits(memory_dc, bitmap, 0, height, pixels, ctypes.byref(info), 0)
        gdi32.SelectObject(memory_dc, old_bitmap)
        if rows != height:
            raise RuntimeError(f"GetDIBits returned {rows}/{height} rows")
        image = Image.frombuffer("RGBA", (width, height), pixels, "raw", "BGRA", 0, 1).convert("RGB")
        left, top = origin.x - rect.left, origin.y - rect.top
        client_width, client_height = client.right - client.left, client.bottom - client.top
        if left < 0 or top < 0 or client_width <= 0 or client_height <= 0 or \
                left + client_width > width or top + client_height > height:
            raise RuntimeError("client rectangle lies outside the captured window")
        image = image.crop((left, top, left + client_width, top + client_height))
        extrema = image.getextrema()
        if all(low == 0 and high == 0 for low, high in extrema):
            raise RuntimeError("PrintWindow produced an all-black image")
        image.save(path)
        result.append(f"saved {path} size={image.size} extrema={extrema}")
    except Exception as error:
        result.append(f"capture failed: {error}")
    finally:
        if bitmap:
            gdi32.DeleteObject(bitmap)
        if memory_dc:
            gdi32.DeleteDC(memory_dc)
        if window_dc and hwnd:
            user32.ReleaseDC(hwnd, window_dc)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--viewer", required=True, help="Native winview-vail.exe path, usually a UNC path")
    parser.add_argument("--relay", required=True, help="Linux vail-relay path inside the user distro")
    parser.add_argument("--feed", help="Linux vail-feed path; omit with --real-link")
    parser.add_argument("--real-link", help="Existing gpud viewer-link socket shared through /mnt/wslg")
    parser.add_argument("--connect-timeout", type=int, default=60)
    parser.add_argument("--out", required=True)
    parser.add_argument("--vm", required=True)
    parser.add_argument("--distro", default="Ubuntu-24.04")
    parser.add_argument("--port", type=int, default=47839)
    parser.add_argument("--seconds", type=int, default=10)
    parser.add_argument("--fps", type=int, default=144)
    parser.add_argument("--capture-compat", action="store_true")
    parser.add_argument("--screenshot", action="store_true", help="Capture the native window")
    parser.add_argument("--screenshot-delay", type=float, default=5)
    args = parser.parse_args()
    if args.seconds < 1 or args.seconds > 300 or args.fps < 1 or args.fps > 240:
        parser.error("seconds must be 1..300 and fps must be 1..240")
    if not args.real_link and not args.feed:
        parser.error("--feed is required unless --real-link is supplied")
    if args.real_link and args.feed:
        parser.error("--feed and --real-link are mutually exclusive")
    if args.connect_timeout < 1 or args.connect_timeout > 3600:
        parser.error("connect-timeout must be 1..3600")
    if args.screenshot_delay < 0 or args.screenshot_delay > args.seconds:
        parser.error("screenshot-delay must be between zero and seconds")
    out = pathlib.Path(args.out)
    out.mkdir(parents=True, exist_ok=False)
    # WSL creates /wslg as a shared tmpfs before forking the user distro. A Unix
    # socket there is visible in both distributions; VAIL itself is mounted only
    # by WSLGd in the system distribution.
    socket = args.real_link or f"/mnt/wslg/beringia-vail-relay-test-{args.port}.sock"
    feed_command = [] if args.real_link else [
        "wsl.exe", "-d", args.distro, "--", args.feed, socket, str(args.seconds + 5), str(args.fps),
    ]
    system_relay = "/mnt/wslg/distro" + args.relay
    relay_command = [
        "wsl.exe", "--system", "-d", args.distro, "-u", "wslg", "--",
        system_relay, "--mount", "/mnt/shared_memory", "--link", socket,
        "--port", str(args.port), "--vm", args.vm,
        "--connect-timeout", str(args.connect_timeout),
        "--attach-timeout", str(args.connect_timeout),
    ]
    feed_output = relay_output = viewer_output = ""
    screenshot_result = []
    screenshot_thread = None
    feed_code = relay_code = viewer_code = None
    feed = relay = None
    try:
        if args.real_link:
            feed_code = 0
            feed_output = f"using real viewer-link: {socket}\n"
        else:
            feed = launch(feed_command)
            feed_output = first_line(feed, 15)
            if not feed_output.startswith("vail-feed: READY"):
                raise RuntimeError("fake viewer-link did not become ready")
        relay = launch(relay_command)
        relay_output = first_line(relay, args.connect_timeout + 35)
        ready = next((line for line in relay_output.splitlines() if line.startswith("VAIL_RELAY_READY ")), "")
        if not ready:
            raise RuntimeError("VAIL relay did not become ready")
        fields = dict(field.split("=", 1) for field in ready.split()[1:] if "=" in field)
        object_path = fields["path"]
        viewer_command = [
            args.viewer, "--seconds", str(args.seconds), "--refresh", "144",
            "--vail", object_path, "--vail-control", str(args.port), "--vm", args.vm,
            "--vail-no-trigger",
        ]
        if args.capture_compat:
            viewer_command.append("--capture-compat")
        if args.screenshot:
            screenshot_thread = threading.Thread(
                target=capture_window, args=(out / "vail-screen.png", args.screenshot_delay, screenshot_result), daemon=True)
            screenshot_thread.start()
        try:
            completed = subprocess.run(
                viewer_command,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=args.seconds + 35,
            )
            viewer_output = completed.stdout
            viewer_code = completed.returncode
        except subprocess.TimeoutExpired as error:
            viewer_output = (error.stdout or "") + "\nviewer timeout\n"
    except Exception as error:
        viewer_output += f"test orchestration error: {error}\n"
    if screenshot_thread is not None:
        screenshot_thread.join(timeout=10)
    if relay is not None:
        remaining, relay_code = finish(relay, 45)
        relay_output += remaining
    if feed is not None:
        remaining, feed_code = finish(feed, args.seconds + 45)
        feed_output += remaining
    if viewer_code != 0 or relay_code != 0 or feed_code != 0:
        failed = True
    else:
        # STOP may legitimately leave the newest, never-read slot owned. Ownership
        # prevents reuse while running; it does not require fake ACKs at teardown.
        failed = (
            "result=0" not in relay_output
            or "ack_rejected=0" not in relay_output
            or "ACK failures 0" not in viewer_output
            or "VAIL_RELAY_DONE published=0 " in relay_output
        )
    if args.screenshot and (not screenshot_result or not screenshot_result[0].startswith("saved ")):
        failed = True
    screenshot_output = "\n".join(screenshot_result)
    report = (
        f"feed command: {feed_command!r}\nrelay command: {relay_command!r}\n"
        f"feed exit: {feed_code}\nrelay exit: {relay_code}\nviewer exit: {viewer_code}\n"
        f"--- feed ---\n{feed_output}\n--- relay ---\n{relay_output}\n--- viewer ---\n{viewer_output}"
        f"\n--- screenshot ---\n{screenshot_output}\n"
    )
    (out / "relay-fake.log").write_text(report, encoding="utf-8")
    for output in (feed_output, relay_output, viewer_output):
        for line in output.splitlines():
            if line.startswith(("vail-feed:", "VAIL_RELAY_", "winview: RESULT", "winview: VAIL", "winview: backbuffer")):
                print(line)
    print(f"RELAY_TEST_OUT {out}")
    if screenshot_output:
        print(f"RELAY_SCREENSHOT {screenshot_output}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
