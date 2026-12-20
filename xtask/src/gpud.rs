// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask gpud`: beringia-gpud and what tests it, into BERINGIA_GPUD_OUT (scripts/lib/env.sh;
//! crates/gpud/README.md):
//!
//! - xnulinux's gpu/xnu-m2v-remote at the commit gpu/dxg pins with patches/xnulinux applied (the checkout the TCP and
//!   macOS builds share: gpu/dxg/scripts/xnulinux.sh's fetch_xnulinux, its one definition), and its gen.py run on
//!   Beringia's xnu_m2v.h, so that an op added to Beringia's header is generated even when that checkout is older;
//! - `beringia-gpud` (crates/gpud, feature server) against the bridge gpu/dxg/scripts/test-m2v-remote.sh builds for
//!   Linux ($BERINGIA_WORK/gpu/dzn/m2v-bridge/target/release), and the loopback client's library
//!   libxnu_m2v_ring.a (crates/gpud-loopclient, feature client): two cargo runs, so that the features stay apart
//!   (the client's library must not carry the daemon's exported names);
//! - the C programs that drive the daemon as the guest's Metal API does, against that library or the bridge itself
//!   (crates/gpud-loopclient/tests/c, xnulinux's t2.c and t3.c), and the Rust capture ring library and sender test
//!   (crates/guest-capture): the programs crates/gpud/scripts/test-loopback.sh, tests/gpu/run.sh and
//!   tests/gpu/route-c-chain.sh run.
use beringia_core::Env;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A program built from C: its name in the output directory, its sources, and what it links.
struct Program {
    name: &'static str,
    sources: &'static [&'static str],
    link: Link,
    extra: bool, // -Wextra (xnulinux's t2.c and t3.c are not clean under it)
}

#[derive(Clone, Copy, PartialEq)]
enum Link {
    None,        // nothing of the GPU
    Ring,        // the loopback client's library: the daemon through the ring (or TCP without XM2V_RING)
    Bridge,      // the bridge itself, in the process
    CaptureRing, // crates/guest-capture's staticlib (bgr_capture_send / bgr_capture_parse)
}

const TESTS: &str = "crates/gpud-loopclient/tests/c";
const REMOTE: &str = "@remote"; // xnulinux's gpu/xnu-m2v-remote

const PROGRAMS: &[Program] = &[
    Program {
        name: "bench-ring",
        sources: &["@tests/bench.c"],
        link: Link::Ring,
        extra: false,
    },
    Program {
        name: "bench-local",
        sources: &["@tests/bench.c"],
        link: Link::Bridge,
        extra: false,
    },
    Program {
        name: "abandon-local",
        sources: &["@tests/abandon.c"],
        link: Link::Bridge,
        extra: false,
    },
    Program {
        name: "bgr10-ring",
        sources: &["@tests/bgr10.c"],
        link: Link::Ring,
        extra: false,
    },
    Program {
        name: "bgr10-local",
        sources: &["@tests/bgr10.c"],
        link: Link::Bridge,
        extra: false,
    },
    Program {
        name: "display-readback-ring",
        sources: &["@tests/display_readback.c"],
        link: Link::Ring,
        extra: true,
    },
    Program {
        name: "display-readback-local",
        sources: &["@tests/display_readback.c"],
        link: Link::Bridge,
        extra: true,
    },
    Program {
        name: "readback-offload",
        sources: &["@tests/readback_offload.c"],
        link: Link::Ring,
        extra: true,
    },
    Program {
        name: "capture-rings-test",
        sources: &["@tests/capture_rings_test.c"],
        link: Link::None,
        extra: true,
    },
    Program {
        name: "capture-open-test",
        sources: &["@tests/capture_open_test.c"],
        link: Link::None,
        extra: true,
    },
    Program {
        name: "capture-chain-test",
        sources: &["@tests/capture_chain_test.c", "@tests/viewer_link2.c"],
        link: Link::CaptureRing,
        extra: true,
    },
    Program {
        name: "t2-ring",
        sources: &["@remote/t2.c"],
        link: Link::Ring,
        extra: false,
    },
    Program {
        name: "t3-ring",
        sources: &["@remote/t3.c"],
        link: Link::Ring,
        extra: false,
    },
];

/// What earlier builds made that is not made any more (its test is Rust's now): removed so that no script runs it.
const GONE: &[&str] = &["ringtest", "capture-surface-test", "libxnu_m2v_ring.so"];

fn run(what: &str, cmd: &mut Command) -> Result<(), String> {
    match cmd.status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("{what}: {s}")),
        Err(e) => Err(format!("{what}: {e}")),
    }
}

fn log(s: &str) {
    println!("==> {s}");
}

/// xnulinux's checkout, prepared by the shared fetch: its directory and commit.
fn xnulinux(root: &Path) -> Result<(PathBuf, String), String> {
    let script = "set -e; . scripts/lib/env.sh; . gpu/dxg/scripts/xnulinux.sh; fetch_xnulinux >&2; \
                  printf '%s\\n%s\\n' \"$xnulinux\" \"$xnulinux_commit\"";
    let out = Command::new("bash")
        .arg("-c")
        .arg(script)
        .current_dir(root)
        .output()
        .map_err(|e| format!("bash: {e}"))?;
    if !out.status.success() {
        return Err(format!("fetch_xnulinux: {}", out.status));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines();
    match (lines.next(), lines.next()) {
        (Some(dir), Some(commit)) => Ok((PathBuf::from(dir), commit.to_string())),
        _ => Err("fetch_xnulinux said nothing".into()),
    }
}

fn source(root: &Path, remote: &Path, s: &str) -> PathBuf {
    if let Some(rest) = s.strip_prefix("@tests/") {
        root.join(TESTS).join(rest)
    } else if let Some(rest) = s.strip_prefix(&format!("{REMOTE}/")) {
        remote.join(rest)
    } else {
        root.join(s)
    }
}

pub fn build(root: &Path) -> i32 {
    match try_build(root) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("xtask gpud: {e}");
            1
        }
    }
}

fn try_build(root: &Path) -> Result<(), String> {
    let env = Env::load(root).map_err(|e| e.to_string())?;
    let get = |k: &str| {
        env.get(k)
            .map(PathBuf::from)
            .ok_or_else(|| format!("{k} is not set (scripts/lib/env.sh)"))
    };
    let (work, out, build) = (get("BERINGIA_WORK")?, get("BERINGIA_GPUD_OUT")?, get("BERINGIA_BUILD")?);
    let bridge = work.join("gpu/dzn/m2v-bridge/target/release");
    if !bridge.join("libxnu_m2v.so").is_file() {
        return Err(format!(
            "no {}/libxnu_m2v.so: gpu/dxg/scripts/test-m2v-remote.sh builds the bridge for Linux",
            bridge.display()
        ));
    }
    let (xnulinux, commit) = xnulinux(root)?;
    let remote = xnulinux.join("gpu/xnu-m2v-remote");
    if !xnulinux
        .join("gpu/xnu-cpu-metal/src/xnu-m2v-bridge/include/xnu_m2v.h")
        .is_file()
    {
        return Err(format!(
            "no bridge header in {}: run gpu/dxg/scripts/test-m2v-remote.sh once",
            xnulinux.display()
        ));
    }
    let header = root.join("gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h");
    run(
        "gen.py",
        Command::new("python3")
            .arg("gen.py")
            .arg(&header)
            .current_dir(&remote)
            .stdout(std::process::Stdio::null()),
    )?;
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;

    let target = build.join("target");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    for (what, args) in [
        (
            "beringia-gpud (crates/gpud)",
            &["-p", "beringia-gpud", "--features", "server"][..],
        ),
        (
            "libxnu_m2v_ring.a (crates/gpud-loopclient)",
            &["-p", "beringia-gpud-loopclient", "--features", "client"][..],
        ),
        (
            "beringia-guest-capture (crates/guest-capture)",
            &["-p", "beringia-guest-capture", "--lib", "--bin", "capture-ring-test"][..],
        ),
    ] {
        log(what);
        run(
            what,
            Command::new(&cargo)
                .args(["build", "--locked", "--release"])
                .args(args)
                .env("CARGO_TARGET_DIR", &target)
                .env("BERINGIA_XNULINUX_REMOTE", &remote)
                .env("BERINGIA_M2V_BRIDGE", &bridge)
                .current_dir(root),
        )?;
    }
    let release = target.join("release");
    let gpud = out.join("beringia-gpud");
    let _ = std::fs::remove_file(&gpud);
    std::fs::copy(release.join("beringia-gpud"), &gpud).map_err(|e| format!("{}: {e}", gpud.display()))?;
    let capture_test = out.join("capture-ring-test");
    let _ = std::fs::remove_file(&capture_test);
    std::fs::copy(release.join("capture-ring-test"), &capture_test)
        .map_err(|e| format!("{}: {e}", capture_test.display()))?;
    // the bridge beside the programs that load it (their RUNPATH is $ORIGIN): the directory is whole by itself, on
    // this machine and in a release (build/gpud)
    let lib = out.join("libxnu_m2v.so");
    let _ = std::fs::remove_file(&lib);
    std::fs::copy(bridge.join("libxnu_m2v.so"), &lib).map_err(|e| format!("{}: {e}", lib.display()))?;
    for g in GONE {
        let _ = std::fs::remove_file(out.join(g));
    }

    log("the C programs that drive the daemon");
    let cc = std::env::var("CC").unwrap_or_else(|_| "gcc".into());
    let include = [
        root.join("native/include"),
        root.join("native/linux/host/include"),
        root.join(TESTS),
        root.join("tests/gpu/kmod"),
        remote.clone(),
        root.join("gpu/cpu-metal/src/m2v-bridge/include"),
    ];
    // Rust staticlibs and the system libraries they need (cargo rustc -- --print native-static-libs)
    let sys_libs = ["-lgcc_s", "-lutil", "-lrt", "-lpthread", "-lm", "-ldl"];
    let mut ring = vec![release.join("libxnu_m2v_ring.a").display().to_string()];
    ring.extend(sys_libs.map(String::from));
    let mut capture_ring = vec![release.join("libberingia_guest_capture.a").display().to_string()];
    capture_ring.extend(sys_libs.map(String::from));
    for p in PROGRAMS {
        let mut c = Command::new(&cc);
        // xnulinux's own flags (its build.sh), under which these are kept warning-free
        c.args([
            "-O2",
            "-g",
            "-Wall",
            "-Wno-discarded-qualifiers",
            "-Wno-unused-function",
            "-pthread",
        ]);
        if p.extra {
            c.arg("-Wextra");
        }
        c.args(include.iter().map(|i| format!("-I{}", i.display())));
        c.args(p.sources.iter().map(|s| source(root, &remote, s)));
        match p.link {
            Link::None => {}
            Link::Ring => {
                c.args(&ring);
            }
            Link::Bridge => {
                c.arg(format!("-L{}", bridge.display()))
                    .arg("-lxnu_m2v")
                    .arg("-Wl,-rpath,$ORIGIN");
            }
            Link::CaptureRing => {
                c.args(&capture_ring);
            }
        }
        c.arg("-lm").arg("-o").arg(out.join(p.name));
        run(p.name, &mut c)?;
    }
    // t3 ends the renderer with pkill -f xm2v-server.t3: the daemon under that name
    let t3 = out.join("xm2v-server.t3");
    let _ = std::fs::remove_file(&t3);
    std::os::unix::fs::symlink("beringia-gpud", &t3).map_err(|e| format!("{}: {e}", t3.display()))?;
    log(&format!("built in {} (xnulinux {commit})", out.display()));
    Ok(())
}
