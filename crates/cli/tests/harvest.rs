// SPDX-License-Identifier: GPL-2.0-only
//! beringia debug harvest without a machine (moved from tools/debug/harvest.sh, migration step 6): fake mount, umount,
//! losetup, timeout, runuser, chown and sync, a fake mount laying out macOS's logs in the mountpoint, and a fake
//! unifiedlog_iterator; the copies (cp), the store (beringia debug logarchive) and gzip are real.
#![cfg(unix)]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use beringia_testdata::{apfs_container, ApfsVolume};

const FAKES: &[(&str, &str)] = &[
    ("timeout", r##"shift; exec "$@""##),
    (
        "mount",
        r##"echo "mount $*" >> "$FAKE_LOG"
m=${!#}
mkdir -p "$m/private/var/log/com.apple.xpc.launchd" "$m/Library/Logs/DiagnosticReports" \
	"$m/Users/u/Library/Logs/DiagnosticReports" "$m/private/var/db/uuidtext/00" "$m/private/var/db/diagnostics/Persist"
echo L > "$m/private/var/log/com.apple.xpc.launchd/launchd.log.1"
echo S > "$m/private/var/log/system.log"
echo A > "$m/Library/Logs/DiagnosticReports/a.ips"
echo B > "$m/Users/u/Library/Logs/DiagnosticReports/b.ips"
echo U > "$m/private/var/db/uuidtext/00/x"
echo T > "$m/private/var/db/diagnostics/Persist/0.tracev3"
echo V > "$m/private/var/db/diagnostics/version.plist""##,
    ),
    ("umount", r##"echo "umount $*" >> "$FAKE_LOG""##),
    (
        "losetup",
        r##"echo "losetup $*" >> "$FAKE_LOG"; [ "$1" = -d ] || echo /dev/loop7"##,
    ),
    ("runuser", r##"while [ "$1" != -- ]; do shift; done; shift; exec "$@""##),
    ("chown", r##"echo "chown $*" >> "$FAKE_LOG""##),
    ("sync", r##"exit 0"##),
    (
        "unifiedlog_iterator",
        r##"while [ $# -gt 0 ]; do [ "$1" = -o ] && echo '{"process":"logd"}' > "$2"; shift; done"##,
    ),
];

struct Machine {
    dir: PathBuf,
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Machine {
    fn new(name: &str) -> Machine {
        let dir = std::env::temp_dir().join(format!("beringia-harvest-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for d in [
            "root/proc",
            "root/sys/module",
            "root/dev",
            "root/run",
            "bin",
            "repo",
            "work",
            "xnu/runs",
        ] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        fs::write(dir.join("root/proc/modules"), "apfs 409600 0 - Live 0x0\n").unwrap();
        let one = apfs_container(&[ApfsVolume {
            name: "Macintosh HD",
            role: 0,
            group: None,
        }]);
        fs::write(dir.join("disk.img"), one).unwrap();
        for (n, body) in FAKES {
            let p = dir.join("bin").join(n);
            fs::write(&p, format!("#!/bin/bash\n{body}\n")).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Machine { dir }
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn s(&self, rel: &str) -> String {
        self.p(rel).display().to_string()
    }

    fn run_dir(&self, id: &str, disk: &str) -> PathBuf {
        let d = self.p(&format!("xnu/runs/{id}"));
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("meta.txt"),
            format!("run_id={id}\ninstance=0 (of 1)\ndisk={disk}\n"),
        )
        .unwrap();
        d
    }

    fn log(&self) -> String {
        fs::read_to_string(self.p("log")).unwrap_or_default()
    }

    fn run(&self, args: &[&str]) -> Output {
        let path = format!("{}:{}", self.s("bin"), std::env::var("PATH").unwrap());
        Command::new(env!("CARGO_BIN_EXE_beringia"))
            .args(["debug", "harvest"])
            .args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.s("work"))
            .env("BERINGIA_TEST_SYSROOT", self.s("root"))
            .env("FAKE_LOG", self.s("log"))
            .env("BERINGIA_ROOT", self.s("repo"))
            .env("BERINGIA_LOCAL_ENV", "")
            .env("BERINGIA_CONFIG", "/nonexistent")
            .env("BERINGIA_WORK", self.s("work"))
            .env("BERINGIA_WIN_DIR", self.s("xnu"))
            .env("BERINGIA_RUNS_DIR", self.s("xnu/runs"))
            .env("BERINGIA_UNIFIEDLOG", self.s("bin/unifiedlog_iterator"))
            .env("BERINGIA_DISK", "")
            .env("BERINGIA_APFS_KO", "/x/apfs.ko")
            .env("BERINGIA_CARVE", "0x20000000:0xc0000000,0x200000000:0x140000000")
            .output()
            .unwrap()
    }

    /// The mountpoint the harvest used (the fake mount's last argument).
    fn mountpoint(&self) -> PathBuf {
        let log = self.log();
        let l = log.lines().find(|l| l.starts_with("mount ")).expect("a mount");
        PathBuf::from(l.rsplit(' ').next().unwrap())
    }
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn read(p: &Path) -> String {
    fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

#[test]
fn the_newest_runs_disk_into_its_macos_logs() {
    let m = Machine::new("newest");
    m.run_dir("20261201-000000", "/nonexistent/old.img");
    let rd = m.run_dir("20261202-000000", &m.s("disk.img"));
    let o = m.run(&[]);
    assert!(o.status.success(), "{}", err(&o));
    let out = rd.join("macos-logs");
    assert_eq!(read(&out.join("launchd/launchd.log.1")), "L\n");
    assert_eq!(read(&out.join("system.log")), "S\n");
    assert_eq!(read(&out.join("DiagnosticReports/a.ips")), "A\n");
    assert_eq!(read(&out.join("DiagnosticReports/b.ips")), "B\n");
    let refs = read(&out.join("logarchive/refs.tsv"));
    for rel in ["00/x\t", "Persist/0.tracev3\t", "version.plist\t"] {
        assert!(refs.contains(rel), "{rel:?} in {refs}");
    }
    assert!(!out.join("logarchive/00/x").exists(), "the files are in the store");
    assert!(read(&out.join("harvest-cas.txt")).starts_with("files=3 "));
    assert_eq!(fs::read_dir(m.p("xnu/shared/uuidtext")).unwrap().count(), 3);
    assert!(out.join("unifiedlog.jsonl.gz").is_file());
    let log = m.log();
    assert!(
        log.contains(&format!(
            "losetup -r -f --show {}\nmount -t apfs -o ro /dev/loop7 ",
            m.s("disk.img")
        )),
        "{log}"
    );
    assert!(log.contains("umount -R "), "{log}");
    let mp = m.mountpoint();
    assert!(
        mp.join("private/var/db/diagnostics/Persist/0.tracev3").exists(),
        "nothing cleared without --clear"
    );
}

#[test]
fn clear_writes_the_data_volume_and_empties_the_logs_not_uuidtext() {
    let m = Machine::new("clear");
    let rd = m.run_dir("20261202-000000", "<none>");
    let out = rd.join("macos-logs").display().to_string();
    let o = m.run(&["--clear", &m.s("disk.img"), &out]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(
        m.log().contains("mount -t apfs -o readwrite /dev/loop7 "),
        "{}",
        m.log()
    );
    let mp = m.mountpoint();
    for gone in [
        "private/var/db/diagnostics/Persist/0.tracev3",
        "private/var/log/com.apple.xpc.launchd/launchd.log.1",
        "Library/Logs/DiagnosticReports/a.ips",
        "Users/u/Library/Logs/DiagnosticReports/b.ips",
    ] {
        assert!(!mp.join(gone).exists(), "{gone}");
    }
    for kept in [
        "private/var/db/uuidtext/00/x",
        "private/var/db/diagnostics/version.plist",
    ] {
        assert!(mp.join(kept).exists(), "{kept}");
    }
    assert_eq!(read(&rd.join("macos-logs/DiagnosticReports/a.ips")), "A\n");
}

#[test]
fn not_while_a_loaded_loader_has_the_disk() {
    let m = Machine::new("inuse");
    m.run_dir("20261202-000000", &m.s("disk.img"));
    fs::write(
        m.p("root/proc/modules"),
        "apfs 1 0 - Live 0x0\nberingia_xnu 1 0 - Live 0x0\n",
    )
    .unwrap();
    fs::create_dir_all(m.p("root/sys/module/beringia_xnu/parameters")).unwrap();
    fs::write(
        m.p("root/sys/module/beringia_xnu/parameters/disk"),
        format!("{}\n", m.s("disk.img")),
    )
    .unwrap();
    let o = m.run(&[]);
    assert!(!o.status.success());
    assert!(err(&o).contains("is the disk of a loaded run"), "{}", err(&o));
    assert!(!m.log().contains("mount "));
}

#[test]
fn not_while_the_run_is_loaded_and_armed() {
    let m = Machine::new("armed");
    let rd = m.run_dir("20261202-000000", &m.s("disk.img"));
    fs::write(
        m.p("root/proc/modules"),
        "apfs 1 0 - Live 0x0\nberingia_host 1 0 - Live 0x0\n",
    )
    .unwrap();
    fs::create_dir_all(m.p("xnu/run")).unwrap();
    fs::write(
        m.p("xnu/run/armed"),
        format!("run_id=x\nrun_dir_wsl={}\n", rd.display()),
    )
    .unwrap();
    let o = m.run(&[]);
    assert!(!o.status.success());
    assert!(err(&o).contains("of instance 0 is still loaded"), "{}", err(&o));
    assert!(!m.log().contains("mount "));
}

#[test]
fn without_any_image_it_says_so() {
    let m = Machine::new("none");
    let o = m.run(&[]);
    assert!(!o.status.success());
    assert!(err(&o).contains("no image given"), "{}", err(&o));
}
