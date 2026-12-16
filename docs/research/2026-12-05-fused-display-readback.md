<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Fused display readback ABI (2026-12-05)

Status: implementation contract for the `work-144hz` branch. Loopback tests and
the real T2 run pass (`docs/research/2026-12-05-t2-fused-display-run.md`); the
legacy `get_bytes + display_register` path remains the fallback and is still the
default for builds that do not define `XCM_DISPLAY_FUSED_DEFAULT`. Mode 2
(upload+register) extends the same opcode for the CPU-drawn direction; its
loopback tests pass and the T3 run records the real result.

## Purpose

The current display path reads the same remote texture twice: once in the
macOS plugin's `syncToIOSurface`, then again in gpud's
`display_register_impl`. The fused operation performs one GPU readback in the
serving process, registers those host-owned pixels, and returns the same bytes
to the locked guest IOSurface. A successful RPC therefore means both consumers
have the same completed CPU readback.

This is not a guest-physical-page alias and does not skip IOSurface CPU sync.
The first implementation may allocate a memfd per call; persistent slots and
viewer-link copy elimination are later, separately measured work.

## ABI numbering

The generator must not renumber the internal operations. Its wire order is:

```text
ordinary header operations except explicitly appended operations
OP_BUFFER_WRITE             = 147
OP_BUFFER_READ              = 148
OP_GET_BYTES_CHANGED        = 149
OP_xm2v_texture_display_readback = 150
OP_COUNT                    = 151
```

`OP_xm2v_texture_get_bytes = 27` and
`OP_xm2v_texture_display_register = 146` also have static assertions.
`XR_VERSION` stays 4. An old daemon answers unknown synchronous op 150 with a
zero status; the new client returns false and the plugin uses the legacy path.
An old guest works with a new daemon because all old opcodes are unchanged.

The operation is in `MANUAL` on both ends. An ordinary generated bool call is
asynchronous and cannot implement this contract.

## C interface

```c
bool xm2v_texture_display_readback(const Xm2vTexture *tex,
    void *out_bytes, uint32_t surface_id, uint64_t seed,
    uint32_t width, uint32_t height, uint32_t pixel_format,
    uint32_t bytes_per_row);
```

The local Rust implementation performs `get_bytes` into `out_bytes`; it has no
registration channel. Eligibility in the plugin is plane 0, BGRA, matching
surface/texture geometry and a nonzero surface id and stride. The seed is read
after the IOSurface write lock succeeds.

The opposite direction (CPU-drawn pixels that must reach both the remote
texture and the display image) uses the same opcode in mode 2:

```c
bool xm2v_texture_display_upload_register(const Xm2vTexture *tex,
    const void *bytes, uint32_t surface_id, uint64_t seed,
    uint32_t width, uint32_t height, uint32_t pixel_format,
    uint32_t bytes_per_row);
```

`xm2v_texture_display_upload_register` is a C entry point only: it is listed in
`ALIASES` in `gen.py`, so it gets no opcode of its own, no generated server
case and no renumbering of the existing operations. The local Rust export
performs the upload with `replace_region` and returns its result (it has no
registration channel). The ring client packs rows to `width * 4` and sends mode
2. The plugin calls it from `syncFromIOSurfaceIfNeeded` while holding the
IOSurface read lock; success replaces both the legacy `replace_region` and the
registration readback.

## Request

The body is 17 eight-byte slots followed by an optional hash tail:

```text
 0 texture id        1 bytes_per_row       2 bytes_per_image = 0
 3 x = 0             4 y = 0               5 z = 0
 6 width             7 height              8 depth = 1
 9 mip = 0          10 slice = 0          11 layout rowlen = width * 4
12 layout rows = height                    13 surface_id
14 seed             15 pixel_format = 'BGRA'
16 response mode: 0 = whole, 1 = changed pages, 2 = upload+register
```

The output pointer is never put on the wire. The packed layout is
`rowlen * height`; the owned readback layout is `bytes_per_row * height`.
Geometry, stride, mode, exact hash-tail length and a 256 MiB implementation
sanity bound are validated before allocation or GPU access.

Changed-page mode has `ceil(packed / 4096)` 64-bit hashes of the caller's
current packed pixels. As with `get_bytes`, large reads use this mode unless
`/var/tmp/xm2v-read-whole` exists; small reads and forced-whole reads use mode
0.

Mode 2's tail is the packed pixels themselves, `rowlen * height` bytes, with no
hash table. The server writes them into the remote texture with
`replace_region`, then passes the same bytes to the display-upload hook, which
writes them into a host-owned image and installs it with the same synchronous
registration ACK as mode 0/1. The client sends `rowlen == width * 4`; a padded
surface stride is packed before transmission.

## Response

Whole mode:

```text
uint64_t ok
uint8_t pixels[packed]       # only when ok != 0
```

Changed-page mode:

```text
uint64_t ok
repeated while bytes remain:
    uint64_t offset
    uint64_t length
    uint8_t bytes[length]    # padded to eight bytes
```

A changed-page success with no changes is only the eight-byte `ok`. The client
validates every record and the complete response length before returning
success. Padded row bytes and guard bytes outside the region's rows are not
written in the guest. Registration storage keeps its original stride; packing
for the response uses separate scratch memory when necessary.

Mode 2 returns only the eight-byte `ok`; the pixels travel in the request.
Success means both the texture upload and the display registration ACK
completed. A failure after the upload leaves the texture written but the
registration absent; the plugin's legacy fallback then performs the normal
registration readback, so PRESENT never uses an unacknowledged image.

## Registration ordering and failure

A fused gpud request uses `display_image_reg.reserved` as a nonzero sequence;
legacy registrations keep zero and remain asynchronous. After the supervisor
has installed and mapped the memfd it answers on the same full-duplex
socketpair with:

```c
struct display_image_ack {
    uint32_t ring;
    int32_t status;       /* zero only after the new image is installed */
    uint64_t sequence;
};
```

The serving thread waits for the matching sequence. A late ACK for another
sequence cannot complete the request. Timeout, EOF, malformed registration,
mapping failure or a mismatched ACK is a fused failure, not permission to
PRESENT against an older image. The plugin then performs the legacy readback
and registration before unlocking the IOSurface. A generic TCP server has no
registration channel and uses its overridable malloc/readback hooks instead.

The serving process owns its memfd mapping until the RPC response has been
packed and sent, then unmaps it. `bgr_gpud_image_register` transfers the fd
and closes the serving process's fd on every path. The supervisor owns the
received fd and its mapping through the existing image-table lifetime.

This registration ACK is distinct from the Windows buffer-consumption ACK and
from a future asynchronous CPU-flush/display-ready ACK.

## Required tests

1. Static opcode assertions: 27, 146, 147, 148, 149, 150 and 151.
2. Small whole response; large no-change, full-change and one-page-change
   responses; forced `/var/tmp/xm2v-read-whole` behavior.
3. Padded stride: row data matches, guest guards remain unchanged and the
   registered memfd retains its stride.
4. Exactly one GPU getbytes per fused call; legacy sync plus registration is
   the two-readback control.
5. Old daemon zero response causes the legacy fallback; old opcodes still
   work against the new daemon.
6. Invalid texture/surface/format/stride/size/mode/hash tail and readback
   failure return failure without leaking fds, mappings or response buffers.
7. Responses larger than the ring exercise the existing streaming transport.
8. The local Rust export writes pixels, so `-local` execution does not regress.
9. Delayed, duplicate, stale, failed and EOF registration ACKs cannot release
   a fused success; repeated frames cannot install the preceding memfd.
10. Real T2 uses a visible viewer and checks zero old/torn/zero frames before
    reporting performance.
11. Upload mode: dense and padded source rows reach the texture unchanged,
    the caller's guard bytes are untouched, and the upload export works both
    through the ring and against the local bridge.
12. An upload in a registration drop/EOF fault mode returns failure, and the
    legacy readback still returns the uploaded pixels; invalid texture,
    surface, format, stride and null bytes return false without a request.
13. Adding the upload entry point changes no opcode: the static assertions on
    27, 146, 147, 148, 149, 150 and 151 still hold.
