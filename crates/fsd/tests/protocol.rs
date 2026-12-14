// SPDX-License-Identifier: GPL-2.0-only
//! BeringiaFS's Linux side without macOS: beringia-fsd against a scratch folder, through the protocol the kext speaks
//! (moved from tests/fs/fstest.py: one test per check, same names with underscores). Run with --test-threads=1 when
//! BERINGIA_FS_TEST_DEVICE is set (one guest device); figures are printed (--nocapture).
mod common;
use common::*;
use libc::{EBADF, EEXIST, EINVAL, ELOOP, ENAMETOOLONG, ENOENT, ENOTDIR, ENOTEMPTY, EROFS, ESTALE, EXDEV};
use std::fs;
use std::os::unix::fs::symlink;
use std::time::{Duration, Instant};

fn sorted_names(p: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(p)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn init_attach() {
    let e = Env::start();
    let c = e.connect();
    let (major, minor, _, _) = c.init();
    let (t, r) = (c.attach("T"), c.attach("R"));
    assert_eq!(major, 7);
    assert_eq!(t.linux_root, e.rw.to_string_lossy());
    assert!(r.flags & 1 != 0, "R read-only");
    println!("protocol {major}.{minor}, T={}, R read-only", t.linux_root);
}

#[test]
fn statfs() {
    let e = Env::start();
    let (c, t, _) = e.attached();
    let (q, l) = c.statfs(t).unwrap();
    assert!(q[0] > 0 && l[0] > 0);
    println!(
        "{:.1} GiB free of {:.1}",
        q[2] as f64 * l[2] as f64 / 2f64.powi(30),
        q[0] as f64 * l[2] as f64 / 2f64.powi(30)
    );
}

#[test]
fn basic_ops() {
    let e = Env::start();
    let (c, t, _) = e.attached();
    let d = c.mkdir(t, "dir1").unwrap().nodeid;
    let (ent, fh) = c.create(d, "hello.txt", O_RDWR).unwrap();
    let f = ent.nodeid;
    assert_eq!(c.write(fh, 0, b"hello world\n", f).unwrap(), 12);
    c.release(fh);
    let fh = c.open(f, O_RDONLY).unwrap();
    assert_eq!(c.read(fh, 0, 100).unwrap(), b"hello world\n");
    assert_eq!(c.read(fh, 6, 5).unwrap(), b"world");
    assert_eq!(c.read(fh, 100, 10).unwrap(), b"");
    c.release(fh);
    assert_eq!(c.getattr(f).unwrap().size, 12);
    let names: Vec<String> = c.listdir(d, true).unwrap().into_iter().map(|x| x.0).collect();
    assert_eq!(names, ["hello.txt"]);
    c.rename(d, "hello.txt", t, "moved.txt").unwrap();
    expect_errno(c.lookup(d, "hello.txt"), &[ENOENT]);
    assert_eq!(
        c.lookup(t, "moved.txt").unwrap().nodeid,
        f,
        "a rename keeps the node (the same inode)"
    );
    assert_eq!(fs::read(e.rw.join("moved.txt")).unwrap(), b"hello world\n");
    c.setattr(f, Some(5), None, None).unwrap();
    assert_eq!(c.getattr(f).unwrap().size, 5);
    assert_eq!(fs::metadata(e.rw.join("moved.txt")).unwrap().len(), 5);
    c.setattr(f, None, None, Some(1_000_000_000)).unwrap();
    use std::os::unix::fs::MetadataExt;
    assert_eq!(fs::metadata(e.rw.join("moved.txt")).unwrap().mtime(), 1_000_000_000);
    let ln = c.link(f, t, "hard.txt").unwrap();
    assert_eq!(ln.nodeid, f);
    assert_eq!(c.getattr(f).unwrap().nlink, 2);
    let s = c.symlink(t, "sym", "moved.txt").unwrap();
    assert_eq!(c.readlink(s.nodeid).unwrap(), "moved.txt");
    assert_eq!(fs::read_link(e.rw.join("sym")).unwrap().to_string_lossy(), "moved.txt");
    for n in ["moved.txt", "hard.txt", "sym"] {
        c.unlink(t, n).unwrap();
    }
    c.rmdir(t, "dir1").unwrap();
    assert!(sorted_names(&e.rw).is_empty());
}

#[test]
fn rename_moves_paths() {
    let e = Env::start();
    let (c, t, _) = e.attached();
    let a = c.mkdir(t, "a").unwrap().nodeid;
    let b = c.mkdir(a, "b").unwrap().nodeid;
    let (ent, fh) = c.create(b, "f", O_RDWR).unwrap();
    let f = ent.nodeid;
    c.write(fh, 0, b"deep\n", f).unwrap();
    c.release(fh);
    c.rename(t, "a", t, "z").unwrap();
    assert_eq!(
        c.getattr(f).unwrap().size,
        5,
        "a node under a renamed folder keeps working"
    );
    let fh = c.open(f, O_RDONLY).unwrap();
    assert_eq!(c.read(fh, 0, 10).unwrap(), b"deep\n");
    c.release(fh);
    assert_eq!(c.lookup(b, "f").unwrap().nodeid, f);
    // renamed over: the node of the file that was replaced is gone
    let (ent2, fh2) = c.create(t, "victim", O_RDWR).unwrap();
    c.release(fh2);
    c.rename(b, "f", t, "victim").unwrap();
    expect_errno(c.getattr(ent2.nodeid), &[ENOENT]);
    assert_eq!(c.getattr(f).unwrap().size, 5);
    // unlinked while open: the open file still reads, the node's GETATTR by path fails
    let fh = c.open(f, O_RDONLY).unwrap();
    c.unlink(t, "victim").unwrap();
    assert_eq!(c.read(fh, 0, 10).unwrap(), b"deep\n");
    c.release(fh);
    expect_errno(c.getattr(f), &[ENOENT]);
    let z = c.lookup(t, "z").unwrap().nodeid;
    c.rmdir(z, "b").unwrap();
    c.rmdir(t, "z").unwrap();
}

#[test]
fn case() {
    let e = Env::start();
    let (c, t, _) = e.attached();
    let (_, fh) = c.create(t, "MixedCase.txt", O_RDWR).unwrap();
    c.release(fh);
    let n1 = c.lookup(t, "MixedCase.txt").unwrap().nodeid;
    match c.lookup(t, "mixedcase.TXT") {
        Err(_) => println!("skip: case-sensitive here (not drvfs): other cases are other names"),
        Ok(n2) => {
            assert_eq!(n1, n2.nodeid, "two cases of one name are one node");
            println!("case-insensitive (drvfs): two cases of one name are one node");
        }
    }
    c.unlink(t, "MixedCase.txt").unwrap();
}

#[test]
fn errors() {
    let e = Env::start();
    let (c, t, _) = e.attached();
    expect_errno(c.lookup(t, "nothing-here"), &[ENOENT]);
    c.mkdir(t, "d").unwrap();
    expect_errno(c.mkdir(t, "d"), &[EEXIST]);
    let (_, fh) = c.create(t, "f", O_RDWR).unwrap();
    c.release(fh);
    expect_errno(c.create(t, "f", O_RDWR | O_EXCL), &[EEXIST]);
    expect_errno(c.rmdir(t, "f"), &[ENOTDIR]);
    let d = c.lookup(t, "d").unwrap().nodeid;
    c.create(d, "inner", O_RDWR).unwrap();
    expect_errno(c.rmdir(t, "d"), &[ENOTEMPTY, EEXIST]);
    expect_errno(c.getattr(987_654_321), &[ENOENT]);
    expect_errno(c.read(424_242, 0, 10), &[EBADF]);
}

#[test]
fn read_only_drive() {
    let e = Env::start();
    let (c, t, r) = e.attached();
    let rd = c.lookup(r, "readme.txt").unwrap().nodeid;
    let fh = c.open(rd, O_RDONLY).unwrap();
    assert_eq!(c.read(fh, 0, 100).unwrap(), b"read only\n");
    c.release(fh);
    expect_errno(c.create(r, "x", O_RDWR), &[EROFS]);
    expect_errno(c.mkdir(r, "x"), &[EROFS]);
    expect_errno(c.unlink(r, "readme.txt"), &[EROFS]);
    expect_errno(c.open(rd, O_WRONLY), &[EROFS]);
    expect_errno(c.setattr(rd, Some(0), None, None), &[EROFS]);
    expect_errno(c.rename(r, "readme.txt", r, "y"), &[EROFS]);
    expect_errno(c.rename(t, "nothing", r, "y"), &[EXDEV, ENOENT]);
    assert_eq!(sorted_names(&e.ro), ["readme.txt", "sub"]);
}

#[test]
fn escape_names() {
    let e = Env::start();
    let (c, t, r) = e.attached();
    for name in ["..", ".", "../outside.txt", "/etc/passwd", "sub/../..", "a/b", ""] {
        expect_errno(c.lookup(t, name), &[EINVAL, ENOENT]);
        expect_errno(c.create(t, name, O_RDWR), &[EINVAL, ENOENT]);
        expect_errno(c.mkdir(t, name), &[EINVAL, ENOENT, EEXIST]);
    }
    expect_errno(c.lookup(r, ".."), &[EINVAL]);
    expect_errno(c.rename(t, "..", t, "x"), &[EINVAL]);
    expect_errno(c.unlink(r, ".."), &[EINVAL, EROFS]);
    expect_errno(c.lookup(t, &"x".repeat(300)), &[EINVAL, ENAMETOOLONG]);
    assert_eq!(sorted_names(&e.root), ["fsd.log", "outside", "outside.txt", "ro", "rw"]);
}

#[test]
fn escape_symlinks() {
    let e = Env::start();
    let (c, t, _) = e.attached();
    let out_txt = e.root.join("outside.txt");
    let before = fs::read(&out_txt).unwrap();
    // links made in the share (from macOS or from Windows) that point out of it
    symlink("../outside.txt", e.rw.join("up-file")).unwrap();
    symlink("../outside", e.rw.join("up-dir")).unwrap();
    symlink(e.root.join("outside"), e.rw.join("abs-dir")).unwrap();
    c.symlink(t, "made-here", "/etc/passwd").unwrap();
    for name in ["up-file", "up-dir", "abs-dir", "made-here"] {
        let n = c.lookup(t, name).unwrap();
        assert_eq!(n.attr.mode & 0o170000, 0o120000, "{name} is the link itself");
        let nid = n.nodeid;
        expect_errno(c.open(nid, O_RDONLY), &[ELOOP, EINVAL]);
        expect_errno(c.open(nid, O_RDWR | O_TRUNC), &[ELOOP, EINVAL]);
        expect_errno(c.lookup(nid, "secret.txt"), &[ENOTDIR]);
        expect_errno(c.create(nid, "new", O_RDWR), &[ENOTDIR]);
        expect_errno(c.mkdir(nid, "new"), &[ENOTDIR, ENOENT]);
        expect_errno(c.listdir(nid, true), &[ENOTDIR]);
        expect_errno(c.setattr(nid, Some(0), None, None), &[ELOOP]);
    }
    // a folder looked up, then swapped for a link out of the share (from Windows, say): nothing under it reaches out
    let sw = c.mkdir(t, "swap").unwrap().nodeid;
    let (ent, fh) = c.create(sw, "secret.txt", O_RDWR).unwrap();
    let inner = ent.nodeid;
    c.release(fh);
    fs::rename(e.rw.join("swap"), e.rw.join("swap.old")).unwrap();
    symlink("../outside", e.rw.join("swap")).unwrap();
    expect_errno(c.getattr(inner), &[ELOOP, ENOENT]);
    expect_errno(c.open(inner, O_RDWR | O_TRUNC), &[ELOOP, ENOENT]);
    expect_errno(c.lookup(sw, "secret.txt"), &[ELOOP, ENOENT]);
    expect_errno(c.create(sw, "planted", O_RDWR), &[ELOOP, ENOENT]);
    expect_errno(c.unlink(sw, "secret.txt"), &[ELOOP, ENOENT]);
    expect_errno(c.listdir(sw, true), &[ELOOP, ENOENT]);
    fs::remove_file(e.rw.join("swap")).unwrap();
    fs::remove_dir_all(e.rw.join("swap.old")).unwrap();
    // creating over a link must not write through it
    expect_errno(c.create(t, "up-file", O_RDWR | O_TRUNC), &[ELOOP, EEXIST]);
    assert_eq!(fs::read(&out_txt).unwrap(), before);
    assert_eq!(
        c.readlink(c.lookup(t, "up-file").unwrap().nodeid).unwrap(),
        "../outside.txt"
    );
    assert_eq!(sorted_names(&e.root.join("outside")), ["secret.txt"]);
    assert_eq!(
        fs::read(e.root.join("outside/secret.txt")).unwrap(),
        b"not to be reached\n"
    );
    for name in ["up-file", "up-dir", "abs-dir", "made-here"] {
        c.unlink(t, name).unwrap();
    }
}

#[test]
fn big_file() {
    let e = Env::start();
    let (c, t, _) = e.attached();
    let mib = knob("BERINGIA_FS_TEST_BIG_MIB", 64) as usize;
    let size = mib << 20;
    let data = Rng::new(7).bytes(1 << 20);
    let piece = |off: usize| &data[off % (1 << 20)..off % (1 << 20) + MAX_IO];
    let (ent, fh) = c.create(t, "big.bin", O_RDWR).unwrap();
    let f = ent.nodeid;
    let offsets: Vec<usize> = (0..size).step_by(MAX_IO).collect();
    let t0 = Instant::now();
    std::thread::scope(|s| {
        for i in 0..4 {
            let (c, offsets) = (&c, &offsets);
            s.spawn(move || {
                for &off in offsets.iter().skip(i).step_by(4) {
                    assert_eq!(c.write(fh, off as u64, piece(off), f).unwrap() as usize, MAX_IO);
                }
            });
        }
    });
    let wt = t0.elapsed().as_secs_f64();
    let want: Vec<u8> = offsets.iter().flat_map(|&o| piece(o).iter().copied()).collect();
    c.fsync(fh).unwrap();
    c.release(fh);
    assert!(
        fs::read(e.rw.join("big.bin")).unwrap() == want,
        "what reached the folder differs"
    );
    let fh = c.open(f, O_RDONLY).unwrap();
    let back = std::sync::Mutex::new(std::collections::HashMap::new());
    let t0 = Instant::now();
    std::thread::scope(|s| {
        for i in 0..4 {
            let (c, offsets, back) = (&c, &offsets, &back);
            s.spawn(move || {
                for &off in offsets.iter().skip(i).step_by(4) {
                    let d = c.read(fh, off as u64, MAX_IO as u32).unwrap();
                    back.lock().unwrap().insert(off, d);
                }
            });
        }
    });
    let rt = t0.elapsed().as_secs_f64();
    c.release(fh);
    let back = back.into_inner().unwrap();
    let got: Vec<u8> = offsets.iter().flat_map(|o| back[o].iter().copied()).collect();
    assert!(got == want, "what came back differs");
    c.unlink(t, "big.bin").unwrap();
    println!(
        "{mib} MiB: write {:.0} MB/s, read {:.0} MB/s, equal (4 requests in flight)",
        size as f64 / wt / 1e6,
        size as f64 / rt / 1e6
    );
}

#[test]
fn many_files() {
    let e = Env::start();
    let (c, t, _) = e.attached();
    let n = knob("BERINGIA_FS_TEST_FILES", 2000) as usize;
    let d = c.mkdir(t, "many").unwrap().nodeid;
    let t0 = Instant::now();
    for i in 0..n {
        let (_, fh) = c.create(d, &format!("f{i:05}"), O_RDWR).unwrap();
        c.write(fh, 0, format!("{i}\n").as_bytes(), 0).unwrap();
        c.release(fh);
    }
    let ct = t0.elapsed().as_secs_f64();
    let t0 = Instant::now();
    let ents = c.listdir(d, true).unwrap();
    let lt = t0.elapsed().as_secs_f64();
    assert_eq!(ents.len(), n);
    for (name, _, ent) in &ents {
        let i: usize = name[1..].parse().unwrap();
        assert_eq!(ent.unwrap().attr.size as usize, format!("{i}\n").len());
    }
    let t0 = Instant::now();
    for i in 0..n {
        c.lookup(d, &format!("f{i:05}")).unwrap();
    }
    let st = t0.elapsed().as_secs_f64();
    for (_, _, ent) in &ents {
        c.forget(ent.unwrap().nodeid, 3); // the create's, the listing's and the lookup's
    }
    let t0 = Instant::now();
    for i in 0..n {
        c.unlink(d, &format!("f{i:05}")).unwrap();
    }
    let ut = t0.elapsed().as_secs_f64();
    c.rmdir(t, "many").unwrap();
    println!(
        "{n} files: create+write {:.0}/s, one READDIRPLUS listing {lt:.2} s, lookup {:.0}/s, unlink {:.0}/s",
        n as f64 / ct,
        n as f64 / st,
        n as f64 / ut
    );
}

#[test]
fn races() {
    let e = Env::start();
    let (c, t, _) = e.attached();
    let secs = knob("BERINGIA_FS_TEST_RACE_SECS", 10);
    let d = c.mkdir(t, "race").unwrap().nodeid;
    for nm in ["a", "b", "c"] {
        let (_, fh) = c.create(d, nm, O_RDWR).unwrap();
        c.release(fh);
    }
    let stop = Instant::now() + Duration::from_secs(secs);
    let (ok, err) = (
        std::sync::atomic::AtomicU64::new(0),
        std::sync::atomic::AtomicU64::new(0),
    );
    let unexpected = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for seed in 0..8u64 {
            let (c, ok, err, unexpected) = (&c, &ok, &err, &unexpected);
            s.spawn(move || {
                let mut rnd = Rng::new(seed + 1);
                let names = ["a", "b", "c", "d"];
                while Instant::now() < stop {
                    let op = rnd.below(5);
                    let x = rnd.below(4) as usize;
                    let y = (x + 1 + rnd.below(3) as usize) % 4;
                    let (x, y) = (names[x], names[y]);
                    let r: Result<(), Errno> = (|| {
                        match op {
                            0 => c.rename(d, x, d, y)?,
                            1 => c.unlink(d, x)?,
                            2 => {
                                let (_, fh) = c.create(d, x, O_RDWR)?;
                                c.write(fh, 0, &vec![b'x'; 1 + rnd.below(4999) as usize], 0)?;
                                c.release(fh);
                            }
                            3 => {
                                let ent = c.lookup(d, x)?;
                                let fh = c.open(ent.nodeid, O_RDONLY)?;
                                c.read(fh, 0, 4096)?;
                                c.release(fh);
                            }
                            _ => {
                                for (_, _, ent) in c.listdir(d, true)? {
                                    c.forget(ent.unwrap().nodeid, 1);
                                }
                            }
                        }
                        Ok(())
                    })();
                    match r {
                        Ok(()) => ok.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                        Err(Errno(n)) => {
                            if ![ENOENT, EEXIST, EBADF, ESTALE].contains(&n) {
                                unexpected.lock().unwrap().push(n);
                            }
                            err.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                        }
                    };
                }
            });
        }
    });
    let left = sorted_names(&e.rw.join("race"));
    for nm in &left {
        fs::remove_file(e.rw.join("race").join(nm)).unwrap();
    }
    c.rmdir(t, "race").unwrap();
    let unexpected = unexpected.into_inner().unwrap();
    assert!(unexpected.is_empty(), "unexpected errors: {unexpected:?}");
    assert!(c.getattr(t).unwrap().mode & 0o40000 != 0, "the server still answers");
    let (ok, err) = (ok.into_inner(), err.into_inner());
    println!(
        "8 threads for {secs} s: {} operations, {err} failed as expected (ENOENT/EEXIST); left {left:?}",
        ok + err
    );
}

#[test]
fn forget() {
    let e = Env::start();
    let (c, t, _) = e.attached();
    let (_, fh) = c.create(t, "fg", O_RDWR).unwrap();
    c.release(fh);
    let n1 = c.lookup(t, "fg").unwrap().nodeid;
    let n2 = c.lookup(t, "fg").unwrap().nodeid;
    assert_eq!(n1, n2);
    c.forget(n1, 3); // the create's and the two lookups'
    std::thread::sleep(Duration::from_millis(200));
    expect_errno(c.getattr(n1), &[ENOENT]);
    let n3 = c.lookup(t, "fg").unwrap().nodeid;
    assert_ne!(n3, n1, "a forgotten node's id is not reused");
    c.unlink(t, "fg").unwrap();
}

/// A garbage request ends the stream; the next one is served afresh.
fn garbage_then_a_new_stream(e: &Env) {
    let (c, _, _) = e.attached();
    let mut bad = vec![8u8, 0, 0, 0];
    bad.resize(40, 0);
    c.send_raw(&bad);
    std::thread::sleep(Duration::from_millis(500));
    c.close();
    let (c2, t2, _) = e.attached();
    assert!(c2.getattr(t2).unwrap().mode & 0o40000 != 0, "a new stream after it");
}

#[test]
fn bad_frame_recovery() {
    let e = Env::start();
    garbage_then_a_new_stream(&e);
}

#[test]
fn daemon_alive() {
    // after errors, escapes refused and a bad frame, the daemon still runs
    let mut e = Env::start();
    {
        let (c, t, r) = e.attached();
        expect_errno(c.lookup(t, ".."), &[EINVAL]);
        expect_errno(c.create(r, "x", O_RDWR), &[EROFS]);
        expect_errno(c.read(424_242, 0, 10), &[EBADF]);
    }
    garbage_then_a_new_stream(&e);
    assert!(e.alive(), "the daemon ended: {}", e.log());
}
