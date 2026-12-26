// SPDX-License-Identifier: GPL-2.0-only
//! `beringia boot [SECONDS]`: build (unless `BERINGIA_NO_BUILD=1`), ensure the resident `beringia_host.ko` +
//! `beringia_xnu.ko` pair is loaded, and create + boot hosted XNU instance `N` via `/dev/beringia-ctl` (ADR 0019).
//! XNU keeps running after this returns; `beringia stop --run` shuts down and destroys the instance and disarms the
//! watchdog.
//!
//! One run per instance at a time: boot and stop serialize on the instance's `/run/beringia/<N>/run.lock`, and a boot
//! refuses while instance `N` is already active (`/sys/class/beringia/inst<N>`). Every distribution of the WSL VM
//! shares one kernel and its carve-outs but has its own `/run`, so with `BERINGIA_WIN_DIR` a run also holds
//! `$BERINGIA_WIN_DIR/run[N].lock` until stop.
use std::fs;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use beringia_abi::{
    beringia_ctl_create, BERINGIA_CPU_AUTO, BERINGIA_CREATE_F_HAVE_CSR, BERINGIA_CREATE_F_HAVE_OSK,
    BERINGIA_CREATE_F_OTA_RAMDISK,
};
use beringia_core::rules;
use beringia_core::Env;

use super::common::{build_modules, install, log, num, owner, prep_mark, var};
use super::ctl;
use super::lock::{wait_secs, Flock, Taken, WinLock};
use super::sys::Sys;
use super::{disk, host_settings, machine};

/// Per-instance char devices created under `/dev/beringia/<N>/`, which a stale regular file would shadow.
const DEVICES: [&str; 6] = ["gpu", "fb", "input", "chan", "fs", "audio"];

/// Optional CLI overrides for `beringia boot`.
#[derive(Debug, Default, Clone)]
pub struct BootOverrides {
    pub cpus: Option<u32>,
    pub linux_cpu: Option<u32>,
    pub ram: Option<String>,
    pub low_ram: Option<String>,
}

fn parse_fb(fb: &str) -> Result<(u32, u32), String> {
    let (w, h) = fb
        .split_once('x')
        .or_else(|| fb.split_once('X'))
        .ok_or_else(|| format!("BERINGIA_FB={fb}: want WxH"))?;
    let w: u32 = w.trim().parse().map_err(|_| format!("BERINGIA_FB={fb}: bad width"))?;
    let h: u32 = h.trim().parse().map_err(|_| format!("BERINGIA_FB={fb}: bad height"))?;
    Ok((w, h))
}

fn read_osk_64(path: &str) -> Result<[u8; 64], String> {
    let raw = fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let trimmed = match raw.iter().rposition(|&b| b != b'\n' && b != b'\r') {
        Some(end) => &raw[..=end],
        None => &[],
    };
    if trimmed.len() != 64 {
        return Err(format!("DSMOS key file {path} is {} bytes (want 64)", trimmed.len()));
    }
    let mut out = [0u8; 64];
    out.copy_from_slice(trimmed);
    Ok(out)
}

pub fn boot(env: &Env, sys: &Sys, secs: u64, ov: &BootOverrides) -> Result<(), String> {
    if !sys.is_root() {
        return Err("run as root (wsl -u root)".into());
    }
    let carve = var(env, "BERINGIA_CARVE").to_string();
    let pool_ram = var(env, "BERINGIA_RAM").to_string();
    if carve.is_empty() && pool_ram.is_empty() && !machine::module_loaded(sys, "beringia_host") {
        return Err("set BERINGIA_CARVE to the memmap= reservations (docs/setup/wsl2.md)".into());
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
            "a run of instance {bi} is still active (inst{bi} is active; {}end it with{} beringia stop --run)",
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

    let first_cpu: u32 = match ov.linux_cpu {
        Some(c) => c,
        None => match var(env, "BERINGIA_RUN_LINUX_CPU") {
            "" | "auto" => BERINGIA_CPU_AUTO,
            s => s
                .parse()
                .map_err(|_| format!("BERINGIA_RUN_LINUX_CPU={s}: want a CPU number or 'auto'"))?,
        },
    };
    let count: u32 = ov.cpus.unwrap_or_else(|| num(env, "BERINGIA_RUN_NCPUS", 1)).max(1);

    let ram_spec = ov
        .ram
        .clone()
        .or_else(|| {
            let v = var(env, "BERINGIA_RUN_RAM");
            (!v.is_empty()).then(|| v.to_string())
        })
        .unwrap_or_default();
    let explicit_ram_bytes = if !ram_spec.is_empty() {
        Some(
            rules::parse_size_bytes(&ram_spec)
                .ok_or_else(|| format!("invalid RAM size {ram_spec:?} (want e.g. 4G, 2048M)"))?,
        )
    } else {
        None
    };

    let low_spec = ov
        .low_ram
        .clone()
        .or_else(|| {
            env.get(&format!("BERINGIA_LOW_RAM_{bi}"))
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        })
        .or_else(|| {
            env.get("BERINGIA_INST_LOW_RAM")
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_default();
    let explicit_low_bytes = if !low_spec.is_empty() {
        Some(
            rules::parse_size_bytes(&low_spec)
                .ok_or_else(|| format!("invalid low RAM size {low_spec:?} (want e.g. 256M, 1G)"))?,
        )
    } else {
        None
    };

    // the lock across distributions, on the Windows side
    let win_dir = var(env, "BERINGIA_WIN_DIR").to_string();
    let mut xlock: Option<WinLock> = None;
    if !win_dir.is_empty() {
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
        let owner_text = format!(
            "distro={}\nrun_id={run_id}\ninstance={bi}\nboot_id={boot_id}\nstarted={}\n",
            machine::wsl_distro(sys),
            sys.text("date", ["-Is"]).unwrap_or_default()
        );
        match WinLock::take(&sys.path(&lockdir), &boot_id, &owner_text).map_err(|e| format!("{lockdir}: {e}"))? {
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
        return Err(format!("no {img} (beringia xnu build)"));
    }
    // per instance firmware staging: another instance's boot may stage a different kernel concurrently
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
    let osk_bytes = if !osk.is_empty() {
        if !Path::new(&osk).is_file() {
            return Err(format!("no DSMOS key file at {osk}"));
        }
        Some(read_osk_64(&osk)?)
    } else {
        None
    };

    let mut boot_uuid = var(env, "BERINGIA_BOOT_UUID").to_string();
    if boot_uuid.is_empty() && !disk.is_empty() && var(env, "BERINGIA_OTA_RAMDISK") == "1" {
        use beringia_image::apfs;
        if let Ok(c) = apfs::read(&sys.path(&disk)) {
            if let Some(vol) = c
                .volumes
                .iter()
                .find(|v| v.role == 0x40)
                .or_else(|| c.volumes.iter().find(|v| v.role == 1))
            {
                boot_uuid = vol.uuid.to_ascii_uppercase();
            }
        }
    } else if boot_uuid.is_empty() && !disk.is_empty() && ramdisk.is_empty() {
        use beringia_image::apfs;
        match apfs::read(&sys.path(&disk)).and_then(|c| apfs::boot_group(&c.volumes)) {
            Ok(group) => boot_uuid = group,
            Err(why) => log(&format!(
                "no boot volume group ({why}): the root device is the boot arguments' rd="
            )),
        }
        prep_mark("boot volume group");
    }

    let (fb_width, fb_height) = match env.get("BERINGIA_FB") {
        Some(fb) if !fb.is_empty() => parse_fb(fb)?,
        _ => (0, 0),
    };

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
    let fb_str = env.get("BERINGIA_FB");
    let first_str = if first_cpu == BERINGIA_CPU_AUTO {
        "auto".to_string()
    } else {
        first_cpu.to_string()
    };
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
        format!("instance={bi}"),
        format!("carve={carve}"),
        format!("ram={}", none(&ram_spec, "<pool default>")),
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
    meta.push(format!("fb={}", fb_str.unwrap_or("<loader default>")));
    meta.push(format!("linux_cpu={first_str}"));
    meta.push(format!("ncpus={count}"));
    let meta_path = sys.path(format!("{run_dir}/meta.txt"));
    fs::write(&meta_path, meta.join("\n") + "\n").map_err(|e| format!("{}: {e}", meta_path.display()))?;
    prep_mark("run directory and meta.txt");
    if win_dir.is_empty() {
        eprintln!("note: BERINGIA_WIN_DIR is not set: the Windows-side watchdog is not armed");
    }

    // Serialize machine-wide boot steps (module loading, host settings, kernel log, VMBus channel moves, instance
    // creation) across instances and WSL distributions.
    let mstate = var(env, "BERINGIA_MACHINE_STATE").to_string();
    let _ = fs::create_dir_all(sys.path(&mstate));
    let mut boot_lock = Flock::take(&sys.path(format!("{mstate}/boot.lock")), wait_secs())
        .map_err(|e| format!("{mstate}/boot.lock: {e}"))?
        .ok_or_else(|| format!("another boot holds {mstate}/boot.lock"))?;
    let failfast = (var(env, "BERINGIA_FAILFAST") != "0").then(|| num(env, "BERINGIA_STALL_SECS", 20));
    host_settings::apply(sys, &mstate, failfast)?;

    // Clear the machine kernel log only when no other instance is active or booting/stopping.
    let mut clear = !machine::others_active(sys, bi);
    if clear {
        if let Ok(rd) = fs::read_dir(sys.path("/run/beringia")) {
            for e in rd.flatten() {
                let name = e.file_name();
                if let Some(i) = name.to_str().and_then(|s| s.parse::<u32>().ok()) {
                    let l = e.path().join("run.lock");
                    if i != bi && l.exists() && !Flock::free(&l) {
                        clear = false;
                        break;
                    }
                }
            }
        }
    }
    if clear {
        sys.quiet("dmesg", ["-C"]);
    }
    let prefix = var(env, "BERINGIA_LOG_PREFIX");
    let _ = sys.write("/dev/kmsg", &format!("{prefix} run {run_id} begins\n"));
    let _ = fs::write(sys.path(&trace), "");

    let win_run = var(env, "BERINGIA_WIN_RUN").to_string();
    let mut arm = String::new();
    if !win_run.is_empty() {
        let _ = fs::create_dir_all(sys.path(&win_run));
        arm = format!("{win_run}/armed");
        let now: u64 = sys.text("date", ["+%s"]).and_then(|s| s.parse().ok()).unwrap_or(0);
        let stop = format!(
            "env BERINGIA_ROOT={} {} -i {bi} stop --run",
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

    let mut loaded_now = (false, false);
    let r = load_and_create(
        env,
        sys,
        &mut loaded_now,
        &run_dir,
        bi,
        instance_set,
        first_cpu,
        count,
        explicit_ram_bytes,
        explicit_low_bytes,
        fb_width,
        fb_height,
        &fw,
        &disk,
        &ramdisk,
        osk_bytes,
        &boot_uuid,
        &trace,
    );
    if let Err(e) = r {
        // Only unload resident modules if THIS boot loaded them and no other instances exist.
        if !machine::others_active(sys, bi) {
            if loaded_now.1 {
                sys.quiet("rmmod", ["beringia_xnu"]);
            }
            if loaded_now.0 {
                sys.quiet("rmmod", ["beringia_host"]);
            }
        }
        if !arm.is_empty() && sys.exists(&arm) {
            let _ = fs::rename(sys.path(&arm), sys.path(format!("{run_dir}/armed.load-failed")));
        }
        host_settings::restore(sys, &mstate, bi, true);
        if let Some(mut l) = xlock.take() {
            l.release();
        }
        eprintln!("error: {e}");
        return Err("creating the instance failed; watchdog disarmed".into());
    }

    // Record the disk path in the instance's state dir so `machine::disk_in_use` protects it while active.
    if !disk.is_empty() {
        let _ = fs::write(sys.path(format!("{state}/disk")), format!("{disk}\n"));
    } else {
        let _ = fs::remove_file(sys.path(format!("{state}/disk")));
    }

    if let Some(mut l) = xlock.take() {
        l.keep(); // the run holds it until stop
    }
    run_lock.release();
    boot_lock.release();

    sleep(Duration::from_secs(secs));
    let dmesg = sys.text("dmesg", [] as [&str; 0]).unwrap_or_default();
    let keys = [
        prefix,
        "beringia:",
        "BUG:",
        "Oops:",
        "RIP:",
        "WARNING:",
        "rcu:",
        "watchdog:",
    ];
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

/// Move Hyper-V VMBus channels off every Linux CPU claimed by any active instance.
fn move_vmbus_channels(sys: &Sys, run_dir: &str, hosted_cpus: &[u32]) {
    let is_hosted = |c: u32| hosted_cpus.contains(&c);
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
}

#[allow(clippy::too_many_arguments)]
fn load_and_create(
    env: &Env,
    sys: &Sys,
    loaded_now: &mut (bool, bool),
    run_dir: &str,
    bi: u32,
    instance_set: bool,
    first_cpu: u32,
    count: u32,
    explicit_ram_bytes: Option<u64>,
    explicit_low_bytes: Option<u64>,
    fb_width: u32,
    fb_height: u32,
    fw: &str,
    disk: &str,
    ramdisk: &str,
    osk_bytes: Option<[u8; 64]>,
    boot_uuid: &str,
    trace: &str,
) -> Result<(), String> {
    // 1. Ensure resident beringia_host.ko and beringia_xnu.ko are loaded.
    *loaded_now = ctl::ensure_loaded(env, sys)?;
    prep_mark("resident host and loader modules ready");

    // 2. Clean up any stale non-char-device files shadowing `/dev/beringia/<bi>/*`.
    for d in DEVICES {
        let p = sys.path(format!("/dev/beringia/{bi}/{d}"));
        if let Ok(m) = fs::symlink_metadata(&p) {
            if !m.file_type().is_char_device() {
                println!("removing stale non-device /dev/beringia/{bi}/{d}");
                let _ = fs::remove_file(&p);
            }
        }
    }

    // 3. Determine per-instance RAM allocation from pool if not explicitly requested.
    let (ram_bytes, mut low_bytes) = match (explicit_ram_bytes, explicit_low_bytes) {
        (Some(r), Some(l)) => (r, l),
        (Some(r), None) => (r, 0),
        (None, Some(l)) => (0, l),
        (None, None) => {
            if !instance_set {
                // Single-instance default: take the entire remaining RAM pool.
                (0, 0)
            } else {
                // Multi-instance without explicit --ram/BERINGIA_RAM_N: default to half the pool so 2 instances
                // fit cleanly without extra flags (matching ADR 0009 ergonomics while allowing N instances with --ram).
                if let Ok(inf) = ctl::info(sys) {
                    let total = inf.total_low_bytes + inf.total_high_bytes;
                    let free = inf.free_low_bytes + inf.free_high_bytes;
                    let half = (total / 2) & !0x1f_ffff;
                    let want = half.min(free & !0x1f_ffff);
                    let low = (256u64 << 20).min(inf.free_low_bytes & !0x1f_ffff);
                    (want, low)
                } else {
                    (0, 0)
                }
            }
        }
    };
    // Apple's OTA Update Ramdisk (x86_64SURamDisk.dmg, ~260 MiB) is loaded into the <4 GiB low carve-out alongside
    // the kernel (~110 MiB) and framebuffer (~34 MiB). Auto-size low_bytes when a ramdisk is attached so load_ramdisk()
    // never hits -ENOSPC against the 256 MiB default low allocation.
    if !ramdisk.is_empty() {
        if let Ok(md) = fs::metadata(ramdisk) {
            let need = ((md.len() + (256u64 << 20) + (2u64 << 20) - 1) & !((2u64 << 20) - 1)).max(512u64 << 20);
            let capped = ctl::info(sys)
                .ok()
                .map(|inf| inf.free_low_bytes & !0x1f_ffff)
                .filter(|&f| f >= (256u64 << 20))
                .map_or(need, |f| need.min(f));
            if low_bytes < capped {
                low_bytes = capped;
            }
        }
    }

    // 4. Move VMBus channels off predicted hosted CPUs BEFORE creating the instance (and refine after).
    let mut predicted = machine::all_hosted_cpus(sys);
    if first_cpu != BERINGIA_CPU_AUTO {
        predicted.extend(first_cpu..first_cpu + count);
    } else {
        // Predict the first `count` free CPUs starting from 1.
        let mut c = 1u32;
        let mut added = 0u32;
        while added < count && c < 64 {
            if !predicted.contains(&c) {
                predicted.push(c);
                added += 1;
            }
            c += 1;
        }
    }
    predicted.sort_unstable();
    predicted.dedup();
    move_vmbus_channels(sys, run_dir, &predicted);
    prep_mark("lock, host settings, watchdog, VMBus channels");

    // 5. Build and submit BERINGIA_CTL_CREATE ioctl.
    let mut req = beringia_ctl_create {
        id: bi,
        flags: 0,
        ncpus: count,
        first_linux_cpu: first_cpu,
        fb_width,
        fb_height,
        ram_bytes,
        low_bytes,
        ..Default::default()
    };
    ctl::copy_cstr(&mut req.kernel, &format!("{fw}/kernel"), "kernel")?;
    if !disk.is_empty() {
        ctl::copy_cstr(&mut req.disk, disk, "disk")?;
    }
    if !ramdisk.is_empty() {
        ctl::copy_cstr(&mut req.ramdisk, &format!("{fw}/ramdisk"), "ramdisk")?;
    }
    if !trace.is_empty() {
        ctl::copy_cstr(&mut req.trace, trace, "trace")?;
    }
    if !var(env, "BERINGIA_BOOT_ARGS").is_empty() {
        ctl::copy_cstr(&mut req.boot_args, var(env, "BERINGIA_BOOT_ARGS"), "boot_args")?;
    }
    if !boot_uuid.is_empty() {
        ctl::copy_cstr(&mut req.boot_uuid, boot_uuid, "boot_uuid")?;
    }
    let trust_cache = var(env, "BERINGIA_TRUST_CACHE");
    if !trust_cache.is_empty() && Path::new(trust_cache).is_file() {
        ctl::copy_cstr(&mut req.trust_cache, trust_cache, "trust_cache")?;
    }
    let nvram = var(env, "BERINGIA_NVRAM");
    if !nvram.is_empty() {
        let nv_path = Path::new(nvram);
        if !nv_path.exists() {
            if let Some(parent) = nv_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(nv_path, vec![0u8; 4096]);
        }
        if nv_path.is_file() {
            ctl::copy_cstr(&mut req.nvram, nvram, "nvram")?;
        }
    }
    let root_hash = var(env, "BERINGIA_ROOT_HASH");
    if !root_hash.is_empty() {
        ctl::copy_cstr(&mut req.root_hash, root_hash, "root_hash")?;
    }
    let csr_str = var(env, "BERINGIA_CSR_CONFIG");
    if !csr_str.is_empty() {
        let parsed = csr_str
            .strip_prefix("0x")
            .or_else(|| csr_str.strip_prefix("0X"))
            .map(|h| u32::from_str_radix(h, 16))
            .unwrap_or_else(|| csr_str.parse::<u32>())
            .map_err(|e| format!("BERINGIA_CSR_CONFIG={csr_str}: {e}"))?;
        req.flags |= BERINGIA_CREATE_F_HAVE_CSR;
        req.csr_config = parsed;
    }
    if var(env, "BERINGIA_OTA_RAMDISK") == "1" {
        req.flags |= BERINGIA_CREATE_F_OTA_RAMDISK;
    }
    if let Some(mut key) = osk_bytes {
        req.flags |= BERINGIA_CREATE_F_HAVE_OSK;
        for (d, &b) in req.osk.iter_mut().zip(key.iter()) {
            *d = b as libc::c_char;
        }
        key.fill(0);
    }

    let create_res = ctl::create(sys, &mut req);
    // Always wipe the OSK buffer on the stack before returning.
    req.osk.fill(0);
    let assigned_id = create_res?;
    prep_mark("instance created via /dev/beringia-ctl: XNU starts");

    // 6. Grant the tree owner access to `/dev/beringia/<id>/{chan,gpu,fs,audio,input}` and mux dir.
    let (uid, gid, _) = owner(env);
    for kind in ["chan", "gpu", "fs", "audio", "input"] {
        let p = sys.path(format!("/dev/beringia/{assigned_id}/{kind}"));
        if fs::metadata(&p).is_ok_and(|m| m.file_type().is_char_device()) {
            let _ = std::os::unix::fs::chown(&p, Some(uid), None);
        }
    }
    if uid != 0 {
        let d = sys.path(format!("{}/mux-{uid}", var(env, "BERINGIA_STATE")));
        let _ = fs::create_dir_all(&d);
        let _ = std::os::unix::fs::chown(&d, Some(uid), Some(gid));
        let _ = fs::set_permissions(&d, fs::Permissions::from_mode(0o700));
    }

    // Refine VMBus placement if kernel auto-selected different CPUs than predicted.
    let actual = machine::all_hosted_cpus(sys);
    if actual != predicted {
        move_vmbus_channels(sys, run_dir, &actual);
    }
    Ok(())
}

fn writable(p: &Path) -> bool {
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    // SAFETY: a NUL-terminated path.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}
