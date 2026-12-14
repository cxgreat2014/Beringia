// SPDX-License-Identifier: GPL-2.0-only
//! The Kernel Debug Kit into BERINGIA_KDK (`beringia setup`, step kdk.import): from the KDK's .dmg as the control panel
//! downloads it (dortania/KdkSupportPkg's mirror of Apple's, checked there by its SHA-256), its KernelDebugKit.pkg's
//! signature checked (the TOC's checksum against the heap, Apple's RSA signature over it, the certificate chain ending
//! at Apple Root CA), then both members expanded into one root (KDK.pkg and KDK_SDK.pkg: the tree XNU's MakeInc.def
//! reads as KDKROOT, System/Library/Extensions for the kernel collection).
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::Digest;

/// Apple Root CA's certificate, SHA-256 of its DER (https://www.apple.com/certificateauthority/)
pub const APPLE_ROOT_SHA256: &str = "b0b1730ecbc7ff4505142c49f1295e6eda6bcaed7e2c68c5be91b5a11001f024";
pub const MEMBERS: [&str; 2] = ["KDK.pkg", "KDK_SDK.pkg"];
const DSIG: &str = "http://www.w3.org/2000/09/xmldsig#";

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let val = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let s: Vec<u8> = text.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
    let s: Vec<u8> = s.into_iter().take_while(|c| *c != b'=').collect();
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s {
        acc = (acc << 6) | val(c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// The TOC's checksum, the stored digest, the signature and its certificates, read from a .pkg.
struct Signed {
    alg: String,
    toc_c: Vec<u8>,
    stored: Vec<u8>,
    sig: Vec<u8>,
    certs: Vec<Vec<u8>>,
}

enum Read_ {
    NotXar,
    Unsigned,
    Signed(Box<Signed>),
}

fn read_pkg(path: &Path) -> Result<Read_, String> {
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut head = [0u8; 28];
    if f.read_exact(&mut head).is_err() || &head[..4] != b"xar!" {
        return Ok(Read_::NotXar);
    }
    let hsize = u16::from_be_bytes([head[4], head[5]]) as u64;
    let tcl = u64::from_be_bytes(head[8..16].try_into().unwrap());
    if tcl > 64 << 20 {
        return Err("a table of contents past 64 MiB".into());
    }
    f.seek(SeekFrom::Start(hsize)).map_err(|e| e.to_string())?;
    let mut toc_c = vec![0u8; tcl as usize];
    f.read_exact(&mut toc_c).map_err(|e| e.to_string())?;
    let heap = hsize + tcl;
    let mut xml = String::new();
    flate2::read::ZlibDecoder::new(&toc_c[..])
        .read_to_string(&mut xml)
        .map_err(|e| e.to_string())?;
    let doc = roxmltree::Document::parse(&xml).map_err(|e| e.to_string())?;
    let toc = doc
        .root_element()
        .children()
        .find(|n| n.has_tag_name("toc"))
        .ok_or("no toc")?;
    fn child<'a, 'i>(n: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
        n.children().find(|c| c.has_tag_name(name))
    }
    let num = |n: roxmltree::Node, name: &str| -> Result<u64, String> {
        child(n, name)
            .and_then(|c| c.text())
            .and_then(|t| t.trim().parse().ok())
            .ok_or_else(|| format!("no {name}"))
    };
    let mut at = |off: u64, size: u64| -> Result<Vec<u8>, String> {
        f.seek(SeekFrom::Start(heap + off)).map_err(|e| e.to_string())?;
        let mut b = vec![0u8; size.min(16 << 20) as usize];
        f.read_exact(&mut b).map_err(|e| e.to_string())?;
        Ok(b)
    };
    let cs = child(toc, "checksum").ok_or("no checksum")?;
    let alg = cs.attribute("style").unwrap_or("").to_string();
    let stored = at(num(cs, "offset")?, num(cs, "size")?)?;
    let Some(sig) = child(toc, "signature") else {
        return Ok(Read_::Unsigned);
    };
    let sigbytes = at(num(sig, "offset")?, num(sig, "size")?)?;
    let certs = sig
        .descendants()
        .filter(|n| n.has_tag_name((DSIG, "X509Certificate")))
        .map(|n| base64(n.text().unwrap_or("")).ok_or_else(|| "a certificate is not base64".to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Read_::Signed(Box::new(Signed {
        alg,
        toc_c,
        stored,
        sig: sigbytes,
        certs,
    })))
}

fn openssl(args: &[&str]) -> (bool, String) {
    match Command::new("openssl").args(args).output() {
        Ok(o) => (
            o.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
        ),
        Err(e) => (false, format!("openssl: {e}")),
    }
}

/// What is wrong with a .pkg's signature (empty: Apple signed it and the table of contents is the signed one).
pub fn verify_pkg(path: &Path) -> Vec<String> {
    let s = match read_pkg(path) {
        Ok(Read_::NotXar) => return vec!["not a xar archive".into()],
        Ok(Read_::Unsigned) => return vec!["not signed".into()],
        Ok(Read_::Signed(s)) => s,
        Err(e) => return vec![format!("unreadable: {e}")],
    };
    let mut problems = Vec::new();
    let digest = match s.alg.as_str() {
        "sha1" => Some(sha1::Sha1::digest(&s.toc_c).to_vec()),
        "sha256" => Some(sha2::Sha256::digest(&s.toc_c).to_vec()),
        "sha512" => Some(sha2::Sha512::digest(&s.toc_c).to_vec()),
        _ => None,
    };
    if digest.as_deref() != Some(&s.stored[..]) {
        problems.push("the table of contents is not the one its checksum names".into());
    }
    if s.certs.is_empty() {
        problems.push("no certificates".into());
        return problems;
    }
    if hex(&sha2::Sha256::digest(s.certs.last().unwrap())) != APPLE_ROOT_SHA256 {
        problems.push("the certificate chain does not end at Apple Root CA".into());
    }
    let d = std::env::temp_dir().join(format!("beringia-kdk-verify-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    if let Err(e) = std::fs::create_dir_all(&d) {
        problems.push(format!("{}: {e}", d.display()));
        return problems;
    }
    let p = |n: &str| d.join(n).display().to_string();
    let mut pems = Vec::new();
    for (i, c) in s.certs.iter().enumerate() {
        let der = p(&format!("c{i}.der"));
        let pem = format!("{der}.pem");
        let _ = std::fs::write(&der, c);
        if !openssl(&["x509", "-inform", "DER", "-in", &der, "-out", &pem]).0 {
            problems.push(format!("certificate {i} unreadable"));
            let _ = std::fs::remove_dir_all(&d);
            return problems;
        }
        pems.push(pem);
    }
    let (pubkey, sigf, dg) = (p("pub.pem"), p("sig"), p("dg"));
    openssl(&["x509", "-in", &pems[0], "-pubkey", "-noout", "-out", &pubkey]);
    let _ = std::fs::write(&sigf, &s.sig);
    let _ = std::fs::write(&dg, &s.stored);
    let digest_opt = format!("digest:{}", s.alg);
    let (_, out) = openssl(&[
        "pkeyutl",
        "-verify",
        "-pubin",
        "-inkey",
        &pubkey,
        "-sigfile",
        &sigf,
        "-in",
        &dg,
        "-pkeyopt",
        &digest_opt,
    ]);
    if !out.contains("Signature Verified Successfully") {
        problems.push("the signature does not verify".into());
    }
    let chain = p("chain.pem");
    let middle: String = pems[1..pems.len() - 1]
        .iter()
        .map(|f| std::fs::read_to_string(f).unwrap_or_default())
        .collect();
    let _ = std::fs::write(&chain, middle);
    let mut args = vec!["verify", "-partial_chain", "-CAfile", pems.last().unwrap().as_str()];
    if pems.len() > 2 {
        args.extend(["-untrusted", chain.as_str()]);
    }
    args.push(&pems[0]);
    let (ok, out) = openssl(&args);
    if !ok {
        let t = out.trim();
        let tail: String = t
            .chars()
            .rev()
            .take(200)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        problems.push(format!("the certificate chain does not verify: {tail}"));
    }
    let _ = std::fs::remove_dir_all(&d);
    problems
}

/// The first KernelDebugKit.pkg under root, in path order.
pub fn find_pkg(root: &Path) -> Result<PathBuf, String> {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.file_name().is_some_and(|n| n == "KernelDebugKit.pkg") {
                out.push(p.clone());
            }
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                walk(&p, out);
            }
        }
    }
    let mut found = Vec::new();
    walk(root, &mut found);
    found.sort();
    found
        .into_iter()
        .next()
        .ok_or_else(|| format!("no KernelDebugKit.pkg in {}", root.display()))
}

fn tail(s: &str, n: usize) -> String {
    let t = s.trim();
    let start = t.char_indices().rev().nth(n.saturating_sub(1)).map_or(0, |(i, _)| i);
    t[start..].to_string()
}

/// The KDK (its .dmg, or KernelDebugKit.pkg) into dest; dest must not exist yet. Nothing is left behind on a failure.
pub fn import(src: &Path, dest: &Path, emit: &mut dyn FnMut(&str)) -> Result<PathBuf, String> {
    if dest.exists() {
        return Err(format!("{} exists", dest.display()));
    }
    let tmp = dest.with_file_name(format!(
        "{}.import",
        dest.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let r = (|| {
        let pkg = if src.extension().is_some_and(|e| e.eq_ignore_ascii_case("dmg")) {
            emit("the disk image");
            let o = Command::new("7z")
                .arg("x")
                .arg("-y")
                .arg(format!("-o{}", tmp.join("dmg").display()))
                .arg(src)
                .output()
                .map_err(|e| format!("7z: {e}"))?;
            if !tmp.join("dmg").exists() {
                let out = format!(
                    "{}{}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                );
                return Err(format!("7z could not open {}: {}", src.display(), tail(&out, 300)));
            }
            find_pkg(&tmp.join("dmg"))?
        } else {
            src.to_path_buf()
        };
        emit("Apple's signature");
        let bad = verify_pkg(&pkg);
        if !bad.is_empty() {
            let name = pkg
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            return Err(format!("{name}: {}", bad.join("; ")));
        }
        for m in MEMBERS {
            emit(&format!("expanding {m}"));
            beringia_image::pkg::expand(&pkg, m, &tmp.join("kdk")).map_err(|e| format!("{m}: {e}"))?;
        }
        if !tmp.join("kdk/System/Library/Extensions/System.kext/PlugIns").is_dir() {
            return Err("the expanded KDK has no System/Library/Extensions/System.kext/PlugIns".into());
        }
        if let Some(d) = dest.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        std::fs::rename(tmp.join("kdk"), dest).map_err(|e| format!("{}: {e}", dest.display()))
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    r.map(|()| dest.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal xar: its TOC checksummed (SHA-1) in the heap, and no signature.
    fn xar(path: &Path) {
        let toc = br#"<?xml version="1.0"?><xar><toc><checksum style="sha1"><offset>0</offset><size>20</size></checksum></toc></xar>"#;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut z, toc).unwrap();
        let toc_c = z.finish().unwrap();
        let mut b = b"xar!".to_vec();
        b.extend(28u16.to_be_bytes());
        b.extend(1u16.to_be_bytes());
        b.extend((toc_c.len() as u64).to_be_bytes());
        b.extend((toc.len() as u64).to_be_bytes());
        b.extend(1u32.to_be_bytes());
        b.extend(&toc_c);
        b.extend(sha1::Sha1::digest(&toc_c));
        std::fs::write(path, b).unwrap();
    }

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("beringia-kdk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn not_a_package_and_unsigned_are_refused() {
        let d = dir("verify");
        std::fs::write(d.join("x.pkg"), b"not a package at all, ".repeat(4)).unwrap();
        assert_eq!(verify_pkg(&d.join("x.pkg")), ["not a xar archive"]);
        xar(&d.join("KernelDebugKit.pkg"));
        assert_eq!(verify_pkg(&d.join("KernelDebugKit.pkg")), ["not signed"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_import_of_an_unsigned_package_leaves_nothing_and_an_existing_dest_is_refused() {
        let d = dir("import");
        let p = d.join("KernelDebugKit.pkg");
        xar(&p);
        let dest = d.join("kdk/25F80");
        let e = import(&p, &dest, &mut |_| {}).unwrap_err();
        assert!(e.contains("not signed"), "{e}");
        assert!(!dest.exists() && !d.join("kdk/25F80.import").exists());
        std::fs::create_dir_all(d.join("there")).unwrap();
        assert!(import(&d.join("x.dmg"), &d.join("there"), &mut |_| {}).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn apples_kdk_verifies() {
        // BERINGIA_TEST_KDK_PKG names a real KernelDebugKit.pkg
        let Ok(p) = std::env::var("BERINGIA_TEST_KDK_PKG") else {
            return;
        };
        assert_eq!(verify_pkg(Path::new(&p)), Vec::<String>::new());
    }

    #[test]
    fn base64_reads_a_wrapped_certificate() {
        assert_eq!(base64("TWFu\n  TWE=").unwrap(), b"ManMa");
        assert!(base64("@@").is_none());
    }
}
