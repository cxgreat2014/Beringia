# native/macos/kexts/ (APSL-2.0; BeringiaNet BSD-2-Clause-Patent)

XNU drivers for the hosted machine. Each is built by its `build.sh` and linked into the prelinked kernel by
`scripts/kc/build-full.sh`; each README says what it does and how it was validated.

| Kext | What |
|---|---|
| [BeringiaDisk](BeringiaDisk/README.md) | `disk0`: an `IOBlockStorageDevice` backed by a host file (`beringia_xnu.ko disk=PATH`, host calls 34/35) |
| [BeringiaSMC](BeringiaSMC/README.md) | A minimal `AppleSMC` stand-in that gives DSMOS its key (supplied by the user, `BERINGIA_OSK_FILE`) |
| [BeringiaFramebuffer](BeringiaFramebuffer/README.md) | The display: an `IOFramebuffer` on the loader's boot framebuffer (`/dev/beringia-fb` on Linux); with `beringia_pci=1` under a virtual PCI GPU (`BeringiaPCI`) with `BeringiaGPUControl` (AGDC), with `beringia_accel=1` an accelerator with a display pipe (`BeringiaAccelerator`), with `beringia_metal=1` the accelerator that names the CPU Metal plugin (`BeringiaMetalAccelerator`, `gpu/cpu-metal`) and the remote Metal device's user client (`AGXDeviceUserClient`, ADR 0008; its interface `BeringiaGPUUserClient.h` is MIT) |
| [BeringiaInput](BeringiaInput/README.md) | A keyboard and an absolute pointer (`IOHIDDevice`) fed from `/dev/beringia-input` (host call 36) |
| [BeringiaNet](BeringiaNet/README.md) | `en0`: an `IOEthernetController` whose other end is the Linux device `beringia0` (host calls 37/38); BSD-2-Clause-Patent, adapted from xnulinux |
| [BeringiaFS](BeringiaFS/README.md) | The file system `beringiafs`: Windows folders as `/Volumes/NAME`, served from Linux over a ring (host calls 44-46, `tools/fs/`) |
| [BeringiaChannel](BeringiaChannel/README.md) | `/dev/beringia-chan`: the console channel, a byte stream with Linux's `/dev/beringia-chan` (host calls 42/43) for `beringia exec` and `beringia console` (`tools/beringia/`) |
| [BeringiaAudio](BeringiaAudio/README.md) | macOS's sound card's driver end: the plug-in in user space (`tools/audio/hal`) hands it the sound through `BeringiaAudioUserClient`, host call 48 passes it to Linux's `/dev/beringia-audio` |
| [BeringiaSMB](BeringiaSMB/README.md) | Codeless: a personality that makes IOKit start Apple's `smbfs` at boot, for the Windows folders (kernelmanagerd cannot load it from the prelinked kernel) |

The platform expert, `BeringiaPlatform`, and its `BeringiaCPU` objects (one `IOCPU` per hosted CPU) are part of the
kernel (`patches/xnu/hosted/`), not kexts. See [../../../docs/architecture.md](../../../docs/architecture.md), section 7.
