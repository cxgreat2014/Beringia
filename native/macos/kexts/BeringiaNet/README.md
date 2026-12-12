<!-- SPDX-License-Identifier: BSD-2-Clause-Patent -->
# BeringiaNet

The hosted macOS's `en0`: an `IOEthernetController` whose frames go through the host. What macOS sends arrives on the
Linux network device `beringia0` (`native/linux/host/net.c`); what Linux sends on `beringia0` is queued for macOS, which takes it with
host calls (`BERINGIA_CALL_NET_SEND` / `_NET_RECV`, 37/38, `native/include/beringia/abi.h`) from a polling thread (1 ms
after traffic, 10 ms when idle). Linux does the rest: `tools/net/beringia-net.sh up` puts 192.168.77.1/24 on
`beringia0`, runs dnsmasq there (DHCP, DNS) and masquerades 192.168.77.0/24 out of the default route.

Adapted from xnulinux's `XnuEthernet` kext (BSD-2-Clause-Patent), itself after macOS-DroidVM's DroidVMEthernet; the
interface is marked built-in because IOTimeSyncClockManager takes its clock identity from a built-in interface's MAC.
IONetworkController's vtable slots 2-5 are reserved in the SDK header but used by the shipped family; the KC linker fills
them from the parent's vtable (`build.sh` allows those imports).

Run `20261129-185216`: DHCP lease 192.168.77.42, ping to the host and to 1.1.1.1 without loss, DNS, and
`curl https://kernel.org/` answering 200.

    native/macos/kexts/BeringiaNet/build.sh       # $BERINGIA_BUILD/kexts/BeringiaNet/BeringiaNet.kext
    scripts/kc/build-full.sh         # the full-system KC with it (IONetworkingFamily is in scripts/kc/full-system.kexts)
