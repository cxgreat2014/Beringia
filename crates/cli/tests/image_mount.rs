// SPDX-License-Identifier: GPL-2.0-only
//! beringia image mount without a machine (moved from tools/disk/container-mount.sh, migration step 6): fake timeout,
//! mount, umount, losetup, insmod and modprobe log what they are asked; the fake mount lays out what a container's
//! System and Data volumes hold, so the firmlinks are followed as on a real image.
#![cfg(unix)]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

use beringia_testdata::{apfs_container, apfs_golden, ApfsVolume};

const FAKES: &[(&str, &str)] = &[
    (
        "timeout",
        r##"shift; case "$*" in *"${FAKE_HANG:-@none@}"*) echo "hung $*" >> "$FAKE_LOG"; exit 124 ;; esac; exec "$@""##,
    ),
    (
        "mount",
        r##"echo "mount $*" >> "$FAKE_LOG"
case "$*" in *"${FAKE_MOUNT_FAIL:-@none@}"*) exit 32 ;; esac
m=${!#}
case "$*" in
*"-o ro /"*)
	[ -n "${FAKE_NO_DATA:-}" ] || mkdir -p "$m/System/Volumes/Data"
	mkdir -p "$m/System/Volumes/Preboot" "$m/usr/share" "$m/private" "$m/Users"
	printf '/private\tprivate\n/Users\tUsers\n/Library/Gone\tLibrary/Gone\nrelative\tz\n' > "$m/usr/share/firmlinks" ;;
*"-o ro,vol=1 "*) mkdir -p "$m/private" "$m/Users" ;;
esac
exit 0"##,
    ),
    ("umount", r##"echo "umount $*" >> "$FAKE_LOG""##),
    (
        "losetup",
        r##"echo "losetup $*" >> "$FAKE_LOG"; [ "$1" = -d ] || echo /dev/loop7"##,
    ),
    ("insmod", r##"echo "insmod $*" >> "$FAKE_LOG""##),
    ("modprobe", r##"echo "modprobe $*" >> "$FAKE_LOG""##),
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
    fn new(name: &str, image: Vec<u8>) -> Machine {
        let dir = std::env::temp_dir().join(format!("beringia-mount-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for d in ["root/proc", "root/dev", "root/run", "bin", "repo", "work", "m"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        fs::write(dir.join("root/proc/modules"), "apfs 409600 0 - Live 0x0\n").unwrap();
        fs::write(dir.join("image.img"), image).unwrap();
        for (n, body) in FAKES {
            let p = dir.join("bin").join(n);
            fs::write(&p, format!("#!/bin/bash\n{body}\n")).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Machine { dir }
    }

    fn s(&self, rel: &str) -> String {
        self.dir.join(rel).display().to_string()
    }

    fn log(&self) -> String {
        fs::read_to_string(self.dir.join("log")).unwrap_or_default()
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let path = format!("{}:{}", self.s("bin"), std::env::var("PATH").unwrap());
        let mut c = Command::new(env!("CARGO_BIN_EXE_beringia"));
        c.args(["image", "mount"])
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
            .env("BERINGIA_CARVE", "0x20000000:0xc0000000,0x200000000:0x140000000");
        for (k, v) in env {
            c.env(k, v);
        }
        c.output().unwrap()
    }
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn read_only_a_container_is_its_system_volume_with_data_over_the_firmlinks_and_preboot() {
    let m = Machine::new("ro", apfs_golden());
    let (img, mp) = (m.s("image.img"), m.s("m"));
    let o = m.run(&["-o", "ro", &img, &mp], &[]);
    assert!(o.status.success(), "{}", err(&o));
    let want = format!(
        "losetup -r -f --show {img}\n\
         mount -t apfs -o ro /dev/loop7 {mp}\n\
         mount -t apfs -o ro,vol=1 /dev/loop7 {mp}/System/Volumes/Data\n\
         mount -t apfs -o ro,vol=2 /dev/loop7 {mp}/System/Volumes/Preboot\n\
         mount --bind {mp}/System/Volumes/Data/private {mp}/private\n\
         mount --bind {mp}/System/Volumes/Data/Users {mp}/Users\n\
         losetup -d /dev/loop7\n"
    );
    assert_eq!(m.log(), want);
}

#[test]
fn read_write_a_container_is_its_data_volume_alone() {
    let m = Machine::new("rw", apfs_golden());
    let (img, mp) = (m.s("image.img"), m.s("m"));
    let o = m.run(&["-o", "readwrite", &img, &mp], &[]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(
        m.log(),
        format!("losetup -f --show {img}\nmount -t apfs -o readwrite,vol=1 /dev/loop7 {mp}\nlosetup -d /dev/loop7\n")
    );
}

#[test]
fn a_single_volume_image_is_mounted_as_it_is_read_only_by_default() {
    let one = apfs_container(&[ApfsVolume {
        name: "Macintosh HD",
        role: 0,
        group: None,
    }]);
    let m = Machine::new("one", one);
    let (img, mp) = (m.s("image.img"), m.s("m"));
    let o = m.run(&[&img, &mp], &[]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(
        m.log(),
        format!("losetup -r -f --show {img}\nmount -t apfs -o ro /dev/loop7 {mp}\nlosetup -d /dev/loop7\n")
    );
}

#[test]
fn a_failed_mount_undoes_what_was_mounted_and_the_loop_device() {
    let m = Machine::new("fail", apfs_golden());
    let (img, mp) = (m.s("image.img"), m.s("m"));
    let o = m.run(&["-o", "ro", &img, &mp], &[("FAKE_MOUNT_FAIL", "ro,vol=2")]);
    assert!(!o.status.success());
    let log = m.log();
    assert!(
        log.ends_with(&format!("umount -R {mp}\nlosetup -d /dev/loop7\n")),
        "{log}"
    );
}

#[test]
fn a_container_without_a_data_directory_is_refused_and_undone() {
    let m = Machine::new("nodata", apfs_golden());
    let (img, mp) = (m.s("image.img"), m.s("m"));
    let o = m.run(&["-o", "ro", &img, &mp], &[("FAKE_NO_DATA", "1")]);
    assert!(!o.status.success());
    assert!(err(&o).contains("no /System/Volumes/Data in volume 0"), "{}", err(&o));
    assert!(
        m.log().ends_with(&format!("umount -R {mp}\nlosetup -d /dev/loop7\n")),
        "{}",
        m.log()
    );
}

#[test]
fn a_mount_that_hangs_leaves_everything_as_it_is() {
    let m = Machine::new("hang", apfs_golden());
    let (img, mp) = (m.s("image.img"), m.s("m"));
    let o = m.run(&["-o", "ro", &img, &mp], &[("FAKE_HANG", "ro,vol=1")]);
    assert!(!o.status.success());
    assert!(
        err(&o).contains("timed out: linux-apfs-rw may be wedged; WSL needs a restart"),
        "{}",
        err(&o)
    );
    let log = m.log();
    assert!(!log.contains("umount") && !log.contains("losetup -d"), "{log}");
}

#[test]
fn unmount_takes_everything_below_the_mountpoint() {
    let m = Machine::new("u", apfs_golden());
    let mp = m.s("m");
    let o = m.run(&["-u", &mp], &[]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(m.log(), format!("umount -R {mp}\n"));
}

#[test]
fn without_the_apfs_module_it_is_loaded_first() {
    let m = Machine::new("ko", apfs_golden());
    fs::write(m.dir.join("root/proc/modules"), "").unwrap();
    let (img, mp) = (m.s("image.img"), m.s("m"));
    let o = m.run(&["-o", "readwrite", &img, &mp], &[("BERINGIA_APFS_KO", "/x/apfs.ko")]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(m.log().starts_with("insmod /x/apfs.ko\nlosetup"), "{}", m.log());
}

#[test]
fn only_ro_or_readwrite() {
    let m = Machine::new("opt", apfs_golden());
    let o = m.run(&["-o", "rw", &m.s("image.img"), &m.s("m")], &[]);
    assert!(!o.status.success());
    assert!(err(&o).contains("-o ro or -o readwrite"), "{}", err(&o));
    assert_eq!(m.log(), "");
}
