// SPDX-License-Identifier: GPL-2.0-only
//! beringia boot, stop and disk without a machine: the program runs with BERINGIA_TEST_SYSROOT (its /proc, /sys,
//! /dev, /run, /lib/firmware there) and fake system programs in front of PATH, which log what they are asked and
//! play the kernel's part (insmod and rmmod keep /proc/modules and /sys/module/NAME/parameters). Moved with the
//! behaviours of scripts/run/boot.sh, stop.sh and disk-copy.sh that the Python tests held (migration step 5).
#![cfg(unix)]
#![cfg(unix)]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Machine {
    dir: PathBuf,
}

const FAKES: &[(&str, &str)] = &[
    (
        "insmod",
        r#"echo "insmod $*" >> "$FAKE_LOG"
m=$(basename "$1" .ko); shift
case " ${FAKE_INSMOD_FAIL:-} " in *" $m "*) echo "insmod: ERROR: could not insert module $m" >&2; exit 1 ;; esac
echo "$m 16384 0 - Live 0x0" >> "$BERINGIA_TEST_SYSROOT/proc/modules"
mkdir -p "$BERINGIA_TEST_SYSROOT/sys/module/$m/parameters"
for a; do printf '%s\n' "${a#*=}" > "$BERINGIA_TEST_SYSROOT/sys/module/$m/parameters/${a%%=*}"; done
case $m in beringia_xnu*) echo "${FAKE_STATE:-running}" > "$BERINGIA_TEST_SYSROOT/sys/module/$m/parameters/state"; : > "$BERINGIA_TEST_SYSROOT/sys/module/$m/parameters/shutdown" ;; esac"#,
    ),
    (
        "rmmod",
        r#"echo "rmmod $*" >> "$FAKE_LOG"
case " ${FAKE_RMMOD_FAIL:-} " in *" $1 "*) exit 1 ;; esac
grep -v "^$1 " "$BERINGIA_TEST_SYSROOT/proc/modules" > "$BERINGIA_TEST_SYSROOT/proc/modules.new"
mv "$BERINGIA_TEST_SYSROOT/proc/modules.new" "$BERINGIA_TEST_SYSROOT/proc/modules"
rm -rf "$BERINGIA_TEST_SYSROOT/sys/module/$1""#,
    ),
    (
        "dmesg",
        r#"case "$*" in
-C) echo "dmesg -C" >> "$FAKE_LOG"; : > "$BERINGIA_TEST_SYSROOT/dev/kmsg" ;;
-n*) echo "dmesg $*" >> "$FAKE_LOG" ;;
*) cat "$BERINGIA_TEST_SYSROOT/dev/kmsg" ;;
esac"#,
    ),
    (
        "sysctl",
        r#"echo "sysctl $*" >> "$FAKE_LOG"; [ "$1" = -n ] && echo 0; exit 0"#,
    ),
    ("findmnt", r#"echo drvfs"#),
    ("fuser", r#"exit 1"#),
    ("make", r#"echo "make $*" >> "$FAKE_LOG""#),
    ("runuser", r#"echo "runuser $*" >> "$FAKE_LOG""#),
    ("wslpath", r#"echo 'C:\fake'"#),
    ("modprobe", r#"exit 1"#),
    ("dmsetup", r#"exit 1"#),
    ("losetup", r#"exit 1"#),
    ("fstrim", r#"echo "fstrim $*" >> "$FAKE_LOG""#),
    ("sync", r#"exit 0"#),
    (
        "df",
        r#"case "$*" in *avail*) printf 'Avail\n%s\n' "${FAKE_AVAIL:-1099511627776}" ;; *) printf 'Mounted on\n/\n' ;; esac"#,
    ),
];

impl Machine {
    fn new(name: &str) -> Machine {
        let dir = std::env::temp_dir().join(format!("beringia-run-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for d in [
            "root/proc/sys/kernel/random",
            "root/sys/module",
            "root/dev",
            "root/run",
            "root/lib/firmware",
            "bin",
            "repo",
            "work",
            "runs",
            "win",
        ] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        fs::write(dir.join("root/proc/modules"), "").unwrap();
        fs::write(dir.join("root/proc/cmdline"), "quiet\n").unwrap();
        fs::write(dir.join("root/proc/sys/kernel/random/boot_id"), "boot-1\n").unwrap();
        fs::write(dir.join("root/proc/sys/kernel/printk"), "4\t4\t1\t7\n").unwrap();
        fs::write(dir.join("root/dev/kmsg"), "").unwrap();
        fs::write(dir.join("kernel"), "a kernel").unwrap();
        for (name, body) in FAKES {
            let p = dir.join("bin").join(name);
            fs::write(&p, format!("#!/bin/bash\n{body}\n")).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Machine { dir }
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn load_inst(&self, id: u32, cpus: &str, disk: Option<&str>) {
        // Ensure resident modules appear loaded
        let m = fs::read_to_string(self.p("root/proc/modules")).unwrap_or_default();
        if !m.contains("beringia_host ") {
            let mut m = m;
            m.push_str("beringia_host 16384 0 - Live 0x0\nberingia_xnu 16384 0 - Live 0x0\n");
            fs::write(self.p("root/proc/modules"), m).unwrap();
        }
        let d = self.p(&format!("root/sys/class/beringia/inst{id}"));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("state"), "running halt_reason=0 uptime_ns=1\n").unwrap();
        fs::write(d.join("cpus"), format!("{cpus}\n")).unwrap();
        fs::write(
            d.join("mem"),
            "low_pa=0x20000000 low_size=268435456 total_ram=0 ranges=2\n",
        )
        .unwrap();
        if let Some(disk_path) = disk {
            let st = self.p(&format!("root/run/beringia/{id}"));
            fs::create_dir_all(&st).unwrap();
            fs::write(st.join("disk"), format!("{disk_path}\n")).unwrap();
        }
    }

    fn log(&self) -> String {
        fs::read_to_string(self.p("log")).unwrap_or_default()
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let path = format!("{}:{}", self.p("bin").display(), std::env::var("PATH").unwrap());
        let mut c = Command::new(env!("CARGO_BIN_EXE_beringia"));
        c.args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.p("work"))
            .env("BERINGIA_TEST_SYSROOT", self.p("root"))
            .env("FAKE_LOG", self.p("log"))
            .env("BERINGIA_ROOT", self.p("repo"))
            .env("BERINGIA_LOCAL_ENV", "")
            .env("BERINGIA_CONFIG", "/nonexistent")
            .env("BERINGIA_WORK", self.p("work"))
            .env("BERINGIA_RUNS_DIR", self.p("runs"))
            .env("BERINGIA_KERNEL", self.p("kernel"))
            .env("BERINGIA_CARVE", "0x20000000:0xc0000000,0x200000000:0x140000000")
            .env("BERINGIA_NCPUS", "8")
            .env("BERINGIA_NO_BUILD", "1")
            .env("BERINGIA_GOLDEN", "")
            .env("BERINGIA_LOCK_WAIT", "1")
            .env("LINUX_KDIR", "/nonexistent");
        for (k, v) in env {
            c.env(k, v);
        }
        c.output().unwrap()
    }
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn run_dir(m: &Machine) -> PathBuf {
    fs::read_dir(m.p("runs"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.join("meta.txt").exists())
        .unwrap()
}

#[test]
fn a_boot_loads_both_modules_with_the_runs_share() {
    let m = Machine::new("boot");
    let win = m.p("win").display().to_string();
    let o = m.run(
        &["boot", "0"],
        &[
            ("BERINGIA_WIN_DIR", &win),
            ("BERINGIA_WIN_DIR_ANY", "1"),
            ("BERINGIA_BOOT_ARGS", "-v keepsyms=1"),
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let log = m.log();
    let insmods: Vec<&str> = log.lines().filter(|l| l.starts_with("insmod ")).collect();
    assert_eq!(insmods.len(), 2, "{log}");
    assert!(
        insmods[0].contains("/native/linux/host/beringia_host.ko carve=0x20000000:0xc0000000,0x200000000:0x140000000"),
        "{log}"
    );
    assert!(insmods[1].ends_with("/native/linux/loader/beringia_xnu.ko"), "{log}");
    assert!(
        log.contains(
            "ctl create id=0 ncpus=8 first_linux_cpu=1 ram=0 low=0 kernel=/lib/firmware/beringia/kernel disk= boot_uuid= boot_args=\"-v keepsyms=1\""
        ),
        "{log}"
    );
    assert_eq!(
        fs::read_to_string(m.p("root/lib/firmware/beringia/kernel")).unwrap(),
        "a kernel"
    );
    let rd = run_dir(&m);
    let meta = fs::read_to_string(rd.join("meta.txt")).unwrap();
    for k in [
        "run_id=",
        "carve=0x20000000:0xc0000000,0x200000000:0x140000000",
        "ram=<pool default>",
        "disk=<none>",
        "dsmos_key=none",
        "linux_cpu=auto",
        "ncpus=8",
        "vmbus_moved=",
    ] {
        assert!(meta.contains(k), "{k} in {meta}");
    }
    let kmsg = fs::read_to_string(m.p("root/dev/kmsg")).unwrap();
    assert!(
        kmsg.starts_with("beringia0: run ") && kmsg.contains(" begins"),
        "{kmsg}"
    );
    assert!(
        log.contains(
            "sysctl -qw kernel.softlockup_panic=1 kernel.softlockup_all_cpu_backtrace=1 kernel.panic_on_rcu_stall=1"
        ),
        "{log}"
    );
    assert!(
        m.p("win/run.lock/owner").exists(),
        "the Windows-side lock is held until stop"
    );
    assert!(text(&o).contains("watchdog armed;"), "{}", text(&o));
}

#[test]
fn the_armed_marker_has_the_watchdogs_keys() {
    let m = Machine::new("armed");
    let win = m.p("win").display().to_string();
    let o = m.run(
        &["boot", "0"],
        &[
            ("BERINGIA_WIN_DIR", &win),
            ("BERINGIA_WIN_DIR_ANY", "1"),
            ("BERINGIA_INSTANCE", "1"),
            ("BERINGIA_WATCH_MINUTES", "5"),
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let armed = fs::read_to_string(m.p("win/run1/armed")).unwrap();
    let keys: Vec<&str> = armed.lines().map(|l| l.split('=').next().unwrap()).collect();
    assert_eq!(
        keys,
        [
            "run_id",
            "instance",
            "run_dir",
            "run_dir_wsl",
            "distro",
            "expires",
            "stop_script"
        ]
    );
    assert!(
        armed.contains("\ninstance=1\n") && armed.contains("run_dir=C:\\fake\n"),
        "{armed}"
    );
    assert!(
        armed.lines().next().unwrap().ends_with("-i1"),
        "instance 1's run id: {armed}"
    );
    let last = fs::read_to_string(m.p("win/run1/last")).unwrap();
    assert!(armed.contains(&format!("run_dir_wsl={}", last.trim())));
    // the watchdog runs it as root with `wsl -e`, from no directory of the tree: it names the tree, so that the stop
    // finds local.env also when the program lives in a build root outside it
    let stop = armed.lines().find_map(|l| l.strip_prefix("stop_script=")).unwrap();
    let rest = stop
        .strip_prefix("env BERINGIA_ROOT=")
        .unwrap_or_else(|| panic!("{stop}"));
    let (tree, cmd) = rest.split_once(' ').unwrap();
    assert_eq!(tree, m.p("repo").display().to_string(), "the tree the run booted from");
    assert_eq!(cmd, format!("{} -i 1 stop --run", env!("CARGO_BIN_EXE_beringia")));
    let log = m.log();
    assert!(
        log.contains("beringia_host.ko carve=0x20000000:0xc0000000,0x200000000:0x140000000"),
        "{log}"
    );
    assert!(log.contains("ctl create id=1 ncpus=4 first_linux_cpu=1 "), "{log}");
}

#[test]
fn boot_refuses_while_the_instances_modules_are_loaded() {
    let m = Machine::new("loaded");
    m.load_inst(0, "ncpus=8 first_linux_cpu=1 mask=0x1fe", None);
    let o = m.run(&["boot", "0"], &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        text(&o)
            .contains("error: a run of instance 0 is still active (inst0 is active; end it with beringia stop --run)"),
        "{}",
        text(&o)
    );
    assert!(!m.log().contains("insmod"));
}

#[test]
fn boot_refuses_when_another_instance_has_the_explicit_cpus() {
    let m = Machine::new("others");
    m.load_inst(1, "ncpus=4 first_linux_cpu=3 mask=0x78", None);
    let o = m.run(&["boot", "0", "--linux-cpu", "1"], &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("Linux CPUs 1-8 already in use"), "{}", text(&o));
}

#[test]
fn an_interrupted_boot_leaves_nothing_behind() {
    let m = Machine::new("interrupted");
    let win = m.p("win").display().to_string();
    let o = m.run(
        &["boot", "0"],
        &[
            ("BERINGIA_WIN_DIR", &win),
            ("BERINGIA_WIN_DIR_ANY", "1"),
            ("FAKE_INSMOD_FAIL", "beringia_xnu"),
        ],
    );
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(
        text(&o).contains("error: creating the instance failed; watchdog disarmed"),
        "{}",
        text(&o)
    );
    let log = m.log();
    assert!(
        log.contains("rmmod beringia_host"),
        "the host module this boot loaded is unloaded: {log}"
    );
    assert_eq!(
        fs::read_to_string(m.p("root/proc/modules")).unwrap(),
        "",
        "no module left"
    );
    assert!(!m.p("win/run/armed").exists(), "not armed");
    assert!(
        run_dir(&m).join("armed.load-failed").exists(),
        "the marker kept as evidence"
    );
    assert!(!m.p("win/run.lock").exists(), "the Windows-side lock released");
    let ms = if Path::new("/mnt/wsl").exists() {
        "root/mnt/wsl/beringia"
    } else {
        "root/run/beringia"
    };
    assert!(
        !m.p(&format!("{ms}/host-settings")).exists(),
        "the host settings put back"
    );
    assert!(log.contains("sysctl -qw kernel.panic_on_oops=0\n"), "{log}");
}

#[test]
fn stop_ends_the_run_and_disarms() {
    let m = Machine::new("stop");
    let win = m.p("win").display().to_string();
    let env = [
        ("BERINGIA_WIN_DIR", win.as_str()),
        ("BERINGIA_WIN_DIR_ANY", "1"),
        ("FAKE_STATE", "halted"),
    ];
    assert!(m.run(&["boot", "0"], &env).status.success());
    let rd = run_dir(&m);
    let o = m.run(&["stop", "--run"], &env);
    assert!(o.status.success(), "{}", text(&o));
    let out = text(&o);
    assert!(
        out.contains("XNU had halted before the shutdown request: the run ended itself"),
        "{out}"
    );
    assert!(
        out.contains(&format!("watchdog disarmed (run directory {})", rd.display())),
        "{out}"
    );
    assert!(String::from_utf8_lossy(&o.stdout).ends_with("stopped\n"), "{out}");
    assert!(!m.p("root/sys/class/beringia/inst0").exists(), "instance destroyed");
    // resident modules remain loaded by default until `beringia host unload` or `stop --run --unload`
    assert!(fs::read_to_string(m.p("root/proc/modules"))
        .unwrap()
        .contains("beringia_host"));
    assert!(rd.join("armed.stopped").exists() && rd.join("dmesg-stop.txt").exists());
    assert!(!m.p("win/run.lock").exists() && !m.p("win/run/last").exists());

    // explicit host unload cleans up resident modules
    let o = m.run(&["host", "unload"], &env);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(fs::read_to_string(m.p("root/proc/modules")).unwrap(), "");
}

#[test]
fn stop_keeps_the_run_armed_while_a_module_stays() {
    let m = Machine::new("stop-stuck");
    let win = m.p("win").display().to_string();
    let env = [
        ("BERINGIA_WIN_DIR", win.as_str()),
        ("BERINGIA_WIN_DIR_ANY", "1"),
        ("FAKE_STATE", "halted"),
        ("FAKE_CTL_FAIL", "destroy"),
    ];
    assert!(m.run(&["boot", "0"], &env).status.success());
    let o = m.run(&["stop", "--run"], &env);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        text(&o).contains("error: instance 0 is still active - the run stays armed"),
        "{}",
        text(&o)
    );
    assert!(m.p("win/run/armed").exists());
}

/// The loader gets the volume group of the disk's one system volume, read from the disk (what a Mac's booter names
/// as boot-uuid); a disk without one gets none, and XNU takes the root device from rd= (was tests/tools/
/// test_boot_group.py's look at the boot script).
#[test]
fn a_boot_hands_the_loader_the_disks_volume_group() {
    let m = Machine::new("bootgroup");
    fs::write(m.p("disk.img"), beringia_testdata::apfs_golden()).unwrap();
    let disk = m.p("disk.img").display().to_string();
    let o = m.run(&["boot", "0"], &[("BERINGIA_DISK", disk.as_str())]);
    assert!(o.status.success(), "{}", text(&o));
    let log = m.log();
    let create = log.lines().find(|l| l.starts_with("ctl create ")).unwrap_or_default();
    assert!(
        create.contains(" boot_uuid=7299f3a4-0ad5-40ee-acc2-aa47cb3affeb"),
        "{log}"
    );
    let meta = fs::read_to_string(run_dir(&m).join("meta.txt")).unwrap();
    assert!(
        meta.contains("boot_uuid=7299f3a4-0ad5-40ee-acc2-aa47cb3affeb"),
        "{meta}"
    );

    let m = Machine::new("bootgroup-none");
    let alone = [beringia_testdata::ApfsVolume {
        name: "Macintosh HD",
        role: 1,
        group: None,
    }];
    fs::write(m.p("disk.img"), beringia_testdata::apfs_container(&alone)).unwrap();
    let disk = m.p("disk.img").display().to_string();
    let o = m.run(&["boot", "0"], &[("BERINGIA_DISK", disk.as_str())]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(m.log().contains(" boot_uuid= "), "{}", m.log());
    assert!(
        text(&o).contains("no boot volume group (the system volume 'Macintosh HD' is in no volume group)"),
        "{}",
        text(&o)
    );
}

fn golden(m: &Machine) -> String {
    let g = m.p("golden.img");
    fs::write(&g, beringia_testdata::apfs_golden()).unwrap();
    fs::write(m.p("golden.img.provenance"), "x").unwrap();
    g.display().to_string()
}

#[test]
fn disk_copy_keeps_at_most_keep_copies_and_never_a_loaded_runs() {
    let m = Machine::new("keep");
    let g = golden(&m);
    let env = [
        ("BERINGIA_GOLDEN", g.as_str()),
        ("BERINGIA_DISK_MODE", "copy"),
        ("BERINGIA_KEEP_COPIES", "2"),
    ];
    let runs = m.p("work/runs");
    for (i, id) in [
        "20261201-000001",
        "20261201-000002",
        "20261201-000003-i1",
        "20261201-000004",
    ]
    .iter()
    .enumerate()
    {
        fs::create_dir_all(runs.join(id)).unwrap();
        fs::write(runs.join(id).join("system.img"), "old").unwrap();
        let t = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + i as u64);
        fs::File::options()
            .write(true)
            .open(runs.join(id).join("system.img"))
            .unwrap()
            .set_modified(t)
            .unwrap();
    }
    // the oldest is the disk of a loaded run: kept, and not counted
    m.load_inst(
        0,
        "ncpus=4 first_linux_cpu=1 mask=0x1e",
        Some(&runs.join("20261201-000001/system.img").display().to_string()),
    );
    let o = m.run(&["disk", "copy", "20261214-120000"], &env);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        runs.join("20261214-120000/system.img").display().to_string()
    );
    assert!(
        runs.join("20261201-000001/system.img").exists(),
        "a loaded run's disk stays"
    );
    assert!(
        !runs.join("20261201-000002/system.img").exists(),
        "the oldest other one goes"
    );
    assert!(
        runs.join("20261201-000003-i1/system.img").exists(),
        "another instance's are not counted"
    );
    assert!(
        runs.join("20261201-000004/system.img").exists(),
        "the newest stays: two with this one"
    );
    assert_eq!(
        fs::read(runs.join("20261214-120000/system.img")).unwrap(),
        beringia_testdata::apfs_golden()
    );
    assert!(m.log().contains("fstrim /"), "trimmed after removing: {}", m.log());
    let o = m.run(&["disk", "attach", "20261214-120000"], &env);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        runs.join("20261214-120000/system.img").display().to_string()
    );
}

#[test]
fn disk_copy_refuses_below_the_free_space() {
    let m = Machine::new("free");
    let g = golden(&m);
    let o = m.run(
        &["disk", "copy", "20261214-120000"],
        &[("BERINGIA_GOLDEN", g.as_str()), ("FAKE_AVAIL", "1073741824")],
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(
        text(&o)
            .contains("error: only 1 GiB free on / for run 20261214-120000's disk, want 16 (BERINGIA_DISK_FREE_GIB)"),
        "{}",
        text(&o)
    );
    assert!(!m.p("work/runs/20261214-120000").exists());
    let bare = m.p("bare.img");
    fs::write(&bare, "x").unwrap();
    let o = m.run(
        &["disk", "copy", "20261214-120001"],
        &[("BERINGIA_GOLDEN", bare.to_str().unwrap())],
    );
    assert!(text(&o).contains("is not a golden image: no "), "{}", text(&o));
}

#[test]
fn disk_copy_refuses_an_image_without_a_preboot_volume_and_makes_nothing() {
    let m = Machine::new("preboot");
    let g = golden(&m);
    let no_preboot = [
        ("BeringiaSystem", 1, Some(beringia_testdata::APFS_GROUP)),
        ("BeringiaSystem - Data", 0x40, Some(beringia_testdata::APFS_GROUP)),
    ]
    .map(|(name, role, group)| beringia_testdata::ApfsVolume { name, role, group });
    fs::write(&g, beringia_testdata::apfs_container(&no_preboot)).unwrap();
    let o = m.run(&["disk", "copy", "20261214-120002"], &[("BERINGIA_GOLDEN", g.as_str())]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        text(&o).contains("is no golden image: it has no Preboot volume"),
        "{}",
        text(&o)
    );
    assert!(text(&o).contains("beringia setup"), "{}", text(&o));
    assert!(o.stdout.is_empty(), "no disk path printed");
    assert!(!m.p("work/runs/20261214-120002").exists());
}

#[test]
fn console_check_is_a_command() {
    let m = Machine::new("console");
    let rd = m.p("runs/20261214-120000");
    fs::create_dir_all(&rd).unwrap();
    fs::write(
        rd.join("console.log"),
        "beringia0: run 20261213-000000 begins\nberingia0: run 20261214-120000 begins\n",
    )
    .unwrap();
    let o = m.run(&["console-check", rd.to_str().unwrap(), "20261214-120000"], &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stdout)
        .starts_with("console_check=FAIL console.log has the begin marker of 1 other run(s)"));
}

/// The file mode (an install whose user sets macOS up): one disk, $BERINGIA_WORK/system/macos.img, made from the
/// golden image at the first start and booted as it is at every start after it.
mod system_disk {
    use super::*;

    const FILE: [(&str, &str); 1] = [("BERINGIA_DISK_MODE", "file")];

    fn env<'a>(g: &'a str, more: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let mut v = vec![("BERINGIA_GOLDEN", g)];
        v.extend_from_slice(&FILE);
        v.extend_from_slice(more);
        v
    }

    #[test]
    fn the_first_start_copies_the_image_once() {
        let m = Machine::new("sysdisk-first");
        let g = golden(&m);
        let o = m.run(&["disk", "copy", "20261217-120000"], &env(&g, &[]));
        assert!(o.status.success(), "{}", text(&o));
        let disk = m.p("work/system/macos.img");
        assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), disk.display().to_string());
        assert_eq!(fs::read(&disk).unwrap(), beringia_testdata::apfs_golden());
        assert!(!m.p("work/system/macos.img.tmp").exists());
        // no disk of the run's own beside it
        assert!(!m.p("work/runs/20261217-120000/system.img").exists());
        assert!(!m.p("work/runs/20261217-120000/disk.cow").exists());
    }

    #[test]
    fn a_start_after_an_unfinished_setup_boots_the_same_disk() {
        let m = Machine::new("sysdisk-again");
        let g = golden(&m);
        assert!(m
            .run(&["disk", "copy", "20261217-120000"], &env(&g, &[]))
            .status
            .success());
        let disk = m.p("work/system/macos.img");
        // what the first boot wrote (half of macOS's setup, say)
        fs::write(&disk, "the user's half-finished setup").unwrap();
        for sub in ["copy", "attach"] {
            let o = m.run(&["disk", sub, "20261217-130000"], &env(&g, &[]));
            assert!(o.status.success(), "{sub}: {}", text(&o));
            assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), disk.display().to_string());
            assert_eq!(
                fs::read_to_string(&disk).unwrap(),
                "the user's half-finished setup",
                "{sub}"
            );
        }
        // and a golden image that is gone or changed does not matter to a disk that exists
        fs::remove_file(m.p("golden.img.provenance")).unwrap();
        let o = m.run(&["disk", "copy", "20261217-140000"], &env(&g, &[]));
        assert!(o.status.success(), "{}", text(&o));
        assert_eq!(fs::read_to_string(&disk).unwrap(), "the user's half-finished setup");
    }

    #[test]
    fn the_system_disk_is_refused_without_room() {
        let m = Machine::new("sysdisk-room");
        let g = golden(&m);
        let o = m.run(
            &["disk", "copy", "20261217-120000"],
            &env(&g, &[("FAKE_AVAIL", "1073741824")]),
        );
        assert_eq!(o.status.code(), Some(1));
        assert!(
            text(&o).contains(
                "error: only 1 GiB free on / for the system disk, want 16 (the image's 0 GiB and BERINGIA_DISK_FREE_GIB)"
            ),
            "{}",
            text(&o)
        );
        assert!(!m.p("work/system/macos.img").exists());
        assert!(!m.p("work/system/macos.img.tmp").exists());
    }

    #[test]
    fn a_first_start_without_a_golden_image_says_what_to_run() {
        let m = Machine::new("sysdisk-nogolden");
        let missing = m.p("system.own.img").display().to_string();
        let o = m.run(&["disk", "copy", "20261217-120000"], &env(&missing, &[]));
        assert_eq!(o.status.code(), Some(1));
        assert!(text(&o).contains("no golden image at "), "{}", text(&o));
        assert!(!m.p("work/system/macos.img").exists());
    }

    /// Every start reads macOS's System volume from the golden image (the image patch), also once the user's disk
    /// exists: a start without it says so and how to get it back, and leaves the disk alone.
    #[test]
    fn a_start_whose_golden_image_is_gone_says_how_to_get_it_back() {
        let m = Machine::new("sysdisk-golden-gone");
        let g = golden(&m);
        assert!(m
            .run(&["disk", "copy", "20261217-120000"], &env(&g, &[]))
            .status
            .success());
        let disk = m.p("work/system/macos.img");
        fs::remove_file(&g).unwrap();
        let o = m.run(&["disk", "copy", "20261217-130000"], &env(&g, &[]));
        assert_eq!(o.status.code(), Some(1), "{}", text(&o));
        let t = text(&o);
        assert!(t.contains(&format!("the golden image {g} is gone")), "{t}");
        assert!(t.contains("your system disk is kept"), "{t}");
        assert!(t.contains("beringia setup --only image.prepare"), "{t}");
        assert!(disk.exists());
        // what ends a run (the harvest) still finds the disk
        let o = m.run(&["disk", "attach", "20261217-120000"], &env(&g, &[]));
        assert!(o.status.success(), "{}", text(&o));
    }

    #[test]
    fn old_run_disks_go_but_the_system_disk_stays() {
        let m = Machine::new("sysdisk-keep");
        let g = golden(&m);
        assert!(m
            .run(&["disk", "copy", "20261217-120000"], &env(&g, &[]))
            .status
            .success());
        let runs = m.p("work/runs");
        for id in ["20261201-000001", "20261201-000002"] {
            fs::create_dir_all(runs.join(id)).unwrap();
            fs::write(runs.join(id).join("system.img"), "old").unwrap();
        }
        let o = m.run(
            &["disk", "copy", "20261217-130000"],
            &[
                ("BERINGIA_GOLDEN", g.as_str()),
                ("BERINGIA_DISK_MODE", "copy"),
                ("BERINGIA_KEEP_COPIES", "1"),
            ],
        );
        assert!(o.status.success(), "{}", text(&o));
        assert!(!runs.join("20261201-000001/system.img").exists());
        assert!(!runs.join("20261201-000002/system.img").exists());
        assert_eq!(
            fs::read(m.p("work/system/macos.img")).unwrap(),
            beringia_testdata::apfs_golden()
        );
    }

    #[test]
    fn reset_is_refused_while_a_run_is_loaded() {
        let m = Machine::new("sysdisk-reset");
        let g = golden(&m);
        assert!(m
            .run(&["disk", "copy", "20261217-120000"], &env(&g, &[]))
            .status
            .success());
        let disk = m.p("work/system/macos.img");
        let o = m.run(&["disk", "reset"], &env(&g, &[]));
        assert_eq!(o.status.code(), Some(2));
        assert!(text(&o).contains("--yes"), "{}", text(&o));
        assert!(disk.exists());
        m.load_inst(
            0,
            "ncpus=4 first_linux_cpu=1 mask=0x1e",
            Some(&disk.display().to_string()),
        );
        let o = m.run(&["disk", "reset", "--yes"], &env(&g, &[]));
        assert_eq!(o.status.code(), Some(1));
        assert!(
            text(&o).contains("a run is loaded: end it with beringia stop"),
            "{}",
            text(&o)
        );
        assert!(disk.exists());
    }

    /// One macOS at a time on the user's system: a second instance's start is refused the disk a running one has
    /// (its image patch would mount it read-write under the running macOS).
    #[test]
    fn a_start_is_refused_the_disk_a_running_macos_has() {
        let m = Machine::new("sysdisk-busy");
        let g = golden(&m);
        assert!(m
            .run(&["disk", "copy", "20261217-120000"], &env(&g, &[]))
            .status
            .success());
        let disk = m.p("work/system/macos.img");
        m.load_inst(
            0,
            "ncpus=4 first_linux_cpu=1 mask=0x1e",
            Some(&disk.display().to_string()),
        );
        let o = m.run(&["disk", "copy", "20261217-130000-i1"], &env(&g, &[]));
        assert!(!o.status.success(), "{}", text(&o));
        assert!(
            text(&o).contains("is the disk of a macOS that is running"),
            "{}",
            text(&o)
        );
        // the run's own harvest still finds it
        let o = m.run(&["disk", "attach", "20261217-120000"], &env(&g, &[]));
        assert!(o.status.success(), "{}", text(&o));
    }

    /// A start holds the experiment's lock while it copies and patches the disk, before any module is loaded: a
    /// reset then would remove the disk under the start.
    #[test]
    fn reset_is_refused_while_a_start_prepares_the_disk() {
        use std::os::fd::AsRawFd;
        let m = Machine::new("sysdisk-reset-lock");
        let g = golden(&m);
        assert!(m
            .run(&["disk", "copy", "20261217-120000"], &env(&g, &[]))
            .status
            .success());
        let disk = m.p("work/system/macos.img");
        fs::create_dir_all(m.p("root/run/beringia/0")).unwrap();
        let lock = fs::File::create(m.p("root/run/beringia/0/experiment.lock")).unwrap();
        // SAFETY: flock on a descriptor this test holds
        assert_eq!(
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        let o = m.run(&["disk", "reset", "--yes"], &env(&g, &[]));
        assert_eq!(o.status.code(), Some(1), "{}", text(&o));
        assert!(text(&o).contains("a start is under way"), "{}", text(&o));
        assert!(disk.exists());
        drop(lock);
        assert!(m.run(&["disk", "reset", "--yes"], &env(&g, &[])).status.success());
        assert!(!disk.exists());
    }

    #[test]
    fn reset_removes_the_disk_and_the_next_start_makes_a_new_one() {
        let m = Machine::new("sysdisk-reset-ok");
        let g = golden(&m);
        assert!(m
            .run(&["disk", "copy", "20261217-120000"], &env(&g, &[]))
            .status
            .success());
        let disk = m.p("work/system/macos.img");
        fs::write(&disk, "mine").unwrap();
        // the mark of a finished setup goes with the disk: the new one is not set up
        let mark = m.p("work/system/set-up");
        fs::write(&mark, "20261217-120000\n").unwrap();
        let o = m.run(&["disk", "reset", "--yes"], &env(&g, &[]));
        assert!(o.status.success(), "{}", text(&o));
        assert!(!disk.exists());
        assert!(!mark.exists(), "the mark of a finished setup stays");
        // nothing to remove is not an error
        assert!(m.run(&["disk", "reset", "--yes"], &env(&g, &[])).status.success());
        assert!(m
            .run(&["disk", "copy", "20261217-130000"], &env(&g, &[]))
            .status
            .success());
        assert_eq!(fs::read(&disk).unwrap(), beringia_testdata::apfs_golden());
    }
}
