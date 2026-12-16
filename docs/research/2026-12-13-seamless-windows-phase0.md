<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Seamless windows, phase 0: what exists on the real machine (2026-12-13)

For [the seamless windows plan](../superpowers/plans/2026-12-12-seamless-windows.md), phase 0. Two boots of the
customer's desktop on 8 hosted CPUs, with test programs added to the run's image only (scratch job scripts, not in
git): run `20261213-023832` and run `20261213-024436`. Each boot had:

- two `redwindow` windows at layer 0;
- `beringia-capture` on one of them;
- `windowlist`;
- `ax-probe`;
- the CPU Metal plugin's label trace (`b9b23c7`).

Statements without a run or file:line are marked unverified.

## Task 0.1: Route C V1 on the real machine

- **capture-agent (one window through the capture ring to gpud, `BERINGIA_CAPTURE_SINK=1`).**
  - On the first boot the agent found no device. `tools/macos/beringia-capture.m` matched the class
    `BeringiaMetalAccelerator`, which on the customer's boot (Metal on the display) steps aside for the display
    accelerator (`kexts/BeringiaFramebuffer/BeringiaAccelerator.cpp:1227-1230`).
  - Fixed in `40adaf0`: the agent now matches the IOAccelerator with `BeringiaRingDevice`, as the Metal client does
    (`gpu/dxg/src/xr_ring.c:56-61`).
  - Second boot: TCC preflight=1 with the path grant. One 640x400 window, 60 s, 2178 frames, `avg_fps=36.1`, no queue
    or send drops, 7 "other" completions. gpud's `CAPTURE ... dropped=0 acks=2178`.
  - The gate asks for 55 frames a second: **not met**, the same order as the display acceptance test's capture
    (26.8-37.8).
- **capture-presenter (relay and presenter on Windows, two windows): not run yet.**

## Task 0.2: where the frames come from

- **S1 (ScreenCaptureKit), its cost.** `sample WindowServer 3 1` while the agent captured and after it ended (second
  boot):
  - the main thread's idle wait (`mach_msg2_trap`) fell from 587 to 413 samples of about 2,000;
  - 214 samples were under `WSCapture`, about 11% of the main thread, for one small window at 36 frames a second.
- **S3 (take each window's texture from the remote Metal device), labels.**
  - SkyLight annotates a window surface's Metal backing with `"(wid = %x, sid = %x)"`
    (`generate_layers_for_window_surfaces` calls `MetalBackingSetAnnotationData` with the window's number and owner
    after `MetalIOAccelBackingCreate`; ghidra-dump `SkyLight/__ZL35generate_layers_for_window_surfaces...c:843-856`;
    the format string at 0x7ff8092c7b6e in 25A353's dyld cache).
  - **The annotation does not reach our device as a label.** The plugin logged every label set on its objects that
    names a window (`XCM WLABEL`): none in either boot, among 117 and 182 labels. The labels it does see are
    WindowServer's and CoreAnimation's own (`com.apple.coreanimation.iosurface`, `surface-pool`, `menubar.text`,
    `com.apple.CoreDisplay.iosurface`).
  - Still open for S3:
    - the client calls `SLSGetSurfaceList` and `SLSGetSurfaceFrontBufferID` (a MIG call to WindowServer, message
      0x7713) look like a map from a window's surfaces to their front buffers; whether that buffer id is an IOSurface
      id, and the calls' exact arguments, are not read yet (unverified);
    - the plugin knows the IOSurface of every texture WindowServer makes over one (`XcmTexture::_iosurface`).
- **S2 (`SLContentStream`, `WSCaptureStream`): not read yet.**

### S3 continued: the surfaces of windows (runs `20261213-035826`, `20261213-040402`, `20261213-042057`)

- **WindowServer's own drawables.**
  - Each `redwindow` test window has an IOSurface of its own size in WindowServer: `CA Whippet Drawable`, RGBA16F.
  - Its attached values name no window. It is made again on a resize (832x544 for an 800x500 window).
  - In the composite pass WindowServer draws it with a matrix in vertex slot 2 whose translation is the window's
    origin: `-0.5,-0.5` on a 1280x800 screen is (320, 200), the window list's `bounds=640x400@320,200`.
  - The scissor rectangles of those draws are the parts of the window not covered by another window.
- **A real application's window.**
  - TextEdit's window (603x509 at 118,58, the window list) comes to WindowServer as an IOSurface of exactly 603x509.
    WindowServer takes it as a texture labelled `com.apple.coreanimation.iosurface` (43 times in the run) and once as
    `flatten-surface`. That is a surface the application renders, not a Whippet Drawable.
  - The trace followed only `com.apple.coreanimation.surface` labels and stops after 200 others. So the draws of this
    surface, and the surfaces of the Finder window (920x436) and Calculator (230x408), are not in the log yet.
  - Next: follow the draws of `com.apple.coreanimation.iosurface` surfaces too, without the cap, and match their
    place and size with the window list for each application window.

## Task 0.3: window metadata and control

- `windowlist` in the user's session lists 28 windows with owner, layer, alpha, on-screen flag and bounds (first boot).
  The two test windows are layer 0; Control Center's menu bar items are layer 25, Notification Center's widgets a large
  negative layer, the Dock 20, the menu bar 24.
- `ax-probe` as an Aqua LaunchAgent, its path granted Accessibility (second boot):
  - trusted;
  - raise 130.9 ms, frontmost 150.6 ms after the call;
  - move 0.9 ms;
  - minimize and restore 0.2 ms;
  - resize -25200 and close -25212 on the test window (`redwindow` is borderless: no close button, not resizable; an
    ordinary application's window is unverified).
  - Started by the console channel's root daemon (`launchctl asuser`), the same binary was not trusted (first boot): the
    grant applies to a process launchd starts in the session.
- `ax-probe` on TextEdit's window, a window with a title bar (run `20261213-042057`). Every step succeeded:
  - raise 189.4 ms, frontmost 357.7 ms after the call;
  - move 0.8 ms;
  - resize 73.8 ms, to 700x460;
  - minimize 0.6 ms, restore 4.4 ms;
  - close 54.3 ms: the application had no window left.

## Task 0.4: the target of input

- `struct beringia_input_event` (`xnu/include/beringia/abi.h:202-210`) is type, code, x, y, buttons, down and a time:
  no window.
- `kexts/BeringiaInput` is a HID tablet and keyboard: an event goes to whatever is under the pointer or has the key
  focus in macOS.
- A click on a Windows window reaches its macOS window when that window is in front at the same place. So:
  - raise it first (150 ms by AX, above), or keep macOS's order the same as Windows';
  - no change to the event format is needed for that.

## Task 0.5: data and copies

One frame on Route C V1 is copied six times by the CPU and uploaded once:

1. `tools/macos/beringia-capture.m:643` (IOSurface to a buffer);
2. `:259` (into the ring);
3. `gpu/remote/capture_surface.c:336` (ring to slot);
4. `gpu/remote/viewer_link2.c:599` (slot to the relay's shared memory);
5. `tools/winview/vail_relay2.c:474` (to the Windows section);
6. `tools/winview/window_manager.cpp:361-364` (section to the window's buffer);
7. the upload: `UpdateSubresource`, `:369`.

A 1080p BGRA frame is 8,294,400 bytes: four such windows at 60 frames a second are about 12 GB a second of copying.
