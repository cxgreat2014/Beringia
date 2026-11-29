<!-- SPDX-License-Identifier: APSL-2.0 -->
# BeringiaInput

A synthetic keyboard and absolute pointer for the hosted macOS: one `IOHIDDevice` (`BeringiaHIDDevice`) matched on
`IOResources`, whose report descriptor has a 6-key-rollover keyboard (report ID 1) and an absolute pointer with three
buttons and X/Y in 0..32767 (report ID 2, the shape of QEMU's usb-tablet). Apple's `IOHIDEventDriver` (its plugin is in
`scripts/kc/full-system.kexts`) matches the keyboard interface, parses the descriptor and turns the reports into events
for `IOHIDSystem` and WindowServer.

Input comes from Linux: a program writes 32-byte `struct beringia_input_event` records to `/dev/beringia-input`
(`host/input.c`; `tools/input/inject.py` types keys and text, moves and clicks), and the kext takes them every 8 ms
with `BERINGIA_CALL_INPUT_READ` (call 36, `xnu/include/beringia/abi.h`) into one physically contiguous request page,
then sends a full keyboard or pointer report per record. Without the `beringia_hc` boot argument (or with a loader that
answers -ENOSYS) the device exists and stays idle.

    kexts/BeringiaInput/build.sh     # $BERINGIA_BUILD/kexts/BeringiaInput/BeringiaInput.kext
    scripts/kc/build-full.sh         # the full-system KC with it

Design notes and alternatives (a fake USB device, posting into IOHIDSystem directly): the P2 input analysis of
2026-11-28.
