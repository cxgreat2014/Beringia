<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Route C path coverage audit (2026-12-05)

Status: answers "which components on the product path still lack reverse-engineered
source, and which of them actually matter". This note records component names, public
symbol names and the TCC database schema only. No Apple binary, decompiled pseudocode
or dump is committed; the corpus stays outside git at the usual paths.

## Scope

Two paths were walked component by component:

- **Full-screen Path B**: WindowServer/Metal -> XnuCpuMetal plugin -> remote ring ->
  gpud -> dzn/metal2vulkan -> WSL dxgkrnl -> Windows D3D12 -> native presenter.
- **Route C (C1/C2)**: capture agent -> ScreenCaptureKit -> replayd -> SkyLight
  `SLContentStream`/`WSCaptureStream`/`CaptureSurfaceSW` -> IOSurface -> capture ring
  -> gpud surface registry -> VAIL v2 section -> Windows presenter.

For every component the question was: is there source (repo or open source), a Ghidra
corpus (symbol-applied pseudocode), or neither; and if neither, is its implementation
needed to design or verify the chosen path.

## Coverage result

| Component | Role on the path | Corpus | Verdict |
|---|---|---|---|
| SkyLight | window list, capture streams, compositor, TCC checks, display transactions | 14,918 functions | covered; key functions read |
| WindowServer | launcher only | 24 functions | covered |
| ScreenCaptureKit | public `SCStream` client | 1,279 functions | covered |
| replayd | SCK server side (`SCCaptureSession` -> `SLContentStream`) | 3,658 functions | covered |
| TCC.framework | authorization client API | 622 functions (added this round) | covered |
| tccd | authorization daemon, prompts, TCC.db | 371 targeted functions (added this round) | covered; schema and check path read |
| ReplayKit / ReplayKitMacHelper | recording/sharing sessions | 1,247 / 269 | not needed for window capture |
| IOSurface / IOSurfaceKext / AppleParavirtIOSurface | shared surfaces | 639 / 2,158 / 556 | covered |
| Metal, MetalTools, QuartzCore, CoreDisplay, IOKit, IOGraphicsFamily, AppleParavirt* | full-screen timebase and display transactions | dumped | covered; verified by T1-T6 |
| dzn / metal2vulkan / dxgkrnl | GPU translation and WSL transport | open source | covered |
| Beringia host/loader/kexts/gpud/presenter | the local chain | repository source | covered |
| CoreMedia `FigRemoteQueue` | replayd -> SCK-client IOSurface transport | **no dump** | not on the chosen path |
| CoreVideo `CVPixelBuffer`, CoreMedia `CMSampleBuffer` | SCK output buffers | **no dump** | public API only |
| RunningBoardServices / launchd / libxpc | process launch and IPC | **no dump** | public system interfaces |
| Windows D3D12 runtime / NVIDIA driver | final present | **closed** | API-level verification only |
| msrdc / WSLg | Path A debug viewer | **closed** | not the product path |

## Why the three undumped Apple pieces are not blockers

### FigRemoteQueue

`FigRemoteQueueSender*` and `FigRemoteQueueReceiver*` appear in replayd's symbol list,
but the symbols are not exported by CoreMedia, MediaToolbox or CoreVideo in this
build (extracted symbol tables contain zero matches). It is the private shared-memory
transport that carries IOSurfaces from replayd back to the public SCK client.

Route C does not need to implement it:

- **C1** uses the public `SCStream` API, which owns that transport below us; the agent
  gets a `CMSampleBuffer` and calls `CVPixelBufferGetIOSurface`.
- **C2** replaces replayd with a direct `SLContentStream` in the agent; SkyLight's
  `SLContentStream` is built on `SLDisplayStream`, and the display-stream client
  receives frames through `CGYDisplayStreamFrameAvailable` / `SLDisplayStreamStart`,
  not through FigRemoteQueue.

It matters only if we later want to replace replayd's XPC delivery with our own copy
of the same transport; that is not in C1-C3.

### CVPixelBuffer / CMSampleBuffer

The agent only uses the public getters (`CMSampleBufferGetImageBuffer`,
`CVPixelBufferGetIOSurface`, geometry/row-bytes accessors). No private layout is
assumed; forcing BGRA and an explicit color space keeps the frame path simple.

### RunningBoardServices / launchd / libxpc

The capture agent is launched by launchd and speaks to SCK over the public API. Those
interfaces are documented; their internals do not change the protocol or the budget.

## Closed Windows pieces

- **D3D12 runtime and the NVIDIA driver** are closed; every Present-side claim is made
  from measurements (G3 synthetic, T2-T6 runs, `beringia-winview` results), not from
  reading the driver.
- **msrdc / WSLg** is closed and is only the Path A debug viewer (about 60 Hz, no
  exact frame ACK). The product presenter (VAIL v2 + D3D flip) is our own code on top
  of documented Win32/D3D interfaces.

Neither is a reverse-engineering gap that blocks Route C; they are validation targets.

## TCC: the one real gap, now covered

### SkyLight and replayd

- `SLSRequestScreenCaptureAccess` calls `SLSTCCService::requestAccess`, which uses the
  TCC framework (`TCCAccessRequest`) with service `kTCCServiceScreenCapture`.
- The server-side gate is `checkScreenCaptureTCCAllowedForAuditToken` /
  `directScreenCaptureIsAllowedForAuditToken`; `WSCallerHasDirectScreenCaptureAllowed`
  additionally accepts WindowServer-internal callers through a cached process right.
  This is why C3 (inside WindowServer) is not subject to the user TCC prompt, and why
  it is also more dangerous.
- replayd uses `SCProcessUtility::getTCCAccessCheckForServiceName:auditToken:options:`
  and carries a `hasTCC` flag into `SCCaptureSession`; `RPClient` also has
  `hasEntitlementToSkipTCC` for system clients.

### tccd database

The daemon embeds the schema. The system database path is
`/Library/Application Support/com.apple.TCC/TCC.db` (a user database exists under
`~/Library`). The `access` table columns are:

```text
service, client, client_type, auth_value, auth_reason, auth_version, csreq,
policy_id, indirect_object_identifier_type, indirect_object_identifier,
indirect_object_code_identity, flags, last_modified, pid, pid_version,
boot_uuid, last_reminded
```

with primary key `(service, client, client_type, indirect_object_identifier)`.
`admin`, `policies`, `active_policy`, `access_overrides` and `expired` are the
supporting tables. The screen-capture service is `kTCCServiceScreenCapture`.

The targeted tccd corpus (371 functions: `TCCDDatabaseRegistry`, `TCCDAccessIdentity`,
`TCCDServer`, `TCCDPlatform`) confirms the read path used by a check:

```text
SELECT auth_value, auth_reason, csreq, age, flags
  FROM access WHERE service = ? AND client = ? AND client_type = ?
```

A row's `csreq` is enforced only when the caller asks for code-requirement checking and
the row carries one; a NULL `csreq` (as `tcc-grant.py` writes) matches by client
identity alone. The modification calls (`TCCAccessSet*`) are gated inside tccd by
`com.apple.private.tcc.manager` or a per-function entitlement (`canProcess:callFunction:
forService:withAccessIdentity:`), so an ad-hoc guest tool cannot use them without a
platform-signed helper.

### Grant paths for P1

1. **System prompt**: `TCCAccessRequest` -> tccd prompt -> user chooses Allow. Needs a
   working prompt UI and input in the VM.
2. **Programmatic set**: `TCCAccessSetForBundleIdAndCodeRequirement` /
   `TCCAccessSetForCodeIdentity` / `TCCAccessSetInternal`. tccd checks private
   manager entitlements (`com.apple.private.tcc.manager.access.modify` and friends)
   and platform-binary status; an ad-hoc guest tool may not satisfy them.
3. **Offline database seed**: stop tccd, insert an `access` row into the system DB with
   `service = kTCCServiceScreenCapture`, the agent's client identity and a valid
   `auth_value`, then restart tccd. This is acceptable for an offline test image, not
   for the product installer.

P1 must measure which of these works and survives a tccd restart.

The repository already implements path 3 for bring-up probes:
`tools/disk/tcc-grant.py` inserts
`(service, client, client_type=1, auth_value=2, auth_reason=4, auth_version=1,
csreq=NULL, flags=0)` into the system database by client path, and
`tools/disk/probe-daemon.py` installs the probe as a LaunchDaemon/LaunchAgent. That
was written for `cgprobe` (CoreGraphics display capture) and has not yet been proven
for a ScreenCaptureKit stream; P1 should reuse it and record whether tccd keeps the
grant across a reboot and whether replayd sees `hasTCC`. The prompt path (1) remains
the product path; the database seed is a per-run test-image mechanism only.

## Runtime unknowns, not source gaps

These cannot be resolved by reading more code:

- whether the TCC prompt renders in this VM and can be accepted with the existing
  input injection path;
- whether a grant survives tccd restart and matches the agent's `csreq`;
- whether replayd reports `hasTCC` for the agent's stream;
- capture color space, `pointPixelScale` and dirty rectangles under the forced BGRA
  configuration;
- VAIL v2 multi-surface behavior on the Windows side (our section + AF_VSOCK, not
  Microsoft's VAIL).

## Next

P1 `tools/macos/capture-probe`: one-window SCK capture with a real TCC grant, IOSurface
extraction, frame/geometry/dirty-rect logging, and resize/minimize/close handling. The
probe source and its cross-build are added with this note; the gate itself still needs a
real boot (install with `tools/disk/probe-daemon.py`, grant by path with
`tools/disk/tcc-grant.py`, run as a LaunchDaemon/Aqua agent, and read
`/var/tmp/<label>.log`). It is the first go/no-go; the capture ring and windows
presenter follow only if it passes.

### P1 run conditions (write before boot)

- Single variable: only the capture probe is new; the full-screen Path B configuration
  stays exactly at the T5/T6 state.
- Per-run image patch: copy `capture-probe` to
  `/usr/local/libexec/beringia/capture-probe`; run
  `tcc-grant.py kTCCServiceScreenCapture /usr/local/libexec/beringia/capture-probe`;
  install the probe and a window owner (for example `redwindow`) as LaunchAgents in the
  loginwindow/user session.
- Visible viewer is mandatory; runq only, no headless boot; Windows display unchanged.
- Observe: TCC preflight 1 after the grant; the target window in the shareable list;
  at least 55 complete frames/s over 60 s at `--fps 60`; distinct IOSurface seeds;
  IOSurfaceLock checksum succeeds; non-empty dirty-rect sets while the window changes;
  resize/minimize/close do not crash and do not deliver stale frames.
- Not claimed by P1: full-screen 144 Hz, per-window 144 Hz, end-to-end latency. A pass
  only proves the capture source and TCC; the capture ring, VAIL v2 and presenter are
  separate gates.

## References

- `docs/research/2026-12-05-route-c-capture-plan.md`
- `docs/research/2026-12-05-t1-144-timing-run.md`, `...-t2-fused-display-run.md`,
  `...-t3-upload-register-run.md`, `...-t5-t6-pending-present.md`
- Full report: `C:\Users\solar\Documents\Beringia\route-c-20261205\index.html`
