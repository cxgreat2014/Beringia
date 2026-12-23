// SPDX-License-Identifier: GPL-2.0-only
//! The runtime package's rules (xtask::release): its name, the scan, the kernel tree's part, the prebuilt list.
use std::path::Path;
use xtask::release::*;

#[test]
fn the_package_is_named_by_version_and_kernel() {
    assert_eq!(
        package_name("0.2.0", "6.18.58.1-microsoft-standard-WSL2"),
        "beringia-wsl-runtime-0.2.0-6.18.58.1.tar.zst"
    );
    assert_eq!(gui_exe_name("0.2.0"), "Beringia-0.2.0-windows-x64.exe");
    assert_eq!(cli_exe_name("0.2.0"), "beringia-cli-0.2.0-windows-x64.exe");
}

#[test]
fn the_scan_refuses_each_kind_of_apple_file() {
    for p in [
        "opt/x/AppleACPIPlatform.kext",
        "opt/x/BootKernelExtensions.kc",
        "opt/dl/InstallAssistant.pkg",
        "opt/dl/os.dmg",
        "opt/x/UniversalMac.ipsw",
        "opt/x/key.osk",
        "opt/build/kernel.development",
        "opt/build/kernel.release.t8101",
        "opt/assets/system.warm.img",
        "opt/assets/system.container.img",
        "opt/c/dyld_shared_cache_x86_64h",
        "opt/x/Dont Steal Mac OS X.kext",
        "opt/kdk/KDK/System/Library/foo",
        "opt/KernelDebugKit_25F80/x.h",
        "opt/AppleInternal/x",
        "opt/hdrs/PrivateHeaders/platform/x.h",
    ] {
        assert!(forbidden(p).is_some(), "{p} let through");
    }
}

#[test]
fn the_scan_lets_ours_through() {
    for p in [
        "opt/beringia/prebuilt/work/gpu/dist/XnuCpuMetal.bundle/Contents/MacOS/XnuCpuMetal",
        "opt/beringia/prebuilt/build/tools/audio/BeringiaAudio.driver/Contents/MacOS/BeringiaAudio",
        "opt/beringia/native/macos/kexts/BeringiaFramebuffer/Info.plist",
        "opt/beringia/kernel/6.18.58.1-microsoft-standard-WSL2/apfs.ko",
        "opt/beringia/tools/disk/build-apfsprogs.sh",
        "opt/beringia/docs/kernel.md",
        "opt/beringia/prebuilt/build/xnu/obj/DEVELOPMENT_X86_64/kernel.development",
        "opt/beringia/prebuilt/build/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped",
    ] {
        assert_eq!(forbidden(p), None, "{p}");
    }
}

#[test]
fn the_scan_names_what_it_found() {
    let d = std::env::temp_dir().join(format!("xtask-scan-{}", std::process::id()));
    std::fs::create_dir_all(d.join("a/b")).unwrap();
    std::fs::write(d.join("a/b/os.dmg"), b"x").unwrap();
    std::fs::write(d.join("a/ok.txt"), b"x").unwrap();
    let found = scan(&d);
    std::fs::remove_dir_all(&d).unwrap();
    assert_eq!(found, vec!["a/b/os.dmg: a disk image".to_string()]);
}

#[test]
fn a_linux_trees_kernel_release_is_not_an_xnu_kernel() {
    let d = std::env::temp_dir().join(format!("xtask-scan-k-{}", std::process::id()));
    std::fs::create_dir_all(d.join("build/include/config")).unwrap();
    std::fs::write(
        d.join("build/include/config/kernel.release"),
        b"6.18.58.1-microsoft-standard-WSL2\n",
    )
    .unwrap();
    std::fs::write(d.join("kernel.release.t8101"), [0xcf, 0xfa, 0xed, 0xfe, 7, 0, 0, 1]).unwrap();
    let found = scan(&d);
    std::fs::remove_dir_all(&d).unwrap();
    assert_eq!(found, vec!["kernel.release.t8101: an XNU kernel".to_string()]);
}

#[test]
fn the_kernel_part_is_what_a_module_build_needs() {
    for p in [
        ".config",
        "Module.symvers",
        "Makefile",
        "arch/x86/Makefile",
        "arch/x86/Makefile_32.cpu",
        "drivers/net/Kconfig",
        "fs/Kbuild",
        "include/linux/module.h",
        "include/generated/autoconf.h",
        "include/config/auto.conf",
        "arch/x86/include/asm/page.h",
        "arch/x86/include/generated/asm/orc_hash.h",
        "scripts/mod/modpost",
        "scripts/basic/fixdep",
        "scripts/module.lds",
        "scripts/Makefile.modfinal",
        "tools/objtool/objtool",
    ] {
        assert!(kernel_header(p), "{p} left out");
    }
    for p in [
        "vmlinux",
        "kernel/fork.c",
        "drivers/net/e1000/e1000.o",
        "scripts/mod/modpost.o",
        "include/.x.cmd",
        "arch/x86/kernel/head_64.S",
        "System.map",
    ] {
        assert!(!kernel_header(p), "{p} taken");
    }
}

#[test]
fn the_prebuilt_part_is_the_display_gates_artifacts() {
    let l = prebuilt(Path::new("/w"), Path::new("/b"), Path::new("/b/gpud"));
    let to: Vec<&str> = l.iter().map(|(_, t)| t.as_str()).collect();
    for want in [
        "work/gpu/dist/XnuCpuMetal.bundle",
        "work/gpu/dzn/remote-client",
        "work/gpu/dzn/install",
        "build/gpud",
        "build/tools/macos",
        "build/windows",
        "build/tools/beringia/beringia-chand",
        "build/tools/audio/BeringiaAudio.driver",
        // what beringia desktop refuses to start without (crates/cli/src/desktop/desktop.rs), besides the bundle,
        // the console daemon and the sound card above: a fresh install from 0.1.0's first package lacked it
        "build/macos/beringia-displays-agent",
        "build/target/release/beringia-audiod",
        "build/target/release/beringia-fsd",
        "work/deps/apfsprogs",
    ] {
        assert!(to.contains(&want), "{want} missing");
    }
    assert!(
        l.iter().all(|(from, to)| from.ends_with(to.split_once('/').unwrap().1)),
        "{l:?}"
    );
}

#[test]
fn the_packages_layer_is_named_by_what_it_is_made_of() {
    let a = layer_key(BASE_SHA256, PACKAGES);
    assert_eq!(a, layer_key(BASE_SHA256, PACKAGES));
    assert_ne!(a, layer_key("other", PACKAGES));
    assert_ne!(a, layer_key(BASE_SHA256, &PACKAGES[1..]));
}

#[test]
fn sums_lines_are_sha256sums() {
    assert_eq!(sums_line("ab", "beringia-ui.exe"), "ab  beringia-ui.exe\n");
}

/// G5c.5: the release pipeline reads the version and the kernel back from the package's name.
#[test]
fn the_packages_name_gives_back_its_version_and_kernel() {
    use xtask::release::parse_package_name;
    let k = "6.18.58.1-microsoft-standard-WSL2";
    let n = package_name("1.2.0-rc1", k);
    assert_eq!(parse_package_name(&n), Some(("1.2.0-rc1".to_string(), k.to_string())));
    // Legacy v0.1.0 format remains parseable
    assert_eq!(
        parse_package_name("beringia-runtime-0.1.0-wsl6.18.58.1-microsoft-standard-WSL2.tar.zst"),
        Some(("0.1.0".to_string(), k.to_string()))
    );
    assert_eq!(parse_package_name("Beringia-0.2.0-windows-x64.exe"), None);
    assert_eq!(parse_package_name("beringia-wsl-runtime-1.0.0.tar.zst"), None);
    assert_eq!(parse_package_name("beringia-runtime--wsl6.1.tar.zst"), None);
}

/// G5c.5: a release's version is the program's (a panel at another version would offer the same release again).
#[test]
fn the_release_is_the_programs_version() {
    use xtask::release::check_version;
    assert!(check_version("0.1.0", "0.1.0").is_ok());
    let e = check_version("0.9.0-rc1", "0.1.0").unwrap_err();
    assert!(e.contains("0.1.0"), "{e}");
}

/// G5c.3: what `beringia setup` runs on a new machine is in the runtime: 7z opens the KDK's disk image and openssl
/// checks its package's signature (crates/cli/src/install/kdk.rs); the toolchain's host packages (beringia toolchain setup).
/// No aria2: setup downloads with a pinned aria2c of its own.
#[test]
fn the_runtime_has_what_setup_runs() {
    use xtask::release::PACKAGES;
    for p in [
        "7zip", "openssl", "gawk", "tcsh", "pax", "unifdef", "clang-21", "lld-21", "git",
    ] {
        assert!(PACKAGES.contains(&p), "{p} is not in PACKAGES");
    }
    // the toolchain's downloads: curl fetches the pinned static aria2c, which does the rest; no system aria2c
    assert!(PACKAGES.contains(&"curl"));
    assert!(!PACKAGES.contains(&"aria2"));
}

/// G5c.3: a run's network and Windows folders on a new machine (job g5c3-newmachine-7: "dnsmasq: command not
/// found"); Samba's own services kept off, before its installation could start them.
#[test]
fn the_runtime_has_what_a_runs_network_and_folders_need() {
    use xtask::release::{masked_file, MASKED, PACKAGES};
    for p in ["dnsmasq-base", "nftables", "samba", "jq", "iptables", "iproute2"] {
        assert!(PACKAGES.contains(&p), "{p} is not in PACKAGES");
    }
    for u in ["smbd", "nmbd"] {
        assert!(MASKED.contains(&u), "{u} is not masked");
    }
    assert_eq!(masked_file().lines().collect::<Vec<_>>(), MASKED.to_vec());
}

/// G5c.3: a prebuilt program finds its libraries beside it, not where the building machine had them (job
/// g5c3-newmachine-7: beringia-gpud's RUNPATH was /home/<builder>/beringia-work/gpu/dzn/m2v-bridge/target/release).
#[test]
fn a_runpath_of_the_building_machine_is_refused() {
    use xtask::release::foreign_runpath;
    let built = " 0x000000000000001d (RUNPATH)            Library runpath: [/home/b/beringia-work/gpu/dzn/m2v-bridge/target/release]\n";
    assert_eq!(
        foreign_runpath(built).as_deref(),
        Some("/home/b/beringia-work/gpu/dzn/m2v-bridge/target/release")
    );
    assert_eq!(foreign_runpath(" 0x1d (RUNPATH)  Library runpath: [$ORIGIN]\n"), None);
    assert_eq!(
        foreign_runpath(" 0x0f (RPATH)  Library rpath: [$ORIGIN/../lib:/opt/x]\n").as_deref(),
        Some("/opt/x")
    );
    assert_eq!(foreign_runpath(" 0x01 (NEEDED)  Shared library: [libc.so.6]\n"), None);
}

/// G5c.3: the warm-up judges its boots by the unified log, which beringia debug harvest decodes with unifiedlog_iterator: a release
/// ships it with its licence (job g5c3-newmachine-8: no unifiedlog.jsonl.gz on the runtime distribution).
#[test]
fn a_release_ships_the_unified_logs_decoder() {
    use std::path::Path;
    use xtask::release::prebuilt;
    let p = prebuilt(Path::new("/w"), Path::new("/b"), Path::new("/b/gpud"));
    for want in [
        "work/deps/macos-UnifiedLogs/unifiedlog_iterator",
        "work/deps/macos-UnifiedLogs/LICENSE",
    ] {
        assert!(p.iter().any(|(_, to)| to == want), "{want} is not shipped");
    }
}

/// G5c.1: the runtime names its packages in /opt/beringia/PACKAGES, one a line (an update installs the missing ones).
#[test]
fn the_packages_file_lists_every_package() {
    use xtask::release::{packages_file, PACKAGES};
    let f = packages_file();
    assert_eq!(f.lines().collect::<Vec<_>>(), PACKAGES.to_vec());
    assert!(f.ends_with('\n'));
}

/// No Python on a user's machine (docs/superpowers/plans/2026-12-15-no-python-install.md, Task 4): the runtime does
/// not install it, /opt/beringia carries none of Beringia's but what setup still runs, and the check finds any other.
#[test]
fn the_runtime_carries_no_python_of_beringia_s() {
    use xtask::release::{python_files, PACKAGES};
    for p in ["python3", "python3-pip"] {
        assert!(!PACKAGES.contains(&p), "{p} is in PACKAGES");
    }
    let d = std::env::temp_dir().join(format!("xtask-py-{}", std::process::id()));
    for f in [
        "tools/debug/rates.py",
        "tests/fixtures/x.py",
        "tools/build/check_artifacts.py",
        "tools/build/artifacts.py",
        "tools/build/manifest.py",
        "tools/build/build_artifacts.py",
        "scripts/run.sh",
        "prebuilt/work/deps/x/y.py",
        "kernel/6.18/build/scripts/z.py",
        "notpy.pyc",
    ] {
        let p = d.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"x").unwrap();
    }
    let found = python_files(&d);
    std::fs::remove_dir_all(&d).unwrap();
    assert_eq!(
        found,
        [
            "tests/fixtures/x.py",
            "tools/build/artifacts.py",
            "tools/build/build_artifacts.py",
            "tools/build/check_artifacts.py",
            "tools/build/manifest.py",
            "tools/debug/rates.py"
        ]
    );
    // setup runs no Python of the tree's: the warm-up and the desktop check the artifacts in-process
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    for f in ["crates/cli/src/install/warm.rs", "crates/cli/src/desktop/desktop.rs"] {
        let text = std::fs::read_to_string(root.join(f)).unwrap();
        assert!(!text.contains("check_artifacts.py"), "{f}");
    }
}
