# tools/kc: the prelinked kernel (M4)

Beringia boots its kernel with Apple's kexts (from your KDK) as a legacy, kextcache-style **prelinked kernel**: the
kernel Mach-O plus `__PRELINK_TEXT` (the kexts) and `__PRELINK_INFO` (their Info.plists and addresses). XNU reads it
in `KLDBootstrap::readPrelinkedExtensions`, copies each kext into the kext map and slides it. The kexts are linked on
Linux with [OpenCorePkg](https://github.com/acidanthera/OpenCorePkg)'s OcAppleKernelLib, the linker OpenCore uses to
inject kexts at boot. Background and measurements: [docs/research/m4-spike.md](../../docs/research/m4-spike.md).

```
beringia kc build corecrypto pthread        # kexts in load order, names of bundles in $BERINGIA_KDK_EXTENSIONS
beringia kc build --closure com.apple.kec.pthread com.apple.filesystems.apfs
sudo BERINGIA_NO_BUILD=1 BERINGIA_KERNEL=$BERINGIA_BUILD/kc/prelinkedkernel beringia boot 40
```

`--closure` computes dependencies and load order (`beringia kc deps`). As XNU does, it prefers
`OSBundleLibraries_x86_64` over the generic list; this is important for Apple's security kexts, whose generic lists
contain Apple-silicon-only dependencies. A bundle path relative to `$BERINGIA_KDK_EXTENSIONS` (including a PlugIns
path) is also accepted.

To add a kext built in this repository, build it first (for example `native/macos/kexts/BeringiaDisk/build.sh`), then append its
bundle path relative to `$BERINGIA_KDK_EXTENSIONS` to the closure list. A complete example is in
[../../native/macos/kexts/BeringiaDisk/README.md](../../native/macos/kexts/BeringiaDisk/README.md) and
[../../docs/research/m5-userspace-bringup.md](../../docs/research/m5-userspace-bringup.md).

| File | License | What |
|---|---|---|
| `kcinject.c`, `Makefile` | BSD-3-Clause | links kexts into the prelinked kernel (derived from OpenCorePkg's TestKextInject) |

The rest is Rust (GPL-2.0-only), in [`crates/kc`](../../crates/kc): the dependency closure and load order, preferring
`OSBundleLibraries_x86_64` (`deps.rs`, `beringia kc deps`); the kernel turned into an empty prelinked kernel with the
KDK's KPI pseudo-extensions (`skeleton.rs`, `beringia kc skeleton`); a kext's imports bound through its declared
dependencies, KPI aliases renamed, the rest reported (`kpibind.rs`, `beringia kc kpibind`); the Mach-O helpers they
share (`macho.rs`). `beringia kc build` (`crates/cli/src/install/kc.rs`) runs them and kcinject; `beringia kc full`
builds the kernel collection a boot loads. On the real kernel and KDK the Rust tools made the same prelinked kernel,
byte for byte, as the Python ones they replace (2026-12-15).

`beringia kc build` fetches OpenCorePkg and acidanthera's audk (EDK2 headers) at the commits pinned in
`crates/core/src/rules.rs` (PINS) into `$BERINGIA_WORK/deps`; nothing from them, and nothing from Apple, is committed. The output
(`$BERINGIA_BUILD/kc/prelinkedkernel`) contains Apple's binaries: keep it local.
