# BeringiaSMB (APSL-2.0)

A codeless kext: `Info.plist` only, with one IOKit personality whose `CFBundleIdentifier` is
`com.apple.filesystems.smbfs`. When BSD is up (`IOResourceMatch` `IOBSD`), IOKit matching loads and starts smbfs from
the prelinked kernel, as it loads the kext a codeless kext's personality names (`IOCatalogue::isModuleLoaded`); the
matched object is a plain `IOService` on `IOResources`. smbfs, `triggers.kext` and `Compression.kext` come from the
KDK through `scripts/kc/full-system.kexts`.

Why: `mount_smbfs` loads smbfs through kernelmanagerd, which cannot load anything from Beringia's prelinked kernel.
Run `20261201-211554` had smbfs linked into the kernel and still failed every mount: kernelmanagerd answered "Could not
find: Extension with identifier 'com.apple.filesystems.smbfs' not found", and the SMB library gave up with "failed to
intitialize the smb library: Device not configured". The Windows folders (`tools/net/beringia-share.sh`) need it.
