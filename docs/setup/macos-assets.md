<!-- SPDX-License-Identifier: GPL-2.0-only -->
# macOS 26.5.1 (25F80) assets

Beringia validates against macOS 26.5.1 build 25F80 for x86_64 (ADR 0016; before it 26.0 build 25A353). None of these
files are in the repository. Obtain them from Apple's public software-update servers, or your own licensed copy, and
keep them under `BERINGIA_ASSETS` (default `~/beringia-work/assets/$MACOS_BUILD`, i.e. `assets/25F80`).

| File | Used for | How to check it |
|---|---|---|
| The 26.5.1 full update package (`crates/app/src/manifest.rs`, a ZIP for all supported Macs, Intel included) | The System volume (its payload's Apple Archive), the Data template, the cryptexes' patches, the trust caches | its SHA-1 is its file name, `fd6a595c…ef.zip` |
| `cryptex1/os.dmg`, `cryptex1/app.dmg` with their `.root_hash`, `.trustcache` and `apticket.x86legacyap.im4m` | The OS and App cryptexes, grafted from Preboot at boot (the native layout: the System volume has none of their files) | restored from the package's RIDIFF10 patches with macOS's own RawImagePatch; each image's root hash equals its signed `.root_hash`; `SHA256SUMS` beside them |
| Kernel Debug Kit 25F80 (`KDK.pkg` and `KDK_SDK.pkg`, expanded into `$BERINGIA_WORK/kdk/25F80`) | Headers for the XNU build (TrustCache and CoreEntitlements come from the SDK part); Apple's kexts for the prelinked kernel (`BERINGIA_KDK_EXTENSIONS`) | Apple's package signature; `kernel.development` is `xnu_development-12377.121.6~2` |

`crates/formats` reads the packages (xar, pbzx, cpio) and `beringia image extract` the payload's Apple Archive;
`beringia image build` builds the container (System from the payload with its hard links and BSD flags, Data from
the template, Preboot `cryptex1/current`), and `beringia image warm` makes the golden image from it. Extract on a
POSIX file system (ext4 in WSL): Windows file systems lose modes and symlinks.

## The DSMOS key (`BERINGIA_OSK_FILE`)

Apple's `Dont Steal Mac OS X.kext` (DSMOS) decrypts protected system binaries with a key it reads from the SMC: the
64-character text that the SMC of every Intel Mac returns for the keys `OSK0` (first 32 characters) and `OSK1` (last
32). Beringia has no SMC; `native/macos/kexts/BeringiaSMC` answers DSMOS instead, **with a key you supply**. The key is Apple's,
so it is not in this repository, in any build output, or in any log: read it from your own Mac's SMC (any SMC key
reader that can read `OSK0` and `OSK1`; QEMU's `applesmc` device asks for the same value).

**Where to get it.** The key is the same on every Intel Mac and has been public for years. The control panel's
first-run page has a **Get the key** button that opens a page showing it: the line `osk="…"` of the OSX-KVM project's
start script
([OpenCore-Boot.sh, line 50](https://github.com/kholia/OSX-KVM/blob/4c378a4b5e0b219783683012bec680325eb40719/OpenCore-Boot.sh#L50)).
Copy the 64 characters between the quotes and paste them into the page. Beringia holds that link and nothing of the
key itself.

An install from a release takes the key on the control panel's first-run page: paste the 64 characters (spaces and
line ends are dropped), and the panel writes them to `~/beringia-work/secrets/dsmos-osk.txt` in its distribution
(mode 600) and names that file in the configuration (`paths.osk_file`); it keeps the key nowhere on the Windows side.
The same page downloads Apple's update package and the KDK, so nothing else on this page is done by hand there.

For a source build, put the 64 characters, OSK0 then OSK1, in a file outside the repository and name it in
`local.env`:

```sh
install -d -m 700 ~/beringia-work/secrets
printf '%s' '<OSK0><OSK1>' > ~/beringia-work/secrets/dsmos-osk.txt    # the 64 characters, nothing else
chmod 600 ~/beringia-work/secrets/dsmos-osk.txt
echo "BERINGIA_OSK_FILE=$HOME/beringia-work/secrets/dsmos-osk.txt" >> local.env
```

`beringia boot` passes the file to the loader (`beringia_xnu.ko osk=`, not visible in sysfs), which checks that it holds
64 printable characters and hands it to XNU as the device-tree property `/efi/platform/beringia-osk`; BeringiaSMC
takes it and removes the property before user space starts. Without the file the boot goes on, BeringiaSMC logs
`no DSMOS key supplied` and DSMOS keeps waiting, so the binaries it protects cannot run.
