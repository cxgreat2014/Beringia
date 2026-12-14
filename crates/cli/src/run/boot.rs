// SPDX-License-Identifier: GPL-2.0-only
//! `beringia boot [SECONDS]`: build (unless BERINGIA_NO_BUILD=1), load and boot the hosted XNU, as root. XNU keeps
//! running after this returns; `beringia stop --run` unloads it and disarms the watchdog. Moved from
//! scripts/run/boot.sh (migration step 5), step for step; the settings are the configuration's (docs/usage.md):
//! BERINGIA_CARVE (the memmap= reservations), BERINGIA_RAM, BERINGIA_BOOT_ARGS, BERINGIA_WIN_DIR (the run directory
//! and the watchdog's marker), BERINGIA_WATCH_MINUTES, BERINGIA_FAILFAST and BERINGIA_STALL_SECS, BERINGIA_TRACE,
//! BERINGIA_OSK_FILE, BERINGIA_FB, BERINGIA_GOLDEN, BERINGIA_DISK, BERINGIA_RAMDISK, BERINGIA_RUN_ID, BERINGIA_NOTE,
//! BERINGIA_INSTANCE.
//!
//! One run per instance at a time: boot and stop serialize on the instance's run.lock, and a boot refuses to start
//! while the modules of an earlier run of the instance are still loaded, or while another instance uses some of the
//! same memory or CPUs. Every distribution of the WSL VM shares one kernel and its carve-outs but has its own /run, so
//! with BERINGIA_WIN_DIR a run also holds the directory $BERINGIA_WIN_DIR/run.lock (instance 1: run1.lock), taken
//! atomically with mkdir, from here until stop.
use std::fs;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use beringia_core::rules;
use beringia_core::Env;

use super::common::{build_modules, install, log, num, owner, prep_mark, var};
use super::lock::{wait_secs, Flock, Taken, WinLock};
use super::sys::Sys;
use super::{disk, host_settings, machine};

/// The devices the modules make, which a regular file at their path would shadow.
const DEVICES: [&str; 6] = [
    "beringia-gpu",
    "beringia-fb",
    "beringia-input",
    "beringia-chan",
    "beringia-fs",
    "beringia-audio",
];

pub fn boot(env: &Env, sys: &Sys, secs: u64) -> Result<(), String> {
    if !sys.is_root() {
        return Err("run as root (wsl -u root)".into());
    }
    let carve = var(env, "BERINGIA_RUN_CARVE").to_string();
    if var(env, "BERINGIA_CARVE").is_empty() && carve.is_empty() {
        return Err("set BERINGIA_CARVE to the memmap= reservations (docs/setup/wsl2.md)".into());
    }
    if carve.is_empty() {
        return Err(format!(
            "BERINGIA_CARVE={} cannot be shared by {} instances: set BERINGIA_CARVE_0 and BERINGIA_CARVE_1 \
             (docs/adr/0009-two-instances.md)",
            var(env, "BERINGIA_CARVE"),
            rules::INSTANCES
        ));
    }
    let bi: u32 = num(env, "bi", 0);
    let sfx = var(env, "BERINGIA_SFX");
    let state = var(env, "BERINGIA_STATE");
    let instance_set = !var(env, "BERINGIA_INSTANCE").is_empty();
    let _ = fs::create_dir_all(sys.path(state));
    let mut run_lock = Flock::take(&sys.path(format!("{state}/run.lock")), wait_secs())
        .map_err(|e| format!("{state}/run.lock: {e}"))?
        .ok_or_else(|| format!("another boot or stop holds {state}/run.lock"))?;
    if machine::active(sys, bi) {
        let win_run = var(env, "BERINGIA_WIN_RUN");
        return Err(format!(
            "a run of instance {bi} is still active ({} or {} is loaded; {}end it with{} beringia stop --run)",
            var(env, "BERINGIA_HOST_MOD"),
            var(env, "BERINGIA_XNU_MOD"),
            if win_run.is_empty() {
                String::new()
            } else {
                format!("see {win_run}/armed, ")
            },
            if instance_set {
                format!(" BERINGIA_INSTANCE={bi}")
            } else {
                String::new()
            }
        ));
    }
    let run_id = match var(env, "BERINGIA_RUN_ID") {
        "" => format!(
            "{}{}",
            sys.text("date", ["+%Y%m%d-%H%M%S"]).unwrap_or_default(),
            if sfx.is_empty() {
                String::new()
            } else {
                format!("-i{sfx}")
            }
        ),
        id => id.to_string(),
    };

    // another instance that runs must keep its memory and its CPUs: say so now (checked again under the boot lock)
    let first: u32 = num(env, "BERINGIA_RUN_LINUX_CPU", 1);
    let count: u32 = num(env, "BERINGIA_RUN_NCPUS", 1);
    machine::check_others(sys, bi, first, count, &carve)?;

    // the lock across distributions, on the Windows side
    let win_dir = var(env, "BERINGIA_WIN_DIR").to_string();
    let mut xlock: Option<WinLock> = None;
    if !win_dir.is_empty() {
        // it must really be the Windows side: an unmounted mount point is an empty local directory, where the evidence
        // would not survive a reset of the VM and the watchdog would never see run/armed (BERINGIA_WIN_DIR_ANY=1: tests)
        let mut d = Path::new(&win_dir).to_path_buf();
        while !sys.path(&d).exists() && d != Path::new("/") {
            d = d.parent().unwrap_or(Path::new("/")).to_path_buf();
        }
        let fstype = sys
            .text("findmnt", ["-n", "-o", "FSTYPE", "-T", &sys.path(&d).to_string_lossy()])
            .unwrap_or_default();
        if !matches!(fstype.as_str(), "9p" | "drvfs" | "virtiofs") && var(env, "BERINGIA_WIN_DIR_ANY") != "1" {
            return Err(format!(
                "BERINGIA_WIN_DIR={win_dir} is on {} file system, not a Windows (drvfs) mount: is it mounted?",
                if fstype.is_empty() { "no" } else { &fstype }
            ));
        }
        fs::create_dir_all(sys.path(&win_dir)).map_err(|e| format!("{win_dir}: {e}"))?;
        let lockdir = var(env, "BERINGIA_WIN_LOCK").to_string();
        let boot_id = sys.value("/proc/sys/kernel/random/boot_id").unwrap_or_default();
        let owner = format!(
            "distro={}\nrun_id={run_id}\ninstance={bi}\nboot_id={boot_id}\nstarted={}\n",
            machine::wsl_distro(sys),
            sys.text("date", ["-Is"]).unwrap_or_default()
        );
        match WinLock::take(&sys.path(&lockdir), &boot_id, &owner).map_err(|e| format!("{lockdir}: {e}"))? {
            Taken::Fresh(l) => xlock = Some(l),
            Taken::Stale(l, held) => {
                log(&format!(
                    "taking over a stale run lock from an earlier boot of the VM ({held} )"
                ));
                xlock = Some(l);
            }
            Taken::Held(held) => {
                return Err(format!(
                    "another run holds {lockdir} ({}); end it with beringia stop --run in that distribution, or \
                     remove the directory if no distribution runs Beringia",
                    if held.is_empty() {
                        "no owner recorded".to_string()
                    } else {
                        format!("{held} ")
                    }
                ))
            }
        }
    }

    if var(env, "BERINGIA_NO_BUILD") != "1" {
        build_modules(env, sys)?;
    }
    let img = machine::kernel(env);
    if !Path::new(&img).is_file() {
        return Err(format!("no {img} (scripts/xnu/build.sh)"));
    }
    // per instance: another instance's boot may be installing its own kernel at the same time
    let fw = format!("/lib/firmware/beringia{sfx}");
    fs::create_dir_all(sys.path(&fw)).map_err(|e| format!("{fw}: {e}"))?;
    install(Path::new(&img), &sys.path(format!("{fw}/kernel")))?;
    prep_mark("kernel into /lib/firmware");
    let ramdisk = var(env, "BERINGIA_RAMDISK").to_string();
    if !ramdisk.is_empty() {
        if !Path::new(&ramdisk).is_file() {
            return Err(format!("no ramdisk image at {ramdisk}"));
        }
        install(Path::new(&ramdisk), &sys.path(format!("{fw}/ramdisk")))?;
    }
    let mut disk = var(env, "BERINGIA_DISK").to_string();
    if disk.is_empty() && !var(env, "BERINGIA_GOLDEN").is_empty() {
        log(&format!("copying the golden image for run {run_id}"));
        disk = disk::copy(env, sys, &run_id)?;
    }
    if !disk.is_empty() {
        let m = fs::metadata(sys.path(&disk));
        if !m.as_ref().is_ok_and(|m| m.is_file() || m.file_type().is_block_device()) {
            return Err(format!("no disk image at {disk}"));
        }
    }
    let osk = var(env, "BERINGIA_OSK_FILE").to_string();
    if !osk.is_empty() && !Path::new(&osk).is_file() {
        return Err(format!("no DSMOS key file at {osk}"));
    }
    // The booter of a Mac names the system's APFS volume group in /chosen, and XNU takes the root volume by it
    // (native/linux/loader/boot.c). Ours reads it from the disk itself. A disk without one system volume in a volume
    // group has none, and neither has a boot from a ramdisk: XNU then takes the root device from rd= in the boot
    // arguments.
    let mut boot_uuid = String::new();
    if !disk.is_empty() && ramdisk.is_empty() {
        let o = sys
            .tool("python3")
            .arg("-I")
            .arg(env.root().join("tools/disk/apfs-volumes.py"))
            .args(["--boot-group", &disk])
            .output()
            .map_err(|e| format!("python3: {e}"))?;
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        if o.status.success() {
            boot_uuid = text.trim().to_string();
        } else {
            let why = text.trim();
            log(&format!(
                "no boot volume group ({}): the root device is the boot arguments' rd=",
                why.rsplit(": ").next().unwrap_or(why)
            ));
        }
        prep_mark("boot volume group (apfs-volumes.py)");
    }

    // the run directory (BERINGIA_RUNS_DIR): never reused, so one run's evidence is not overwritten by the next
    let run_dir = format!("{}/{run_id}", var(env, "BERINGIA_RUNS_DIR"));
    fs::create_dir_all(sys.path(&run_dir)).map_err(|e| format!("{run_dir}: {e}"))?;
    if !win_dir.is_empty() {
        let _ = fs::create_dir_all(sys.path(format!("{win_dir}/run")));
    }
    let trace = match var(env, "BERINGIA_TRACE") {
        "" => format!("{run_dir}/trace.txt"),
        t => t.to_string(),
    };
    let rev = |dir: &str| {
        sys.text(
            "git",
            ["-c", "safe.directory=*", "-C", dir, "describe", "--always", "--dirty"],
        )
        .unwrap_or_else(|| "unknown".into())
    };
    let none = |v: &str, what: &str| if v.is_empty() { what.to_string() } else { v.to_string() };
    let fb = env.get("BERINGIA_FB");
    let mut meta = vec![
        format!("run_id={run_id}"),
        format!("date={}", sys.text("date", ["-Is"]).unwrap_or_default()),
        format!("host_kernel={}", sys.text("uname", ["-r"]).unwrap_or_default()),
        format!("host_cmdline={}", sys.value("/proc/cmdline").unwrap_or_default()),
        format!("beringia_rev={}", rev(&env.root().display().to_string())),
        format!("xnu_src={}", var(env, "BERINGIA_XNU_SRC")),
        format!("xnu_rev={}", rev(var(env, "BERINGIA_XNU_SRC"))),
        format!(
            "kernel_sha256={}",
            sys.text("sha256sum", [&img])
                .unwrap_or_default()
                .split(' ')
                .next()
                .unwrap_or("")
        ),
        format!(
            "instance={bi}{}",
            if instance_set {
                format!(" (of {})", rules::INSTANCES)
            } else {
                String::new()
            }
        ),
        format!("carve={carve}"),
        format!("ram={}", none(var(env, "BERINGIA_RUN_RAM"), "<none>")),
        format!("boot_args={}", none(var(env, "BERINGIA_BOOT_ARGS"), "<loader default>")),
        format!("ramdisk={}", none(&ramdisk, "<none>")),
        format!("disk={}", none(&disk, "<none>")),
        format!("boot_uuid={}", none(&boot_uuid, "<none>")),
        format!("golden={}", none(var(env, "BERINGIA_GOLDEN"), "<none>")),
    ];
    if !var(env, "BERINGIA_NOTE").is_empty() {
        meta.push(format!("note={}", var(env, "BERINGIA_NOTE")));
    }
    meta.push(format!(
        "dsmos_key={}",
        if osk.is_empty() { "none" } else { "supplied" }
    ));
    meta.push(format!("fb={}", fb.unwrap_or("<loader default>")));
    meta.push(format!("linux_cpu={first}"));
    meta.push(format!("ncpus={count}"));
    let meta_path = sys.path(format!("{run_dir}/meta.txt"));
    fs::write(&meta_path, meta.join("\n") + "\n").map_err(|e| format!("{}: {e}", meta_path.display()))?;
    prep_mark("run directory and meta.txt");
    if win_dir.is_empty() {
        eprintln!("note: BERINGIA_WIN_DIR is not set: the Windows-side watchdog is not armed");
    }

    // From here to the insmods, one boot at a time on the whole machine, whatever the instance or the distribution:
    // the check that no other instance has this run's CPUs or memory, the saved host settings, the kernel log, the
    // VMBus channel moves. Two writes for the same VMBus channel at once can leave one writer waiting for good (run
    // 20261201-221042).
    let mstate = var(env, "BERINGIA_MACHINE_STATE").to_string();
    let _ = fs::create_dir_all(sys.path(&mstate));
    let mut boot_lock = Flock::take(&sys.path(format!("{mstate}/boot.lock")), wait_secs())
        .map_err(|e| format!("{mstate}/boot.lock: {e}"))?
        .ok_or_else(|| format!("another boot holds {mstate}/boot.lock"))?;
    let others_cpus = machine::check_others(sys, bi, first, count, &carve)?;
    let failfast = (var(env, "BERINGIA_FAILFAST") != "0").then(|| num(env, "BERINGIA_STALL_SECS", 20));
    host_settings::apply(sys, &mstate, failfast)?;

    // The kernel log is the machine's: cleared only when no other instance is loaded and none is booting or stopping
    // in this distribution (its run.lock is held).
    let mut clear = !machine::others_active(sys, bi);
    for i in 0..rules::INSTANCES {
        let l = sys.path(format!(
            "/run/beringia{}/run.lock",
            if i == 0 { String::new() } else { i.to_string() }
        ));
        if i != bi && l.exists() && !Flock::free(&l) {
            clear = false;
        }
    }
    if clear {
        sys.quiet("dmesg", ["-C"]);
    }
    // a marker in the kernel log: the host-side console log holds the whole VM's history (the watchdog copies only this
    // run's part), and experiment cuts this run's part out of it from here (console-run.log)
    let prefix = var(env, "BERINGIA_LOG_PREFIX");
    let _ = sys.write("/dev/kmsg", &format!("{prefix} run {run_id} begins\n"));
    let _ = fs::write(sys.path(&trace), "");

    // arm the watchdog just before the risky part (stop removes it); at the end of the armed period the watchdog
    // runs stop_script itself. Only where there is one: BERINGIA_WIN_RUN comes with BERINGIA_WIN_DIR.
    let win_run = var(env, "BERINGIA_WIN_RUN").to_string();
    let mut arm = String::new();
    if !win_run.is_empty() {
        let _ = fs::create_dir_all(sys.path(&win_run));
        arm = format!("{win_run}/armed");
        let now: u64 = sys.text("date", ["+%s"]).and_then(|s| s.parse().ok()).unwrap_or(0);
        // the watchdog runs it with `wsl -u root -e`, from a Windows directory: this program, as it booted the run, told
        // which tree it is (a program in a build root outside the tree would otherwise find no local.env)
        let stop = format!(
            "env BERINGIA_ROOT={} {} stop --run",
            env.root().display(),
            std::env::current_exe().map_err(|e| e.to_string())?.display()
        );
        let lines = format!(
            "run_id={run_id}\ninstance={bi}\nrun_dir={}\nrun_dir_wsl={run_dir}\ndistro={}\nexpires={}\nstop_script={}\n",
            sys.text("wslpath", ["-w", &run_dir]).unwrap_or_default(),
            machine::wsl_distro(sys),
            now + num::<u64>(env, "BERINGIA_WATCH_MINUTES", 60) * 60,
            stop,
        );
        let tmp = sys.path(format!("{arm}.tmp"));
        fs::write(&tmp, lines)
            .and_then(|()| fs::rename(&tmp, sys.path(&arm)))
            .map_err(|e| format!("{arm}: {e}"))?;
        let _ = fs::write(sys.path(format!("{win_run}/last")), format!("{run_dir}\n"));
    }

    // If loading fails, do not leave a dead run armed for the watchdog to act on later, nor the fail-fast settings on;
    // unload only what this loaded (a module of that name may be another distribution's run).
    let mut loaded = (false, false);
    let r = load(
        env,
        sys,
        &mut loaded,
        &run_dir,
        bi,
        first,
        count,
        &carve,
        &others_cpus,
        &fw,
        &disk,
        &ramdisk,
        &osk,
        &boot_uuid,
        &trace,
    );
    if let Err(e) = r {
        if loaded.1 {
            sys.quiet("rmmod", [var(env, "BERINGIA_XNU_MOD")]);
        }
        if loaded.0 {
            sys.quiet("rmmod", [var(env, "BERINGIA_HOST_MOD")]);
        }
        if !arm.is_empty() && sys.exists(&arm) {
            let _ = fs::rename(sys.path(&arm), sys.path(format!("{run_dir}/armed.load-failed")));
        }
        host_settings::restore(sys, &mstate, bi, true);
        if let Some(mut l) = xlock.take() {
            l.release();
        }
        eprintln!("error: {e}");
        return Err("loading the modules failed; watchdog disarmed".into());
    }
    if let Some(mut l) = xlock.take() {
        l.keep(); // the run holds it until stop
    }
    run_lock.release(); // the loaded modules now mark the run as active; stop may take the lock
    boot_lock.release(); // and another instance's boot may go on: both modules are in, with their parameters

    sleep(Duration::from_secs(secs));
    let dmesg = sys.text("dmesg", [] as [&str; 0]).unwrap_or_default();
    let keys = [prefix, "BUG:", "Oops:", "RIP:", "WARNING:", "rcu:", "watchdog:"];
    let lines: Vec<&str> = dmesg
        .lines()
        .filter(|l| keys.iter().any(|k| !k.is_empty() && l.contains(k)))
        .collect();
    for l in &lines[lines.len().saturating_sub(200)..] {
        println!("{l}");
    }
    let _ = fs::write(sys.path(format!("{run_dir}/dmesg.txt")), format!("{dmesg}\n"));
    println!(
        "run {run_id}: {run_dir} ({}{} beringia stop --run to end)",
        if arm.is_empty() { "" } else { "watchdog armed; " },
        if instance_set {
            format!(" BERINGIA_INSTANCE={bi}")
        } else {
            String::new()
        }
    );
    Ok(())
}

/// The risky part: VMBus channels off the hosted CPUs, the modules in.
#[allow(clippy::too_many_arguments)]
fn load(
    env: &Env,
    sys: &Sys,
    loaded: &mut (bool, bool),
    run_dir: &str,
    bi: u32,
    first: u32,
    count: u32,
    carve: &str,
    others_cpus: &[(u32, u32)],
    fw: &str,
    disk: &str,
    ramdisk: &str,
    osk: &str,
    boot_uuid: &str,
    trace: &str,
) -> Result<(), String> {
    let _ = bi;
    // Keep Hyper-V's VMBus channels off the CPUs XNU will run on: with 4 hosted CPUs on Linux CPUs 1-4, where Hyper-V
    // had bound four of netvsc's channels, eth0 received nothing for the whole run (2026-12-01); a hosted CPU runs the
    // softirqs its channels' interrupts raise only between its stretches in XNU. A channel that cannot be moved is left
    // alone. Off the CPUs of every instance that runs, and with BERINGIA_INSTANCE off both instances' CPUs.
    let mut hosted: Vec<(u32, u32)> = vec![(first, count)];
    hosted.extend_from_slice(others_cpus);
    if !var(env, "BERINGIA_INSTANCE").is_empty() {
        let ncpus: u64 = num(env, "BERINGIA_NCPUS", 1);
        for i in 0..rules::INSTANCES as u64 {
            let own = |n: &str| env.get(&format!("{n}_{i}")).filter(|v| !v.is_empty());
            let (f, c) = rules::instance_cpus(i, ncpus, own("BERINGIA_LINUX_CPU"), own("BERINGIA_NCPUS"));
            hosted.push((f.parse().unwrap_or(0), c.parse().unwrap_or(0)));
        }
    }
    let is_hosted = |c: u32| hosted.iter().any(|&(f, n)| c >= f && c < f + n);
    // SAFETY: sysconf has no preconditions.
    let all = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_CONF) }.max(1) as u32;
    let spares: Vec<u32> = (0..all).filter(|&c| !is_hosted(c)).collect();
    let mut moves = Vec::new();
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(devs) = fs::read_dir(sys.path("/sys/bus/vmbus/devices")) {
        for d in devs.flatten() {
            if let Ok(chans) = fs::read_dir(d.path().join("channels")) {
                for c in chans.flatten() {
                    files.push(c.path().join("cpu"));
                }
            }
        }
    }
    files.sort();
    for f in files {
        if spares.is_empty() || !writable(&f) {
            continue;
        }
        let Some(cpu) = fs::read_to_string(&f).ok().and_then(|v| v.trim().parse::<u32>().ok()) else {
            continue;
        };
        if !is_hosted(cpu) {
            continue;
        }
        let to = spares[moves.len() % spares.len()];
        if fs::write(&f, format!("{to}\n")).is_ok() {
            let chan = f
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let dev = f
                .ancestors()
                .nth(3)
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            log(&format!("VMBus channel {chan} of {dev}: CPU {cpu} -> {to}"));
            moves.push(format!("{chan}:{cpu}->{to}"));
        }
    }
    let meta = sys.path(format!("{run_dir}/meta.txt"));
    let mut m = fs::read_to_string(&meta).unwrap_or_default();
    m.push_str(&format!("vmbus_moved={}\n", moves.join(" ")));
    let _ = fs::write(&meta, m);
    prep_mark("lock, host settings, watchdog, VMBus channels");

    // A regular file left at a device path (an injector's "wb" open while the module was not loaded) shadows the
    // misc device devtmpfs would create: every write goes to the file and the run looks deaf (2026-12-04).
    let sfx = var(env, "BERINGIA_SFX");
    for d in DEVICES {
        let p = sys.path(format!("/dev/{d}{sfx}"));
        if let Ok(m) = fs::symlink_metadata(&p) {
            if !m.file_type().is_char_device() {
                println!("removing stale non-device /dev/{d}{sfx}");
                let _ = fs::remove_file(&p);
            }
        }
    }

    // linux_cpu=/ncpus=: the placement the loader gets below, so beringia_host can create every AP thread at load
    // instead of inside the guest's CPU_START (whose 10 s poll a busy host can miss: native/linux/host/cpu.c).
    let host_ko = env
        .root()
        .join(format!("native/linux/host/{}.ko", var(env, "BERINGIA_HOST_MOD")));
    let mut args = vec![
        format!("carve={carve}"),
        format!("linux_cpu={first}"),
        format!("ncpus={count}"),
    ];
    if !var(env, "BERINGIA_RUN_RAM").is_empty() {
        args.push(format!("ram={}", var(env, "BERINGIA_RUN_RAM")));
    }
    if !trace.is_empty() {
        args.push(format!("trace={trace}"));
    }
    insmod(sys, &host_ko, &args)?;
    loaded.0 = true;
    prep_mark("host module (insmod)");
    // The devices of the console channel, the remote Metal rings, BeringiaFS's server end and the sound (0600), and
    // the input (0660), are the tree owner's too: beringia, beringia-gpud, beringia-fsd and beringia-audiod run as
    // that user, without sudo.
    let (uid, gid, _) = owner(env);
    for v in [
        "BERINGIA_CHAN_DEV",
        "BERINGIA_GPU_DEV",
        "BERINGIA_FS_DEV",
        "BERINGIA_AUDIO_DEV",
        "BERINGIA_INPUT_DEV",
    ] {
        let p = sys.path(var(env, v));
        if fs::metadata(&p).is_ok_and(|m| m.file_type().is_char_device()) {
            let _ = std::os::unix::fs::chown(&p, Some(uid), None);
        }
    }
    // that user's multiplexer keeps its socket in a directory of the user's in this instance's state directory,
    // which only root can make: without it a session without XDG_RUNTIME_DIR cannot use the channel
    if uid != 0 {
        let d = sys.path(format!("{}/mux-{uid}", var(env, "BERINGIA_STATE")));
        let _ = fs::create_dir_all(&d);
        let _ = std::os::unix::fs::chown(&d, Some(uid), Some(gid));
        let _ = fs::set_permissions(&d, fs::Permissions::from_mode(0o700));
    }
    let xnu_ko = env
        .root()
        .join(format!("native/linux/loader/{}.ko", var(env, "BERINGIA_XNU_MOD")));
    let mut args = vec![
        format!("kernel={fw}/kernel"),
        format!("linux_cpu={first}"),
        format!("ncpus={count}"),
    ];
    if !ramdisk.is_empty() {
        args.push(format!("ramdisk={fw}/ramdisk"));
    }
    if !disk.is_empty() {
        args.push(format!("disk={disk}"));
    }
    if !osk.is_empty() {
        args.push(format!("osk={osk}"));
    }
    if let Some(fb) = env.get("BERINGIA_FB") {
        args.push(format!("fb={fb}"));
    }
    if !boot_uuid.is_empty() {
        args.push(format!("boot_uuid={boot_uuid}"));
    }
    // module parameters are split at spaces unless the value is in double quotes, which must reach the kernel
    if !var(env, "BERINGIA_BOOT_ARGS").is_empty() {
        args.push(format!("boot_args=\"{}\"", var(env, "BERINGIA_BOOT_ARGS")));
    }
    insmod(sys, &xnu_ko, &args)?;
    loaded.1 = true;
    prep_mark("loader module (insmod): XNU starts");
    Ok(())
}

fn writable(p: &Path) -> bool {
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    // SAFETY: a NUL-terminated path.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

fn insmod(sys: &Sys, ko: &Path, args: &[String]) -> Result<(), String> {
    let ok = sys
        .tool("insmod")
        .arg(ko)
        .args(args)
        .status()
        .is_ok_and(|s| s.success());
    if ok {
        Ok(())
    } else {
        Err(format!("insmod {} failed", ko.display()))
    }
}
