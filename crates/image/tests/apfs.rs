// SPDX-License-Identifier: GPL-2.0-only
//! The volume list of an APFS container (was tools/disk/apfs-volumes.py and its tests): containers made here
//! (beringia-testdata), and one mkapfs makes when tools/disk/build-apfsprogs.sh has built it.
use std::path::{Path, PathBuf};

use beringia_image::apfs::{boot_group, listing, missing_roles, read, roles_at};
use beringia_testdata::{apfs_container, apfs_golden, ApfsVolume, APFS_GROUP};

const GROUP: &str = "7299f3a4-0ad5-40ee-acc2-aa47cb3affeb";

fn file(name: &str, bytes: &[u8]) -> PathBuf {
    let p = std::env::temp_dir().join(format!("beringia-apfs-{}-{name}", std::process::id()));
    std::fs::write(&p, bytes).unwrap();
    p
}

#[test]
fn the_volumes_of_the_newest_checkpoint_with_their_roles_and_group() {
    let p = file("golden", &apfs_golden());
    let c = read(&p).unwrap();
    let _ = std::fs::remove_file(&p);
    assert_eq!((c.xid, c.block_size, c.volumes.len()), (2, 4096, 4));
    let roles: Vec<_> = c
        .volumes
        .iter()
        .map(|v| (v.slot, v.name.as_str(), v.role_name.as_str()))
        .collect();
    assert_eq!(
        roles,
        [
            (0, "BeringiaSystem", "system"),
            (1, "BeringiaSystem - Data", "data"),
            (2, "Preboot", "preboot"),
            (3, "VM", "vm")
        ]
    );
    let sys = &c.volumes[0];
    assert!(sys.in_group);
    assert_eq!(sys.group.as_deref(), Some(GROUP));
    assert_eq!(
        sys.block, 4,
        "the mapping of the checkpoint's transaction, not the later one"
    );
    assert_eq!(sys.next_obj_id, 0x0FFF_FFFF_0000_0000);
    assert_eq!(sys.uuid, "01010101-0101-0101-0101-010101010101");
    assert_eq!(c.volumes[2].group, None);

    assert_eq!(boot_group(&c.volumes), Ok(GROUP.to_string()));
    assert!(missing_roles(&c.volumes, &["preboot", "vm"]).is_empty());
    assert_eq!(missing_roles(&c.volumes, &["preboot", "recovery"]), ["recovery"]);
    assert_eq!(roles_at(&c.volumes, &["system", "data", "preboot"]), None);
    let why = roles_at(&c.volumes, &["data", "system"]).unwrap();
    assert_eq!(why, "slot 0 holds 'BeringiaSystem' (system), not a data volume");
    assert_eq!(
        roles_at(&c.volumes, &["system", "data", "preboot", "vm", "data"]).unwrap(),
        "slot 4 holds no volume, not a data volume"
    );

    let text = listing(&c);
    assert!(
        text.starts_with("container: xid 2, block size 4096, 4 volume(s)\n"),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "  0 'BeringiaSystem'         role system   group {GROUP} next_obj_id 0xfffffff00000000 files 0 dirs 1\n"
        )),
        "{text}"
    );
    assert!(
        text.contains("  2 'Preboot'                role preboot  no group next_obj_id 0x10"),
        "{text}"
    );
}

#[test]
fn a_damaged_checkpoint_is_passed_over_and_a_damaged_volume_refused() {
    let mut img = apfs_golden();
    img[4096 + 200] ^= 1; // the checkpoint's superblock: block 0's older one (no volumes) stands
    let p = file("old", &img);
    let c = read(&p).unwrap();
    assert_eq!((c.xid, c.volumes.len()), (1, 0));
    let mut img = apfs_golden();
    img[4 * 4096 + 300] ^= 1;
    std::fs::write(&p, &img).unwrap();
    assert_eq!(read(&p).unwrap_err(), "bad volume superblock at block 4");
    std::fs::write(&p, vec![7u8; 8192]).unwrap();
    assert!(read(&p).unwrap_err().contains("not an APFS container"));
    std::fs::write(&p, b"x").unwrap();
    assert!(read(&p).unwrap_err().contains("not an APFS container"));
    let _ = std::fs::remove_file(&p);
}

#[test]
fn the_boot_group_is_the_one_system_volumes() {
    let vols = |list: &[ApfsVolume]| {
        let p = file("group", &apfs_container(list));
        let c = read(&p).unwrap();
        let _ = std::fs::remove_file(&p);
        c.volumes
    };
    let single = vols(&[ApfsVolume {
        name: "BeringiaSystem",
        role: 0,
        group: None,
    }]);
    assert_eq!(boot_group(&single).unwrap_err(), "no system volume");
    let outside = vols(&[
        ApfsVolume {
            name: "Macintosh HD",
            role: 1,
            group: None,
        },
        ApfsVolume {
            name: "Data",
            role: 0x40,
            group: None,
        },
    ]);
    assert_eq!(
        boot_group(&outside).unwrap_err(),
        "the system volume 'Macintosh HD' is in no volume group"
    );
    let two = vols(&[
        ApfsVolume {
            name: "A",
            role: 1,
            group: Some(APFS_GROUP),
        },
        ApfsVolume {
            name: "B",
            role: 1,
            group: Some([1; 16]),
        },
    ]);
    assert_eq!(boot_group(&two).unwrap_err(), "2 system volumes");
}

/// mkapfs (tools/disk/build-apfsprogs.sh), when it is built: the container the image builder starts from.
#[test]
fn a_container_mkapfs_made() {
    // BERINGIA_APFSPROGS as `beringia image build` reads it (the environment, local.env, the configuration; else
    // $BERINGIA_WORK/deps/apfsprogs)
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mkapfs = beringia_core::Env::load(&root)
        .expect("the configuration (local.env, ~/.config/beringia/config.toml)")
        .path("BERINGIA_APFSPROGS")
        .expect("BERINGIA_APFSPROGS")
        .join("mkapfs/mkapfs");
    if !mkapfs.is_file() {
        eprintln!("skipped: no {} (tools/disk/build-apfsprogs.sh)", mkapfs.display());
        return;
    }
    let p = std::env::temp_dir().join(format!("beringia-apfs-{}-mkapfs", std::process::id()));
    std::fs::File::create(&p).unwrap().set_len(512 << 20).unwrap();
    let mut cmd = std::process::Command::new(&mkapfs);
    for v in ["Sys:system:group", "Sys - Data:data:group", "Preboot:preboot", "VM:vm"] {
        cmd.args(["-V", v]);
    }
    let out = cmd.arg(&p).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let c = read(&p).unwrap();
    let _ = std::fs::remove_file(&p);
    assert_eq!(roles_at(&c.volumes, &["system", "data", "preboot", "vm"]), None);
    let (sys, data) = (&c.volumes[0], &c.volumes[1]);
    assert!(sys.in_group && data.in_group);
    assert_eq!(sys.group, data.group);
    assert_eq!(boot_group(&c.volumes).as_ref(), Ok(sys.group.as_ref().unwrap()));
}
