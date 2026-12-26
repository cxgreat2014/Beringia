// SPDX-License-Identifier: GPL-2.0-only
//! A macOS update installed over the user's own system: `beringia macos install --build BUILD [--zip ZIP] [--json]`
//! (the control panel's 安装, after it took the snapshot the user keeps and attached the disk).
//!
//! 1. unpack: the members of Apple's full update package the image builder reads into BERINGIA_WORK/assets/BUILD/ota;
//!    a member already there whole is kept, so a stopped unpack goes on where it stopped
//! 2. cryptexes: the OS and App cryptex images, restored (beringia image cryptexes), unless assets/BUILD/cryptex1
//!    has them
//! 3. system: the user's disk (config disk.uuid, attached) gets the update: its System volume and Preboot's cryptexes
//!    written anew, its Data volume kept (beringia image build --update)
//!
//! Each step prints, with --json, {"step", "state", "progress", "message"} lines, as `beringia setup` does. Root's: a
//! user's call goes through sudo.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use super::{run_lines, Event};

/// What beringia image build and beringia image cryptexes read of the package (by pattern: the product numbers of
/// the root hashes change with each update). Python's fnmatch: `*` matches `/` too.
pub const WANTED: [&str; 14] = [
    "AssetData/payloadv2/payload.[0-9]*",
    "AssetData/payloadv2/links.txt",
    "AssetData/payloadv2/fixup.manifest",
    "AssetData/payloadv2/firmlinks_payload",
    "AssetData/payloadv2/payload_chunks.txt",
    "AssetData/payloadv2/image_patches/cryptex-*",
    "AssetData/boot/Firmware/*.root_hash",
    "AssetData/boot/Firmware/*.trustcache",
    "AssetData/boot/Firmware/*.mtree",
    "AssetData/boot/Firmware/Manifests/Boot/restore/cryptex1/apticket.x86legacyap.im4m",
    "AssetData/boot/Firmware/Manifests/Boot/Firmware/*.root_hash.x86legacyap.im4m",
    "AssetData/boot/Firmware/Manifests/Boot/Firmware/*.trustcache.x86legacyap.im4m",
    "AssetData/usr/standalone/update/ramdisk/x86_64SURamDisk.dmg",
    "AssetData/usr/standalone/update/ramdisk/x86_64SURamDisk.chunklist",
];

/// fnmatch.fnmatchcase: `*` any run, `?` one character, `[...]` a class (`!` negates, `a-z` ranges).
pub fn fnmatch(name: &str, pat: &str) -> bool {
    let (n, p): (Vec<char>, Vec<char>) = (name.chars().collect(), pat.chars().collect());
    fn go(n: &[char], p: &[char]) -> bool {
        match p.first() {
            None => n.is_empty(),
            Some('*') => (0..=n.len()).any(|i| go(&n[i..], &p[1..])),
            Some('?') => !n.is_empty() && go(&n[1..], &p[1..]),
            Some('[') => {
                let Some(end) = p.iter().skip(2).position(|c| *c == ']').map(|i| i + 2) else {
                    return n.first() == Some(&'[') && go(&n[1..], &p[1..]);
                };
                let Some(c) = n.first() else { return false };
                let (neg, set) = if p[1] == '!' {
                    (true, &p[2..end])
                } else {
                    (false, &p[1..end])
                };
                let mut hit = false;
                let mut i = 0;
                while i < set.len() {
                    if i + 2 < set.len() && set[i + 1] == '-' {
                        hit |= set[i] <= *c && *c <= set[i + 2];
                        i += 3;
                    } else {
                        hit |= set[i] == *c;
                        i += 1;
                    }
                }
                hit != neg && go(&n[1..], &p[end + 1..])
            }
            Some(x) => n.first() == Some(x) && go(&n[1..], &p[1..]),
        }
    }
    go(&n, &p)
}

/// Whether a member of the package is one the image builder reads (and a safe path).
pub fn wanted(name: &str) -> bool {
    if name.starts_with('/') || name.split('/').any(|c| c == "..") || name.ends_with('/') {
        return false;
    }
    WANTED.iter().any(|p| fnmatch(name, p))
}

pub type Progress<'a> = &'a mut dyn FnMut(&str, &str, f64, &str);

/// The wanted members of the package into ota (paths kept); returns the bytes written. A member already there with
/// its size is kept; one written in part is written again.
pub fn unpack(zip_path: &Path, ota: &Path, emit: Progress) -> Result<u64, String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", zip_path.display());
    let f = std::fs::File::open(zip_path).map_err(|e| err(&e))?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| err(&e))?;
    let mut members = Vec::new();
    for i in 0..z.len() {
        let m = z.by_index_raw(i).map_err(|e| err(&e))?;
        if wanted(m.name()) {
            members.push((i, m.name().to_string(), m.size()));
        }
    }
    if !members
        .iter()
        .any(|(_, n, _)| fnmatch(n, "AssetData/payloadv2/payload.[0-9]*"))
    {
        return Err(format!(
            "{}: no AssetData/payloadv2/payload.NNN: not a full update package",
            zip_path.display()
        ));
    }
    let total = members.iter().map(|m| m.2).sum::<u64>().max(1);
    let (mut done, mut written, mut last) = (0u64, 0u64, -1i64);
    let mut buf = vec![0u8; 1 << 20];
    for (i, name, size) in members {
        let dst = ota.join(&name);
        if std::fs::metadata(&dst).is_ok_and(|m| m.is_file() && m.len() == size) {
            done += size;
            continue;
        }
        if let Some(d) = dst.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let part = PathBuf::from(format!("{}.part", dst.display()));
        let mut src = z.by_index(i).map_err(|e| err(&e))?;
        let mut out = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
        loop {
            let n = src.read(&mut buf).map_err(|e| format!("{name}: {e}"))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])
                .map_err(|e| format!("{}: {e}", part.display()))?;
            done += n as u64;
            written += n as u64;
            let pct = (done * 100 / total) as i64;
            if pct != last {
                last = pct;
                emit("unpack", "running", done as f64 / total as f64, &name);
            }
        }
        std::fs::rename(&part, &dst).map_err(|e| format!("{}: {e}", dst.display()))?;
    }
    Ok(written)
}

/// The root commands of steps 2 and 3, as (step, argv); step 2 only when the cryptexes are not restored yet.
pub fn steps(cli: &str, device: &str, assets: &Path) -> Vec<(&'static str, Vec<String>)> {
    let s = |p: PathBuf| p.display().to_string();
    let mut out = Vec::new();
    if !assets.join("cryptex1/os.dmg").is_file() {
        out.push((
            "cryptexes",
            vec![cli.into(), "image".into(), "cryptexes".into(), s(assets.to_path_buf())],
        ));
    }
    out.push((
        "system",
        vec![
            cli.into(),
            "image".into(),
            "build".into(),
            "--update".into(),
            s(assets.join("ota/AssetData/payloadv2")),
            s(assets.join("cryptex1")),
            device.into(),
        ],
    ));
    out
}

fn install(
    env: &beringia_core::Env,
    build: &str,
    zip: Option<&Path>,
    emit: &mut dyn FnMut(Event),
    step: &mut &'static str,
) -> Result<(), String> {
    let work = env.get("BERINGIA_WORK").unwrap_or("");
    if work.is_empty() {
        return Err("BERINGIA_WORK is not known (beringia env)".into());
    }
    let assets = Path::new(work).join("assets").join(build);
    let ota = assets.join("ota");
    if ota.join("AssetData/payloadv2/payload.000").is_file() && zip.is_none() {
        emit(Event::new(
            "unpack",
            "skipped",
            1.0,
            format!("{} is there", ota.display()),
        ));
    } else {
        let Some(zip) = zip else {
            return Err(format!("no {} and no --zip", ota.display()));
        };
        let n = unpack(zip, &ota, &mut |s, _, v, m| emit(Event::new(s, "running", v, m)))?;
        emit(Event::new(
            "unpack",
            "done",
            1.0,
            format!("{n} bytes into {}", ota.display()),
        ));
    }
    let uuid = env.get("BERINGIA_SYSTEM_UUID").unwrap_or("");
    if uuid.is_empty() {
        return Err("no system disk in the configuration (disk.uuid)".into());
    }
    let device = super::user_disk::find(uuid, &super::user_disk::lsblk()?)?
        .ok_or_else(|| format!("the system disk (APFS container {uuid}) is not attached"))?;
    let cli = std::env::current_exe()
        .map(|e| e.display().to_string())
        .unwrap_or_else(|_| "beringia".into());
    let child_env = vec![("BERINGIA_CLI".to_string(), cli.clone())];
    for (s, argv) in steps(&cli, &device, &assets) {
        *step = s;
        emit(Event::new(s, "running", 0.0, argv.join(" ")));
        run_lines(&argv, &child_env, |line| emit(Event::new(s, "running", 0.5, line)))?;
        emit(Event::new(s, "done", 1.0, format!("{s} complete")));
    }
    Ok(())
}

pub fn cmd_install(env: &beringia_core::Env, build: &str, zip: Option<&Path>, as_json: bool) -> i32 {
    let mut emit = |ev: Event| {
        if as_json {
            let ev = Event {
                progress: (ev.progress * 1000.0).round() / 1000.0,
                ..ev
            };
            println!("{}", ev.json());
        } else {
            println!(
                "[{:<7}] {} ({:>3}%): {}",
                ev.state.to_uppercase(),
                ev.step,
                (ev.progress * 100.0) as i64,
                ev.message
            );
        }
    };
    let mut step = "unpack";
    let r = if super::euid() != 0 {
        Err("run as root (beringia goes through sudo)".to_string())
    } else {
        install(env, build, zip, &mut emit, &mut step)
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            emit(Event::new(step, "failed", 0.0, e));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_image_builder_reads() {
        for n in [
            "AssetData/payloadv2/payload.000",
            "AssetData/payloadv2/payload.041",
            "AssetData/payloadv2/links.txt",
            "AssetData/payloadv2/firmlinks_payload",
            "AssetData/payloadv2/image_patches/cryptex-system-x86_64",
            "AssetData/payloadv2/image_patches/cryptex-app",
            "AssetData/boot/Firmware/094-56170-094.dmg.root_hash",
            "AssetData/boot/Firmware/094-56170-094.dmg.trustcache",
            "AssetData/boot/Firmware/094-56453-088.dmg.aea.x86.mtree",
            "AssetData/boot/Firmware/Manifests/Boot/restore/cryptex1/apticket.x86legacyap.im4m",
        ] {
            assert!(wanted(n), "{n}");
        }
        for n in [
            "AssetData/payloadv2/data_payload",
            "AssetData/boot/Firmware/BaseSystem.dmg",
            "Info.plist",
            "AssetData/payloadv2/../../etc/x.root_hash",
            "/AssetData/payloadv2/payload.000",
            "AssetData/payloadv2/image_patches/",
        ] {
            assert!(!wanted(n), "{n}");
        }
    }

    fn zip_with(path: &Path, members: &[(&str, Vec<u8>)]) {
        let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (n, b) in members {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn only_the_wanted_members_and_a_stopped_unpack_goes_on() {
        let d = std::env::temp_dir().join(format!("beringia-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (zp, ota) = (d.join("update.zip"), d.join("ota"));
        zip_with(
            &zp,
            &[
                ("AssetData/payloadv2/payload.000", vec![b'p'; 3_000_000]),
                ("AssetData/payloadv2/links.txt", b"links".to_vec()),
                ("AssetData/payloadv2/data_payload", b"not read".to_vec()),
                ("AssetData/boot/Firmware/1.dmg.root_hash", b"rh".to_vec()),
            ],
        );
        let mut seen = Vec::new();
        let n = unpack(&zp, &ota, &mut |_, _, v, _| seen.push(v)).unwrap();
        assert_eq!(n, 3_000_000 + 5 + 2);
        assert_eq!(
            std::fs::metadata(ota.join("AssetData/payloadv2/payload.000"))
                .unwrap()
                .len(),
            3_000_000
        );
        assert!(!ota.join("AssetData/payloadv2/data_payload").exists());
        assert_eq!(seen.last(), Some(&1.0));

        let whole = ota.join("AssetData/payloadv2/payload.000");
        let before = std::fs::metadata(&whole).unwrap().modified().unwrap();
        std::fs::write(ota.join("AssetData/payloadv2/links.txt"), b"li").unwrap();
        assert_eq!(unpack(&zp, &ota, &mut |_, _, _, _| {}).unwrap(), 5);
        assert_eq!(std::fs::metadata(&whole).unwrap().modified().unwrap(), before);
        assert_eq!(
            std::fs::read(ota.join("AssetData/payloadv2/links.txt")).unwrap(),
            b"links"
        );

        let other = d.join("other.zip");
        zip_with(&other, &[("AssetData/boot/Firmware/1.dmg.root_hash", b"rh".to_vec())]);
        assert!(unpack(&other, &ota, &mut |_, _, _, _| {}).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_restore_only_while_the_cryptexes_are_not_there() {
        let a = std::env::temp_dir().join(format!("beringia-update-steps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&a);
        std::fs::create_dir_all(&a).unwrap();
        let s = steps("/bin/beringia", "/dev/sde", &a);
        assert_eq!(s.iter().map(|x| x.0).collect::<Vec<_>>(), ["cryptexes", "system"]);
        assert_eq!(s[0].1[..3], ["/bin/beringia", "image", "cryptexes"]);
        assert_eq!(s[1].1[..3], ["/bin/beringia", "image", "build"]);
        assert_eq!(
            s[1].1[3..],
            [
                "--update".to_string(),
                a.join("ota/AssetData/payloadv2").display().to_string(),
                a.join("cryptex1").display().to_string(),
                "/dev/sde".into()
            ]
        );
        std::fs::create_dir_all(a.join("cryptex1")).unwrap();
        std::fs::write(a.join("cryptex1/os.dmg"), "x").unwrap();
        assert_eq!(
            steps("/bin/beringia", "/dev/sde", &a)
                .iter()
                .map(|x| x.0)
                .collect::<Vec<_>>(),
            ["system"]
        );
        let _ = std::fs::remove_dir_all(&a);
    }

    #[test]
    fn fnmatch_as_python_s() {
        assert!(fnmatch("a/b/c.root_hash", "a/*.root_hash"));
        assert!(fnmatch("payload.0x", "payload.[0-9]*"));
        assert!(!fnmatch("payload.x", "payload.[0-9]*"));
        assert!(fnmatch("x", "[!a]"));
    }
}
