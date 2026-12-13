// SPDX-License-Identifier: GPL-2.0-only
//! Making the user's system disk: where it may go, which device it became after `wsl --mount --vhd --bare`, and that
//! the model sends it only while macOS is off.
use beringia_app::disk::{check_location, new_device, reclaimed_bytes, Location, Problem};

const GIB: u64 = 1 << 30;

fn place(fs: &str) -> Location {
    Location {
        fs: fs.into(),
        compressed: false,
        encrypted: false,
        free: 500 * GIB,
    }
}

#[test]
fn where_a_disk_may_go() {
    // a sparse disk needs room for what the golden image holds now, and some to grow
    assert_eq!(check_location(&place("NTFS"), 256 * GIB, true, 37 * GIB), Ok(()));
    assert_eq!(check_location(&place("ReFS"), 256 * GIB, false, 37 * GIB), Ok(()));
    assert_eq!(
        check_location(&place("exFAT"), 256 * GIB, true, 37 * GIB),
        Err(Problem::FileSystem("exFAT".into()))
    );
    assert_eq!(
        check_location(
            &Location {
                compressed: true,
                ..place("NTFS")
            },
            256 * GIB,
            true,
            37 * GIB
        ),
        Err(Problem::Compressed)
    );
    assert_eq!(
        check_location(
            &Location {
                encrypted: true,
                ..place("NTFS")
            },
            256 * GIB,
            true,
            37 * GIB
        ),
        Err(Problem::Encrypted)
    );
    // fixed takes all of its size at once
    let small = Location {
        free: 200 * GIB,
        ..place("NTFS")
    };
    assert_eq!(check_location(&small, 256 * GIB, true, 37 * GIB), Ok(()));
    assert!(matches!(
        check_location(&small, 256 * GIB, false, 37 * GIB),
        Err(Problem::NoRoom { .. })
    ));
    let tiny = Location {
        free: 40 * GIB,
        ..place("NTFS")
    };
    assert!(matches!(
        check_location(&tiny, 256 * GIB, true, 37 * GIB),
        Err(Problem::NoRoom { .. })
    ));
}

const BEFORE: &str = r#"{"blockdevices": [
 {"name": "sda", "type": "disk", "size": 407896064},
 {"name": "sdc", "type": "disk", "size": 1099511627776},
 {"name": "loop0", "type": "loop", "size": 42949672960}]}"#;

#[test]
fn the_device_the_disk_became() {
    let after = BEFORE.replace(
        r#"{"name": "loop0""#,
        r#"{"name": "sde", "type": "disk", "size": 274877906944}, {"name": "loop0""#,
    );
    assert_eq!(new_device(BEFORE, &after, 256 * GIB), Ok("/dev/sde".into()));
    // nothing new, or new but another size: not ours
    assert!(new_device(BEFORE, BEFORE, 256 * GIB).is_err());
    assert!(new_device(BEFORE, &after, 128 * GIB).is_err());
}

#[test]
fn a_disk_is_made_only_while_macos_is_off() {
    use beringia_app::backend::fake::FakeBackend;
    use beringia_app::model::machine::Power;
    use beringia_app::model::{Action, Blocked, Model};
    let mut b = FakeBackend::default();
    let mut m = Model {
        wsl_up: true,
        ..Default::default()
    };
    let make = Action::CreateDisk {
        path: r"D:\Beringia\macOS.vhdx".into(),
        size: 256 * GIB,
        sparse: true,
    };
    m.machine.power = Power::Running {
        run_id: "r".into(),
        responding: true,
    };
    assert_eq!(m.act(make.clone(), &mut b), Err(Blocked::AlreadyRunning));
    m.machine.power = Power::Off { last: None };
    assert_eq!(m.act(make.clone(), &mut b), Ok(()));
    assert_eq!(b.acted, vec![make]);
}

/// `beringia disk reclaim`'s one JSON line (run on the acceptance disk, 2026-12-14): the bytes given back.
#[test]
fn what_reclaim_gave_back() {
    let line = r#"{"block_size":4096,"bytes":48148512768,"dry_run":false,"free_blocks":11907955,"runs":25,"skipped_runs":13800,"xid":4153}"#;
    assert_eq!(reclaimed_bytes(&format!("{line}\n")), Ok(48148512768));
    assert!(reclaimed_bytes("").is_err());
    assert!(reclaimed_bytes(r#"{"dry_run":true}"#).is_err());
    assert!(
        reclaimed_bytes(r#"{"bytes":1,"dry_run":true}"#).is_err(),
        "a dry run gave nothing back"
    );
}
