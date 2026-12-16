// SPDX-License-Identifier: GPL-2.0-or-later
//! Legacy screenshot series migrated to deduplicated lossless PNGs (was tools/archive/shots_to_png.py;
//! `beringia debug shots-to-png`):
//!
//! ```text
//! beringia debug shots-to-png bmp DIR... [--apply] [--manifest FILE]
//! beringia debug shots-to-png raw DIR... [--apply] [--stop-after-io-errors N]
//! beringia debug shots-to-png verify-bmp-manifest ROOT MANIFEST
//! ```
//!
//! bmp: each directory under DIR that holds BMPs of an older producer ([`legacy_time`]'s names) has them read as
//! [`bmp_decode`] reads them, written as 8-bit RGBA PNGs with the fourth byte kept, and recorded in its frames.tsv. A
//! picture already in the directory is not written again: its line names the first file, or "=prev" when it repeats
//! the line before. A BMP is deleted only once the PNG has been read back and compared with it. --manifest FILE lists
//! each BMP (its path under DIR, sha256, width, height) for verify-bmp-manifest, which checks later that the PNGs still
//! hold those pixels.
//!
//! raw: each NAME.raw with a NAME.geom ("WIDTH HEIGHT STRIDE", B, G, R, X rows) is checked against NAME.png and
//! deleted only when the PNG holds its pixels losslessly (a PNG that differs only in alpha, or none, is written again).
//! --stop-after-io-errors N stops after N I/O errors in a row (a failing disk).
//!
//! Without --apply nothing is written or deleted. A summary line per DIR on stdout, each failure on stderr (bmp, raw)
//! or stdout (verify-bmp-manifest); exit 1 when anything failed.
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::legacy::{bmp_decode, image_read, legacy_time, png_rgba, png_write_rgba, rgba_from_bgra, rgba_sha256};
use crate::pytext::{self, join};
use crate::{png_read, read_frames, Frame, PREV, TSV};

/// A failure that stops the whole command, as an uncaught exception stopped the Python tool: its message.
pub type Fatal = String;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct BmpSummary {
    pub files: u64,
    pub bmp_bytes: u64,
    pub distinct: u64,
    pub png_bytes: u64,
    pub png_estimate_bytes: u64,
    pub deleted_bytes: u64,
    pub failures: Vec<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct RawSummary {
    pub files: u64,
    pub raw_bytes: u64,
    pub png_bytes: u64,
    pub rewritten: u64,
    pub deleted_bytes: u64,
    pub io_errors: u64,
    pub failures: Vec<String>,
}

/// How files are deleted: `fs::remove_file`, or a test's stand-in.
pub type Remove<'a> = &'a dyn Fn(&Path) -> io::Result<()>;

fn remove(p: &Path) -> io::Result<()> {
    fs::remove_file(p)
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn oserr(e: &io::Error, p: &Path) -> String {
    pytext::os_error(e, &pytext::pathlib(&s(p)))
}

/// The entries of `dir` whose names end in `suffix` (case as given), sorted by name; none for a directory that cannot
/// be read.
fn glob(dir: &Path, suffix: &str) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .map(|r| {
            r.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(suffix))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// The directories under `root` (itself first, then depth first in the order the file system lists them, symbolic
/// links to directories not followed) whose files include one named `*suffix` in any case: (path, path under root).
fn walk(root: &Path, suffix: &str) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let (mut dirs, mut hit) = (Vec::new(), false);
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            // a directory, or a link to one, is not a file; only real directories are walked into
            if fs::metadata(e.path()).is_ok_and(|m| m.is_dir()) {
                if !e.file_type().is_ok_and(|t| t.is_symlink()) {
                    dirs.push(name);
                }
            } else if name.to_lowercase().ends_with(suffix) {
                hit = true;
            }
        }
        if hit {
            out.push((dir.clone(), rel.clone()));
        }
        for d in dirs.into_iter().rev() {
            let r = if rel.is_empty() {
                d.clone()
            } else {
                format!("{rel}/{d}")
            };
            stack.push((dir.join(&d), r));
        }
    }
    out
}

/// Whether `path` is a PNG of these pixels.
fn png_ok(path: &Path, sha: &str, width: u32, height: u32) -> bool {
    png_read(path).is_ok_and(|(w, h, rgba)| (w, h) == (width, height) && rgba_sha256(&rgba) == sha)
}

/// DIR/frames.tsv read as the Python reader read it: its OS errors and decoding errors in Python's words, then
/// [`read_frames`].
fn frames_of(dir: &Path) -> Result<(String, Vec<Frame>), String> {
    let p = dir.join(TSV);
    // os.path.join(directory, TSV): the directory as pathlib prints it, "./frames.tsv" for "."
    let shown = match pytext::pathlib(&s(dir)).as_str() {
        "/" => format!("/{TSV}"),
        d => format!("{d}/{TSV}"),
    };
    let data = fs::read(&p).map_err(|e| pytext::os_error(&e, &shown))?;
    pytext::utf8(&data)?;
    read_frames(dir)
}

/// (clock, rows, the header is to be written) of a directory's frames.tsv: an empty one or one whose last line is
/// cut short is recovered (with `apply`, cut back to its last whole line); a broken one is fatal.
fn read_rows(dir: &Path, apply: bool) -> Result<(Option<String>, Vec<Frame>, bool), Fatal> {
    let path = dir.join(TSV);
    let size = match fs::metadata(&path) {
        Ok(m) => m.len(),
        Err(_) => return Ok((None, Vec::new(), true)),
    };
    if size == 0 {
        return Ok((None, Vec::new(), true));
    }
    let mut data = fs::read(&path).map_err(|e| oserr(&e, &path))?;
    if !data.ends_with(b"\n") {
        let cut = data.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        data.truncate(cut);
        if apply {
            fs::write(&path, &data).map_err(|e| oserr(&e, &path))?;
        } else {
            if data.is_empty() {
                return Ok((None, Vec::new(), true));
            }
            let tmp = std::env::temp_dir().join(format!("beringia-shots-{}-{}", std::process::id(), seq()));
            fs::create_dir_all(&tmp).map_err(|e| oserr(&e, &tmp))?;
            let r = fs::write(tmp.join(TSV), &data)
                .map_err(|e| oserr(&e, &tmp))
                .and_then(|()| frames_of(&tmp));
            let _ = fs::remove_dir_all(&tmp);
            let (c, rows) = r?;
            return Ok((Some(c), rows, false));
        }
    }
    if data.is_empty() {
        return Ok((None, Vec::new(), true));
    }
    let (c, rows) = frames_of(dir)?;
    Ok((Some(c), rows, false))
}

fn seq() -> u64 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// One BMP's line in a manifest: (its path, sha256, width, height).
pub type Manifest<'a> = &'a mut dyn FnMut(&Path, &str, u32, u32) -> Result<(), Fatal>;

/// One directory's BMPs migrated (`apply`) or only counted.
pub fn migrate_bmp_dir(
    dir: &Path,
    apply: bool,
    mut manifest: Option<Manifest>,
    rm: Remove,
) -> Result<BmpSummary, Fatal> {
    let d = s(dir);
    let mut sum = BmpSummary::default();
    let mut bmps: Vec<(u64, String)> = Vec::new();
    let mut clocks: Vec<&str> = Vec::new();
    for name in glob(dir, ".bmp") {
        match legacy_time(name.as_ref()) {
            Some((clock, Some(t))) => {
                if !clocks.contains(&clock) {
                    clocks.push(clock);
                }
                bmps.push((t, name));
            }
            _ => sum.failures.push(format!("{}: not a screenshot name", join(&d, &name))),
        }
    }
    clocks.sort();
    if clocks.len() > 1 {
        return Err(format!(
            "{}: BMPs on different clocks: {}",
            pytext::pathlib(&d),
            clocks.join(", ")
        ));
    }
    if bmps.is_empty() {
        return Ok(sum);
    }
    let (clock, mut rows, need_header) = read_rows(dir, apply)?;
    if let Some(c) = &clock {
        if !clocks.contains(&c.as_str()) {
            return Err(format!(
                "{}: frames.tsv is {c}, BMPs are {}",
                pytext::pathlib(&d),
                clocks.join(", ")
            ));
        }
    }
    let clock = clock.unwrap_or_else(|| clocks[0].to_string());
    let listed: std::collections::HashMap<u64, Frame> = rows.iter().map(|r| (r.time, r.clone())).collect();
    let mut by_sha: std::collections::HashMap<(String, u32, u32), String> = rows
        .iter()
        .map(|r| ((r.sha256.clone(), r.width, r.height), r.file.clone()))
        .collect();
    for r in &rows {
        let p = dir.join(&r.file);
        if !p.exists() || !png_ok(&p, &r.sha256, r.width, r.height) {
            sum.failures.push(format!(
                "{}: frames.tsv names a missing or different PNG",
                join(&d, &r.file)
            ));
            return Ok(sum);
        }
    }
    let tsv = dir.join(TSV);
    if need_header && apply {
        fs::write(&tsv, format!("{clock}\tfile\tsha256\twidth\theight\n")).map_err(|e| oserr(&e, &tsv))?;
    }
    let mut counted: Vec<String> = Vec::new();
    let mut last_key = rows.last().map(|r| (r.sha256.clone(), r.width, r.height));
    bmps.sort();
    for (time, name) in bmps {
        let path = dir.join(&name);
        let shown = join(&d, &name);
        let size = fs::metadata(&path).map_err(|e| oserr(&e, &path))?.len();
        sum.files += 1;
        sum.bmp_bytes += size;
        if let Some(row) = listed.get(&time) {
            if !png_ok(&dir.join(&row.file), &row.sha256, row.width, row.height) {
                sum.failures.push(format!("{shown}: the listed PNG differs"));
                continue;
            }
            if let Some(m) = manifest.as_mut() {
                m(&path, &row.sha256, row.width, row.height)?;
            }
            if apply {
                match rm(&path) {
                    Ok(()) => sum.deleted_bytes += size,
                    Err(e) => sum.failures.push(format!("{shown}: {}", oserr(&e, &path))),
                }
            }
            continue;
        }
        let (width, height, rgba) = match fs::read(&path)
            .map_err(|e| oserr(&e, &path))
            .and_then(|data| bmp_decode(&data).map_err(|e| e.to_string()))
        {
            Ok(x) => x,
            Err(e) => {
                sum.failures.push(format!("{shown}: {e}"));
                continue;
            }
        };
        let sha = rgba_sha256(&rgba);
        let key = (sha.clone(), width, height);
        let file;
        let png;
        if let Some(f) = by_sha.get(&key) {
            file = f.clone();
            png = dir.join(&file);
            if png.exists() {
                if !png_ok(&png, &sha, width, height) {
                    sum.failures.push(format!("{shown}: the shared PNG differs"));
                    continue;
                }
            } else if apply {
                sum.failures.push(format!("{shown}: the shared PNG is missing"));
                continue;
            }
        } else {
            let stem = Path::new(&name)
                .file_stem()
                .map_or(String::new(), |x| x.to_string_lossy().into_owned());
            file = format!("{stem}.png");
            png = dir.join(&file);
            if png.exists() {
                if !png_ok(&png, &sha, width, height) {
                    sum.failures
                        .push(format!("{shown}: {} exists with other pixels", join(&d, &file)));
                    continue;
                }
            } else {
                sum.png_estimate_bytes += png_rgba(width, height, &rgba).map_err(|e| e.to_string())?.len() as u64;
                if apply {
                    png_write_rgba(&png, width, height, &rgba).map_err(|e| oserr(&e, &png))?;
                    if !png_ok(&png, &sha, width, height) {
                        sum.failures
                            .push(format!("{}: the written PNG differs", join(&d, &file)));
                        let _ = fs::remove_file(&png);
                        continue;
                    }
                }
            }
            by_sha.insert(key.clone(), file.clone());
            sum.distinct += 1;
            if png.exists() && !counted.contains(&file) {
                counted.push(file.clone());
                sum.png_bytes += fs::metadata(&png).map_err(|e| oserr(&e, &png))?.len();
            }
        }
        let repeat = last_key.as_ref() == Some(&key) && !rows.is_empty();
        let column = if repeat { PREV } else { file.as_str() };
        if let Some(m) = manifest.as_mut() {
            m(&path, &sha, width, height)?;
        }
        if apply {
            fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(&tsv)
                .and_then(|mut f| f.write_all(format!("{time}\t{column}\t{sha}\t{width}\t{height}\n").as_bytes()))
                .map_err(|e| oserr(&e, &tsv))?;
            if !png_ok(&dir.join(&file), &sha, width, height) {
                sum.failures.push(format!("{shown}: the recorded PNG differs"));
                continue;
            }
            match rm(&path) {
                Ok(()) => sum.deleted_bytes += size,
                Err(e) => sum.failures.push(format!("{shown}: {}", oserr(&e, &path))),
            }
        }
        rows.push(Frame {
            time,
            file: file.clone(),
            repeat,
            sha256: sha,
            width,
            height,
        });
        last_key = Some(key);
    }
    Ok(sum)
}

/// Every directory under `root` that holds BMPs migrated; the summaries added up. `manifest`: the file each BMP is
/// listed in (made anew).
pub fn migrate_bmp_tree(root: &Path, apply: bool, manifest: Option<&Path>, rm: Remove) -> Result<BmpSummary, Fatal> {
    let mut total = BmpSummary::default();
    let mut file = match manifest {
        Some(p) => Some(fs::File::create(p).map_err(|e| oserr(&e, p))?),
        None => None,
    };
    for (dir, rel) in walk(root, ".bmp") {
        let mut writer = |path: &Path, sha: &str, w: u32, h: u32| -> Result<(), Fatal> {
            let name = path
                .file_name()
                .map_or(String::new(), |n| n.to_string_lossy().into_owned());
            let under = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            let f = file.as_mut().expect("a manifest");
            f.write_all(format!("{under}\t{sha}\t{w}\t{h}\n").as_bytes())
                .and_then(|()| f.flush())
                .map_err(|e| e.to_string())
        };
        let s = migrate_bmp_dir(
            &dir,
            apply,
            if manifest.is_some() { Some(&mut writer) } else { None },
            rm,
        )?;
        total.files += s.files;
        total.bmp_bytes += s.bmp_bytes;
        total.distinct += s.distinct;
        total.png_bytes += s.png_bytes;
        total.png_estimate_bytes += s.png_estimate_bytes;
        total.deleted_bytes += s.deleted_bytes;
        total.failures.extend(s.failures);
    }
    Ok(total)
}

enum RawError {
    Io(String),
    Value(String),
}

/// A .geom's three numbers, or the ValueError's message.
fn geometry(path: &Path) -> Result<(i128, i128, i128), RawError> {
    let data = fs::read(path).map_err(|e| RawError::Io(oserr(&e, path)))?;
    let text = pytext::utf8(&data).map_err(RawError::Value)?;
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c))
        .filter(|w| !w.is_empty())
        .collect();
    // the numbers are taken one at a time, as unpacking a generator takes them: a bad one before a bad count
    let mut v = Vec::new();
    for w in words.iter().take(4) {
        v.push(pytext::int(w).map_err(RawError::Value)?);
    }
    match v[..] {
        [a, b, c] => Ok((a, b, c)),
        _ if v.len() < 3 => Err(RawError::Value(format!(
            "not enough values to unpack (expected 3, got {})",
            v.len()
        ))),
        _ => Err(RawError::Value("too many values to unpack (expected 3)".into())),
    }
}

/// One directory's raw screenshots checked against their PNGs and deleted when lossless (`apply`).
pub fn migrate_raw_dir(dir: &Path, apply: bool, stop_after: Option<i128>, rm: Remove) -> Result<RawSummary, Fatal> {
    let d = s(dir);
    let mut sum = RawSummary::default();
    let mut consecutive: i128 = 0;
    let mut counted: Vec<PathBuf> = Vec::new();
    for name in glob(dir, ".raw") {
        let path = dir.join(&name);
        let shown = join(&d, &name);
        let geom = path.with_extension("geom");
        if !geom.exists() {
            continue;
        }
        sum.files += 1;
        let size = fs::metadata(&path).map_err(|e| oserr(&e, &path))?.len();
        sum.raw_bytes += size;
        let read = || -> Result<(i128, i128, Vec<u8>), RawError> {
            let (width, height, stride) = geometry(&geom)?;
            let data = fs::read(&path).map_err(|e| RawError::Io(oserr(&e, &path)))?;
            if data.len() as i128 != stride * height {
                return Err(RawError::Value(format!(
                    "raw is {} bytes, geometry wants {}",
                    data.len(),
                    stride * height
                )));
            }
            if width * height * 4 < 0 {
                return Err(RawError::Value("negative count".into()));
            }
            if height <= 0 {
                // no rows: the picture is the zeros Python's bytearray(width * height * 4) held
                let n = usize::try_from(width * height * 4)
                    .ok()
                    .filter(|&n| n <= 1 << 31)
                    .ok_or_else(|| RawError::Value(format!("{width}x{height}: too large")))?;
                return Ok((width, height, vec![0; n]));
            }
            let fits = |v: i128| u32::try_from(v).map_err(|_| RawError::Value("row 0 is short".to_string()));
            let rgba = rgba_from_bgra(&data, fits(width)?, fits(height)?, fits(stride)?)
                .map_err(|e| RawError::Value(e.to_string()))?;
            Ok((width, height, rgba))
        };
        let (width, height, rgba) = match read() {
            Ok(x) => x,
            Err(RawError::Io(e) | RawError::Value(e)) => {
                sum.failures.push(format!("{shown}: {e}"));
                continue;
            }
        };
        let png = path.with_extension("png");
        let png_shown = join(&d, &s(Path::new(png.file_name().unwrap_or_default())));
        let size_of = |v: i128| u32::try_from(v).unwrap_or(0);
        let write = |png: &Path| -> Result<(), RawError> {
            png_write_rgba(png, size_of(width), size_of(height), &rgba).map_err(|e| {
                if e.kind() == io::ErrorKind::InvalidInput {
                    RawError::Value(format!("{width}x{height} does not match {} bytes", rgba.len()))
                } else {
                    RawError::Io(oserr(&e, png))
                }
            })
        };
        let step = || -> Result<bool, RawError> {
            let mut rewritten = false;
            if png.exists() {
                let (pw, ph, current) = image_read(&png).map_err(|e| match e.kind() {
                    io::ErrorKind::InvalidData => RawError::Value(e.to_string()),
                    _ => RawError::Io(oserr(&e, &png)),
                })?;
                if (pw as i128, ph as i128) != (width, height) {
                    return Err(RawError::Value(format!(
                        "{png_shown} is {pw}x{ph}, raw is {width}x{height}"
                    )));
                }
                if current == rgba {
                } else if current.len() == rgba.len()
                    && current
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(rgba.as_chunks::<4>().0)
                        .all(|(a, b)| a[..3] == b[..3])
                {
                    if apply {
                        write(&png)?;
                    }
                    rewritten = true;
                } else {
                    return Err(RawError::Value(format!("{png_shown} has different RGB pixels")));
                }
            } else {
                if apply {
                    write(&png)?;
                }
                rewritten = true;
            }
            Ok(rewritten)
        };
        let after = |rewritten: bool, sum: &mut RawSummary, counted: &mut Vec<PathBuf>| -> Result<(), RawError> {
            if rewritten && apply && !png_ok(&png, &rgba_sha256(&rgba), size_of(width), size_of(height)) {
                return Err(RawError::Value(format!("{png_shown} did not keep the raw's pixels")));
            }
            if png.exists() && !counted.contains(&png) {
                counted.push(png.clone());
                sum.png_bytes += fs::metadata(&png).map_err(|e| RawError::Io(oserr(&e, &png)))?.len();
            }
            if apply {
                rm(&path).map_err(|e| RawError::Io(oserr(&e, &path)))?;
                sum.deleted_bytes += size;
            }
            Ok(())
        };
        let r = step().and_then(|rewritten| {
            if rewritten {
                sum.rewritten += 1;
            }
            after(rewritten, &mut sum, &mut counted)
        });
        match r {
            Ok(()) => consecutive = 0,
            Err(RawError::Io(e)) => {
                sum.io_errors += 1;
                consecutive += 1;
                sum.failures.push(format!("{shown}: {e}"));
                if stop_after.is_some_and(|n| consecutive >= n) {
                    break;
                }
            }
            Err(RawError::Value(e)) => sum.failures.push(format!("{shown}: {e}")),
        }
    }
    Ok(sum)
}

/// Every directory under `root` that holds raw screenshots; the summaries added up, and no more directories once one
/// had `stop_after` I/O errors.
pub fn migrate_raw_tree(root: &Path, apply: bool, stop_after: Option<i128>, rm: Remove) -> Result<RawSummary, Fatal> {
    let mut total = RawSummary::default();
    for (dir, _) in walk(root, ".raw") {
        let s = migrate_raw_dir(&dir, apply, stop_after, rm)?;
        total.files += s.files;
        total.raw_bytes += s.raw_bytes;
        total.png_bytes += s.png_bytes;
        total.rewritten += s.rewritten;
        total.deleted_bytes += s.deleted_bytes;
        total.io_errors += s.io_errors;
        total.failures.extend(s.failures);
        if stop_after.is_some_and(|n| s.io_errors as i128 >= n) {
            break;
        }
    }
    Ok(total)
}

/// The failures of a manifest whose PNGs no longer hold the recorded pixels.
pub fn verify_bmp_manifest(root: &Path, manifest: &Path) -> Result<Vec<String>, Fatal> {
    let data = fs::read(manifest).map_err(|e| oserr(&e, manifest))?;
    let text = pytext::utf8(&data)?;
    let mut failures = Vec::new();
    for line in pytext::splitlines(text) {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 4 {
            failures.push(format!("bad manifest line: {}", pytext::repr(line)));
            continue;
        }
        let (rel, sha) = (f[0], f[1]);
        let (width, height) = (pytext::int(f[2])?, pytext::int(f[3])?);
        let shown = join(&s(root), rel);
        let bmp = Path::new(&shown);
        let name = bmp.file_name().map(|n| n.to_os_string()).unwrap_or_default();
        let time = legacy_time(&name).and_then(|(_, t)| t);
        let dir = bmp.parent().map_or(PathBuf::from("."), |p| {
            if p.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                p.to_path_buf()
            }
        });
        let rows = match frames_of(&dir) {
            Ok((_, rows)) => rows,
            Err(e) => {
                failures.push(format!("{}: {e}", join(&s(&dir), TSV)));
                continue;
            }
        };
        let row = time.and_then(|t| rows.iter().rev().find(|r| r.time == t));
        let Some(row) = row.filter(|r| r.sha256 == sha && (r.width as i128, r.height as i128) == (width, height))
        else {
            failures.push(format!("{rel}: no matching frames.tsv line"));
            continue;
        };
        if !png_ok(&dir.join(&row.file), sha, row.width, row.height) {
            failures.push(format!("{rel}: {} differs", row.file));
        }
    }
    Ok(failures)
}

/// `beringia debug shots-to-png bmp|raw DIR...`: the summary lines to `out`, each failure to `err`; the exit status.
pub fn bmp_main(
    dirs: &[String],
    apply: bool,
    manifest: Option<&Path>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let mut failed = 0;
    for root in dirs {
        let s = match migrate_bmp_tree(Path::new(root), apply, manifest, &remove) {
            Ok(s) => s,
            Err(e) => {
                let _ = writeln!(err, "shots-to-png: {e}");
                return 1;
            }
        };
        let _ = writeln!(
            out,
            "{root}: files={} bmp_bytes={} distinct={} png_bytes={} png_estimate={} deleted={} failures={}",
            s.files,
            s.bmp_bytes,
            s.distinct,
            s.png_bytes,
            s.png_estimate_bytes,
            s.deleted_bytes,
            s.failures.len()
        );
        for f in &s.failures {
            let _ = writeln!(err, "  FAIL {f}");
        }
        failed += s.failures.len();
    }
    i32::from(failed > 0)
}

/// `beringia debug shots-to-png raw DIR...`.
pub fn raw_main(
    dirs: &[String],
    apply: bool,
    stop_after: Option<i128>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let mut failed = 0;
    for root in dirs {
        let s = match migrate_raw_tree(Path::new(root), apply, stop_after, &remove) {
            Ok(s) => s,
            Err(e) => {
                let _ = writeln!(err, "shots-to-png: {e}");
                return 1;
            }
        };
        let _ = writeln!(
            out,
            "{root}: files={} raw_bytes={} png_bytes={} rewritten={} deleted={} io_errors={} failures={}",
            s.files,
            s.raw_bytes,
            s.png_bytes,
            s.rewritten,
            s.deleted_bytes,
            s.io_errors,
            s.failures.len()
        );
        for f in &s.failures {
            let _ = writeln!(err, "  FAIL {f}");
        }
        failed += s.failures.len();
    }
    i32::from(failed > 0)
}

/// `beringia debug shots-to-png verify-bmp-manifest ROOT MANIFEST`.
pub fn verify_main(root: &str, manifest: &str, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    match verify_bmp_manifest(Path::new(root), Path::new(manifest)) {
        Ok(failures) => {
            for f in &failures {
                let _ = writeln!(out, "FAIL {f}");
            }
            i32::from(!failures.is_empty())
        }
        Err(e) => {
            let _ = writeln!(err, "shots-to-png: {e}");
            1
        }
    }
}
